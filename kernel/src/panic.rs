//! Kernel panik işleyicisi ve çökme ekranı.

use core::fmt::{self, Write};
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::drivers::console::{self, Console};
use crate::drivers::framebuffer::Color;
use crate::drivers::serial;

const PANIC_BG: Color = Color::hex(0x2a0a12);
const PANIC_BAR: Color = Color::hex(0xf7768e);

static CRASHING: AtomicBool = AtomicBool::new(false);
/// Diğer CPU'ları durduran fonksiyon (SMP başlatılınca ayarlanır).
static HALT_OTHERS: AtomicUsize = AtomicUsize::new(0);

pub fn set_halt_others_hook(f: fn()) {
    HALT_OTHERS.store(f as usize, Ordering::Release);
}

/// Hem seri porta hem ekrana yazan yazıcı.
struct Tee<'a> {
    console: Option<&'a mut Console>,
}

impl Write for Tee<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let _ = serial::SERIAL.lock().write_str(s);
        if let Some(c) = self.console.as_deref_mut() {
            let _ = c.write_str(s);
        }
        Ok(())
    }
}

/// Sistemi durdurup ayrıntılı bir hata ekranı gösterir.
pub fn crash(title: &str, details: impl FnOnce(&mut dyn Write)) -> ! {
    crate::arch::interrupts::disable();

    if CRASHING.swap(true, Ordering::SeqCst) {
        // İç içe çökme: yalnızca seri porta kısa not düş ve dur.
        let _ = writeln!(serial::SERIAL.lock(), "\n*** iç içe çökme: {title} ***");
        crate::arch::halt_forever();
    }

    let halt = HALT_OTHERS.load(Ordering::Acquire);
    if halt != 0 {
        let halt: fn() = unsafe { core::mem::transmute(halt) };
        halt();
    }

    unsafe {
        if serial::SERIAL.is_locked() {
            serial::SERIAL.force_unlock();
        }
        console::force_unlock();
        console::with(|c| c.framebuffer().set_hidden(false));
    }

    let mut guard = console::CONSOLE.lock();
    let console = guard.as_mut();
    let mut tee = Tee { console: None };
    if let Some(c) = console {
        let w = c.width();
        let h = c.height();
        c.set_colors(Color::hex(0xffe4e8), PANIC_BG);
        c.framebuffer().clear(PANIC_BG);
        c.framebuffer().fill_rect(0, 0, w, 6, PANIC_BAR);
        c.set_text_top(32);
        c.clear_text_area();
        c.framebuffer().fill_rect(0, h - 6, w, 6, PANIC_BAR);
        tee.console = Some(c);
    }

    let _ = writeln!(
        tee,
        "\n\x1b[1;91m:(  Larp bir hatayla karşılaştı ve durduruldu.\x1b[0m"
    );
    let _ = writeln!(tee, "\x1b[1m{title}\x1b[22m\n");
    details(&mut tee);
    let _ = writeln!(
        tee,
        "\n\x1b[37mBilgisayarı yeniden başlatabilirsiniz.\x1b[0m"
    );

    crate::arch::halt_forever()
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    crash("Kernel paniği", |w| {
        if let Some(loc) = info.location() {
            let _ = writeln!(w, "Konum : {}:{}:{}", loc.file(), loc.line(), loc.column());
        }
        let _ = writeln!(w, "Mesaj : {}\n", info.message());
        let _ = crate::debug::backtrace::write_current(w);
    })
}
