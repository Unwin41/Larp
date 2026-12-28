//! Sistem bilgisi ve güç yönetimi.

use larp_abi::{SysInfo, power};

use crate::{Result, sys};

pub fn info() -> Result<SysInfo> {
    let mut si = SysInfo::default();
    sys::call(sys::nr::SYSINFO, &[&mut si as *mut _ as usize])?;
    Ok(si)
}

pub fn cstr(b: &[u8]) -> &str {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    core::str::from_utf8(&b[..end]).unwrap_or("?").trim()
}

pub fn shutdown() -> Result<()> {
    crate::io::flush();
    sys::power(power::SHUTDOWN).map(|_| ())
}

pub fn reboot() -> Result<()> {
    crate::io::flush();
    sys::power(power::REBOOT).map(|_| ())
}

/// Bayt miktarını okunabilir biçimde yazar (KiB, MiB, ...).
pub struct Bytes(pub u64);

impl core::fmt::Display for Bytes {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
        let mut v = self.0 as f64;
        let mut u = 0;
        while v >= 1024.0 && u < UNITS.len() - 1 {
            v /= 1024.0;
            u += 1;
        }
        if u == 0 {
            write!(f, "{} B", self.0)
        } else {
            write!(f, "{:.1} {}", v, UNITS[u])
        }
    }
}

/// Dil ayarının dosyası: "tr" ya da "en"
pub const LANGUAGE_FILE: &str = "/etc/dil";

/// Dili ortamdan (`LANG`), yoksa `/etc/dil` dosyasından alır. Program başlarken
/// çağrılır; ayar değişince açık programlar yeniden çağırabilir.
pub fn load_language() {
    let en = match crate::env::var("LANG") {
        Some(v) if !v.is_empty() => v.starts_with("en"),
        _ => crate::fs::read_to_string(LANGUAGE_FILE).is_ok_and(|s| s.trim() == "en"),
    };
    crate::dil::set_en(en);
}

/// Dile göre dosya: İngilizcede `yol.en` varsa o, yoksa `yol`
pub fn localized(path: &str) -> crate::String {
    let en = crate::format!("{path}.en");
    if crate::dil::en() && crate::fs::exists(&en) { en } else { crate::String::from(path) }
}
