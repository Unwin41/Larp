//! Kernel heap: boyut sınıflı slab ayırıcı + büyük ayırmalar için buddy.
//!
//! ≤ 2 KiB'lık istekler 8 boyut sınıfından birine yuvarlanır. Her sınıfın kendi
//! boş nesne listesi vardır; liste boşaldığında buddy ayırıcıdan yeni bir sayfa
//! alınıp nesnelere bölünür. Daha büyük istekler doğrudan buddy ayırıcıya gider
//! (sayfa sayısı 2'nin kuvvetine yuvarlanır). Tüm bellek HHDM üzerinden adreslenir.

use core::alloc::{GlobalAlloc, Layout};
use core::ptr;
use core::sync::atomic::{AtomicUsize, Ordering};

use spin::Mutex;

use super::{PAGE_SIZE, frame, phys_to_virt, virt_to_phys};

const CLASSES: [usize; 8] = [16, 32, 64, 128, 256, 512, 1024, 2048];

struct FreeObject {
    next: *mut FreeObject,
}

struct SizeClass {
    free: *mut FreeObject,
}

unsafe impl Send for SizeClass {}

static SLABS: [Mutex<SizeClass>; 8] = [const {
    Mutex::new(SizeClass {
        free: ptr::null_mut(),
    })
}; 8];

static USED_BYTES: AtomicUsize = AtomicUsize::new(0);
/// Hata ayıklama: bırakılan nesneler desenle doldurulur, yeniden verilirken
/// desen bozulmuşsa (bırakıldıktan sonra yazılmış) `POISON_HIT` işaretlenir.
const POISON: bool = super::DEBUG_MEM;
pub static POISON_HIT: AtomicUsize = AtomicUsize::new(0);

/// Desen bozulması görüldüyse çöker (kilit tutulmayan bir yerden çağrılır).
pub fn check_poison() {
    let hit = POISON_HIT.swap(0, Ordering::Relaxed);
    if hit != 0 {
        let addr = hit & 0xFFFF_FFFF_FFFF;
        let addr = addr | 0xFFFF_0000_0000_0000;
        let size = hit >> 48;
        let bytes = unsafe { core::slice::from_raw_parts(addr as *const u8, size.min(64)) };
        panic!("yığın: bırakılmış nesneye yazılmış: {addr:#x} ({size} bayt): {bytes:02x?}");
    }
}
static SLAB_PAGES: AtomicUsize = AtomicUsize::new(0);

fn class_index(layout: &Layout) -> Option<usize> {
    let size = layout.size().max(layout.align());
    CLASSES.iter().position(|&c| c >= size)
}

impl SizeClass {
    fn refill(&mut self, obj_size: usize) -> bool {
        let Some(page) = frame::alloc_owned_zeroed(frame::owner::SLAB) else {
            return false;
        };
        SLAB_PAGES.fetch_add(1, Ordering::Relaxed);
        let base = phys_to_virt(page) as usize;
        if POISON {
            unsafe { ptr::write_bytes(base as *mut u8, 0xA5, PAGE_SIZE) };
        }
        let count = PAGE_SIZE / obj_size;
        // Nesneleri sondan başa listeye ekle ki ayırma sırası artan adres olsun.
        for i in (0..count).rev() {
            let obj = (base + i * obj_size) as *mut FreeObject;
            unsafe { (*obj).next = self.free };
            self.free = obj;
        }
        true
    }
}

pub struct KernelAllocator;

unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if let Some(ci) = class_index(&layout) {
            let size = CLASSES[ci];
            return crate::arch::without_interrupts(|| {
                let mut class = SLABS[ci].lock();
                if class.free.is_null() && !class.refill(size) {
                    return ptr::null_mut();
                }
                let obj = class.free;
                let next = unsafe { (*obj).next };
                if POISON && !next.is_null() && ((next as usize) % size != 0 || (next as usize) < 0xFFFF_8000_0000_0000) {
                    panic!("yığın: {size} baytlık sınıfın boş listesi bozuk: nesne {obj:p}, sonraki {next:p}");
                }
                class.free = next;
                USED_BYTES.fetch_add(size, Ordering::Relaxed);
                if POISON {
                    let p = obj as *const u8;
                    if (8..size).any(|i| unsafe { *p.add(i) } != 0xA5) {
                        POISON_HIT.store(obj as usize & 0xFFFF_FFFF_FFFF | (size << 48), Ordering::Relaxed);
                    }
                    // Kırmızı bölge: istenen boyuttan sonraki boşluk
                    unsafe { ptr::write_bytes((obj as *mut u8).add(layout.size()), 0xCC, size - layout.size()) };
                }
                obj as *mut u8
            });
        }
        let order = frame::order_for_bytes(layout.size().max(layout.align()));
        match frame::alloc_order(order) {
            Some(phys) => {
                USED_BYTES.fetch_add(PAGE_SIZE << order, Ordering::Relaxed);
                phys_to_virt(phys) as *mut u8
            }
            None => ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if let Some(ci) = class_index(&layout) {
            if POISON {
                let size = CLASSES[ci];
                if let Some(i) = (layout.size()..size).find(|&i| unsafe { *ptr.add(i) } != 0xCC) {
                    let bytes = unsafe { core::slice::from_raw_parts(ptr.add(i), (size - i).min(32)) };
                    panic!(
                        "yığın: {:p} ({} bayt, sınıf {size}) sonrasına taşılmış: +{i}: {bytes:02x?}",
                        ptr,
                        layout.size()
                    );
                }
                unsafe { ptr::write_bytes(ptr.add(8), 0xA5, size - 8) };
            }
            crate::arch::without_interrupts(|| {
                let mut class = SLABS[ci].lock();
                let obj = ptr as *mut FreeObject;
                unsafe { (*obj).next = class.free };
                class.free = obj;
            });
            USED_BYTES.fetch_sub(CLASSES[ci], Ordering::Relaxed);
            return;
        }
        let order = frame::order_for_bytes(layout.size().max(layout.align()));
        unsafe { frame::free_order(virt_to_phys(ptr as u64), order) };
        USED_BYTES.fetch_sub(PAGE_SIZE << order, Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator;

/// Heap'te kullanılan bayt sayısı (yuvarlanmış boyutlarla).
pub fn used_bytes() -> usize {
    USED_BYTES.load(Ordering::Relaxed)
}

pub fn slab_pages() -> usize {
    SLAB_PAGES.load(Ordering::Relaxed)
}
