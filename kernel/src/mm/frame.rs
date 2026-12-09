//! Fiziksel sayfa (frame) ayırıcı: buddy allocator.
//!
//! Bellek 2^n sayfalık bloklar halinde yönetilir (n = 0..=MAX_ORDER). Boş bloklar
//! her derece için çift yönlü bağlı listelerde tutulur; liste düğümleri boş
//! sayfanın kendi içinde (HHDM üzerinden) saklanır. Her sayfa için 1 baytlık
//! meta veri (blok başı mı, boş mu, derecesi) bir dizi içinde tutulur.

use core::ptr;

use spin::Mutex;

use super::{PAGE_SIZE, phys_to_virt};

pub const MAX_ORDER: usize = 11; // en büyük blok: 2^11 sayfa = 8 MiB

const META_FREE_HEAD: u8 = 0x80;
const META_ORDER_MASK: u8 = 0x1F;

#[repr(C)]
struct FreeNode {
    next: *mut FreeNode,
    prev: *mut FreeNode,
}

struct BuddyAllocator {
    free_lists: [*mut FreeNode; MAX_ORDER + 1],
    free_counts: [usize; MAX_ORDER + 1],
    /// Sayfa başına meta veri (fiziksel adres 0'dan `frame_count`'a kadar).
    meta: *mut u8,
    frame_count: usize,
    total_frames: usize,
    free_frames: usize,
}

unsafe impl Send for BuddyAllocator {}

static ALLOCATOR: Mutex<BuddyAllocator> = Mutex::new(BuddyAllocator {
    free_lists: [ptr::null_mut(); MAX_ORDER + 1],
    free_counts: [0; MAX_ORDER + 1],
    meta: ptr::null_mut(),
    frame_count: 0,
    total_frames: 0,
    free_frames: 0,
});

impl BuddyAllocator {
    fn node(pfn: usize) -> *mut FreeNode {
        phys_to_virt((pfn * PAGE_SIZE) as u64) as *mut FreeNode
    }

    fn pfn_of(node: *mut FreeNode) -> usize {
        (super::virt_to_phys(node as u64) as usize) / PAGE_SIZE
    }

    unsafe fn push(&mut self, pfn: usize, order: usize) {
        let node = Self::node(pfn);
        unsafe {
            (*node).prev = ptr::null_mut();
            (*node).next = self.free_lists[order];
            if !self.free_lists[order].is_null() {
                (*self.free_lists[order]).prev = node;
            }
            *self.meta.add(pfn) = META_FREE_HEAD | order as u8;
        }
        self.free_lists[order] = node;
        self.free_counts[order] += 1;
    }

    unsafe fn remove(&mut self, pfn: usize, order: usize) {
        let node = Self::node(pfn);
        unsafe {
            let prev = (*node).prev;
            let next = (*node).next;
            if prev.is_null() {
                self.free_lists[order] = next;
            } else {
                (*prev).next = next;
            }
            if !next.is_null() {
                (*next).prev = prev;
            }
            *self.meta.add(pfn) = order as u8;
        }
        self.free_counts[order] -= 1;
    }

    fn is_free_head(&self, pfn: usize, order: usize) -> bool {
        pfn < self.frame_count && unsafe { *self.meta.add(pfn) } == META_FREE_HEAD | order as u8
    }

    fn alloc(&mut self, order: usize) -> Option<usize> {
        let found = (order..=MAX_ORDER).find(|&o| !self.free_lists[o].is_null())?;
        let node = self.free_lists[found];
        let pfn = Self::pfn_of(node);
        unsafe { self.remove(pfn, found) };
        // Büyük bloğu bölerek fazlasını alt derecelere geri koy.
        let mut o = found;
        while o > order {
            o -= 1;
            unsafe { self.push(pfn + (1 << o), o) };
        }
        unsafe { *self.meta.add(pfn) = order as u8 };
        self.free_frames -= 1 << order;
        Some(pfn)
    }

    fn free(&mut self, mut pfn: usize, mut order: usize) {
        self.free_frames += 1 << order;
        // Kardeş blok da boşsa birleştir.
        while order < MAX_ORDER {
            let buddy = pfn ^ (1 << order);
            if !self.is_free_head(buddy, order) {
                break;
            }
            unsafe { self.remove(buddy, order) };
            pfn = pfn.min(buddy);
            order += 1;
        }
        unsafe { self.push(pfn, order) };
    }

    /// Bir fiziksel aralığı (sayfa hizalı) mümkün olan en büyük bloklarla serbest bırakır.
    fn add_range(&mut self, start_pfn: usize, end_pfn: usize) {
        let mut pfn = start_pfn;
        while pfn < end_pfn {
            let mut order = MAX_ORDER;
            while order > 0 && (pfn & ((1 << order) - 1) != 0 || pfn + (1 << order) > end_pfn) {
                order -= 1;
            }
            self.total_frames += 1 << order;
            // `free` sayacı artırır; toplam sayaç ayrıca tutulur.
            self.free(pfn, order);
            pfn += 1 << order;
        }
    }
}

pub fn order_for_pages(pages: usize) -> usize {
    pages.max(1).next_power_of_two().trailing_zeros() as usize
}

pub fn order_for_bytes(bytes: usize) -> usize {
    order_for_pages(bytes.div_ceil(PAGE_SIZE))
}

/// Bellek haritasındaki kullanılabilir bölgelerle ayırıcıyı başlatır.
///
/// `regions`: (başlangıç, uzunluk) çiftleri. Meta veri dizisi bu bölgelerin birinden ayrılır.
pub fn init(regions: &mut [(u64, u64)], highest: u64) {
    let frame_count = (highest as usize).div_ceil(PAGE_SIZE);
    let meta_bytes = frame_count.next_multiple_of(PAGE_SIZE);

    // Meta veri için yeterince büyük ilk bölgeyi bul ve başından kes.
    let slot = regions
        .iter_mut()
        .find(|(_, len)| *len as usize >= meta_bytes)
        .expect("Sayfa meta verisi için bellek yok");
    let meta_phys = slot.0;
    slot.0 += meta_bytes as u64;
    slot.1 -= meta_bytes as u64;

    let mut a = ALLOCATOR.lock();
    a.meta = phys_to_virt(meta_phys) as *mut u8;
    a.frame_count = frame_count;
    unsafe { ptr::write_bytes(a.meta, 0, frame_count) };

    for &(base, len) in regions.iter() {
        let start = (base as usize).div_ceil(PAGE_SIZE);
        let end = ((base + len) as usize) / PAGE_SIZE;
        // Fiziksel 0. sayfayı hiç kullanma (null işaretçi karışıklığı olmasın).
        let start = start.max(1);
        if end > start {
            a.add_range(start, end);
        }
    }
}

/// Bootloader'ın kullandığı belleği ayırıcıya ekler.
pub fn add_region(base: u64, len: u64) {
    let start = (base as usize).div_ceil(PAGE_SIZE).max(1);
    let end = ((base + len) as usize) / PAGE_SIZE;
    if end > start {
        crate::arch::without_interrupts(|| ALLOCATOR.lock().add_range(start, end));
    }
}

/// 2^order sayfalık, doğal hizalı bir blok ayırır; fiziksel adresini döner.
pub fn alloc_order(order: usize) -> Option<u64> {
    if order > MAX_ORDER {
        return None;
    }
    crate::arch::without_interrupts(|| ALLOCATOR.lock().alloc(order))
        .map(|pfn| (pfn * PAGE_SIZE) as u64)
}

/// Tek bir sayfa ayırır.
pub fn alloc() -> Option<u64> {
    alloc_order(0)
}

/// Sıfırlanmış tek sayfa ayırır.
pub fn alloc_zeroed() -> Option<u64> {
    let p = alloc()?;
    unsafe { ptr::write_bytes(phys_to_virt(p) as *mut u8, 0, PAGE_SIZE) };
    Some(p)
}

/// 4 GiB altında sıfırlanmış bir sayfa ayırır (yalnızca 32 bit adresleyebilen
/// DMA aygıtları için). Üstte kalan sayfalar geri verilir.
pub fn alloc_zeroed_dma32() -> Option<u64> {
    let mut rejected = alloc::vec::Vec::new();
    let mut found = None;
    for _ in 0..4096 {
        let p = alloc()?;
        if p + PAGE_SIZE as u64 <= 1 << 32 {
            found = Some(p);
            break;
        }
        rejected.push(p);
    }
    for p in rejected {
        unsafe { free(p) };
    }
    let p = found?;
    unsafe { ptr::write_bytes(phys_to_virt(p) as *mut u8, 0, PAGE_SIZE) };
    Some(p)
}

/// # Güvenlik
/// `phys` daha önce aynı `order` ile ayrılmış olmalı ve artık kullanılmamalıdır.
pub unsafe fn free_order(phys: u64, order: usize) {
    crate::arch::without_interrupts(|| ALLOCATOR.lock().free(phys as usize / PAGE_SIZE, order));
}

/// # Güvenlik
/// Bkz. [`free_order`].
pub unsafe fn free(phys: u64) {
    unsafe { free_order(phys, 0) };
}

#[derive(Clone, Copy, Debug)]
pub struct Stats {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub free_blocks: [usize; MAX_ORDER + 1],
}

pub fn stats() -> Stats {
    crate::arch::without_interrupts(|| {
        let a = ALLOCATOR.lock();
        Stats {
            total_bytes: (a.total_frames * PAGE_SIZE) as u64,
            free_bytes: (a.free_frames * PAGE_SIZE) as u64,
            free_blocks: a.free_counts,
        }
    })
}
