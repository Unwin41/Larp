//! Süreçler: adres alanı, dosya tanımlayıcıları, program yükleme, sonlanma.
//!
//! Kullanıcı adres alanı düzeni:
//!
//! | Aralık | Kullanım |
//! |---|---|
//! | `0x0040_0000…` | program (ELF segmentleri) |
//! | `0x1000_0000_0000…` | `mmap` bölgeleri |
//! | `0x7fff_ff00_0000…0x7fff_ffff_f000` | yığın (8 MiB, talep üzerine) |

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU64, Ordering};

use larp_abi::{errno::*, open};
use log::debug;

use crate::arch::interrupts::{self, TrapFrame};
use crate::fs::{self, File, KResult};
use crate::mm::paging::{PageFlags, PageTable};
use crate::mm::{self, PAGE_SIZE, frame};
use crate::sync::{IrqMutex, Mutex, WaitQueue};
use crate::task::{self, Thread};

pub const USER_END: u64 = 0x0000_8000_0000_0000;
pub const STACK_TOP: u64 = 0x7fff_ffff_f000;
pub const STACK_SIZE: u64 = 8 * 1024 * 1024;
pub const MMAP_BASE: u64 = 0x1000_0000_0000;

/// ASLR aralıkları (sayfa sayısı olarak). Konumdan bağımsız programlar
/// `PIE_BASE + [0, 2^28)` sayfa, mmap alanı `MMAP_BASE + [0, 2^28)` sayfa,
/// yığının tepesi `STACK_TOP - [0, 2^16)` sayfa kaydırılır.
const PIE_BASE: u64 = 0x10_0000_0000;
const PIE_RANDOM_PAGES: u64 = 1 << 28;
const MMAP_RANDOM_PAGES: u64 = 1 << 28;
const STACK_RANDOM_PAGES: u64 = 1 << 16;

/// mmap alanının sonu: en alttaki olası yığının ve koruma boşluğunun altı
const MMAP_END: u64 = STACK_TOP - STACK_RANDOM_PAGES * PAGE_SIZE as u64 - STACK_SIZE - (1 << 20);

/// Bir süreç görüntüsünün rastgele yerleşimi.
#[derive(Clone, Copy)]
struct Layout {
    bias: u64,
    stack_top: u64,
    mmap_base: u64,
    /// Yığın göstericisinin sayfa içi kaydırması (16 baytın katı, < 2 KiB)
    sp_offset: u64,
}

impl Layout {
    fn random(pie: bool) -> Layout {
        if !ASLR.load(Ordering::Relaxed) {
            return Layout { bias: 0, stack_top: STACK_TOP, mmap_base: MMAP_BASE, sp_offset: 0 };
        }
        let r = crate::fs::devfs::random_u64;
        let page = PAGE_SIZE as u64;
        Layout {
            bias: if pie { PIE_BASE + (r() % PIE_RANDOM_PAGES) * page } else { 0 },
            stack_top: STACK_TOP - (r() % STACK_RANDOM_PAGES) * page,
            mmap_base: MMAP_BASE + (r() % MMAP_RANDOM_PAGES) * page,
            sp_offset: (r() % 128) * 16,
        }
    }
}

/// Adres alanı rastgeleleştirmesi açık mı (`aslr=0` çekirdek parametresiyle
/// kapatılabilir; hata ayıklarken adresleri sabit tutmak için).
pub static ASLR: AtomicBool = AtomicBool::new(true);
pub const MAX_FDS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionKind {
    /// Sıfırlanmış, ilk erişimde ayrılan bellek.
    Anonymous,
    /// Paylaşılan bellek nesnesi (`Region::shm`); sayfalar ilk erişimde eşlenir.
    Shared,
    /// Önceden eşlenmiş (ELF segmentleri).
    Mapped,
    /// Aygıt belleği (framebuffer).
    Device,
}

#[derive(Clone)]
pub struct Region {
    pub start: u64,
    pub end: u64,
    pub flags: PageFlags,
    pub kind: RegionKind,
    /// `Shared` bölgelerde nesne ve bölge başının nesnedeki sayfa konumu
    pub shm: Option<(Arc<crate::shm::ShmObject>, u64)>,
}

pub struct AddressSpace {
    pub pt: PageTable,
    pub regions: Vec<Region>,
    mmap_next: u64,
    /// Ayrılmış (eşlenmiş) sayfa sayısı.
    pub resident_pages: u64,
}

/// `fault_in` sonucu
enum Fault {
    Done,
    /// Geçersiz adres ya da izin
    Bad,
    /// Bellek yetmedi
    NoMem,
    /// Sayfa takasta: diskten okunmalı (kilit bırakılarak)
    SwapIn(u64),
}

impl AddressSpace {
    fn region_for(&self, addr: u64) -> Option<&Region> {
        self.regions
            .iter()
            .find(|r| addr >= r.start && addr < r.end)
    }

    /// mmap alanından `len` baytlık (sayfa katı) adres aralığı ayırır.
    fn reserve(&mut self, len: u64) -> KResult<u64> {
        let start = self.mmap_next;
        let end = start.checked_add(len).filter(|&e| e <= MMAP_END).ok_or(ENOMEM)?;
        self.mmap_next = end + PAGE_SIZE as u64; // bölgeler arasında koruma sayfası
        Ok(start)
    }

    /// Bir sayfanın eşlenmiş olmasını sağlar (talep üzerine sayfalama).
    /// Uyumaz: takastaki sayfa için `SwapIn` döner.
    fn fault_in(&mut self, addr: u64) -> Fault {
        let page = addr & !(PAGE_SIZE as u64 - 1);
        if self.pt.translate(page).is_some() {
            return Fault::Done;
        }
        let Some(r) = self.region_for(addr) else {
            return Fault::Bad;
        };
        let (kind, flags, start) = (r.kind, r.flags, r.start);
        if kind == RegionKind::Shared {
            let Some((obj, first)) = &r.shm else { return Fault::Bad };
            let idx = first + (page - start) / PAGE_SIZE as u64;
            let Ok(phys) = obj.frame_at(idx) else { return Fault::NoMem };
            return match self.pt.map(page, phys, flags | PageFlags::USER | PageFlags::SHARED) {
                Ok(()) => Fault::Done,
                Err(_) => Fault::NoMem,
            };
        }
        if kind != RegionKind::Anonymous {
            return Fault::Bad;
        }
        if let Some(id) = self.pt.raw_entry(page).and_then(mm::paging::swap_id) {
            // Henüz yazılmakta olan sayfa: çerçeveyi geri al.
            if let Some(phys) = mm::swap::take_cached(id) {
                self.pt.set_raw(page, phys | (flags | PageFlags::USER | PageFlags::PRESENT).0);
                self.resident_pages += 1;
                return Fault::Done;
            }
            return Fault::SwapIn(id);
        }
        // Çekirdeğin yedeğine dokunma: önce bellek boşaltılmalı.
        if !mm::swap::can_alloc_user() {
            return Fault::NoMem;
        }
        let Some(phys) = frame::alloc_zeroed() else {
            return Fault::NoMem;
        };
        if self.pt.map(page, phys, flags | PageFlags::USER).is_err() {
            unsafe { frame::free(phys) };
            return Fault::NoMem;
        }
        self.resident_pages += 1;
        Fault::Done
    }
}

impl AddressSpace {
    /// Yedek denetimi olmadan anonim sayfa ayırır (boşaltma başarısız
    /// olduğunda son çare).
    fn fault_in_force(&mut self, addr: u64) -> Option<()> {
        let page = addr & !(PAGE_SIZE as u64 - 1);
        let r = self.region_for(addr)?;
        if r.kind != RegionKind::Anonymous || self.pt.raw_entry(page).and_then(mm::paging::swap_id).is_some() {
            return None;
        }
        let flags = r.flags;
        if self.pt.translate(page).is_some() {
            return Some(());
        }
        let phys = frame::alloc_zeroed()?;
        if self.pt.map(page, phys, flags | PageFlags::USER).is_err() {
            unsafe { frame::free(phys) };
            return None;
        }
        self.resident_pages += 1;
        Some(())
    }
}

/// Sayfayı hazırlar: gerekirse bellek boşaltır, takastan okur. `sleepable`
/// değilse (kesmeler kapalı bağlam) yalnızca uyumadan yapılabilenler denenir.
fn ensure_page(p: &Process, addr: u64, write: bool, sleepable: bool) -> bool {
    for _ in 0..16 {
        let r = {
            let mut a = p.aspace.lock();
            if let Some(r) = a.region_for(addr) {
                if write && !r.flags.contains(PageFlags::WRITABLE) {
                    return false;
                }
            }
            a.fault_in(addr)
        };
        match r {
            Fault::Done => return true,
            Fault::Bad => return false,
            Fault::NoMem => {
                if !sleepable || mm::swap::reclaim_sync(32) == 0 {
                    // Boşaltılacak bir şey kalmadı: yedeğin yarısına kadar
                    // kullanıcıya verilir, sonrası bellek yetersizliği.
                    if !sleepable || frame::stats().free_bytes < mm::swap::min_free() / 2 {
                        return false;
                    }
                    let mut a = p.aspace.lock();
                    return match a.fault_in_force(addr) {
                        Some(()) => true,
                        None => false,
                    };
                }
            }
            Fault::SwapIn(id) => {
                if !sleepable || !swap_in(p, addr, id) {
                    return false;
                }
            }
        }
    }
    false
}

/// Takastaki sayfayı diskten okuyup eşler (uyur; kilit tutulmamalı).
/// Başarısızlıkta `false` (G/Ç hatası ya da bellek yok).
fn swap_in(p: &Process, addr: u64, id: u64) -> bool {
    let page = addr & !(PAGE_SIZE as u64 - 1);
    if !mm::swap::can_alloc_user() {
        mm::swap::reclaim_sync(32);
    }
    let phys = match frame::alloc() {
        Some(f) => f,
        None => return false,
    };
    if let Err(e) = mm::swap::read_page(id, phys) {
        log::warn!("takas: yuva {id:#x} okunamadı ({e})");
        unsafe { frame::free(phys) };
        return false;
    }
    let mut a = p.aspace.lock();
    let flags = match a.region_for(page) {
        Some(r) if r.kind == RegionKind::Anonymous => r.flags,
        _ => {
            drop(a);
            unsafe { frame::free(phys) };
            return true; // bölge kaldırılmış: yeniden denemede hata
        }
    };
    if a.pt.raw_entry(page).and_then(mm::paging::swap_id) == Some(id) {
        a.pt.set_raw(page, phys | (flags | PageFlags::USER | PageFlags::PRESENT).0);
        a.resident_pages += 1;
        mm::swap::release(id);
    } else {
        // Başka bir iş parçacığı bu arada okudu.
        drop(a);
        unsafe { frame::free(phys) };
    }
    true
}

static SWAP_CURSOR: AtomicU64 = AtomicU64::new(0);

/// Az kullanılan anonim sayfaları takasa yazar (saat algoritması: erişildi
/// biti olan sayfa ilk turda atlanır). Yazılan sayfa sayısını döner.
/// Uyunabilen bağlamdan çağrılmalı.
pub fn swap_out(target: usize) -> usize {
    if !mm::swap::enabled() || target == 0 || !interrupts::are_enabled() {
        return 0;
    }
    let mut procs = all();
    let cursor = SWAP_CURSOR.load(Ordering::Relaxed);
    procs.sort_by_key(|p| (p.pid <= cursor, p.pid));
    // (süreç, sayfa, çerçeve, yuva)
    let mut victims: Vec<(Arc<Process>, u64, u64, u64)> = Vec::new();
    if victims.try_reserve_exact(target).is_err() {
        return 0;
    }
    let mut out_of_slots = false;
    'passes: for pass in 0..2 {
        for p in &procs {
            if victims.len() >= target || out_of_slots {
                break 'passes;
            }
            let mut a = p.aspace.lock();
            let mut i = 0;
            while i < a.regions.len() && victims.len() < target {
                let (start, end, kind) = (a.regions[i].start, a.regions[i].end, a.regions[i].kind);
                i += 1;
                if kind != RegionKind::Anonymous {
                    continue;
                }
                let mut page = start;
                while page < end && victims.len() < target {
                    let Some(e) = a.pt.raw_entry(page) else {
                        // Sayfa tablosu yok: sonraki 2 MiB'a atla.
                        page = (page | 0x1F_FFFF) + 1;
                        continue;
                    };
                    let cur = page;
                    page += PAGE_SIZE as u64;
                    if e & 1 == 0 || e & (PageFlags::SHARED.0 | PageFlags::DEVICE.0) != 0 {
                        continue;
                    }
                    if a.pt.test_and_clear_accessed(cur) && pass == 0 {
                        continue;
                    }
                    let Some(id) = mm::swap::alloc_slot() else {
                        out_of_slots = true;
                        break;
                    };
                    let phys = e & mm::paging::ADDR_MASK;
                    mm::swap::cache_insert(id, phys);
                    a.pt.set_raw(cur, mm::paging::swap_entry(id));
                    a.resident_pages = a.resident_pages.saturating_sub(1);
                    victims.push((p.clone(), cur, phys, id));
                }
                if out_of_slots {
                    break;
                }
            }
            drop(a);
            SWAP_CURSOR.store(p.pid, Ordering::Relaxed);
        }
    }
    if victims.is_empty() {
        return 0;
    }
    // Eski TLB girdileri temizlenmeden çerçeveler diske yazılıp bırakılmamalı.
    crate::arch::without_interrupts(|| unsafe {
        crate::arch::cpu::write_cr3(crate::arch::cpu::read_cr3());
    });
    crate::smp::tlb_shootdown();
    let list: Vec<(u64, u64)> = victims.iter().map(|v| (v.3, v.2)).collect();
    mm::swap::write_out(&list, |id, phys| {
        let Some((p, page, _, _)) = victims.iter().find(|v| v.3 == id) else { return false };
        let mut a = p.aspace.lock();
        let Some(flags) = a.region_for(*page).map(|r| r.flags) else { return false };
        if a.pt.raw_entry(*page).and_then(mm::paging::swap_id) != Some(id) {
            return false;
        }
        a.pt.set_raw(*page, phys | (flags | PageFlags::USER | PageFlags::PRESENT).0);
        a.resident_pages += 1;
        true
    });
    victims.len()
}

/// `swapoff`: bu alandaki bütün sayfaları belleğe geri okur.
pub fn swap_in_area(area: u64) -> KResult<()> {
    for p in all() {
        loop {
            let list: Vec<u64> = {
                let a = p.aspace.lock();
                let mut v = Vec::new();
                'regions: for r in a.regions.iter().filter(|r| r.kind == RegionKind::Anonymous) {
                    let mut page = r.start;
                    while page < r.end {
                        let Some(e) = a.pt.raw_entry(page) else {
                            page = (page | 0x1F_FFFF) + 1;
                            continue;
                        };
                        if mm::paging::swap_id(e).is_some_and(|id| id >> 32 == area) {
                            v.push(page);
                            if v.len() >= 256 {
                                break 'regions;
                            }
                        }
                        page += PAGE_SIZE as u64;
                    }
                }
                v
            };
            if list.is_empty() {
                break;
            }
            for page in list {
                if !ensure_page(&p, page, false, true) {
                    return Err(ENOMEM);
                }
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum ProcState {
    Running = 1,
    Zombie = 2,
}

pub struct Process {
    pub pid: u64,
    pub ppid: AtomicU64,
    pub name: Mutex<String>,
    pub cr3: u64,
    pub aspace: IrqMutex<AddressSpace>,
    pub fds: Mutex<Vec<Option<Arc<File>>>>,
    pub cwd: Mutex<String>,
    state: AtomicU8,
    pub exit_code: AtomicI64,
    pub killed: AtomicBool,
    /// Alt süreçlerin sonlanmasını bekleyenler.
    pub child_wq: WaitQueue,
    pub threads: IrqMutex<Vec<Arc<Thread>>>,
    /// Bir iş parçacığı süreci sonlandırıyor: diğerleri yalnızca kendilerini bitirir.
    pub exiting: AtomicBool,
    /// İş parçacıkları sonlandıkça uyandırılır.
    pub thread_wq: WaitQueue,
    pub start_ms: u64,
    /// Süreç grubu (iş denetimi, terminal ön planı)
    pub pgid: AtomicU64,
    /// Öldürülünce çıkış kodu (128 + sinyal)
    pub kill_code: AtomicI64,
    /// Sinyal eylemleri ve sürece yönelik bekleyen sinyaller
    pub sig_actions: IrqMutex<[larp_abi::signal::SigAction; larp_abi::signal::NSIG as usize]>,
    pub sig_pending: AtomicU64,
    /// Durdurulmuş (SIGSTOP/SIGTSTP...); SIGCONT ile sürer
    pub stopped: AtomicBool,
    /// Ebeveyne bildirilecek durdurma sinyali (0 = yok)
    pub stop_report: core::sync::atomic::AtomicU32,
    pub stop_wq: WaitQueue,
    /// Kullanıcı/grup kimlikleri
    pub creds: IrqMutex<larp_abi::Creds>,
}

impl Process {
    pub fn state(&self) -> ProcState {
        if self.state.load(Ordering::Acquire) == ProcState::Zombie as u8 {
            ProcState::Zombie
        } else {
            ProcState::Running
        }
    }

    pub fn get_fd(&self, fd: usize) -> KResult<Arc<File>> {
        self.fds.lock().get(fd).and_then(|f| f.clone()).ok_or(EBADF)
    }

    pub fn alloc_fd(&self, file: Arc<File>) -> KResult<usize> {
        let mut fds = self.fds.lock();
        if let Some(i) = fds.iter().position(|f| f.is_none()) {
            fds[i] = Some(file);
            return Ok(i);
        }
        if fds.len() >= MAX_FDS {
            return Err(EMFILE);
        }
        fds.push(Some(file));
        Ok(fds.len() - 1)
    }

    pub fn close_fd(&self, fd: usize) -> KResult<()> {
        let f = {
            let mut fds = self.fds.lock();
            fds.get_mut(fd).and_then(|f| f.take()).ok_or(EBADF)?
        };
        drop(f); // kilit dışında bırak (on_close bloklayabilir)
        Ok(())
    }

    pub fn set_fd(&self, fd: usize, file: Arc<File>) -> KResult<()> {
        if fd >= MAX_FDS {
            return Err(EBADF);
        }
        let old = {
            let mut fds = self.fds.lock();
            if fds.len() <= fd {
                fds.resize(fd + 1, None);
            }
            fds[fd].replace(file)
        };
        drop(old);
        Ok(())
    }

    pub fn memory_usage(&self) -> u64 {
        self.aspace.lock().resident_pages * PAGE_SIZE as u64
    }
}

static PROCS: IrqMutex<BTreeMap<u64, Arc<Process>>> = IrqMutex::new(BTreeMap::new());
static NEXT_PID: AtomicU64 = AtomicU64::new(1);

pub fn get(pid: u64) -> Option<Arc<Process>> {
    PROCS.lock().get(&pid).cloned()
}

pub fn all() -> Vec<Arc<Process>> {
    PROCS.lock().values().cloned().collect()
}

/// Geçerli görevin süreci.
pub fn current() -> Option<Arc<Process>> {
    let pid = task::current().pid.load(Ordering::Relaxed);
    if pid == 0 { None } else { get(pid) }
}

// ───────────────────────────── Kullanıcı belleği ─────────────────────────────

/// Kullanıcı arabelleğinin geçerli olduğunu doğrular ve sayfalarını hazırlar.
pub fn validate_user(proc: &Process, ptr: u64, len: usize, write: bool) -> KResult<()> {
    if len == 0 {
        return Ok(());
    }
    let end = ptr.checked_add(len as u64).ok_or(EFAULT)?;
    if ptr == 0 || end > USER_END {
        return Err(EFAULT);
    }
    let mut a = proc.aspace.lock();
    let mut page = ptr & !(PAGE_SIZE as u64 - 1);
    while page < end {
        let writable = a.region_for(page.max(ptr)).map(|r| r.flags.contains(PageFlags::WRITABLE)).ok_or(EFAULT)?;
        if write && !writable {
            return Err(EFAULT);
        }
        if !matches!(a.fault_in(page.max(ptr)), Fault::Done) {
            // Takastaki sayfa ya da bellek yetmedi: kilidi bırakıp uyuyarak dene.
            drop(a);
            if !ensure_page(proc, page.max(ptr), write, interrupts::are_enabled()) {
                return Err(EFAULT);
            }
            a = proc.aspace.lock();
        }
        page += PAGE_SIZE as u64;
    }
    Ok(())
}

/// Kullanıcı belleğinden kernel arabelleğine kopyalar.
pub fn copy_from_user(src: u64, dst: &mut [u8]) -> KResult<()> {
    if dst.is_empty() {
        return Ok(());
    }
    let p = current().ok_or(EFAULT)?;
    validate_user(&p, src, dst.len(), false)?;
    drop(p);
    // Doğrulamadan sonra bellek başka iş parçacığınca bırakılmış olabilir:
    // o durumda kopya hata düzeltmesiyle EFAULT döner.
    if unsafe { crate::arch::uaccess::copy_user(dst.as_mut_ptr(), src as *const u8, dst.len()) } {
        Ok(())
    } else {
        Err(EFAULT)
    }
}

/// Kernel arabelleğini kullanıcı belleğine kopyalar.
pub fn copy_to_user(dst: u64, src: &[u8]) -> KResult<()> {
    if src.is_empty() {
        return Ok(());
    }
    let p = current().ok_or(EFAULT)?;
    validate_user(&p, dst, src.len(), true)?;
    drop(p);
    if unsafe { crate::arch::uaccess::copy_user(dst as *mut u8, src.as_ptr(), src.len()) } {
        Ok(())
    } else {
        Err(EFAULT)
    }
}

/// Kullanıcı belleğinden `len` baytlık kopya
pub fn user_bytes(ptr: u64, len: usize) -> KResult<Vec<u8>> {
    if len > 1 << 30 {
        return Err(EINVAL);
    }
    let mut v = alloc::vec![0u8; len];
    copy_from_user(ptr, &mut v)?;
    Ok(v)
}

/// Kullanıcı belleğindeki UTF-8 dizginin kopyası (en çok 4096 bayt)
pub fn user_string(ptr: u64, len: usize) -> KResult<String> {
    if len > 4096 {
        return Err(ENAMETOOLONG);
    }
    String::from_utf8(user_bytes(ptr, len)?).map_err(|_| EINVAL)
}

/// Bir yapıyı kullanıcı belleğine yazar.
pub fn write_user<T: Copy>(ptr: u64, v: &T) -> KResult<()> {
    let bytes = unsafe {
        core::slice::from_raw_parts(v as *const T as *const u8, core::mem::size_of::<T>())
    };
    copy_to_user(ptr, bytes)
}

/// Kullanıcı belleğinden bir yapı okur. `T` her bit örüntüsü geçerli olan
/// düz bir veri yapısı olmalı (tamsayı alanları).
pub fn read_user<T: Copy>(ptr: u64) -> KResult<T> {
    let mut v = core::mem::MaybeUninit::<T>::uninit();
    let bytes = unsafe { core::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, core::mem::size_of::<T>()) };
    copy_from_user(ptr, bytes)?;
    Ok(unsafe { v.assume_init() })
}

/// Kullanıcı sayfa hatası işleyicisi: talep üzerine sayfalama.
fn page_fault_hook(frame: &mut TrapFrame, addr: u64) -> bool {
    if addr >= USER_END {
        return false;
    }
    // Kernel, doğrulanmamış bir kullanıcı adresine dokunduysa da burada çözülür.
    let pid = task::current().pid.load(Ordering::Relaxed);
    if pid == 0 {
        return false;
    }
    let Some(p) = get(pid) else { return false };
    let write = frame.error_code & 2 != 0;
    let present = frame.error_code & 1 != 0;
    if present {
        return false; // koruma ihlali
    }
    // Hızlı yol: kesmeler kapalı, uyumadan.
    let r = {
        let mut a = p.aspace.lock();
        if let Some(r) = a.region_for(addr) {
            if write && !r.flags.contains(PageFlags::WRITABLE) {
                return false;
            }
        }
        a.fault_in(addr)
    };
    match r {
        Fault::Done => {
            if crate::fs::pagecache::below_reserve() {
                // Bellek azalıyor: arka plan görevleri önbelleği ve takası işletsin.
                mm::swap::wake();
                crate::fs::pagecache::wake();
            }
            return true;
        }
        Fault::Bad => return false,
        Fault::NoMem | Fault::SwapIn(_) => {}
    }
    // Yavaş yol: kesilen bağlam kesmeler açıkken çalışıyorduysa uyuyabiliriz
    // (bellek boşaltma, takastan okuma).
    let sleepable = frame.rflags & 0x200 != 0;
    if !sleepable {
        return false;
    }
    interrupts::enable();
    let ok = ensure_page(&p, addr, write, true);
    interrupts::disable();
    ok
}

fn user_fault_hook(frame: &mut TrapFrame, what: &'static str) {
    // Süreç bu istisna için bir sinyal işleyicisi kurduysa ona teslim et.
    let sig = crate::signal::for_exception(frame.vector);
    let addr = if frame.vector == 14 { crate::arch::cpu::read_cr2() } else { frame.rip };
    interrupts::enable();
    if crate::signal::fault(frame, sig, addr) {
        interrupts::disable();
        return;
    }
    let name = current().map(|p| p.name.lock().clone()).unwrap_or_default();
    let mut extra = String::new();
    if frame.vector == 14 {
        use core::fmt::Write;
        let _ = write!(extra, " adres {:#x}", crate::arch::cpu::read_cr2());
    }
    debug!(
        "{name}: {what}{extra} (RIP {:#x}) — süreç sonlandırıldı",
        frame.rip
    );
    interrupts::enable();
    // İleti sürecin hata çıkışına gider (grafik terminalde de görünsün).
    let msg = alloc::format!("\x1b[1;31m{name}: {what} — bellek hatası, süreç sonlandırıldı\x1b[0m\n");
    match current().and_then(|p| p.get_fd(2).ok()) {
        Some(f) => {
            let _ = f.write(msg.as_bytes());
        }
        None => crate::drivers::tty::output(&msg),
    }
    exit_current(128 + sig as i64);
}

// ───────────────────────────── Program başlatma ─────────────────────────────

struct UserStart {
    entry: u64,
    rsp: u64,
    argc: u64,
    argv: u64,
    envc: u64,
    envp: u64,
}

/// Belleğe yüklenmiş, henüz hiçbir sürece bağlanmamış program görüntüsü.
struct Image {
    pt: PageTable,
    regions: Vec<Region>,
    resident: u64,
    start: UserStart,
    /// setuid/setgid programın sahibi (uygulanacak etkin kimlikler)
    set_uid: Option<u32>,
    set_gid: Option<u32>,
    mmap_base: u64,
}

impl Image {
    fn apply_setid(&self, c: &mut larp_abi::Creds) {
        if let Some(u) = self.set_uid {
            c.euid = u;
        }
        if let Some(g) = self.set_gid {
            c.egid = g;
        }
    }
}

/// Argüman ve ortam için yığında ayrılan en büyük alan
const ARG_MAX: usize = 15 * PAGE_SIZE;

/// Programı yeni bir adres alanına yükler; argümanlar ve ortam yığının
/// tepesine (ptr, len) çiftleri olarak yazılır. Hata olursa ayrılan her şey
/// geri verilir.
fn load_image(path: &str, args: &[&str], env: &[&str], creds: &larp_abi::Creds) -> KResult<Image> {
    // Çalıştırma izni: normal dosya ve x biti
    let inode = fs::resolve(path)?;
    let st = inode.stat();
    if st.kind != larp_abi::FileType::File as u8 {
        return Err(EACCES);
    }
    fs::check_access_as(creds, &inode, larp_abi::mode::X)?;
    let set_uid = (st.mode & larp_abi::mode::SETUID != 0).then_some(st.uid);
    let set_gid = (st.mode & larp_abi::mode::SETGID != 0).then_some(st.gid);
    drop(inode);
    let image = fs::read_all(path)?;
    let elf = crate::elf::parse(&image)?;
    let total: usize = args.iter().chain(env).map(|a| a.len() + 16).sum::<usize>() + 64;
    if total > ARG_MAX {
        return Err(E2BIG);
    }
    let layout = Layout::random(elf.pie);
    let mut pt = PageTable::new_user().ok_or(ENOMEM)?;
    let mut regions = Vec::new();
    let mut resident = 0u64;
    let r = fill_image(&mut pt, &mut regions, &mut resident, &elf, &image, args, env, layout);
    match r {
        Ok(start) => Ok(Image {
            pt,
            regions,
            resident,
            start,
            set_uid,
            set_gid,
            mmap_base: layout.mmap_base,
        }),
        Err(e) => {
            unsafe { pt.destroy_user(|phys| frame::free(phys)) };
            Err(e)
        }
    }
}

fn fill_image(
    pt: &mut PageTable,
    regions: &mut Vec<Region>,
    resident: &mut u64,
    elf: &crate::elf::ElfInfo,
    image: &[u8],
    args: &[&str],
    env: &[&str],
    layout: Layout,
) -> KResult<UserStart> {
    let bias = layout.bias;
    // Görüntü mmap alanının altında kalmalı.
    let limit = if elf.pie { MMAP_BASE } else { USER_END };
    // ELF segmentlerini yükle.
    for seg in &elf.segments {
        let vaddr = seg.vaddr + bias;
        let start = vaddr & !(PAGE_SIZE as u64 - 1);
        let end = (vaddr + seg.mem_size).next_multiple_of(PAGE_SIZE as u64);
        if end > limit || end <= start && seg.mem_size > 0 {
            return Err(ENOEXEC);
        }
        let mut flags = PageFlags::USER;
        if seg.flags & crate::elf::PF_W != 0 {
            flags |= PageFlags::WRITABLE;
        }
        if seg.flags & crate::elf::PF_X == 0 {
            flags |= PageFlags::NO_EXECUTE;
        }
        let mut page = start;
        while page < end {
            // Aynı sayfayı iki segment paylaşabilir: zaten eşlenmişse yeniden kullan.
            let phys = match pt.translate(page) {
                Some((p, _)) => p & !(PAGE_SIZE as u64 - 1),
                None => {
                    let p = frame::alloc_zeroed().ok_or(ENOMEM)?;
                    if pt.map(page, p, flags).is_err() {
                        unsafe { frame::free(p) };
                        return Err(ENOMEM);
                    }
                    *resident += 1;
                    p
                }
            };
            // Bu sayfaya düşen dosya içeriğini kopyala.
            let copy_start = page.max(vaddr);
            let copy_end = (page + PAGE_SIZE as u64).min(vaddr + seg.file_size);
            if copy_end > copy_start {
                let src = (seg.file_offset + (copy_start - vaddr)) as usize;
                let len = (copy_end - copy_start) as usize;
                if src + len > image.len() {
                    return Err(ENOEXEC);
                }
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        image.as_ptr().add(src),
                        (mm::phys_to_virt(phys) + (copy_start - page)) as *mut u8,
                        len,
                    );
                }
            }
            page += PAGE_SIZE as u64;
        }
        regions.push(Region {
            start,
            end,
            flags,
            kind: RegionKind::Mapped,
            shm: None,
        });
    }

    let write_user_mem = |pt: &PageTable, addr: u64, data: &[u8]| {
        for (i, &b) in data.iter().enumerate() {
            let a = addr + i as u64;
            let (phys, _) = pt.translate(a).unwrap();
            unsafe { *(mm::phys_to_virt(phys) as *mut u8) = b };
        }
    };

    // Yeniden konumlandırmalar: her hedef yüklenen bir segmentte (elf::parse
    // doğruladı), dolayısıyla eşlenmiş durumda.
    for r in &elf.relocs {
        write_user_mem(pt, r.offset + bias, &(r.addend.wrapping_add(bias)).to_le_bytes());
    }

    // Yığın: üst 64 KiB hemen, kalanı talep üzerine. Altındaki boşluk koruma
    // bölgesidir: taşma orada SIGSEGV ile durur.
    let stack_top = layout.stack_top;
    let stack_flags = PageFlags::USER | PageFlags::WRITABLE | PageFlags::NO_EXECUTE;
    let stack_bottom = stack_top - STACK_SIZE;
    regions.push(Region {
        start: stack_bottom,
        end: stack_top,
        flags: stack_flags,
        kind: RegionKind::Anonymous,
        shm: None,
    });
    let eager = 16u64;
    for i in 1..=eager {
        let p = frame::alloc_zeroed().ok_or(ENOMEM)?;
        if pt.map(stack_top - i * PAGE_SIZE as u64, p, stack_flags).is_err() {
            unsafe { frame::free(p) };
            return Err(ENOMEM);
        }
        *resident += 1;
    }

    // Argümanlar ve ortam yığının tepesine: dizgiler, ardından (ptr, len) çiftleri.
    let mut sp = stack_top - layout.sp_offset;
    let push_strings = |pt: &PageTable, sp: &mut u64, list: &[&str]| -> Vec<(u64, u64)> {
        let mut ptrs = Vec::with_capacity(list.len());
        for a in list {
            *sp -= a.len() as u64;
            write_user_mem(pt, *sp, a.as_bytes());
            ptrs.push((*sp, a.len() as u64));
        }
        ptrs
    };
    let arg_ptrs = push_strings(pt, &mut sp, args);
    let env_ptrs = push_strings(pt, &mut sp, env);
    let push_pairs = |pt: &PageTable, sp: &mut u64, ptrs: &[(u64, u64)]| -> u64 {
        *sp &= !0xF;
        *sp -= (ptrs.len() * 16) as u64;
        for (i, (p, l)) in ptrs.iter().enumerate() {
            write_user_mem(pt, *sp + i as u64 * 16, &p.to_le_bytes());
            write_user_mem(pt, *sp + i as u64 * 16 + 8, &l.to_le_bytes());
        }
        *sp
    };
    let envp = push_pairs(pt, &mut sp, &env_ptrs);
    let argv = push_pairs(pt, &mut sp, &arg_ptrs);
    sp &= !0xF;
    sp -= 8; // çağrı sonrası hizalama (sanki `call` ile girilmiş gibi)
    Ok(UserStart {
        entry: elf.entry + bias,
        rsp: sp,
        argc: args.len() as u64,
        argv,
        envc: env.len() as u64,
        envp,
    })
}

/// Program başlatma seçenekleri
#[derive(Default)]
pub struct SpawnOpts<'a> {
    pub env: &'a [&'a str],
    /// `None`: ebeveynin grubu; `Some(0)`: yeni grup; `Some(g)`: g grubu
    pub pgid: Option<u64>,
    pub reset_signals: bool,
    pub foreground: bool,
}

/// Bir programı yeni bir süreç olarak başlatır (ortamsız, varsayılan seçenekler).
///
/// `fd_map`: (alt süreçteki fd, dosya) eşlemeleri; boşsa ebeveynin 0-2'si devralınır.
pub fn spawn(
    path: &str,
    args: &[&str],
    fd_map: Vec<(usize, Arc<File>)>,
    parent: Option<&Arc<Process>>,
) -> KResult<u64> {
    spawn_with(path, args, fd_map, parent, &SpawnOpts::default())
}

pub fn spawn_with(
    path: &str,
    args: &[&str],
    fd_map: Vec<(usize, Arc<File>)>,
    parent: Option<&Arc<Process>>,
    opts: &SpawnOpts,
) -> KResult<u64> {
    // Hedef grup var olmalı ve aynı oturumda (aynı ebeveynin altında) olmalı.
    if let Some(g) = opts.pgid
        && g != 0
        && !all().iter().any(|q| q.pgid.load(Ordering::Relaxed) == g && q.state() != ProcState::Zombie)
    {
        return Err(EPERM);
    }
    let mut creds = parent.map(|p| *p.creds.lock()).unwrap_or(larp_abi::Creds::ROOT);
    let img = load_image(path, args, opts.env, &creds)?;
    img.apply_setid(&mut creds);

    // Dosya tanımlayıcıları
    let mut fds: Vec<Option<Arc<File>>> = Vec::new();
    if fd_map.is_empty() {
        if let Some(par) = parent {
            let pf = par.fds.lock();
            fds = pf.iter().take(3).cloned().collect();
        }
    } else {
        for (fd, file) in fd_map {
            if fd >= MAX_FDS {
                unsafe { img.pt.destroy_user(|phys| frame::free(phys)) };
                return Err(EBADF);
            }
            if fds.len() <= fd {
                fds.resize(fd + 1, None);
            }
            fds[fd] = Some(file);
        }
    }

    let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    let cwd = parent
        .map(|p| p.cwd.lock().clone())
        .unwrap_or_else(|| String::from("/"));
    // Yeni program: işleyiciler varsayılana döner, yoksayılanlar yoksayılmaya
    // devam eder (POSIX exec kuralı) — istenmedikçe.
    let mut actions = [larp_abi::signal::SigAction::default(); larp_abi::signal::NSIG as usize];
    if let Some(par) = parent
        && !opts.reset_signals
    {
        for (a, pa) in actions.iter_mut().zip(par.sig_actions.lock().iter()) {
            if pa.handler == larp_abi::signal::SIG_IGN {
                a.handler = larp_abi::signal::SIG_IGN;
            }
        }
    }
    let pgid = match opts.pgid {
        Some(0) => pid,
        Some(g) => g,
        None => parent.map(|p| p.pgid.load(Ordering::Relaxed)).unwrap_or(pid),
    };
    let Image { pt, regions, resident, start, mmap_base, .. } = img;
    let cr3 = pt.phys();
    let proc = Arc::new(Process {
        pid,
        ppid: AtomicU64::new(parent.map(|p| p.pid).unwrap_or(0)),
        name: Mutex::new(name.clone()),
        cr3,
        aspace: IrqMutex::new(AddressSpace {
            pt,
            regions,
            mmap_next: mmap_base,
            resident_pages: resident,
        }),
        fds: Mutex::new(fds),
        cwd: Mutex::new(cwd),
        state: AtomicU8::new(ProcState::Running as u8),
        exit_code: AtomicI64::new(0),
        killed: AtomicBool::new(false),
        child_wq: WaitQueue::new(),
        threads: IrqMutex::new(Vec::new()),
        exiting: AtomicBool::new(false),
        thread_wq: WaitQueue::new(),
        start_ms: crate::time::uptime_ms(),
        pgid: AtomicU64::new(pgid),
        kill_code: AtomicI64::new(128 + larp_abi::signal::SIGKILL as i64),
        sig_actions: IrqMutex::new(actions),
        sig_pending: AtomicU64::new(0),
        stopped: AtomicBool::new(false),
        stop_report: core::sync::atomic::AtomicU32::new(0),
        stop_wq: WaitQueue::new(),
        creds: IrqMutex::new(creds),
    });

    let raw = Box::into_raw(Box::new(start));
    let Some(t) = task::create_raw(&name, user_thread_start, raw as usize, cr3, pid) else {
        drop(unsafe { Box::from_raw(raw) });
        // Süreç hiç başlamadı: adres alanını geri ver.
        let pt = core::mem::replace(&mut proc.aspace.lock().pt, PageTable::from_phys(0));
        unsafe { pt.destroy_user(|phys| frame::free(phys)) };
        return Err(ENOMEM);
    };
    if opts.reset_signals {
        t.sig_mask.store(0, Ordering::Relaxed);
    }
    if opts.foreground
        && let Some(Some(f)) = proc.fds.lock().first()
    {
        let _ = f.inode.ioctl(larp_abi::ioctl::TTY_SET_FOREGROUND, pgid as usize);
    }
    PROCS.lock().insert(pid, proc.clone());
    proc.threads.lock().push(t.clone());
    task::start(&t);
    debug!("süreç {pid} başlatıldı: {path}");
    Ok(pid)
}

/// Geçerli sürecin görüntüsünü yeni bir programla değiştirir. Başarılı olursa
/// `frame` yeni programın girişine ayarlanır. pid, ebeveyn, grup, açık
/// dosyalar, çalışma dizini, yoksayılan sinyaller, engel maskesi ve alarm
/// korunur; diğer iş parçacıkları sonlandırılır.
pub fn exec(p: &Arc<Process>, frame: &mut TrapFrame, path: &str, args: &[&str], env: &[&str]) -> KResult<()> {
    // Önce yükle: hata olursa süreç olduğu gibi sürer.
    let creds = *p.creds.lock();
    let img = load_image(path, args, env, &creds)?;

    // Dönüşü olmayan nokta. Diğer iş parçacıkları biter (exit_current'taki
    // gibi); süreç bu arada başka biri tarafından sonlandırılıyorsa yalnızca
    // biz de çıkarız.
    if p.exiting.swap(true, Ordering::AcqRel) {
        // Sonlandıran iş parçacığı bizi de kesti: dönüşte çıkarız.
        unsafe { img.pt.destroy_user(|phys| frame::free(phys)) };
        return Err(EINTR);
    }
    let me = task::current();
    let others: Vec<Arc<Thread>> = p.threads.lock().iter().filter(|t| t.id != me.id).cloned().collect();
    let had_others = !others.is_empty();
    for t in &others {
        task::interrupt(t);
    }
    drop(others);
    p.thread_wq.wait_until_uninterruptible(|| p.threads.lock().iter().all(|t| t.id == me.id));
    p.exiting.store(false, Ordering::Release);
    THREAD_CLEAR.lock().remove(&me.id);

    img.apply_setid(&mut p.creds.lock());
    // Kullanıcı yarısını yeni tablolarla değiştir: cr3 aynı kalır.
    let Image { mut pt, regions, resident, start, mmap_base, .. } = img;
    let old_pt = {
        let mut a = p.aspace.lock();
        unsafe { a.pt.swap_user_half(&mut pt) };
        a.regions = regions;
        a.mmap_next = mmap_base;
        a.resident_pages = resident;
        pt
    };
    // Eski eşlemeler hiçbir CPU'da kalmamalı: bu CPU'da cr3'ü yeniden yükle,
    // başka iş parçacıkları vardıysa diğer CPU'ları da temizle.
    crate::arch::without_interrupts(|| unsafe {
        crate::arch::cpu::write_cr3(crate::arch::cpu::read_cr3());
    });
    if had_others {
        crate::smp::tlb_shootdown();
    }
    unsafe { old_pt.destroy_user(|phys| frame::free(phys)) };

    *p.name.lock() = path.rsplit('/').next().unwrap_or(path).to_string();
    // İşleyiciler varsayılana döner; yoksayılanlar korunur.
    {
        let mut acts = p.sig_actions.lock();
        for a in acts.iter_mut() {
            if a.handler != larp_abi::signal::SIG_IGN {
                *a = larp_abi::signal::SigAction::default();
            } else {
                a.flags = 0;
                a.mask = 0;
                a.restorer = 0;
            }
        }
    }

    // Yazmaçlar: temiz başlangıç durumu
    *frame = TrapFrame {
        rip: start.entry,
        cs: crate::arch::gdt::USER_CS as u64,
        rflags: 0x202,
        rsp: start.rsp,
        ss: crate::arch::gdt::USER_DS as u64,
        rdi: start.argc,
        rsi: start.argv,
        rdx: start.envc,
        rcx: start.envp,
        ..Default::default()
    };
    if let Some(f) = me.fpu() {
        crate::arch::without_interrupts(|| unsafe { f.reset() });
    }
    debug!("süreç {} yeni program: {path}", p.pid);
    Ok(())
}

/// Kullanıcı görevlerinin kernel tarafındaki başlangıcı: ring 3'e iretq ile geçer.
fn user_thread_start(arg: usize) {
    let st = unsafe { Box::from_raw(arg as *mut UserStart) };
    let frame = TrapFrame {
        rip: st.entry,
        cs: crate::arch::gdt::USER_CS as u64,
        rflags: 0x202, // IF
        rsp: st.rsp,
        ss: crate::arch::gdt::USER_DS as u64,
        rdi: st.argc,
        rsi: st.argv,
        rdx: st.envc,
        rcx: st.envp,
        ..Default::default()
    };
    drop(st);
    // Çerçeve şu anki yığın işaretçisinin altına, kesmeler kapalıyken yazılır:
    // yığının en üstü bu işlevin kendi çerçevesiyle çakışabilir ve araya giren
    // bir kesme (ör. TLB IPI'si) yazılmış çerçeveyi bozardı.
    interrupts::disable();
    let rsp: u64;
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    let frame_addr = (rsp - 256 - core::mem::size_of::<TrapFrame>() as u64) & !0xF;
    unsafe {
        core::ptr::write(frame_addr as *mut TrapFrame, frame);
        core::arch::asm!(
            "mov rsp, {0}",
            "jmp {1}",
            in(reg) frame_addr,
            sym crate::arch::interrupts::isr_return,
            options(noreturn)
        );
    }
}

// ───────────────────────────── Sonlanma ─────────────────────────────

/// Geçerli süreci sonlandırır.
pub fn exit_current(code: i64) -> ! {
    let Some(p) = current() else {
        task::exit_current()
    };
    if p.exiting.swap(true, Ordering::AcqRel) {
        // Süreci başka bir iş parçacığı sonlandırıyor: yalnızca bu iş parçacığı biter.
        leave_process(p);
    }
    // Diğer iş parçacıklarını durdur ve bitmelerini bekle; adres alanı ancak
    // sonra bırakılabilir.
    let me = task::current().id;
    let others: Vec<Arc<Thread>> = p.threads.lock().iter().filter(|t| t.id != me).cloned().collect();
    for t in &others {
        task::interrupt(t);
    }
    drop(others);
    p.thread_wq.wait_until_uninterruptible(|| p.threads.lock().iter().all(|t| t.id == me));
    p.exit_code.store(code, Ordering::Relaxed);
    debug!("süreç {} ({}) çıktı: {code}", p.pid, p.name.lock().as_str());

    // Dosyaları kapat (borular karşı tarafa EOF bildirir).
    let fds = core::mem::take(&mut *p.fds.lock());
    drop(fds);
    crate::drivers::input::on_process_exit(p.pid);

    // Adres alanını bırak: önce kernel tablolarına geç. Görev bundan sonra
    // kesilip yeniden seçilirse de kernel tablolarıyla çalışmalı.
    crate::arch::without_interrupts(|| {
        task::current().cr3.store(0, Ordering::Release);
        unsafe { crate::arch::cpu::write_cr3(mm::paging::KERNEL_PML4.load(Ordering::Relaxed)) };
    });
    let pt = {
        let mut a = p.aspace.lock();
        a.regions.clear();
        a.resident_pages = 0;
        core::mem::replace(&mut a.pt, PageTable::from_phys(0))
    };
    unsafe { pt.destroy_user(|phys| frame::free(phys)) };

    // Alt süreçleri init'e devret.
    let children: Vec<Arc<Process>> = all()
        .into_iter()
        .filter(|c| c.ppid.load(Ordering::Relaxed) == p.pid)
        .collect();
    for c in &children {
        c.ppid.store(1, Ordering::Relaxed);
    }
    if !children.is_empty() {
        if let Some(init) = get(1) {
            init.child_wq.wake_all();
        }
    }

    if crate::drivers::tty::foreground() == p.pid {
        crate::drivers::tty::set_foreground(p.ppid.load(Ordering::Relaxed));
    }

    // Görev kayıtları artık gerekmez; süreç kaydı bir süre (zombi) yaşasa da
    // görevlerin kernel yığınları bırakılabilsin.
    p.threads.lock().clear();
    p.state.store(ProcState::Zombie as u8, Ordering::Release);
    crate::signal::on_exit(p.pid);
    let parent = get(p.ppid.load(Ordering::Relaxed));
    drop(p);
    match parent {
        Some(par) => {
            par.child_wq.wake_all();
            let _ = crate::signal::send(&par, larp_abi::signal::SIGCHLD);
        }
        None => {
            // Ebeveyni olmayan süreç hemen temizlenir.
            let pid = task::current().pid.load(Ordering::Relaxed);
            PROCS.lock().remove(&pid);
        }
    }
    task::exit_current()
}

/// Geçerli iş parçacığını süreçten çıkarır ve sonlandırır (süreç sürer).
fn leave_process(p: Arc<Process>) -> ! {
    let me = task::current();
    // Adres alanı bu andan sonra bırakılabilir: kernel tablolarına geç.
    crate::arch::without_interrupts(|| {
        me.cr3.store(0, Ordering::Release);
        unsafe { crate::arch::cpu::write_cr3(mm::paging::KERNEL_PML4.load(Ordering::Relaxed)) };
    });
    THREAD_CLEAR.lock().remove(&me.id);
    p.threads.lock().retain(|t| t.id != me.id);
    p.thread_wq.wake_all();
    drop(me);
    drop(p);
    task::exit_current()
}

/// Yeni bir kullanıcı iş parçacığı başlatır: `entry(arg)` verilen yığında çalışır.
pub fn thread_spawn(p: &Arc<Process>, entry: u64, stack_top: u64, arg: u64, clear: u64) -> KResult<usize> {
    if entry == 0 || entry >= USER_END || stack_top < 4096 || stack_top > USER_END {
        return Err(EINVAL);
    }
    if p.exiting.load(Ordering::Acquire) {
        return Err(ESRCH);
    }
    if p.threads.lock().len() >= MAX_THREADS {
        return Err(EAGAIN);
    }
    if clear != 0 {
        validate_user(p, clear, 4, true)?;
    }
    // İşlev çağrısı sonrası hizalama: rsp ≡ 8 (mod 16)
    let start = Box::new(UserStart { entry, rsp: (stack_top & !0xF) - 8, argc: arg, argv: 0, envc: 0, envp: 0 });
    let raw = Box::into_raw(start);
    let Some(t) = task::create_raw(&p.name.lock().clone(), user_thread_start, raw as usize, p.cr3, p.pid) else {
        drop(unsafe { Box::from_raw(raw) });
        return Err(ENOMEM);
    };
    if clear != 0 {
        THREAD_CLEAR.lock().insert(t.id, clear);
    }
    p.threads.lock().push(t.clone());
    // Süreç bu arada sonlandırılmaya başladıysa (exit_current listeyi bizden
    // önce okumuş olabilir) yeni iş parçacığı da hemen sonlanmalı.
    if p.exiting.load(Ordering::Acquire) {
        task::interrupt(&t);
    }
    task::start(&t);
    Ok(t.id as usize)
}

/// Çıkışta sıfırlanıp futex ile uyandırılacak adresler (iş parçacığı → adres)
static THREAD_CLEAR: IrqMutex<alloc::collections::BTreeMap<task::Tid, u64>> =
    IrqMutex::new(alloc::collections::BTreeMap::new());

const MAX_THREADS: usize = 256;

/// İş parçacığı çıkışı. Son iş parçacığıysa süreç de biter. İstenirse yığını
/// bırakır (iş parçacığı kendi yığınını kendisi bırakamaz).
pub fn thread_exit(code: i64, stack: u64, stack_len: u64, flags: usize) -> ! {
    let Some(p) = current() else { task::exit_current() };
    let me = task::current();
    if stack_len > 0 {
        let _ = munmap(&p, stack, stack_len as usize);
    }
    let clear = THREAD_CLEAR.lock().remove(&me.id);
    if let Some(addr) = clear
        && flags & larp_abi::thread::NO_CLEAR == 0
        && write_user(addr, &0u32).is_ok()
    {
        crate::futex::wake(p.pid, addr, usize::MAX);
    }
    // Adres alanı, son iş parçacığı listeden çıktığı anda bırakılabilir:
    // önce kernel tablolarına geç.
    crate::arch::without_interrupts(|| {
        me.cr3.store(0, Ordering::Release);
        unsafe { crate::arch::cpu::write_cr3(mm::paging::KERNEL_PML4.load(Ordering::Relaxed)) };
    });
    // "Son muyum?" denetimi ve listeden çıkış tek kilit altında: iki iş
    // parçacığı aynı anda çıkarsa ikisi de "son değilim" deyip süreci sahipsiz
    // bırakmasın.
    let last = {
        let mut th = p.threads.lock();
        if th.iter().all(|t| t.id == me.id) {
            true
        } else {
            th.retain(|t| t.id != me.id);
            false
        }
    };
    drop(me);
    if last {
        drop(p);
        exit_current(code);
    }
    leave_process(p)
}

/// Bir alt sürecin bitmesini bekler. `pid` = 0 ise herhangi biri. Dönüş: (pid, çıkış kodu).
pub fn wait(parent: &Arc<Process>, pid: u64, flags: usize) -> KResult<(u64, i64, u32)> {
    use larp_abi::signal::{WNOHANG, WUNTRACED};
    let nonblock = flags & WNOHANG != 0;
    let mut result = None;
    let mut no_child = false;
    let ok = parent.child_wq.wait_until(|| {
        let procs = PROCS.lock();
        let mut has_child = false;
        for (cpid, c) in procs.iter() {
            if c.ppid.load(Ordering::Relaxed) != parent.pid || (pid != 0 && *cpid != pid) {
                continue;
            }
            has_child = true;
            if c.state() == ProcState::Zombie {
                result = Some((*cpid, c.exit_code.load(Ordering::Relaxed), 0));
                return true;
            }
            if flags & WUNTRACED != 0 {
                let sig = c.stop_report.swap(0, Ordering::AcqRel);
                if sig != 0 {
                    result = Some((*cpid, 0, sig));
                    return true;
                }
            }
        }
        if !has_child {
            no_child = true;
            return true;
        }
        nonblock
    });
    if let Some((cpid, code, stop)) = result {
        if stop == 0 {
            PROCS.lock().remove(&cpid);
        }
        return Ok((cpid, code, stop));
    }
    if no_child {
        return Err(ECHILD);
    }
    if !ok {
        return Err(EINTR);
    }
    Err(EAGAIN)
}

/// Bir süreci sonlandırma isteği (kesme bağlamından çağrılabilir).
/// Süreç var ve henüz sonlanmamış mı.
pub fn is_alive(pid: u64) -> bool {
    PROCS.lock().get(&pid).is_some_and(|p| p.state() != ProcState::Zombie)
}

pub fn kill(pid: u64) -> bool {
    let Some(p) = PROCS.lock().get(&pid).cloned() else {
        return false;
    };
    if p.state() == ProcState::Zombie {
        return false;
    }
    kill_process(&p, 128 + larp_abi::signal::SIGKILL as i64);
    true
}

/// Süreci koşulsuz sonlandırır (SIGKILL): tüm iş parçacıkları bir sonraki
/// fırsatta `code` ile çıkar. Durdurulmuşsa önce sürdürülür.
pub fn kill_process(p: &Arc<Process>, code: i64) {
    if !p.killed.swap(true, Ordering::AcqRel) {
        p.kill_code.store(code, Ordering::Release);
    }
    let threads: Vec<Arc<Thread>> = p.threads.lock().clone();
    for t in &threads {
        task::interrupt(t);
    }
    if p.stopped.swap(false, Ordering::AcqRel) {
        p.stop_wq.wake_all();
    }
}

/// Kullanıcı moduna dönerken bekleyen sonlandırma isteklerini uygular.
pub fn check_killed(frame: &TrapFrame) {
    if !frame.from_user() {
        return;
    }
    let t = task::current();
    if t.pid.load(Ordering::Relaxed) == 0 || !t.killed.load(Ordering::Relaxed) {
        return;
    }
    drop(t);
    let code = current().map(|p| p.kill_code.load(Ordering::Relaxed)).unwrap_or(137);
    interrupts::enable();
    exit_current(code);
}

/// Kullanıcı moduna dönüş: sonlandırma isteği ve bekleyen sinyaller.
/// Kesmeler kapalı çağrılır.
pub fn on_user_return(frame: &mut TrapFrame) {
    mm::heap::check_poison();
    mm::frame::check_poison();
    check_killed(frame);
    crate::signal::deliver(frame);
    check_killed(frame);
}

// ───────────────────────────── Bellek eşleme ─────────────────────────────

pub fn mmap(p: &Process, len: usize, prot: usize) -> KResult<u64> {
    if len == 0 || len > 1 << 36 {
        return Err(EINVAL);
    }
    let len = (len as u64).next_multiple_of(PAGE_SIZE as u64);
    let mut flags = PageFlags::USER;
    if prot & larp_abi::prot::WRITE != 0 {
        flags |= PageFlags::WRITABLE;
    }
    if prot & larp_abi::prot::EXEC == 0 {
        flags |= PageFlags::NO_EXECUTE;
    }
    let mut a = p.aspace.lock();
    let start = a.reserve(len)?;
    a.regions.push(Region {
        start,
        end: start + len,
        flags,
        kind: RegionKind::Anonymous,
        shm: None,
    });
    Ok(start)
}

fn prot_flags(prot: usize) -> PageFlags {
    let mut flags = PageFlags::USER;
    if prot & larp_abi::prot::WRITE != 0 {
        flags |= PageFlags::WRITABLE;
    }
    if prot & larp_abi::prot::EXEC == 0 {
        flags |= PageFlags::NO_EXECUTE;
    }
    flags
}

/// Dosya eşleme. `MAP_SHARED`: paylaşılan bellek nesneleri (memfd/shm) için;
/// yazılanlar nesneyi eşleyen herkese görünür. `MAP_PRIVATE`: dosya içeriği
/// sürecin kendi sayfalarına kopyalanır (sonraki yazmalar dosyayı etkilemez).
pub fn mmap_file(p: &Process, file: &Arc<File>, offset: u64, len: usize, prot: usize, flags: usize) -> KResult<u64> {
    use larp_abi::map;
    if len == 0 || len > 1 << 34 || offset % PAGE_SIZE as u64 != 0 {
        return Err(EINVAL);
    }
    if file.flags & larp_abi::open::READ == 0 {
        return Err(EACCES);
    }
    let len = (len as u64).next_multiple_of(PAGE_SIZE as u64);
    offset.checked_add(len).ok_or(EINVAL)?;
    let pflags = prot_flags(prot);
    match flags & (map::SHARED | map::PRIVATE) {
        map::SHARED => {
            let Some(shm) = file.inode.as_any().downcast_ref::<crate::shm::ShmInode>() else {
                return Err(ENODEV);
            };
            if prot & larp_abi::prot::WRITE != 0 && file.flags & larp_abi::open::WRITE == 0 {
                return Err(EACCES);
            }
            let obj = shm.0.clone();
            let mut a = p.aspace.lock();
            let start = a.reserve(len)?;
            a.regions.push(Region {
                start,
                end: start + len,
                flags: pflags,
                kind: RegionKind::Shared,
                shm: Some((obj, offset / PAGE_SIZE as u64)),
            });
            Ok(start)
        }
        map::PRIVATE => {
            // Önce yazılabilir anonim bölge; içerik kopyalanınca izinler daraltılır.
            let start = mmap(p, len as usize, larp_abi::prot::READ | larp_abi::prot::WRITE)?;
            let mut buf = alloc::vec![0u8; PAGE_SIZE];
            let mut off = 0u64;
            while off < len {
                let n = match file.inode.read_at(offset + off, &mut buf, false) {
                    Ok(n) => n,
                    Err(e) => {
                        let _ = munmap(p, start, len as usize);
                        return Err(e);
                    }
                };
                if n == 0 {
                    break;
                }
                if let Err(e) = copy_to_user(start + off, &buf[..n]) {
                    let _ = munmap(p, start, len as usize);
                    return Err(e);
                }
                off += PAGE_SIZE as u64;
            }
            if pflags.contains(PageFlags::WRITABLE) && pflags.contains(PageFlags::NO_EXECUTE) {
                return Ok(start);
            }
            mprotect(p, start, len as usize, prot)?;
            Ok(start)
        }
        _ => Err(EINVAL),
    }
}

/// Sayfa izinlerini değiştirir (bölgeler gerekirse bölünür).
pub fn mprotect(p: &Process, addr: u64, len: usize, prot: usize) -> KResult<()> {
    let end = page_range(addr, len)?;
    if end > USER_END {
        return Err(ENOMEM);
    }
    let newf = prot_flags(prot);
    let mut a = p.aspace.lock();
    // Aralığın tamamı eşlenmiş bölgelerde olmalı; aygıt belleği değiştirilemez.
    let mut covered = 0u64;
    for r in &a.regions {
        let s = r.start.max(addr);
        let e = r.end.min(end);
        if s < e {
            if r.kind == RegionKind::Device {
                return Err(EACCES);
            }
            covered += e - s;
        }
    }
    if covered != end - addr {
        return Err(ENOMEM);
    }
    let mut out = Vec::new();
    for r in core::mem::take(&mut a.regions) {
        if r.end <= addr || r.start >= end {
            out.push(r);
            continue;
        }
        let shift = |r: &Region, at: u64| r.shm.as_ref().map(|(o, f)| (o.clone(), f + (at - r.start) / PAGE_SIZE as u64));
        if r.start < addr {
            out.push(Region { end: addr, ..r.clone() });
        }
        let ms = r.start.max(addr);
        let me = r.end.min(end);
        out.push(Region { start: ms, end: me, flags: newf, kind: r.kind, shm: shift(&r, ms) });
        if r.end > end {
            out.push(Region { start: end, shm: shift(&r, end), ..r });
        }
    }
    a.regions = out;
    let mut page = addr;
    while page < end {
        if let Some((_, old)) = a.pt.translate(page) {
            let keep = old.0 & (PageFlags::SHARED.0 | PageFlags::DEVICE.0);
            a.pt.protect(page, PageFlags(newf.0 | keep | PageFlags::PRESENT.0));
        }
        page += PAGE_SIZE as u64;
    }
    drop(a);
    // Diğer işlemcilerdeki eski (daha geniş) izinli TLB girdileri de gitsin.
    crate::arch::without_interrupts(|| unsafe {
        crate::arch::cpu::write_cr3(crate::arch::cpu::read_cr3());
    });
    if p.threads.lock().len() > 1 {
        crate::smp::tlb_shootdown();
    }
    Ok(())
}

/// Sayfaya hizalı kullanıcı aralığının sonu; hizasız, boş ya da taşan aralık
/// `EINVAL`.
fn page_range(addr: u64, len: usize) -> KResult<u64> {
    if addr % PAGE_SIZE as u64 != 0 || len == 0 {
        return Err(EINVAL);
    }
    let len = (len as u64).checked_next_multiple_of(PAGE_SIZE as u64).ok_or(EINVAL)?;
    addr.checked_add(len).ok_or(EINVAL)
}

pub fn munmap(p: &Process, addr: u64, len: usize) -> KResult<()> {
    let end = page_range(addr, len)?;
    // Kernel yarısı bütün süreçlerde ortaktır: oradan hiçbir şey bırakılamaz.
    if end > USER_END {
        return Err(EINVAL);
    }
    let mut a = p.aspace.lock();
    let mut frames = Vec::new();
    let mut page = addr;
    loop {
        // Kilit altında kesmeler kapalı: eşlenmemiş dev aralıklar taranmasın.
        page = a.pt.next_mapped_table(page, end);
        if page >= end {
            break;
        }
        if let Some((phys, flags)) = a.pt.translate(page) {
            a.pt.unmap(page);
            if !flags.contains(PageFlags::DEVICE) && !flags.contains(PageFlags::SHARED) {
                frames.push(phys & !(PAGE_SIZE as u64 - 1));
            }
        } else if let Some(id) = a.pt.raw_entry(page).and_then(mm::paging::swap_id) {
            a.pt.set_raw(page, 0);
            mm::swap::release(id);
        }
        page += PAGE_SIZE as u64;
    }
    a.resident_pages = a.resident_pages.saturating_sub(frames.len() as u64);
    // Bölgeleri kırp/böl.
    let mut new = Vec::new();
    for r in a.regions.drain(..) {
        if r.end <= addr || r.start >= end {
            new.push(r);
            continue;
        }
        if r.start < addr {
            new.push(Region { end: addr, ..r.clone() });
        }
        if r.end > end {
            // Paylaşılan bölgede kalan kısmın nesnedeki konumu kayar.
            let shm = r.shm.as_ref().map(|(o, first)| (o.clone(), first + (end - r.start) / PAGE_SIZE as u64));
            new.push(Region { start: end, shm, ..r });
        }
    }
    a.regions = new;
    drop(a);
    // Süreç başka işlemcilerde de çalışıyor olabilir: eski TLB girdileri
    // temizlenmeden çerçeveler başka işe verilmemeli.
    if !frames.is_empty() && p.threads.lock().len() > 1 {
        crate::smp::tlb_shootdown();
    }
    for f in frames {
        unsafe { frame::free(f) };
    }
    Ok(())
}

/// Fiziksel aygıt belleğini (framebuffer) sürece eşler.
pub fn map_device(p: &Process, phys: u64, len: usize) -> KResult<u64> {
    let len = (len as u64).next_multiple_of(PAGE_SIZE as u64);
    let mut a = p.aspace.lock();
    let start = a.reserve(len)?;
    let flags = PageFlags::USER
        | PageFlags::WRITABLE
        | PageFlags::NO_EXECUTE
        | PageFlags::DEVICE
        | mm::paging::cache_flags(mm::paging::CacheMode::WriteCombining);
    let mut off = 0;
    while off < len {
        a.pt.map(start + off, phys + off, flags)
            .map_err(|_| ENOMEM)?;
        off += PAGE_SIZE as u64;
    }
    a.regions.push(Region {
        start,
        end: start + len,
        flags,
        kind: RegionKind::Device,
        shm: None,
    });
    Ok(start)
}

pub fn init() {
    interrupts::set_page_fault_hook(page_fault_hook);
    interrupts::set_user_fault_hook(user_fault_hook);
}

/// İlk kullanıcı sürecini (/bin/init) başlatır.
pub fn start_init() -> KResult<u64> {
    let tty = || fs::open_path("/dev/tty", open::READ | open::WRITE);
    let fds = alloc::vec![(0, tty()?), (1, tty()?), (2, tty()?)];
    let opts = SpawnOpts {
        env: &["PATH=/bin", "HOME=/home/larp", "USER=larp", "SHELL=/bin/lsh", "TERM=larp", "LANG=tr_TR.UTF-8"],
        ..Default::default()
    };
    spawn_with("/bin/init", &["/bin/init"], fds, None, &opts)
}
