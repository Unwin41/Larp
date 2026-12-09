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
