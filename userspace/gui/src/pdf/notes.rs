//! Notlar ve form alanları: hazır görünümü olanlar çizilir, olmayanlara
//! özelliklerinden bir görünüm üretilir.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use super::font::Font;
use super::object::{Dict, Lexer, Obj, Tok};
use super::render::{Render, corners, matrix, rect};
use super::{Doc, Page, string};
use crate::svg::Matrix;

/// Üretilen görünüm: sayfa koordinatlarında bir içerik akışı
struct Made {
    data: Vec<u8>,
    alpha: f32,
    multiply: bool,
    font: Obj,
}

impl Doc {
    pub(super) fn notes(&self, r: &mut Render, p: &Page, base: Matrix) {
        let f = &self.file;
        for a in f.of(&p.dict, "Annots").arr() {
            let a = f.get(a);
            let Some(a) = a.dict() else { continue };
            let flags = f.of(a, "F").int().unwrap_or(0);
            if flags & (2 | 32) != 0 || f.of(a, "Subtype").is_name("Popup") || a.has("OC") && !self.shown(a.get("OC")) {
                continue;
            }
            // Dönmeyen notlar sayfanın dönüşünden sol üst köşeleri çevresinde kurtulur
            let mut base = base;
            let nums = f.nums(a.get("Rect"));
            if flags & 16 != 0
                && p.rotate != 0
                && let Some(b) = rect(&nums)
            {
                let (s, c) = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][p.rotate as usize & 3];
                let (x, y) = (b[0], b[3]);
                base = base.then(Matrix([c, s, -s, c, x - c * x + s * y, y - s * x - c * y]));
            }
            let ap = f.of(a, "AP");
            let mut n = ap.dict().map(|d| f.of(d, "N")).unwrap_or_default();
            if let Obj::Dict(d) = &n {
                n = f.of(a, "AS").name().map(|s| f.of(d, s)).unwrap_or_default();
            }
            let Some(s) = n.stream() else {
                if ap.is_null()
                    && let Some(m) = self.make(a)
                {
                    let gs = [("ca", Obj::Num(m.alpha as f64)), ("CA", Obj::Num(m.alpha as f64)), ("BM", Obj::Name(if m.multiply { "Multiply" } else { "Normal" }.into()))];
                    let res = dict([("ExtGState", dict([("G", dict(gs))])), ("Font", dict([("F", m.font)]))]);
                    r.ctx.st.m = base;
                    r.save();
                    r.run(&m.data, res.dict().unwrap());
                    r.restore();
                }
                continue;
            };
            let (Some(area), Some(bbox)) = (rect(&nums), rect(&f.nums(s.dict.get("BBox")))) else { continue };
            let b = corners(matrix(&f.nums(s.dict.get("Matrix"))), bbox);
            if b[2] <= b[0] || b[3] <= b[1] {
                continue;
            }
            let (kx, ky) = ((area[2] - area[0]) / (b[2] - b[0]), (area[3] - area[1]) / (b[3] - b[1]));
            r.ctx.st.m = base.then(Matrix([kx, 0.0, 0.0, ky, area[0] - b[0] * kx, area[1] - b[1] * ky]));
            r.form(s, &p.res);
        }
        r.ctx.st.m = base;
    }

    fn make(&self, a: &Rc<Dict>) -> Option<Made> {
        let f = &self.file;
        let area = f.nums(a.get("Rect"));
        let kind = f.of(a, "Subtype");
        let kind = kind.name()?;
        // Yeri noktalarından belli olanların dikdörtgeni boş olabilir
        let area = match rect(&area) {
            None if matches!(kind, "Line" | "PolyLine" | "Polygon" | "Ink") => [0.0; 4],
            r => r?,
        };
        let color = |k: &str, line: bool| paint(&f.nums(a.get(k)), line);
        let border = f.nums(a.get("Border"));
        let style = f.of(a, "BS");
        let given = !border.is_empty() || !style.is_null();
        let mut width = border.get(2).copied().unwrap_or(1.0);
        let mut dash = f.of(a, "Border").arr().get(3).map(|o| f.nums(o)).unwrap_or_default();
        if let Some(b) = style.dict() {
            width = f.of(b, "W").num().unwrap_or(1.0);
            if f.of(b, "S").is_name("D") {
                dash = f.nums(b.get("D"));
                if dash.is_empty() {
                    dash.push(3.0);
                }
            }
        }
        let mut o = String::from("/G gs ");
        let mut alpha = f.of(a, "CA").num().unwrap_or(1.0);
        let mut multiply = false;
        let mut font = Obj::Null;
        let dashes: String = dash.iter().map(|v| format!("{v} ")).collect();
        let _ = write!(o, "{width} w [{dashes}] 0 d ");
        // Köşeler: sol üst, sağ üst, sol alt, sağ alt
        let quads = || {
            let q = f.nums(a.get("QuadPoints"));
            if q.len() < 8 {
                alloc::vec![[area[0], area[3], area[2], area[3], area[0], area[1], area[2], area[1]]]
            } else {
                q.chunks_exact(8).map(|c| c.try_into().unwrap()).collect::<Vec<[f32; 8]>>()
            }
        };
        let line = color("C", true);
        let fill = color("IC", false);
        let points = |v: &[f32], o: &mut String| {
            for (i, p) in v.chunks_exact(2).enumerate() {
                let _ = write!(o, "{} {} {} ", p[0], p[1], if i == 0 { 'm' } else { 'l' });
            }
        };
        // Doldurma ve çizgi işleci
        let how = |fill: bool, line: bool| match (fill, line) {
            (true, true) => "B ",
            (true, false) => "f ",
            (false, true) => "S ",
            _ => "n ",
        };
        match kind {
            "Highlight" => {
                o += &color("C", false).unwrap_or("1 1 0 rg ".into());
                for q in quads() {
                    // Uçlar hafifçe yuvarlanır
                    let r = ((q[1] - q[5]).abs() + (q[0] - q[4]).abs()) * 0.12;
                    let _ = write!(o, "{} {} m {} {} l {} {} {} {} {} {} c ", q[0], q[1], q[2], q[3], q[2] + r, q[3], q[6] + r, q[7], q[6], q[7]);
                    let _ = write!(o, "{} {} l {} {} {} {} {} {} c f ", q[4], q[5], q[4] - r, q[5], q[0] - r, q[1], q[0], q[1]);
                }
                multiply = true;
            }
            "Underline" | "StrikeOut" | "Squiggly" => {
                o += &line.unwrap_or("0 G ".into());
                for q in quads() {
                    let t = if kind == "StrikeOut" { 0.45 } else { 0.08 };
                    let mix = |i: usize| (q[4 + i] + (q[i] - q[4 + i]) * t, q[5 + i] + (q[1 + i] - q[5 + i]) * t);
                    let (p, e) = (mix(0), mix(2));
                    let high = libm::hypotf(q[0] - q[4], q[1] - q[5]);
                    let _ = write!(o, "{} w {} {} m ", (high * 0.06).max(0.5), p.0, p.1);
                    if kind == "Squiggly" {
                        let long = libm::hypotf(e.0 - p.0, e.1 - p.1);
                        let n = ((long / (high * 0.12).max(1.0)) as usize).clamp(1, 2000);
                        for i in 1..n {
                            let (t, s) = (i as f32 / n as f32, if i % 2 == 1 { high * 0.1 } else { 0.0 });
                            let _ = write!(o, "{} {} l ", p.0 + (e.0 - p.0) * t, p.1 + (e.1 - p.1) * t + s);
                        }
                    }
                    let _ = write!(o, "{} {} l S ", e.0, e.1);
                }
            }
            "Square" | "Circle" => {
                let d = f.nums(a.get("RD"));
                let d: [f32; 4] = d.try_into().unwrap_or([0.0; 4]);
                let h = width / 2.0;
                let (x0, y0, x1, y1) = (area[0] + d[0] + h, area[1] + d[1] + h, area[2] - d[2] - h, area[3] - d[3] - h);
                let op = how(fill.is_some(), width > 0.0 && line.is_some());
                o += &line.unwrap_or_default();
                o += &fill.unwrap_or_default();
                if kind == "Square" {
                    let _ = write!(o, "{x0} {y0} {} {} re {op}", x1 - x0, y1 - y0);
                } else {
                    let (cx, cy, rx, ry) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0, (x1 - x0) / 2.0, (y1 - y0) / 2.0);
                    let (kx, ky) = (rx * 0.5523, ry * 0.5523);
                    let _ = write!(o, "{x1} {cy} m {x1} {} {} {y1} {cx} {y1} c {} {y1} {x0} {} {x0} {cy} c ", cy + ky, cx + kx, cx - kx, cy + ky);
                    let _ = write!(o, "{x0} {} {} {y0} {cx} {y0} c {} {y0} {x1} {} {x1} {cy} c h {op}", cy - ky, cx - kx, cx + kx, cy - ky);
                }
            }
            "Line" | "PolyLine" | "Polygon" => {
                let v = f.nums(a.get(if kind == "Line" { "L" } else { "Vertices" }));
                if v.len() < 4 {
                    return None;
                }
                let (stroke, closed) = (line.is_some(), kind == "Polygon");
                o += &line.unwrap_or_default();
                let inside = fill.clone().unwrap_or_default();
                o += &inside;
                points(&v, &mut o);
                o += if closed { "h " } else { "" };
                o += how(closed && fill.is_some(), stroke && width > 0.0);
                if !closed {
                    let ends = f.of(a, "LE");
                    let n = v.len() & !1;
                    let tips = [([v[2], v[3]], [v[0], v[1]]), ([v[n - 4], v[n - 3]], [v[n - 2], v[n - 1]])];
                    for (e, (from, to)) in ends.arr().iter().zip(tips) {
                        let e = f.get(e);
                        tip(&mut o, e.name().unwrap_or(""), from, to, width, fill.is_some());
                    }
                }
            }
            "Ink" => {
                o += &line.unwrap_or("0 G ".into());
                o += "1 J 1 j ";
                for l in f.of(a, "InkList").arr() {
                    points(&f.nums(l), &mut o);
                    o += "S ";
                }
            }
            "Link" => {
                if !given || width <= 0.0 {
                    return None;
                }
                o += &line.unwrap_or("0 G ".into());
                let h = width / 2.0;
                if style.dict().is_some_and(|b| f.of(b, "S").is_name("U")) {
                    let _ = write!(o, "{} {} m {} {} l S ", area[0], area[1] + h, area[2], area[1] + h);
                } else {
                    let _ = write!(o, "{} {} {} {} re S ", area[0] + h, area[1] + h, area[2] - area[0] - width, area[3] - area[1] - width);
                }
            }
            "Text" => {
                // Küçük not kâğıdı
                o += &color("C", false).unwrap_or("1 0.92 0.4 rg ".into());
                let (x, y) = (area[0], area[3]);
                let _ = write!(o, "0.3 G 0.8 w {} {} 18 -18 re B ", x + 1.0, y - 1.0);
                for i in 0..3 {
                    let _ = write!(o, "{} {} m {} {} l S ", x + 4.0, y - 6.0 - i as f32 * 4.0, x + 16.0, y - 6.0 - i as f32 * 4.0);
                }
            }
            "Widget" | "FreeText" => {
                let free = kind == "FreeText";
                let look = f.of(a, "MK");
                let look = look.dict().cloned().unwrap_or_default();
                let back = if free { color("C", false) } else { paint(&f.nums(look.get("BG")), false) };
                let edge = if free { None } else { paint(&f.nums(look.get("BC")), true) };
                let (w, h) = (area[2] - area[0], area[3] - area[1]);
                if let Some(b) = back {
                    let _ = write!(o, "{b}{} {} {w} {h} re f ", area[0], area[1]);
                }
                if let Some(b) = edge.filter(|_| width > 0.0) {
                    let _ = write!(o, "{b}{} {} {} {} re S ", area[0] + width / 2.0, area[1] + width / 2.0, w - width, h - width);
                }
                let kind = self.field(a, "FT");
                let button = kind.is_name("Btn");
                let text = if free {
                    f.of(a, "Contents")
                } else if button {
                    f.of(&look, "CA")
                } else {
                    self.field(a, "V")
                };
                // Düğmenin üstünde adı yazar; seçim kutularının `CA`'sı işaret kodudur
                let press = button && self.field(a, "Ff").int().unwrap_or(0) & 1 << 16 != 0;
                if free || press || kind.is_name("Tx") || kind.is_name("Ch") {
                    let text = match &text {
                        Obj::Arr(v) => v.first().map(|o| f.get(o)).unwrap_or_default(),
                        t => t.clone(),
                    };
                    if let Some(t) = text.str() {
                        // Seçim alanının değeri, gösterilen adı değil dışa verilen adıdır
                        let shown = self.field(a, "Opt").arr().iter().find_map(|o| match f.get(o).arr() {
                            [k, v] if f.get(k).str() == Some(t) => f.get(v).str().map(string),
                            _ => None,
                        });
                        font = self.write(a, &shown.unwrap_or_else(|| string(t)), area, width, free, &mut o).unwrap_or_default();
                    }
                }
            }
            _ => return None,
        }
        if !(0.0..=1.0).contains(&alpha) {
            alpha = 1.0;
        }
        Some(Made { data: o.into_bytes(), alpha, multiply, font })
    }

    /// Form alanının özelliği; üst alanlardan miras kalabilir
    fn field(&self, a: &Rc<Dict>, key: &str) -> Obj {
        let f = &self.file;
        let mut d = a.clone();
        for _ in 0..16 {
            if d.has(key) {
                return f.of(&d, key);
            }
            let Some(up) = f.of(&d, "Parent").dict().cloned() else { break };
            d = up;
        }
        let form = f.of(&self.root, "AcroForm");
        form.dict().map(|d| f.of(d, key)).unwrap_or_default()
    }

    /// Alanın yazısını ekler; kullanılan yazı tipini verir
    fn write(&self, a: &Rc<Dict>, text: &str, area: [f32; 4], width: f32, free: bool, o: &mut String) -> Option<Obj> {
        let f = &self.file;
        let look = self.field(a, "DA");
        let look = match &look {
            Obj::Str(s) => s.to_vec(),
            _ => b"/Helv 0 Tf 0 g".to_vec(),
        };
        let (mut name, mut size, mut color) = (String::from("Helv"), 0.0, String::new());
        let mut l = Lexer::new(&look, 0);
        let mut args: Vec<Obj> = Vec::new();
        loop {
            match l.object(false, 0) {
                Ok(v) => args.push(v),
                Err(Tok::Word(x, y)) => {
                    let nums: String = args.iter().filter_map(|v| v.num()).map(|v| format!("{v} ")).collect();
                    match &look[x..y] {
                        b"Tf" => {
                            name = args.first().and_then(|v| v.name()).unwrap_or("Helv").into();
                            size = args.get(1).and_then(|v| v.num()).unwrap_or(0.0);
                        }
                        b"g" | b"rg" | b"k" => color = format!("{nums}{} ", core::str::from_utf8(&look[x..y]).unwrap()),
                        _ => {}
                    }
                    args.clear();
                }
                Err(Tok::End) => break,
                Err(_) => {}
            }
        }
        let res = self.field(a, "DR");
        let own = res.dict().map(|d| f.of(d, "Font")).and_then(|d| d.dict().map(|d| d.get(&name).clone())).unwrap_or_default();
        let plain = || {
            let base = if name.starts_with("Ti") {
                "Times-Roman"
            } else if name.starts_with("Co") {
                "Courier"
            } else {
                "Helvetica"
            };
            let n = |s: &str| Obj::Name(s.into());
            dict([("Type", n("Font")), ("Subtype", n("Type1")), ("BaseFont", n(base)), ("Encoding", n("WinAnsiEncoding"))])
        };
        let own = if f.get(&own).dict().is_some() { own } else { plain() };
        let font = self.font(&own)?;
        let flags = self.field(a, "Ff").int().unwrap_or(0);
        let many = free || self.field(a, "FT").is_name("Tx") && flags & 1 << 12 != 0;
        if flags & 1 << 13 != 0 {
            return None; // parola alanı
        }
        let pad = width * 2.0 + 1.0;
        let (w, h) = (area[2] - area[0] - pad * 2.0, area[3] - area[1]);
        let long = |t: &[u8]| -> f32 { font.decode(t).iter().map(|c| c.w).sum() };
        if size <= 0.0 {
            size = if many { 12.0 } else { (h * 0.7).clamp(4.0, 12.0) };
            if !many {
                size = size.min(w / long(&font.encode(text)).max(0.1)).max(4.0);
            }
        }
        let mut lines: Vec<Vec<u8>> = Vec::new();
        for part in text.split(['\n', '\r']) {
            if !many {
                lines.push(font.encode(part));
                continue;
            }
            // Sözcük sözcük kaydırma
            let mut line = String::new();
            for word in part.split(' ') {
                let next = if line.is_empty() { String::from(word) } else { format!("{line} {word}") };
                if !line.is_empty() && long(&font.encode(&next)) * size > w {
                    lines.push(font.encode(&line));
                    line = word.into();
                } else {
                    line = next;
                }
            }
            lines.push(font.encode(&line));
        }
        let button = self.field(a, "FT").is_name("Btn");
        let side = if button { 1 } else { self.field(a, "Q").int().unwrap_or(0) };
        let comb = self.field(a, "MaxLen").int().filter(|n| flags & 1 << 24 != 0 && *n > 0 && !many);
        let _ = write!(o, "{} {} {} {} re W n {color}BT /F {size} Tf ", area[0] + width, area[1] + width, w + pad * 2.0 - width * 2.0, h - width * 2.0);
        let mut y = if many { area[3] - pad - size } else { area[1] + (h - size * 0.72) / 2.0 };
        for l in &lines {
            let room = w - long(l) * size;
            let x = area[0]
                + pad
                + if side == 1 {
                    room / 2.0
                } else if side == 2 {
                    room
                } else {
                    0.0
                };
            if let Some(n) = comb {
                let cell = (area[2] - area[0]) / n as f32;
                for (i, c) in l.iter().enumerate() {
                    let c = [*c];
                    let x = area[0] + cell * i as f32 + (cell - long(&c) * size) / 2.0;
                    let _ = write!(o, "1 0 0 1 {x} {y} Tm {} Tj ", hex(&c));
                }
            } else {
                let _ = write!(o, "1 0 0 1 {x} {y} Tm {} Tj ", hex(l));
            }
            y -= size * 1.15;
        }
        *o += "ET ";
        Some(own)
    }
}

impl Font {
    /// Metni yazı tipinin kodlarına çevirir; karşılığı olmayan harfler atlanır.
    fn encode(&self, t: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for c in t.chars() {
            let c = if c == '\t' { ' ' } else { c };
            let is = |k: u32| {
                let t = self.text(k, k);
                let mut i = t.chars();
                i.next() == Some(c) && i.next().is_none()
            };
            if self.composite() {
                if let Some(k) = (0..65536).find(|k| is(*k)) {
                    out.extend((k as u16).to_be_bytes());
                }
            } else if (c as u32) < 128 && is(c as u32) {
                out.push(c as u8);
            } else if let Some(k) = (0..256).find(|k| is(*k)) {
                out.push(k as u8);
            }
        }
        out
    }
}

fn hex(d: &[u8]) -> String {
    let mut s = String::from("<");
    for b in d {
        let _ = write!(s, "{b:02x}");
    }
    s.push('>');
    s
}

/// Renk dizisi → işleç; boş dizi renksizdir
fn paint(v: &[f32], line: bool) -> Option<String> {
    let op = match (v.len(), line) {
        (1, false) => "g",
        (1, true) => "G",
        (3, false) => "rg",
        (3, true) => "RG",
        (4, false) => "k",
        (4, true) => "K",
        _ => return None,
    };
    let v: String = v.iter().map(|v| format!("{v} ")).collect();
    Some(format!("{v}{op} "))
}

/// Çizgi ucu: ok, daire, kare, baklava
fn tip(o: &mut String, kind: &str, from: [f32; 2], to: [f32; 2], width: f32, filled: bool) {
    let long = libm::hypotf(to[0] - from[0], to[1] - from[1]).max(1e-3);
    let d = [(to[0] - from[0]) / long, (to[1] - from[1]) / long];
    let k = width.max(1.0) * 4.5;
    let at = |a: f32, b: f32| (to[0] + d[0] * a * k - d[1] * b * k, to[1] + d[1] * a * k + d[0] * b * k);
    let shape: &[(f32, f32)] = match kind {
        "OpenArrow" | "ClosedArrow" => &[(-1.7, 1.0), (0.0, 0.0), (-1.7, -1.0)],
        "ROpenArrow" | "RClosedArrow" => &[(1.7, 1.0), (0.0, 0.0), (1.7, -1.0)],
        "Square" => &[(-0.6, -0.6), (0.6, -0.6), (0.6, 0.6), (-0.6, 0.6)],
        "Diamond" => &[(-0.8, 0.0), (0.0, 0.8), (0.8, 0.0), (0.0, -0.8)],
        "Circle" => &[(0.6, 0.0), (0.42, 0.42), (0.0, 0.6), (-0.42, 0.42), (-0.6, 0.0), (-0.42, -0.42), (0.0, -0.6), (0.42, -0.42)],
        "Butt" => &[(0.0, -0.8), (0.0, 0.8)],
        "Slash" => &[(-0.4, -0.8), (0.4, 0.8)],
        _ => return,
    };
    for (i, p) in shape.iter().enumerate() {
        let p = at(p.0, p.1);
        let _ = write!(o, "{} {} {} ", p.0, p.1, if i == 0 { 'm' } else { 'l' });
    }
    *o += match kind {
        "OpenArrow" | "ROpenArrow" | "Butt" | "Slash" => "[] 0 d S ",
        _ if filled => "[] 0 d b ",
        _ => "[] 0 d s ",
    };
}

fn dict<const N: usize>(v: [(&str, Obj); N]) -> Obj {
    Obj::Dict(Rc::new(Dict(v.into_iter().map(|(k, v)| (k.into(), v)).collect())))
}
