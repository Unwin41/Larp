//! Giriş olayları (klavye ve fare) için ortak türler ve kuyruklar.

use core::sync::atomic::{AtomicUsize, Ordering};

use spin::Mutex;

/// Fiziksel tuş kodu: PS/2 set 1 tarama kodu; 0xE0 önekli tuşlar için `0x100 |` kod.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Key(pub u16);

impl Key {
    pub const ESCAPE: Key = Key(0x01);
    pub const BACKSPACE: Key = Key(0x0E);
    pub const TAB: Key = Key(0x0F);
    pub const ENTER: Key = Key(0x1C);
    pub const LCTRL: Key = Key(0x1D);
    pub const LSHIFT: Key = Key(0x2A);
    pub const RSHIFT: Key = Key(0x36);
    pub const LALT: Key = Key(0x38);
    pub const SPACE: Key = Key(0x39);
    pub const CAPSLOCK: Key = Key(0x3A);
    pub const F1: Key = Key(0x3B);
    pub const F2: Key = Key(0x3C);
    pub const F3: Key = Key(0x3D);
    pub const F4: Key = Key(0x3E);
    pub const F5: Key = Key(0x3F);
    pub const F6: Key = Key(0x40);
    pub const F7: Key = Key(0x41);
    pub const F8: Key = Key(0x42);
    pub const F9: Key = Key(0x43);
    pub const F10: Key = Key(0x44);
    pub const NUMLOCK: Key = Key(0x45);
    pub const SCROLLLOCK: Key = Key(0x46);
    pub const F11: Key = Key(0x57);
    pub const F12: Key = Key(0x58);
    pub const KP_ENTER: Key = Key(0x11C);
    pub const RCTRL: Key = Key(0x11D);
    pub const KP_DIVIDE: Key = Key(0x135);
    pub const RALT: Key = Key(0x138);
    pub const HOME: Key = Key(0x147);
    pub const UP: Key = Key(0x148);
    pub const PAGE_UP: Key = Key(0x149);
    pub const LEFT: Key = Key(0x14B);
    pub const RIGHT: Key = Key(0x14D);
    pub const END: Key = Key(0x14F);
    pub const DOWN: Key = Key(0x150);
    pub const PAGE_DOWN: Key = Key(0x151);
    pub const INSERT: Key = Key(0x152);
    pub const DELETE: Key = Key(0x153);
    pub const LSUPER: Key = Key(0x15B);
    pub const RSUPER: Key = Key(0x15C);
    pub const MENU: Key = Key(0x15D);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub altgr: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
    pub super_key: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct KeyEvent {
    pub key: Key,
    pub pressed: bool,
    /// Bu tuşun ürettiği karakter (varsa; Ctrl+harf kontrol karakteri üretir).
    pub ch: Option<char>,
    pub mods: Modifiers,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MouseEvent {
    pub dx: i32,
    pub dy: i32,
    pub wheel: i32,
    /// bit0 sol, bit1 sağ, bit2 orta
    pub buttons: u8,
}

/// Sabit boyutlu halka tampon (kesme bağlamında ayırma yapılmaz).
pub struct Ring<T: Copy + Default, const N: usize> {
    buf: [T; N],
    head: usize,
    len: usize,
}

impl<T: Copy + Default, const N: usize> Ring<T, N> {
    pub const fn new(empty: T) -> Self {
        Self {
            buf: [empty; N],
            head: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, v: T) {
        let idx = (self.head + self.len) % N;
        self.buf[idx] = v;
        if self.len == N {
            self.head = (self.head + 1) % N; // en eskisini at
        } else {
            self.len += 1;
        }
    }

    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let v = self.buf[self.head];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(v)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn len(&self) -> usize {
        self.len
    }
}

const EMPTY_KEY: KeyEvent = KeyEvent {
    key: Key(0),
    pressed: false,
    ch: None,
    mods: Modifiers {
        shift: false,
        ctrl: false,
        alt: false,
        altgr: false,
        caps_lock: false,
        num_lock: false,
        super_key: false,
    },
};
const EMPTY_MOUSE: MouseEvent = MouseEvent {
    dx: 0,
    dy: 0,
    wheel: 0,
    buttons: 0,
};

static KEY_QUEUE: Mutex<Ring<KeyEvent, 256>> = Mutex::new(Ring::new(EMPTY_KEY));
static MOUSE_QUEUE: Mutex<Ring<MouseEvent, 256>> = Mutex::new(Ring::new(EMPTY_MOUSE));

/// Olay geldiğinde çağrılan bildirim (ör. bekleyen görevleri uyandır).
static KEY_SINK: AtomicUsize = AtomicUsize::new(0);
static MOUSE_SINK: AtomicUsize = AtomicUsize::new(0);

/// Klavye olaylarını kuyruk yerine doğrudan bir tüketiciye yönlendirir.
pub fn set_key_sink(f: fn(KeyEvent)) {
    KEY_SINK.store(f as usize, Ordering::Release);
}

pub fn set_mouse_sink(f: fn(MouseEvent)) {
    MOUSE_SINK.store(f as usize, Ordering::Release);
}

pub fn push_key(ev: KeyEvent) {
    let sink = KEY_SINK.load(Ordering::Acquire);
    if sink != 0 {
        let f: fn(KeyEvent) = unsafe { core::mem::transmute(sink) };
        f(ev);
        return;
    }
    KEY_QUEUE.lock().push(ev);
}

pub fn push_mouse(ev: MouseEvent) {
    let sink = MOUSE_SINK.load(Ordering::Acquire);
    if sink != 0 {
        let f: fn(MouseEvent) = unsafe { core::mem::transmute(sink) };
        f(ev);
        return;
    }
    MOUSE_QUEUE.lock().push(ev);
}

pub fn pop_key() -> Option<KeyEvent> {
    crate::arch::without_interrupts(|| KEY_QUEUE.lock().pop())
}

pub fn pop_mouse() -> Option<MouseEvent> {
    crate::arch::without_interrupts(|| MOUSE_QUEUE.lock().pop())
}
