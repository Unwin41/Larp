//! Kullanıcı alanı bellek ayırıcısı.
//!
//! Küçük ayırmalar (≤ 2048 bayt) boyut sınıflarına bölünmüş serbest listelerden,
//! büyükler doğrudan `mmap` ile karşılanır. Kilit kısa tutulur: önce bir süre
//! döner, sonra işlemciyi bırakır (kilidi tutan iş parçacığı kesilmiş olabilir).

use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, Ordering};

use larp_abi::prot;

use crate::sys;

const CLASSES: [usize; 8] = [16, 32, 64, 128, 256, 512, 1024, 2048];
const CHUNK: usize = 64 * 1024;
const PAGE: usize = 4096;

struct Inner {
    free: [*mut u8; CLASSES.len()],
}

pub struct LarpAlloc {
    lock: AtomicBool,
    inner: core::cell::UnsafeCell<Inner>,
}

unsafe impl Sync for LarpAlloc {}

#[global_allocator]
static ALLOC: LarpAlloc = LarpAlloc {
    lock: AtomicBool::new(false),
    inner: core::cell::UnsafeCell::new(Inner {
        free: [null_mut(); 8],
    }),
};

fn class_of(layout: &Layout) -> Option<usize> {
    let need = layout.size().max(layout.align());
    CLASSES.iter().position(|&c| c >= need)
}

impl LarpAlloc {
    fn with<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let mut spins = 0u32;
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            spins += 1;
            if spins < 100 {
                core::hint::spin_loop();
            } else {
                sys::yield_now();
            }
        }
        let r = f(unsafe { &mut *self.inner.get() });
        self.lock.store(false, Ordering::Release);
        r
    }
}

unsafe impl GlobalAlloc for LarpAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match class_of(&layout) {
            Some(c) => self.with(|inner| {
                if inner.free[c].is_null() {
                    // Yeni bir parça al ve bu sınıfın bloklarına böl.
                    let Ok(base) = sys::mmap(CHUNK, prot::READ | prot::WRITE) else {
                        return null_mut();
                    };
                    let size = CLASSES[c];
                    let mut off = 0;
                    while off + size <= CHUNK {
                        let p = (base + off) as *mut *mut u8;
                        unsafe { *p = inner.free[c] };
                        inner.free[c] = p as *mut u8;
                        off += size;
                    }
                }
                let p = inner.free[c];
                inner.free[c] = unsafe { *(p as *mut *mut u8) };
                p
            }),
            None => {
                if layout.align() > PAGE {
                    return null_mut();
                }
                let len = layout.size().next_multiple_of(PAGE);
                sys::mmap(len, prot::READ | prot::WRITE)
                    .map(|a| a as *mut u8)
                    .unwrap_or(null_mut())
            }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        match class_of(&layout) {
            Some(c) => self.with(|inner| {
                unsafe { *(ptr as *mut *mut u8) = inner.free[c] };
                inner.free[c] = ptr;
            }),
            None => {
                let _ = sys::munmap(ptr as usize, layout.size().next_multiple_of(PAGE));
            }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { self.alloc(layout) };
        // mmap ile gelen büyük bloklar zaten sıfırdır.
        if !p.is_null() && class_of(&layout).is_some() {
            unsafe { core::ptr::write_bytes(p, 0, layout.size()) };
        }
        p
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_layout = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        // Aynı boyut sınıfında / aynı sayfa sayısında kalıyorsa yerinde büyüt.
        match (class_of(&layout), class_of(&new_layout)) {
            (Some(a), Some(b)) if a == b => return ptr,
            (None, None)
                if layout.size().next_multiple_of(PAGE) == new_size.next_multiple_of(PAGE) =>
            {
                return ptr;
            }
            _ => {}
        }
        let new = unsafe { self.alloc(new_layout) };
        if !new.is_null() {
            unsafe {
                core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
        }
        new
    }
}
