//! Kernel panik işleyicisi.

use core::fmt::Write;
use core::panic::PanicInfo;

use crate::drivers::console::{self, Console};
use crate::drivers::framebuffer::Color;
use crate::drivers::serial;

const PANIC_BG: Color = Color::hex(0x3b0d16);
const PANIC_BAR: Color = Color::hex(0xf7768e);

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    ::x86_64::instructions::interrupts::disable();

    // Seri port: önce en güvenilir çıktı.
    unsafe {
        if serial::SERIAL.is_locked() {
            serial::SERIAL.force_unlock();
        }
    }
    let _ = writeln!(
        serial::SERIAL.lock(),
        "\n\x1b[1;31m*** KERNEL PANIC ***\x1b[0m\n{info}"
    );

    // Ekran: kırmızı panik ekranı.
    unsafe { console::force_unlock() };
    console::with(|c: &mut Console| {
        let w = c.width();
        let h = c.height();
        c.set_colors(Color::hex(0xffe4e8), PANIC_BG);
        c.framebuffer().clear(PANIC_BG);
        c.framebuffer().fill_rect(0, 0, w, 6, PANIC_BAR);
        c.set_text_top(40);
        c.clear_text_area();
        let _ = writeln!(
            c,
            "\x1b[1m:(  Larp bir hatayla karşılaştı ve durduruldu.\x1b[22m\n"
        );
        if let Some(loc) = info.location() {
            let _ = writeln!(c, "Konum : {}:{}:{}", loc.file(), loc.line(), loc.column());
        }
        let _ = writeln!(c, "Mesaj : {}", info.message());
        let _ = writeln!(c, "\nBilgisayarı yeniden başlatabilirsiniz.");
        c.framebuffer().fill_rect(0, h - 6, w, 6, PANIC_BAR);
    });

    crate::arch::halt_forever()
}
