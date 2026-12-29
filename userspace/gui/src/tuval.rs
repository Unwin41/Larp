//! 2B çizim bağlamı: HTML `<canvas>`ın `CanvasRenderingContext2D`si.
//!
//! Yüzey, saydamlığı çarpılmamış bir [`Image`]'dır ve çağıranda durur; bağlam
//! dönüşümü, renkleri, kırpmayı ve yolu tutar. Şekiller SVG çizicisiyle aynı
//! tarayıcıdan geçer.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::gfx::Style;
use crate::image::Image;
pub use crate::svg::{Cap, Matrix};
use crate::svg::{Path, Poly, Pt, dist, mask, stroke};
use crate::text::{Family, Type};
use crate::ttf::{ceil, floor};

const TAU: f32 = 2.0 * core::f32::consts::PI;
/// Renk geçişinin önceden hesaplanan basamakları
const SHADES: usize = 1024;

/// Dolgu ya da çizgi rengi
#[derive(Clone)]
pub enum Ink {
    Color(u32),
    Blend(Rc<Blend>),
    Tile(Rc<Tile>),
    /// Tuvalin her pikseli için renk
    Each(Rc<dyn Fn(i32, i32) -> u32>),
}

pub enum Shape {
    /// x0 y0 x1 y1
    Linear([f32; 4]),
    /// x0 y0 r0 x1 y1 r1
    Radial([f32; 6]),
    /// açı x y
    Conic([f32; 3]),
}

pub struct Blend {
    shape: Shape,
    shades: Vec<u32>,
}

/// Yinelenen resim
pub struct Tile {
    pub img: Rc<Image>,
    pub across: bool,
    pub down: bool,
    pub m: Matrix,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Over,
    In,
    Out,
    Atop,
    BehindOver,
    BehindIn,
    BehindOut,
    BehindAtop,
    Lighter,
    Copy,
    Xor,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Dodge,
    Burn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl Mode {
    pub const NAMES: [&str; 26] = [
        "source-over",
        "source-in",
        "source-out",
        "source-atop",
        "destination-over",
        "destination-in",
        "destination-out",
        "destination-atop",
        "lighter",
        "copy",
        "xor",
        "multiply",
        "screen",
        "overlay",
        "darken",
        "lighten",
        "color-dodge",
        "color-burn",
        "hard-light",
        "soft-light",
        "difference",
        "exclusion",
        "hue",
        "saturation",
        "color",
        "luminosity",
    ];
    const ALL: [Mode; 26] = {
        use Mode::*;
        [
            Over, In, Out, Atop, BehindOver, BehindIn, BehindOut, BehindAtop, Lighter, Copy, Xor, Multiply, Screen, Overlay, Darken, Lighten, Dodge, Burn, HardLight, SoftLight,
            Difference, Exclusion, Hue, Saturation, Color, Luminosity,
        ]
    };

    pub fn named(s: &str) -> Option<usize> {
        Mode::NAMES.iter().position(|n| *n == s)
    }

    pub fn from(i: usize) -> Mode {
        Mode::ALL.get(i).copied().unwrap_or(Mode::Over)
    }

    /// Şeklin dışını da değiştirir
    fn wide(self) -> bool {
        matches!(self, Mode::In | Mode::Out | Mode::BehindIn | Mode::BehindAtop | Mode::Copy)
    }
}

#[derive(Clone)]
struct Clip {
    /// x0 y0 x1 y1
    r: [i32; 4],
    mask: Option<Rc<Vec<u8>>>,
}

#[derive(Clone)]
pub struct State {
    pub m: Matrix,
    pub fill: Ink,
    pub stroke: Ink,
    pub alpha: f32,
    pub mode: Mode,
    pub width: f32,
    pub cap: Cap,
    pub join: Cap,
    pub miter: f32,
    pub dash: Vec<f32>,
    pub shift: f32,
    pub shadow: u32,
    pub blur: f32,
    pub offset: (f32, f32),
    pub smooth: bool,
    pub px: f32,
    pub family: Family,
    /// Sayfanın yazı tipi ve kalınlığı
    pub web: u16,
    pub weight: u16,
    pub style: Style,
    /// 0 sol, 1 orta, 2 sağ
    pub align: u8,
    /// 0 taban, 1 üst, 2 asılı, 3 orta, 4 alt
    pub base: u8,
    /// Tuval boyunda ek saydamlık maskesi
    pub soft: Option<Rc<Vec<u8>>>,
    clip: Option<Clip>,
}

/// Bağlam. Yol 0 geçerli yol, yol 1 `Path2D` gibi geçici yollar içindir.
pub struct Context {
    pub st: State,
    stack: Vec<State>,
    paths: [Path; 2],
}

/// Kaplama: `a` yoksa dikdörtgenin tamamı
struct Cover {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    a: Option<Vec<u8>>,
}

/// Yazının ölçüleri: genişlik, sol, sağ, üst, alt, yazı tipi üst, alt
pub type Extent = [f32; 7];

impl Default for Context {
    fn default() -> Context {
        Context::new()
    }
}

impl Context {
    pub fn new() -> Context {
        let st = State {
            m: Matrix::ID,
            fill: Ink::Color(0xff00_0000),
            stroke: Ink::Color(0xff00_0000),
            alpha: 1.0,
            mode: Mode::Over,
            width: 1.0,
            cap: Cap::Butt,
            join: Cap::Butt,
            miter: 10.0,
            dash: Vec::new(),
            shift: 0.0,
            shadow: 0,
            blur: 0.0,
            offset: (0.0, 0.0),
            smooth: true,
            px: 10.0,
            family: Family::Sans,
            web: 0,
            weight: 400,
            style: Style::Regular,
            align: 0,
            base: 0,
            soft: None,
            clip: None,
        };
        Context { st, stack: Vec::new(), paths: Default::default() }
    }

    pub fn save(&mut self) {
        if self.stack.len() < 4096 {
            self.stack.push(self.st.clone());
        }
    }

    pub fn restore(&mut self) -> bool {
        match self.stack.pop() {
            Some(s) => {
                self.st = s;
                true
            }
            None => false,
        }
    }

    // ─────────────────────────────── Yol ───────────────────────────────

    pub fn begin(&mut self, slot: usize) {
        self.paths[slot].subs.clear();
    }

    pub fn move_to(&mut self, slot: usize, p: Pt) {
        let p = self.st.m.at(p);
        self.paths[slot].start(p);
    }

    /// Kapatılmış alt yoldan sonra yenisi aynı noktadan başlar.
    fn reach(&mut self, slot: usize, p: Pt) {
        let q = &mut self.paths[slot];
        match q.subs.last() {
            None => q.start(p),
            Some((s, true)) => {
                let s = s[0];
                q.start(s);
            }
            _ => {}
        }
    }

    pub fn line_to(&mut self, slot: usize, p: Pt) {
        let p = self.st.m.at(p);
        self.reach(slot, p);
        self.paths[slot].line(p);
    }

    pub fn close(&mut self, slot: usize) {
        self.paths[slot].close();
    }

    /// Son nokta (aygıt koordinatı)
    fn last(&self, slot: usize) -> Option<Pt> {
        self.paths[slot].subs.last().and_then(|(s, closed)| if *closed { s.first() } else { s.last() }).copied()
    }

    pub fn quad_to(&mut self, slot: usize, a: Pt, e: Pt) {
        let (a, e) = (self.st.m.at(a), self.st.m.at(e));
        self.reach(slot, a);
        let Some(c) = self.last(slot) else { return };
        let mid = |p: Pt| (p.0 + (a.0 - p.0) * 2.0 / 3.0, p.1 + (a.1 - p.1) * 2.0 / 3.0);
        self.paths[slot].cubic(c, mid(c), mid(e), e, 1.0);
    }

    pub fn cubic_to(&mut self, slot: usize, a: Pt, b: Pt, e: Pt) {
        let (a, b, e) = (self.st.m.at(a), self.st.m.at(b), self.st.m.at(e));
        self.reach(slot, a);
        let Some(c) = self.last(slot) else { return };
        self.paths[slot].cubic(c, a, b, e, 1.0);
    }

    pub fn rect(&mut self, slot: usize, x: f32, y: f32, w: f32, h: f32) {
        self.move_to(slot, (x, y));
        for p in [(x + w, y), (x + w, y + h), (x, y + h)] {
            self.line_to(slot, p);
        }
        self.close(slot);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ellipse(&mut self, slot: usize, c: Pt, rx: f32, ry: f32, turn: f32, a0: f32, a1: f32, back: bool) {
        let mut sweep = if back { a0 - a1 } else { a1 - a0 };
        if sweep >= TAU {
            sweep = TAU;
        } else if sweep < 0.0 {
            sweep -= floor(sweep / TAU) * TAU;
        }
        let sweep = if back { -sweep } else { sweep };
        let k = self.st.m.scale();
        let n = (libm::fabsf(sweep) * libm::sqrtf(rx.max(ry) * k) as f32) as usize + 2;
        let n = n.min(400);
        let (s, co) = (libm::sinf(turn), libm::cosf(turn));
        for i in 0..=n {
            let a = a0 + sweep * i as f32 / n as f32;
            let (x, y) = (rx * libm::cosf(a), ry * libm::sinf(a));
            self.line_to(slot, (c.0 + co * x - s * y, c.1 + s * x + co * y));
        }
    }

    pub fn arc_to(&mut self, slot: usize, p1: Pt, p2: Pt, r: f32) {
        let p0 = self.last(slot).zip(self.st.m.inverse()).map(|(p, m)| m.at(p));
        let Some(p0) = p0 else { return self.move_to(slot, p1) };
        let unit = |a: Pt, b: Pt| {
            let l = dist(a, b).max(1e-9);
            ((b.0 - a.0) / l, (b.1 - a.1) / l)
        };
        let (u, v) = (unit(p1, p0), unit(p1, p2));
        let cross = u.0 * v.1 - u.1 * v.0;
        if dist(p0, p1) < 1e-6 || dist(p1, p2) < 1e-6 || r <= 0.0 || libm::fabsf(cross) < 1e-6 {
            return self.line_to(slot, p1);
        }
        let half = libm::acosf((u.0 * v.0 + u.1 * v.1).clamp(-1.0, 1.0)) / 2.0;
        let d = r / libm::tanf(half);
        let (a, b) = ((p1.0 + u.0 * d, p1.1 + u.1 * d), (p1.0 + v.0 * d, p1.1 + v.1 * d));
        let h = r / libm::sinf(half);
        let m = unit((0.0, 0.0), (u.0 + v.0, u.1 + v.1));
        let c = (p1.0 + m.0 * h, p1.1 + m.1 * h);
        let at = |p: Pt| libm::atan2f(p.1 - c.1, p.0 - c.0);
        self.ellipse(slot, c, r, r, 0.0, at(a), at(b), cross > 0.0);
    }

    /// Köşe yarıçapları: sol üst, sağ üst, sağ alt, sol alt (yatay, dikey)
    pub fn round_rect(&mut self, slot: usize, x: f32, y: f32, w: f32, h: f32, r: [Pt; 4]) {
        let (x, w, sx) = if w < 0.0 { (x + w, -w, true) } else { (x, w, false) };
        let (y, h, sy) = if h < 0.0 { (y + h, -h, true) } else { (y, h, false) };
        let mut r = r;
        if sx {
            r = [r[1], r[0], r[3], r[2]];
        }
        if sy {
            r = [r[3], r[2], r[1], r[0]];
        }
        let fit = |room: f32, need: f32| if need > room { room / need } else { 1.0 };
        let k = fit(w, r[0].0 + r[1].0).min(fit(w, r[2].0 + r[3].0)).min(fit(h, r[0].1 + r[3].1)).min(fit(h, r[1].1 + r[2].1));
        let r = r.map(|c| (c.0 * k, c.1 * k));
        let q = TAU / 4.0;
        self.move_to(slot, (x + r[0].0, y));
        let corners =
            [(x + w - r[1].0, y + r[1].1, r[1], 3.0), (x + w - r[2].0, y + h - r[2].1, r[2], 0.0), (x + r[3].0, y + h - r[3].1, r[3], 1.0), (x + r[0].0, y + r[0].1, r[0], 2.0)];
        for (cx, cy, c, a) in corners {
            if c.0 > 0.0 && c.1 > 0.0 {
                self.ellipse(slot, (cx, cy), c.0, c.1, 0.0, a * q, (a + 1.0) * q, false);
            } else {
                let p = [(x + w, y + h), (x, y + h), (x, y), (x + w, y)][a as usize];
                self.line_to(slot, p);
            }
        }
        self.close(slot);
        self.move_to(slot, (x, y));
    }

    /// SVG yol metni
    pub fn data(&mut self, slot: usize, d: &str) {
        let m = self.st.m;
        for (pts, closed) in Path::data(d, m.scale().max(0.01)).subs {
            self.paths[slot].subs.push((pts.into_iter().map(|p| m.at(p)).collect(), closed));
        }
    }

    /// Aygıt koordinatındaki noktaları olduğu gibi ekler.
    pub fn push(&mut self, slot: usize, pts: Vec<Pt>, closed: bool) {
        self.paths[slot].subs.push((pts, closed));
    }

    pub fn is_empty(&self, slot: usize) -> bool {
        self.paths[slot].subs.is_empty()
    }

    /// Kırpma alanının sınırları: x0 y0 x1 y1
    pub fn clip_box(&self, img: &Image) -> [i32; 4] {
        self.st.clip.as_ref().map_or([0, 0, img.w, img.h], |c| c.r)
    }

    /// Kırpmanın yalnızca sınırlarını bırakır: katmana çizilirken kenar
    /// yumuşatması bir kez, katman yerine konurken uygulanır.
    pub fn loosen_clip(&mut self) {
        if let Some(c) = &mut self.st.clip {
            c.mask = None;
        }
    }

    /// Resmi, üstünde değişiklik yapılmış kopyasına (`top`) doğru `alpha` kadar kaydırır.
    /// Kopya zemini zaten içerdiğinden bindirme değil ara değerdir.
    pub fn mix(&self, img: &mut Image, top: &Image, alpha: f32) {
        let all = Cover { x: 0, y: 0, w: img.w, h: img.h, a: None };
        let (w, alpha) = (img.w, (alpha * 255.0 + 0.5) as u32);
        self.each(img, &all, |d, k, x, y| {
            let s = top.px[(y * w + x) as usize];
            let k = mul(k, alpha);
            if d == s || k == 0 {
                return d;
            }
            let (da, sa) = ((d >> 24) * (255 - k), (s >> 24) * k);
            if da + sa == 255 * 255 {
                return fade(d, s, k);
            }
            let a = da + sa;
            if a == 0 {
                return 0;
            }
            let ch = |i: u32| ((d >> i & 0xff) * da + (s >> i & 0xff) * sa + a / 2) / a << i;
            (a + 127) / 255 << 24 | ch(16) | ch(8) | ch(0)
        });
    }

    /// Hazır bir kaplamayı (harf) dolgu rengiyle basar.
    pub fn stamp(&self, img: &mut Image, x: i32, y: i32, b: &crate::ttf::Bitmap) {
        let c = Cover { x: x + b.left, y: y + b.top, w: b.w, h: b.h, a: None };
        let at = |px: i32, py: i32| b.data[((py - c.y) * c.w + px - c.x) as usize] as u32;
        // Harflerin çoğu düz renk ve maskesizdir
        if let (Ink::Color(v), Mode::Over, 255) = (&self.st.fill, self.st.mode, (self.st.alpha * 255.0 + 0.5) as u32) {
            let v = *v;
            return self.each(img, &c, |d, k, x, y| over(d, v, mul(k, at(x, y))));
        }
        let a = b.data.clone();
        self.lay_cover(img, &Cover { a: Some(a), ..c }, &self.st.fill);
    }

    // ───────────────────────────── Kaplama ─────────────────────────────

    fn polys(&self, slot: usize) -> Vec<Poly> {
        self.paths[slot].subs.iter().filter(|s| s.0.len() > 2).map(|s| s.0.clone()).collect()
    }

    fn outline(&self, slot: usize) -> Vec<Poly> {
        let s = &self.st;
        let Some(inv) = s.m.inverse() else { return Vec::new() };
        // Kalınlık kullanıcı biriminde uygulanır: eşit olmayan ölçekte de doğru
        let user = Path { subs: self.paths[slot].subs.iter().filter(|s| s.0.len() > 1).map(|(p, c)| (p.iter().map(|q| inv.at(*q)).collect(), *c)).collect() };
        let polys = stroke(&user, s.width, s.cap, s.join, s.miter, &s.dash, s.shift, s.m.scale());
        polys.into_iter().map(|p| p.into_iter().map(|q| s.m.at(q)).collect()).collect()
    }

    // ───────────────────────────── Çizim ─────────────────────────────

    pub fn fill(&self, img: &mut Image, slot: usize, even_odd: bool) {
        self.lay(img, self.polys(slot), even_odd, &self.st.fill);
    }

    pub fn stroke(&self, img: &mut Image, slot: usize) {
        self.lay(img, self.outline(slot), false, &self.st.stroke);
    }

    fn quad(&self, x: f32, y: f32, w: f32, h: f32) -> Poly {
        [(x, y), (x + w, y), (x + w, y + h), (x, y + h)].map(|p| self.st.m.at(p)).to_vec()
    }

    pub fn fill_rect(&self, img: &mut Image, x: f32, y: f32, w: f32, h: f32) {
        self.lay(img, vec![self.quad(x, y, w, h)], false, &self.st.fill);
    }

    pub fn stroke_rect(&mut self, img: &mut Image, x: f32, y: f32, w: f32, h: f32) {
        let old = core::mem::take(&mut self.paths[1]);
        self.rect(1, x, y, w, h);
        self.stroke(img, 1);
        self.paths[1] = old;
    }

    pub fn clear_rect(&self, img: &mut Image, x: f32, y: f32, w: f32, h: f32) {
        let Some(c) = cover(&[self.quad(x, y, w, h)], false, img) else { return };
        self.each(img, &c, |d, k, _, _| if k == 255 { 0 } else { (d & 0xff_ffff) | mul(d >> 24, 255 - k) << 24 });
    }

    pub fn clip(&mut self, img: &Image, slot: usize, even_odd: bool) {
        let c = cover(&self.polys(slot), even_odd, img);
        let old = self.st.clip.take().unwrap_or(Clip { r: [0, 0, img.w, img.h], mask: None });
        let Some(c) = c else {
            self.st.clip = Some(Clip { r: [0; 4], mask: None });
            return;
        };
        let r = [old.r[0].max(c.x), old.r[1].max(c.y), old.r[2].min(c.x + c.w), old.r[3].min(c.y + c.h)];
        let mask = match (&c.a, &old.mask) {
            (None, m) => m.clone(),
            (Some(a), m) => {
                let mut v = vec![0u8; img.px.len()];
                for y in r[1]..r[3] {
                    for x in r[0]..r[2] {
                        let i = (y * img.w + x) as usize;
                        let k = a[((y - c.y) * c.w + x - c.x) as usize];
                        v[i] = m.as_ref().map_or(k, |m| mul(k as u32, m[i] as u32) as u8);
                    }
                }
                Some(Rc::new(v))
            }
        };
        self.st.clip = Some(Clip { r, mask });
    }

    /// Kaplamanın kırpılmış her pikselinde (zemin, kaplama, x, y) → yeni değer
    fn each(&self, img: &mut Image, c: &Cover, f: impl Fn(u32, u32, i32, i32) -> u32) {
        let r = self.st.clip.as_ref().map_or([0, 0, img.w, img.h], |c| c.r);
        let mask = self.st.clip.as_ref().and_then(|c| c.mask.clone());
        let soft = self.st.soft.as_ref().filter(|s| s.len() == img.px.len());
        let (x0, x1) = (c.x.max(r[0]), (c.x + c.w).min(r[2]));
        for y in c.y.max(r[1])..(c.y + c.h).min(r[3]) {
            for x in x0..x1 {
                let i = (y * img.w + x) as usize;
                let mut k = c.a.as_ref().map_or(255, |a| a[((y - c.y) * c.w + x - c.x) as usize] as u32);
                if let Some(m) = &mask {
                    k = mul(k, m[i] as u32);
                }
                if let Some(m) = soft {
                    k = mul(k, m[i] as u32);
                }
                if k > 0 {
                    img.px[i] = f(img.px[i], k, x, y);
                }
            }
        }
    }

    /// Kaplamayı `src` rengiyle bindirir.
    fn put(&self, img: &mut Image, c: &Cover, src: impl Fn(i32, i32) -> u32) {
        let (mode, alpha) = (self.st.mode, (self.st.alpha * 255.0 + 0.5) as u32);
        if mode == Mode::Over {
            return self.each(img, c, |d, k, x, y| over(d, src(x, y), mul(k, alpha)));
        }
        if !mode.wide() {
            return self.each(img, c, |d, k, x, y| compose(mode, d, src(x, y), mul(k, alpha)));
        }
        let all = Cover { x: 0, y: 0, w: img.w, h: img.h, a: None };
        self.each(img, &all, |d, clip, x, y| {
            let inside = x >= c.x && y >= c.y && x < c.x + c.w && y < c.y + c.h;
            let k = if inside { c.a.as_ref().map_or(255, |a| a[((y - c.y) * c.w + x - c.x) as usize] as u32) } else { 0 };
            let v = if k == 0 { compose(mode, d, 0, 0) } else { compose(mode, d, src(x, y), mul(k, alpha)) };
            if clip == 255 { v } else { fade(d, v, clip) }
        });
    }

    fn casts(&self) -> bool {
        self.st.shadow >> 24 != 0 && (self.st.blur > 0.0 || self.st.offset != (0.0, 0.0)) && self.st.mode != Mode::Copy
    }

    /// Şeklin gölgesi; `solid`: şeklin o noktadaki saydamlığı
    fn shade(&self, img: &mut Image, polys: &[Poly], even_odd: bool, solid: impl Fn(i32, i32) -> u32) {
        let (dx, dy) = self.st.offset;
        let (ix, iy) = (floor(dx + 0.5) as i32, floor(dy + 0.5) as i32);
        // Bulanıklık kenarı aşabilsin diye çevreye pay bırakılır
        let sigma = (self.st.blur / 2.0).min(75.0);
        let pad = ceil(sigma * 3.0) as i32;
        let room = Image { w: img.w + pad * 2, h: img.h + pad * 2, px: Vec::new() };
        let moved: Vec<Poly> = polys.iter().map(|p| p.iter().map(|q| (q.0 + (ix + pad) as f32, q.1 + (iy + pad) as f32)).collect()).collect();
        let Some(c) = cover(&moved, even_odd, &room) else { return };
        let (w, h) = (c.w + pad * 2, c.h + pad * 2);
        let mut a = vec![0u8; (w * h) as usize];
        for y in 0..c.h {
            for x in 0..c.w {
                let k = c.a.as_ref().map_or(255, |a| a[(y * c.w + x) as usize] as u32);
                if k > 0 {
                    a[((y + pad) * w + x + pad) as usize] = mul(k, solid(c.x + x - pad - ix, c.y + y - pad - iy)) as u8;
                }
            }
        }
        if sigma > 0.0 {
            blur(&mut a, w as usize, h as usize, sigma);
        }
        let color = self.st.shadow;
        let at = (c.x - pad * 2, c.y - pad * 2);
        // Tuvalin dışında kalan bölüm atılır
        let (x0, y0) = (at.0.max(0), at.1.max(0));
        let (x1, y1) = ((at.0 + w).min(img.w), (at.1 + h).min(img.h));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let mut v = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize);
        for y in y0..y1 {
            let row = ((y - at.1) * w - at.0) as isize;
            v.extend_from_slice(&a[(row + x0 as isize) as usize..(row + x1 as isize) as usize]);
        }
        self.put(img, &Cover { x: x0, y: y0, w: x1 - x0, h: y1 - y0, a: Some(v) }, |_, _| color);
    }

    fn lay(&self, img: &mut Image, polys: Vec<Poly>, even_odd: bool, ink: &Ink) {
        if self.casts() {
            self.shade(img, &polys, even_odd, |_, _| if let Ink::Color(c) = ink { c >> 24 } else { 255 });
        }
        let c = match cover(&polys, even_odd, img) {
            Some(c) => c,
            None if self.st.mode.wide() => Cover { x: 0, y: 0, w: 0, h: 0, a: None },
            None => return,
        };
        self.lay_cover(img, &c, ink);
    }

    fn lay_cover(&self, img: &mut Image, c: &Cover, ink: &Ink) {
        match ink {
            Ink::Color(v) => {
                let v = *v;
                self.put(img, c, |_, _| v);
            }
            Ink::Each(f) => self.put(img, c, |x, y| f(x, y)),
            Ink::Blend(b) => {
                let Some(m) = self.st.m.inverse() else { return };
                self.put(img, c, |x, y| b.at(m.at((x as f32 + 0.5, y as f32 + 0.5))));
            }
            Ink::Tile(t) => {
                let Some(m) = self.st.m.then(t.m).inverse() else { return };
                let (w, h) = (t.img.w as f32, t.img.h as f32);
                self.put(img, c, |x, y| {
                    let (mut u, mut v) = m.at((x as f32 + 0.5, y as f32 + 0.5));
                    if t.across {
                        u -= floor(u / w) * w;
                    }
                    if t.down {
                        v -= floor(v / h) * h;
                    }
                    if u < 0.0 || v < 0.0 || u >= w || v >= h { 0 } else { t.img.px[(v as i32 * t.img.w + u as i32) as usize] }
                });
            }
        }
    }

    /// Resmin `s` (x y w h) bölümünü `d` dikdörtgenine çizer.
    pub fn image(&self, img: &mut Image, pic: &Image, s: [f32; 4], d: [f32; 4]) {
        let [mut sx, mut sy, mut sw, mut sh] = s;
        let [mut dx, mut dy, mut dw, mut dh] = d;
        if sw < 0.0 {
            (sx, sw) = (sx + sw, -sw);
        }
        if sh < 0.0 {
            (sy, sh) = (sy + sh, -sh);
        }
        // Kaynağın resim dışında kalan bölümü hedefte de atlanır
        let (kx, ky) = (dw / sw, dh / sh);
        let (x0, y0) = (sx.max(0.0), sy.max(0.0));
        let (x1, y1) = ((sx + sw).min(pic.w as f32), (sy + sh).min(pic.h as f32));
        if !(x1 > x0 && y1 > y0) || !kx.is_finite() || !ky.is_finite() || dw == 0.0 || dh == 0.0 {
            return;
        }
        (dx, dy, dw, dh) = (dx + (x0 - sx) * kx, dy + (y0 - sy) * ky, (x1 - x0) * kx, (y1 - y0) * ky);
        (sx, sy, sw, sh) = (x0, y0, x1 - x0, y1 - y0);
        let quad = self.quad(dx, dy, dw, dh);
        let part;
        let (mut pic, mut m) = (pic, self.st.m.then(Matrix([dw / sw, 0.0, 0.0, dh / sh, dx - sx * dw / sw, dy - sy * dh / sh])));
        let (shrink_x, shrink_y) = (libm::hypotf(m.0[0], m.0[1]), libm::hypotf(m.0[2], m.0[3]));
        let mut edge = [floor(sx) as i32, floor(sy) as i32, ceil(sx + sw) as i32 - 1, ceil(sy + sh) as i32 - 1];
        if self.st.smooth && shrink_x.min(shrink_y) < 0.6 && sw * sh > 16.0 {
            // Çok küçültmede önce alan ortalaması
            let (cw, ch) = (edge[2] - edge[0] + 1, edge[3] - edge[1] + 1);
            let (tw, th) = ((ceil(cw as f32 * shrink_x.min(1.0)) as i32).max(1), (ceil(ch as f32 * shrink_y.min(1.0)) as i32).max(1));
            let mut cut = Image::new(cw, ch, 0);
            for y in 0..ch {
                let from = ((y + edge[1]) * pic.w + edge[0]) as usize;
                cut.px[(y * cw) as usize..((y + 1) * cw) as usize].copy_from_slice(&pic.px[from..from + cw as usize]);
            }
            part = cut.scaled(tw, th);
            m = m.then(Matrix([cw as f32 / tw as f32, 0.0, 0.0, ch as f32 / th as f32, edge[0] as f32, edge[1] as f32]));
            (pic, edge) = (&part, [0, 0, tw - 1, th - 1]);
        }
        let Some(inv) = m.inverse() else { return };
        let get = |x: i32, y: i32| pic.px[(y.clamp(edge[1], edge[3]) * pic.w + x.clamp(edge[0], edge[2])) as usize];
        let whole = |v: f32| libm::fabsf(v - floor(v + 0.5)) < 1e-3;
        let straight = inv.0[..4] == [1.0, 0.0, 0.0, 1.0] && whole(inv.0[4]) && whole(inv.0[5]);
        let sharp = |x: i32, y: i32| {
            let (u, v) = inv.at((x as f32 + 0.5, y as f32 + 0.5));
            get(floor(u) as i32, floor(v) as i32)
        };
        let soft = |x: i32, y: i32| {
            let (u, v) = inv.at((x as f32 + 0.5, y as f32 + 0.5));
            let (u, v) = (u - 0.5, v - 0.5);
            let (fx, fy) = (floor(u), floor(v));
            let (tx, ty) = (((u - fx) * 256.0) as u32, ((v - fy) * 256.0) as u32);
            let (x, y) = (fx as i32, fy as i32);
            mix4([get(x, y), get(x + 1, y), get(x, y + 1), get(x + 1, y + 1)], tx, ty)
        };
        if straight || !self.st.smooth {
            self.paint(img, quad, sharp);
        } else {
            self.paint(img, quad, soft);
        }
    }

    fn paint(&self, img: &mut Image, quad: Poly, src: impl Fn(i32, i32) -> u32) {
        let quad = [quad];
        if self.casts() {
            self.shade(img, &quad, false, |x, y| src(x, y) >> 24);
        }
        let c = cover(&quad, false, img).unwrap_or(Cover { x: 0, y: 0, w: 0, h: 0, a: None });
        self.put(img, &c, src);
    }

    // ─────────────────────────────── Yazı ───────────────────────────────

    fn face(&self) -> (Type, f32) {
        // Dış çizgiler büyük boyda alınıp küçültülür
        (Type { web: self.st.web, weight: self.st.weight, ..Type::new(self.st.family, self.st.style, 100.0) }, self.st.px / 100.0)
    }

    /// Yazının başlangıcı: (x kayması, taban çizgisi kayması)
    fn anchor(&self, w: f32) -> Pt {
        let (t, k) = self.face();
        let (up, down, _) = t.metrics();
        let y = match self.st.base {
            1 => up,
            2 => up * 0.8,
            3 => (up - down) / 2.0,
            4 => -down,
            _ => 0.0,
        };
        (-w * self.st.align as f32 / 2.0, y * k)
    }

    pub fn measure(&self, s: &str) -> Extent {
        let (t, k) = self.face();
        let w = t.width(s) * k;
        let (ax, ay) = self.anchor(w);
        let (mut l, mut r, mut u, mut d) = (0f32, 0f32, 0f32, 0f32);
        let pts: Vec<Pt> = t.outline(s).into_iter().flatten().collect();
        if let Some(p) = pts.first() {
            (l, r, u, d) = pts.iter().fold((p.0, p.0, p.1, p.1), |b, q| (b.0.min(q.0), b.1.max(q.0), b.2.min(q.1), b.3.max(q.1)));
        }
        let (up, down, _) = t.metrics();
        [w, -(l * k + ax), r * k + ax, -(u * k + ay), d * k + ay, up * k - ay, down * k + ay]
    }

    /// `line`: dış çizgi; `most`: en çok genişlik
    pub fn text(&mut self, img: &mut Image, s: &str, at: Pt, line: bool, most: Option<f32>) {
        let s: String = s.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
        let (t, k) = self.face();
        let w = t.width(&s) * k;
        let squeeze = most.filter(|m| w > *m && w > 0.0).map_or(1.0, |m| m.max(0.0) / w);
        let (ax, ay) = self.anchor(w * squeeze);
        let m = self.st.m;
        let place = |p: Pt| m.at((at.0 + ax + p.0 * k * squeeze, at.1 + ay + p.1 * k));
        let polys: Vec<Poly> = t.outline(&s).into_iter().map(|c| c.into_iter().map(place).collect()).collect();
        if line {
            let old = core::mem::replace(&mut self.paths[1], Path { subs: polys.into_iter().map(|p| (p, true)).collect() });
            self.stroke(img, 1);
            self.paths[1] = old;
        } else {
            self.lay(img, polys, false, &self.st.fill);
        }
    }

    // ───────────────────────────── Sorular ─────────────────────────────

    /// Nokta (aygıt koordinatı) yolun ya da çizgisinin içinde mi
    pub fn hit(&self, slot: usize, p: Pt, even_odd: bool, line: bool) -> bool {
        let polys = if line { self.outline(slot) } else { self.polys(slot) };
        let mut wind = 0i32;
        for q in &polys {
            for i in 0..q.len() {
                let (a, b) = (q[i], q[(i + 1) % q.len()]);
                if (a.1 <= p.1) != (b.1 <= p.1) {
                    let x = a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0);
                    // Kenarın üstü de içeridedir
                    if x >= p.0 - 1e-3 {
                        wind += if a.1 < b.1 { 1 } else { -1 };
                    }
                }
            }
        }
        if even_odd { wind & 1 != 0 } else { wind != 0 }
    }
}

impl Blend {
    pub fn new(shape: Shape, mut stops: Vec<(f32, u32)>) -> Blend {
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        let shades = if stops.is_empty() { Vec::new() } else { (0..SHADES).map(|i| shade_at(&stops, i as f32 / (SHADES - 1) as f32)).collect() };
        Blend { shape, shades }
    }

    fn at(&self, p: Pt) -> u32 {
        if self.shades.is_empty() {
            return 0;
        }
        let t = match self.shape {
            Shape::Linear([a, b, c, d]) => {
                let (dx, dy) = (c - a, d - b);
                let l = dx * dx + dy * dy;
                if l < 1e-12 {
                    return 0;
                }
                ((p.0 - a) * dx + (p.1 - b) * dy) / l
            }
            Shape::Radial([x0, y0, r0, x1, y1, r1]) => {
                // |p - c(t)| = r(t) denkleminin r(t) ≥ 0 olan en büyük kökü
                let (cx, cy, cr) = (x1 - x0, y1 - y0, r1 - r0);
                let (px, py) = (p.0 - x0, p.1 - y0);
                let a = cx * cx + cy * cy - cr * cr;
                let b = px * cx + py * cy + r0 * cr;
                let c = px * px + py * py - r0 * r0;
                let good = |t: f32| (r0 + t * cr >= 0.0).then_some(t);
                let t = if libm::fabsf(a) < 1e-6 {
                    if b == 0.0 { None } else { good(c / (2.0 * b)) }
                } else {
                    let d = b * b - a * c;
                    if d < 0.0 {
                        None
                    } else {
                        let q = libm::sqrtf(d);
                        let (u, v) = ((b + q) / a, (b - q) / a);
                        good(u.max(v)).or_else(|| good(u.min(v)))
                    }
                };
                let Some(t) = t else { return 0 };
                t
            }
            Shape::Conic([a, x, y]) => {
                let t = (libm::atan2f(p.1 - y, p.0 - x) - a) / TAU;
                t - floor(t)
            }
        };
        self.shades[(t.clamp(0.0, 1.0) * (SHADES - 1) as f32 + 0.5) as usize]
    }
}

fn shade_at(stops: &[(f32, u32)], t: f32) -> u32 {
    let i = stops.partition_point(|s| s.0 <= t);
    if i == 0 {
        return stops[0].1;
    }
    let Some(&(t1, c1)) = stops.get(i) else { return stops[i - 1].1 };
    let (t0, c0) = stops[i - 1];
    fade(c0, c1, ((t - t0) / (t1 - t0).max(1e-6) * 255.0 + 0.5) as u32)
}

/// Çokgenlerin tuval içindeki kaplaması; tam piksellere oturan dikdörtgen
/// maskesiz döner.
fn cover(polys: &[Poly], even_odd: bool, img: &Image) -> Option<Cover> {
    if let [p] = polys
        && p.len() == 4
    {
        let whole = |v: f32| libm::fabsf(v - floor(v + 0.5)) < 1.0 / 512.0;
        let square = p[0].1 == p[1].1 && p[1].0 == p[2].0 && p[2].1 == p[3].1 && p[3].0 == p[0].0 || p[0].0 == p[1].0 && p[1].1 == p[2].1 && p[2].0 == p[3].0 && p[3].1 == p[0].1;
        if square && whole(p[0].0) && whole(p[0].1) && whole(p[2].0) && whole(p[2].1) {
            let r = |v: f32, max: i32| (floor(v.clamp(-1.0, max as f32 + 1.0) + 0.5) as i32).clamp(0, max);
            let (x0, x1) = (r(p[0].0.min(p[2].0), img.w), r(p[0].0.max(p[2].0), img.w));
            let (y0, y1) = (r(p[0].1.min(p[2].1), img.h), r(p[0].1.max(p[2].1), img.h));
            return (x1 > x0 && y1 > y0).then_some(Cover { x: x0, y: y0, w: x1 - x0, h: y1 - y0, a: None });
        }
    }
    if polys.iter().flatten().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return None;
    }
    let (x, y, w, h, a) = mask(polys, even_odd, img.w, img.h)?;
    Some(Cover { x, y, w, h, a: Some(a) })
}

/// Üç kez kutu bulanıklığı: Gauss'a çok yakındır
fn blur(a: &mut [u8], w: usize, h: usize, sigma: f32) {
    let d = (sigma * 1.88) as usize | 1;
    if d < 2 {
        return;
    }
    let mut line = Vec::new();
    let mut pass = |a: &mut [u8], from: usize, step: usize, n: usize| {
        line.clear();
        line.extend((0..n).map(|i| a[from + i * step]));
        let mut sum = 0u32;
        let back = d / 2;
        for i in 0..n + back {
            sum += if i < n { line[i] as u32 } else { 0 };
            if i >= d {
                sum -= line.get(i - d).copied().unwrap_or(0) as u32;
            }
            if i >= back {
                a[from + (i - back) * step] = (sum / d as u32) as u8;
            }
        }
    };
    for _ in 0..3 {
        for y in 0..h {
            pass(a, y * w, 1, w);
        }
        for x in 0..w {
            pass(a, x, w, h);
        }
    }
}

fn mul(a: u32, b: u32) -> u32 {
    let v = a * b + 128;
    (v + (v >> 8)) >> 8
}

/// `d` ile `s` arasında `k`/255
fn fade(d: u32, s: u32, k: u32) -> u32 {
    let ch = |i: u32| (mul(d >> i & 0xff, 255 - k) + mul(s >> i & 0xff, k)).min(255) << i;
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// Komşu dört piksel arasında ara değer; saydam pikselin rengi karışmaz
fn mix4(p: [u32; 4], tx: u32, ty: u32) -> u32 {
    let w = [(256 - tx) * (256 - ty), tx * (256 - ty), (256 - tx) * ty, tx * ty];
    if p.iter().all(|c| c >> 24 == 255) {
        let ch = |i: u32| ((0..4).map(|j| (p[j] >> i & 0xff) * w[j]).sum::<u32>() + 0x8000) >> 16 << i;
        return 0xff00_0000 | ch(16) | ch(8) | ch(0);
    }
    let a: u64 = (0..4).map(|j| (p[j] >> 24) as u64 * w[j] as u64).sum();
    if a == 0 {
        return 0;
    }
    let ch = |i: u32| ((0..4).map(|j| (p[j] >> i & 0xff) as u64 * (p[j] >> 24) as u64 * w[j] as u64).sum::<u64>() / a) as u32;
    (((a + 0x8000) >> 16) as u32) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
}

fn over(d: u32, s: u32, k: u32) -> u32 {
    let a = mul(s >> 24, k);
    let da = d >> 24;
    match (a, da) {
        (0, _) => d,
        (255, _) => s,
        (_, 0) => s & 0xff_ffff | a << 24,
        (_, 255) => fade(d, s | 0xff00_0000, a),
        _ => {
            let rest = mul(da, 255 - a);
            let out = a + rest;
            let ch = |i: u32| (((s >> i & 0xff) * a + (d >> i & 0xff) * rest + out / 2) / out).min(255) << i;
            out << 24 | ch(16) | ch(8) | ch(0)
        }
    }
}

/// Genel bileştirme (W3C Compositing and Blending)
fn compose(mode: Mode, d: u32, s: u32, k: u32) -> u32 {
    let un = |c: u32| [16, 8, 0].map(|i| (c >> i & 0xff) as f32 / 255.0);
    let (sa, da) = ((s >> 24) as f32 / 255.0 * k as f32 / 255.0, (d >> 24) as f32 / 255.0);
    let (cs, cd) = (un(s), un(d));
    let (fa, fb) = match mode {
        Mode::In => (da, 0.0),
        Mode::Out => (1.0 - da, 0.0),
        Mode::Atop => (da, 1.0 - sa),
        Mode::BehindOver => (1.0 - da, 1.0),
        Mode::BehindIn => (0.0, sa),
        Mode::BehindOut => (0.0, 1.0 - sa),
        Mode::BehindAtop => (1.0 - da, sa),
        Mode::Lighter => (1.0, 1.0),
        Mode::Copy => (1.0, 0.0),
        Mode::Xor => (1.0 - da, 1.0 - sa),
        _ => (1.0, 1.0 - sa),
    };
    let b = blend(mode, cd, cs);
    let a = (sa * fa + da * fb).min(1.0);
    if a <= 0.0 {
        return 0;
    }
    let ch = |i: usize| {
        let c = (1.0 - da) * cs[i] + da * b[i];
        (((sa * fa * c + da * fb * cd[i]) / a).clamp(0.0, 1.0) * 255.0 + 0.5) as u32
    };
    ((a * 255.0 + 0.5) as u32) << 24 | ch(0) << 16 | ch(1) << 8 | ch(2)
}

fn blend(mode: Mode, d: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    fn hard(b: f32, s: f32) -> f32 {
        if s <= 0.5 { b * 2.0 * s } else { b + (2.0 * s - 1.0) - b * (2.0 * s - 1.0) }
    }
    let each = |f: fn(f32, f32) -> f32| [f(d[0], s[0]), f(d[1], s[1]), f(d[2], s[2])];
    let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let low = |c: [f32; 3]| c[0].min(c[1]).min(c[2]);
    let high = |c: [f32; 3]| c[0].max(c[1]).max(c[2]);
    let sat = |c| high(c) - low(c);
    let set_lum = |c: [f32; 3], l: f32| {
        let k = l - lum(c);
        let mut c = c.map(|v| v + k);
        let (l, n, x) = (lum(c), low(c), high(c));
        if n < 0.0 {
            c = c.map(|v| l + (v - l) * l / (l - n));
        }
        if x > 1.0 {
            c = c.map(|v| l + (v - l) * (1.0 - l) / (x - l));
        }
        c
    };
    let set_sat = |c: [f32; 3], k: f32| {
        let (n, x) = (low(c), high(c));
        if x > n { c.map(|v| (v - n) * k / (x - n)) } else { [0.0; 3] }
    };
    match mode {
        Mode::Multiply => each(|b, s| b * s),
        Mode::Screen => each(|b, s| b + s - b * s),
        Mode::Overlay => each(|b, s| hard(s, b)),
        Mode::Darken => each(f32::min),
        Mode::Lighten => each(f32::max),
        Mode::Dodge => each(|b, s| {
            if b == 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }),
        Mode::Burn => each(|b, s| {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }),
        Mode::HardLight => each(hard),
        Mode::SoftLight => each(|b, s| {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let g = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { libm::sqrtf(b) };
                b + (2.0 * s - 1.0) * (g - b)
            }
        }),
        Mode::Difference => each(|b, s| libm::fabsf(b - s)),
        Mode::Exclusion => each(|b, s| b + s - 2.0 * b * s),
        Mode::Hue => set_lum(set_sat(s, sat(d)), lum(d)),
        Mode::Saturation => set_lum(set_sat(d, sat(s)), lum(d)),
        Mode::Color => set_lum(s, lum(d)),
        Mode::Luminosity => set_lum(d, lum(s)),
        _ => s,
    }
}
