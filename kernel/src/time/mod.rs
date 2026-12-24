//! Zaman yönetimi: TSC tabanlı monoton saat, APIC zamanlayıcı tıkları, RTC.

pub mod hpet;
pub mod pit;
pub mod rtc;

use core::sync::atomic::{AtomicU64, Ordering};

use log::{debug, info};

use crate::arch::{self, apic, interrupts};

/// Zamanlayıcı kesmesi frekansı.
pub const HZ: u64 = 250;

static TSC_HZ: AtomicU64 = AtomicU64::new(0);
static BOOT_TSC: AtomicU64 = AtomicU64::new(0);
static APIC_TICKS_PER_SEC: AtomicU64 = AtomicU64::new(0);
/// Gerçek zaman = açılış süresi + bu fark (nanosaniye). Açılışta RTC'den,
/// sonra `set_unix_ns` (NTP, `date -s`) ile ayarlanır.
static REAL_OFFSET_NS: AtomicU64 = AtomicU64::new(0);
static CENTURY_REG: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static TICKS: AtomicU64 = AtomicU64::new(0);

/// Zamanlayıcı tıkı başına çağrılacak fonksiyon (zamanlayıcı/planlayıcı).
static TICK_HOOK: AtomicU64 = AtomicU64::new(0);

pub fn set_tick_hook(f: fn(&mut interrupts::TrapFrame)) {
    TICK_HOOK.store(f as usize as u64, Ordering::Release);
}

/// `ms` milisaniye boyunca bir referans saatle bekler.
fn reference_wait_ms(ms: u64) {
    if hpet::available() {
        hpet::busy_wait_ns(ms * 1_000_000);
    } else {
        pit::wait_ms(ms);
    }
}

pub fn init() {
    BOOT_TSC.store(arch::rdtsc(), Ordering::Relaxed);
    if let Some(addr) = crate::acpi::try_info().and_then(|i| i.hpet_address) {
        if hpet::init(addr) {
            debug!("HPET: {} MHz", hpet::frequency() / 1_000_000);
        }
    }

    // TSC ve APIC zamanlayıcısını aynı 50 ms'lik aralıkta ölç; en iyi 3 ölçümün ortancası.
    let mut tsc_samples = [0u64; 3];
    let mut apic_samples = [0u64; 3];
    const MS: u64 = 50;
    for i in 0..3 {
        apic::timer_start_oneshot_masked(true);
        let t0 = arch::rdtsc();
        reference_wait_ms(MS);
        let t1 = arch::rdtsc();
        let elapsed = u32::MAX - apic::timer_current();
        apic::timer_stop();
        tsc_samples[i] = (t1 - t0) * 1000 / MS;
        apic_samples[i] = elapsed as u64 * 1000 / MS;
    }
    tsc_samples.sort_unstable();
    apic_samples.sort_unstable();
    TSC_HZ.store(tsc_samples[1], Ordering::Relaxed);
    APIC_TICKS_PER_SEC.store(apic_samples[1], Ordering::Relaxed);
    info!(
        "Saat         : TSC {} MHz, APIC zamanlayıcı {} MHz, referans {}",
        tsc_samples[1] / 1_000_000,
        apic_samples[1] * 16 / 1_000_000,
        if hpet::available() { "HPET" } else { "PIT" }
    );

    let century = crate::acpi::try_info()
        .and_then(|i| i.fadt)
        .map(|f| f.century_register)
        .unwrap_or(0);
    CENTURY_REG.store(century, Ordering::Relaxed);
    let dt = rtc::read(century);
    REAL_OFFSET_NS.store((dt.to_unix() * 1_000_000_000).saturating_sub(uptime_ns()), Ordering::Relaxed);
    info!("Tarih        : {dt} (UTC)");

    pit::disable_channel0();
    interrupts::register_handler(interrupts::vector::TIMER, timer_interrupt);
}

/// Bu CPU'da periyodik zamanlayıcı kesmesini başlatır.
pub fn start_local_timer() {
    let per_tick = APIC_TICKS_PER_SEC.load(Ordering::Relaxed) / HZ;
    apic::timer_periodic(per_tick as u32);
}

fn timer_interrupt(frame: &mut interrupts::TrapFrame) {
    if crate::smp::is_bsp() {
        TICKS.fetch_add(1, Ordering::Relaxed);
    }
    let hook = TICK_HOOK.load(Ordering::Acquire);
    if hook != 0 {
        let hook: fn(&mut interrupts::TrapFrame) = unsafe { core::mem::transmute(hook as usize) };
        hook(frame);
    }
}

pub fn tsc_hz() -> u64 {
    TSC_HZ.load(Ordering::Relaxed)
}

/// Açılıştan beri geçen süre (nanosaniye).
pub fn uptime_ns() -> u64 {
    let hz = TSC_HZ.load(Ordering::Relaxed);
    if hz == 0 {
        return 0;
    }
    let delta = arch::rdtsc().saturating_sub(BOOT_TSC.load(Ordering::Relaxed));
    (delta as u128 * 1_000_000_000 / hz as u128) as u64
}

pub fn uptime_ms() -> u64 {
    uptime_ns() / 1_000_000
}

/// Zamanlayıcı tık sayısı.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Unix zamanı (saniye).
pub fn now_unix() -> u64 {
    now_unix_ns() / 1_000_000_000
}

/// Unix zamanı nanosaniye olarak
pub fn now_unix_ns() -> u64 {
    REAL_OFFSET_NS.load(Ordering::Relaxed) + uptime_ns()
}

/// Sistem saatini ayarlar (Unix nanosaniye). `rtc`: donanım saatine de yaz.
/// Tekdüze saat (`uptime_ns`) etkilenmez.
pub fn set_unix_ns(t: u64, rtc: bool) {
    let old = now_unix_ns();
    REAL_OFFSET_NS.store(t.saturating_sub(uptime_ns()), Ordering::Relaxed);
    let diff = t as i128 - old as i128;
    info!("Saat ayarlandı: {} UTC ({:+} ms)", rtc::DateTime::from_unix(t / 1_000_000_000), diff / 1_000_000);
    if rtc {
        rtc::write(rtc::DateTime::from_unix(t / 1_000_000_000), CENTURY_REG.load(Ordering::Relaxed));
    }
}

pub fn now() -> rtc::DateTime {
    rtc::DateTime::from_unix(now_unix())
}

/// Meşgul bekleme (planlayıcı yokken veya çok kısa süreler için).
pub fn busy_wait_ns(ns: u64) {
    let end = uptime_ns() + ns;
    while uptime_ns() < end {
        core::hint::spin_loop();
    }
}

pub fn busy_wait_ms(ms: u64) {
    busy_wait_ns(ms * 1_000_000);
}
