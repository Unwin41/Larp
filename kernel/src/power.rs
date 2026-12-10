//! Güç yönetimi: ACPI ile kapatma ve yeniden başlatma.

use larp_abi::{errno::EINVAL, power};
use log::{info, warn};

use crate::arch::port::{Port8, Port16};
use crate::fs::KResult;

/// Kullanıcı alanından gelen güç isteği (yalnızca başarısız olursa döner).
pub fn request(cmd: usize) -> KResult<usize> {
    match cmd {
        power::SHUTDOWN => shutdown(),
        power::REBOOT => reboot(),
        _ => Err(EINVAL),
    }
}

fn prepare() {
    info!("Sistem kapatılıyor...");
    crate::fs::shutdown();
    crate::arch::interrupts::disable();
}

/// ACPI S5 (yumuşak kapatma). Desteklenmezse QEMU/Bochs/VirtualBox portlarını dener.
pub fn shutdown() -> ! {
    // \_PTS(5) ve AML'deki \_S5 değerleri (kesmeler açıkken: AML uyuyabilir)
    let s5 = crate::acpi_rt::prepare_sleep(5);
    prepare();
    if let Some(fadt) = crate::acpi::try_info().and_then(|i| i.fadt) {
        if let Some((typ_a, typ_b)) = s5.or(fadt.s5) {
            const SLP_EN: u16 = 1 << 13;
            unsafe {
                // ACPI modu kapalıysa SMI komutuyla aç.
                if fadt.smi_command != 0 && fadt.acpi_enable != 0 && fadt.pm1a_control != 0 {
                    let ctl = Port16::new(fadt.pm1a_control as u16).read();
                    if ctl & 1 == 0 {
                        Port8::new(fadt.smi_command as u16).write(fadt.acpi_enable);
                        crate::time::busy_wait_ms(50);
                    }
                }
                if fadt.pm1a_control != 0 {
                    Port16::new(fadt.pm1a_control as u16).write((typ_a << 10) | SLP_EN);
                }
                if fadt.pm1b_control != 0 {
                    Port16::new(fadt.pm1b_control as u16).write((typ_b << 10) | SLP_EN);
                }
            }
            crate::time::busy_wait_ms(100);
        } else {
            warn!("ACPI \\_S5 bulunamadı");
        }
    }
    unsafe {
        Port16::new(0x604).write(0x2000); // QEMU
        Port16::new(0xB004).write(0x2000); // Bochs / eski QEMU
        Port16::new(0x4004).write(0x3400); // VirtualBox
    }
    crate::panic::crash("Sistem kapatılamadı", |w| {
        let _ = w.write_str("ACPI kapatma başarısız oldu. Bilgisayarı güvenle kapatabilirsiniz.");
    });
}

/// Yeniden başlatma: ACPI reset yazmacı → 0xCF9 → klavye denetleyicisi → üçlü hata.
pub fn reboot() -> ! {
    prepare();
    if let Some(fadt) = crate::acpi::try_info().and_then(|i| i.fadt) {
        let reg = fadt.reset_register;
        let addr = reg.address;
        // Sistem G/Ç alanı (1) ise doğrudan yaz.
        if reg.space == 1 && addr != 0 && fadt.flags & (1 << 10) != 0 {
            unsafe { Port8::new(addr as u16).write(fadt.reset_value) };
            crate::time::busy_wait_ms(50);
        }
    }
    unsafe {
        Port8::new(0xCF9).write(0x02);
        crate::time::busy_wait_ms(1);
        Port8::new(0xCF9).write(0x06);
        crate::time::busy_wait_ms(50);
        // 8042 denetleyicisi: CPU reset hattı
        for _ in 0..10_000 {
            if Port8::new(0x64).read() & 0x02 == 0 {
                break;
            }
        }
        Port8::new(0x64).write(0xFE);
        crate::time::busy_wait_ms(50);
        // Son çare: boş IDT ile üçlü hata
        let idt = [0u16; 5];
        core::arch::asm!("lidt [{}]", "int3", in(reg) &idt);
    }
    crate::arch::halt_forever();
}
