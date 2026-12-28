//! Zaman: monoton saat, uyku ve takvim tarihi.

use crate::dil;
use larp_abi::clock;

use crate::sys;

/// Açılıştan beri geçen nanosaniye.
pub fn monotonic_ns() -> u64 {
    sys::call(sys::nr::CLOCK, &[clock::MONOTONIC]).unwrap_or(0) as u64
}

pub fn uptime_ms() -> u64 {
    monotonic_ns() / 1_000_000
}

/// Unix zamanı (saniye, UTC).
pub fn unix_time() -> u64 {
    sys::call(sys::nr::CLOCK, &[clock::REALTIME]).unwrap_or(0) as u64
}

/// Unix zamanı (nanosaniye, UTC).
pub fn unix_time_ns() -> u64 {
    sys::call(sys::nr::CLOCK, &[clock::REALTIME_NS]).unwrap_or(0) as u64
}

/// Sistem saatini ayarlar (kök). `rtc`: donanım saatine de yazar.
pub fn set_unix_time_ns(t: u64, rtc: bool) -> crate::Result<()> {
    sys::call(sys::nr::SETTIME, &[t as usize, rtc as usize]).map(|_| ())
}

/// Uyur; Ctrl+C ile kesilirse `false`.
pub fn sleep_ns(ns: u64) -> bool {
    sys::call(sys::nr::SLEEP, &[ns as usize]).is_ok()
}

pub fn sleep_ms(ms: u64) -> bool {
    sleep_ns(ms * 1_000_000)
}

/// Basit takvim tarihi.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: u32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// 0 = Pazartesi
    pub weekday: u8,
}

impl DateTime {
    pub fn from_unix(t: u64) -> Self {
        let days = t / 86400;
        let rem = t % 86400;
        // 1970-01-01 Perşembe (3, Pazartesi = 0)
        let weekday = ((days + 3) % 7) as u8;
        // Howard Hinnant'ın civil_from_days algoritması
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (if m <= 2 { y + 1 } else { y }) as u32;
        Self {
            year,
            month: m,
            day: d,
            hour: (rem / 3600) as u8,
            minute: (rem / 60 % 60) as u8,
            second: (rem % 60) as u8,
            weekday,
        }
    }

    /// Takvim tarihinden Unix zamanı (alanlar UTC kabul edilir; `weekday`
    /// kullanılmaz). Geçersiz tarihte `None`.
    pub fn to_unix(&self) -> Option<u64> {
        let leap = |y: u32| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
        let mdays = [31, if leap(self.year) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        if self.year < 1970
            || !(1..=12).contains(&self.month)
            || self.day == 0
            || self.day > mdays[self.month as usize - 1]
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
        {
            return None;
        }
        let (y, m) = if self.month <= 2 {
            (self.year as i64 - 1, self.month as i64 + 12)
        } else {
            (self.year as i64, self.month as i64)
        };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (m - 3) + 2) / 5 + self.day as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        Some((days * 86_400 + self.hour as i64 * 3600 + self.minute as i64 * 60 + self.second as i64) as u64)
    }

    /// Yerel saat (bkz. [`tz_offset`]).
    pub fn now() -> Self {
        Self::from_unix_local(unix_time())
    }

    /// Unix zamanını yerel saate çevirir.
    pub fn from_unix_local(t: u64) -> Self {
        Self::from_unix((t as i64 + tz_offset()).max(0) as u64)
    }

    pub fn weekday_name(&self) -> &'static str {
        [
            dil!("Pazartesi", "Monday"),
            dil!("Salı", "Tuesday"),
            dil!("Çarşamba", "Wednesday"),
            dil!("Perşembe", "Thursday"),
            dil!("Cuma", "Friday"),
            dil!("Cumartesi", "Saturday"),
            dil!("Pazar", "Sunday"),
        ][self.weekday as usize % 7]
    }

    pub fn month_name(&self) -> &'static str {
        [
            dil!("Ocak", "January"), dil!("Şubat", "February"), dil!("Mart", "March"), dil!("Nisan", "April"), dil!("Mayıs", "May"), dil!("Haziran", "June"), dil!("Temmuz", "July"), dil!("Ağustos", "August"), dil!("Eylül", "September"),
            dil!("Ekim", "October"), dil!("Kasım", "November"), dil!("Aralık", "December"),
        ][(self.month as usize).clamp(1, 12) - 1]
    }
}

impl core::fmt::Display for DateTime {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{:02}.{:02}.{} {:02}:{:02}:{:02}",
            self.day, self.month, self.year, self.hour, self.minute, self.second
        )
    }
}

/// Süreyi "1 sa 2 dk 3 sn" biçiminde yazar.
pub struct Duration(pub u64);

impl core::fmt::Display for Duration {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let s = self.0;
        let (d, h, m, sec) = (s / 86400, s / 3600 % 24, s / 60 % 60, s % 60);
        if d > 0 {
            dil!(write!(f, "{d} gün " => "{d} days "))?;
        }
        if d > 0 || h > 0 {
            dil!(write!(f, "{h} sa " => "{h} h "))?;
        }
        if d > 0 || h > 0 || m > 0 {
            dil!(write!(f, "{m} dk " => "{m} min "))?;
        }
        dil!(write!(f, "{sec} sn" => "{sec} s"))
    }
}

/// Yerel saat farkı (saniye). `/etc/timezone` içinde "UTC+3", "+03:00" ya da "-5"
/// biçiminde okunur; dosya yoksa 0 (UTC). Değer birkaç saniye önbellekte tutulur,
/// böylece saat dilimi değişince çalışan programlar da kısa sürede uyar.
pub fn tz_offset() -> i64 {
    use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};
    static CACHE: AtomicI64 = AtomicI64::new(i64::MIN);
    static AT: AtomicU64 = AtomicU64::new(0);
    let now = uptime_ms();
    let c = CACHE.load(Ordering::Relaxed);
    if c != i64::MIN && now.wrapping_sub(AT.load(Ordering::Relaxed)) < 5000 {
        return c;
    }
    let v = crate::fs::read_to_string("/etc/timezone").ok().and_then(|s| parse_tz(s.trim())).unwrap_or(0);
    CACHE.store(v, Ordering::Relaxed);
    AT.store(now, Ordering::Relaxed);
    v
}

/// Saniye cinsinden saat farkını kurallı "UTC+3", "UTC+5:30", "UTC-4" ya da
/// "UTC" biçimine çevirir.
pub fn tz_name(off: i64) -> alloc::string::String {
    let sign = if off < 0 { '-' } else { '+' };
    let a = off.abs();
    let (h, m) = (a / 3600, a % 3600 / 60);
    if off == 0 {
        alloc::string::String::from("UTC")
    } else if m == 0 {
        alloc::format!("UTC{sign}{h}")
    } else {
        alloc::format!("UTC{sign}{h}:{m:02}")
    }
}

/// Saat dilimi yazısını ("UTC+3", "+03:30", "-5") saniyeye çevirir.
/// Geçerli aralık -12:00 ile +14:00 arasıdır.
pub fn parse_tz(s: &str) -> Option<i64> {
    let s = s.trim_start_matches("UTC").trim_start_matches("GMT");
    if s.is_empty() {
        return Some(0);
    }
    let (sign, rest) = match s.as_bytes()[0] {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => (1, s),
    };
    let (h, m) = match rest.split_once(':') {
        Some((h, m)) => (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?),
        None => (rest.parse::<i64>().ok()?, 0),
    };
    if !(0..60).contains(&m) || h < 0 {
        return None;
    }
    let v = sign * (h * 3600 + m * 60);
    if !(-12 * 3600..=14 * 3600).contains(&v) {
        return None;
    }
    Some(v)
}
