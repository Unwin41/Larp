//! Senkronizasyon araçları.
//!
//! - [`IrqMutex`]: kilit tutulurken kesmeleri kapatan spinlock (kesme işleyicileriyle paylaşılan veriler).
//! - [`Mutex`]: bekleyen görevleri uyutan (bloklayan) kilit; uzun kritik bölgeler için.
//! - [`WaitQueue`]: bir koşulu bekleyen görevler.

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::arch::interrupts;

// ───────────────────────────── IrqMutex ─────────────────────────────

pub struct IrqMutex<T> {
    inner: spin::Mutex<T>,
}

pub struct IrqMutexGuard<'a, T> {
    guard: core::mem::ManuallyDrop<spin::MutexGuard<'a, T>>,
    irq_was_enabled: bool,
}

impl<T> IrqMutex<T> {
    pub const fn new(v: T) -> Self {
        Self {
            inner: spin::Mutex::new(v),
        }
    }

    pub fn lock(&self) -> IrqMutexGuard<'_, T> {
        let irq_was_enabled = interrupts::are_enabled();
        interrupts::disable();
        crate::smp::preempt_disable();
        IrqMutexGuard {
            guard: core::mem::ManuallyDrop::new(self.inner.lock()),
            irq_was_enabled,
        }
    }

    pub fn try_lock(&self) -> Option<IrqMutexGuard<'_, T>> {
        let irq_was_enabled = interrupts::are_enabled();
        interrupts::disable();
        match self.inner.try_lock() {
            Some(g) => {
                crate::smp::preempt_disable();
                Some(IrqMutexGuard {
                    guard: core::mem::ManuallyDrop::new(g),
                    irq_was_enabled,
                })
            }
            None => {
                if irq_was_enabled {
                    interrupts::enable();
                }
                None
            }
        }
    }

    /// # Güvenlik
    /// Yalnızca çökme yolunda kullanılmalı.
    pub unsafe fn force_unlock(&self) {
        unsafe { self.inner.force_unlock() };
    }

    pub fn is_locked(&self) -> bool {
        self.inner.is_locked()
    }
}

impl<T> Drop for IrqMutexGuard<'_, T> {
    fn drop(&mut self) {
        unsafe { core::mem::ManuallyDrop::drop(&mut self.guard) };
        crate::smp::preempt_enable();
        if self.irq_was_enabled {
            interrupts::enable();
        }
    }
}

impl<T> Deref for IrqMutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> DerefMut for IrqMutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

// ───────────────────────────── Ham spinlock ─────────────────────────────

/// Kilitleme/bırakma işlemleri ayrı yerlerde olabilen ham spinlock
/// (zamanlayıcı kilidi bağlam değişimi boyunca tutulur).
pub struct RawSpinLock {
    locked: AtomicBool,
}

impl RawSpinLock {
    pub const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
        }
    }

    pub fn lock(&self) {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            while self.locked.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
        }
    }

    pub fn unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }

    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Relaxed)
    }
}

// ───────────────────────────── WaitQueue ─────────────────────────────

pub use crate::task::WaitQueue;

// ───────────────────────────── Bloklayan Mutex ─────────────────────────────

/// Sahibi tarafından tutulurken diğer görevleri uyutan kilit.
pub struct Mutex<T> {
    locked: AtomicBool,
    /// Hata ayıklama: kilidi tutan görev (+1; 0 = boş)
    owner: core::sync::atomic::AtomicU64,
    waiters: WaitQueue,
    data: UnsafeCell<T>,
}

unsafe impl<T: Send> Send for Mutex<T> {}
unsafe impl<T: Send> Sync for Mutex<T> {}

pub struct MutexGuard<'a, T> {
    m: &'a Mutex<T>,
}

impl<T> Mutex<T> {
    pub const fn new(v: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            owner: core::sync::atomic::AtomicU64::new(0),
            waiters: WaitQueue::new(),
            data: UnsafeCell::new(v),
        }
    }

    /// Özel erişimle (ör. `Drop` içinde) kilitsiz erişim.
    pub fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }

    fn try_acquire(&self) -> bool {
        let ok = self
            .locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok();
        if ok {
            let me = crate::task::current_tid() + 1;
            let prev = self.owner.swap(me, Ordering::Relaxed);
            if prev != 0 {
                panic!("kilit {:p}: görev {} alırken görev {} hâlâ sahip", self, me - 1, prev - 1);
            }
        }
        ok
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        // Kısa bir süre dönerek dene, sonra uyu.
        for _ in 0..64 {
            if self.try_acquire() {
                return MutexGuard { m: self };
            }
            core::hint::spin_loop();
        }
        self.waiters
            .wait_until_uninterruptible(|| self.try_acquire());
        MutexGuard { m: self }
    }

    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        // Dikkat: `then_some(MutexGuard { .. })` olmaz; argüman her durumda
        // oluşturulur ve kilit alınamadığında düşürülen bekçi, başka görevin
        // tuttuğu kilidi açar.
        if self.try_acquire() { Some(MutexGuard { m: self }) } else { None }
    }
}

impl<T> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        let me = crate::task::current_tid() + 1;
        let prev = self.m.owner.swap(0, Ordering::Relaxed);
        if prev != me {
            panic!("kilit {:p}: görev {} bırakıyor ama sahibi {}", self.m, me as i64 - 1, prev as i64 - 1);
        }
        self.m.locked.store(false, Ordering::Release);
        self.m.waiters.wake_one();
    }
}

impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.m.data.get() }
    }
}

impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.m.data.get() }
    }
}
