//! Yerel APIC (xAPIC MMIO veya x2APIC MSR arayüzü) ve I/O APIC.

use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use log::debug;
use spin::Mutex;

use super::cpu::{self, msr};
use super::interrupts::vector;

const REG_ID: u32 = 0x20;
const REG_TPR: u32 = 0x80;
const REG_EOI: u32 = 0xB0;
const REG_SVR: u32 = 0xF0;
const REG_ESR: u32 = 0x280;
const REG_ICR_LOW: u32 = 0x300;
const REG_ICR_HIGH: u32 = 0x310;
const REG_LVT_TIMER: u32 = 0x320;
const REG_LVT_LINT0: u32 = 0x350;
const REG_LVT_LINT1: u32 = 0x360;
const REG_LVT_ERROR: u32 = 0x370;
const REG_TIMER_INIT: u32 = 0x380;
const REG_TIMER_CURRENT: u32 = 0x390;
const REG_TIMER_DIV: u32 = 0x3E0;

const LVT_MASKED: u32 = 1 << 16;
const TIMER_PERIODIC: u32 = 1 << 17;
const TIMER_TSC_DEADLINE: u32 = 2 << 17;

static X2APIC: AtomicBool = AtomicBool::new(false);
static MMIO_BASE: AtomicU64 = AtomicU64::new(0);

#[inline]
fn read(reg: u32) -> u32 {
    if X2APIC.load(Ordering::Relaxed) {
        cpu::rdmsr(0x800 + (reg >> 4)) as u32
    } else {
        unsafe {
            ptr::read_volatile((MMIO_BASE.load(Ordering::Relaxed) + reg as u64) as *const u32)
        }
    }
}

#[inline]
fn write(reg: u32, value: u32) {
    if X2APIC.load(Ordering::Relaxed) {
        unsafe { cpu::wrmsr(0x800 + (reg >> 4), value as u64) };
    } else {
        unsafe {
            ptr::write_volatile(
                (MMIO_BASE.load(Ordering::Relaxed) + reg as u64) as *mut u32,
                value,
            )
        };
    }
}

/// Bu CPU'nun APIC kimliği.
pub fn id() -> u32 {
    if X2APIC.load(Ordering::Relaxed) {
        read(REG_ID)
    } else {
        read(REG_ID) >> 24
    }
}

pub fn is_x2apic() -> bool {
    X2APIC.load(Ordering::Relaxed)
}

/// BSP'de bir kez: APIC modunu seçer ve MMIO eşlemesini yapar.
pub fn init_global(phys_base: u64) {
    let base_msr = cpu::rdmsr(msr::IA32_APIC_BASE);
    // Firmware x2APIC'i açmışsa (bit 10) xAPIC'e geri dönülemez; onu kullan.
    let x2 = base_msr & (1 << 10) != 0 || cpu::features().x2apic;
    X2APIC.store(x2, Ordering::Relaxed);
    if !x2 {
        MMIO_BASE.store(
            crate::mm::map_mmio(phys_base, 4096) as u64,
            Ordering::Relaxed,
        );
    }
    debug!(
        "Yerel APIC: {} (fiziksel {:#x})",
        if x2 { "x2APIC" } else { "xAPIC" },
        phys_base
    );
}

/// Bu CPU'nun yerel APIC'ini etkinleştirir.
pub fn init_local() {
    let mut base = cpu::rdmsr(msr::IA32_APIC_BASE) | (1 << 11);
    if X2APIC.load(Ordering::Relaxed) {
        base |= 1 << 10;
    }
    unsafe { cpu::wrmsr(msr::IA32_APIC_BASE, base) };

    write(REG_TPR, 0);
    write(REG_LVT_TIMER, LVT_MASKED);
    write(REG_LVT_LINT0, LVT_MASKED);
    write(REG_LVT_LINT1, LVT_MASKED);
    write(REG_LVT_ERROR, LVT_MASKED);
    write(REG_ESR, 0);
    write(REG_ESR, 0);
    // Yazılımsal etkinleştirme + sahte kesme vektörü.
    write(REG_SVR, 0x100 | vector::SPURIOUS as u32);
    eoi();
}

#[inline]
pub fn eoi() {
    write(REG_EOI, 0);
}

/// Zamanlayıcıyı tek seferlik maskeli olarak başlatır (kalibrasyon için).
pub fn timer_start_oneshot_masked(divide_16: bool) {
    write(REG_TIMER_DIV, if divide_16 { 0x3 } else { 0xB });
    write(REG_LVT_TIMER, LVT_MASKED | vector::TIMER as u32);
    write(REG_TIMER_INIT, u32::MAX);
}

pub fn timer_current() -> u32 {
    read(REG_TIMER_CURRENT)
}

pub fn timer_stop() {
    write(REG_TIMER_INIT, 0);
}

/// Periyodik zamanlayıcı (`ticks` = 16'ya bölünmüş APIC saat darbesi).
pub fn timer_periodic(ticks: u32) {
    write(REG_TIMER_DIV, 0x3);
    write(REG_LVT_TIMER, TIMER_PERIODIC | vector::TIMER as u32);
    write(REG_TIMER_INIT, ticks.max(1));
}

pub fn timer_tsc_deadline_mode() {
    write(REG_LVT_TIMER, TIMER_TSC_DEADLINE | vector::TIMER as u32);
}

/// ICR üzerinden bir CPU'ya kesme gönderir.
pub fn send_ipi(dest_apic: u32, vec: u8) {
    send_icr(dest_apic, vec as u32 | (1 << 14));
}

/// Kendisi hariç tüm CPU'lara kesme gönderir.
pub fn broadcast_ipi(vec: u8) {
    // Hedef kısaltması 0b11 = kendisi hariç hepsi.
    let low = vec as u32 | (1 << 14) | (3 << 18);
    if X2APIC.load(Ordering::Relaxed) {
        unsafe { cpu::wrmsr(0x830, low as u64) };
    } else {
        write(REG_ICR_HIGH, 0);
        write(REG_ICR_LOW, low);
        wait_icr();
    }
}

fn send_icr(dest: u32, low: u32) {
    if X2APIC.load(Ordering::Relaxed) {
        unsafe { cpu::wrmsr(0x830, ((dest as u64) << 32) | low as u64) };
    } else {
        write(REG_ICR_HIGH, dest << 24);
        write(REG_ICR_LOW, low);
        wait_icr();
    }
}

fn wait_icr() {
    while read(REG_ICR_LOW) & (1 << 12) != 0 {
        core::hint::spin_loop();
    }
}

// ───────────────────────────── I/O APIC ─────────────────────────────

struct IoApic {
    base: u64,
    gsi_base: u32,
    count: u32,
}

static IOAPICS: Mutex<alloc::vec::Vec<IoApic>> = Mutex::new(alloc::vec::Vec::new());

impl IoApic {
    fn read(&self, reg: u32) -> u32 {
        unsafe {
            ptr::write_volatile(self.base as *mut u32, reg);
            ptr::read_volatile((self.base + 0x10) as *const u32)
        }
    }
    fn write(&self, reg: u32, v: u32) {
        unsafe {
            ptr::write_volatile(self.base as *mut u32, reg);
            ptr::write_volatile((self.base + 0x10) as *mut u32, v);
        }
    }
}

pub fn init_ioapics() {
    let info = crate::acpi::info();
    let mut list = IOAPICS.lock();
    for io in &info.io_apics {
        let base = crate::mm::map_mmio(io.address as u64, 4096) as u64;
        let mut a = IoApic {
            base,
            gsi_base: io.gsi_base,
            count: 0,
        };
        a.count = ((a.read(1) >> 16) & 0xFF) + 1;
        // Tüm girişleri maskele.
        for i in 0..a.count {
            a.write(0x10 + i * 2, 1 << 16);
            a.write(0x11 + i * 2, 0);
        }
        debug!(
            "I/O APIC #{}: {:#x}, GSI {}-{}",
            io.id,
            io.address,
            a.gsi_base,
            a.gsi_base + a.count - 1
        );
        list.push(a);
    }
}

/// Bir GSI'yi belirtilen CPU'daki vektöre yönlendirir.
pub fn route_gsi(gsi: u32, vec: u8, dest_apic: u32, active_low: bool, level: bool) -> bool {
    let list = IOAPICS.lock();
    let Some(a) = list
        .iter()
        .find(|a| gsi >= a.gsi_base && gsi < a.gsi_base + a.count)
    else {
        return false;
    };
    let idx = gsi - a.gsi_base;
    let mut low = vec as u32;
    if active_low {
        low |= 1 << 13;
    }
    if level {
        low |= 1 << 15;
    }
    let high = if X2APIC.load(Ordering::Relaxed) {
        dest_apic << 24
    } else {
        (dest_apic & 0xFF) << 24
    };
    a.write(0x11 + idx * 2, high);
    a.write(0x10 + idx * 2, low);
    true
}

/// ISA IRQ'sunu (ACPI geçersiz kılmalarını dikkate alarak) bir vektöre yönlendirir.
pub fn route_isa_irq(irq: u8, vec: u8) -> bool {
    let (gsi, flags) = crate::acpi::isa_irq_to_gsi(irq);
    let active_low = flags & 3 == 3;
    let level = (flags >> 2) & 3 == 3;
    route_gsi(gsi, vec, id(), active_low, level)
}

pub fn mask_gsi(gsi: u32) {
    let list = IOAPICS.lock();
    if let Some(a) = list
        .iter()
        .find(|a| gsi >= a.gsi_base && gsi < a.gsi_base + a.count)
    {
        let idx = gsi - a.gsi_base;
        let low = a.read(0x10 + idx * 2);
        a.write(0x10 + idx * 2, low | (1 << 16));
    }
}
