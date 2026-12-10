//! Terminal (TTY): satır disiplini, ekran konsolu ve sözde terminaller için ortak.
//!
//! [`Ldisc`] satır disiplinidir: kanonik modda girdi satır satır düzenlenir
//! (geri silme, Ctrl+U) ve Enter'a basılınca okunabilir olur; ham modda (ör.
//! kabuk ve editör) her tuş hemen okunabilir. Ctrl+C ön plandaki süreci
//! sonlandırır, Ctrl+D satır başında dosya sonu (EOF) üretir.
//!
//! Ekran konsolu (`/dev/tty`) klavye ve seri porttan beslenir; sözde
//! terminaller (bkz. `pty`) aynı disiplini grafik terminal pencereleri için kullanır.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicBool, Ordering};

use larp_abi::{POLL_IN, POLL_OUT, Stat, errno::*, ioctl};

use super::input::{Key, KeyEvent};
use crate::fs::{Inode, KResult};
use crate::sync::{IrqMutex, WaitQueue};

pub const DEFAULT_MODE: usize = ioctl::TTY_MODE_ECHO | ioctl::TTY_MODE_CANONICAL | ioctl::TTY_MODE_SIGNALS;
const MAX_LINE: usize = 4096;

/// Satır disiplini durumu.
pub struct Ldisc {
    pub mode: usize,
    line: Vec<u8>,
    ready: VecDeque<u8>,
    eof: bool,
    pub fg_pid: u64,
}

/// Bir girdinin sonucu: yankılanacak baytlar ve sonlandırılacak süreç.
#[derive(Default)]
pub struct InputEffect {
    pub echo: Vec<u8>,
    /// Ön plan grubuna gönderilecek sinyal: (grup, sinyal)
    pub signal: Option<(u64, u32)>,
    pub wake: bool,
    /// Ctrl+\: görev dökümü (hata ayıklama)
    pub dump: bool,
}

impl Ldisc {
    pub const fn new() -> Ldisc {
        Ldisc { mode: DEFAULT_MODE, line: Vec::new(), ready: VecDeque::new(), eof: false, fg_pid: 0 }
    }

    fn canonical(&self) -> bool {
        self.mode & ioctl::TTY_MODE_CANONICAL != 0
    }

    /// Bir karakteri işler.
    pub fn input_char(&mut self, c: char, fx: &mut InputEffect) {
        let signals = self.mode & ioctl::TTY_MODE_SIGNALS != 0;
        let echo_on = self.mode & ioctl::TTY_MODE_ECHO != 0;

        if c == '\x1d' {
            // Ctrl+]: çekirdek görev dökümü (hata ayıklama)
            fx.dump = true;
            return;
        }
        let sig = match c {
            '\x03' => Some((larp_abi::signal::SIGINT, &b"^C\n"[..])),
            '\x1a' => Some((larp_abi::signal::SIGTSTP, &b"^Z\n"[..])),
            '\x1c' => Some((larp_abi::signal::SIGQUIT, &b"^\\\n"[..])),
            _ => None,
        };
        if signals && let Some((sig, echo)) = sig {
            self.line.clear();
            self.ready.clear();
            if echo_on {
                fx.echo.extend_from_slice(echo);
            }
            if self.fg_pid != 0 {
                fx.signal = Some((self.fg_pid, sig));
            }
            fx.wake = true;
            return;
        }

        let mut buf = [0u8; 4];
        let bytes = c.encode_utf8(&mut buf).as_bytes();

        if !self.canonical() {
            self.ready.extend(bytes);
            if echo_on {
                fx.echo.extend_from_slice(bytes);
            }
            fx.wake = true;
            return;
        }

        match c {
            '\n' => {
                let line = core::mem::take(&mut self.line);
                self.ready.extend(&line);
                self.ready.push_back(b'\n');
                if echo_on {
                    fx.echo.push(b'\n');
                }
                fx.wake = true;
            }
            '\x08' | '\x7f' => {
                // UTF-8 karakterinin tamamını sil.
                let mut removed = false;
                while let Some(b) = self.line.pop() {
                    removed = true;
                    if b & 0xC0 != 0x80 {
                        break;
                    }
                }
                if removed && echo_on {
                    fx.echo.extend_from_slice(b"\x08 \x08");
                }
            }
            '\x15' => {
                // Ctrl+U: satırı temizle
                let n = core::str::from_utf8(&self.line).map(|s| s.chars().count()).unwrap_or(0);
                self.line.clear();
                if echo_on {
                    for _ in 0..n {
                        fx.echo.extend_from_slice(b"\x08 \x08");
                    }
                }
            }
            '\x04' => {
                // Ctrl+D
                if self.line.is_empty() {
                    self.eof = true;
                } else {
                    let line = core::mem::take(&mut self.line);
                    self.ready.extend(&line);
                }
                fx.wake = true;
            }
            c if c.is_control() && c != '\t' => {}
            _ => {
                if self.line.len() + bytes.len() <= MAX_LINE {
                    self.line.extend_from_slice(bytes);
                    if echo_on {
                        fx.echo.extend_from_slice(bytes);
                    }
                }
            }
        }
    }

    /// Ham baytları (ör. kaçış dizileri) doğrudan okunabilir yapar (yalnızca ham modda).
    pub fn input_raw(&mut self, bytes: &[u8], fx: &mut InputEffect) {
        if !self.canonical() {
            self.ready.extend(bytes);
            fx.wake = true;
        }
    }

    /// UTF-8 bayt akışını işler (sözde terminal ana ucu ve seri port için).
    pub fn input_bytes(&mut self, bytes: &[u8], fx: &mut InputEffect) {
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            // Kaçış dizileri ham modda olduğu gibi geçer.
            if b == 0x1B && !self.canonical() {
                let end = escape_len(&bytes[i..]);
                self.input_raw(&bytes[i..i + end], fx);
                i += end;
                continue;
            }
            let len = match b {
                0x00..=0x7F => 1,
                0xC0..=0xDF => 2,
                0xE0..=0xEF => 3,
                _ => 4,
            };
            let end = (i + len).min(bytes.len());
            match core::str::from_utf8(&bytes[i..end]).ok().and_then(|s| s.chars().next()) {
                Some('\r') => self.input_char('\n', fx),
                Some(c) => self.input_char(c, fx),
                None => {}
            }
            i = end;
        }
    }

    pub fn set_mode(&mut self, mode: usize) {
        self.mode = mode;
        // Kanonik moddan çıkarken yarım satırı okunabilir yap.
        if mode & ioctl::TTY_MODE_CANONICAL == 0 && !self.line.is_empty() {
            let line = core::mem::take(&mut self.line);
            self.ready.extend(&line);
        }
    }

    pub fn readable(&self) -> bool {
        !self.ready.is_empty() || self.eof
    }

    /// Okunabilir veriyi verir. `Some(0)`: dosya sonu, `None`: veri yok.
    pub fn read(&mut self, buf: &mut [u8]) -> Option<usize> {
        if self.ready.is_empty() {
            if self.eof {
                self.eof = false;
                return Some(0);
            }
            return None;
        }
        let mut n = 0;
        while n < buf.len() {
            match self.ready.pop_front() {
                Some(b) => {
                    buf[n] = b;
                    n += 1;
                }
                None => break,
            }
        }
        Some(n)
    }
}

impl Default for Ldisc {
    fn default() -> Self {
        Self::new()
    }
}

/// Bir kaçış dizisinin uzunluğu (ESC [ ... son harf, ESC O x).
fn escape_len(b: &[u8]) -> usize {
    if b.len() < 2 {
        return 1;
    }
    match b[1] {
        b'[' => {
            let mut i = 2;
            while i < b.len() && !(0x40..=0x7E).contains(&b[i]) {
                i += 1;
            }
            (i + 1).min(b.len())
        }
        b'O' => 3.min(b.len()),
        _ => 2,
    }
}

/// Özel bir tuşun ANSI kaçış dizisi.
pub fn key_sequence(key: Key) -> Option<&'static [u8]> {
    Some(match key {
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
        _ => return None,
    })
}

// ─────────────────────────────── Ekran konsolu ───────────────────────────────

static STATE: IrqMutex<Ldisc> = IrqMutex::new(Ldisc::new());
static WQ: WaitQueue = WaitQueue::new();
/// Grafik arayüz ekranı devraldığında metin yalnızca gölge tampona çizilir.
static CONSOLE_ACTIVE: AtomicBool = AtomicBool::new(true);

/// Terminale metin yazar (ekran + seri port).
pub fn output(s: &str) {
    super::console::_print(format_args!("{s}"));
    super::serial::_print(format_args!("{s}"));
}

fn apply(fx: InputEffect) {
    if !fx.echo.is_empty() {
        output(&alloc::string::String::from_utf8_lossy(&fx.echo));
    }
    if let Some((fg, sig)) = fx.signal {
        crate::signal::send_foreground(fg, sig);
    }
    if fx.dump {
        super::serial::_print(format_args!("{}", crate::task::debug_dump()));
    }
    if fx.wake {
        WQ.wake_all();
    }
}

/// Arka plandaki bir süreç terminalden okumak isterse grubu SIGTTIN ile
/// durdurulur (okuma sürdürülünce yeniden denenir). Sinyal yoksayılıyorsa EIO.
pub fn background_read_check(fg: u64) -> KResult<()> {
    if fg == 0 {
        return Ok(());
    }
    let Some(p) = crate::proc::current() else { return Ok(()) };
    let pgid = p.pgid.load(core::sync::atomic::Ordering::Relaxed);
    if pgid == fg || p.pid == fg || crate::proc::get(fg).is_none_or(|f| f.state() == crate::proc::ProcState::Zombie) && crate::proc::all().iter().all(|q| q.pgid.load(core::sync::atomic::Ordering::Relaxed) != fg) {
        return Ok(());
    }
    let sig = larp_abi::signal::SIGTTIN;
    let ignored = p.sig_actions.lock()[sig as usize].handler == larp_abi::signal::SIG_IGN
        || crate::task::current().sig_mask.load(core::sync::atomic::Ordering::Relaxed) & (1 << sig) != 0;
    if ignored {
        return Err(EIO);
    }
    crate::signal::send_group(pgid, sig);
    Err(EINTR)
}

/// Klavye olayını işler (kesme bağlamında çağrılır).
pub fn on_key(ev: KeyEvent) {
    // Grafik arayüz klavyeyi devraldıysa olaylar ona gider.
    if super::input::deliver_grabbed_key(ev) {
        return;
    }
    if !ev.pressed {
        return;
    }
    let mut fx = InputEffect::default();
    if let Some(c) = ev.ch {
        STATE.lock().input_char(c, &mut fx);
    } else if let Some(seq) = key_sequence(ev.key) {
        STATE.lock().input_raw(seq, &mut fx);
    }
    apply(fx);
}

/// Seri porttan gelen baytı işler.
pub fn on_serial_byte(b: u8) {
    let mut fx = InputEffect::default();
    {
        let mut st = STATE.lock();
        match b {
            b'\r' => st.input_char('\n', &mut fx),
            0x7F => st.input_char('\x08', &mut fx),
            b if b < 0x80 => st.input_char(b as char, &mut fx),
            // UTF-8 çok baytlı diziler: kanonik modda satıra, ham modda doğrudan.
            b => {
                if st.mode & ioctl::TTY_MODE_CANONICAL != 0 {
                    st.line.push(b);
                } else {
                    st.ready.push_back(b);
                    fx.wake = true;
                }
            }
        }
    }
    apply(fx);
}

/// Bir karakteri konsolun satır disiplininden geçirir.
pub fn input_char(c: char) {
    let mut fx = InputEffect::default();
    STATE.lock().input_char(c, &mut fx);
    apply(fx);
}

pub fn set_foreground(pid: u64) {
    STATE.lock().fg_pid = pid;
}

pub fn foreground() -> u64 {
    STATE.lock().fg_pid
}

pub fn set_console_active(active: bool) {
    CONSOLE_ACTIVE.store(active, Ordering::Relaxed);
    super::console::with(|c| {
        c.framebuffer().set_hidden(!active);
        if active {
            c.redraw();
        }
    });
}

pub fn console_active() -> bool {
    CONSOLE_ACTIVE.load(Ordering::Relaxed)
}

/// Konsol ve sözde terminallerin ortak ioctl'leri (klavye düzeni, konsol).
pub fn common_ioctl(cmd: usize, arg: usize) -> KResult<usize> {
    match cmd {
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
            Ok(0)
        }
        _ => Err(ENOTTY),
    }
}

/// /dev/tty aygıtı.
pub struct TtyDevice {
    ino: u64,
}

pub fn device() -> Arc<TtyDevice> {
    Arc::new(TtyDevice { ino: crate::fs::alloc_inode_number() })
}

impl Inode for TtyDevice {
    fn stat(&self) -> Stat {
        crate::fs::devfs::char_stat(self.ino)
    }

    fn read_at(&self, _: u64, buf: &mut [u8], nonblock: bool) -> KResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        background_read_check(STATE.lock().fg_pid)?;
        let mut result = None;
        let ok = WQ.wait_until(|| {
            result = STATE.lock().read(buf);
            result.is_some() || nonblock
        });
        if !ok {
            return Err(EINTR);
        }
        result.ok_or(EAGAIN)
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
                STATE.lock().set_mode(arg);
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
            _ => common_ioctl(cmd, arg),
        }
    }

    fn poll(&self) -> u16 {
        if STATE.lock().readable() { POLL_IN | POLL_OUT } else { POLL_OUT }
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
    super::input::init_device();
}
