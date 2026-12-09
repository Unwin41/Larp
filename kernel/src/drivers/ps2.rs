//! i8042 PS/2 denetleyicisi.

use log::{debug, warn};

use crate::arch::port::Port8;

const DATA: Port8 = Port8::new(0x60);
const STATUS: Port8 = Port8::new(0x64);
const COMMAND: Port8 = Port8::new(0x64);

const STATUS_OUTPUT_FULL: u8 = 1 << 0;
const STATUS_INPUT_FULL: u8 = 1 << 1;
const STATUS_AUX_DATA: u8 = 1 << 5;

fn wait_write() -> bool {
    for _ in 0..100_000 {
        if unsafe { STATUS.read() } & STATUS_INPUT_FULL == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn wait_read() -> bool {
    for _ in 0..100_000 {
        if unsafe { STATUS.read() } & STATUS_OUTPUT_FULL != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

pub fn command(cmd: u8) {
    if wait_write() {
        unsafe { COMMAND.write(cmd) };
    }
}

pub fn write_data(v: u8) {
    if wait_write() {
        unsafe { DATA.write(v) };
    }
}

pub fn read_data() -> Option<u8> {
    if wait_read() {
        Some(unsafe { DATA.read() })
    } else {
        None
    }
}

/// Kesme işleyicileri için: bekleyen bayt (ve fare verisi mi olduğu).
pub fn read_pending() -> Option<(u8, bool)> {
    let s = unsafe { STATUS.read() };
    if s & STATUS_OUTPUT_FULL == 0 {
        return None;
    }
    Some((unsafe { DATA.read() }, s & STATUS_AUX_DATA != 0))
}

fn flush() {
    for _ in 0..64 {
        if unsafe { STATUS.read() } & STATUS_OUTPUT_FULL == 0 {
            break;
        }
        unsafe { DATA.read() };
    }
}

/// Aygıta (klavye) bayt gönderir, ACK (0xFA) bekler.
pub fn send_keyboard(b: u8) -> bool {
    for _ in 0..3 {
        write_data(b);
        match read_data() {
            Some(0xFA) => return true,
            Some(0xFE) => continue,
            _ => return false,
        }
    }
    false
}

/// Fareye (ikinci port) bayt gönderir, ACK bekler.
pub fn send_mouse(b: u8) -> bool {
    for _ in 0..3 {
        command(0xD4);
        write_data(b);
        match read_data() {
            Some(0xFA) => return true,
            Some(0xFE) => continue,
            _ => return false,
        }
    }
    false
}

pub struct Ports {
    pub keyboard: bool,
    pub mouse: bool,
}

/// Denetleyiciyi başlatır. Hangi portların çalıştığını döner.
pub fn init() -> Ports {
    // ACPI: IA-PC boot arch bayrağı bit 1 = 8042 var. (0 ise bazı sistemlerde yine de vardır.)
    command(0xAD); // port 1 kapat
    command(0xA7); // port 2 kapat
    flush();

    command(0x20);
    let mut config = read_data().unwrap_or(0);
    config &= !(0b11 | 0x40); // kesmeler ve çeviri kapalı (geçici)
    command(0x60);
    write_data(config);

    command(0xAA); // denetleyici öz testi
    if read_data() != Some(0x55) {
        warn!("PS/2 denetleyicisi öz testi başarısız");
        return Ports {
            keyboard: false,
            mouse: false,
        };
    }
    command(0x60);
    write_data(config); // bazı denetleyiciler test sonrası sıfırlanır

    let dual = {
        command(0xA8);
        command(0x20);
        let c = read_data().unwrap_or(0xFF);
        command(0xA7);
        c & 0x20 == 0
    };

    command(0xAB);
    let kb_ok = read_data() == Some(0x00);
    let mut ms_ok = false;
    if dual {
        command(0xA9);
        ms_ok = read_data() == Some(0x00);
    }

    if kb_ok {
        command(0xAE);
    }
    if ms_ok {
        command(0xA8);
    }

    // Kesmeleri ve set 2 → set 1 çevirisini aç.
    command(0x20);
    let mut config = read_data().unwrap_or(0);
    if kb_ok {
        config |= 0x01 | 0x40;
    }
    if ms_ok {
        config |= 0x02;
    }
    command(0x60);
    write_data(config);

    debug!(
        "PS/2: klavye {}, fare {}",
        if kb_ok { "var" } else { "yok" },
        if ms_ok { "var" } else { "yok" }
    );
    Ports {
        keyboard: kb_ok,
        mouse: ms_ok,
    }
}
