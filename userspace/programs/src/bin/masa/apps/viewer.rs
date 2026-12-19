//! Resim görüntüleyici: PNG, JPEG ve BMP (`larp::image`). Aynı klasördeki
//! resimler arasında ←/→ ile geçilir; sığdır / gerçek boyut; resmi duvar
//! kâğıdı yapma.

use alloc::string::String;
use alloc::vec::Vec;

use larp::image::{self, Image};

use super::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, button, focus_ring, key, next_focus};
use crate::gfx::{Canvas, Font, Rect};
use crate::icons::Icon;
use crate::theme::*;

const TOOLBAR_H: i32 = 44;
const STATUS_H: i32 = 26;

pub struct Viewer {
    dir: String,
    names: Vec<String>,
    cur: usize,
    img: Option<Image>,
    error: Option<String>,
    /// Pencere boyutuna ölçeklenmiş kopya (önbellek)
    scaled: Option<(i32, i32, Canvas)>,
    /// Gerçek boyutta göster (yoksa sığdır)
    actual: bool,
    /// Gerçek boyutta kaydırma
    pan: (i32, i32),
    drag: Option<(i32, i32, i32, i32)>,
    w: i32,
    h: i32,
    dirty: bool,
    pressed: Option<usize>,
    /// 0 resim, 1-4 düğmeler
    focus: usize,
    note: Option<String>,
}

fn split(path: &str) -> (String, String) {
    match path.rfind('/') {
        Some(0) => (String::from("/"), String::from(&path[1..])),
        Some(i) => (String::from(&path[..i]), String::from(&path[i + 1..])),
        None => (String::from("."), String::from(path)),
    }
}

impl Viewer {
    /// `path`: bir resim dosyası ya da klasör (ilk resim açılır)
    pub fn new(path: &str) -> Viewer {
        let (dir, name) = if larp::fs::is_dir(path) { (String::from(path), String::new()) } else { split(path) };
        let mut names: Vec<String> = larp::fs::read_dir(&dir)
            .map(|l| l.into_iter().filter(|e| !e.is_dir() && image::is_image_name(&e.name)).map(|e| e.name).collect())
            .unwrap_or_default();
        names.sort_by_key(|n| n.to_lowercase());
        let cur = names.iter().position(|n| *n == name).unwrap_or(0);
        let mut v = Viewer {
            dir,
            names,
            cur,
            img: None,
            error: None,
            scaled: None,
            actual: false,
            pan: (0, 0),
            drag: None,
            w: 0,
            h: 0,
            dirty: true,
            pressed: None,
            focus: 0,
            note: None,
        };
        v.load();
        v
    }

    fn path(&self) -> Option<String> {
        self.names.get(self.cur).map(|n| larp::fs::join(&self.dir, n))
    }

    fn load(&mut self) {
        self.scaled = None;
        self.pan = (0, 0);
        self.note = None;
        self.img = None;
        self.error = None;
        let Some(p) = self.path() else {
            self.error = Some(alloc::format!("{} klasöründe resim yok", self.dir));
            return;
        };
        match larp::fs::read(&p) {
            Ok(data) => match image::decode(&data) {
                Ok(img) => self.img = Some(img),
                Err(e) => self.error = Some(alloc::format!("{e}")),
            },
            Err(e) => self.error = Some(alloc::format!("{p}: {}", e.describe())),
        }
        self.dirty = true;
    }

    fn step(&mut self, d: isize) {
        if self.names.is_empty() {
            return;
        }
        let n = self.names.len() as isize;
        self.cur = ((self.cur as isize + d).rem_euclid(n)) as usize;
        self.load();
    }

    fn area(&self) -> Rect {
        Rect::new(0, TOOLBAR_H, self.w, self.h - TOOLBAR_H - STATUS_H)
    }

    fn buttons(&self) -> [Rect; 4] {
        [Rect::new(8, 8, 32, 28), Rect::new(44, 8, 32, 28), Rect::new(84, 8, 96, 28), Rect::new(self.w - 168, 8, 160, 28)]
    }

    fn press(&mut self, b: usize, ctx: &mut Ctx) {
        match b {
            0 => self.step(-1),
            1 => self.step(1),
            2 => {
                self.actual = !self.actual;
                self.pan = (0, 0);
            }
            _ => {
                if let (Some(p), Some(_)) = (self.path(), &self.img) {
                    ctx.actions.push(Action::SetWallpaperImage(Some(p)));
                    self.note = Some(String::from("Duvar kâğıdı olarak ayarlandı"));
                }
            }
        }
        self.dirty = true;
    }

    /// Resmin (alfa ile WIN_BG üstüne bindirilmiş) tuval kopyası
    fn canvas_of(img: &Image) -> Canvas {
        let mut c = Canvas::new(img.width as i32, img.height as i32, WIN_BG);
        for (i, &p) in img.pixels.iter().enumerate() {
            let a = p >> 24;
            c.px[i] = if a == 255 {
                p & 0xff_ffff
            } else {
                // Saydam bölgelerde dama deseni
                let (x, y) = (i % img.width, i / img.width);
                let bg = if (x / 8 + y / 8) % 2 == 0 { 0x2a2e3a } else { 0x22252f };
                crate::gfx::mix(bg, p & 0xff_ffff, a)
            };
        }
        c
    }

    fn clamp_pan(&mut self) {
        let a = self.area();
        if let Some(img) = &self.img {
            let mx = (img.width as i32 - a.w).max(0) / 2;
            let my = (img.height as i32 - a.h).max(0) / 2;
            self.pan = (self.pan.0.clamp(-mx, mx), self.pan.1.clamp(-my, my));
        }
    }
}

impl App for Viewer {
    fn drop_file(&mut self, path: &str, _ctx: &mut Ctx) -> bool {
        if !image::is_image_name(path) {
            return false;
        }
        *self = Viewer { w: self.w, h: self.h, ..Viewer::new(path) };
        true
    }

    fn title(&self) -> String {
        match self.names.get(self.cur) {
            Some(n) => alloc::format!("{n} — Resimler"),
            None => String::from("Resimler"),
        }
    }

    fn icon(&self) -> Icon {
        Icon::Image
    }

    fn initial_size(&self) -> (i32, i32) {
        match &self.img {
            Some(i) => ((i.width as i32 + 16).clamp(480, 960), (i.height as i32 + TOOLBAR_H + STATUS_H + 16).clamp(360, 720)),
            None => (560, 400),
        }
    }

    fn min_size(&self) -> (i32, i32) {
        (400, 240)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.scaled = None;
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        let (w, h) = (self.w, self.h);
        c.fill(c.bounds(), WIN_BG);
        c.fill(Rect::new(0, 0, w, TOOLBAR_H), SURFACE);
        c.hline(0, TOOLBAR_H - 1, w, BORDER);
        let labels = ["←", "→", if self.actual { "Sığdır" } else { "1:1" }, "Duvar kâğıdı yap"];
        for (i, r) in self.buttons().iter().enumerate() {
            if focused && self.focus == i + 1 {
                focus_ring(c, *r, 8, SURFACE);
            }
            button(c, *r, labels[i], if self.pressed == Some(i) { 2 } else { 0 }, i == 3);
        }
        let a = self.area();
        if let Some(err) = &self.error {
            c.text_center(a, err, MUTED, Font::Regular);
        } else if let Some(img) = &self.img {
            if self.actual {
                let src = self.scaled.get_or_insert_with(|| (0, 0, Self::canvas_of(img)));
                let (iw, ih) = (img.width as i32, img.height as i32);
                let x = a.x + (a.w - iw) / 2 - self.pan.0;
                let y = a.y + (a.h - ih) / 2 - self.pan.1;
                let dst = Rect::new(x, y, iw, ih).intersect(&a);
                c.blit(&src.2, dst.x - x, dst.y - y, dst);
            } else {
                let (fw, fh) = img.fit((a.w - 16).max(1) as usize, (a.h - 16).max(1) as usize);
                let (fw, fh) = (fw as i32, fh as i32);
                let stale = self.scaled.as_ref().is_none_or(|s| (s.0, s.1) != (fw, fh));
                if stale {
                    let sc = if (fw, fh) == (img.width as i32, img.height as i32) { img.clone() } else { img.scaled(fw as usize, fh as usize) };
                    self.scaled = Some((fw, fh, Self::canvas_of(&sc)));
                }
                let s = self.scaled.as_ref().unwrap();
                let dst = Rect::new(a.x + (a.w - fw) / 2, a.y + (a.h - fh) / 2, fw, fh);
                c.blit(&s.2, 0, 0, dst);
            }
        }
        c.fill(Rect::new(0, h - STATUS_H, w, STATUS_H), SURFACE);
        c.hline(0, h - STATUS_H, w, BORDER);
        let status = match (&self.note, &self.img, self.names.get(self.cur)) {
            (Some(n), ..) => n.clone(),
            (None, Some(img), Some(name)) => alloc::format!(
                "{name}  ·  {}×{}  ·  {}/{}  ·  ←/→ geç, 1:1 ile sürükleyerek kaydır",
                img.width,
                img.height,
                self.cur + 1,
                self.names.len()
            ),
            _ => String::new(),
        };
        c.text_fit(10, h - STATUS_H + 5, &status, MUTED, Font::Regular, w - 20);
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        match ev.code {
            key::TAB => self.focus = next_focus(self.focus, 5, ev),
            key::ENTER | key::KP_ENTER | key::SPACE if self.focus > 0 => self.press(self.focus - 1, ctx),
            key::LEFT | key::PAGE_UP => self.step(-1),
            key::RIGHT | key::PAGE_DOWN | key::SPACE => self.step(1),
            key::HOME => {
                self.cur = 0;
                self.load();
            }
            key::END => {
                self.cur = self.names.len().saturating_sub(1);
                self.load();
            }
            _ => match ev.ch {
                Some('f' | 'F' | '1') => self.press(2, ctx),
                _ => return,
            },
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Down if ev.button == 1 => {
                if let Some(b) = self.buttons().iter().position(|r| r.contains(ev.x, ev.y)) {
                    self.pressed = Some(b);
                    self.press(b, ctx);
                } else if self.actual {
                    self.drag = Some((ev.x, ev.y, self.pan.0, self.pan.1));
                } else if ev.double {
                    self.press(2, ctx);
                }
            }
            MouseKind::Up => {
                self.drag = None;
                if self.pressed.take().is_some() {
                    self.dirty = true;
                }
            }
            MouseKind::Move => {
                if let Some((x0, y0, px, py)) = self.drag {
                    self.pan = (px - (ev.x - x0), py - (ev.y - y0));
                    self.clamp_pan();
                    self.dirty = true;
                }
            }
            MouseKind::Wheel(d) => {
                if self.actual {
                    self.pan.1 += d * 48;
                    self.clamp_pan();
                } else {
                    self.step(if d > 0 { 1 } else { -1 });
                }
                self.dirty = true;
            }
            _ => {}
        }
    }
}
