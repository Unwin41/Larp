//! Zaman: monoton saat, uyku ve takvim tarihi.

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

/// Duvar saatini ayarlar (Unix nanosaniye). Yalnızca kök; RTC'ye de yazılır.
pub fn set_unix_time_ns(t: u64) -> crate::Result<()> {
    sys::call(sys::nr::CLOCK_SET, &[clock::REALTIME_NS, t as usize]).map(|_| ())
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
            "Pazartesi",
            "Salı",
            "Çarşamba",
            "Perşembe",
            "Cuma",
            "Cumartesi",
            "Pazar",
        ][self.weekday as usize % 7]
    }

    pub fn month_name(&self) -> &'static str {
        [
            "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül",
            "Ekim", "Kasım", "Aralık",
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
            write!(f, "{d} gün ")?;
        }
        if d > 0 || h > 0 {
            write!(f, "{h} sa ")?;
        }
        if d > 0 || h > 0 || m > 0 {
            write!(f, "{m} dk ")?;
        }
        write!(f, "{sec} sn")
    }
}

/// Yerel saat farkı (saniye). `/etc/timezone` içinde "UTC+3", "+03:00" ya da "-5"
/// biçiminde okunur; dosya yoksa 0 (UTC).
pub fn tz_offset() -> i64 {
    static CACHE: core::sync::atomic::AtomicI64 = core::sync::atomic::AtomicI64::new(i64::MIN);
    let c = CACHE.load(core::sync::atomic::Ordering::Relaxed);
    if c != i64::MIN {
        return c;
    }
    let v = crate::fs::read_to_string("/etc/timezone").ok().and_then(|s| parse_tz(s.trim())).unwrap_or(0);
    CACHE.store(v, core::sync::atomic::Ordering::Relaxed);
    v
}

fn parse_tz(s: &str) -> Option<i64> {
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
    Some(sign * (h * 3600 + m * 60))
}
