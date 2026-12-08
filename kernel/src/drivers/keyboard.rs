//! PS/2 klavye sürücüsü ve klavye düzenleri (Türkçe Q, ABD).

use core::sync::atomic::{AtomicU8, Ordering};

use spin::Mutex;

use super::input::{self, Key, KeyEvent, Modifiers};
use super::ps2;
use crate::arch::{apic, interrupts};

pub const VECTOR: u8 = interrupts::vector::IRQ_BASE + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    TurkishQ,
    Us,
}

static LAYOUT: AtomicU8 = AtomicU8::new(0);

pub fn set_layout(l: Layout) {
    LAYOUT.store(l as u8, Ordering::Relaxed);
}

pub fn layout() -> Layout {
    if LAYOUT.load(Ordering::Relaxed) == 0 {
        Layout::TurkishQ
    } else {
        Layout::Us
    }
}

/// Bir tuşun (normal, shift, altgr) karakterleri; `letter`: Caps Lock'tan etkilenir.
#[derive(Clone, Copy)]
struct KeyChars {
    normal: char,
    shift: char,
    altgr: char,
    letter: bool,
}

const fn k(normal: char, shift: char) -> KeyChars {
    KeyChars {
        normal,
        shift,
        altgr: '\0',
        letter: false,
    }
}
const fn ka(normal: char, shift: char, altgr: char) -> KeyChars {
    KeyChars {
        normal,
        shift,
        altgr,
        letter: false,
    }
}
const fn l(normal: char, shift: char) -> KeyChars {
    KeyChars {
        normal,
        shift,
        altgr: '\0',
        letter: true,
    }
}
const fn la(normal: char, shift: char, altgr: char) -> KeyChars {
    KeyChars {
        normal,
        shift,
        altgr,
        letter: true,
    }
}

fn us(sc: u8) -> Option<KeyChars> {
    Some(match sc {
        0x02 => k('1', '!'),
        0x03 => k('2', '@'),
        0x04 => k('3', '#'),
        0x05 => k('4', '$'),
        0x06 => k('5', '%'),
        0x07 => k('6', '^'),
        0x08 => k('7', '&'),
        0x09 => k('8', '*'),
        0x0A => k('9', '('),
        0x0B => k('0', ')'),
        0x0C => k('-', '_'),
        0x0D => k('=', '+'),
        0x10 => l('q', 'Q'),
        0x11 => l('w', 'W'),
        0x12 => l('e', 'E'),
        0x13 => l('r', 'R'),
        0x14 => l('t', 'T'),
        0x15 => l('y', 'Y'),
        0x16 => l('u', 'U'),
        0x17 => l('i', 'I'),
        0x18 => l('o', 'O'),
        0x19 => l('p', 'P'),
        0x1A => k('[', '{'),
        0x1B => k(']', '}'),
        0x1E => l('a', 'A'),
        0x1F => l('s', 'S'),
        0x20 => l('d', 'D'),
        0x21 => l('f', 'F'),
        0x22 => l('g', 'G'),
        0x23 => l('h', 'H'),
        0x24 => l('j', 'J'),
        0x25 => l('k', 'K'),
        0x26 => l('l', 'L'),
        0x27 => k(';', ':'),
        0x28 => k('\'', '"'),
        0x29 => k('`', '~'),
        0x2B => k('\\', '|'),
        0x2C => l('z', 'Z'),
        0x2D => l('x', 'X'),
        0x2E => l('c', 'C'),
        0x2F => l('v', 'V'),
        0x30 => l('b', 'B'),
        0x31 => l('n', 'N'),
        0x32 => l('m', 'M'),
        0x33 => k(',', '<'),
        0x34 => k('.', '>'),
        0x35 => k('/', '?'),
        0x39 => k(' ', ' '),
        0x56 => k('\\', '|'),
        _ => return None,
    })
}

fn turkish_q(sc: u8) -> Option<KeyChars> {
    Some(match sc {
        0x29 => k('"', 'é'),
        0x02 => ka('1', '!', '>'),
        0x03 => ka('2', '\'', '£'),
        0x04 => ka('3', '^', '#'),
        0x05 => ka('4', '+', '$'),
        0x06 => ka('5', '%', '½'),
        0x07 => k('6', '&'),
        0x08 => ka('7', '/', '{'),
        0x09 => ka('8', '(', '['),
        0x0A => ka('9', ')', ']'),
        0x0B => ka('0', '=', '}'),
        0x0C => ka('*', '?', '\\'),
        0x0D => ka('-', '_', '|'),
        0x10 => la('q', 'Q', '@'),
        0x11 => l('w', 'W'),
        0x12 => la('e', 'E', '€'),
        0x13 => l('r', 'R'),
        0x14 => la('t', 'T', '₺'),
        0x15 => l('y', 'Y'),
        0x16 => l('u', 'U'),
        0x17 => l('ı', 'I'),
        0x18 => l('o', 'O'),
        0x19 => l('p', 'P'),
        0x1A => la('ğ', 'Ğ', '¨'),
        0x1B => la('ü', 'Ü', '~'),
        0x1E => la('a', 'A', 'æ'),
        0x1F => la('s', 'S', 'ß'),
        0x20 => l('d', 'D'),
        0x21 => l('f', 'F'),
        0x22 => l('g', 'G'),
        0x23 => l('h', 'H'),
        0x24 => l('j', 'J'),
        0x25 => l('k', 'K'),
        0x26 => l('l', 'L'),
        0x27 => la('ş', 'Ş', '´'),
        0x28 => l('i', 'İ'),
        0x2B => ka(',', ';', '`'),
        0x2C => l('z', 'Z'),
        0x2D => l('x', 'X'),
        0x2E => l('c', 'C'),
        0x2F => l('v', 'V'),
        0x30 => l('b', 'B'),
        0x31 => l('n', 'N'),
        0x32 => l('m', 'M'),
        0x33 => l('ö', 'Ö'),
        0x34 => l('ç', 'Ç'),
        0x35 => k('.', ':'),
        0x39 => k(' ', ' '),
        0x56 => ka('<', '>', '|'),
        _ => return None,
    })
}

/// Sayısal tuş takımı (Num Lock açıkken).
fn keypad(sc: u8) -> Option<char> {
    Some(match sc {
        0x37 => '*',
        0x4A => '-',
        0x4E => '+',
        0x47 => '7',
        0x48 => '8',
        0x49 => '9',
        0x4B => '4',
        0x4C => '5',
        0x4D => '6',
        0x4F => '1',
        0x50 => '2',
        0x51 => '3',
        0x52 => '0',
        0x53 => '.',
        _ => return None,
    })
}

/// Tuş + değiştiricilerden karakter üretir.
pub fn translate(key: Key, mods: &Modifiers) -> Option<char> {
    match key {
        Key::ENTER | Key::KP_ENTER => return Some('\n'),
        Key::BACKSPACE => return Some('\x08'),
        Key::TAB => return Some('\t'),
        Key::ESCAPE => return Some('\x1b'),
        Key::KP_DIVIDE => return Some('/'),
        _ => {}
    }
    if key.0 > 0xFF {
        return None;
    }
    let sc = key.0 as u8;
    if let Some(c) = keypad(sc) {
        return if mods.num_lock || sc == 0x37 || sc == 0x4A || sc == 0x4E {
            Some(c)
        } else {
            None
        };
    }
    let chars = match layout() {
        Layout::TurkishQ => turkish_q(sc),
        Layout::Us => us(sc),
    }?;
    if mods.altgr || (mods.ctrl && mods.alt) {
        return (chars.altgr != '\0').then_some(chars.altgr);
    }
    if mods.ctrl && chars.letter {
        // Ctrl+A..Z → 0x01..0x1A (Türkçe harfler için ASCII karşılıkları)
        let base = match chars.normal {
            'ı' => 'i',
            'ğ' => 'g',
            'ü' => 'u',
            'ş' => 's',
            'ö' => 'o',
            'ç' => 'c',
            c => c,
        };
        if base.is_ascii_lowercase() {
            return Some((base as u8 - b'a' + 1) as char);
        }
    }
    let upper = if chars.letter {
        mods.shift ^ mods.caps_lock
    } else {
        mods.shift
    };
    Some(if upper { chars.shift } else { chars.normal })
}

struct State {
    mods: Modifiers,
    extended: bool,
    /// Pause tuşu dizisi (E1 ...) atlanırken kalan bayt sayısı.
    skip: u8,
}

static STATE: Mutex<State> = Mutex::new(State {
    mods: Modifiers {
        shift: false,
        ctrl: false,
        alt: false,
        altgr: false,
        caps_lock: false,
        num_lock: true,
        super_key: false,
    },
    extended: false,
    skip: 0,
});

static LSHIFT: AtomicU8 = AtomicU8::new(0);
static RSHIFT: AtomicU8 = AtomicU8::new(0);

/// PS/2 klavyeden gelen bir tarama kodu baytını işler.
pub fn handle_scancode(byte: u8) {
    feed(byte, true);
}

/// Klavye LED durumu (bit1 Num Lock, bit2 Caps Lock — PS/2 sırası).
pub fn leds() -> u8 {
    let st = STATE.lock();
    (st.mods.caps_lock as u8) << 2 | (st.mods.num_lock as u8) << 1
}

/// Herhangi bir klavyeden (PS/2 ya da USB çevirisi) gelen set-1 baytını işler.
/// Kesmeler kapalıyken çağrılmalıdır.
pub fn feed(byte: u8, from_ps2: bool) {
    let mut st = STATE.lock();
    if st.skip > 0 {
        st.skip -= 1;
        return;
    }
    match byte {
        0xE0 => {
            st.extended = true;
            return;
        }
        0xE1 => {
            st.skip = 5;
            return;
        }
        0xFA | 0xFE | 0x00 | 0xFF => return,
        _ => {}
    }
    let pressed = byte & 0x80 == 0;
    let code = (byte & 0x7F) as u16 | if st.extended { 0x100 } else { 0 };
    st.extended = false;
    let key = Key(code);

    // Sahte shift (E0 2A / E0 AA) Print Screen vb. için gönderilir: yok say.
    if code == 0x12A || code == 0x136 {
        return;
    }

    let mut leds_changed = false;
    match key {
        Key::LSHIFT => LSHIFT.store(pressed as u8, Ordering::Relaxed),
        Key::RSHIFT => RSHIFT.store(pressed as u8, Ordering::Relaxed),
        Key::LCTRL | Key::RCTRL => st.mods.ctrl = pressed,
        Key::LALT => st.mods.alt = pressed,
        Key::RALT => st.mods.altgr = pressed,
        Key::LSUPER | Key::RSUPER => st.mods.super_key = pressed,
        Key::CAPSLOCK if pressed => {
            st.mods.caps_lock = !st.mods.caps_lock;
            leds_changed = true;
        }
        Key::NUMLOCK if pressed => {
            st.mods.num_lock = !st.mods.num_lock;
            leds_changed = true;
        }
        _ => {}
    }
    st.mods.shift = LSHIFT.load(Ordering::Relaxed) != 0 || RSHIFT.load(Ordering::Relaxed) != 0;

    let ch = if pressed {
        translate(key, &st.mods)
    } else {
        None
    };
    let ev = KeyEvent {
        key,
        pressed,
        ch,
        mods: st.mods,
    };
    let leds = (st.mods.caps_lock as u8) << 2 | (st.mods.num_lock as u8) << 1;
    drop(st);

    if leds_changed && from_ps2 {
        // LED komutu: yanıtları kesme işleyicisi ACK olarak yutacak.
        ps2::write_data(0xED);
        ps2::write_data(leds);
    }
    input::push_key(ev);
}

fn irq_handler(_frame: &mut interrupts::TrapFrame) {
    while let Some((byte, aux)) = ps2::read_pending() {
        if aux {
            super::mouse::handle_byte(byte);
        } else {
            handle_scancode(byte);
        }
    }
}

pub fn init() {
    // Klavyeyi varsayılanlara döndür ve taramayı aç.
    ps2::send_keyboard(0xF6);
    ps2::send_keyboard(0xF4);
    interrupts::register_handler(VECTOR, irq_handler);
    apic::route_isa_irq(1, VECTOR);
}
