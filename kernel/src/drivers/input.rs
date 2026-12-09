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

    /// Son eklenen öğe.
    pub fn last_mut(&mut self) -> Option<&mut T> {
        if self.len == 0 {
            return None;
        }
        Some(&mut self.buf[(self.head + self.len - 1) % N])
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
    if deliver_mouse(ev) {
        return;
    }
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

// ─────────────────────── /dev/input (grafik arayüz için) ───────────────────────

use alloc::sync::Arc;
use core::any::Any;
use core::sync::atomic::AtomicU64;

use larp_abi::{InputEvent, Stat, errno::*, input_mods, ioctl};

use crate::fs::{Inode, KResult};
use crate::sync::{IrqMutex, WaitQueue};

/// Klavyeyi devralan sürecin kimliği (0: yok)
static GRAB_PID: AtomicU64 = AtomicU64::new(0);
static EVENTS: IrqMutex<Ring<InputEvent, 512>> = IrqMutex::new(Ring::new(InputEvent {
    kind: 0,
    pressed: 0,
    buttons: 0,
    mods: 0,
    code: 0,
    _pad: 0,
    ch: 0,
    dx: 0,
    dy: 0,
    wheel: 0,
}));
static EVENT_WQ: WaitQueue = WaitQueue::new();

fn mods_bits(m: &Modifiers) -> u8 {
    (m.shift as u8 * input_mods::SHIFT)
        | (m.ctrl as u8 * input_mods::CTRL)
        | (m.alt as u8 * input_mods::ALT)
        | (m.altgr as u8 * input_mods::ALTGR)
        | (m.caps_lock as u8 * input_mods::CAPS)
        | (m.super_key as u8 * input_mods::SUPER)
}

pub fn grabbed() -> bool {
    GRAB_PID.load(Ordering::Relaxed) != 0
}

/// Klavye devralındıysa olayı kuyruğa koyar ve `true` döner.
pub fn deliver_grabbed_key(ev: KeyEvent) -> bool {
    if !grabbed() {
        return false;
    }
    EVENTS.lock().push(InputEvent {
        kind: larp_abi::INPUT_KEY,
        pressed: ev.pressed as u8,
        mods: mods_bits(&ev.mods),
        code: ev.key.0,
        ch: ev.ch.map(|c| c as u32).unwrap_or(0),
        ..Default::default()
    });
    EVENT_WQ.wake_all();
    true
}

/// Fare olayını (devralındıysa) kuyruğa koyar; ardışık hareketler birleştirilir.
fn deliver_mouse(ev: MouseEvent) -> bool {
    if !grabbed() {
        return false;
    }
    let mut q = EVENTS.lock();
    let merged = match q.last_mut() {
        Some(last) if last.kind == larp_abi::INPUT_MOUSE && last.buttons == ev.buttons && last.wheel == 0 && ev.wheel == 0 => {
            last.dx += ev.dx;
            last.dy += ev.dy;
            true
        }
        _ => false,
    };
    if !merged {
        q.push(InputEvent {
            kind: larp_abi::INPUT_MOUSE,
            buttons: ev.buttons,
            dx: ev.dx,
            dy: ev.dy,
            wheel: ev.wheel,
            ..Default::default()
        });
    }
    drop(q);
    EVENT_WQ.wake_all();
    true
}

/// Süreç sonlandığında: devralma onundaysa bırak ve metin konsolunu geri getir.
pub fn on_process_exit(pid: u64) {
    if GRAB_PID.compare_exchange(pid, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        crate::arch::without_interrupts(|| while EVENTS.lock().pop().is_some() {});
        super::tty::set_console_active(true);
    }
}

pub struct InputDevice {
    ino: u64,
}

impl Inode for InputDevice {
    fn stat(&self) -> Stat {
        crate::fs::devfs::char_stat(self.ino)
    }

    fn read_at(&self, _: u64, buf: &mut [u8], nonblock: bool) -> KResult<usize> {
        let size = core::mem::size_of::<InputEvent>();
        let max = buf.len() / size;
        if max == 0 {
            return Err(EINVAL);
        }
        let mut n = 0;
        let ok = EVENT_WQ.wait_until(|| {
            let mut q = EVENTS.lock();
            while n < max {
                match q.pop() {
                    Some(ev) => {
                        let bytes = unsafe { core::slice::from_raw_parts(&ev as *const InputEvent as *const u8, size) };
                        buf[n * size..(n + 1) * size].copy_from_slice(bytes);
                        n += 1;
                    }
                    None => break,
                }
            }
            n > 0 || nonblock
        });
        if !ok {
            return Err(EINTR);
        }
        if n == 0 {
            return Err(EAGAIN);
        }
        Ok(n * size)
    }

    fn write_at(&self, _: u64, _: &[u8]) -> KResult<usize> {
        Err(EINVAL)
    }

    fn ioctl(&self, cmd: usize, arg: usize) -> KResult<usize> {
        match cmd {
            ioctl::INPUT_GRAB => {
                let pid = crate::proc::current().map(|p| p.pid).unwrap_or(0);
                if arg != 0 {
                    let cur = GRAB_PID.load(Ordering::Relaxed);
                    if cur != 0 && cur != pid && crate::proc::is_alive(cur) {
                        return Err(EBUSY);
                    }
                    GRAB_PID.store(pid, Ordering::Relaxed);
                } else if GRAB_PID.load(Ordering::Relaxed) == pid {
                    GRAB_PID.store(0, Ordering::Relaxed);
                }
                Ok(0)
            }
            _ => Err(ENOTTY),
        }
    }

    fn poll(&self) -> u16 {
        if EVENTS.lock().is_empty() { 0 } else { larp_abi::POLL_IN }
    }

    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&EVENT_WQ)
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

pub fn init_device() {
    crate::fs::devfs::register("input", Arc::new(InputDevice { ino: crate::fs::alloc_inode_number() }));
}
