//! Uzak pencere: ayrı bir süreçte çalışan uygulamanın masaüstündeki temsili.
//!
//! Bağlantıdan gelen iletileri işler (tampon bağlama, hasar, başlık, istekler)
//! ve masaüstünün pencere olaylarını protokol iletilerine çevirir. Masaüstü
//! onu diğer pencereler gibi bir [`App`] olarak sürer.

use alloc::string::String;

use gui::app::{Action, App, AppKind, Ctx, KeyEv, MouseEv, MouseKind};
use gui::gfx::{Canvas, Rect};
use gui::icons::Icon;
use gui::proto::{self, Decoder, Msg};
use gui::theme::WIN_BG;
use larp::abi::prot;
use larp::local::Stream;
use larp::mem::{Mapping, map_file};

/// Kabul edilmiş ama henüz pencere istememiş bağlantı.
pub struct Pending {
    pub s: Stream,
    pub dec: Decoder,
    pub since: u64,
}

impl Pending {
    pub fn new(s: Stream, now: u64) -> Pending {
        Pending { s, dec: Decoder::new(), since: now }
    }

    /// Gelen veriyi okur; `Create` geldiyse uzak pencereyi kurar. `Err`:
    /// bağlantı bırakılmalı.
    pub fn readable(&mut self) -> Result<Option<Msg>, ()> {
        let mut tmp = [0u8; 4096];
        match self.s.read(&mut tmp) {
            Ok(0) | Err(_) => return Err(()),
            Ok(n) => self.dec.push(&tmp[..n]),
        }
        if self.dec.broken {
            return Err(());
        }
        Ok(self.dec.next())
    }
}

pub struct Remote {
    s: Stream,
    dec: Decoder,
    pid: u64,
    title: String,
    icon: Icon,
    size: (i32, i32),
    min: (i32, i32),
    /// Paylaşılan tampon ve boyutu
    buf: Option<(Mapping, i32, i32)>,
    /// Bir sonraki çizimde kopyalanacak bölge
    damage: Rect,
    /// İstemci her kare için onay istiyor (`flags::FRAME_ACK`)
    ack: bool,
    /// Onaylanmamış bir kare çizildi
    painted: bool,
}

impl Remote {
    /// `Create` iletisinden pencere kurar ve karşılama gönderir.
    pub fn new(p: Pending, create: Msg, screen: (i32, i32)) -> Option<Remote> {
        let Msg::Create { w, h, min_w, min_h, icon, title, flags, .. } = create else { return None };
        let pid = p.s.peer_pid();
        let r = Remote {
            s: p.s,
            dec: p.dec,
            pid,
            title,
            icon: Icon::from_u8(icon),
            size: (w.clamp(16, 4096), h.clamp(16, 4096)),
            min: (min_w.clamp(16, 1024), min_h.clamp(16, 1024)),
            buf: None,
            damage: Rect::default(),
            ack: flags & proto::flags::FRAME_ACK != 0,
            painted: false,
        };
        r.send(&Msg::Welcome { screen_w: screen.0, screen_h: screen.1 });
        Some(r)
    }

    pub fn pid(&self) -> u64 {
        self.pid
    }

    fn send(&self, m: &Msg) {
        // İstemci okumuyorsa (tampon dolu) masaüstü beklemesin: ileti düşer.
        let mut fds = [larp::abi::PollFd { fd: self.s.fd() as i32, events: larp::abi::POLL_OUT, revents: 0 }];
        larp::io::poll(&mut fds, Some(0));
        if fds[0].revents & larp::abi::POLL_OUT != 0 {
            let _ = self.s.write_all(&m.encode());
        }
    }

    fn handle(&mut self, m: Msg, ctx: &mut Ctx) {
        match m {
            Msg::Attach { w, h } => {
                let Ok(f) = self.s.recv_fd() else { return };
                if w <= 0 || h <= 0 || w > 8192 || h > 8192 {
                    return;
                }
                let len = w as usize * h as usize * 4;
                // Dosya beklenenden küçükse eşleme hatası verir.
                if f.stat().map(|st| st.size < len as u64).unwrap_or(true) {
                    return;
                }
                if let Ok(m) = map_file(&f, 0, len, prot::READ, true) {
                    self.buf = Some((m, w, h));
                    self.damage = Rect::new(0, 0, w, h);
                }
            }
            Msg::Damage { x, y, w, h } => self.damage = self.damage.union(&Rect::new(x, y, w, h)),
            Msg::Title(t) => self.title = t,
            Msg::Close => ctx.actions.push(Action::Close),
            Msg::Run { hold, title, cmd } => ctx.actions.push(Action::Run { cmd, title, hold }),
            Msg::Open(p) => {
                if let Some(k) = AppKind::from_program(&p) {
                    ctx.actions.push(Action::Open(k));
                }
            }
            Msg::ClipSet(t) => ctx.actions.push(Action::CopyText(t)),
            Msg::ClipGet => ctx.actions.push(Action::RequestPaste),
            Msg::Notify { title, body } => ctx.actions.push(Action::Notify { title, body }),
            Msg::Setting { key, value } => ctx.actions.push(Action::Setting { key, value }),
            Msg::GetSettings => ctx.actions.push(Action::GetSettings),
            Msg::Capture { mode, delay } => ctx.actions.push(Action::Capture { mode, delay }),
            Msg::Launch { program, arg } => ctx.actions.push(Action::Launch { program, arg }),
            Msg::DragStart { kind, data, label } => ctx.actions.push(Action::DragStart { kind, data, label }),
            Msg::Fullscreen(on) => ctx.actions.push(Action::Fullscreen(on)),
            Msg::GrabMouse(on) => ctx.actions.push(Action::GrabMouse(on)),
            _ => {}
        }
    }
}

impl App for Remote {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn icon(&self) -> Icon {
        self.icon
    }

    fn initial_size(&self) -> (i32, i32) {
        self.size
    }

    fn min_size(&self) -> (i32, i32) {
        self.min
    }

    fn resize(&mut self, w: i32, h: i32) {
        if (w, h) != self.size || self.buf.is_none() {
            self.size = (w, h);
            self.send(&Msg::Configure { w, h });
        }
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if full {
            c.fill(c.bounds(), WIN_BG);
        }
        let Some((m, bw, bh)) = &self.buf else {
            return full.then(|| c.bounds());
        };
        let area = Rect::new(0, 0, (*bw).min(c.w), (*bh).min(c.h));
        let d = if full { area } else { core::mem::take(&mut self.damage).intersect(&area) };
        self.damage = Rect::default();
        self.painted |= !d.is_empty();
        if d.is_empty() {
            return full.then(|| c.bounds());
        }
        let src = m.as_slice();
        let bw = *bw as usize;
        for y in d.y..d.bottom() {
            let so = (y as usize * bw + d.x as usize) * 4;
            let row = &src[so..so + d.w as usize * 4];
            let dst = &mut c.px[(y * c.w + d.x) as usize..(y * c.w + d.right()) as usize];
            for (px, b) in dst.iter_mut().zip(row.as_chunks::<4>().0) {
                *px = u32::from_le_bytes(*b) & 0xFF_FFFF;
            }
        }
        Some(if full { c.bounds() } else { d })
    }

    fn key(&mut self, ev: &KeyEv, _ctx: &mut Ctx) {
        self.send(&Msg::Key { code: ev.code, ch: ev.ch.map_or(0, |c| c as u32), mods: ev.mods, pressed: ev.pressed });
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        let (kind, wheel) = match ev.kind {
            MouseKind::Down => (proto::mouse::DOWN, 0),
            MouseKind::Up => (proto::mouse::UP, 0),
            MouseKind::Move => (proto::mouse::MOVE, 0),
            MouseKind::Wheel(d) => (proto::mouse::WHEEL, d),
        };
        self.send(&Msg::Mouse { x: ev.x, y: ev.y, kind, button: ev.button, double: ev.double, wheel });
    }

    fn poll_fd(&self) -> Option<usize> {
        Some(self.s.fd())
    }

    fn readable(&mut self, ctx: &mut Ctx) {
        let mut tmp = [0u8; 16384];
        match self.s.read(&mut tmp) {
            Ok(0) | Err(_) => {
                // Uygulama çıktı ya da çöktü: pencere kapanır.
                ctx.actions.push(Action::Close);
                return;
            }
            Ok(n) => self.dec.push(&tmp[..n]),
        }
        while let Some(m) = self.dec.next() {
            self.handle(m, ctx);
        }
        if self.dec.broken {
            ctx.actions.push(Action::Close);
        }
    }

    fn focus_changed(&mut self, focused: bool) {
        self.send(&Msg::Focus(focused));
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        self.send(&Msg::Clip(String::from(text)));
    }

    fn close_requested(&mut self, _ctx: &mut Ctx) {
        self.send(&Msg::CloseRequest);
    }

    fn settings(&mut self, list: &[(String, String)], _ctx: &mut Ctx) {
        let mut text = String::new();
        for (k, v) in list {
            text.push_str(k);
            text.push('=');
            text.push_str(v);
            text.push('\n');
        }
        self.send(&Msg::Settings(text));
    }

    fn captured(&mut self, path: Option<&str>, _ctx: &mut Ctx) {
        self.send(&Msg::Captured(String::from(path.unwrap_or(""))));
    }

    fn mouse_rel(&mut self, dx: i32, dy: i32) {
        self.send(&Msg::MouseRel { dx, dy });
    }

    fn presented(&mut self) {
        if core::mem::take(&mut self.painted) && self.ack {
            self.send(&Msg::Frame);
        }
    }

    fn dropped(&mut self, x: i32, y: i32, kind: &str, data: &str, _ctx: &mut Ctx) {
        self.send(&Msg::Drop { x, y, kind: String::from(kind), data: String::from(data) });
    }
}
