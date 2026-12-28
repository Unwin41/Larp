//! `<larp/pencere.h>`: C programları için pencere, ses, iş parçacığı ve UDP.
//!
//! Pencere, masaüstü (`masa`) çalışıyorsa onun protokolüyle ([`gui::proto`])
//! açılır; çalışmıyorsa ekran ve giriş aygıtları doğrudan kullanılır. Program
//! iki durumda da aynı yüzeye çizer ve aynı olayları alır.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::{c_char, c_int, c_void};
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};

use gui::proto::{self, Decoder, Msg};
use larp::abi::{INPUT_KEY, INPUT_MOUSE, InputEvent, POLL_HUP, POLL_IN, PollFd, prot};
use larp::fb::{Framebuffer, Input};
use larp::local::Stream;
use larp::mem::{Mapping, map_file, memfd};
use larp::net::UdpSocket;
use larp::sync::{Condvar, Mutex};
use larp_abi::errno::{EINVAL, EIO};

use crate::util::{cstr, fail, set_errno};

const EV_KEY: c_int = 1;
const EV_MOTION: c_int = 2;
const EV_BUTTON: c_int = 3;
const EV_WHEEL: c_int = 4;
const EV_RESIZE: c_int = 5;
const EV_FOCUS: c_int = 6;
const EV_CLOSE: c_int = 7;

const WIN_FULLSCREEN: c_int = 1;
const WIN_SCREEN: c_int = 2;

/// Önceki karenin çizilmesi en çok bu kadar beklenir (küçültülmüş pencere).
const FRAME_WAIT_MS: u64 = 100;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Event {
    ty: c_int,
    pressed: c_int,
    repeat: c_int,
    code: c_int,
    ch: u32,
    mods: c_int,
    x: c_int,
    y: c_int,
    dx: c_int,
    dy: c_int,
    button: c_int,
    wheel: c_int,
}

#[repr(C)]
pub struct Surface {
    pixels: *mut u32,
    width: c_int,
    height: c_int,
    stride: c_int,
}

/// Masaüstündeki pencere
struct Desk {
    s: Stream,
    dec: Decoder,
    /// Paylaşılan tampon; boyut değişince ilk çizimde yeniden açılır
    buf: Option<(larp::fs::File, Mapping)>,
    /// `buf` sunucuya bağlandı mı
    attached: bool,
    /// Gönderilen karenin çizildiği henüz bildirilmedi
    waiting: bool,
    /// Bağlantı koptu
    gone: bool,
}

/// Masaüstü yokken ekranın kendisi
struct Screen {
    fb: Framebuffer,
    input: Input,
    px: Vec<u32>,
}

enum Kind {
    Desk(Desk),
    Screen(Screen),
}

pub struct Window {
    kind: Kind,
    w: i32,
    h: i32,
    screen: (i32, i32),
    queue: VecDeque<Event>,
    /// Basılı tuşlar (kod başına bir bit): yineleme ve odak kaybı için
    down: [u64; 8],
    /// Basılı fare düğmeleri (bit0 sol, bit1 sağ, bit2 orta)
    buttons: u8,
    mouse: (i32, i32),
    grab: bool,
}

static ICON: AtomicI32 = AtomicI32::new(4);

impl Window {
    fn push(&mut self, e: Event) {
        self.queue.push_back(e);
    }

    fn key(&mut self, code: u16, ch: u32, mods: u8, pressed: bool) {
        let (i, bit) = ((code as usize >> 6) & 7, 1u64 << (code & 63));
        let was = self.down[i] & bit != 0;
        if pressed {
            self.down[i] |= bit;
        } else {
            self.down[i] &= !bit;
        }
        self.push(Event {
            ty: EV_KEY,
            code: code as c_int,
            ch,
            mods: mods as c_int,
            pressed: pressed as c_int,
            repeat: (pressed && was) as c_int,
            ..Default::default()
        });
    }

    fn button(&mut self, bit: u8, pressed: bool) {
        // C tarafında sıra SDL ve X11'deki gibi: sol, orta, sağ
        let button = match bit {
            1 => 1,
            2 => 3,
            _ => 2,
        };
        if pressed {
            self.buttons |= bit;
        } else if self.buttons & bit == 0 {
            return;
        } else {
            self.buttons &= !bit;
        }
        let (x, y) = self.mouse;
        self.push(Event { ty: EV_BUTTON, button, pressed: pressed as c_int, x, y, ..Default::default() });
    }

    /// Odak gidince basılı kalan tuşlar ve düğmeler bırakılmış sayılır.
    fn release_all(&mut self) {
        for i in 0..self.down.len() {
            while self.down[i] != 0 {
                let code = (i as u32) << 6 | self.down[i].trailing_zeros();
                self.key(code as u16, 0, 0, false);
            }
        }
        for bit in [1, 2, 4] {
            self.button(bit, false);
        }
    }

    fn resized(&mut self, w: i32, h: i32) {
        (self.w, self.h) = (w.max(1), h.max(1));
        if let Kind::Desk(d) = &mut self.kind {
            d.buf = None;
        }
        let (x, y) = (self.w, self.h);
        // Kenarından sürüklenen pencere çok sayıda ara boyut üretir: sonuncusu yeter.
        if let Some(e) = self.queue.back_mut()
            && e.ty == EV_RESIZE
        {
            (e.x, e.y) = (x, y);
            return;
        }
        self.push(Event { ty: EV_RESIZE, x, y, ..Default::default() });
    }

    fn message(&mut self, m: Msg) {
        match m {
            Msg::Welcome { screen_w, screen_h } => self.screen = (screen_w, screen_h),
            Msg::Configure { w, h } => self.resized(w, h),
            Msg::Key { code, ch, mods, pressed } => self.key(code, ch, mods, pressed),
            Msg::Mouse { x, y, kind, button, wheel, .. } => {
                match kind {
                    proto::mouse::WHEEL => {
                        // Sunucuda aşağı pozitif
                        self.push(Event { ty: EV_WHEEL, wheel: -wheel, x, y, ..Default::default() });
                    }
                    k => {
                        if !self.grab && (x, y) != self.mouse {
                            let (ox, oy) = core::mem::replace(&mut self.mouse, (x, y));
                            self.push(Event { ty: EV_MOTION, x, y, dx: x - ox, dy: y - oy, ..Default::default() });
                        }
                        if k == proto::mouse::DOWN || k == proto::mouse::UP {
                            self.button(button, k == proto::mouse::DOWN);
                        }
                    }
                };
            }
            Msg::MouseRel { dx, dy } => self.motion(dx, dy),
            Msg::Frame => {
                if let Kind::Desk(d) = &mut self.kind {
                    d.waiting = false;
                }
            }
            Msg::Focus(on) => {
                if !on {
                    self.release_all();
                }
                self.push(Event { ty: EV_FOCUS, pressed: on as c_int, ..Default::default() });
            }
            Msg::CloseRequest => self.push(Event { ty: EV_CLOSE, ..Default::default() }),
            _ => {}
        }
    }

    /// Yakalı farenin göreli hareketi; art arda gelenler toplanır.
    fn motion(&mut self, dx: i32, dy: i32) {
        let (x, y) = self.mouse;
        if let Some(e) = self.queue.back_mut()
            && e.ty == EV_MOTION
        {
            e.dx += dx;
            e.dy += dy;
            (e.x, e.y) = (x, y);
            return;
        }
        self.push(Event { ty: EV_MOTION, x, y, dx, dy, ..Default::default() });
    }

    fn raw(&mut self, ev: &InputEvent) {
        match ev.kind {
            INPUT_KEY => self.key(ev.code, ev.ch, ev.mods, ev.pressed != 0),
            INPUT_MOUSE => {
                if ev.dx != 0 || ev.dy != 0 {
                    self.mouse =
                        ((self.mouse.0 + ev.dx).clamp(0, self.w - 1), (self.mouse.1 + ev.dy).clamp(0, self.h - 1));
                    self.motion(ev.dx, ev.dy);
                }
                if ev.wheel != 0 {
                    let (x, y) = self.mouse;
                    self.push(Event { ty: EV_WHEEL, wheel: -ev.wheel, x, y, ..Default::default() });
                }
                for bit in [1u8, 2, 4] {
                    if (ev.buttons ^ self.buttons) & bit != 0 {
                        self.button(bit, ev.buttons & bit != 0);
                    }
                }
            }
            _ => {}
        }
    }

    /// Gelenleri kuyruğa alır; hiçbir şey yoksa `timeout` ms bekler.
    fn pump(&mut self, timeout: Option<u64>) {
        let fd = match &self.kind {
            Kind::Desk(d) if d.gone => {
                // Bağlantı yok: program kapanana dek yalnızca süre geçer.
                larp::time::sleep_ms(timeout.unwrap_or(1000).min(1000));
                return;
            }
            Kind::Desk(d) => d.s.fd(),
            Kind::Screen(s) => s.input.fd(),
        };
        let mut fds = [PollFd { fd: fd as i32, events: POLL_IN, revents: 0 }];
        larp::io::poll(&mut fds, timeout);
        if fds[0].revents & (POLL_IN | POLL_HUP) == 0 {
            return;
        }
        match &mut self.kind {
            Kind::Desk(d) => {
                let mut tmp = [0u8; 8192];
                match d.s.read(&mut tmp) {
                    Ok(n) if n > 0 => d.dec.push(&tmp[..n]),
                    _ => d.dec.broken = true,
                }
                loop {
                    let Kind::Desk(d) = &mut self.kind else { return };
                    let Some(m) = d.dec.next() else {
                        if d.dec.broken {
                            d.gone = true;
                            d.waiting = false;
                            self.push(Event { ty: EV_CLOSE, ..Default::default() });
                        }
                        return;
                    };
                    self.message(m);
                }
            }
            Kind::Screen(s) => {
                let mut evs = [InputEvent::default(); 64];
                let n = s.input.read(&mut evs).unwrap_or(0);
                for e in &evs[..n] {
                    self.raw(e);
                }
            }
        }
    }

    fn send(&self, m: &Msg) -> bool {
        match &self.kind {
            Kind::Desk(d) => !d.gone && d.s.write_all(&m.encode()).is_ok(),
            Kind::Screen(_) => false,
        }
    }

    /// Önceki kare ekrana yazılana dek bekler: sunucu okurken üstüne çizilmez.
    fn wait_frame(&mut self) {
        let end = larp::time::uptime_ms() + FRAME_WAIT_MS;
        while let Kind::Desk(Desk { waiting: true, .. }) = &self.kind {
            let now = larp::time::uptime_ms();
            if now >= end {
                break;
            }
            self.pump(Some(end - now));
        }
    }

    fn surface(&mut self) -> *mut u32 {
        self.wait_frame();
        let len = self.w as usize * self.h as usize * 4;
        match &mut self.kind {
            Kind::Desk(d) => {
                if d.buf.is_none() {
                    let Ok(f) = memfd("pencere") else { return null_mut() };
                    if f.set_len(len as u64).is_err() {
                        return null_mut();
                    }
                    let Ok(m) = map_file(&f, 0, len, prot::READ | prot::WRITE, true) else { return null_mut() };
                    d.buf = Some((f, m));
                    d.attached = false;
                }
                d.buf.as_ref().map_or(null_mut(), |(_, m)| m.as_ptr() as *mut u32)
            }
            Kind::Screen(s) => s.px.as_mut_ptr(),
        }
    }

    fn present(&mut self, x: i32, y: i32, w: i32, h: i32) {
        let (x0, y0) = (x.clamp(0, self.w), y.clamp(0, self.h));
        let (mut w, mut h) = (x.saturating_add(w).min(self.w) - x0, y.saturating_add(h).min(self.h) - y0);
        let (mut x, mut y) = (x0, y0);
        if w <= 0 || h <= 0 {
            return;
        }
        let (fw, fh) = (self.w, self.h);
        match &mut self.kind {
            Kind::Desk(d) => {
                let Some((f, _)) = &d.buf else { return };
                if d.gone {
                    return;
                }
                if !d.attached {
                    // Yeni tampon ancak ilk karesi hazırken bağlanır; böylece
                    // boyutlandırma sırasında boş pencere görünmez.
                    if d.s.send_fd(f).is_err() || d.s.write_all(&Msg::Attach { w: fw, h: fh }.encode()).is_err() {
                        return;
                    }
                    d.attached = true;
                    (x, y, w, h) = (0, 0, fw, fh);
                }
                d.waiting = d.s.write_all(&Msg::Damage { x, y, w, h }.encode()).is_ok();
            }
            Kind::Screen(s) => {
                s.fb.blit(&s.px, fw as usize, x as usize, y as usize, w as usize, h as usize);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.send(&Msg::Close);
        if let Kind::Screen(_) = &self.kind {
            let _ = larp::tty::set_console_active(true);
            larp::print!("\x1b[2J\x1b[H");
            larp::io::flush();
        }
    }
}

fn open(title: &str, w: i32, h: i32, flags: c_int) -> larp::Result<Window> {
    let blank = |kind, w, h| Window {
        kind,
        w,
        h,
        screen: (w, h),
        queue: VecDeque::new(),
        down: [0; 8],
        buttons: 0,
        mouse: (w / 2, h / 2),
        grab: false,
    };
    let conn = if flags & WIN_SCREEN != 0 { None } else { Stream::connect(proto::SOCKET).ok() };
    let Some(s) = conn else {
        let fb = Framebuffer::open()?;
        if fb.info.bpp < 24 {
            return Err(larp::Error(EINVAL));
        }
        let input = Input::grab()?;
        let _ = larp::tty::set_console_active(false);
        let (w, h) = (fb.width(), fb.height());
        let mut px = Vec::new();
        px.resize(w * h, 0);
        return Ok(blank(Kind::Screen(Screen { fb, input, px }), w as i32, h as i32));
    };
    let d = Desk { s, dec: Decoder::new(), buf: None, attached: false, waiting: false, gone: false };
    let mut win = blank(Kind::Desk(d), w, h);
    win.send(&Msg::Create {
        version: proto::VERSION,
        w,
        h,
        min_w: 160,
        min_h: 100,
        icon: ICON.load(Ordering::Relaxed) as u8,
        flags: proto::flags::FRAME_ACK,
        title: String::from(title),
    });
    if flags & WIN_FULLSCREEN != 0 {
        win.send(&Msg::Fullscreen(true));
    }
    // Gerçek boyut gelmeden çizime başlanmaz.
    let end = larp::time::uptime_ms() + 10_000;
    while !win.queue.iter().any(|e| e.ty == EV_RESIZE) {
        if matches!(&win.kind, Kind::Desk(d) if d.gone) || larp::time::uptime_ms() > end {
            return Err(larp::Error(EIO));
        }
        win.pump(Some(100));
    }
    Ok(win)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_open(title: *const c_char, w: c_int, h: c_int, flags: c_int) -> *mut Window {
    let title = unsafe { cstr(title) }.unwrap_or("");
    match open(title, w.clamp(16, 8192), h.clamp(16, 8192), flags) {
        Ok(w) => Box::into_raw(Box::new(w)),
        Err(e) => fail(e.0, null_mut()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_close(w: *mut Window) {
    if !w.is_null() {
        drop(unsafe { Box::from_raw(w) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_surface(w: *mut Window, out: *mut Surface) {
    let w = unsafe { &mut *w };
    let pixels = w.surface();
    unsafe { *out = Surface { pixels, width: w.w, height: w.h, stride: w.w } };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_present(w: *mut Window) {
    let w = unsafe { &mut *w };
    w.present(0, 0, w.w, w.h);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_present_rect(w: *mut Window, x: c_int, y: c_int, rw: c_int, rh: c_int) {
    unsafe { &mut *w }.present(x, y, rw, rh);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_poll(w: *mut Window, e: *mut Event, timeout_ms: c_int) -> c_int {
    let w = unsafe { &mut *w };
    let end = larp::time::uptime_ms().saturating_add(timeout_ms.max(0) as u64);
    loop {
        if let Some(ev) = w.queue.pop_front() {
            unsafe { *e = ev };
            return 1;
        }
        let left = end.saturating_sub(larp::time::uptime_ms());
        w.pump(if timeout_ms < 0 { None } else { Some(left) });
        if w.queue.is_empty() && timeout_ms >= 0 && larp::time::uptime_ms() >= end {
            unsafe { *e = Event::default() };
            return 0;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_set_title(w: *mut Window, title: *const c_char) {
    if let Ok(t) = unsafe { cstr(title) } {
        unsafe { &*w }.send(&Msg::Title(String::from(t)));
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn larp_window_set_icon(icon: c_int) {
    ICON.store(icon, Ordering::Relaxed);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_set_fullscreen(w: *mut Window, on: c_int) {
    unsafe { &*w }.send(&Msg::Fullscreen(on != 0));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_is_fullscreen(w: *mut Window) -> c_int {
    // Kullanıcı da Super+F ile değiştirebilir: bayrak yerine boyuta bakılır.
    let w = unsafe { &*w };
    ((w.w, w.h) == w.screen) as c_int
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_grab_mouse(w: *mut Window, on: c_int) {
    let w = unsafe { &mut *w };
    if w.grab != (on != 0) {
        w.grab = on != 0;
        w.send(&Msg::GrabMouse(on != 0));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_screen_size(w: *mut Window, sw: *mut c_int, sh: *mut c_int) {
    let s = unsafe { &*w }.screen;
    unsafe {
        *sw = s.0;
        *sh = s.1;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_window_on_desktop(w: *mut Window) -> c_int {
    matches!(unsafe { &*w }.kind, Kind::Desk(_)) as c_int
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_notify(w: *mut Window, title: *const c_char, body: *const c_char) {
    let (t, b) = unsafe { (cstr(title).unwrap_or(""), cstr(body).unwrap_or("")) };
    unsafe { &*w }.send(&Msg::Notify { title: String::from(t), body: String::from(b) });
}

// ───────────────────────────── Ses ─────────────────────────────

struct Audio {
    stop: AtomicBool,
    pause: AtomicBool,
}

static AUDIO: Mutex<Option<(Arc<Audio>, larp::thread::JoinHandle<()>)>> = Mutex::new(None);

/// Bir seferde üretilen örnek çifti
const CHUNK: usize = 256;

#[unsafe(no_mangle)]
pub extern "C" fn larp_audio_open(
    fill: Option<extern "C" fn(*mut c_void, *mut i16, c_int)>,
    user: *mut c_void,
    latency_ms: c_int,
) -> c_int {
    let Some(fill) = fill else { return fail(EINVAL, -1) };
    let mut slot = AUDIO.lock();
    if slot.is_some() {
        return fail(larp_abi::errno::EBUSY, -1);
    }
    let dsp = match larp::sound::Dsp::open() {
        Ok(d) => d,
        Err(e) => return fail(e.0, -1),
    };
    let ctl = Arc::new(Audio { stop: AtomicBool::new(false), pause: AtomicBool::new(false) });
    let c = ctl.clone();
    let user = user as usize;
    let target = (latency_ms.clamp(10, 250) as usize) * 48;
    let r = larp::thread::Builder::new().spawn(move || {
        // Kare çizimi sesi kesmesin (izin yoksa olağan öncelikte kalır)
        let _ = larp::thread::set_priority(larp::thread::current_id(), -10);
        let mut buf = [[0i16; 2]; CHUNK];
        while !c.stop.load(Ordering::Acquire) {
            if c.pause.load(Ordering::Relaxed) || dsp.pending_frames() + CHUNK > target {
                larp::time::sleep_ms(2);
                continue;
            }
            fill(user as *mut c_void, buf.as_mut_ptr() as *mut i16, CHUNK as c_int);
            if dsp.write(&buf).is_err() {
                larp::time::sleep_ms(10);
            }
        }
    });
    match r {
        Ok(h) => {
            *slot = Some((ctl, h));
            0
        }
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn larp_audio_close() {
    let a = AUDIO.lock().take();
    if let Some((ctl, h)) = a {
        ctl.stop.store(true, Ordering::Release);
        h.join();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn larp_audio_pause(on: c_int) {
    if let Some((ctl, _)) = AUDIO.lock().as_ref() {
        ctl.pause.store(on != 0, Ordering::Relaxed);
    }
}

// ───────────────────────────── İş parçacığı ─────────────────────────────

/// Özyinelemeli kilit: sahibi yeniden kilitleyebilir.
pub struct CMutex {
    owner: AtomicU64,
    count: AtomicU32,
    held: Mutex<bool>,
    free: Condvar,
}

#[unsafe(no_mangle)]
pub extern "C" fn larp_mutex_new() -> *mut CMutex {
    Box::into_raw(Box::new(CMutex {
        owner: AtomicU64::new(0),
        count: AtomicU32::new(0),
        held: Mutex::new(false),
        free: Condvar::new(),
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_mutex_free(m: *mut CMutex) {
    if !m.is_null() {
        drop(unsafe { Box::from_raw(m) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_mutex_lock(m: *mut CMutex) {
    let m = unsafe { &*m };
    let me = larp::thread::current_id();
    if m.owner.load(Ordering::Relaxed) != me {
        let mut g = m.free.wait_while(m.held.lock(), |h| *h);
        *g = true;
        drop(g);
        m.owner.store(me, Ordering::Relaxed);
    }
    m.count.fetch_add(1, Ordering::Relaxed);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_mutex_unlock(m: *mut CMutex) {
    let m = unsafe { &*m };
    if m.owner.load(Ordering::Relaxed) != larp::thread::current_id() {
        return;
    }
    if m.count.fetch_sub(1, Ordering::Relaxed) == 1 {
        m.owner.store(0, Ordering::Relaxed);
        *m.held.lock() = false;
        m.free.notify_one();
    }
}

pub struct CThread(UnsafeCell<Option<larp::thread::JoinHandle<c_int>>>);

#[unsafe(no_mangle)]
pub extern "C" fn larp_thread_start(f: Option<extern "C" fn(*mut c_void) -> c_int>, arg: *mut c_void) -> *mut CThread {
    let Some(f) = f else { return fail(EINVAL, null_mut()) };
    let arg = arg as usize;
    match larp::thread::Builder::new().spawn(move || f(arg as *mut c_void)) {
        Ok(h) => Box::into_raw(Box::new(CThread(UnsafeCell::new(Some(h))))),
        Err(e) => fail(e.0, null_mut()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_thread_join(t: *mut CThread) -> c_int {
    if t.is_null() {
        return -1;
    }
    let t = unsafe { Box::from_raw(t) };
    t.0.into_inner().map_or(-1, |h| h.join())
}

#[unsafe(no_mangle)]
pub extern "C" fn larp_time_ns() -> u64 {
    larp::time::monotonic_ns()
}

#[unsafe(no_mangle)]
pub extern "C" fn larp_sleep_ns(ns: u64) {
    larp::time::sleep_ns(ns);
}

// ───────────────────────────── UDP ─────────────────────────────

/// Tanımlayıcıyı kapatmadan `UdpSocket` olarak kullanır.
fn with_udp<R>(fd: c_int, f: impl FnOnce(&UdpSocket) -> R) -> R {
    let s = UdpSocket::from_fd(fd as usize);
    let r = f(&s);
    s.into_fd();
    r
}

#[unsafe(no_mangle)]
pub extern "C" fn larp_udp_open(port: c_int) -> c_int {
    let Ok(port) = u16::try_from(port) else { return fail(EINVAL, -1) };
    match UdpSocket::bind(port) {
        Ok(s) => s.into_fd() as c_int,
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_udp_send(fd: c_int, ip: u32, port: c_int, data: *const c_void, len: usize) -> c_int {
    let data = unsafe { core::slice::from_raw_parts(data as *const u8, len) };
    match with_udp(fd, |s| s.send_to(data, ip.to_be_bytes(), port as u16)) {
        Ok(n) => n as c_int,
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_udp_recv(
    fd: c_int,
    ip: *mut u32,
    port: *mut c_int,
    buf: *mut c_void,
    len: usize,
) -> c_int {
    if !larp::io::wait_readable(fd as usize, Some(0)) {
        return 0;
    }
    let buf = unsafe { core::slice::from_raw_parts_mut(buf as *mut u8, len) };
    match with_udp(fd, |s| s.recv_from(buf, Some(1))) {
        Ok((n, from)) => {
            unsafe {
                *ip = u32::from_be_bytes(from.ip.as_v4().unwrap_or_default());
                *port = from.port as c_int;
            }
            n as c_int
        }
        Err(e) => {
            set_errno(e.0);
            if e.0 == larp_abi::errno::ETIMEDOUT || e.0 == larp_abi::errno::EAGAIN { 0 } else { -1 }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_resolve(host: *const c_char, ip: *mut u32) -> c_int {
    let Ok(host) = (unsafe { cstr(host) }) else { return fail(EINVAL, -1) };
    let r = match larp::net::parse_ip(host) {
        Some(a) => Ok(a),
        // Bu arayüz (DOOM'un ağ oyunu) yalnızca IPv4 taşır.
        None => larp::net::resolve_all(host).and_then(|l| l.iter().find_map(|a| a.as_v4()).ok_or(larp::Error(larp_abi::errno::ENOENT))),
    };
    match r {
        Ok(a) => {
            unsafe { *ip = u32::from_be_bytes(a) };
            0
        }
        Err(e) => fail(e.0, -1),
    }
}

// ───────────────────────────── Sıkıştırma ─────────────────────────────

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_gunzip(data: *const c_void, len: usize, out_len: *mut usize) -> *mut c_void {
    let data = unsafe { core::slice::from_raw_parts(data as *const u8, len) };
    let Ok(v) = larp::deflate::gunzip(data) else { return fail(EINVAL, null_mut()) };
    let p = unsafe { crate::malloc::malloc(v.len().max(1)) };
    if !p.is_null() {
        unsafe {
            core::ptr::copy_nonoverlapping(v.as_ptr(), p as *mut u8, v.len());
            *out_len = v.len();
        }
    }
    p
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn larp_png_write(
    path: *const c_char,
    pixels: *const u32,
    w: c_int,
    h: c_int,
    stride: c_int,
) -> c_int {
    let Ok(path) = (unsafe { cstr(path) }) else { return fail(EINVAL, -1) };
    if w <= 0 || h <= 0 || stride < w {
        return fail(EINVAL, -1);
    }
    let mut px = Vec::with_capacity(w as usize * h as usize);
    for y in 0..h as usize {
        let row = unsafe { core::slice::from_raw_parts(pixels.add(y * stride as usize), w as usize) };
        px.extend(row.iter().map(|p| p | 0xFF00_0000));
    }
    let img = gui::image::Image { w, h, px };
    match larp::fs::write(path, &gui::image::encode_png(&img)) {
        Ok(_) => 0,
        Err(e) => fail(e.0, -1),
    }
}
