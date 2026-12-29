//! Sayfa çizici: içerik akışının yorumlanması.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use super::Doc;
use super::color::Space;
use super::filter;
use super::font::Font;
use super::func::Func;
use super::object::{Body, Dict, Lexer, Obj, Stream, Tok, is_space};
use super::{picture, shade};
use crate::image::Image;
use crate::svg::{Cap, Matrix};
use crate::ttf::{Bitmap, ceil, cover, floor};
use crate::tuval::{Context, Ink, Mode};

type Pt = (f32, f32);

/// Sayfadaki bir harf; koordinatlar 1 nokta = 1 birim, y aşağı
#[derive(Clone, Debug)]
pub struct Letter {
    pub text: String,
    /// Taban çizgisindeki başlangıç
    pub at: Pt,
    /// İlerleme vektörü
    pub go: Pt,
    /// Yazı yüksekliği yönü ve boyu (em)
    pub up: Pt,
}

#[derive(Clone)]
pub(super) struct Color {
    pub space: Rc<Space>,
    pub rgb: u32,
    /// Desen: kaynaktaki nesne ve varsa çözülmüş hali
    pattern: Option<Obj>,
}

#[derive(Clone)]
struct Gs {
    fill: Color,
    stroke: Color,
    fill_a: f32,
    stroke_a: f32,
    width: f32,
    font: Option<Rc<Font>>,
    size: f32,
    tc: f32,
    tw: f32,
    th: f32,
    tl: f32,
    rise: f32,
    mode: i64,
    /// Aktarım işlevleri: her renk kanalı için tablo
    curve: Option<Rc<[[u8; 256]; 3]>>,
}

/// (yazı tipi, glif, matris × 256, piksel altı konum)
pub(super) type GlyphKey = (u32, u32, [i32; 4], u8);

pub(super) struct Render<'a> {
    pub doc: &'a Doc,
    pub img: Image,
    pub ctx: Context,
    /// Sonucu zemine bağlı bir karışım kipi görüldü
    pub blends: bool,
    gs: Gs,
    stack: Vec<Gs>,
    /// İçerik akışının başındaki dönüşüm (desenler buna göredir)
    base: Matrix,
    /// Kapalı: yalnızca metin toplanır
    paint: bool,
    pub letters: Option<Vec<Letter>>,
    tm: Matrix,
    tlm: Matrix,
    /// Kırpmaya eklenecek harfler
    text_clip: Vec<Vec<Pt>>,
    /// Renk işleçleri yok sayılır (renksiz desen, `d1` glifi)
    locked: bool,
    /// İşaretli içerik yığını: gizli katman mı
    marks: Vec<bool>,
    depth: u32,
    fuel: u32,
    patterns: BTreeMap<(u32, u32, [i32; 6]), Ink>,
    pub cancel: Option<&'a dyn Fn() -> bool>,
    pub stopped: bool,
}

const FUEL: u32 = 20_000_000;

impl<'a> Render<'a> {
    pub fn new(doc: &'a Doc, w: i32, h: i32, back: u32, base: Matrix, paint: bool) -> Render<'a> {
        let black = Color { space: Rc::new(Space::Gray), rgb: 0xff00_0000, pattern: None };
        let gs = Gs {
            fill: black.clone(),
            stroke: black,
            fill_a: 1.0,
            stroke_a: 1.0,
            width: 1.0,
            font: None,
            size: 0.0,
            tc: 0.0,
            tw: 0.0,
            th: 1.0,
            tl: 0.0,
            rise: 0.0,
            mode: 0,
            curve: None,
        };
        let mut ctx = Context::new();
        ctx.st.m = base;
        Render {
            doc,
            img: if paint { Image::new(w, h, back) } else { Image { w, h, px: Vec::new() } },
            ctx,
            blends: false,
            gs,
            stack: Vec::new(),
            base,
            paint,
            letters: None,
            tm: Matrix::ID,
            tlm: Matrix::ID,
            text_clip: Vec::new(),
            locked: false,
            marks: Vec::new(),
            depth: 0,
            fuel: FUEL,
            patterns: BTreeMap::new(),
            cancel: None,
            stopped: false,
        }
    }

    /// Aynı boyda, boş bir alt çizim
    fn sub(&self, w: i32, h: i32, back: u32, base: Matrix) -> Render<'a> {
        let mut r = Render::new(self.doc, w, h, back, base, true);
        r.depth = self.depth + 1;
        r.fuel = self.fuel / 2;
        r.cancel = self.cancel;
        r
    }

    fn hidden(&self) -> bool {
        !self.paint || self.marks.iter().any(|m| *m)
    }

    pub fn save(&mut self) {
        if self.stack.len() < 2000 {
            self.stack.push(self.gs.clone());
            self.ctx.save();
        }
    }

    pub fn restore(&mut self) {
        if let Some(g) = self.stack.pop() {
            self.gs = g;
            self.ctx.restore();
        }
    }

    // ─────────────────────────────── Akış ───────────────────────────────

    pub fn run(&mut self, d: &[u8], res: &Rc<Dict>) {
        if self.depth > 24 {
            return;
        }
        self.depth += 1;
        let (floor_, marks) = (self.stack.len(), self.marks.len());
        let mut l = Lexer::new(d, 0);
        let mut args: Vec<Obj> = Vec::new();
        let mut path = Path::default();
        loop {
            match l.object(false, 0) {
                Ok(o) => {
                    args.push(o);
                    if args.len() > 600 {
                        args.drain(..300);
                    }
                }
                Err(Tok::End) => break,
                Err(Tok::Word(a, b)) => {
                    if self.fuel == 0 || self.stopped {
                        break;
                    }
                    self.fuel -= 1;
                    if self.fuel.is_multiple_of(64) && self.cancel.is_some_and(|c| c()) {
                        self.stopped = true;
                        break;
                    }
                    let w = &d[a..b];
                    if w == b"BI" {
                        self.inline(&mut l, res);
                    } else if w == b"Q" {
                        // Akış, dışındaki durumu geri alamaz
                        if self.stack.len() > floor_ {
                            self.restore();
                        }
                    } else {
                        self.op(w, &args, res, &mut path);
                    }
                    args.clear();
                }
                Err(_) => {}
            }
        }
        while self.stack.len() > floor_ {
            self.restore();
        }
        self.marks.truncate(marks);
        self.ctx.begin(0);
        self.depth -= 1;
    }

    fn op(&mut self, w: &[u8], a: &[Obj], res: &Rc<Dict>, path: &mut Path) {
        let n = |i: usize| a.get(i).and_then(Obj::num).unwrap_or(0.0);
        // Fazla işlenen varsa sondakiler geçerlidir
        let tail = |k: usize| -> Vec<f32> {
            let v: Vec<f32> = a.iter().filter_map(Obj::num).collect();
            if v.len() >= k { v[v.len() - k..].to_vec() } else { Vec::new() }
        };
        let doc = self.doc;
        let f = &doc.file;
        match w {
            b"q" => self.save(),
            b"cm" => {
                if let [a, b, c, d, e, f] = tail(6)[..] {
                    self.ctx.st.m = self.ctx.st.m.then(Matrix([a, b, c, d, e, f]));
                }
            }
            b"w" => self.gs.width = libm::fabsf(n(0)),
            b"J" => self.ctx.st.cap = cap(n(0)),
            b"j" => self.ctx.st.join = cap(n(0)),
            b"M" => self.ctx.st.miter = n(0).max(1.0),
            b"d" => self.dash(&a.first().map(|o| f.nums(o)).unwrap_or_default(), n(1)),
            b"gs" => {
                let name = a.first().and_then(|o| o.name()).unwrap_or("");
                if let Some(d) = self.res(res, "ExtGState", name).dict().cloned() {
                    self.ext(&d);
                }
            }
            // Yol
            b"m" => {
                if let [x, y] = tail(2)[..] {
                    path.at = (x, y);
                    self.ctx.move_to(0, (x, y));
                }
            }
            b"l" => {
                if let [x, y] = tail(2)[..] {
                    path.at = (x, y);
                    self.ctx.line_to(0, (x, y));
                }
            }
            b"c" => {
                if let [a, b, c, d, e, f] = tail(6)[..] {
                    path.at = (e, f);
                    self.ctx.cubic_to(0, (a, b), (c, d), (e, f));
                }
            }
            b"v" => {
                if let [c, d, e, f] = tail(4)[..] {
                    self.ctx.cubic_to(0, path.at, (c, d), (e, f));
                    path.at = (e, f);
                }
            }
            b"y" => {
                if let [a, b, e, f] = tail(4)[..] {
                    path.at = (e, f);
                    self.ctx.cubic_to(0, (a, b), (e, f), (e, f));
                }
            }
            b"h" => self.ctx.close(0),
            b"re" => {
                if let [x, y, w, h] = tail(4)[..] {
                    path.at = (x, y);
                    self.ctx.rect(0, x, y, w, h);
                }
            }
            b"W" => path.clip = Some(false),
            b"W*" => path.clip = Some(true),
            b"n" => self.finish(path, None, false),
            b"f" | b"F" => self.finish(path, Some(false), false),
            b"f*" => self.finish(path, Some(true), false),
            b"S" => self.finish(path, None, true),
            b"s" => {
                self.ctx.close(0);
                self.finish(path, None, true);
            }
            b"B" => self.finish(path, Some(false), true),
            b"B*" => self.finish(path, Some(true), true),
            b"b" | b"b*" => {
                self.ctx.close(0);
                self.finish(path, Some(w == b"b*"), true);
            }
            // Renk
            b"cs" | b"CS" => {
                let spaces = f.of(res, "ColorSpace");
                if let Some(o) = a.first()
                    && let Some(s) = Space::new(f, o, spaces.dict().map(|d| &**d))
                {
                    let rgb = s.color(&s.first());
                    self.set_color(w == b"CS", Color { space: s, rgb, pattern: None });
                }
            }
            b"g" | b"G" => self.plain_color(w == b"G", Space::Gray, &tail(1)),
            b"rg" | b"RG" => self.plain_color(w == b"RG", Space::Rgb, &tail(3)),
            b"k" | b"K" => self.plain_color(w == b"K", Space::Cmyk, &tail(4)),
            b"sc" | b"scn" | b"SC" | b"SCN" => {
                let line = w[0] == b'S';
                let c = if line { &self.gs.stroke } else { &self.gs.fill };
                let space = c.space.clone();
                let v: Vec<f32> = a.iter().filter_map(Obj::num).collect();
                let pattern = a.last().and_then(|o| o.name()).map(|n| self.res_raw(res, "Pattern", n));
                if pattern.is_none() && v.is_empty() {
                    return;
                }
                let rgb = if v.is_empty() { c.rgb } else { space.color(&v) };
                self.set_color(line, Color { space, rgb, pattern });
            }
            b"sh" => {
                if self.hidden() {
                    return;
                }
                let name = a.first().and_then(|o| o.name()).unwrap_or("");
                let o = self.res(res, "Shading", name);
                let spaces = f.of(res, "ColorSpace");
                if let Some(ink) = shade::ink(doc, &o, self.ctx.st.m, self.img.w, self.img.h, false, spaces.dict().map(|d| &**d)) {
                    self.flood(ink, self.gs.fill_a);
                }
            }
            b"Do" => {
                let name = a.first().and_then(|o| o.name()).unwrap_or("");
                if let Obj::Stream(s) = self.res(res, "XObject", name) {
                    self.object(&s, res);
                }
            }
            // Metin
            b"BT" => {
                self.tm = Matrix::ID;
                self.tlm = Matrix::ID;
            }
            b"ET" => {
                let polys = core::mem::take(&mut self.text_clip);
                if !polys.is_empty() && self.paint {
                    self.ctx.begin(1);
                    for p in polys {
                        self.ctx.push(1, p, true);
                    }
                    self.ctx.clip(&self.img, 1, false);
                }
            }
            b"Tc" => self.gs.tc = n(0),
            b"Tw" => self.gs.tw = n(0),
            b"Tz" => self.gs.th = n(0) / 100.0,
            b"TL" => self.gs.tl = n(0),
            b"Ts" => self.gs.rise = n(0),
            b"Tr" => self.gs.mode = n(0) as i64,
            b"Tf" => {
                let name = a.first().and_then(|o| o.name()).unwrap_or("");
                self.gs.font = doc.font(&self.res_raw(res, "Font", name));
                self.gs.size = n(1);
            }
            b"Td" => self.next_line(n(0), n(1)),
            b"TD" => {
                self.gs.tl = -n(1);
                self.next_line(n(0), n(1));
            }
            b"Tm" => {
                if let [a, b, c, d, e, f] = tail(6)[..] {
                    self.tm = Matrix([a, b, c, d, e, f]);
                    self.tlm = self.tm;
                }
            }
            b"T*" => self.next_line(0.0, -self.gs.tl),
            b"Tj" => self.show(a.last().and_then(|o| o.str()).unwrap_or(&[]), res),
            b"'" => {
                self.next_line(0.0, -self.gs.tl);
                self.show(a.last().and_then(|o| o.str()).unwrap_or(&[]), res);
            }
            b"\"" => {
                (self.gs.tw, self.gs.tc) = (n(0), n(1));
                self.next_line(0.0, -self.gs.tl);
                self.show(a.last().and_then(|o| o.str()).unwrap_or(&[]), res);
            }
            b"TJ" => {
                let vertical = self.gs.font.as_ref().is_some_and(|f| f.vertical());
                for o in a.first().map(|o| o.arr()).unwrap_or(&[]) {
                    match o {
                        Obj::Str(s) => self.show(s, res),
                        Obj::Num(v) => {
                            let d = -*v as f32 / 1000.0 * self.gs.size;
                            self.tm = self.tm.then(Matrix([1.0, 0.0, 0.0, 1.0, if vertical { 0.0 } else { d * self.gs.th }, if vertical { d } else { 0.0 }]));
                        }
                        _ => {}
                    }
                }
            }
            b"d1" => self.locked = true,
            // İşaretli içerik
            b"BMC" => self.marks.push(false),
            b"BDC" => {
                let off = a.first().is_some_and(|o| o.is_name("OC")) && a.get(1).and_then(|o| o.name()).is_some_and(|n| !doc.shown(&self.res_raw(res, "Properties", n)));
                self.marks.push(off);
            }
            b"EMC" => {
                self.marks.pop();
            }
            _ => {}
        }
    }

    fn res(&self, res: &Dict, kind: &str, name: &str) -> Obj {
        self.doc.file.get(&self.res_raw(res, kind, name))
    }

    /// Başvurusu çözülmeden (önbellek anahtarı olarak nesne numarası gerekir)
    fn res_raw(&self, res: &Dict, kind: &str, name: &str) -> Obj {
        self.doc.file.of(res, kind).dict().map(|d| d.get(name).clone()).unwrap_or_default()
    }

    fn dash(&mut self, v: &[f32], shift: f32) {
        let ok = v.iter().all(|x| *x >= 0.0) && v.iter().sum::<f32>() > 0.0;
        self.ctx.st.dash = if ok { v.to_vec() } else { Vec::new() };
        self.ctx.st.shift = shift;
    }

    fn ext(&mut self, d: &Rc<Dict>) {
        let doc = self.doc;
        let f = &doc.file;
        for (k, v) in &d.0 {
            let v = f.get(v);
            let num = v.num();
            match (&**k, num) {
                ("LW", Some(x)) => self.gs.width = x,
                ("LC", Some(x)) => self.ctx.st.cap = cap(x),
                ("LJ", Some(x)) => self.ctx.st.join = cap(x),
                ("ML", Some(x)) => self.ctx.st.miter = x.max(1.0),
                ("CA", Some(x)) => self.gs.stroke_a = x.clamp(0.0, 1.0),
                ("ca", Some(x)) => self.gs.fill_a = x.clamp(0.0, 1.0),
                ("D", _) => {
                    if let [a, b] = v.arr() {
                        self.dash(&f.nums(a), f.get(b).num().unwrap_or(0.0));
                    }
                }
                ("Font", _) => {
                    if let [a, b] = v.arr() {
                        self.gs.font = doc.font(a);
                        self.gs.size = f.get(b).num().unwrap_or(0.0);
                    }
                }
                ("BM", _) => {
                    let one = |o: &Obj| mode(f.get(o).name()?);
                    self.ctx.st.mode = if let Obj::Arr(a) = &v { a.iter().find_map(one) } else { one(&v) }.unwrap_or(Mode::Over);
                    // Beyaz kâğıtta bunların sonucu boş zemindekiyle aynıdır
                    self.blends |= !matches!(self.ctx.st.mode, Mode::Over | Mode::Multiply | Mode::Darken);
                }
                ("TR" | "TR2", _) => {
                    // `TR2` varsa `TR` geçersizdir
                    if k.len() == 3 || !d.has("TR2") {
                        self.gs.curve = self.curve(&v);
                    }
                }
                ("SMask", _) => {
                    self.ctx.st.soft = v.dict().filter(|_| self.paint).and_then(|m| self.soft_mask(m));
                }
                _ => {}
            }
        }
    }

    fn curve(&self, o: &Obj) -> Option<Rc<[[u8; 256]; 3]>> {
        let f = &self.doc.file;
        let table = |o: &Obj| -> Option<[u8; 256]> {
            let t = Func::new(f, o)?;
            Some(core::array::from_fn(|i| (t.call(&[i as f32 / 255.0]).first().copied().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0 + 0.5) as u8))
        };
        if o.name().is_some() {
            return None;
        }
        Some(Rc::new(match o.arr() {
            [r, g, b, ..] => [table(r)?, table(g)?, table(b)?],
            _ => [table(o)?; 3],
        }))
    }

    fn set_color(&mut self, line: bool, c: Color) {
        if !self.locked {
            *(if line { &mut self.gs.stroke } else { &mut self.gs.fill }) = c;
        }
    }

    fn plain_color(&mut self, line: bool, s: Space, v: &[f32]) {
        if v.is_empty() {
            return;
        }
        let rgb = s.color(v);
        self.set_color(line, Color { space: Rc::new(s), rgb, pattern: None });
    }

    // ─────────────────────────────── Boyama ───────────────────────────────

    /// Rengin boyası; `None`: iz bırakmaz
    fn ink(&mut self, line: bool) -> Option<Ink> {
        let c = if line { self.gs.stroke.clone() } else { self.gs.fill.clone() };
        if let Some(p) = &c.pattern {
            let id = if let Obj::Ref(n, _) = p { *n } else { 0 };
            let key = (id, c.rgb, self.base.0.map(|v| (v * 64.0) as i32));
            if id != 0
                && let Some(i) = self.patterns.get(&key)
            {
                return Some(i.clone());
            }
            let i = self.pattern(&self.doc.file.get(p), c.rgb)?;
            if self.patterns.len() > 200 {
                self.patterns.clear();
            }
            self.patterns.insert(key, i.clone());
            return Some(i);
        }
        (!c.space.silent()).then_some(Ink::Color(bend(&self.gs.curve, c.rgb)))
    }

    fn finish(&mut self, path: &mut Path, fill: Option<bool>, line: bool) {
        if self.paint {
            let hidden = self.hidden();
            if let Some(even_odd) = fill
                && !hidden
                && let Some(ink) = self.ink(false)
            {
                self.ctx.st.fill = ink;
                self.ctx.st.alpha = self.gs.fill_a;
                self.ctx.fill(&mut self.img, 0, even_odd);
            }
            if line && !hidden {
                self.stroke(0);
            }
            if let Some(even_odd) = path.clip.take() {
                self.ctx.clip(&self.img, 0, even_odd);
            }
        }
        path.clip = None;
        self.ctx.begin(0);
    }

    fn stroke(&mut self, slot: usize) {
        let Some(ink) = self.ink(true) else { return };
        self.ctx.st.stroke = ink;
        self.ctx.st.alpha = self.gs.stroke_a;
        // En ince çizgi bir pikseldir. Eşit olmayan ölçekte kalem elipstir ve
        // yalnızca bir pikselden dar kalan ekseni genişletilir.
        let m = self.ctx.st.m;
        let [a, b, c, d, ..] = m.0;
        let t = 0.5 * libm::atan2f(2.0 * (a * c + b * d), a * a + b * b - c * c - d * d);
        let (s, k) = (libm::sinf(t), libm::cosf(t));
        let long = libm::hypotf(a * k + c * s, b * k + d * s).max(1e-6);
        let short = libm::hypotf(c * k - a * s, d * k - b * s).max(1e-6);
        let w = if self.gs.width > 0.0 { self.gs.width } else { 1.0 / long.max(short) };
        let (p, q) = ((1.0 / (w * long)).max(1.0), (1.0 / (w * short)).max(1.0));
        self.ctx.st.width = w;
        if p == 1.0 && q == 1.0 {
            return self.ctx.stroke(&mut self.img, slot);
        }
        let cross = (p - q) * k * s;
        self.ctx.st.m = m.then(Matrix([p * k * k + q * s * s, cross, cross, p * s * s + q * k * k, 0.0, 0.0]));
        // Kesik çizginin boyları kalemle birlikte büyümesin
        let grow = libm::sqrtf(p * q);
        let (dash, shift) = (self.ctx.st.dash.clone(), self.ctx.st.shift);
        self.ctx.st.dash.iter_mut().for_each(|v| *v /= grow);
        self.ctx.st.shift /= grow;
        self.ctx.stroke(&mut self.img, slot);
        (self.ctx.st.m, self.ctx.st.dash, self.ctx.st.shift) = (m, dash, shift);
    }

    /// Kırpma alanının tamamını boyar.
    pub fn flood(&mut self, ink: Ink, alpha: f32) {
        let m = self.ctx.st.m;
        self.ctx.st.m = Matrix::ID;
        self.ctx.st.fill = ink;
        self.ctx.st.alpha = alpha;
        let [x0, y0, x1, y1] = self.ctx.clip_box(&self.img);
        self.ctx.fill_rect(&mut self.img, x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32);
        self.ctx.st.m = m;
    }

    // ─────────────────────────────── Desenler ───────────────────────────────

    fn pattern(&mut self, o: &Obj, rgb: u32) -> Option<Ink> {
        let doc = self.doc;
        let f = &doc.file;
        let d = o.dict()?.clone();
        let m = matrix(&f.nums(d.get("Matrix")));
        let m = self.base.then(m);
        if f.of(&d, "PatternType").int() == Some(2) {
            return shade::ink(doc, &f.of(&d, "Shading"), m, self.img.w, self.img.h, true, None);
        }
        let s = o.stream()?;
        if self.depth > 8 {
            return None;
        }
        let bbox = rect(&f.nums(d.get("BBox")))?;
        let step = |k: &str, d0: f32| f.of(&d, k).num().map(libm::fabsf).filter(|v| *v > 1e-3).unwrap_or(d0);
        let (xs, ys) = (step("XStep", bbox[2] - bbox[0]), step("YStep", bbox[3] - bbox[1]));
        let inv = m.inverse()?;
        let data = filter::data(f, s, false);
        let res = f.of(&d, "Resources").dict().cloned().unwrap_or_default();
        let plain = f.of(&d, "PaintType").int() == Some(2);
        let sub = |w, h, base: Matrix, shifts: &mut dyn Iterator<Item = (f32, f32)>| {
            let mut r = self.sub(w, h, 0, base);
            if plain {
                r.gs.fill.rgb = rgb;
                r.gs.stroke.rgb = rgb;
                r.locked = true;
            }
            for (x, y) in shifts {
                r.ctx.save();
                r.ctx.st.m = base.then(Matrix([1.0, 0.0, 0.0, 1.0, x, y]));
                r.base = r.ctx.st.m;
                r.ctx.begin(1);
                r.ctx.rect(1, bbox[0], bbox[1], bbox[2] - bbox[0], bbox[3] - bbox[1]);
                r.ctx.clip(&r.img, 1, false);
                r.run(&data, &res);
                r.ctx.restore();
            }
            r.img
        };
        // Sayfada görünen hücreler
        let (w, h) = (self.img.w as f32, self.img.h as f32);
        let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|p| inv.at(p));
        let span = |i: usize, b0: f32, b1: f32, s: f32| {
            let v = corners.map(|p| if i == 0 { p.0 } else { p.1 });
            let (lo, hi) = (v.iter().copied().fold(f32::MAX, f32::min), v.iter().copied().fold(f32::MIN, f32::max));
            (floor((lo - b1) / s) as i64 + 1, ceil((hi - b0) / s) as i64 - 1)
        };
        let ((i0, i1), (j0, j1)) = (span(0, bbox[0], bbox[2], xs), span(1, bbox[1], bbox[3], ys));
        let count = (i1 - i0 + 1).max(0).saturating_mul((j1 - j0 + 1).max(0));
        if count == 0 {
            return None;
        }
        if count <= 16 {
            let mut shifts = (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (i as f32 * xs, j as f32 * ys)));
            let img = sub(self.img.w, self.img.h, m, &mut shifts);
            let img = Rc::new(img);
            return Some(Ink::Each(Rc::new(move |x, y| img.px[(y * img.w + x) as usize])));
        }
        // Tek hücre çizilip yinelenir; boyu tam piksele yuvarlanır
        let k = m.0;
        let (pw, ph) = (xs * libm::hypotf(k[0], k[1]), ys * libm::hypotf(k[2], k[3]));
        let (cw, ch) = ((pw + 0.5).clamp(1.0, 4000.0) as i32, (ph + 0.5).clamp(1.0, 4000.0) as i32);
        let to = Matrix([cw as f32 / xs, 0.0, 0.0, ch as f32 / ys, -bbox[0] * cw as f32 / xs, -bbox[1] * ch as f32 / ys]);
        let over = |b0: f32, b1: f32, s: f32| (ceil((b1 - b0) / s - 0.001) as i32 - 1).clamp(0, 6);
        let (ox, oy) = (over(bbox[0], bbox[2], xs), over(bbox[1], bbox[3], ys));
        let mut shifts = (-oy..=0).flat_map(|j| (-ox..=0).map(move |i| (i as f32 * xs, j as f32 * ys)));
        let img = Rc::new(sub(cw, ch, to, &mut shifts));
        let (x0, y0) = (bbox[0], bbox[1]);
        Some(Ink::Each(Rc::new(move |x, y| {
            let (u, v) = inv.at((x as f32 + 0.5, y as f32 + 0.5));
            let (u, v) = ((u - x0) / xs, (v - y0) / ys);
            let (u, v) = (((u - floor(u)) * cw as f32) as i32, ((v - floor(v)) * ch as f32) as i32);
            img.px[(v.min(ch - 1) * cw + u.min(cw - 1)) as usize]
        })))
    }

    // ─────────────────────────────── Nesneler ───────────────────────────────

    fn object(&mut self, s: &Rc<Stream>, res: &Rc<Dict>) {
        let f = &self.doc.file;
        if s.dict.has("OC") && !self.doc.shown(s.dict.get("OC")) {
            return;
        }
        match f.of(&s.dict, "Subtype").name() {
            Some("Image") => {
                if !self.hidden() {
                    self.image(s, res);
                }
            }
            Some("Form") | None => self.form(s, res),
            _ => {}
        }
    }

    pub fn form(&mut self, s: &Rc<Stream>, res: &Rc<Dict>) {
        if self.depth > 20 {
            return;
        }
        let f = &self.doc.file;
        let d = &s.dict;
        let data = filter::data(f, s, false);
        let own = f.of(d, "Resources").dict().cloned().unwrap_or_else(|| res.clone());
        self.save();
        let base = self.base;
        self.ctx.st.m = self.ctx.st.m.then(matrix(&f.nums(d.get("Matrix"))));
        self.base = self.ctx.st.m;
        if self.paint
            && let Some(b) = rect(&f.nums(d.get("BBox")))
        {
            self.ctx.begin(1);
            self.ctx.rect(1, b[0], b[1], b[2] - b[0], b[3] - b[1]);
            self.ctx.clip(&self.img, 1, false);
        }
        let group = f.of(d, "Group");
        let group = group.dict().filter(|g| f.of(g, "S").is_name("Transparency"));
        let st = &self.ctx.st;
        let layer = self.paint
            && group.is_some_and(|g| self.gs.fill_a < 1.0 || st.mode != Mode::Over || st.soft.is_some() || f.of(g, "I").bool() == Some(true) || f.of(g, "K").bool() == Some(true));
        let outer = core::mem::take(&mut self.text_clip);
        let (tm, tlm) = (self.tm, self.tlm);
        if layer {
            // Yalıtılmamış grubun içi zemine karışır: zeminin kopyası üstüne
            // çizilip sonuç grubun saydamlığı kadar geri aktarılır
            let through = self.ctx.st.mode == Mode::Over && group.is_some_and(|g| f.of(g, "I").bool() != Some(true));
            let copy = if through { self.img.clone() } else { Image::new(self.img.w, self.img.h, 0) };
            let under = core::mem::replace(&mut self.img, copy);
            self.save();
            let st = &mut self.ctx.st;
            (st.mode, st.soft) = (Mode::Over, None);
            self.ctx.loosen_clip();
            (self.gs.fill_a, self.gs.stroke_a) = (1.0, 1.0);
            self.run(&data, &own);
            self.restore();
            let top = Rc::new(core::mem::replace(&mut self.img, under));
            if through {
                self.ctx.mix(&mut self.img, &top, self.gs.fill_a);
            } else {
                let w = top.w;
                self.flood(Ink::Each(Rc::new(move |x, y| top.px[(y * w + x) as usize])), self.gs.fill_a);
            }
        } else {
            self.run(&data, &own);
        }
        (self.tm, self.tlm) = (tm, tlm);
        self.text_clip = outer;
        self.base = base;
        self.restore();
    }

    fn soft_mask(&mut self, d: &Rc<Dict>) -> Option<Rc<Vec<u8>>> {
        let f = &self.doc.file;
        let g = f.of(d, "G");
        let g = g.stream()?;
        if self.depth > 10 {
            return None;
        }
        let light = f.of(d, "S").is_name("Luminosity");
        let mut back = 0;
        if light {
            back = 0xff00_0000;
            let v = f.nums(d.get("BC"));
            let group = f.of(&g.dict, "Group");
            if let Some(space) = group.dict().and_then(|g| Space::new(f, g.get("CS"), None))
                && !v.is_empty()
            {
                back = space.color(&v);
            }
        }
        let mut r = self.sub(self.img.w, self.img.h, back, self.ctx.st.m);
        // Grup kendi başına çizilir: içindeki saydamlık zemine karışır
        r.form(&strip_group(g), &Rc::new(Dict::default()));
        self.stopped |= r.stopped;
        let tr = Func::new(f, d.get("TR")).filter(|_| !f.of(d, "TR").is_name("Identity"));
        let table: Vec<u8> =
            (0..256).map(|i| tr.as_ref().map_or(i as u8, |t| (t.call(&[i as f32 / 255.0]).first().copied().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect();
        let out = r
            .img
            .px
            .iter()
            .map(|p| {
                let v = if light { ((p >> 16 & 255) * 77 + (p >> 8 & 255) * 151 + (p & 255) * 28 + 128) >> 8 } else { p >> 24 };
                table[v as usize]
            })
            .collect();
        Some(Rc::new(out))
    }

    fn image(&mut self, s: &Rc<Stream>, res: &Rc<Dict>) {
        let m = self.ctx.st.m;
        // Aygıttaki boy: çok büyük resimler okunurken küçültülür
        let size = (libm::hypotf(m.0[0], m.0[1]), libm::hypotf(m.0[2], m.0[3]));
        let spaces = self.doc.file.of(res, "ColorSpace");
        let Some(p) = picture::load(self.doc, s, size, spaces.dict().map(|d| &**d)) else { return };
        let mut pic = p.img;
        if self.gs.curve.is_some() && !p.stencil {
            pic.px.iter_mut().for_each(|p| *p = bend(&self.gs.curve, *p));
        }
        self.save();
        self.ctx.st.alpha = self.gs.fill_a;
        // Eksenlere paralelse piksellere oturt: şeritlere bölünmüş resimlerde dikiş görünmez
        let k = m.0;
        let near = |v: f32| libm::fabsf(v) < 0.01;
        let snap = |o: f32, d: f32| {
            let (a, b) = (o.min(o + d), o.max(o + d));
            let (a, b) = (floor(a + 0.01), ceil(b - 0.01).max(floor(a + 0.01) + 1.0));
            if d < 0.0 { (b, a - b) } else { (a, b - a) }
        };
        let to = if near(k[1]) && near(k[2]) {
            let ((x, w), (y, h)) = (snap(k[4], k[0]), snap(k[5], k[3]));
            Matrix([w, 0.0, 0.0, h, x, y])
        } else if near(k[0]) && near(k[3]) {
            let ((x, w), (y, h)) = (snap(k[4], k[2]), snap(k[5], k[1]));
            Matrix([0.0, h, w, 0.0, x, y])
        } else {
            m
        };
        let (w, h) = (pic.w as f32, pic.h as f32);
        self.ctx.st.m = to.then(Matrix([1.0 / w, 0.0, 0.0, -1.0 / h, 0.0, 1.0]));
        // Çok büyütülen küçük resimlerin pikselleri belirgin kalır
        self.ctx.st.smooth = p.smooth || size.0 / w < 4.0 && size.1 / h < 4.0;
        let (src, dst) = ([0.0, 0.0, w, h], [0.0, 0.0, w, h]);
        if p.stencil {
            match self.ink(false) {
                Some(Ink::Color(c)) => {
                    for v in &mut pic.px {
                        *v = *v & 0xff00_0000 | c & 0xff_ffff;
                    }
                    self.ctx.image(&mut self.img, &pic, src, dst);
                }
                Some(ink) => {
                    // Desenle doldurulan şablon: önce maskesi çıkarılır
                    let mut mask = Image::new(self.img.w, self.img.h, 0);
                    let st = (self.ctx.st.alpha, self.ctx.st.mode, self.ctx.st.soft.take());
                    (self.ctx.st.alpha, self.ctx.st.mode) = (1.0, Mode::Over);
                    self.ctx.image(&mut mask, &pic, src, dst);
                    (self.ctx.st.alpha, self.ctx.st.mode) = (st.0, st.1);
                    self.ctx.st.soft = Some(Rc::new(mask.px.iter().enumerate().map(|(i, p)| ((p >> 24) * st.2.as_ref().map_or(255, |s| s[i] as u32) / 255) as u8).collect()));
                    self.flood(ink, self.gs.fill_a);
                }
                None => {}
            }
        } else {
            self.ctx.image(&mut self.img, &pic, src, dst);
        }
        self.restore();
    }

    /// Akışın içine yazılmış resim: `BI … ID <veri> EI`
    fn inline(&mut self, l: &mut Lexer, res: &Rc<Dict>) {
        let mut d: Vec<(Rc<str>, Obj)> = Vec::new();
        loop {
            match l.token() {
                Tok::Name(k) => {
                    let Ok(v) = l.object(false, 0) else { break };
                    let k: Rc<str> = match &*k {
                        "BPC" => "BitsPerComponent".into(),
                        "CS" => "ColorSpace".into(),
                        "D" => "Decode".into(),
                        "DP" => "DecodeParms".into(),
                        "F" => "Filter".into(),
                        "H" => "Height".into(),
                        "IM" => "ImageMask".into(),
                        "I" => "Interpolate".into(),
                        "W" => "Width".into(),
                        _ => k,
                    };
                    d.push((k, v));
                }
                Tok::Word(a, b) if &l.d[a..b] == b"ID" => break,
                Tok::End => return,
                _ => {}
            }
        }
        l.p += if l.d.get(l.p..l.p + 2) == Some(b"\r\n") { 2 } else { 1 };
        let dict = Dict(d);
        let from = l.p.min(l.d.len());
        let spaces = self.doc.file.of(res, "ColorSpace");
        // Süzgeçsizse boyu bellidir; yoksa `EI` aranır
        let mut at = from;
        if !dict.has("Filter") {
            at = (from + picture::raw_len(self.doc, &dict, spaces.dict().map(|d| &**d))).min(l.d.len());
        }
        let mut end = l.d.len();
        while let Some(p) = super::object::find(l.d, b"EI", at) {
            at = p + 1;
            let after = &l.d[(p + 2).min(l.d.len())..(p + 12).min(l.d.len())];
            let text = after.iter().all(|c| matches!(c, 9 | 10 | 13 | 32..=126 | 0));
            if (p == from || is_space(l.d[p - 1]) || !dict.has("Filter")) && after.first().is_none_or(|c| is_space(*c)) && text {
                end = p;
                break;
            }
        }
        let s = Rc::new(Stream { dict: Rc::new(dict), body: Body::Own(l.d[from..end.max(from)].to_vec()), id: (0, 0) });
        l.p = (end + 2).min(l.d.len());
        if !self.hidden() {
            self.image(&s, res);
        }
    }

    // ─────────────────────────────── Metin ───────────────────────────────

    fn next_line(&mut self, x: f32, y: f32) {
        self.tlm = self.tlm.then(Matrix([1.0, 0.0, 0.0, 1.0, x, y]));
        self.tm = self.tlm;
    }

    fn show(&mut self, s: &[u8], res: &Rc<Dict>) {
        let Some(font) = self.gs.font.clone() else { return };
        let vertical = font.vertical();
        let g = &self.gs;
        let (size, th, tc, tw, rise, mode) = (g.size, g.th, g.tc, g.tw, g.rise, g.mode);
        let hidden = self.hidden();
        let three = font.procs().is_some();
        // Boyalar yazının başında bir kez hazırlanır
        let fills = matches!(mode, 0 | 2 | 4 | 6);
        let lines = matches!(mode, 1 | 2 | 5 | 6);
        let mut visible = false;
        if !hidden && fills && !three {
            if let Some(ink) = self.ink(false) {
                self.ctx.st.fill = ink;
                visible = true;
            }
            self.ctx.st.alpha = self.gs.fill_a;
        }
        for c in font.decode(s) {
            let mut trm = self.ctx.st.m.then(self.tm).then(Matrix([size * th, 0.0, 0.0, size, 0.0, rise]));
            if let Some((x, y)) = c.shift {
                trm = trm.then(Matrix([1.0, 0.0, 0.0, 1.0, -x, -y]));
            }
            if let Some(v) = &mut self.letters
                && !self.marks.iter().any(|m| *m)
            {
                let t = font.text(c.code, c.glyph);
                let zero = trm.at((0.0, 0.0));
                let vec = |p: Pt| (p.0 - zero.0, p.1 - zero.1);
                let end = if vertical { vec(trm.at((0.0, c.w))) } else { vec(trm.at((c.w, 0.0))) };
                v.push(Letter { text: t, at: zero, go: end, up: vec(trm.at((0.0, 1.0))) });
            }
            if !hidden && mode != 3 {
                if three {
                    self.proc_glyph(&font, c.code, trm, res);
                } else {
                    self.glyph(&font, c.glyph, c.w, trm, visible, lines, mode >= 4);
                }
            }
            let mut d = c.w * size + tc;
            if c.bytes == 1 && c.code == 32 {
                d += tw;
            }
            self.tm = self.tm.then(Matrix([1.0, 0.0, 0.0, 1.0, if vertical { 0.0 } else { d * th }, if vertical { d } else { 0.0 }]));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn glyph(&mut self, font: &Rc<Font>, g: u32, w: f32, m: Matrix, fill: bool, line: bool, clip: bool) {
        let (x, y) = (m.0[4], m.0[5]);
        if !(libm::fabsf(x) < 1e5 && libm::fabsf(y) < 1e5) {
            return;
        }
        let place = |dx: f32, dy: f32| -> Vec<Vec<Pt>> {
            let k = Matrix([m.0[0], m.0[1], m.0[2], m.0[3], dx, dy]);
            font.outline(g, w).into_iter().map(|c| c.into_iter().map(|p| k.at(p)).collect()).collect()
        };
        if fill {
            let (ix, iy) = (floor(x), floor(y));
            let (sx, sy) = (((x - ix) * 4.0) as u8, ((y - iy) * 4.0) as u8);
            let key: GlyphKey = (font.id, g, [0, 1, 2, 3].map(|i| (m.0[i] * 256.0) as i32), sx | sy << 2);
            let mut cache = self.doc.glyphs.borrow_mut();
            if cache.len() > 4000 {
                cache.clear();
            }
            let b: Rc<Option<Bitmap>> = cache.entry(key).or_insert_with(|| Rc::new(cover(&place(sx as f32 / 4.0 + 0.125, sy as f32 / 4.0 + 0.125), 400))).clone();
            drop(cache);
            match &*b {
                Some(b) => self.ctx.stamp(&mut self.img, ix as i32, iy as i32, b),
                None => {
                    self.ctx.begin(1);
                    for p in place(x, y) {
                        self.ctx.push(1, p, true);
                    }
                    if !self.ctx.is_empty(1) {
                        self.ctx.fill(&mut self.img, 1, false);
                    }
                }
            }
        }
        if line {
            self.ctx.begin(1);
            for p in place(x, y) {
                self.ctx.push(1, p, true);
            }
            self.stroke(1);
            self.ctx.st.alpha = self.gs.fill_a;
        }
        if clip {
            self.text_clip.extend(place(x, y));
        }
    }

    fn proc_glyph(&mut self, font: &Rc<Font>, c: u32, m: Matrix, res: &Rc<Dict>) {
        let Some((procs, fm, own)) = font.procs() else { return };
        let Some(name) = font.name(c) else { return };
        let f = &self.doc.file;
        let Obj::Stream(s) = f.of(procs, name) else { return };
        let data = self.doc.proc_data(&s);
        let res = own.clone().unwrap_or_else(|| res.clone());
        self.save();
        let (tm, tlm, locked, base) = (self.tm, self.tlm, self.locked, self.base);
        self.ctx.st.m = m.then(Matrix(*fm));
        // Glifin içindeki yazılar bu satıra katılmaz
        let letters = self.letters.take();
        self.gs.mode = 0;
        self.run(&data, &res);
        self.letters = letters;
        (self.tm, self.tlm, self.locked, self.base) = (tm, tlm, locked, base);
        self.restore();
    }
}

fn bend(t: &Option<Rc<[[u8; 256]; 3]>>, c: u32) -> u32 {
    let Some(t) = t else { return c };
    let k = |i: usize, s: u32| (t[i][(c >> s & 255) as usize] as u32) << s;
    c & 0xff00_0000 | k(0, 16) | k(1, 8) | k(2, 0)
}

#[derive(Default)]
struct Path {
    /// Kullanıcı birimindeki son nokta
    at: Pt,
    /// Boyadıktan sonra kırpma; `true`: tek-çift kuralı
    clip: Option<bool>,
}

fn strip_group(s: &Rc<Stream>) -> Rc<Stream> {
    let d = Dict(s.dict.0.iter().filter(|k| &*k.0 != "Group").cloned().collect());
    let body = match &s.body {
        Body::At(a, n) => Body::At(*a, *n),
        Body::Own(v) => Body::Own(v.clone()),
    };
    Rc::new(Stream { dict: Rc::new(d), body, id: s.id })
}

fn cap(v: f32) -> Cap {
    match v as i32 {
        1 => Cap::Round,
        2 => Cap::Square,
        _ => Cap::Butt,
    }
}

fn mode(n: &str) -> Option<Mode> {
    Some(match n {
        "Normal" | "Compatible" => Mode::Over,
        "Multiply" => Mode::Multiply,
        "Screen" => Mode::Screen,
        "Overlay" => Mode::Overlay,
        "Darken" => Mode::Darken,
        "Lighten" => Mode::Lighten,
        "ColorDodge" => Mode::Dodge,
        "ColorBurn" => Mode::Burn,
        "HardLight" => Mode::HardLight,
        "SoftLight" => Mode::SoftLight,
        "Difference" => Mode::Difference,
        "Exclusion" => Mode::Exclusion,
        "Hue" => Mode::Hue,
        "Saturation" => Mode::Saturation,
        "Color" => Mode::Color,
        "Luminosity" => Mode::Luminosity,
        _ => return None,
    })
}

pub(super) fn matrix(v: &[f32]) -> Matrix {
    v.try_into().map_or(Matrix::ID, Matrix)
}

/// Köşeleri sıralanmış dikdörtgen
pub(super) fn rect(v: &[f32]) -> Option<[f32; 4]> {
    let [a, b, c, d] = v[..] else { return None };
    let r = [a.min(c), b.min(d), a.max(c), b.max(d)];
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

pub(super) fn corners(m: Matrix, r: [f32; 4]) -> [f32; 4] {
    let p = [(r[0], r[1]), (r[2], r[1]), (r[0], r[3]), (r[2], r[3])].map(|p| m.at(p));
    let f = |g: fn(f32, f32) -> f32, i: usize| p.iter().map(|q| if i == 0 { q.0 } else { q.1 }).reduce(g).unwrap();
    [f(f32::min, 0), f(f32::min, 1), f(f32::max, 0), f(f32::max, 1)]
}
