//! Küçük yardımcılar.

use core::fmt;

/// Bayt sayısını okunabilir biçimde (KiB, MiB, GiB) gösterir.
pub struct Bytes(pub u64);

impl fmt::Display for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
        // Değeri 1024'ün altına inene kadar böl; kesir varsa bir ondalık göster.
        let mut unit = 0;
        let mut div = 1u64;
        while self.0 / div >= 1024 && unit < UNITS.len() - 1 {
            div *= 1024;
            unit += 1;
        }
        let whole = self.0 / div;
        let tenths = (self.0 % div) * 10 / div;
        let s = alloc_free_fmt(whole, tenths, UNITS[unit]);
        f.pad(s.as_str())
    }
}

/// Heap olmadan biçimlendirme için küçük sabit tampon.
struct SmallBuf {
    buf: [u8; 32],
    len: usize,
}

impl SmallBuf {
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("?")
    }
}

impl fmt::Write for SmallBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let end = (self.len + bytes.len()).min(self.buf.len());
        self.buf[self.len..end].copy_from_slice(&bytes[..end - self.len]);
        self.len = end;
        Ok(())
    }
}

fn alloc_free_fmt(whole: u64, tenths: u64, unit: &str) -> SmallBuf {
    use fmt::Write;
    let mut b = SmallBuf {
        buf: [0; 32],
        len: 0,
    };
    if tenths == 0 {
        let _ = write!(b, "{whole} {unit}");
    } else {
        let _ = write!(b, "{whole}.{tenths} {unit}");
    }
    b
}

unsafe extern "C" {
    static __kernel_start: u8;
    static __kernel_end: u8;
}

/// Kernel imajının sanal adres aralığı (linker script sembolleri).
pub fn kernel_bounds() -> (usize, usize) {
    (
        &raw const __kernel_start as usize,
        &raw const __kernel_end as usize,
    )
}
