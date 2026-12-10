//! x86_64 mimarisine özgü kod.

pub mod apic;
pub mod cpu;
pub mod fpu;
pub mod idle;
pub mod gdt;
pub mod interrupts;
pub mod pic;
pub mod port;
pub mod stack;
pub mod uaccess;

/// Önyükleme işlemcisinde (BSP) temel CPU yapılarını kurar.
pub fn init_bsp() {
    let features = cpu::features();
    cpu::enable_features(&features);
    let (tables, ist) = unsafe { gdt::bsp_tables() };
    gdt::load(tables, ist);
    interrupts::init_idt();
    interrupts::load_idt();
}

/// Kesmeleri kapatıp işlemciyi sonsuza dek durdurur.
pub fn halt_forever() -> ! {
    interrupts::disable();
    loop {
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

/// Kesmeyi bekler.
#[inline]
pub fn hlt() {
    unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
}

/// Kesmeleri açıp bir sonraki kesmeye kadar uyur (yarış durumu olmadan).
#[inline]
pub fn enable_and_hlt() {
    unsafe { core::arch::asm!("sti; hlt", options(nomem, nostack)) };
}

/// Verilen kapanışı kesmeler kapalıyken çalıştırır (kilit + kesme kilitlenmesini önler).
#[inline]
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    let was_enabled = interrupts::are_enabled();
    if was_enabled {
        interrupts::disable();
    }
    let r = f();
    if was_enabled {
        interrupts::enable();
    }
    r
}

/// Zaman damgası sayacı (TSC).
#[inline]
pub fn rdtsc() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}
