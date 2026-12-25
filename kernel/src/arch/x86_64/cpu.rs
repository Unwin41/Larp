//! CPU özellikleri, kontrol register'ları ve MSR erişimi.

use core::arch::asm;
use core::arch::x86_64::{__cpuid, __cpuid_count};

pub mod msr {
    pub const IA32_APIC_BASE: u32 = 0x1B;
    pub const IA32_EFER: u32 = 0xC000_0080;
    pub const IA32_STAR: u32 = 0xC000_0081;
    pub const IA32_LSTAR: u32 = 0xC000_0082;
    pub const IA32_FMASK: u32 = 0xC000_0084;
    pub const IA32_FS_BASE: u32 = 0xC000_0100;
    pub const IA32_GS_BASE: u32 = 0xC000_0101;
    pub const IA32_KERNEL_GS_BASE: u32 = 0xC000_0102;
    pub const IA32_TSC_DEADLINE: u32 = 0x6E0;
}

#[inline]
pub fn rdmsr(msr: u32) -> u64 {
    let (lo, hi): (u32, u32);
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags))
    };
    ((hi as u64) << 32) | lo as u64
}

/// # Güvenlik
/// MSR yazmak CPU davranışını değiştirir.
#[inline]
pub unsafe fn wrmsr(msr: u32, value: u64) {
    unsafe {
        asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack, preserves_flags));
    }
}

#[inline]
pub fn read_cr0() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

#[inline]
pub unsafe fn write_cr0(v: u64) {
    unsafe { asm!("mov cr0, {}", in(reg) v, options(nostack, preserves_flags)) };
}

#[inline]
pub fn read_cr2() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr2", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

#[inline]
pub fn read_cr3() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr3", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// # Güvenlik
/// Geçerli bir PML4 tablosunun fiziksel adresi verilmelidir.
#[inline]
pub unsafe fn write_cr3(v: u64) {
    unsafe { asm!("mov cr3, {}", in(reg) v, options(nostack, preserves_flags)) };
}

#[inline]
pub fn read_cr4() -> u64 {
    let v: u64;
    unsafe { asm!("mov {}, cr4", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

#[inline]
pub unsafe fn write_cr4(v: u64) {
    unsafe { asm!("mov cr4, {}", in(reg) v, options(nostack, preserves_flags)) };
}

#[inline]
pub fn read_rflags() -> u64 {
    let v: u64;
    unsafe { asm!("pushfq; pop {}", out(reg) v, options(nomem, preserves_flags)) };
    v
}

#[inline]
pub fn invlpg(addr: u64) {
    unsafe { asm!("invlpg [{}]", in(reg) addr, options(nostack, preserves_flags)) };
}

/// CPU'nun desteklediği özellikler.
#[derive(Clone, Copy, Debug, Default)]
pub struct Features {
    pub nx: bool,
    pub smep: bool,
    pub smap: bool,
    pub umip: bool,
    pub x2apic: bool,
    pub tsc_deadline: bool,
    pub invariant_tsc: bool,
    pub pdpe1gb: bool,
    pub global_pages: bool,
    pub rdrand: bool,
    pub rdseed: bool,
    pub hypervisor: bool,
}

pub fn features() -> Features {
    let l1 = __cpuid(1);
    let l7 = __cpuid_count(7, 0);
    let ext_max = __cpuid(0x8000_0000).eax;
    let e1 = if ext_max >= 0x8000_0001 {
        __cpuid(0x8000_0001)
    } else {
        __cpuid(0)
    };
    let e7 = if ext_max >= 0x8000_0007 {
        __cpuid(0x8000_0007).edx
    } else {
        0
    };
    Features {
        nx: ext_max >= 0x8000_0001 && e1.edx & (1 << 20) != 0,
        pdpe1gb: ext_max >= 0x8000_0001 && e1.edx & (1 << 26) != 0,
        smep: l7.ebx & (1 << 7) != 0,
        smap: l7.ebx & (1 << 20) != 0,
        umip: l7.ecx & (1 << 2) != 0,
        x2apic: l1.ecx & (1 << 21) != 0,
        tsc_deadline: l1.ecx & (1 << 24) != 0,
        rdrand: l1.ecx & (1 << 30) != 0,
        // Eski işlemciler desteklemedikleri yaprakta başka bir yaprağı döner.
        rdseed: __cpuid(0).eax >= 7 && l7.ebx & (1 << 18) != 0,
        hypervisor: l1.ecx & (1 << 31) != 0,
        global_pages: l1.edx & (1 << 13) != 0,
        invariant_tsc: e7 & (1 << 8) != 0,
    }
}

/// CPU üretici adı (ör. "GenuineIntel").
pub fn vendor(buf: &mut [u8; 12]) -> &str {
    let r = __cpuid(0);
    buf[0..4].copy_from_slice(&r.ebx.to_le_bytes());
    buf[4..8].copy_from_slice(&r.edx.to_le_bytes());
    buf[8..12].copy_from_slice(&r.ecx.to_le_bytes());
    core::str::from_utf8(buf).unwrap_or("?")
}

/// CPU model adı (ör. "Intel(R) Core(TM) i7 ...").
pub fn brand(buf: &mut [u8; 48]) -> &str {
    if __cpuid(0x8000_0000).eax < 0x8000_0004 {
        return "bilinmiyor";
    }
    for (i, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
        let r = __cpuid(leaf);
        for (j, reg) in [r.eax, r.ebx, r.ecx, r.edx].iter().enumerate() {
            let o = i * 16 + j * 4;
            buf[o..o + 4].copy_from_slice(&reg.to_le_bytes());
        }
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(48);
    core::str::from_utf8(&buf[..end]).unwrap_or("?").trim()
}

const CR0_WP: u64 = 1 << 16;
const CR4_PGE: u64 = 1 << 7;
const CR4_UMIP: u64 = 1 << 11;
const CR4_SMEP: u64 = 1 << 20;
const CR4_SMAP: u64 = 1 << 21;
const EFER_NXE: u64 = 1 << 11;
const EFER_SCE: u64 = 1 << 0;

/// Güvenlik ve performans özelliklerini açar.
pub fn enable_features(f: &Features) {
    unsafe {
        // Kernel salt-okunur sayfalara yazamasın.
        write_cr0(read_cr0() | CR0_WP);
        let mut efer = rdmsr(msr::IA32_EFER) | EFER_SCE;
        if f.nx {
            efer |= EFER_NXE;
        }
        wrmsr(msr::IA32_EFER, efer);
        let mut cr4 = read_cr4();
        if f.global_pages {
            cr4 |= CR4_PGE;
        }
        if f.smep {
            cr4 |= CR4_SMEP; // kernel kullanıcı sayfalarındaki kodu çalıştıramaz
        }
        if f.umip {
            cr4 |= CR4_UMIP;
        }
        if f.smap {
            // Kernel kullanıcı belleğine yalnızca uaccess::copy_user ile erişir.
            cr4 |= CR4_SMAP;
            super::uaccess::enable_smap();
        }
        write_cr4(cr4);
    }
    // Kullanıcı programları için FPU/SSE/AVX
    super::fpu::init_cpu();
    super::idle::init();
}
