//! İstemci döngüsü: bir [`App`]'i masaüstünde kendi penceresinde, ayrı bir
//! süreç olarak çalıştırır.
//!
//! ```ignore
//! larp::main!(main);
//! fn main() -> i32 {
//!     gui::client::run(Hesap::new())
//! }
//! ```
//! Uygulama kendi tuvaline (süreç belleğinde) çizer; değişen bölge paylaşılan
//! pencere tamponuna kopyalanıp masaüstüne bildirilir.

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::abi::{POLL_HUP, POLL_IN, PollFd};
use larp::local::Stream;
use larp::abi::prot;
use larp::mem::{Mapping, map_file, memfd};

use crate::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind};
use crate::gfx::{Canvas, Rect};
use crate::proto::{self, Decoder, Msg};
use crate::theme::WIN_BG;

/// Masaüstüne bağlı bir pencere.
struct Conn {
    s: Stream,
    dec: Decoder,
    /// Paylaşılan tampon ve boyutu
    buf: Option<(larp::fs::File, Mapping, i32, i32)>,
}

impl Conn {
    fn send(&self, m: &Msg) -> bool {
        self.s.write_all(&m.encode()).is_ok()
    }

    /// Sunucudan veri okur; bağlantı kapandıysa `false`.
    fn fill(&mut self) -> bool {
        let mut tmp = [0u8; 8192];
        match self.s.read(&mut tmp) {
            Ok(0) | Err(_) => false,
            Ok(n) => {
                self.dec.push(&tmp[..n]);
                !self.dec.broken
            }
        }
    }

    /// `w × h` boyutunda yeni paylaşılan tampon açar ve sunucuya bağlar.
    fn attach(&mut self, w: i32, h: i32) -> bool {
        let len = (w.max(1) as usize) * (h.max(1) as usize) * 4;
        let Ok(f) = memfd("pencere") else { return false };
        if f.set_len(len as u64).is_err() {
            return false;
        }
        let Ok(m) = map_file(&f, 0, len, prot::READ | prot::WRITE, true) else { return false };
        if self.s.send_fd(&f).is_err() || !self.send(&Msg::Attach { w, h }) {
            return false;
        }
        self.buf = Some((f, m, w, h));
        true
    }

    /// Tuvalin `r` bölgesini paylaşılan tampona kopyalar ve bildirir.
    fn present(&mut self, c: &Canvas, r: Rect) {
        let Some((_, m, bw, bh)) = &mut self.buf else { return };
        let r = r.intersect(&Rect::new(0, 0, (*bw).min(c.w), (*bh).min(c.h)));
        if r.is_empty() {
            return;
        }
        let dst = m.as_mut_slice();
        let bw = *bw as usize;
        for y in r.y..r.bottom() {
            let s = (y * c.w + r.x) as usize;
            let d = (y as usize * bw + r.x as usize) * 4;
            for (i, &p) in c.px[s..s + r.w as usize].iter().enumerate() {
                dst[d + i * 4..d + i * 4 + 4].copy_from_slice(&p.to_le_bytes());
            }
        }
        self.send(&Msg::Damage { x: r.x, y: r.y, w: r.w, h: r.h });
    }
}

fn mouse_ev(x: i32, y: i32, kind: u8, button: u8, double: bool, wheel: i32) -> Option<MouseEv> {
    let kind = match kind {
        proto::mouse::DOWN => MouseKind::Down,
        proto::mouse::UP => MouseKind::Up,
        proto::mouse::MOVE => MouseKind::Move,
        proto::mouse::WHEEL => MouseKind::Wheel(wheel),
        _ => return None,
    };
    Some(MouseEv { x, y, kind, button, double })
}

/// Uygulamayı masaüstü penceresinde çalıştırır; pencere kapanınca döner
/// (çıkış kodu).
pub fn run<A: App>(mut app: A) -> i32 {
    let s = match Stream::connect(proto::SOCKET) {
        Ok(s) => s,
        Err(e) => {
            dil!(larp::eprintln!("masaüstüne bağlanılamadı: {} (masa çalışıyor mu?)" => "could not connect to the desktop: {} (is masa running?)", e.describe()));
            return 1;
        }
    };
    let mut conn = Conn { s, dec: Decoder::new(), buf: None };
    let (iw, ih) = app.initial_size();
    let (mw, mh) = app.min_size();
    let mut title = app.title();
    conn.send(&Msg::Create {
        version: proto::VERSION,
        w: iw,
        h: ih,
        min_w: mw,
        min_h: mh,
        icon: app.icon().to_u8(),
        flags: 0,
        title: title.clone(),
    });

    let mut canvas = Canvas::new(1, 1, WIN_BG);
    let mut configured = false;
    let mut focused = false;
    let mut full = true;
    let mut last_tick = larp::time::uptime_ms();
    let mut last_frame = last_tick;
    loop {
        // Sunucudan gelenler
        let mut ctx = Ctx::default();
        while let Some(m) = conn.dec.next() {
            match m {
                Msg::Configure { w, h } => {
                    let (w, h) = (w.max(1), h.max(1));
                    canvas.resize(w, h, WIN_BG);
                    app.resize(w, h);
                    if !conn.attach(w, h) {
                        return 1;
                    }
                    configured = true;
                    full = true;
                }
                Msg::Key { code, ch, mods, pressed } => {
                    let ev = KeyEv { code, ch: char::from_u32(ch).filter(|&c| c != '\0'), mods, pressed };
                    app.key(&ev, &mut ctx);
                }
                Msg::Mouse { x, y, kind, button, double, wheel } => {
                    if let Some(ev) = mouse_ev(x, y, kind, button, double, wheel) {
                        app.mouse(&ev, &mut ctx);
                    }
                }
                Msg::Welcome { screen_w, screen_h } => app.screen(screen_w, screen_h),
                Msg::Focus(on) => {
                    focused = on;
                    app.focus_changed(on);
                }
                Msg::CloseRequest => app.close_requested(&mut ctx),
                Msg::Clip(text) => app.paste(&text, &mut ctx),
                Msg::Settings(text) => {
                    let list: Vec<(String, String)> = text
                        .lines()
                        .filter_map(|l| l.split_once('=').map(|(k, v)| (String::from(k.trim()), String::from(v.trim()))))
                        .collect();
                    app.settings(&list, &mut ctx);
                }
                Msg::Captured(p) => app.captured(if p.is_empty() { None } else { Some(&p) }, &mut ctx),
                Msg::Drop { x, y, kind, data } => app.dropped(x, y, &kind, &data, &mut ctx),
                Msg::MouseRel { dx, dy } => app.mouse_rel(dx, dy),
                _ => {}
            }
        }
        if conn.dec.broken {
            return 1;
        }

        // Uygulamanın kendi tanımlayıcısı ve saniyelik tik
        let now = larp::time::uptime_ms();
        if now - last_tick >= 1000 {
            last_tick = now;
            app.tick(&mut ctx);
        }
        if let Some(iv) = app.frame_interval()
            && now - last_frame >= iv
        {
            last_frame = now;
            app.frame(&mut ctx);
        }

        // İstekler
        if !dispatch(&conn, &mut ctx) {
            return 0;
        }

        // Çizim
        if configured {
            let t = app.title();
            if t != title {
                title = t;
                conn.send(&Msg::Title(title.clone()));
            }
            canvas.reset_clip();
            let f = core::mem::take(&mut full);
            if let Some(r) = app.paint(&mut canvas, focused, f) {
                let r = if f { canvas.bounds() } else { r };
                conn.present(&canvas, r);
            } else if f {
                conn.present(&canvas, canvas.bounds());
            }
        }

        // Bekle
        let mut fds: Vec<PollFd> = alloc::vec![PollFd { fd: conn.s.fd() as i32, events: POLL_IN, revents: 0 }];
        if let Some(fd) = app.poll_fd() {
            fds.push(PollFd { fd: fd as i32, events: POLL_IN, revents: 0 });
        }
        let now = larp::time::uptime_ms();
        let mut timeout = 1000u64.saturating_sub(now - last_tick).max(1);
        if let Some(iv) = app.frame_interval() {
            timeout = timeout.min(iv.saturating_sub(now - last_frame).max(1));
        }
        larp::io::poll(&mut fds, Some(timeout));
        if fds[0].revents & (POLL_IN | POLL_HUP) != 0 && !conn.fill() {
            // Masaüstü pencereyi kapattı ya da kapandı.
            return 0;
        }
        if fds.len() > 1 && fds[1].revents & (POLL_IN | POLL_HUP) != 0 {
            let mut ctx = Ctx::default();
            app.readable(&mut ctx);
            if !dispatch(&conn, &mut ctx) {
                return 0;
            }
        }
    }
}

/// Uygulamanın isteklerini sunucuya iletir; pencere kapanacaksa `false`.
fn dispatch(conn: &Conn, ctx: &mut Ctx) -> bool {
    for a in core::mem::take(&mut ctx.actions) {
        let m = match a {
            Action::Close => {
                conn.send(&Msg::Close);
                return false;
            }
            Action::Open(k) => Msg::Open(String::from(k.program())),
            Action::Run { cmd, title, hold } => Msg::Run { hold, title, cmd },
            Action::CopyText(t) => Msg::ClipSet(t),
            Action::Notify { title, body } => Msg::Notify { title, body },
            Action::RequestPaste => Msg::ClipGet,
            Action::Setting { key, value } => Msg::Setting { key, value },
            Action::GetSettings => Msg::GetSettings,
            Action::Capture { mode, delay } => Msg::Capture { mode, delay },
            Action::Launch { program, arg } => Msg::Launch { program, arg },
            Action::DragStart { kind, data, label } => Msg::DragStart { kind, data, label },
            Action::Fullscreen(on) => Msg::Fullscreen(on),
            Action::GrabMouse(on) => Msg::GrabMouse(on),
        };
        conn.send(&m);
    }
    true
}
