//! Eski 8259 PIC: yeniden eşlenip tamamen maskelenir (APIC kullanıyoruz).

use super::port::{Port8, io_wait};

pub fn disable() {
    let (cmd1, data1, cmd2, data2) = (
        Port8::new(0x20),
        Port8::new(0x21),
        Port8::new(0xA0),
        Port8::new(0xA1),
    );
    unsafe {
        // ICW1-4: vektörleri 0x20-0x2F'e taşı (CPU istisnalarıyla çakışmasın).
        cmd1.write(0x11);
        io_wait();
        cmd2.write(0x11);
        io_wait();
        data1.write(0x20);
        io_wait();
        data2.write(0x28);
        io_wait();
        data1.write(4);
        io_wait();
        data2.write(2);
        io_wait();
        data1.write(1);
        io_wait();
        data2.write(1);
        io_wait();
        // Tüm hatları maskele.
        data1.write(0xFF);
        data2.write(0xFF);
    }
}
