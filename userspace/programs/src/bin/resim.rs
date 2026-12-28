//! Resim görüntüleyici: PNG, JPEG, WebP, GIF, BMP ve PPM dosyalarını gösterir.
//!
//! Yakınlaştırma (tekerlek, +/-), sığdırma ve gerçek boyut, sürükleyerek
//! kaydırma, döndürme, aynı klasördeki önceki/sonraki resim (←/→) ve resmi
//! masaüstü duvar kâğıdı yapma. Hareketli GIF ve WebP oynar. Dosya pencereye sürüklenip bırakılabilir.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::{Canvas, Font, Rect};
use gui::icons::Icon;
use gui::image::{self, Animation, Image};
use gui::theme::*;
use gui::widgets::{Button, DialogEvent, FileDialog, FileMode};

const BAR_H: i32 = 46;
const STATUS_H: i32 = 26;
const EXTS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "ppm", "pgm"];

struct Viewer {
    path: Option<String>,
    img: Option<Image>,
    /// Hareketli resmin kareleri, gösterilen ve onun bitiş anı (ms)
    movie: Option<(Animation, usize, u64)>,
    /// Küçültülmüş görüntü önbelleği (yakınlaştırma < 1)
    cache: Option<(i32, i32, Image)>,
    error: String,
    /// `None`: pencereye sığdır
    zoom: Option<f32>,
    pan: (i32, i32),
    drag: Option<(i32, i32, i32, i32)>,
    b_open: Button,
    b_prev: Button,
    b_next: Button,
    b_out: Button,
    b_in: Button,
    b_fit: Button,
    b_one: Button,
    b_rot: Button,
    b_wall: Button,
    dialog: Option<FileDialog>,
    w: i32,
    h: i32,
    dirty: bool,
    status: String,
}

impl Viewer {
    fn new(path: Option<&str>) -> Viewer {
        let mut v = Viewer {
            path: None,
            img: None,
            movie: None,
            cache: None,
            error: String::new(),
            zoom: None,
            pan: (0, 0),
            drag: None,
            b_open: Button::new(dil!("Aç", "Open")).with_icon(Icon::Folder),
            b_prev: Button::new("‹"),
            b_next: Button::new("›"),
            b_out: Button::new("−"),
            b_in: Button::new("+"),
            b_fit: Button::new(dil!("Sığdır", "Fit")),
            b_one: Button::new("1:1"),
            b_rot: Button::new(dil!("Döndür", "Rotate")),
            b_wall: Button::new(dil!("Duvar kâğıdı yap", "Set as wallpaper")),
            dialog: None,
            w: 0,
            h: 0,
            dirty: true,
            status: String::new(),
        };
        if let Some(p) = path {
            v.load(p);
        }
        v
    }

    fn load(&mut self, p: &str) {
        self.path = Some(p.to_string());
        self.cache = None;
        self.zoom = None;
        self.pan = (0, 0);
        self.status.clear();
        self.movie = None;
        let data = larp::fs::read(p).map_err(|e| e.describe().to_string());
        match data.and_then(|d| image::frames(&d).map_err(String::from)) {
            Ok(a) => {
                self.img = a.frames.first().map(|f| f.0.clone());
                if a.frames.len() > 1 {
                    let end = larp::time::uptime_ms() + a.frames[0].1 as u64;
                    self.movie = Some((a, 0, end));
                }
                self.error.clear();
            }
            Err(e) => {
                self.img = None;
                self.error = e;
            }
        }
        self.dirty = true;
    }

    fn view(&self) -> Rect {
        Rect::new(0, BAR_H, self.w, self.h - BAR_H - STATUS_H)
    }

    /// Geçerli ölçek
    fn scale(&self) -> f32 {
        let Some(img) = &self.img else { return 1.0 };
        match self.zoom {
            Some(z) => z,
            None => {
                let v = self.view();
                let s = ((v.w - 24) as f32 / img.w as f32).min((v.h - 24) as f32 / img.h as f32);
                s.min(1.0).max(0.01)
            }
        }
    }

    fn set_zoom(&mut self, z: f32) {
        self.zoom = Some(z.clamp(0.05, 16.0));
        self.cache = None;
        self.dirty = true;
    }

    /// Aynı klasördeki resim dosyaları (sıralı)
    fn siblings(&self) -> Vec<String> {
        let Some(p) = &self.path else { return Vec::new() };
        let dir = match p.rfind('/') {
            Some(0) => "/".to_string(),
            Some(i) => p[..i].to_string(),
            None => ".".to_string(),
        };
        let mut v: Vec<String> = larp::fs::read_dir(&dir)
            .map(|es| {
                es.into_iter()
                    .filter(|e| {
                        let l = e.name.to_lowercase();
                        EXTS.iter().any(|x| l.ends_with(&format!(".{x}")))
                    })
                    .map(|e| larp::fs::join(&dir, &e.name))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|a| a.to_lowercase());
        v
    }

    fn step(&mut self, d: i32) {
        let list = self.siblings();
        if list.is_empty() {
            return;
        }
        let cur = self.path.as_ref().and_then(|p| list.iter().position(|x| x == p)).unwrap_or(0) as i32;
        let n = list.len() as i32;
        let next = ((cur + d) % n + n) % n;
        let p = list[next as usize].clone();
        self.load(&p);
    }

    fn rotate(&mut self) {
        let Some(img) = &self.img else { return };
        self.img = Some(turned(img));
        if let Some((a, ..)) = &mut self.movie {
            a.frames.iter_mut().for_each(|f| f.0 = turned(&f.0));
        }
        self.cache = None;
        self.dirty = true;
    }

    fn layout(&mut self) {
        let y = 7;
        let h = 32;
        let mut x = 10;
        let mut place = |b: &mut Button, w: i32| {
            b.rect = Rect::new(x, y, w, h);
            x += w + 6;
        };
        place(&mut self.b_open, 72);
        place(&mut self.b_prev, 34);
        place(&mut self.b_next, 34);
        x += 10;
        let place2 = |b: &mut Button, w: i32, x: &mut i32| {
            b.rect = Rect::new(*x, y, w, h);
            *x += w + 6;
        };
        place2(&mut self.b_out, 34, &mut x);
        x += 58; // yakınlaştırma yüzdesi
        place2(&mut self.b_in, 34, &mut x);
        place2(&mut self.b_fit, 70, &mut x);
        place2(&mut self.b_one, 48, &mut x);
        place2(&mut self.b_rot, 76, &mut x);
        let ww = self.b_wall.pref_w();
        self.b_wall.rect = Rect::new((self.w - ww - 10).max(x + 10), y, ww, h);
    }

    fn buttons(&mut self) -> [&mut Button; 9] {
        [
            &mut self.b_open,
            &mut self.b_prev,
            &mut self.b_next,
            &mut self.b_out,
            &mut self.b_in,
            &mut self.b_fit,
            &mut self.b_one,
            &mut self.b_rot,
            &mut self.b_wall,
        ]
    }

    fn draw_image(&mut self, c: &mut Canvas) {
        let v = self.view();
        let s = self.scale();
        let Some(img) = &self.img else { return };
        let dw = ((img.w as f32 * s) as i32).max(1);
        let dh = ((img.h as f32 * s) as i32).max(1);
        // Ortala; büyükse kaydırma sınırları
        let maxpx = ((dw - v.w) / 2).max(0);
        let maxpy = ((dh - v.h) / 2).max(0);
        self.pan.0 = self.pan.0.clamp(-maxpx, maxpx);
        self.pan.1 = self.pan.1.clamp(-maxpy, maxpy);
        let x0 = v.x + (v.w - dw) / 2 + self.pan.0;
        let y0 = v.y + (v.h - dh) / 2 + self.pan.1;
        let dst = Rect::new(x0, y0, dw, dh).intersect(&v);
        if dst.is_empty() {
            return;
        }
        // Saydam alanlar için dama deseni
        if img.has_alpha() {
            for yy in (dst.y..dst.bottom()).step_by(8) {
                for xx in (dst.x..dst.right()).step_by(8) {
                    let dark = ((xx - x0) / 8 + (yy - y0) / 8) % 2 == 0;
                    c.fill(Rect::new(xx, yy, 8, 8).intersect(&dst), if dark { HOVER } else { BORDER_ACTIVE });
                }
            }
        }
        if s < 1.0 {
            // Küçültme: alan ortalamalı önbellek
            if self.cache.as_ref().is_none_or(|(w, h, _)| *w != dw || *h != dh) {
                self.cache = Some((dw, dh, img.scaled(dw, dh)));
            }
            let (_, _, sc) = self.cache.as_ref().unwrap();
            let old = c.clip;
            c.set_clip(dst.intersect(&old));
            c.image(sc, x0, y0);
            c.clip = old;
        } else {
            // Büyütme: görünen pikseller için en yakın komşu
            let inv = 1.0 / s;
            let opaque = !img.has_alpha();
            for py in dst.y..dst.bottom() {
                let sy = (((py - y0) as f32 + 0.5) * inv) as i32;
                let sy = sy.clamp(0, img.h - 1);
                let row = (sy * img.w) as usize;
                let di = (py * c.w) as usize;
                for px in dst.x..dst.right() {
                    let sx = ((((px - x0) as f32 + 0.5) * inv) as i32).clamp(0, img.w - 1);
                    let p = img.px[row + sx as usize];
                    if opaque || p >> 24 == 255 {
                        c.px[di + px as usize] = p & 0xFFFFFF;
                    } else if p >> 24 != 0 {
                        let d = &mut c.px[di + px as usize];
                        *d = gui::gfx::mix(*d, p & 0xFFFFFF, p >> 24);
                    }
                }
            }
        }
    }
}

/// 90° saat yönünde döndürülmüş resim
fn turned(img: &Image) -> Image {
    let (w, h) = (img.w, img.h);
    let mut out = Image::new(h, w, 0);
    for y in 0..h {
        for x in 0..w {
            out.px[(x * h + (h - 1 - y)) as usize] = img.px[(y * w + x) as usize];
        }
    }
    out
}

impl App for Viewer {
    fn title(&self) -> String {
        match &self.path {
            Some(p) => dil!(format!("{} — Resim Görüntüleyici" => "{} — Image Viewer", larp::fs::file_name(p))),
            None => dil!("Resim Görüntüleyici", "Image Viewer").to_string(),
        }
    }

    fn icon(&self) -> Icon {
        Icon::Image
    }

    fn initial_size(&self) -> (i32, i32) {
        (820, 600)
    }

    fn min_size(&self) -> (i32, i32) {
        (560, 300)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.layout();
        self.cache = None;
        self.dirty = true;
    }

    fn frame_interval(&self) -> Option<u64> {
        let (_, _, end) = self.movie.as_ref()?;
        Some(end.saturating_sub(larp::time::uptime_ms()).clamp(10, 1000))
    }

    fn frame(&mut self, _ctx: &mut Ctx) {
        let now = larp::time::uptime_ms();
        let Some((a, i, end)) = self.movie.as_mut().filter(|m| now >= m.2) else { return };
        *i = (*i + 1) % a.frames.len();
        // Geride kalındıysa kareler atlanmaz, saat kaydırılır
        *end = now + a.frames[*i].1 as u64;
        self.img = Some(a.frames[*i].0.clone());
        self.cache = None;
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        c.fill(c.bounds(), INSET);
        // Araç çubuğu
        c.fill(Rect::new(0, 0, self.w, BAR_H), SURFACE);
        c.hline(0, BAR_H - 1, self.w, BORDER);
        let has = self.img.is_some();
        for b in [&mut self.b_prev, &mut self.b_next, &mut self.b_out, &mut self.b_in, &mut self.b_fit, &mut self.b_one, &mut self.b_rot, &mut self.b_wall] {
            b.enabled = has;
        }
        self.b_fit.active = self.zoom.is_none() && has;
        for b in self.buttons() {
            b.paint(c);
        }
        let zt = dil!(format!("%{}" => "{}%", (self.scale() * 100.0 + 0.5) as i32));
        let zr = Rect::new(self.b_out.rect.right(), self.b_out.rect.y, self.b_in.rect.x - self.b_out.rect.right(), 32);
        c.text_center(zr, &zt, if has { TEXT } else { MUTED }, Font::Small);
        // Resim
        let v = self.view();
        if self.img.is_some() {
            self.draw_image(c);
        } else {
            let msg = if !self.error.is_empty() {
                dil!(format!("Açılamadı: {}" => "Could not open: {}", self.error))
            } else {
                dil!("Bir resim açın ya da buraya sürükleyip bırakın", "Open an image or drop one here").to_string()
            };
            icons_center(c, v, &msg, !self.error.is_empty());
        }
        // Durum çubuğu
        let sy = self.h - STATUS_H;
        c.fill(Rect::new(0, sy, self.w, STATUS_H), INSET);
        c.hline(0, sy, self.w, BORDER);
        let fh = Font::Small.height();
        let left = if !self.status.is_empty() {
            self.status.clone()
        } else if let (Some(p), Some(img)) = (&self.path, &self.img) {
            let size = larp::fs::metadata(p).map(|m| gui::app::human(m.size)).unwrap_or_default();
            let list = self.siblings();
            let pos = list.iter().position(|x| x == p).map(|i| format!("   ·   {}/{}", i + 1, list.len())).unwrap_or_default();
            dil!(format!("{}   ·   {} × {} piksel   ·   {}{}" => "{}   ·   {} × {} pixels   ·   {}{}", larp::fs::file_name(p), img.w, img.h, size, pos))
        } else {
            String::new()
        };
        c.text_fit(10, sy + (STATUS_H - fh) / 2, &left, TEXT_DIM, Font::Small, self.w - 20);
        if let Some(d) = &mut self.dialog {
            d.paint(c, Rect::new(0, 0, self.w, self.h));
        }
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        self.dirty = true;
        if let Some(d) = &mut self.dialog {
            match d.key(ev, ctx) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    self.load(&p);
                }
                DialogEvent::Cancel => self.dialog = None,
                _ => {}
            }
            return;
        }
        if ev.ctrl_letter() == Some('o') {
            self.open_dialog();
            return;
        }
        match ev.code {
            key::LEFT | key::PAGE_UP => self.step(-1),
            key::RIGHT | key::PAGE_DOWN | key::SPACE => self.step(1),
            key::HOME => {
                let l = self.siblings();
                if let Some(p) = l.first() {
                    let p = p.clone();
                    self.load(&p);
                }
            }
            key::END => {
                let l = self.siblings();
                if let Some(p) = l.last() {
                    let p = p.clone();
                    self.load(&p);
                }
            }
            _ => match ev.ch {
                Some('+') | Some('=') => {
                    let z = self.scale() * 1.25;
                    self.set_zoom(z);
                }
                Some('-') => {
                    let z = self.scale() / 1.25;
                    self.set_zoom(z);
                }
                Some('0') => {
                    self.zoom = None;
                    self.cache = None;
                }
                Some('1') => self.set_zoom(1.0),
                Some('r') | Some('R') => self.rotate(),
                _ => {}
            },
        }
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if let Some(d) = &mut self.dialog {
            match d.mouse(ev) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    self.load(&p);
                }
                DialogEvent::Cancel => self.dialog = None,
                DialogEvent::Redraw => {}
                DialogEvent::None => return,
            }
            self.dirty = true;
            return;
        }
        let mut clicked = None;
        for (i, b) in self.buttons().into_iter().enumerate() {
            if b.mouse(ev) {
                clicked = Some(i);
            }
        }
        if ev.kind != MouseKind::Move || ev.y < BAR_H + 2 {
            self.dirty = true;
        }
        match clicked {
            Some(0) => self.open_dialog(),
            Some(1) => self.step(-1),
            Some(2) => self.step(1),
            Some(3) => {
                let z = self.scale() / 1.25;
                self.set_zoom(z);
            }
            Some(4) => {
                let z = self.scale() * 1.25;
                self.set_zoom(z);
            }
            Some(5) => {
                self.zoom = None;
                self.cache = None;
                self.pan = (0, 0);
            }
            Some(6) => self.set_zoom(1.0),
            Some(7) => self.rotate(),
            Some(8) => {
                if let Some(p) = &self.path {
                    ctx.actions.push(Action::Setting { key: "duvar".into(), value: p.clone() });
                    self.status = dil!("Duvar kâğıdı değiştirildi", "Wallpaper changed").into();
                }
            }
            _ => {}
        }
        if clicked.is_some() {
            return;
        }
        let v = self.view();
        match ev.kind {
            MouseKind::Wheel(d) if v.contains(ev.x, ev.y) && self.img.is_some() => {
                let z = if d < 0 { self.scale() * 1.15 } else { self.scale() / 1.15 };
                self.set_zoom(z);
            }
            MouseKind::Down if ev.button & 1 != 0 && v.contains(ev.x, ev.y) => {
                if ev.double {
                    if self.zoom.is_none() {
                        self.set_zoom(1.0);
                    } else {
                        self.zoom = None;
                        self.cache = None;
                        self.pan = (0, 0);
                    }
                    self.dirty = true;
                } else {
                    self.drag = Some((ev.x, ev.y, self.pan.0, self.pan.1));
                }
            }
            MouseKind::Move => {
                if let Some((x0, y0, px, py)) = self.drag {
                    self.pan = (px + ev.x - x0, py + ev.y - y0);
                    self.dirty = true;
                }
            }
            MouseKind::Up => self.drag = None,
            _ => {}
        }
    }

    fn dropped(&mut self, _x: i32, _y: i32, kind: &str, data: &str, _ctx: &mut Ctx) {
        if kind == "dosya"
            && let Some(p) = data.lines().next()
        {
            self.load(p);
        }
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        if let Some(d) = &mut self.dialog {
            d.paste(text);
            self.dirty = true;
        }
    }
}

impl Viewer {
    fn open_dialog(&mut self) {
        let dir = self
            .path
            .as_ref()
            .and_then(|p| p.rfind('/').map(|i| if i == 0 { "/".to_string() } else { p[..i].to_string() }))
            .unwrap_or_else(|| "/home/larp/Resimler".to_string());
        self.dialog = Some(FileDialog::new(FileMode::Open, &dir, &EXTS));
        self.dirty = true;
    }
}

fn icons_center(c: &mut Canvas, v: Rect, msg: &str, err: bool) {
    let cx = v.x + v.w / 2;
    let cy = v.y + v.h / 2;
    gui::icons::draw(c, Icon::Image, cx - 32, cy - 60, 64);
    let w = Font::Regular.width(msg).min(v.w - 20);
    c.text_fit(cx - w / 2, cy + 16, msg, if err { RED } else { TEXT_DIM }, Font::Regular, v.w - 20);
}

larp::main!(main);

/// Masaüstü olmadan: `-i` biçim ve boyut yazar, `-o` PNG'ye dönüştürür.
fn convert(a: &larp::cli::Args) -> i32 {
    use larp::cli;
    let mut status = 0;
    for f in &a.free {
        let data = larp::fs::read(f).unwrap_or_else(|e| cli::fail(larp::format!("{f}: {}", e.describe())));
        let mut img = match image::decode(&data) {
            Ok(i) => i,
            Err(e) => {
                larp::eprintln!("resim: {f}: {e}");
                status = 1;
                continue;
            }
        };
        let Some(out) = a.value('o') else {
            larp::println!("{f}: {} {}x{}", image::kind(&data), img.w, img.h);
            continue;
        };
        if let Some(b) = a.value('b') {
            let (w, h) = b
                .split_once('x')
                .and_then(|(w, h)| Some((w.parse::<i32>().ok()?, h.parse::<i32>().ok()?)))
                .filter(|&(w, h)| w > 0 && h > 0)
                .unwrap_or_else(|| cli::fail(dil!("-b GENxYÜK bekleniyordu (ör. 640x480)", "-b expects WIDTHxHEIGHT (e.g. 640x480)")));
            if img.w > w || img.h > h {
                let (fw, fh) = img.fit(w, h);
                img = img.scaled(fw, fh);
            }
        }
        if let Err(e) = larp::fs::write(out, &image::encode_png(&img)) {
            cli::fail(larp::format!("{out}: {}", e.describe()));
        }
    }
    status
}

fn main() -> i32 {
    let a = larp::cli::parse("ob");
    let cli_mode = a.has('i') || a.value('o').is_some();
    if a.help_requested() || (cli_mode && a.free.is_empty()) || (a.value('o').is_some() && a.free.len() != 1) {
        larp::cli::usage(dil!("resim [DOSYA] | resim -i DOSYA... | resim -o ÇIKTI.png [-b GENxYÜK] GİRDİ\n  Resmi masaüstünde açar; -i bilgi yazar, -o PNG'ye dönüştürür, -b oranı koruyarak küçültür.", "resim [FILE] | resim -i FILE... | resim -o OUTPUT.png [-b WIDTHxHEIGHT] INPUT\n  Opens the image on the desktop; -i prints information, -o converts to PNG, -b shrinks it keeping the aspect ratio."));
        return if a.help_requested() { 0 } else { 2 };
    }
    if cli_mode {
        return convert(&a);
    }
    let path = a.free.first().copied();
    gui::client::run(Viewer::new(path))
}
