//! High Precision Event Timer (yalnızca serbest çalışan sayaç olarak).

use core::ptr;
use core::sync::atomic::{AtomicU64, Ordering};

static BASE: AtomicU64 = AtomicU64::new(0);
static PERIOD_FS: AtomicU64 = AtomicU64::new(0);

pub fn init(phys: u64) -> bool {
    let base = crate::mm::map_mmio(phys, 1024) as u64;
    let caps = unsafe { ptr::read_volatile(base as *const u64) };
    let period = caps >> 32;
    if period == 0 || period > 100_000_000 {
        return false;
    }
    unsafe {
        let conf = (base + 0x10) as *mut u64;
        // Sayacı durdur, sıfırla, yeniden başlat (eski yönlendirme kapalı).
        ptr::write_volatile(conf, ptr::read_volatile(conf) & !3);
        ptr::write_volatile((base + 0xF0) as *mut u64, 0);
        ptr::write_volatile(conf, ptr::read_volatile(conf) | 1);
    }
    BASE.store(base, Ordering::Relaxed);
    PERIOD_FS.store(period, Ordering::Relaxed);
    true
}

pub fn available() -> bool {
    BASE.load(Ordering::Relaxed) != 0
}

pub fn counter() -> u64 {
    unsafe { ptr::read_volatile((BASE.load(Ordering::Relaxed) + 0xF0) as *const u64) }
}

/// Sayaç frekansı (Hz).
pub fn frequency() -> u64 {
    1_000_000_000_000_000 / PERIOD_FS.load(Ordering::Relaxed).max(1)
}

/// En az `ns` nanosaniye bekler.
pub fn busy_wait_ns(ns: u64) {
    let ticks = (ns as u128 * 1_000_000 / PERIOD_FS.load(Ordering::Relaxed).max(1) as u128) as u64;
    let start = counter();
    while counter().wrapping_sub(start) < ticks {
        core::hint::spin_loop();
    }
}
