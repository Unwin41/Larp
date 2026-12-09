//! Yığın değiştirme.

use core::arch::naked_asm;

/// Yeni yığına geçip `entry`'yi çağırır; asla dönmez.
///
/// # Güvenlik
/// `top` geçerli, 16 bayt hizalı bir yığının tepesi olmalıdır.
#[unsafe(naked)]
pub unsafe extern "C" fn switch_to_stack(top: u64, entry: extern "C" fn() -> !) -> ! {
    naked_asm!(
        "mov rsp, rdi",
        "xor ebp, ebp",
        "push 0", // sahte dönüş adresi: yığın izi burada biter
        "jmp rsi",
    )
}
