//! Terminal (TTY): ekran konsolu + klavye/seri port girdisi + satır disiplini.
//!
//! Kanonik modda girdi satır satır düzenlenir (geri silme, Ctrl+U) ve Enter'a
//! basılınca okunabilir olur. Ham modda (ör. kabuk ve editör) her tuş hemen
//! okunabilir; yön tuşları ANSI kaçış dizilerine çevrilir. Ctrl+C ön plandaki
//! süreci sonlandırır, Ctrl+D satır başında dosya sonu (EOF) üretir.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicBool, Ordering};

use larp_abi::{POLL_IN, POLL_OUT, Stat, errno::*, ioctl};

use super::input::{Key, KeyEvent};
use crate::fs::{Inode, KResult};
use crate::sync::{IrqMutex, WaitQueue};

const DEFAULT_MODE: usize =
    ioctl::TTY_MODE_ECHO | ioctl::TTY_MODE_CANONICAL | ioctl::TTY_MODE_SIGNALS;
const MAX_LINE: usize = 4096;

struct State {
    mode: usize,
    line: Vec<u8>,
    ready: VecDeque<u8>,
    eof: bool,
    fg_pid: u64,
}

static STATE: IrqMutex<State> = IrqMutex::new(State {
    mode: DEFAULT_MODE,
    line: Vec::new(),
    ready: VecDeque::new(),
    eof: false,
    fg_pid: 0,
});
static WQ: WaitQueue = WaitQueue::new();
/// Grafik arayüz ekranı devraldığında metin çıktısı ekrana çizilmez.
static CONSOLE_ACTIVE: AtomicBool = AtomicBool::new(true);

fn echo(bytes: &[u8]) {
    if let Ok(s) = core::str::from_utf8(bytes) {
        output(s);
    }
}

/// Terminale metin yazar (ekran + seri port).
pub fn output(s: &str) {
    if CONSOLE_ACTIVE.load(Ordering::Relaxed) {
        super::console::_print(format_args!("{s}"));
    }
    super::serial::_print(format_args!("{s}"));
}

/// Klavye olayını işler (kesme bağlamında çağrılır).
pub fn on_key(ev: KeyEvent) {
    if !ev.pressed {
        return;
    }
    if let Some(c) = ev.ch {
        input_char(c);
        return;
    }
    let seq: &[u8] = match ev.key {
        Key::UP => b"\x1b[A",
        Key::DOWN => b"\x1b[B",
        Key::RIGHT => b"\x1b[C",
        Key::LEFT => b"\x1b[D",
        Key::HOME => b"\x1b[H",
        Key::END => b"\x1b[F",
        Key::DELETE => b"\x1b[3~",
        Key::PAGE_UP => b"\x1b[5~",
        Key::PAGE_DOWN => b"\x1b[6~",
        Key::INSERT => b"\x1b[2~",
        Key::F1 => b"\x1bOP",
        Key::F2 => b"\x1bOQ",
        Key::F3 => b"\x1bOR",
        Key::F4 => b"\x1bOS",
        _ => return,
    };
    let mut st = STATE.lock();
    if st.mode & ioctl::TTY_MODE_CANONICAL == 0 {
        st.ready.extend(seq);
        drop(st);
        WQ.wake_all();
    }
}

/// Seri porttan gelen baytı işler.
pub fn on_serial_byte(b: u8) {
    match b {
        b'\r' => input_char('\n'),
        0x7F => input_char('\x08'),
        b if b < 0x80 => input_char(b as char),
        // UTF-8 çok baytlı diziler ham olarak geçer.
        b => {
            let mut st = STATE.lock();
            if st.mode & ioctl::TTY_MODE_CANONICAL != 0 {
                st.line.push(b);
            } else {
                st.ready.push_back(b);
                drop(st);
                WQ.wake_all();
            }
        }
    }
}

/// Bir karakteri satır disiplininden geçirir.
pub fn input_char(c: char) {
    let mut st = STATE.lock();
    let signals = st.mode & ioctl::TTY_MODE_SIGNALS != 0;
    let echo_on = st.mode & ioctl::TTY_MODE_ECHO != 0;

    if signals && c == '\x03' {
        let fg = st.fg_pid;
        st.line.clear();
        st.ready.clear();
        drop(st);
        if echo_on {
            echo(b"^C\n");
        }
        if fg != 0 {
            crate::proc::kill(fg);
        }
        WQ.wake_all();
        return;
    }

    let mut buf = [0u8; 4];
    let bytes = c.encode_utf8(&mut buf).as_bytes();

    if st.mode & ioctl::TTY_MODE_CANONICAL == 0 {
        st.ready.extend(bytes);
        drop(st);
        if echo_on {
            echo(bytes);
        }
        WQ.wake_all();
        return;
    }

    match c {
        '\n' => {
            let line = core::mem::take(&mut st.line);
            st.ready.extend(&line);
            st.ready.push_back(b'\n');
            drop(st);
            if echo_on {
                echo(b"\n");
            }
            WQ.wake_all();
        }
        '\x08' => {
            // UTF-8 karakterinin tamamını sil.
            let mut removed = false;
            while let Some(b) = st.line.pop() {
                removed = true;
                if b & 0xC0 != 0x80 {
                    break;
                }
            }
            drop(st);
            if removed && echo_on {
                echo(b"\x08 \x08");
            }
        }
        '\x15' => {
            // Ctrl+U: satırı temizle
            let n = core::str::from_utf8(&st.line)
                .map(|s| s.chars().count())
                .unwrap_or(0);
            st.line.clear();
            drop(st);
            if echo_on {
                for _ in 0..n {
                    echo(b"\x08 \x08");
                }
            }
        }
        '\x04' => {
            // Ctrl+D
            if st.line.is_empty() {
                st.eof = true;
            } else {
                let line = core::mem::take(&mut st.line);
                st.ready.extend(&line);
            }
            drop(st);
            WQ.wake_all();
        }
        c if c.is_control() && c != '\t' => {}
        _ => {
            if st.line.len() + bytes.len() <= MAX_LINE {
                st.line.extend_from_slice(bytes);
                drop(st);
                if echo_on {
                    echo(bytes);
                }
            }
        }
    }
}

pub fn set_foreground(pid: u64) {
    STATE.lock().fg_pid = pid;
}

pub fn foreground() -> u64 {
    STATE.lock().fg_pid
}

pub fn set_console_active(active: bool) {
    CONSOLE_ACTIVE.store(active, Ordering::Relaxed);
}

/// /dev/tty aygıtı.
pub struct TtyDevice {
    ino: u64,
}

pub fn device() -> Arc<TtyDevice> {
    Arc::new(TtyDevice {
        ino: crate::fs::alloc_inode_number(),
    })
}

impl Inode for TtyDevice {
    fn stat(&self) -> Stat {
        crate::fs::devfs::char_stat(self.ino)
    }

    fn read_at(&self, _: u64, buf: &mut [u8], nonblock: bool) -> KResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut n = 0;
        let mut eof = false;
        let ok = WQ.wait_until(|| {
            let mut st = STATE.lock();
            if st.ready.is_empty() {
                if st.eof {
                    st.eof = false;
                    eof = true;
                    return true;
                }
                return nonblock;
            }
            while n < buf.len() {
                match st.ready.pop_front() {
                    Some(b) => {
                        buf[n] = b;
                        n += 1;
                    }
                    None => break,
                }
            }
            true
        });
        if !ok {
            return Err(EINTR);
        }
        if eof {
            return Ok(0);
        }
        if n == 0 && nonblock {
            return Err(EAGAIN);
        }
        Ok(n)
    }

    fn write_at(&self, _: u64, buf: &[u8]) -> KResult<usize> {
        match core::str::from_utf8(buf) {
            Ok(s) => output(s),
            Err(e) => {
                let valid = e.valid_up_to();
                output(core::str::from_utf8(&buf[..valid]).unwrap());
                output("\u{FFFD}");
            }
        }
        Ok(buf.len())
    }

    fn ioctl(&self, cmd: usize, arg: usize) -> KResult<usize> {
        match cmd {
            ioctl::TTY_SET_MODE => {
                let mut st = STATE.lock();
                st.mode = arg;
                // Kanonik moddan çıkarken yarım satırı okunabilir yap.
                if arg & ioctl::TTY_MODE_CANONICAL == 0 && !st.line.is_empty() {
                    let line = core::mem::take(&mut st.line);
                    st.ready.extend(&line);
                }
                Ok(0)
            }
            ioctl::TTY_GET_MODE => Ok(STATE.lock().mode),
            ioctl::TTY_GET_SIZE => {
                let (cols, rows) = super::console::with(|c| c.size_in_cells()).unwrap_or((80, 25));
                Ok((cols << 16) | rows)
            }
            ioctl::TTY_SET_FOREGROUND => {
                set_foreground(arg as u64);
                Ok(0)
            }
            ioctl::KBD_SET_LAYOUT => {
                super::keyboard::set_layout(if arg == 0 {
                    super::keyboard::Layout::TurkishQ
                } else {
                    super::keyboard::Layout::Us
                });
                Ok(0)
            }
            ioctl::KBD_GET_LAYOUT => Ok(super::keyboard::layout() as usize),
            ioctl::CONSOLE_SET_ACTIVE => {
                set_console_active(arg != 0);
                if arg != 0 {
                    super::console::with(|c| c.redraw());
                }
                Ok(0)
            }
            _ => Err(ENOTTY),
        }
    }

    fn poll(&self) -> u16 {
        let st = STATE.lock();
        if !st.ready.is_empty() || st.eof {
            POLL_IN | POLL_OUT
        } else {
            POLL_OUT
        }
    }

    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&WQ)
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// TTY'yi giriş kaynaklarına bağlar.
pub fn init() {
    super::input::set_key_sink(on_key);
    super::serial::enable_rx_interrupt();
    crate::fs::devfs::register("tty", device());
    crate::fs::devfs::register("console", device());
}
