//! Kullanıcı belleğine güvenli erişim.
//!
//! Kernel kullanıcı belleğine yalnızca `copy_user` ile dokunur. SMAP açıksa
//! kopya `stac`/`clac` arasında yapılır; böylece kernel'deki bir hata
//! (doğrulanmamış işaretçi) kullanıcı belleğine erişemez. Kopya sırasında
//! sayfa hatası olur ve çözülemezse (ör. başka bir iş parçacığı belleği
//! az önce bıraktıysa) kernel çökmez: hata düzeltme adresine atlanır ve
//! çağıran EFAULT alır.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU8, Ordering};

/// SMAP etkin mi (kesme girişindeki `clac` için asm'den de okunur)
#[unsafe(no_mangle)]
pub static LARP_SMAP: AtomicU8 = AtomicU8::new(0);

global_asm!(
    r#"
.section .text.uaccess, "ax"
.global larp_user_copy
.global larp_user_copy_insn
.global larp_user_copy_fixup
// rdi = hedef, rsi = kaynak, rdx = uzunluk → rax = 0 (tamam) / 1 (hata)
larp_user_copy:
    mov rcx, rdx
larp_user_copy_insn:
    rep movsb
    xor eax, eax
    ret
larp_user_copy_fixup:
    mov eax, 1
    ret
"#
);

unsafe extern "C" {
    fn larp_user_copy(dst: *mut u8, src: *const u8, len: usize) -> u64;
    fn larp_user_copy_insn();
    fn larp_user_copy_fixup();
}

pub fn enable_smap() {
    LARP_SMAP.store(1, Ordering::Release);
}

pub fn smap_enabled() -> bool {
    LARP_SMAP.load(Ordering::Relaxed) != 0
}

/// Ham kopya. Adres aralığının kullanıcı yarısında olduğunu çağıran denetler.
///
/// # Güvenlik
/// Kullanıcı tarafı dışındaki işaretçi geçerli kernel belleği olmalı.
pub unsafe fn copy_user(dst: *mut u8, src: *const u8, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    let smap = smap_enabled();
    unsafe {
        if smap {
            asm!("stac", options(nomem, nostack));
        }
        let r = larp_user_copy(dst, src, len);
        if smap {
            asm!("clac", options(nomem, nostack));
        }
        r == 0
    }
}

/// Sayfa hatası kopya komutunda olduysa düzeltme adresine yönlendirir.
pub fn fixup(rip: &mut u64) -> bool {
    if *rip == larp_user_copy_insn as *const () as u64 {
        *rip = larp_user_copy_fixup as *const () as u64;
        return true;
    }
    false
}
