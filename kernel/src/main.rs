//! Larp işletim sistemi çekirdeği.

#![no_std]
#![no_main]
#![allow(dead_code)]

mod arch;
mod boot;
mod debug;
mod drivers;
mod logger;
mod panic;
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

    println!();
    println!("\x1b[1;32m[ OK ]\x1b[0m Çekirdek hazır. \x1b[90m(Aşama 3 tamamlandı)\x1b[0m");

    arch::halt_forever()
}

fn load_kernel_symbols() {
    if let Some(file) = boot::EXECUTABLE_FILE.response() {
        let file = file.executable_file();
        let image: &'static [u8] = file.data();
        let n = unsafe { debug::symbols::init_from_elf(image) };
        debug!("Kernel sembolleri yüklendi: {n}");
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
    info!(
        "Bellek       : {} kullanılabilir, {} geri alınabilir ({} bölge)",
        Bytes(usable),
        Bytes(reclaimable),
        memmap.entries().len()
    );
    debug!("En yüksek RAM adresi: {:#x}", highest);
}
