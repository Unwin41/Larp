//! x86_64 mimarisine özgü yardımcılar.

pub mod port;

use ::x86_64::instructions::{hlt, interrupts};

/// Kesmeleri kapatıp işlemciyi sonsuza dek durdurur.
pub fn halt_forever() -> ! {
    interrupts::disable();
    loop {
        hlt();
    }
}

/// Kesmeler açıkken bir sonraki kesmeye kadar bekleyen boşta döngüsü.
#[allow(dead_code)]
pub fn idle_loop() -> ! {
    loop {
        hlt();
    }
}

/// Verilen kapanışı kesmeler kapalıyken çalıştırır (kilit + kesme kilitlenmesini önler).
#[inline]
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    interrupts::without_interrupts(f)
}

/// Zaman damgası sayacı (TSC).
#[allow(dead_code)]
#[inline]
pub fn rdtsc() -> u64 {
    unsafe { core::arch::x86_64::_rdtsc() }
}
