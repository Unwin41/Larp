//! İş parçacıkları.
//!
//! ```ignore
//! let h = larp::thread::spawn(|| 6 * 7);
//! assert_eq!(h.join(), 42);
//! ```
//!
//! Her iş parçacığının kendi yığını vardır (`mmap`); iş parçacığı bitince
//! yığını çekirdek bırakır. `join` için çekirdek, iş parçacığı tamamen
//! bittiğinde durum sözcüğünü sıfırlayıp futex ile uyandırır.

use crate::dil;
use alloc::boxed::Box;
use alloc::sync::Arc;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, Ordering};

use larp_abi::prot;

use crate::sync::futex_wait;
use crate::sys::{self, nr};
use crate::Result;

/// Varsayılan yığın boyutu
pub const DEFAULT_STACK: usize = 256 * 1024;

struct Packet<T> {
    /// 1: çalışıyor; çekirdek iş parçacığı bitince 0 yazar.
    alive: AtomicU32,
    result: UnsafeCell<Option<T>>,
    /// 0: sahipli; 1: tutamak bırakıldı (ayrık); 2: iş parçacığı çıkıyor
    state: AtomicU32,
}

const OWNED: u32 = 0;
const DETACHED: u32 = 1;
const EXITING: u32 = 2;

unsafe impl<T: Send> Sync for Packet<T> {}
unsafe impl<T: Send> Send for Packet<T> {}

struct Start<T> {
    f: Box<dyn FnOnce() -> T + Send>,
    packet: Arc<Packet<T>>,
    stack: usize,
    stack_len: usize,
}

pub struct JoinHandle<T> {
    packet: Option<Arc<Packet<T>>>,
    /// İş parçacığının elinde kalan (çekirdek çıkışına kadar) paket başvurusu
    thread_ref: *const Packet<T>,
    tid: u64,
}

unsafe impl<T: Send> Send for JoinHandle<T> {}

/// Yeni iş parçacığı başlatır.
pub fn spawn<F, T>(f: F) -> JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    Builder::new().spawn(f).expect(dil!("iş parçacığı başlatılamadı", "could not start the thread"))
}

/// Yığın boyutu ayarlanabilen başlatıcı
pub struct Builder {
    stack: usize,
}

impl Default for Builder {
    fn default() -> Self {
        Builder::new()
    }
}

impl Builder {
    pub fn new() -> Self {
        Builder { stack: DEFAULT_STACK }
    }

    pub fn stack_size(mut self, n: usize) -> Self {
        self.stack = n.max(16 * 1024).next_multiple_of(4096);
        self
    }

    pub fn spawn<F, T>(self, f: F) -> Result<JoinHandle<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        crate::io::flush();
        let stack = sys::mmap(self.stack, prot::READ | prot::WRITE)?;
        let packet = Arc::new(Packet { alive: AtomicU32::new(1), result: UnsafeCell::new(None), state: AtomicU32::new(OWNED) });
        let thread_ref = Arc::into_raw(packet.clone());
        let start = Box::new(Start::<T> { f: Box::new(f), packet: unsafe { Arc::from_raw(thread_ref) }, stack, stack_len: self.stack });
        let arg = Box::into_raw(start) as usize;
        let clear = unsafe { &(*thread_ref).alive } as *const AtomicU32 as usize;
        match sys::call(nr::THREAD_SPAWN, &[entry::<T> as *const () as usize, stack + self.stack, arg, clear]) {
            Ok(tid) => Ok(JoinHandle { packet: Some(packet), thread_ref, tid: tid as u64 }),
            Err(e) => {
                let start = unsafe { Box::from_raw(arg as *mut Start<T>) };
                core::mem::forget(start.packet); // thread_ref aşağıda bırakılır
                unsafe { drop(Arc::from_raw(thread_ref)) };
                let _ = sys::munmap(stack, self.stack);
                Err(e)
            }
        }
    }
}

extern "C" fn entry<T>(arg: usize) -> ! {
    let start = unsafe { Box::from_raw(arg as *mut Start<T>) };
    let Start { f, packet, stack, stack_len } = *start;
    let r = f();
    unsafe { *packet.result.get() = Some(r) };
    crate::io::flush();
    let mut flags = 0;
    if packet.state.compare_exchange(OWNED, EXITING, Ordering::AcqRel, Ordering::Acquire).is_err() {
        // Kimse beklemiyor: paket burada bırakılır; çekirdek `alive`'a yazmasın.
        drop(packet);
        flags |= larp_abi::thread::NO_CLEAR;
    } else {
        // Paket, çekirdek `alive`'ı sıfırlayana kadar yaşamalı; başvuruyu
        // katılan taraf (`join`) bırakır.
        core::mem::forget(packet);
    }
    unsafe { sys::syscall(nr::THREAD_EXIT, &[0, stack, stack_len, flags]) };
    unreachable!()
}

impl<T> JoinHandle<T> {
    /// İş parçacığının bitmesini bekler ve sonucunu döner.
    pub fn join(mut self) -> T {
        let p = self.packet.take().unwrap();
        while p.alive.load(Ordering::Acquire) != 0 {
            futex_wait(&p.alive, 1, 0);
        }
        // İş parçacığının bıraktığı başvuru
        unsafe { drop(Arc::from_raw(self.thread_ref)) };
        unsafe { (*p.result.get()).take().expect(dil!("iş parçacığı sonuç üretmedi", "the thread produced no result")) }
    }

    /// İş parçacığı bitti mi?
    pub fn is_finished(&self) -> bool {
        self.packet.as_ref().is_none_or(|p| p.alive.load(Ordering::Acquire) == 0)
    }

    pub fn id(&self) -> u64 {
        self.tid
    }
}

impl<T> Drop for JoinHandle<T> {
    fn drop(&mut self) {
        // Beklenmeden bırakıldı: iş parçacığı kendi başına sürer.
        if let Some(p) = self.packet.take() {
            if p.state.compare_exchange(OWNED, DETACHED, Ordering::AcqRel, Ordering::Acquire).is_err() {
                // İş parçacığı çıkmak üzere ve başvurusunu bize bıraktı:
                // çekirdek `alive`'ı sıfırlayınca (çok kısa sürer) bırak.
                while p.alive.load(Ordering::Acquire) != 0 {
                    futex_wait(&p.alive, 1, 0);
                }
                unsafe { drop(Arc::from_raw(self.thread_ref)) };
            }
            // Başarılıysa iş parçacığı paketi kendisi bırakır.
        }
    }
}

/// Geçerli iş parçacığının kimliği
pub fn current_id() -> u64 {
    sys::call(nr::GETTID, &[]).unwrap_or(0) as u64
}

pub fn sleep_ms(ms: u64) {
    crate::time::sleep_ms(ms);
}

pub fn yield_now() {
    sys::yield_now();
}

/// Bir iş parçacığının önceliğini ayarlar (`tid` 0 = geçerli iş parçacığı).
pub fn set_priority(tid: u64, nice: i32) -> Result<()> {
    sys::call(nr::SET_PRIORITY, &[1, tid as usize, nice as isize as usize]).map(|_| ())
}

/// Bir iş parçacığının önceliği (`tid` 0 = geçerli iş parçacığı)
pub fn priority(tid: u64) -> Result<i32> {
    sys::call(nr::GET_PRIORITY, &[1, tid as usize]).map(|v| v as i32 - 20)
}

/// Kullanılabilir işlemci sayısı
pub fn available_parallelism() -> usize {
    crate::system::info().map(|i| i.cpu_count as usize).unwrap_or(1).max(1)
}
