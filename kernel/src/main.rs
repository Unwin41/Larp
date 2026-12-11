//! Larp işletim sistemi çekirdeği.

#![no_std]
#![no_main]
#![allow(dead_code)]

extern crate alloc;

mod acpi;
mod acpi_rt;
mod aml;
mod arch;
mod block;
mod boot;
mod debug;
mod drivers;
mod elf;
mod fs;
mod futex;
mod local;
mod logger;
mod mm;
mod net;
mod panic;
mod power;
mod proc;
mod shm;
mod signal;
mod smp;
mod sync;
mod syscall;
mod task;
mod time;
mod util;

use log::{LevelFilter, debug, error, info, warn};
use noto_sans_mono_bitmap::{FontWeight, RasterHeight};

use drivers::console::{self, TextStyle, palette};
use util::Bytes;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Kernel giriş noktası. Limine bizi 64-bit long mode'da, higher-half adreste,
/// kesmeler kapalı ve geçerli bir yığınla buraya getirir.
#[unsafe(no_mangle)]
extern "C" fn kmain() -> ! {
    drivers::serial::init();
    logger::init(LevelFilter::Debug);

    if !boot::BASE_REVISION.is_supported() {
        error!(
            "Bootloader istenen Limine base revision'ı desteklemiyor (gerçek: {:?})",
            boot::BASE_REVISION.actual_revision()
        );
        arch::halt_forever();
    }

    arch::init_bsp();
    load_kernel_symbols();

    let has_console = console::init();
    if has_console {
        draw_header();
    } else {
        warn!("Framebuffer bulunamadı; yalnızca seri çıktı kullanılacak");
    }

    info!("Larp {VERSION} başlatılıyor");
    print_boot_info();
    print_cpu_info();
    print_memory_map();

    mm::init();
    debug::symbols::relocate(|size| {
        let layout = core::alloc::Layout::from_size_align(size, 8).unwrap();
        unsafe { alloc::alloc::alloc(layout) }
    });
    console::with(|c| {
        if !c.framebuffer().enable_shadow() {
            warn!("Ekran için gölge tampon ayrılamadı");
        }
        c.enable_grid();
    });

    // Bootloader yığınından, koruma sayfalı kendi kernel yığınımıza geç.
    let stack = mm::alloc_kernel_stack(task::KERNEL_STACK_SIZE).expect("açılış yığını ayrılamadı");
    BOOT_STACK_TOP.store(stack, core::sync::atomic::Ordering::Relaxed);
    unsafe { arch::stack::switch_to_stack(stack, kmain_stage2) }
}

static BOOT_STACK_TOP: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Açılışın ikinci aşaması: kendi sayfa tablolarımız, heap ve yığınımızla.
extern "C" fn kmain_stage2() -> ! {
    heap_self_test();

    acpi::init();
    init_interrupt_controllers();
    smp::init_bsp();
    task::init(BOOT_STACK_TOP.load(core::sync::atomic::Ordering::Relaxed));
    time::init();
    time::start_local_timer();
    arch::interrupts::enable();
    syscall::init_cpu();
    smp::start_aps();
    // Modül listesi bootloader belleğinde: geri kazanmadan önce initrd'yi aç.
    fs::init();
    // Yanıt vermeyen bir AP Limine'nin yığınında olabilir: o zaman geri alma.
    let reclaimed = if smp::aps_settled() {
        unsafe { mm::reclaim_bootloader_memory() }
    } else {
        warn!("Bazı işlemciler başlamadı: bootloader belleği geri alınmıyor");
        0
    };
    mm::lowmem::arm();
    debug!("Bootloader belleği geri kazanıldı: {}", Bytes(reclaimed));
    let ports = drivers::ps2::init();
    if ports.keyboard {
        drivers::keyboard::init();
    }
    if ports.mouse {
        drivers::mouse::init();
    }
    drivers::tty::init();
    drivers::pci::init();
    acpi_rt::init();
    block::init();
    drivers::ahci::init();
    drivers::virtio::blk::init();
    drivers::nvme::init();
    drivers::virtio::net::init();
    drivers::e1000::init();
    drivers::rtl8168::init();
    drivers::usb::init();
    drivers::hda::init();
    fs::mount_root_from_cmdline();
    fs::automount();
    net::init();
    proc::init();
    signal::init();
    scheduler_self_test();

    println!();
    println!("\x1b[1;32m[ OK ]\x1b[0m Çekirdek hazır. \x1b[90m(Larp {VERSION})\x1b[0m");
    match proc::start_init() {
        Ok(pid) => info!("/bin/init başlatıldı (pid {pid})"),
        Err(e) => {
            error!("/bin/init başlatılamadı: {}", larp_abi::errno::describe(e));
            println!(
                "\x1b[1;31m/bin/init başlatılamadı:\x1b[0m {}",
                larp_abi::errno::describe(e)
            );
        }
    }
    // Açılış görevi işini bitirdi; CPU'yu diğer görevlere bırak.
    task::exit_current()
}

fn init_interrupt_controllers() {
    use arch::{apic, interrupts, pic};
    pic::disable();
    let info = acpi::info();
    let lapic = if info.local_apic_address != 0 {
        info.local_apic_address
    } else {
        0xFEE0_0000
    };
    apic::init_global(lapic);
    apic::init_local();
    interrupts::set_eoi_hook(apic::eoi);
    apic::init_ioapics();
}

/// Zamanlayıcı testi: birden çok görev, uyku ve bloklayan mutex.
fn scheduler_self_test() {
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicU64, Ordering};

    let counter = Arc::new(sync::Mutex::new(0u64));
    let done = Arc::new(AtomicU64::new(0));
    let wq = Arc::new(task::WaitQueue::new());
    let start = time::uptime_ms();
    for i in 0..8 {
        let counter = counter.clone();
        let done = done.clone();
        let wq = wq.clone();
        task::spawn("test", move || {
            for _ in 0..2000 {
                *counter.lock() += 1;
            }
            task::sleep_ms(10 * i);
            done.fetch_add(1, Ordering::SeqCst);
            wq.wake_all();
        });
    }
    wq.wait_until_uninterruptible(|| done.load(Ordering::SeqCst) == 8);
    let total = *counter.lock();
    assert_eq!(total, 16_000);
    let mut cpus = alloc::collections::BTreeSet::new();
    for t in task::list_threads() {
        cpus.insert(t.last_cpu);
    }
    info!(
        "Zamanlayıcı testi başarılı: 8 görev, sayaç {total}, {} ms, {} görev kayıtlı",
        time::uptime_ms() - start,
        task::thread_count()
    );
}

/// Heap ve sayfa ayırıcının temel doğruluk testi.
fn heap_self_test() {
    use alloc::boxed::Box;
    use alloc::collections::BTreeMap;
    use alloc::string::String;
    use alloc::vec::Vec;

    let before = mm::frame::stats().free_bytes;

    let b = Box::new(0x1234_5678u64);
    assert_eq!(*b, 0x1234_5678);

    let mut v: Vec<u64> = (0..10_000).collect();
    v.retain(|x| x % 3 == 0);
    assert_eq!(
        v.iter().sum::<u64>(),
        (0..10_000u64).filter(|x| x % 3 == 0).sum()
    );

    let mut m = BTreeMap::new();
    for i in 0..1000u32 {
        m.insert(i.wrapping_mul(2_654_435_761), i);
    }
    assert_eq!(m.len(), 1000);

    let mut s = String::new();
    for w in ["Larp", " ", "çekirdeği", " ", "çalışıyor"] {
        s.push_str(w);
    }
    assert_eq!(s, "Larp çekirdeği çalışıyor");

    // Büyük ayırmalar (buddy yolu) ve parçalanma testi.
    let mut bigs: Vec<Vec<u8>> = (0..32)
        .map(|i| alloc::vec![i as u8; 8192 + i * 4096])
        .collect();
    for (i, b) in bigs.iter().enumerate() {
        assert!(b.iter().all(|&x| x == i as u8));
    }
    bigs.clear();
    drop((b, v, m, s, bigs));

    // Sayfa ayırıcı: ayır/serbest bırak, kardeş birleştirme sonrası aynı boş miktar.
    let pages: Vec<u64> = (0..512).filter_map(|_| mm::frame::alloc()).collect();
    for p in &pages {
        unsafe { mm::frame::free(*p) };
    }
    drop(pages);

    let after = mm::frame::stats().free_bytes;
    info!(
        "Heap testi başarılı (heap: {} kullanımda, {} slab sayfası, boş bellek farkı {})",
        Bytes(mm::heap::used_bytes() as u64),
        mm::heap::slab_pages(),
        Bytes(before.saturating_sub(after))
    );
}

fn load_kernel_symbols() {
    if let Some(file) = boot::EXECUTABLE_FILE.response() {
        let file = file.executable_file();
        let image: &'static [u8] = file.data();
        let n = unsafe { debug::symbols::init_from_elf(image) };
        debug!("Kernel sembolleri yüklendi: {n}");
        boot::save_boot_info();
        apply_cmdline(boot::cmdline());
    }
}

/// Çekirdek komut satırı (limine.conf `cmdline:`) seçenekleri.
fn apply_cmdline(cmdline: &'static str) {
    if !cmdline.is_empty() {
        info!("Komut satırı : {cmdline}");
    }
    for opt in cmdline.split_ascii_whitespace() {
        match opt {
            "aslr=0" | "norandmaps" => proc::ASLR.store(false, core::sync::atomic::Ordering::Relaxed),
            o if o.starts_with("root=") => fs::set_root_spec(&o[5..]),
            _ => {}
        }
    }
}

fn print_cpu_info() {
    let mut vbuf = [0u8; 12];
    let mut bbuf = [0u8; 48];
    let f = arch::cpu::features();
    info!(
        "İşlemci      : {} ({})",
        arch::cpu::brand(&mut bbuf),
        arch::cpu::vendor(&mut vbuf)
    );
    debug!(
        "CPU özellikleri: NX={} SMEP={} SMAP={} UMIP={} x2APIC={} TSC-deadline={} sabit-TSC={} 1G-sayfa={} hypervisor={}",
        f.nx,
        f.smep,
        f.smap,
        f.umip,
        f.x2apic,
        f.tsc_deadline,
        f.invariant_tsc,
        f.pdpe1gb,
        f.hypervisor
    );
}

/// Üst başlık çubuğunu çizer ve metin alanını altına yerleştirir.
fn draw_header() {
    const HEADER_H: usize = 76;
    console::with(|c| {
        let w = c.width();
        let fb = c.framebuffer();
        fb.fill_gradient_v(0, 0, w, HEADER_H, palette::SURFACE, palette::BACKGROUND);
        // Alt kenarda mavi→mor vurgu çizgisi
        for x in 0..w {
            let t = ((x * 255) / w.max(1)) as u8;
            let col = palette::ACCENT.blend(palette::ACCENT_2, t);
            fb.put_pixel(x, HEADER_H - 2, col);
            fb.put_pixel(x, HEADER_H - 1, col);
        }

        let title = TextStyle {
            weight: FontWeight::Bold,
            size: RasterHeight::Size32,
            fg: palette::ACCENT,
            bg: palette::SURFACE.blend(palette::BACKGROUND, 90),
        };
        let title_w = c.draw_text(24, 20, "Larp", title);
        let subtitle = TextStyle {
            weight: FontWeight::Regular,
            size: RasterHeight::Size16,
            fg: palette::MUTED,
            bg: palette::SURFACE.blend(palette::BACKGROUND, 150),
        };
        c.draw_text(
            24 + title_w + 14,
            36,
            concat!("v", env!("CARGO_PKG_VERSION"), " · x86_64"),
            subtitle,
        );
        c.set_text_top(HEADER_H + 16);
    });
}

fn print_boot_info() {
    if let Some(bl) = boot::BOOTLOADER_INFO.response() {
        info!("Bootloader   : {} {}", bl.name(), bl.version());
    }
    info!("Firmware     : {}", boot::firmware_name());
    info!(
        "Limine rev.  : {}",
        boot::BASE_REVISION.actual_revision().unwrap_or(0)
    );

    if let Some(fb) = boot::FRAMEBUFFER
        .response()
        .and_then(|r| r.framebuffers().first().copied())
    {
        info!(
            "Ekran        : {}x{}, {} bpp, pitch {}",
            fb.width, fb.height, fb.bpp, fb.pitch
        );
    }

    if let Some(hhdm) = boot::HHDM.response() {
        debug!("HHDM ofseti  : {:#018x}", hhdm.offset);
    }
    if let Some(addr) = boot::EXECUTABLE_ADDRESS.response() {
        debug!(
            "Kernel       : fiziksel {:#x} → sanal {:#x}",
            addr.physical_base, addr.virtual_base
        );
    }
    let (start, end) = util::kernel_bounds();
    info!("Kernel boyutu: {}", Bytes((end - start) as u64));
    if let Some(rsdp) = boot::RSDP.response() {
        debug!("ACPI RSDP    : {:p}", rsdp.address);
    }
}

fn print_memory_map() {
    let Some(memmap) = boot::MEMMAP.response() else {
        warn!("Bellek haritası alınamadı");
        return;
    };

    let mut usable = 0u64;
    let mut reclaimable = 0u64;
    let mut highest = 0u64;
    for entry in memmap.entries() {
        debug!(
            "  {:#014x} - {:#014x}  {:>10}  {}",
            entry.base,
            entry.base + entry.length,
            Bytes(entry.length),
            boot::memmap_type_name(entry.type_)
        );
        match entry.type_ {
            limine::memmap::MEMMAP_USABLE => usable += entry.length,
            limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE => reclaimable += entry.length,
            _ => {}
        }
        if matches!(
            entry.type_,
            limine::memmap::MEMMAP_USABLE
                | limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE
                | limine::memmap::MEMMAP_EXECUTABLE_AND_MODULES
                | limine::memmap::MEMMAP_ACPI_RECLAIMABLE
        ) {
            highest = highest.max(entry.base + entry.length);
        }
    }
    debug!(
        "Bellek haritası: {} kullanılabilir, {} geri alınabilir ({} bölge)",
        Bytes(usable),
        Bytes(reclaimable),
        memmap.entries().len()
    );
    debug!("En yüksek RAM adresi: {:#x}", highest);
}
