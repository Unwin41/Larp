//! İşlemcinin boşta beklemesi: HLT ya da MONITOR/MWAIT.
//!
//! MWAIT varsa boşta bekleyen işlemci `need_resched` bayrağını izler; bayrağa
//! yazılması ya da bir kesme işlemciyi uyandırır. Uzun süre boş kalan
//! işlemciler daha derin uyku durumları (C-state) ister; ancak yerel APIC
//! zamanlayıcısı derin uykuda da çalışıyorsa (ARAT) — yoksa zamanlayıcı
//! kesmesi durur ve işlemci uyanmayabilir.

use core::arch::x86_64::{__cpuid, __cpuid_count};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

static MWAIT: AtomicBool = AtomicBool::new(false);
/// Derin bekleme için MWAIT ipucu (EAX); 0 = yalnızca C1
static DEEP_HINT: AtomicU32 = AtomicU32::new(0);
static DEEP_STATE: AtomicU32 = AtomicU32::new(1);

/// Bu kadar tık art arda boş kalan işlemci derin uykuya geçer (HZ=250 → 100 ms).
pub const DEEP_AFTER_TICKS: u64 = 25;

/// İşlemci özelliklerini okur (BSP'de bir kez).
pub fn init() {
    let l1 = __cpuid(1);
    let max = __cpuid(0).eax;
    // CPUID.01H:ECX[3] MONITOR/MWAIT
    if l1.ecx & (1 << 3) == 0 || max < 5 {
        return;
    }
    let l5 = __cpuid_count(5, 0);
    MWAIT.store(true, Ordering::Release);
    // ARAT (CPUID.06H:EAX[2]): APIC zamanlayıcısı derin uykuda da sayar.
    let arat = max >= 6 && __cpuid(6).eax & (1 << 2) != 0;
    if !arat {
        return;
    }
    // EDX: C0..C7 için desteklenen alt durum sayıları (4'er bit). En derin
    // C6'ya kadar olan durumu seç (daha derini uyanma süresini çok uzatır).
    let mut best = 0;
    for c in 1..=3u32 {
        // alan c → C(c) durumu, MWAIT ipucunda (c)<<4; C6 genelde alan 3'tür
        let subs = (l5.edx >> (4 * c)) & 0xF;
        if subs > 0 {
            best = c;
        }
    }
    if best > 0 {
        let subs = (l5.edx >> (4 * best)) & 0xF;
        DEEP_HINT.store((best << 4) | (subs - 1), Ordering::Release);
        DEEP_STATE.store(best + 1, Ordering::Release);
    }
}

pub fn has_mwait() -> bool {
    MWAIT.load(Ordering::Acquire)
}

pub fn describe() -> alloc::string::String {
    if !has_mwait() {
        return alloc::string::String::from("HLT");
    }
    match DEEP_HINT.load(Ordering::Relaxed) {
        0 => alloc::string::String::from("MWAIT (C1)"),
        h => alloc::format!("MWAIT (C1, uzun boşlukta C{} ipucu {h:#x})", DEEP_STATE.load(Ordering::Relaxed)),
    }
}

/// Kesmeler kapalıyken çağrılır: `flag` false iken ve kesme gelmedikçe bekler,
/// dönüşte kesmeler açıktır.
pub fn wait(flag: &AtomicBool, idle_streak: u64) {
    if !has_mwait() {
        super::enable_and_hlt();
        return;
    }
    let hint = if idle_streak >= DEEP_AFTER_TICKS { DEEP_HINT.load(Ordering::Relaxed) } else { 0 };
    unsafe {
        core::arch::asm!("monitor", in("rax") flag as *const AtomicBool, in("ecx") 0, in("edx") 0, options(nostack));
    }
    if flag.load(Ordering::Acquire) {
        super::interrupts::enable();
        return;
    }
    // STI bir sonraki komut bitene dek kesmeleri geciktirir: arada gelen
    // kesme MWAIT'i uyandırır, kaybolmaz (HLT ile aynı düzen).
    unsafe { core::arch::asm!("sti", "mwait", in("eax") hint, in("ecx") 0, options(nostack)) };
}
