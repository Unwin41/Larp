//! Kullanıcı alanı için FPU/SSE/AVX durumu.
//!
//! Çekirdek kayan nokta yazmaçlarını hiç kullanmaz (soft-float derlenir);
//! bu yüzden yalnızca kullanıcı iş parçacıklarının durumu bağlam
//! değişiminde kaydedilir (XSAVE ya da FXSAVE) ve geri yüklenir.

use alloc::alloc::{Layout, alloc_zeroed, dealloc};
use core::arch::asm;
use core::arch::x86_64::{__cpuid, __cpuid_count};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use super::cpu::{read_cr0, read_cr4, write_cr0, write_cr4};

static USE_XSAVE: AtomicBool = AtomicBool::new(false);
static AREA_SIZE: AtomicUsize = AtomicUsize::new(512);
/// İşlemcinin kabul ettiği MXCSR bitleri (FXSAVE'in bildirdiği maske)
static MXCSR_MASK: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0xFFBF);
static XCR0: AtomicU64 = AtomicU64::new(0);

const CR0_MP: u64 = 1 << 1;
const CR0_EM: u64 = 1 << 2;
const CR0_TS: u64 = 1 << 3;
const CR0_NE: u64 = 1 << 5;
const CR4_OSFXSR: u64 = 1 << 9;
const CR4_OSXMMEXCPT: u64 = 1 << 10;
const CR4_OSXSAVE: u64 = 1 << 18;

/// Varsayılan MXCSR: tüm istisnalar maskeli, en yakına yuvarlama
const MXCSR_DEFAULT: u32 = 0x1F80;
const FCW_DEFAULT: u16 = 0x037F;

/// Her CPU'da çağrılır: FPU/SSE'yi açar, XSAVE varsa x87+SSE(+AVX) bileşenlerini etkinleştirir.
pub fn init_cpu() {
    let l1 = __cpuid(1);
    let has_fxsr = l1.edx & (1 << 24) != 0;
    let has_xsave = l1.ecx & (1 << 26) != 0;
    let has_avx = l1.ecx & (1 << 28) != 0;
    unsafe {
        write_cr0((read_cr0() & !(CR0_EM | CR0_TS)) | CR0_MP | CR0_NE);
        let mut cr4 = read_cr4();
        if has_fxsr {
            cr4 |= CR4_OSFXSR | CR4_OSXMMEXCPT;
        }
        if has_xsave {
            cr4 |= CR4_OSXSAVE;
        }
        write_cr4(cr4);
        if has_xsave {
            let supported = {
                let d = __cpuid_count(0xD, 0);
                (d.edx as u64) << 32 | d.eax as u64
            };
            let mut mask = 0b11; // x87, SSE
            if has_avx && supported & 0b100 != 0 {
                mask |= 0b100;
            }
            asm!("xsetbv", in("ecx") 0, in("eax") mask as u32, in("edx") (mask >> 32) as u32, options(nomem, nostack));
            XCR0.store(mask, Ordering::Relaxed);
            // Etkin bileşenler için gereken alan boyutu
            let size = __cpuid_count(0xD, 0).ebx as usize;
            AREA_SIZE.store(size.max(576), Ordering::Relaxed);
            USE_XSAVE.store(true, Ordering::Relaxed);
        }
        asm!("fninit", options(nomem, nostack));
        if has_fxsr {
            #[repr(C, align(16))]
            struct Area([u8; 512]);
            let mut a = Area([0; 512]);
            asm!("fxsave64 [{}]", in(reg) a.0.as_mut_ptr(), options(nostack));
            let m = u32::from_le_bytes(a.0[28..32].try_into().unwrap());
            MXCSR_MASK.store(if m == 0 { 0xFFBF } else { m }, Ordering::Relaxed);
        }
    }
}

/// Kayıt alanının boyutu (bayt)
pub fn area_size() -> usize {
    AREA_SIZE.load(Ordering::Relaxed)
}

/// Kullanıcıdan gelen bir kayıt alanını güvenli hale getirir: işlemcinin
/// reddedeceği (ve çekirdekte #GP'ye yol açacak) bitleri temizler.
pub fn sanitize(area: &mut [u8]) {
    if area.len() < 512 {
        return;
    }
    let mx = u32::from_le_bytes(area[24..28].try_into().unwrap()) & MXCSR_MASK.load(Ordering::Relaxed);
    area[24..28].copy_from_slice(&mx.to_le_bytes());
    area[28..32].copy_from_slice(&MXCSR_MASK.load(Ordering::Relaxed).to_le_bytes());
    if USE_XSAVE.load(Ordering::Relaxed) && area.len() >= 576 {
        let bv = u64::from_le_bytes(area[512..520].try_into().unwrap()) & XCR0.load(Ordering::Relaxed);
        area[512..520].copy_from_slice(&bv.to_le_bytes());
        // XCOMP_BV = 0 (standart biçim) ve ayrılmış baytlar sıfır olmalı
        area[520..576].fill(0);
    }
}

/// Bir iş parçacığının kayan nokta durumu (64 bayt hizalı XSAVE alanı)
pub struct FpuState {
    ptr: *mut u8,
    size: usize,
}

unsafe impl Send for FpuState {}
unsafe impl Sync for FpuState {}

impl FpuState {
    /// Başlangıç durumu: FCW 0x37F, MXCSR 0x1F80, tüm yazmaçlar sıfır.
    pub fn new() -> Option<FpuState> {
        let size = AREA_SIZE.load(Ordering::Relaxed);
        let ptr = unsafe { alloc_zeroed(Layout::from_size_align(size, 64).ok()?) };
        if ptr.is_null() {
            return None;
        }
        unsafe {
            (ptr as *mut u16).write(FCW_DEFAULT);
            (ptr.add(24) as *mut u32).write(MXCSR_DEFAULT);
            (ptr.add(28) as *mut u32).write(0xFFFF); // MXCSR_MASK
        }
        Some(FpuState { ptr, size })
    }

    /// Geçerli CPU yazmaçlarını kaydeder.
    ///
    /// # Güvenlik
    /// Yazmaçlar bu iş parçacığına ait olmalıdır (bağlam değişimi sırasında).
    pub unsafe fn save(&self) {
        unsafe {
            if USE_XSAVE.load(Ordering::Relaxed) {
                let m = XCR0.load(Ordering::Relaxed);
                asm!("xsave64 [{}]", in(reg) self.ptr, in("eax") m as u32, in("edx") (m >> 32) as u32, options(nostack));
            } else {
                asm!("fxsave64 [{}]", in(reg) self.ptr, options(nostack));
            }
        }
    }

    /// Kaydedilmiş durumu CPU'ya yükler.
    ///
    /// # Güvenlik
    /// Yalnızca bu iş parçacığına geçilirken çağrılmalıdır.
    pub unsafe fn restore(&self) {
        unsafe {
            if USE_XSAVE.load(Ordering::Relaxed) {
                let m = XCR0.load(Ordering::Relaxed);
                asm!("xrstor64 [{}]", in(reg) self.ptr, in("eax") m as u32, in("edx") (m >> 32) as u32, options(nostack));
            } else {
                asm!("fxrstor64 [{}]", in(reg) self.ptr, options(nostack));
            }
        }
    }
}

impl FpuState {
    /// Başlangıç durumuna döndürür ve CPU'ya yükler (`exec`).
    ///
    /// # Güvenlik
    /// Geçerli iş parçacığının durumu olmalı; kesmeler kapalı çağrılır.
    pub unsafe fn reset(&self) {
        unsafe {
            core::ptr::write_bytes(self.ptr, 0, self.size);
            (self.ptr as *mut u16).write(FCW_DEFAULT);
            (self.ptr.add(24) as *mut u32).write(MXCSR_DEFAULT);
            self.restore();
        }
    }

    /// Kaydedilmiş alanın kopyası
    pub fn bytes(&self) -> alloc::vec::Vec<u8> {
        unsafe { core::slice::from_raw_parts(self.ptr, self.size) }.to_vec()
    }

    /// Alanı verilen baytlarla değiştirir (önce `sanitize` uygulanır).
    ///
    /// # Güvenlik
    /// Ardından `restore` çağrılmadan bağlam değişimi olmamalıdır (kesmeler kapalı).
    pub unsafe fn load_bytes(&self, src: &[u8]) {
        let n = src.len().min(self.size);
        let dst = unsafe { core::slice::from_raw_parts_mut(self.ptr, self.size) };
        dst[..n].copy_from_slice(&src[..n]);
        sanitize(dst);
    }
}

impl Drop for FpuState {
    fn drop(&mut self) {
        unsafe { dealloc(self.ptr, Layout::from_size_align_unchecked(self.size, 64)) };
    }
}

/// /proc/cpuinfo için: "xsave (x87 SSE AVX), 832 bayt"
pub fn describe() -> alloc::string::String {
    let m = XCR0.load(Ordering::Relaxed);
    if !USE_XSAVE.load(Ordering::Relaxed) {
        return alloc::string::String::from("fxsave (x87 SSE), 512 bayt");
    }
    let mut s = alloc::string::String::from("xsave (x87 SSE");
    if m & 4 != 0 {
        s.push_str(" AVX");
    }
    s.push_str(&alloc::format!("), {} bayt", AREA_SIZE.load(Ordering::Relaxed)));
    s
}
