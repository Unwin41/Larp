//! Frame pointer zinciri üzerinden yığın izi (stack trace).

use core::fmt;

const MAX_DEPTH: usize = 24;

fn plausible_kernel_frame(rbp: u64) -> bool {
    rbp >= 0xffff_8000_0000_0000 && rbp % 8 == 0
}

/// Verilen RBP'den başlayarak çağrı zincirini yazar.
pub fn write_from(w: &mut dyn fmt::Write, mut rbp: u64) -> fmt::Result {
    writeln!(w, "Yığın izi:")?;
    for i in 0..MAX_DEPTH {
        if !plausible_kernel_frame(rbp) {
            break;
        }
        let (next, ret) = unsafe {
            let p = rbp as *const u64;
            (p.read_volatile(), p.add(1).read_volatile())
        };
        if ret == 0 {
            break;
        }
        write!(w, "  #{i:<2} ")?;
        // Dönüş adresi çağrıdan sonraki komutu gösterir; çağrının kendisi için 1 çıkar.
        super::symbols::write_symbol(w, ret - 1)?;
        writeln!(w)?;
        if next <= rbp {
            break;
        }
        rbp = next;
    }
    Ok(())
}

/// Şu anki fonksiyondan başlayan yığın izini yazar.
#[inline(always)]
pub fn write_current(w: &mut dyn fmt::Write) -> fmt::Result {
    let rbp: u64;
    unsafe {
        core::arch::asm!("mov {}, rbp", out(reg) rbp, options(nomem, nostack, preserves_flags))
    };
    write_from(w, rbp)
}

/// Şu anki çağrı zincirinin dönüş adreslerini toplar (hata ayıklama kaydı
/// için; sembol çözmeden).
#[inline(always)]
pub fn collect(out: &mut [u64]) {
    let mut rbp: u64;
    unsafe {
        core::arch::asm!("mov {}, rbp", out(reg) rbp, options(nomem, nostack, preserves_flags))
    };
    for slot in out.iter_mut() {
        if !plausible_kernel_frame(rbp) {
            break;
        }
        let (next, ret) = unsafe {
            let p = rbp as *const u64;
            (p.read_volatile(), p.add(1).read_volatile())
        };
        *slot = ret;
        if ret == 0 || next <= rbp {
            break;
        }
        rbp = next;
    }
}

/// [`collect`] ile toplanmış adresleri sembolleriyle yazar.
pub fn write_addrs(w: &mut dyn fmt::Write, addrs: &[u64]) -> fmt::Result {
    for (i, &ret) in addrs.iter().enumerate() {
        if ret == 0 {
            break;
        }
        write!(w, "  #{i:<2} ")?;
        super::symbols::write_symbol(w, ret - 1)?;
        writeln!(w)?;
    }
    Ok(())
}
