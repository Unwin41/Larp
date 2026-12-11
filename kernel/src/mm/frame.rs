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
/// Ayrılmış bloğun her sayfasında (çift bırakma denetimi)
const META_ALLOC: u8 = 0x40;
const META_ORDER_MASK: u8 = 0x1F;
/// Hata ayıklama: bırakılmış ama henüz ayırıcıya dönmemiş (karantinada).
const META_QUAR: u8 = 0x7F;
/// Karantina boyutu (blok). Bırakılan bloklar bu kadar bırakma sonrasına
/// kadar yeniden verilmez: o arada ikinci kez bırakılırsa ya da üzerine
/// yazılırsa suçlu yakalanır.
const QUAR_CAP: usize = if super::DEBUG_MEM { 2048 } else { 1 };
const QUAR_BT: usize = 10;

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
    /// Zehirleme başladı (açılıştaki boş bellek henüz desenli değil)
    poison_ready: bool,
    quar: [(u32, u8); QUAR_CAP],
    /// Hata ayıklama: karantinadaki her bloğu bırakan çağrı zinciri
    quar_bt: [[u64; QUAR_BT]; QUAR_CAP],
    quar_head: usize,
    quar_len: usize,
}

unsafe impl Send for BuddyAllocator {}

/// Hata ayıklama: bırakılan çerçeveler desenle doldurulur; ayrılırken desen
/// (0 da kabul) bozulmuşsa bırakıldıktan sonra yazılmış demektir.
const FRAME_POISON: bool = super::DEBUG_MEM;
const POISON_WORD: u64 = 0xA5A5_A5A5_A5A5_A5A5;
pub static POISONED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Zehir denetimini başlatır (açılış bittikten sonra).
pub fn enable_poison() {
    crate::arch::without_interrupts(|| ALLOCATOR.lock().poison_ready = true);
}

/// Boş listede ayrılmış sayfa bulundu (adres | meta)
pub static BAD_ALLOC: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Bozulma görüldüyse çöker.
pub fn check_poison() {
    let bad = BAD_ALLOC.swap(0, core::sync::atomic::Ordering::Relaxed);
    if bad != 0 {
        panic!("çerçeve ayırıcı: boş blokta ayrılmış sayfa {:#x} (meta {:#04x})", bad & !0xFFF, bad & 0xFF);
    }
    let at = POISONED.swap(0, core::sync::atomic::Ordering::Relaxed);
    if at != 0 {
        let v = unsafe { *(phys_to_virt(at as u64) as *const u64) };
        panic!("bırakılmış çerçeveye yazılmış: fiziksel {at:#x} = {v:#018x}");
    }
}

static ALLOCATOR: Mutex<BuddyAllocator> = Mutex::new(BuddyAllocator {
    free_lists: [ptr::null_mut(); MAX_ORDER + 1],
    free_counts: [0; MAX_ORDER + 1],
    meta: ptr::null_mut(),
    frame_count: 0,
    total_frames: 0,
    free_frames: 0,
    poison_ready: true,
    quar: [(0, 0); QUAR_CAP],
    quar_bt: [[0; QUAR_BT]; QUAR_CAP],
    quar_head: 0,
    quar_len: 0,
});

/// Bırakma hatası (kilit dışında çöküş için)
enum ReleaseError {
    Range,
    DoubleFree,
    Quarantined([u64; QUAR_BT]),
    Owned(usize, u8),
}

impl BuddyAllocator {
    /// Bloğu karantinaya alır; karantina doluysa en eskisini gerçekten
    /// bırakır. `tag`: sahip denetimi (yalnızca ilk sayfa).
    fn release(&mut self, pfn: usize, order: usize, tag: u8, bt: &[u64; QUAR_BT]) -> Result<(), ReleaseError> {
        let n = 1usize << order;
        if pfn == 0 || pfn + n > self.frame_count {
            return Err(ReleaseError::Range);
        }
        for p in pfn..pfn + n {
            let m = unsafe { *self.meta.add(p) };
            if m == META_QUAR {
                let mut first = [0; QUAR_BT];
                for k in 0..self.quar_len {
                    let i = (self.quar_head + k) % QUAR_CAP;
                    let (qp, qo) = self.quar[i];
                    if (qp as usize..qp as usize + (1 << qo)).contains(&p) {
                        first = self.quar_bt[i];
                    }
                }
                return Err(ReleaseError::Quarantined(first));
            }
            if m & META_ALLOC == 0 {
                return Err(ReleaseError::DoubleFree);
            }
            let o = (m >> 4) & 3;
            let want = if p == pfn { tag } else { owner::NONE };
            if o != want {
                return Err(ReleaseError::Owned(p, o));
            }
        }
        if !super::DEBUG_MEM {
            for p in pfn..pfn + n {
                unsafe { *self.meta.add(p) = 0 };
            }
            self.free(pfn, order, false);
            return Ok(());
        }
        for p in pfn..pfn + n {
            unsafe { *self.meta.add(p) = META_QUAR };
        }
        if FRAME_POISON && self.poison_ready {
            let base = phys_to_virt((pfn * PAGE_SIZE) as u64) as *mut u64;
            for i in 0..(PAGE_SIZE << order) / 8 {
                unsafe { *base.add(i) = POISON_WORD };
            }
        }
        let tail = (self.quar_head + self.quar_len) % QUAR_CAP;
        self.quar[tail] = (pfn as u32, order as u8);
        self.quar_bt[tail] = *bt;
        self.quar_len += 1;
        if self.quar_len > QUAR_CAP / 2 {
            self.drain_one();
        }
        Ok(())
    }

    /// Karantinanın en eski bloğunu ayırıcıya döndürür (deseni denetler).
    fn drain_one(&mut self) {
        let (pfn, order) = self.quar[self.quar_head];
        let (pfn, order) = (pfn as usize, order as usize);
        self.quar_head = (self.quar_head + 1) % QUAR_CAP;
        self.quar_len -= 1;
        if FRAME_POISON && self.poison_ready {
            let base = phys_to_virt((pfn * PAGE_SIZE) as u64) as *const u64;
            for i in 0..(PAGE_SIZE << order) / 8 {
                if unsafe { *base.add(i) } != POISON_WORD {
                    POISONED.store(pfn * PAGE_SIZE + i * 8, core::sync::atomic::Ordering::Relaxed);
                    break;
                }
            }
        }
        for p in pfn..pfn + (1 << order) {
            unsafe { *self.meta.add(p) = 0 };
        }
        self.free(pfn, order, false);
    }
}

fn release_or_panic(phys: u64, order: usize, tag: u8) {
    let pfn = phys as usize / PAGE_SIZE;
    let mut bt = [0u64; QUAR_BT];
    if super::DEBUG_MEM {
        crate::debug::backtrace::collect(&mut bt);
    }
    let r = crate::arch::without_interrupts(|| ALLOCATOR.lock().release(pfn, order, tag, &bt));
    match r {
        Ok(()) => {}
        Err(ReleaseError::Range) => panic!("çerçeve bırakma: geçersiz adres {phys:#x} (derece {order})"),
        Err(ReleaseError::DoubleFree) => panic!("çerçeve iki kez serbest bırakıldı: {phys:#x} (derece {order})"),
        Err(ReleaseError::Quarantined(first)) => {
            let mut s = alloc::string::String::new();
            let _ = crate::debug::backtrace::write_addrs(&mut s, &first);
            panic!("çerçeve iki kez serbest bırakıldı (karantinada): {phys:#x} (derece {order})\nİlk bırakan:\n{s}")
        }
        Err(ReleaseError::Owned(p, got)) => panic!(
            "çerçeve {:#x}: sahibi {got}, bırakan {tag} (blok {phys:#x}, derece {order})",
            p * PAGE_SIZE
        ),
    }
}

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

    /// Boş liste düğümü tutarlı mı? (bağlantılar ve meta baytı)
    fn check_node(&self, node: *mut FreeNode, order: usize, what: &str) {
        let pfn = Self::pfn_of(node);
        let meta = if pfn < self.frame_count { unsafe { *self.meta.add(pfn) } } else { 0xFF };
        if meta != META_FREE_HEAD | order as u8 {
            panic!("çerçeve ayırıcı: {what}: {:#x} boş liste başı değil (meta {meta:#04x}, derece {order})", pfn * PAGE_SIZE);
        }
        let (prev, next) = unsafe { ((*node).prev, (*node).next) };
        let bad = (!prev.is_null() && unsafe { (*prev).next } != node)
            || (prev.is_null() && self.free_lists[order] != node)
            || (!next.is_null() && unsafe { (*next).prev } != node);
        if bad {
            panic!(
                "çerçeve ayırıcı: {what}: {:#x} düğümünün bağlantıları bozuk (önceki {prev:p}, sonraki {next:p}, derece {order})",
                pfn * PAGE_SIZE
            );
        }
    }

    unsafe fn remove(&mut self, pfn: usize, order: usize) {
        let node = Self::node(pfn);
        self.check_node(node, order, "çıkarma");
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
        // Tutarlılık: boş bloğun hiçbir sayfası ayrılmış/karantinada olmamalı.
        for p in pfn..pfn + (1 << found) {
            let m = unsafe { *self.meta.add(p) };
            if p != pfn && (m & META_ALLOC != 0 || m == META_QUAR) {
                BAD_ALLOC.store(p * PAGE_SIZE | m as usize, core::sync::atomic::Ordering::Relaxed);
                break;
            }
        }
        if FRAME_POISON && self.poison_ready {
            // Serbest bloğa (düğüm başlığı dışında) yazılmış mı?
            let base = phys_to_virt((pfn * PAGE_SIZE) as u64) as *const u64;
            let words = (PAGE_SIZE << found) / 8;
            for i in 2..words {
                let v = unsafe { *base.add(i) };
                if v != POISON_WORD {
                    POISONED.store(((pfn * PAGE_SIZE) as u64 + i as u64 * 8) as usize, core::sync::atomic::Ordering::Relaxed);
                    break;
                }
            }
        }
        // Büyük bloğu bölerek fazlasını alt derecelere geri koy.
        let mut o = found;
        while o > order {
            o -= 1;
            unsafe { self.push(pfn + (1 << o), o) };
        }
        unsafe {
            *self.meta.add(pfn) = META_ALLOC | order as u8;
            for p in pfn + 1..pfn + (1 << order) {
                *self.meta.add(p) = META_ALLOC;
            }
        }
        self.free_frames -= 1 << order;
        Some(pfn)
    }

    fn free(&mut self, mut pfn: usize, mut order: usize, checked: bool) -> bool {
        // Çift serbest bırakma: bloğun bir sayfası zaten boş. Bırakmayı atla;
        // çağıran kilidi bıraktıktan sonra çöker (yığın izi için).
        if checked {
            if pfn + (1 << order) > self.frame_count
                || (pfn..pfn + (1 << order)).any(|p| unsafe { *self.meta.add(p) } & META_ALLOC == 0)
            {
                return false;
            }
            for p in pfn..pfn + (1 << order) {
                unsafe { *self.meta.add(p) = 0 };
            }
        }
        if FRAME_POISON && self.poison_ready {
            let base = phys_to_virt((pfn * PAGE_SIZE) as u64) as *mut u64;
            for i in 0..(PAGE_SIZE << order) / 8 {
                unsafe { *base.add(i) = POISON_WORD };
            }
        }
        self.free_frames += 1 << order;
        // Kardeş blok da boşsa birleştir.
        while order < MAX_ORDER {
            let buddy = pfn ^ (1 << order);
            if !self.is_free_head(buddy, order) {
                break;
            }
            unsafe { self.remove(buddy, order) };
            if FRAME_POISON {
                // Birleşen bloğun düğüm başlığı da desenle örtülsün.
                let h = phys_to_virt((buddy * PAGE_SIZE) as u64) as *mut u64;
                unsafe {
                    *h = POISON_WORD;
                    *h.add(1) = POISON_WORD;
                }
            }
            pfn = pfn.min(buddy);
            order += 1;
        }
        unsafe { self.push(pfn, order) };
        true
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
            self.free(pfn, order, false);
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

/// Sahipli tek sayfa ayırır: sahip, ayırmayla aynı kilitli adımda yazılır
/// (arada başka bir yoldan bırakılamaz). İçerik sıfırlanır.
pub fn alloc_owned_zeroed(tag: u8) -> Option<u64> {
    let p = crate::arch::without_interrupts(|| {
        let mut a = ALLOCATOR.lock();
        let pfn = a.alloc(0)?;
        unsafe {
            let m = a.meta.add(pfn);
            *m = (*m & !0x30) | (tag & 3) << 4;
        }
        Some((pfn * PAGE_SIZE) as u64)
    })?;
    unsafe { ptr::write_bytes(phys_to_virt(p) as *mut u8, 0, PAGE_SIZE) };
    Some(p)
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

/// Hata ayıklama: çerçevenin sahibi (meta baytının 4..7. bitleri). Sahipli
/// çerçeve yalnızca `free_owned` ile bırakılabilir; başka yoldan bırakılırsa
/// (yanlış çerçeve) hemen çöker.
pub mod owner {
    pub const NONE: u8 = 0;
    pub const SLAB: u8 = 1;
    pub const PAGECACHE: u8 = 2;
}

fn owner_of(a: &BuddyAllocator, pfn: usize) -> u8 {
    if pfn < a.frame_count { (unsafe { *a.meta.add(pfn) } >> 4) & 3 } else { 0 }
}

/// Sahipli çerçeveyi bırakır (sahip denetlenir).
///
/// # Güvenlik
/// Bkz. [`free_order`].
pub unsafe fn free_owned(phys: u64, tag: u8) {
    release_or_panic(phys, 0, tag);
}

/// # Güvenlik
/// `phys` daha önce aynı `order` ile ayrılmış olmalı ve artık kullanılmamalıdır.
pub unsafe fn free_order(phys: u64, order: usize) {
    release_or_panic(phys, order, owner::NONE);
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
