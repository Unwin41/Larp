//! Bağlam değişimi (context switch) assembly kodu.

use core::arch::global_asm;

global_asm!(
    r#"
.section .text
.global task_switch
// rdi = eski görevin rsp'sinin yazılacağı yer, rsi = yeni görevin rsp'si
task_switch:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov [rdi], rsp
    mov rsp, rsi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret

.global task_trampoline
// Yeni görevler buradan başlar: r12 = giriş fonksiyonu, r13 = argüman
task_trampoline:
    mov rdi, r12
    mov rsi, r13
    call task_start
    ud2
"#
);

unsafe extern "C" {
    pub fn task_switch(old_rsp: *mut u64, new_rsp: u64);
    pub fn task_trampoline();
}

/// Yeni bir görev yığınında, `task_switch`'in geri yükleyeceği başlangıç çerçevesini hazırlar.
///
/// # Güvenlik
/// `top` geçerli, yazılabilir ve 16 bayt hizalı bir yığın tepesi olmalıdır.
pub unsafe fn prepare_stack(top: u64, entry: u64, arg: u64) -> u64 {
    unsafe {
        let mut sp = top as *mut u64;
        // `ret` sonrası rsp ≡ 0 (mod 16) olsun diye dönüş adresi tepe-8'de.
        sp = sp.sub(1);
        sp.write(task_trampoline as unsafe extern "C" fn() as usize as u64);
        for v in [
            0u64,  /*rbp*/
            0,     /*rbx*/
            entry, /*r12*/
            arg,   /*r13*/
            0,     /*r14*/
            0,     /*r15*/
        ] {
            sp = sp.sub(1);
            sp.write(v);
        }
        sp as u64
    }
}
