//! Bellek yönetimi.
//!
//! Sanal adres düzeni (üst yarı):
//!
//! | Aralık | Kullanım |
//! |---|---|
//! | `0xffff_8000_0000_0000` | HHDM: tüm fiziksel RAM'in doğrudan eşlemesi |
//! | `0xffff_c000_0000_0000` | MMIO / fiziksel pencereler (`map_physical`) |
//! | `0xffff_d000_0000_0000` | Kernel yığınları (koruma sayfalı) |
//! | `0xffff_ffff_8000_0000` | Kernel imajı |

pub mod frame;
pub mod heap;
pub mod paging;
pub mod swap;

use core::sync::atomic::{AtomicU64, Ordering};

use log::{debug, info};
use spin::Mutex;

use crate::boot;
use crate::util::Bytes;
use paging::{CacheMode, PageFlags, PageTable};

pub const PAGE_SIZE: usize = 4096;

/// Pahalı bellek hata ayıklama denetimleri: bırakılan çerçeve ve yığın
/// nesnelerini desenle doldurma, çerçeve karantinası (ilk bırakanın çağrı
/// zinciriyle), 1 MiB altı bekçisi. Bellek bozulması ararken açılır; ucuz
/// denetimler (çift bırakma, sahip etiketi, kilit sahibi) her zaman açıktır.
pub const DEBUG_MEM: bool = false;
const HUGE_PAGE: u64 = 2 * 1024 * 1024;

pub const MMIO_BASE: u64 = 0xffff_c000_0000_0000;
pub const MMIO_END: u64 = 0xffff_d000_0000_0000;
pub const KSTACK_BASE: u64 = 0xffff_d000_0000_0000;
pub const KSTACK_END: u64 = 0xffff_e000_0000_0000;
/// Sanal olarak bitişik büyük ayırmalar (ekran gölge tamponu gibi)
pub const VMALLOC_BASE: u64 = 0xffff_e000_0000_0000;

static HHDM_OFFSET: AtomicU64 = AtomicU64::new(0);
static KERNEL_PHYS_BASE: AtomicU64 = AtomicU64::new(0);
static KERNEL_VIRT_BASE: AtomicU64 = AtomicU64::new(0);

#[inline]
pub fn hhdm() -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed)
}

#[inline]
pub fn phys_to_virt(phys: u64) -> u64 {
    phys + hhdm()
}

/// HHDM veya kernel imajı içindeki bir sanal adresi fiziksel adrese çevirir.
#[inline]
pub fn virt_to_phys(virt: u64) -> u64 {
    let kv = KERNEL_VIRT_BASE.load(Ordering::Relaxed);
    if virt >= kv && kv != 0 {
        virt - kv + KERNEL_PHYS_BASE.load(Ordering::Relaxed)
    } else {
        virt - hhdm()
    }
}

unsafe extern "C" {
    static __kernel_start: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __kernel_end: u8;
}

fn sym(s: *const u8) -> u64 {
    s as u64
}

const MAX_REGIONS: usize = 256;

/// Bellek yöneticisini başlatır ve kernel'in kendi sayfa tablolarına geçer.
pub fn init() {
    let hhdm = boot::HHDM.response().expect("HHDM yanıtı yok").offset;
    HHDM_OFFSET.store(hhdm, Ordering::Relaxed);
    let exe = boot::EXECUTABLE_ADDRESS
        .response()
        .expect("Kernel adres yanıtı yok");
    KERNEL_PHYS_BASE.store(exe.physical_base, Ordering::Relaxed);
    KERNEL_VIRT_BASE.store(exe.virtual_base, Ordering::Relaxed);

    let memmap = boot::MEMMAP.response().expect("Bellek haritası yok");
    let mut regions = [(0u64, 0u64); MAX_REGIONS];
    let mut n = 0;
    let mut highest = 0;
    let mut ram = RAM_REGIONS.lock();
    for e in memmap.entries() {
        // Önbellek türü seçimi için RAM sayılan bölgeler (ACPI NVS dahil)
        if matches!(
            e.type_,
            limine::memmap::MEMMAP_USABLE
                | limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE
                | limine::memmap::MEMMAP_EXECUTABLE_AND_MODULES
                | limine::memmap::MEMMAP_ACPI_RECLAIMABLE
                | limine::memmap::MEMMAP_ACPI_NVS
        ) && ram.1 < ram.0.len()
        {
            let i = ram.1;
            ram.0[i] = (e.base, e.length);
            ram.1 += 1;
        }
        if e.type_ == limine::memmap::MEMMAP_USABLE && n < MAX_REGIONS {
            // 1 MiB altı ayırıcıya verilmez: bekçi deseniyle izlenir.
            let (b, l) = lowmem::clip(e.base, e.length);
            if l > 0 {
                regions[n] = (b, l);
                n += 1;
            }
        }
        if matches!(
            e.type_,
            limine::memmap::MEMMAP_USABLE
                | limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE
                | limine::memmap::MEMMAP_EXECUTABLE_AND_MODULES
                | limine::memmap::MEMMAP_ACPI_RECLAIMABLE
        ) {
            highest = highest.max(e.base + e.length);
        }
    }
    drop(ram);
    frame::init(&mut regions[..n], highest);

    paging::init_pat();
    build_kernel_page_tables();

    let s = frame::stats();
    info!(
        "Bellek       : {} boş / {} toplam",
        Bytes(s.free_bytes),
        Bytes(s.total_bytes)
    );
}

fn build_kernel_page_tables() {
    let pml4 = frame::alloc_zeroed().expect("PML4 için bellek yok");
    let mut pt = PageTable::from_phys(pml4);

    // Üst yarının tüm PDPT'lerini önceden oluştur (tüm adres alanlarında paylaşılır).
    unsafe {
        let entries = phys_to_virt(pml4) as *mut u64;
        for i in 256..512 {
            let pdpt = frame::alloc_zeroed().expect("PDPT için bellek yok");
            *entries.add(i) = pdpt | PageFlags::PRESENT.0 | PageFlags::WRITABLE.0;
        }
    }

    let global = if crate::arch::cpu::features().global_pages {
        PageFlags::GLOBAL
    } else {
        PageFlags::empty()
    };
    let rw_nx = PageFlags::WRITABLE | PageFlags::NO_EXECUTE | global;

    // 1) HHDM: RAM ve ACPI bölgeleri (2 MiB sayfalarla), framebuffer write-combining.
    let memmap = boot::MEMMAP.response().unwrap();
    let mut mapped_2m = 0usize;
    let mut map_range = |pt: &mut PageTable, base: u64, len: u64, flags: PageFlags| {
        let start = base & !(HUGE_PAGE - 1);
        let end = (base + len).next_multiple_of(HUGE_PAGE);
        let mut p = start;
        while p < end {
            if pt.map_2m(phys_to_virt(p), p, flags).is_ok() {
                mapped_2m += 1;
            }
            p += HUGE_PAGE;
        }
    };
    for e in memmap.entries() {
        if e.type_ == limine::memmap::MEMMAP_FRAMEBUFFER {
            map_range(
                &mut pt,
                e.base,
                e.length,
                rw_nx | paging::cache_flags(CacheMode::WriteCombining),
            );
        }
    }
    for e in memmap.entries() {
        use limine::memmap::*;
        if matches!(
            e.type_,
            MEMMAP_USABLE
                | MEMMAP_BOOTLOADER_RECLAIMABLE
                | MEMMAP_EXECUTABLE_AND_MODULES
                | MEMMAP_ACPI_RECLAIMABLE
                | MEMMAP_ACPI_NVS
        ) {
            map_range(&mut pt, e.base, e.length, rw_nx);
        }
    }
    debug!(
        "HHDM: {} adet 2 MiB sayfa ({})",
        mapped_2m,
        Bytes(mapped_2m as u64 * HUGE_PAGE)
    );

    // 2) Kernel imajı: bölüm başına doğru izinler (W^X).
    let (kstart, text_s, text_e, ro_s, ro_e, data_s, kend) = (
        sym(&raw const __kernel_start),
        sym(&raw const __text_start),
        sym(&raw const __text_end),
        sym(&raw const __rodata_start),
        sym(&raw const __rodata_end),
        sym(&raw const __data_start),
        sym(&raw const __kernel_end),
    );
    let map_kernel = |pt: &mut PageTable, start: u64, end: u64, flags: PageFlags| {
        let mut v = paging::page_align_down(start);
        while v < paging::page_align_up(end) {
            pt.map(v, virt_to_phys(v), flags | global)
                .expect("kernel eşlemesi başarısız");
            v += PAGE_SIZE as u64;
        }
    };
    map_kernel(
        &mut pt,
        kstart,
        text_s,
        PageFlags::WRITABLE | PageFlags::NO_EXECUTE,
    ); // limine istekleri
    map_kernel(&mut pt, text_s, text_e, PageFlags::empty()); // kod: R-X
    map_kernel(&mut pt, ro_s, ro_e, PageFlags::NO_EXECUTE); // salt okunur: R--
    map_kernel(
        &mut pt,
        data_s,
        kend,
        PageFlags::WRITABLE | PageFlags::NO_EXECUTE,
    ); // veri: RW-

    paging::KERNEL_PML4.store(pml4, Ordering::Release);
    unsafe { pt.activate() };
    debug!("Kernel sayfa tabloları etkin (CR3={:#x})", pml4);
}

// ───────────────────────── MMIO / fiziksel pencereler ─────────────────────────

static MMIO_NEXT: Mutex<u64> = Mutex::new(MMIO_BASE);

/// Fiziksel bir aralığı kernel sanal adres alanına eşler (MMIO, ACPI tabloları vb.).
static RAM_REGIONS: spin::Mutex<([(u64, u64); 64], usize)> = spin::Mutex::new(([(0, 0); 64], 0));

/// Adres sistem belleğinde mi (MMIO değil)? Önbellek türü seçiminde kullanılır.
pub fn is_ram(phys: u64) -> bool {
    let r = RAM_REGIONS.lock();
    r.0[..r.1].iter().any(|&(b, l)| phys >= b && phys < b + l)
}

pub fn map_physical(phys: u64, size: usize, cache: CacheMode) -> *mut u8 {
    let start = paging::page_align_down(phys);
    let end = paging::page_align_up(phys + size as u64);
    let pages = (end - start) / PAGE_SIZE as u64;
    let virt = crate::arch::without_interrupts(|| {
        let mut next = MMIO_NEXT.lock();
        let v = *next;
        *next += (pages + 1) * PAGE_SIZE as u64; // arada bir boş sayfa bırak
        assert!(*next <= MMIO_END, "MMIO adres alanı doldu");
        v
    });
    let flags = PageFlags::WRITABLE | PageFlags::NO_EXECUTE | paging::cache_flags(cache);
    paging::with_kernel(|pt| {
        for i in 0..pages {
            let off = i * PAGE_SIZE as u64;
            pt.map(virt + off, start + off, flags)
                .expect("MMIO eşlemesi başarısız");
        }
    });
    (virt + (phys - start)) as *mut u8
}

/// MMIO yazmaçları için önbelleksiz eşleme.
pub fn map_mmio(phys: u64, size: usize) -> *mut u8 {
    map_physical(phys, size, CacheMode::Uncached)
}

// ───────────────────────── Kernel yığınları ─────────────────────────

static KSTACK_NEXT: Mutex<u64> = Mutex::new(KSTACK_BASE);
static KSTACK_FREE: Mutex<alloc::vec::Vec<(u64, usize)>> = Mutex::new(alloc::vec::Vec::new());

/// Altında eşlenmemiş bir koruma sayfası olan kernel yığını ayırır; yığının tepesini döner.
pub fn alloc_kernel_stack(size: usize) -> Option<u64> {
    let pages = size.div_ceil(PAGE_SIZE);
    // Önce aynı boyutta serbest bırakılmış bir yığını yeniden kullan.
    let reused = crate::arch::without_interrupts(|| {
        let mut free = KSTACK_FREE.lock();
        free.iter()
            .position(|&(_, p)| p == pages)
            .map(|i| free.swap_remove(i).0)
    });
    if let Some(top) = reused {
        return Some(top);
    }
    let base = crate::arch::without_interrupts(|| {
        let mut next = KSTACK_NEXT.lock();
        let b = *next + PAGE_SIZE as u64; // koruma sayfası
        *next = b + (pages * PAGE_SIZE) as u64;
        b
    });
    paging::with_kernel(|pt| {
        for i in 0..pages {
            let phys = frame::alloc()?;
            pt.map(
                base + (i * PAGE_SIZE) as u64,
                phys,
                PageFlags::WRITABLE | PageFlags::NO_EXECUTE,
            )
            .ok()?;
        }
        Some(())
    })?;
    Some(base + (pages * PAGE_SIZE) as u64)
}

/// Bir kernel yığınını yeniden kullanılmak üzere geri verir.
pub fn free_kernel_stack(top: u64, size: usize) {
    let pages = size.div_ceil(PAGE_SIZE);
    crate::arch::without_interrupts(|| KSTACK_FREE.lock().push((top, pages)));
}

static VMALLOC_NEXT: Mutex<u64> = Mutex::new(VMALLOC_BASE);

/// Fiziksel olarak bitişik olması gerekmeyen büyük bir kernel bellek alanı
/// ayırır (sayfa sayfa eşlenir; serbest bırakılmaz).
pub fn alloc_virtual(size: usize) -> Option<*mut u8> {
    let pages = size.div_ceil(PAGE_SIZE);
    let base = crate::arch::without_interrupts(|| {
        let mut next = VMALLOC_NEXT.lock();
        let b = *next;
        *next = b + ((pages + 1) * PAGE_SIZE) as u64; // arada koruma sayfası
        b
    });
    paging::with_kernel(|pt| {
        for i in 0..pages {
            let phys = frame::alloc_zeroed()?;
            pt.map(base + (i * PAGE_SIZE) as u64, phys, PageFlags::WRITABLE | PageFlags::NO_EXECUTE).ok()?;
        }
        Some(())
    })?;
    Some(base as *mut u8)
}

/// Bootloader'ın kullandığı belleği geri kazanır.
///
/// # Güvenlik
/// Limine yanıtlarına (bellek haritası dışında) artık erişilmemeli ve
/// bootloader yığını kullanılmıyor olmalıdır.
pub unsafe fn reclaim_bootloader_memory() -> u64 {
    let memmap = boot::MEMMAP.response().unwrap();
    // Bellek haritasının kendisi de bu bölgelerde: önce kopyala.
    let mut regions = [(0u64, 0u64); MAX_REGIONS];
    let mut n = 0;
    for e in memmap.entries() {
        if e.type_ == limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE && n < MAX_REGIONS {
            regions[n] = (e.base, e.length);
            n += 1;
        }
    }
    // Çekirdek dosyası (sembol tablosu, /proc/cekirdek) bu bölgelerde
    // olabilir: o sayfalar geri verilmez.
    let kf = boot::kernel_file();
    let keep = if kf.is_empty() {
        (0, 0)
    } else {
        let start = virt_to_phys(kf.as_ptr() as u64) & !0xFFF;
        let end = (virt_to_phys(kf.as_ptr() as u64) + kf.len() as u64 + 0xFFF) & !0xFFF;
        (start, end)
    };
    let mut total = 0;
    for &(base, len) in &regions[..n] {
        let (base, len) = lowmem::clip(base, len);
        if len == 0 {
            continue;
        }
        let end = base + len;
        // [base, end) eksi [keep.0, keep.1)
        let parts = [(base, end.min(keep.0)), (base.max(keep.1), end)];
        let overlaps = keep.0 < end && base < keep.1;
        for (s, e) in if overlaps { parts.to_vec() } else { alloc::vec![(base, end)] } {
            if e > s {
                frame::add_region(s, e - s);
                total += e - s;
            }
        }
    }
    total
}

/// Kernel yığını ayırma sırasında kullanılan geçici tür.
pub type PhysAddr = u64;
pub type VirtAddr = u64;

/// Hata ayıklama: 1 MiB altındaki kullanılabilir bellek ayırıcıya verilmez,
/// bilinen bir desenle doldurulup düzenli denetlenir. Fiziksel adresi
/// yanlış hesaplanmış (ör. 0 tabanlı) bir yazma burada yakalanır.
pub mod lowmem {
    use super::phys_to_virt;
    use crate::sync::IrqMutex;

    pub const END: u64 = 0x10_0000;
    const PATTERN: u64 = 0xDB5A_DB5A_DB5A_DB5A;
    static RANGES: IrqMutex<([(u64, u64); 16], usize)> = IrqMutex::new(([(0, 0); 16], 0));

    /// Bölgeyi 1 MiB'ın üstüne kırpar; alttaki kısmı bekçiye kaydeder.
    pub fn clip(base: u64, len: u64) -> (u64, u64) {
        let end = base + len;
        if base < END {
            // Fiziksel 0. sayfa hiç kullanılmaz (boş işaretçi karışıklığı).
            let lo = base.max(0x1000);
            let hi = end.min(END);
            if hi > lo {
                let mut r = RANGES.lock();
                let i = r.1;
                if i < r.0.len() {
                    r.0[i] = (lo, hi);
                    r.1 += 1;
                }
            }
        }
        let b = base.max(END);
        (b, end.saturating_sub(b))
    }

    /// Deseni yazar ve bekçi görevini başlatır (geri kazanımdan sonra).
    pub fn arm() {
        if !super::DEBUG_MEM {
            return;
        }
        let (ranges, n) = *RANGES.lock();
        let mut total = 0;
        for &(lo, hi) in &ranges[..n] {
            let p = phys_to_virt(lo) as *mut u64;
            for i in 0..((hi - lo) / 8) as usize {
                unsafe { p.add(i).write_volatile(PATTERN) };
            }
            total += hi - lo;
        }
        log::debug!("Düşük bellek bekçisi: {} KiB izleniyor", total / 1024);
        crate::task::spawn("dusuk-bekci", || loop {
            check();
            super::frame::check_poison();
            super::heap::check_poison();
            crate::task::sleep_ms(20);
        });
    }

    /// Desen bozulmuşsa yazılanı günlüğe döker ve deseni onarır.
    pub fn check() {
        let (ranges, n) = *RANGES.lock();
        for &(lo, hi) in &ranges[..n] {
            let p = phys_to_virt(lo) as *mut u64;
            let words = ((hi - lo) / 8) as usize;
            let mut i = 0;
            while i < words {
                if unsafe { p.add(i).read_volatile() } != PATTERN {
                    let start = i & !7;
                    let mut dump = alloc::string::String::new();
                    for k in start..(start + 16).min(words) {
                        let v = unsafe { p.add(k).read_volatile() };
                        let _ = core::fmt::Write::write_fmt(&mut dump, format_args!(" {v:016x}"));
                    }
                    log::warn!("DÜŞÜK BELLEK YAZILDI: fiziksel {:#x}:{dump}", lo + start as u64 * 8);
                    for k in start..(start + 16).min(words) {
                        unsafe { p.add(k).write_volatile(PATTERN) };
                    }
                    i = start + 16;
                    continue;
                }
                i += 1;
            }
        }
    }
}
