//! 8253/8254 PIT: HPET yoksa kalibrasyon için kanal 2 ile yoklamalı bekleme.

use crate::arch::port::Port8;

pub const FREQUENCY: u64 = 1_193_182;

/// Yaklaşık `ms` milisaniye bekler (≤ 50 ms) ve beklerken `during`'i çalıştırmaya olanak verir.
pub fn wait_ms(ms: u64) {
    let count = (FREQUENCY * ms / 1000).min(0xFFFF) as u16;
    let gate = Port8::new(0x61);
    let cmd = Port8::new(0x43);
    let ch2 = Port8::new(0x42);
    unsafe {
        // Kanal 2 kapısını aç, hoparlörü kapat.
        let v = gate.read();
        gate.write((v & !0x02) | 0x01);
        // Kanal 2, lobyte/hibyte, mod 0 (terminal sayım), ikili.
        cmd.write(0b1011_0000);
        ch2.write(count as u8);
        ch2.write((count >> 8) as u8);
        // Kapıyı yeniden tetikle.
        let v = gate.read();
        gate.write(v & !0x01);
        gate.write(v | 0x01);
        while gate.read() & 0x20 == 0 {
            core::hint::spin_loop();
        }
    }
}

/// Eski PIT kanal 0'ı durdurur (APIC zamanlayıcısını kullanıyoruz).
pub fn disable_channel0() {
    unsafe {
        Port8::new(0x43).write(0b0011_0000); // kanal 0, mod 0
        Port8::new(0x40).write(0);
        Port8::new(0x40).write(0);
    }
}
