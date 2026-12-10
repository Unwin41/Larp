//! İş parçacıkları arası eşzamanlama: `Mutex`, `Condvar`, `Once`.
//!
//! Kilitler futex üzerine kuruludur: çekişme yoksa sistem çağrısı yapılmaz;
//! beklenecekse çekirdekte uyunur (meşgul bekleme yok).

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU32, Ordering};

use crate::sys::{self, nr};

/// `*addr == expected` ise uyur (ya da `timeout_ms` dolana kadar; 0 = sonsuz).
/// Zaman aşımında `false`.
pub fn futex_wait(addr: &AtomicU32, expected: u32, timeout_ms: u64) -> bool {
    let r = sys::call(nr::FUTEX_WAIT, &[addr.as_ptr() as usize, expected as usize, timeout_ms as usize]);
    !matches!(r, Err(e) if e.0 == larp_abi::errno::ETIMEDOUT)
}

/// Adreste bekleyenleri uyandırır.
pub fn futex_wake(addr: &AtomicU32, n: usize) {
    let _ = sys::call(nr::FUTEX_WAKE, &[addr.as_ptr() as usize, n]);
}

const UNLOCKED: u32 = 0;
const LOCKED: u32 = 1;
const CONTENDED: u32 = 2;

/// Karşılıklı dışlama kilidi
pub struct Mutex<T: ?Sized> {
    state: AtomicU32,
    data: UnsafeCell<T>,
}

unsafe impl<T: ?Sized + Send> Send for Mutex<T> {}
unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}

pub struct MutexGuard<'a, T: ?Sized> {
    m: &'a Mutex<T>,
}

unsafe impl<T: ?Sized + Sync> Sync for MutexGuard<'_, T> {}

impl<T> Mutex<T> {
    pub const fn new(v: T) -> Self {
        Mutex { state: AtomicU32::new(UNLOCKED), data: UnsafeCell::new(v) }
    }

    pub fn into_inner(self) -> T {
        self.data.into_inner()
    }
}

impl<T: ?Sized> Mutex<T> {
    pub fn lock(&self) -> MutexGuard<'_, T> {
        if self.state.compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed).is_err() {
            self.lock_slow();
        }
        MutexGuard { m: self }
    }

    #[cold]
    fn lock_slow(&self) {
        // Kısa bir süre dön (kilit çoğu zaman hemen bırakılır).
        for _ in 0..100 {
            if self.state.load(Ordering::Relaxed) == UNLOCKED
                && self.state.compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed).is_ok()
            {
                return;
            }
            core::hint::spin_loop();
        }
        while self.state.swap(CONTENDED, Ordering::Acquire) != UNLOCKED {
            futex_wait(&self.state, CONTENDED, 0);
        }
    }

    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        self.state
            .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| MutexGuard { m: self })
    }

    fn unlock(&self) {
        if self.state.swap(UNLOCKED, Ordering::Release) == CONTENDED {
            futex_wake(&self.state, 1);
        }
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }
}

impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Mutex::new(T::default())
    }
}

impl<T: ?Sized> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        self.m.unlock();
    }
}

impl<T: ?Sized> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.m.data.get() }
    }
}

impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.m.data.get() }
    }
}

/// Koşul değişkeni
pub struct Condvar {
    seq: AtomicU32,
}

impl Default for Condvar {
    fn default() -> Self {
        Condvar::new()
    }
}

impl Condvar {
    pub const fn new() -> Self {
        Condvar { seq: AtomicU32::new(0) }
    }

    /// Kilidi bırakıp bildirim bekler; dönüşte kilit yeniden alınmıştır.
    /// Sahte uyanmalar olabilir: koşul bir döngüde denetlenmelidir.
    pub fn wait<'a, T: ?Sized>(&self, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
        self.wait_timeout(guard, 0).0
    }

    /// En çok `ms` milisaniye bekler (0 = sonsuz); süre dolduysa ikinci değer `true`.
    pub fn wait_timeout<'a, T: ?Sized>(&self, guard: MutexGuard<'a, T>, ms: u64) -> (MutexGuard<'a, T>, bool) {
        let seq = self.seq.load(Ordering::Acquire);
        let m = guard.m;
        drop(guard);
        let woke = futex_wait(&self.seq, seq, ms);
        (m.lock(), !woke)
    }

    /// `cond` doğru olduğu sürece bekler.
    pub fn wait_while<'a, T: ?Sized>(&self, mut guard: MutexGuard<'a, T>, mut cond: impl FnMut(&mut T) -> bool) -> MutexGuard<'a, T> {
        while cond(&mut *guard) {
            guard = self.wait(guard);
        }
        guard
    }

    pub fn notify_one(&self) {
        self.seq.fetch_add(1, Ordering::Release);
        futex_wake(&self.seq, 1);
    }

    pub fn notify_all(&self) {
        self.seq.fetch_add(1, Ordering::Release);
        futex_wake(&self.seq, usize::MAX);
    }
}

/// Bir kez çalışan başlatma
pub struct Once {
    state: AtomicU32, // 0 yeni, 1 çalışıyor, 2 bitti
}

impl Default for Once {
    fn default() -> Self {
        Once::new()
    }
}

impl Once {
    pub const fn new() -> Self {
        Once { state: AtomicU32::new(0) }
    }

    pub fn call_once(&self, f: impl FnOnce()) {
        loop {
            match self.state.compare_exchange(0, 1, Ordering::Acquire, Ordering::Acquire) {
                Ok(_) => {
                    f();
                    self.state.store(2, Ordering::Release);
                    futex_wake(&self.state, usize::MAX);
                    return;
                }
                Err(2) => return,
                Err(_) => {
                    futex_wait(&self.state, 1, 0);
                }
            }
        }
    }

    pub fn is_completed(&self) -> bool {
        self.state.load(Ordering::Acquire) == 2
    }
}
