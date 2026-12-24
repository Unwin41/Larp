//! Dosya sayfa önbelleği.
//!
//! Disk üzerindeki dosya sistemleri (ext2) dosya içeriğini 4 KiB'lık
//! sayfalarda tutar: okumalar ardışık erişimde ileri okumayla (readahead)
//! büyük parçalar halinde yapılır, yazmalar sayfada kirli olarak bekler ve
//! arka planda (5 saniyede bir, `sync`'te, tahliyede) diske yazılır.
//!
//! Sayfalar inode'a aittir ([`Pages`]); bu modül çerçeveleri, genel sayacı,
//! sınırları ve arka plan görevini (`kpaged`) yönetir. Dosya sistemleri
//! [`register`] ile yazma ve küçültme işlevlerini kaydeder.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crate::mm::{PAGE_SIZE, frame, phys_to_virt};
use crate::sync::IrqMutex;
use crate::task::WaitQueue;

pub const PAGE: usize = PAGE_SIZE;

static CACHED: AtomicUsize = AtomicUsize::new(0);
static DIRTY_HINT: AtomicBool = AtomicBool::new(false);
static STAMP: AtomicU64 = AtomicU64::new(1);
static WAKE: WaitQueue = WaitQueue::new();
static KICK: AtomicBool = AtomicBool::new(false);

/// Önbellekteki bir dosya sayfası.
pub struct CPage {
    frame: u64,
    /// Hata ayıklama: `frame ^ CHECK` (düğüm belleği bozulursa yakalanır)
    check: u64,
    pub dirty: bool,
    pub stamp: u64,
    /// Hata ayıklama: girdinin ait olduğu harita
    map_id: u64,
}

const CHECK: u64 = 0x5A17_C0DE_5A17_C0DE;

impl CPage {
    fn new(frame: u64, map_id: u64) -> CPage {
        CPage { frame, check: frame ^ CHECK, dirty: false, stamp: STAMP.fetch_add(1, Ordering::Relaxed), map_id }
    }
    /// Girdinin bozulmadığını denetler; bozulmuşsa çevresini döküp çöker.
    fn verify(&self) -> u64 {
        if self.frame ^ self.check != CHECK {
            let at = self as *const CPage as *const u64;
            let mut dump = alloc::string::String::new();
            for i in -8isize..12 {
                let v = unsafe { core::ptr::read_volatile(at.offset(i)) };
                let _ = core::fmt::Write::write_fmt(&mut dump, format_args!("\n  {:+4}: {v:#018x}", i * 8));
            }
            panic!("sayfa önbelleği girdisi bozuk ({at:p}): çerçeve {:#x}, denetim {:#x}{dump}", self.frame, self.check);
        }
        self.frame
    }
    pub fn data(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(phys_to_virt(self.verify()) as *const u8, PAGE) }
    }
    pub fn data_mut(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(phys_to_virt(self.verify()) as *mut u8, PAGE) }
    }
    pub fn touch(&mut self) {
        self.stamp = STAMP.fetch_add(1, Ordering::Relaxed);
    }
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
        DIRTY_HINT.store(true, Ordering::Relaxed);
    }
}

/// Bir dosyanın önbellekteki sayfaları (sayfa numarası → sayfa).
#[derive(Default)]
pub struct Pages {
    map: BTreeMap<u64, CPage>,
    /// Hata ayıklama: harita kimliği (ilk eklemede verilir)
    id: u64,
}

static MAP_IDS: AtomicU64 = AtomicU64::new(1);

impl Pages {
    pub const fn new() -> Self {
        Pages { map: BTreeMap::new(), id: 0 }
    }

    fn own(&self, p: &CPage, k: u64) {
        if p.map_id != self.id {
            panic!("sayfa önbelleği: sayfa {k} (çerçeve {:#x}) harita {} içinde ama sahibi {}", p.frame, self.id, p.map_id);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn contains(&self, idx: u64) -> bool {
        self.map.contains_key(&idx)
    }

    /// LRU damgasını değiştirmeden erişim (geri yazma için).
    pub fn peek(&self, idx: u64) -> Option<&CPage> {
        self.map.get(&idx)
    }

    pub fn peek_mut(&mut self, idx: u64) -> Option<&mut CPage> {
        self.map.get_mut(&idx)
    }

    /// En son erişim damgası (inode'ların LRU sırası için).
    pub fn last_use(&self) -> u64 {
        self.map.values().map(|p| p.stamp).max().unwrap_or(0)
    }

    pub fn get(&mut self, idx: u64) -> Option<&mut CPage> {
        let p = self.map.get_mut(&idx)?;
        p.touch();
        Some(p)
    }

    /// Yeni (sıfırlanmış) sayfa ekler. Bellek yoksa `None`.
    pub fn insert_zeroed(&mut self, idx: u64) -> Option<&mut CPage> {
        if !self.map.contains_key(&idx) {
            let frame = frame::alloc_owned_zeroed(frame::owner::PAGECACHE)?;
            if self.id == 0 {
                self.id = MAP_IDS.fetch_add(1, Ordering::Relaxed);
            }
            CACHED.fetch_add(1, Ordering::Relaxed);
            if over_limit() {
                wake();
            }
            self.map.insert(idx, CPage::new(frame, self.id));
        }
        self.map.get_mut(&idx)
    }

    /// Sayfayı (kirli olsa da) atar.
    pub fn remove(&mut self, idx: u64) {
        if let Some(p) = self.map.remove(&idx) {
            self.own(&p, idx);
            unsafe { frame::free_owned(p.verify(), frame::owner::PAGECACHE) };
            CACHED.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// `from` ve sonrasındaki sayfaları atar (kesme).
    pub fn remove_from(&mut self, from: u64) {
        let keys: Vec<u64> = self.map.range(from..).map(|(k, _)| *k).collect();
        for k in keys {
            self.remove(k);
        }
    }

    pub fn clear(&mut self) {
        self.remove_from(0);
    }

    pub fn dirty_indices(&self) -> Vec<u64> {
        self.map
            .iter()
            .filter(|(_, p)| {
                p.verify();
                p.dirty
            })
            .map(|(k, _)| *k)
            .collect()
    }

    pub fn has_dirty(&self) -> bool {
        self.map.values().any(|p| p.dirty)
    }

    /// En çok `n` temiz sayfayı atar. Bellek tükenmişken de çalışır: hiç
    /// bellek ayırmaz (inode'lar zaten LRU sırasıyla seçilir).
    pub fn drop_clean(&mut self, n: usize) -> usize {
        self.drop_clean_except(n, 1, 0)
    }

    /// [`Pages::drop_clean`] gibi, ama `[lo, hi]` aralığındaki sayfalara
    /// dokunmaz (boş aralık için `lo > hi`).
    pub fn drop_clean_except(&mut self, n: usize, lo: u64, hi: u64) -> usize {
        let mut freed = 0;
        let id = self.id;
        self.map.retain(|&k, p| {
            if lo <= k && k <= hi {
                return true;
            }
            if p.map_id != id {
                panic!("sayfa önbelleği: sayfa {k} (çerçeve {:#x}) harita {} içinde ama sahibi {} ({:p})", p.frame, id, p.map_id, p);
            }
            if freed < n && !p.dirty {
                unsafe { frame::free_owned(p.verify(), frame::owner::PAGECACHE) };
                freed += 1;
                false
            } else {
                true
            }
        });
        CACHED.fetch_sub(freed, Ordering::Relaxed);
        freed
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Önbellekteki toplam sayfa sayısı.
pub fn cached_pages() -> usize {
    CACHED.load(Ordering::Relaxed)
}

/// Önbelleğin üst sınırı: toplam belleğin yarısı.
fn limit_pages() -> usize {
    ((frame::stats().total_bytes / PAGE as u64 / 2) as usize).max(1024)
}

pub fn over_limit() -> bool {
    cached_pages() > limit_pages()
}

/// Boş bellek toplamın %10'unun altında mı? (arka planda küçült)
fn memory_low() -> bool {
    let s = frame::stats();
    s.free_bytes < s.total_bytes / 10
}

/// Boş bellek ayrılmış yedeğin altında mı? Yedek, çekirdeğin (yığın,
/// sürücüler) bellek bulabilmesi için önbellek ve kullanıcı sayfalarına
/// bırakılmaz: altına inilince önce önbellek küçültülür.
pub fn below_reserve() -> bool {
    let s = frame::stats();
    s.free_bytes < (s.total_bytes / 32).max(4 << 20)
}

pub fn wake() {
    KICK.store(true, Ordering::Release);
    WAKE.wake_all();
}

struct Hooks {
    /// Kirli sayfaları yazar
    writeback: Vec<fn()>,
    /// En eski `n` sayfayı bırakmaya çalışır, bırakılan sayısını döner
    shrink: Vec<fn(usize) -> usize>,
}

static HOOKS: IrqMutex<Hooks> = IrqMutex::new(Hooks {
    writeback: Vec::new(),
    shrink: Vec::new(),
});

/// Bir dosya sistemi türünün geri yazma ve küçültme işlevlerini kaydeder.
pub fn register(writeback: fn(), shrink: fn(usize) -> usize) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    {
        let mut h = HOOKS.lock();
        h.writeback.push(writeback);
        h.shrink.push(shrink);
    }
    if !STARTED.swap(true, Ordering::AcqRel) {
        crate::task::spawn("kpaged", kpaged);
    }
}

/// Bütün kirli sayfaları diske yazar (`sync`).
pub fn writeback_all() {
    let hooks: Vec<fn()> = HOOKS.lock().writeback.clone();
    DIRTY_HINT.store(false, Ordering::Relaxed);
    for f in hooks {
        f();
    }
}

/// Bellek ayırma başarısız olduğunda çağrılır: önbellekten sayfa bırakır.
/// Yalnızca uyunabilen bağlamda (kesmeler açık) çalışır; bir şey
/// bırakıldıysa `true` (ayırma yeniden denenebilir).
pub fn reclaim() -> bool {
    if !crate::arch::interrupts::are_enabled() || cached_pages() == 0 {
        return false;
    }
    wake();
    shrink(512) > 0
}

/// Önbelleği `n` sayfa kadar küçültür.
pub fn shrink(n: usize) -> usize {
    let hooks: Vec<fn(usize) -> usize> = HOOKS.lock().shrink.clone();
    let mut freed = 0;
    for f in hooks {
        if freed >= n {
            break;
        }
        freed += f(n - freed);
    }
    freed
}

/// Arka plan görevi: kirli sayfaları düzenli yazar, sınır aşılınca ya da
/// bellek azalınca en eski sayfaları bırakır.
fn kpaged() {
    let mut last_flush = crate::time::uptime_ms();
    loop {
        let _ = WAKE.wait_until_timeout_uninterruptible(|| KICK.load(Ordering::Acquire), 250_000_000);
        KICK.store(false, Ordering::Release);
        if over_limit() || memory_low() {
            let excess = cached_pages().saturating_sub(limit_pages());
            let target = excess.max(cached_pages() / 8).max(64);
            shrink(target);
        }
        let now = crate::time::uptime_ms();
        if now - last_flush >= 5000 {
            last_flush = now;
            if DIRTY_HINT.load(Ordering::Relaxed) {
                writeback_all();
            }
        }
    }
}
