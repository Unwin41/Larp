//! Takas (swap): bellek azalınca az kullanılan anonim kullanıcı sayfaları
//! diske yazılır, sayfa tablosu girdisine takas yuvası işlenir; süreç o
//! sayfaya dokununca sayfa hatası diskten geri okur.
//!
//! Takas alanı bir bölüm ya da ext2 üzerinde bir dosya olabilir; Linux'un
//! "SWAPSPACE2" başlığı kullanılır (`mkswap` aynı biçimi yazar). Dosya
//! alanında dosyanın blokları `swapon` sırasında eşlenir; dosya etkinken
//! yazılamaz ve kesilemez (ETXTBSY).
//!
//! Yazılmakta olan sayfalar *takas önbelleğinde* tutulur: sayfa tablosundan
//! kaldırılır ama çerçevesi G/Ç bitene kadar bırakılmaz. Bu sırada süreç
//! sayfaya dokunursa çerçeve geri eşlenir (`take_cached`), yazma boşa gider.
//!
//! Kilit sırası: adres alanı → `STATE`. G/Ç hiçbir kilit tutulmadan yapılır.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use larp_abi::errno::*;
use log::{info, warn};

use super::{PAGE_SIZE, frame, phys_to_virt};
use crate::block::{Disk, cache};
use crate::fs::{FileType, Inode, KResult};
use crate::sync::{IrqMutex, Mutex};
use crate::task::WaitQueue;

const PAGE: u64 = PAGE_SIZE as u64;
const MAX_AREAS: usize = 8;
const MAGIC_OFF: usize = PAGE_SIZE - 10;
const MAGIC: &[u8; 10] = b"SWAPSPACE2";

/// Takas alanının diskteki yerleşimi.
enum Layout {
    /// Bölüm: yuva `i`, `base + i * 4096`'da
    Linear { base: u64 },
    /// Dosya: her dosya sistemi bloğunun aygıttaki bayt konumu
    Blocks { bs: u64, offs: Vec<u64> },
}

pub struct Area {
    pub path: String,
    disk: Arc<Disk>,
    layout: Layout,
    /// Başlık dahil sayfa sayısı
    pages: u32,
    /// Dosya alanında dosyanın inode'u (kapanınca serbest bırakılır)
    file: Option<Arc<dyn Inode>>,
}

impl Area {
    /// Yuvanın aygıttaki parçaları: (bayt konumu, uzunluk).
    fn pieces(&self, slot: u32, mut f: impl FnMut(u64, usize, usize) -> KResult<()>) -> KResult<()> {
        match &self.layout {
            Layout::Linear { base } => f(base + slot as u64 * PAGE, 0, PAGE_SIZE),
            Layout::Blocks { bs, offs } => {
                let per = (PAGE / bs) as usize;
                let first = slot as usize * per;
                let mut k = 0;
                while k < per {
                    // Aygıtta ardışık blokları birleştir.
                    let start = offs[first + k];
                    let mut n = 1;
                    while k + n < per && offs[first + k + n] == start + n as u64 * bs {
                        n += 1;
                    }
                    f(start, k * *bs as usize, n * *bs as usize)?;
                    k += n;
                }
                Ok(())
            }
        }
    }

    fn read(&self, slot: u32, frame: u64) -> KResult<()> {
        let buf = unsafe { core::slice::from_raw_parts_mut(phys_to_virt(frame) as *mut u8, PAGE_SIZE) };
        self.pieces(slot, |off, at, len| cache::read_direct(&self.disk, off, &mut buf[at..at + len]))
    }

    fn write(&self, slot: u32, frame: u64) -> KResult<()> {
        let buf = unsafe { core::slice::from_raw_parts(phys_to_virt(frame) as *const u8, PAGE_SIZE) };
        self.pieces(slot, |off, at, len| cache::write_direct(&self.disk, off, &buf[at..at + len]))
    }
}

struct AreaState {
    area: Arc<Area>,
    bitmap: Vec<u64>,
    used: u32,
    next: u32,
    /// Kapatılıyor: yeni yuva verilmez
    closing: bool,
}

impl AreaState {
    fn alloc(&mut self) -> Option<u32> {
        let n = self.area.pages;
        if self.closing || self.used + 1 >= n {
            return None;
        }
        for i in 0..n {
            let s = (self.next + i) % n;
            let (w, b) = ((s / 64) as usize, s % 64);
            if self.bitmap[w] & (1 << b) == 0 {
                self.bitmap[w] |= 1 << b;
                self.used += 1;
                self.next = s + 1;
                return Some(s);
            }
        }
        None
    }

    fn free(&mut self, s: u32) {
        let (w, b) = ((s / 64) as usize, s % 64);
        if s != 0 && self.bitmap[w] & (1 << b) != 0 {
            self.bitmap[w] &= !(1 << b);
            self.used -= 1;
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum CState {
    /// Çerçeve diske yazılıyor; bitince çerçeve bırakılır
    Writing,
    /// Süreç sayfayı geri aldı; bitince yuva bırakılır
    Taken,
    /// Sayfa bu arada bırakıldı (munmap/çıkış); bitince ikisi de bırakılır
    Discarded,
}

struct State {
    areas: [Option<AreaState>; MAX_AREAS],
    cache: BTreeMap<u64, (u64, CState)>,
}

static STATE: IrqMutex<State> = IrqMutex::new(State {
    areas: [const { None }; MAX_AREAS],
    cache: BTreeMap::new(),
});
/// swapon/swapoff'u sıralar
static CONFIG: Mutex<()> = Mutex::new(());
static ENABLED: AtomicBool = AtomicBool::new(false);
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static WAKE: WaitQueue = WaitQueue::new();
static KICK: AtomicBool = AtomicBool::new(false);

fn split(id: u64) -> (usize, u32) {
    ((id >> 32) as usize, id as u32)
}

/// Etkin takas alanı var mı?
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Boş bir yuva ayırır (kimlik: alan << 32 | yuva).
pub fn alloc_slot() -> Option<u64> {
    let mut st = STATE.lock();
    for (i, a) in st.areas.iter_mut().enumerate() {
        if let Some(a) = a {
            if let Some(s) = a.alloc() {
                return Some((i as u64) << 32 | s as u64);
            }
        }
    }
    None
}

fn free_slot(st: &mut State, id: u64) {
    let (a, s) = split(id);
    if let Some(Some(area)) = st.areas.get_mut(a) {
        area.free(s);
    }
}

/// Sayfa tablosundan kaldırılan, yazılmayı bekleyen çerçeveyi kaydeder.
pub fn cache_insert(id: u64, frame: u64) {
    IN_FLIGHT.fetch_add(1, Ordering::Relaxed);
    STATE.lock().cache.insert(id, (frame, CState::Writing));
}

/// Yazılmakta olan sayfayı geri alır (süreç ona dokundu): çerçeveyi döner.
pub fn take_cached(id: u64) -> Option<u64> {
    let mut st = STATE.lock();
    let e = st.cache.get_mut(&id)?;
    if e.1 != CState::Writing {
        return None;
    }
    e.1 = CState::Taken;
    Some(e.0)
}

/// Sayfa tablosundaki takas girdisi kaldırıldı (bellek bırakıldı ya da
/// sayfa geri okundu): yuvayı serbest bırakır.
pub fn release(id: u64) {
    let mut st = STATE.lock();
    if let Some(e) = st.cache.get_mut(&id) {
        if e.1 == CState::Writing {
            e.1 = CState::Discarded;
        }
        return;
    }
    free_slot(&mut st, id);
}

/// Yazma bitti: takas önbelleği girdisini kapatır.
fn finish(id: u64) {
    let mut st = STATE.lock();
    let Some((frame, state)) = st.cache.remove(&id) else { return };
    IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
    match state {
        CState::Writing => unsafe { frame::free(frame) },
        CState::Taken => free_slot(&mut st, id),
        CState::Discarded => {
            free_slot(&mut st, id);
            unsafe { frame::free(frame) };
        }
    }
}

fn area(id: u64) -> Option<Arc<Area>> {
    let (a, _) = split(id);
    STATE.lock().areas.get(a)?.as_ref().map(|s| s.area.clone())
}

/// Yuvayı çerçeveye okur (uyur; kilit tutulmamalı).
pub fn read_page(id: u64, frame: u64) -> KResult<()> {
    let a = area(id).ok_or(EIO)?;
    a.read(split(id).1, frame)
}

/// Takas önbelleğindeki sayfaları diske yazar ve girdileri kapatır. Yazma
/// başarısız olan sayfalar için `restore(id, frame)` çağrılır (sayfa geri
/// eşlenmeli); hata durumunda yuva bozuk sayılıp kullanımda bırakılır.
pub fn write_out(list: &[(u64, u64)], mut restore: impl FnMut(u64, u64) -> bool) {
    for &(id, frame) in list {
        let ok = match area(id) {
            Some(a) => a.write(split(id).1, frame),
            None => Err(EIO),
        };
        if let Err(e) = ok {
            warn!("takas: yuva {id:#x} yazılamadı ({e})");
            let back = {
                let mut st = STATE.lock();
                match st.cache.get_mut(&id) {
                    Some(e) if e.1 == CState::Writing => {
                        e.1 = CState::Taken;
                        true
                    }
                    _ => false,
                }
            };
            if back && !restore(id, frame) {
                // Geri eşlenemedi (bölge kaldırılmış): çerçeve bırakılabilir.
                let mut st = STATE.lock();
                if let Some(e) = st.cache.get_mut(&id) {
                    e.1 = CState::Discarded;
                }
            }
        }
        finish(id);
    }
}

/// (toplam, boş) bayt.
pub fn stats() -> (u64, u64) {
    let st = STATE.lock();
    let mut total = 0;
    let mut free = 0;
    for a in st.areas.iter().flatten() {
        let usable = a.area.pages as u64 - 1;
        total += usable * PAGE;
        free += (usable - (a.used as u64)) * PAGE;
    }
    (total, free)
}

/// /proc/takas
pub fn report() -> String {
    let st = STATE.lock();
    let mut s = String::from("Alan                     Tür      Boyut      Kullanılan\n");
    for a in st.areas.iter().flatten() {
        let kind = if matches!(a.area.layout, Layout::Linear { .. }) { "bölüm" } else { "dosya" };
        let _ = writeln!(
            s,
            "{:<24} {:<8} {:>10} {:>10}{}",
            a.area.path,
            kind,
            alloc::format!("{}", crate::util::Bytes((a.area.pages as u64 - 1) * PAGE)),
            alloc::format!("{}", crate::util::Bytes(a.used as u64 * PAGE)),
            if a.closing { " (kapanıyor)" } else { "" }
        );
    }
    s
}

/// Bu fiziksel aygıtın bir bölümü takas olarak kullanılıyor mu?
pub fn disk_in_use(dev_id: usize) -> bool {
    STATE.lock().areas.iter().flatten().any(|a| a.area.disk.dev_id == dev_id && a.area.file.is_none())
}

/// Bu bölüm takas olarak kullanılıyor mu?
pub fn partition_in_use(name: &str) -> bool {
    STATE.lock().areas.iter().flatten().any(|a| a.area.disk.name == name && a.area.file.is_none())
}

// ───────────────────────── swapon / swapoff ─────────────────────────

/// Başlığı doğrular; kullanılabilir sayfa sayısını (başlık dahil) döner.
fn parse_header(page: &[u8], max_pages: u64) -> KResult<u32> {
    if &page[MAGIC_OFF..] != MAGIC {
        return Err(EINVAL);
    }
    let version = u32::from_le_bytes(page[1024..1028].try_into().unwrap());
    let last = u32::from_le_bytes(page[1028..1032].try_into().unwrap()) as u64;
    if version != 1 || last < 2 {
        return Err(EINVAL);
    }
    Ok((last + 1).min(max_pages).min(u32::MAX as u64) as u32)
}

pub fn swapon(path: &str) -> KResult<()> {
    let _cfg = CONFIG.lock();
    let path = crate::fs::path::normalize("/", path);
    if STATE.lock().areas.iter().flatten().any(|a| a.area.path == path) {
        return Err(EBUSY);
    }
    let mut header = vec![0u8; PAGE_SIZE];
    let area = if let Some(name) = path.strip_prefix("/dev/") {
        let disk = crate::block::find(name).ok_or(ENODEV)?;
        if crate::fs::mounts().iter().any(|m| m.source == disk.name) {
            return Err(EBUSY);
        }
        cache::read_direct(&disk, 0, &mut header)?;
        let pages = parse_header(&header, disk.size / PAGE)?;
        Area {
            path: path.clone(),
            disk,
            layout: Layout::Linear { base: 0 },
            pages,
            file: None,
        }
    } else {
        let inode = crate::fs::resolve(&path)?;
        if inode.kind() != FileType::File {
            return Err(EINVAL);
        }
        if inode.read_at(0, &mut header, false)? != PAGE_SIZE {
            return Err(EINVAL);
        }
        let size = inode.stat().size;
        let pages = parse_header(&header, size / PAGE)?;
        let (disk, bs, offs) = inode.swap_map((pages as u64 * PAGE).min(size))?;
        Area {
            path: path.clone(),
            disk,
            layout: Layout::Blocks { bs: bs as u64, offs },
            pages,
            file: Some(inode),
        }
    };
    let release_file = |a: &Area| {
        if let Some(f) = &a.file {
            f.swap_release();
        }
    };
    let area = Arc::new(area);
    let words = (area.pages as usize).div_ceil(64);
    let mut bitmap = vec![0u64; words];
    bitmap[0] = 1; // yuva 0: başlık
    // Son sözcükte alanın dışındaki bitler dolu sayılır.
    for s in area.pages..(words as u32 * 64) {
        bitmap[(s / 64) as usize] |= 1 << (s % 64);
    }
    {
        let mut st = STATE.lock();
        let Some(slot) = st.areas.iter().position(Option::is_none) else {
            drop(st);
            release_file(&area);
            return Err(ENOSPC);
        };
        st.areas[slot] = Some(AreaState {
            area: area.clone(),
            bitmap,
            used: 0,
            next: 1,
            closing: false,
        });
    }
    ENABLED.store(true, Ordering::Release);
    static STARTED: AtomicBool = AtomicBool::new(false);
    if !STARTED.swap(true, Ordering::AcqRel) {
        crate::task::spawn("kswapd", kswapd);
    }
    info!(
        "takas        : {} etkin ({})",
        path,
        crate::util::Bytes((area.pages as u64 - 1) * PAGE)
    );
    Ok(())
}

pub fn swapoff(path: &str) -> KResult<()> {
    let _cfg = CONFIG.lock();
    let path = crate::fs::path::normalize("/", path);
    let idx = {
        let mut st = STATE.lock();
        let idx = st
            .areas
            .iter()
            .position(|a| a.as_ref().is_some_and(|a| a.area.path == path))
            .ok_or(EINVAL)?;
        st.areas[idx].as_mut().unwrap().closing = true;
        idx
    };
    // Bütün süreçlerin bu alandaki sayfalarını geri oku.
    let r = crate::proc::swap_in_area(idx as u64);
    // Yazılmakta olanların bitmesini bekle.
    let start = crate::time::uptime_ms();
    while STATE.lock().cache.keys().any(|&id| split(id).0 == idx) {
        if crate::time::uptime_ms() - start > 10_000 {
            break;
        }
        crate::task::sleep_ms(5);
    }
    let mut st = STATE.lock();
    let a = st.areas[idx].as_mut().unwrap();
    if r.is_err() || a.used > 0 {
        a.closing = false;
        let used = a.used;
        drop(st);
        warn!("takas: {path} kapatılamadı ({used} sayfa hâlâ kullanımda)");
        return Err(r.err().unwrap_or(ENOMEM));
    }
    let area = st.areas[idx].take().unwrap().area;
    let any = st.areas.iter().any(Option::is_some);
    drop(st);
    ENABLED.store(any, Ordering::Release);
    if let Some(f) = &area.file {
        f.swap_release();
    }
    info!("takas        : {path} kapatıldı");
    Ok(())
}

/// Kapanışta: takas dosyalarının kilitlerini bırak (veri zaten anlamsız).
pub fn shutdown() {
    let mut st = STATE.lock();
    let files: Vec<Arc<dyn Inode>> = st
        .areas
        .iter_mut()
        .filter_map(|a| {
            let f = a.as_ref()?.area.file.clone();
            if let Some(a) = a.as_mut() {
                a.closing = true;
            }
            f
        })
        .collect();
    drop(st);
    for f in files {
        f.swap_release();
    }
}

// ───────────────────────── kswapd ─────────────────────────

/// Kullanıcı sayfaları ve dosya önbelleği bu düzeyin altına inemez: kalan
/// bellek çekirdeğindir (yığın, sürücü arabellekleri, takas G/Ç'si).
pub fn min_free() -> u64 {
    let s = frame::stats();
    (s.total_bytes / 64).max(2 << 20)
}

/// Kullanıcıya (ya da önbelleğe) bir sayfa daha verilebilir mi?
pub fn can_alloc_user() -> bool {
    let s = frame::stats();
    s.free_bytes >= (s.total_bytes / 64).max(2 << 20)
}

/// Bu düzeyin altında boş bellek varsa takas başlar.
fn low_water() -> u64 {
    let s = frame::stats();
    (s.total_bytes / 16).max(8 << 20)
}

fn free_bytes() -> u64 {
    frame::stats().free_bytes
}

pub fn wake() {
    KICK.store(true, Ordering::Release);
    WAKE.wake_all();
}

/// Belleği boşaltmayı dener: önce dosya önbelleği, sonra takas. Uyunabilen
/// bağlamdan (kesmeler açık) çağrılmalı. Bırakılan sayfa sayısını döner.
pub fn reclaim_sync(pages: usize) -> usize {
    if !crate::arch::interrupts::are_enabled() {
        return 0;
    }
    let mut freed = crate::fs::pagecache::shrink(pages);
    if freed < pages && enabled() {
        freed += crate::proc::swap_out(pages - freed);
    }
    freed
}

fn kswapd() {
    loop {
        let _ = WAKE.wait_until_timeout_uninterruptible(|| KICK.load(Ordering::Acquire), 250_000_000);
        KICK.store(false, Ordering::Release);
        if !enabled() {
            continue;
        }
        let low = low_water();
        let mut rounds = 0;
        while free_bytes() < low * 2 && rounds < 64 {
            rounds += 1;
            // Önce önbellek: temiz sayfalar G/Ç'siz bırakılır.
            let mut n = 0;
            if crate::fs::pagecache::cached_pages() > 0 {
                n += crate::fs::pagecache::shrink(256);
            }
            if free_bytes() < low {
                n += crate::proc::swap_out(128);
            }
            if n == 0 {
                break;
            }
        }
    }
}
