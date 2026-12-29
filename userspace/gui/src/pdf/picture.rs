//! Resim nesneleri: örneklerin çözülmesi, renk uzayı, maskeler.

use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;

use super::Doc;
use super::color::Space;
use super::filter::{self, Pic};
use super::object::{Dict, Obj, Stream};
use super::{fax, jbig2, jpx};
use crate::image::Image;
use crate::jpeg;

pub struct Loaded {
    pub img: Image,
    /// Yalnızca biçim: rengi dolgudan gelir
    pub stencil: bool,
    pub smooth: bool,
}

/// Çözülmüş ham örnekler, satırlar bayta hizalı
struct Raw {
    w: usize,
    h: usize,
    n: usize,
    bits: usize,
    data: Vec<u8>,
    /// Dosyanın kendi renk bilgisi (JPEG 2000)
    space: Option<Rc<Space>>,
    /// Resmin içindeki saydamlık
    alpha: Option<Vec<u8>>,
}

fn key(d: &Dict, a: &str, b: &str) -> Obj {
    if d.has(a) { d.get(a).clone() } else { d.get(b).clone() }
}

fn space_of(doc: &Doc, d: &Dict, res: Option<&Dict>) -> Option<Rc<Space>> {
    let o = key(d, "ColorSpace", "CS");
    if o.is_null() { None } else { Space::new(&doc.file, &o, res) }
}

/// Süzgeçsiz bir resmin bayt sayısı
pub fn raw_len(doc: &Doc, d: &Dict, res: Option<&Dict>) -> usize {
    let int = |a, b| doc.file.get(&key(d, a, b)).int().unwrap_or(0).clamp(0, 1 << 20) as usize;
    let stencil = doc.file.of(d, "ImageMask").bool() == Some(true);
    let bits = if stencil { 1 } else { int("BitsPerComponent", "BPC").max(1) };
    let n = if stencil { 1 } else { space_of(doc, d, res).map_or(1, |s| s.n()) };
    (int("Width", "W") * n * bits).div_ceil(8).saturating_mul(int("Height", "H"))
}

fn samples(doc: &Doc, s: &Stream, space: Option<&Space>, stencil: bool, size: (f32, f32)) -> Option<Raw> {
    let f = &doc.file;
    let d = &s.dict;
    let int = |a, b| f.get(&key(d, a, b)).int().unwrap_or(0).clamp(0, 1 << 20) as usize;
    let (w, h) = (int("Width", "W"), int("Height", "H"));
    let (data, pic) = filter::open(f, s);
    if let Some((kind, parms)) = pic {
        let p = |k: &str| f.of(&parms, k);
        return match kind {
            Pic::Jpeg => {
                let j = jpeg::samples(&data, p("ColorTransform").int().map(|v| v as u8), Some(size)).ok()?;
                Some(Raw { w: j.w, h: j.h, n: j.n, bits: 8, data: j.data, space: None, alpha: None })
            }
            Pic::Fax => {
                let columns = p("Columns").int().unwrap_or(1728).clamp(1, 1 << 16) as usize;
                let o = fax::Options {
                    k: p("K").int().unwrap_or(0),
                    columns,
                    rows: p("Rows").int().map_or(h, |v| v.max(0) as usize).max(h),
                    align: p("EncodedByteAlign").bool().unwrap_or(false),
                    end_block: p("EndOfBlock").bool().unwrap_or(true),
                };
                let (mut out, _) = fax::decode(&data, &o);
                if p("BlackIs1").bool() != Some(true) {
                    out.iter_mut().for_each(|b| *b = !*b);
                }
                // Eksik satırlar beyazdır
                let stride = columns.div_ceil(8);
                out.resize(stride * h, if p("BlackIs1").bool() == Some(true) { 0 } else { 255 });
                Some(Raw { w: columns, h, n: 1, bits: 1, data: out, space: None, alpha: None })
            }
            Pic::Jbig2 => {
                let shared = p("JBIG2Globals").stream().map(|s| filter::data(f, s, false)).unwrap_or_default();
                let mut out = jbig2::decode(&data, &shared, w, h)?;
                out.iter_mut().for_each(|b| *b = !*b);
                Some(Raw { w, h, n: 1, bits: 1, data: out, space: None, alpha: None })
            }
            Pic::Jpeg2000 => {
                let j = jpx::decode(&data, size, matches!(space, Some(Space::Indexed { .. })))?;
                let own = match j.n {
                    1 => Space::Gray,
                    4 => Space::Cmyk,
                    _ => Space::Rgb,
                };
                Some(Raw { w: j.w, h: j.h, n: j.n, bits: 8, data: j.data, space: Some(Rc::new(own)), alpha: j.alpha })
            }
        };
    }
    let bits = if stencil { 1 } else { int("BitsPerComponent", "BPC") };
    let bits = if matches!(bits, 1 | 2 | 4 | 8 | 16) { bits } else { 8 };
    Some(Raw { w, h, n: space.map_or(1, |s| s.n()), bits, data, space: None, alpha: None })
}

impl Raw {
    /// Satırın örnekleri
    fn row(&self, y: usize, out: &mut Vec<u16>) {
        out.clear();
        let count = self.w * self.n;
        let stride = (count * self.bits).div_ceil(8);
        let row = self.data.get((y * stride).min(self.data.len())..).unwrap_or(&[]);
        let row = &row[..row.len().min(stride)];
        match self.bits {
            8 => out.extend(row.iter().map(|b| *b as u16)),
            16 => out.extend(row.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]]))),
            b => {
                let mask = (1u16 << b) - 1;
                out.extend(row.iter().flat_map(|v| (0..8 / b).map(move |i| (*v >> (8 - b * (i + 1))) as u16 & mask)));
            }
        }
        out.resize(count, 0);
    }
}

const MOST: usize = 1 << 28;

pub fn load(doc: &Doc, s: &Rc<Stream>, size: (f32, f32), res: Option<&Dict>) -> Option<Loaded> {
    let f = &doc.file;
    let d = &s.dict;
    let stencil = f.get(&key(d, "ImageMask", "IM")).bool() == Some(true);
    let space = if stencil { Some(Rc::new(Space::Gray)) } else { space_of(doc, d, res) };
    let raw = samples(doc, s, space.as_deref(), stencil, size)?;
    if raw.w == 0 || raw.h == 0 || raw.n == 0 || raw.w.checked_mul(raw.h)? > MOST {
        return None;
    }
    let space = match space {
        Some(s) if s.n() == raw.n => s,
        _ => raw.space.clone().unwrap_or_else(|| {
            Rc::new(match raw.n {
                1 => Space::Gray,
                4 => Space::Cmyk,
                _ => Space::Rgb,
            })
        }),
    };
    let smooth = f.get(&key(d, "Interpolate", "I")).bool() == Some(true);
    let given = f.nums(&key(d, "Decode", "D"));
    if stencil {
        // 0 boyar; Decode [1 0] tersine çevirir
        let flip = given.first().is_some_and(|v| *v >= 0.5);
        let a = gray(&raw, size, |v| if (v == 0) != flip { 255 } else { 0 });
        return Some(Loaded { img: Image { w: a.w, h: a.h, px: a.px.iter().map(|p| p << 24).collect() }, stencil, smooth });
    }
    let (kx, ky) = steps(&raw, size);
    let (w, h) = (raw.w.div_ceil(kx), raw.h.div_ceil(ky));
    // Renk anahtarı: bu aralıktaki örnekler saydamdır
    let mask = f.of(d, "Mask");
    let hole: Vec<(u16, u16)> = match &mask {
        Obj::Arr(_) => f.nums(&mask).chunks_exact(2).map(|c| (c[0] as u16, c[1] as u16)).collect(),
        _ => Vec::new(),
    };
    let hole = if hole.len() == raw.n { hole } else { Vec::new() };
    let mut paint = Painter::new(&space, &given, raw.n, raw.bits);
    let mut img = Image::new(w as i32, h as i32, 0);
    let mut row = Vec::new();
    let mut sum = vec![[0u32; 4]; w];
    for y in 0..raw.h {
        raw.row(y, &mut row);
        for (x, c) in row.chunks_exact(raw.n).enumerate() {
            if !hole.is_empty() && c.iter().zip(&hole).all(|(v, r)| (r.0..=r.1).contains(v)) {
                continue;
            }
            let p = paint.color(c);
            let t = &mut sum[x / kx];
            t[0] += p >> 16 & 255;
            t[1] += p >> 8 & 255;
            t[2] += p & 255;
            t[3] += 1;
        }
        if (y + 1) % ky == 0 || y + 1 == raw.h {
            let rows = y % ky + 1;
            let line = &mut img.px[y / ky * w..][..w];
            for (x, (o, t)) in line.iter_mut().zip(&mut sum).enumerate() {
                if t[3] > 0 {
                    let n = t[3];
                    let c = |v: u32| (v + n / 2) / n;
                    let whole = (rows * kx.min(raw.w - x * kx)) as u32;
                    *o = (n * 255 / whole.max(1)).min(255) << 24 | c(t[0]) << 16 | c(t[1]) << 8 | c(t[2]);
                }
                *t = [0; 4];
            }
        }
    }
    let own = raw.alpha.as_ref().filter(|_| f.of(d, "SMaskInData").int().unwrap_or(0) > 0);
    // Ayrı maske
    let soft = f.of(d, "SMask");
    let alpha = if let Some(m) = soft.stream() {
        let r = samples(doc, m, Some(&Space::Gray), false, size)?;
        let g = f.nums(m.dict.get("Decode"));
        let (lo, hi) = if let [a, b] = g[..] { (a, b) } else { (0.0, 1.0) };
        let most = ((1u32 << r.bits) - 1) as f32;
        let a = gray(&r, size, |v| ((lo + v as f32 / most * (hi - lo)).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        Some((a, f.nums(m.dict.get("Matte"))))
    } else if let Some(m) = mask.stream().filter(|m| f.of(&m.dict, "ImageMask").bool() == Some(true)) {
        let r = samples(doc, m, Some(&Space::Gray), true, size)?;
        let flip = f.nums(m.dict.get("Decode")).first().is_some_and(|v| *v >= 0.5);
        Some((gray(&r, size, |v| if (v == 0) != flip { 255 } else { 0 }), Vec::new()))
    } else {
        own.map(|a| {
            let r = Raw { w: raw.w, h: raw.h, n: 1, bits: 8, data: a.clone(), space: None, alpha: None };
            (gray(&r, size, |v| v as u8), Vec::new())
        })
    };
    if let Some((mut a, matte)) = alpha {
        // İkisi de büyük olanın boyuna getirilir
        let (w, h) = (img.w.max(a.w), img.h.max(a.h));
        if (img.w, img.h) != (w, h) {
            img = img.scaled(w, h);
        }
        if (a.w, a.h) != (w, h) {
            a.px.iter_mut().for_each(|p| *p |= 0xff00_0000);
            a = a.scaled(w, h);
        }
        let matte = if matte.len() == raw.n { Some(space.color(&matte)) } else { None };
        for (p, a) in img.px.iter_mut().zip(&a.px) {
            let a = a & 255;
            if let Some(m) = matte.filter(|_| a > 0) {
                let c = |i: u32| {
                    let (v, m) = ((*p >> i & 255) as i32, (m >> i & 255) as i32);
                    ((m + (v - m) * 255 / a as i32).clamp(0, 255) as u32) << i
                };
                *p = *p & 0xff00_0000 | c(16) | c(8) | c(0);
            }
            *p = *p & 0xff_ffff | ((*p >> 24) * a + 127) / 255 << 24;
        }
    }
    Some(Loaded { img, stencil, smooth })
}

/// Okurken kaç pikselde bir ortalama alınacağı
fn steps(r: &Raw, size: (f32, f32)) -> (usize, usize) {
    let k = |n: usize, s: f32| ((n as f32 / s.max(1.0)) as usize / 2).clamp(1, 256);
    (k(r.w, size.0), k(r.h, size.1))
}

/// Tek kanallı resim; değer alt baytta
fn gray(r: &Raw, size: (f32, f32), f: impl Fn(u16) -> u8) -> Image {
    let (kx, ky) = steps(r, size);
    let (w, h) = (r.w.div_ceil(kx), r.h.div_ceil(ky));
    let mut img = Image::new(w as i32, h as i32, 0);
    let table: Vec<u8> = (0..if r.bits == 16 { 0 } else { 1u32 << r.bits }).map(|v| f(v as u16)).collect();
    let mut row = Vec::new();
    let mut sum = vec![0u32; w];
    for y in 0..r.h {
        r.row(y, &mut row);
        for (x, c) in row.chunks_exact(r.n).enumerate() {
            sum[x / kx] += table.get(c[0] as usize).copied().unwrap_or_else(|| f(c[0])) as u32;
        }
        if (y + 1) % ky == 0 || y + 1 == r.h {
            let rows = y % ky + 1;
            for (x, t) in sum.iter_mut().enumerate() {
                let n = (rows * kx.min(r.w - x * kx)) as u32;
                img.px[y / ky * w + x] = (*t + n / 2) / n;
                *t = 0;
            }
        }
    }
    img
}

/// Örnekten renge; son renkler saklanır
struct Painter<'a> {
    space: &'a Space,
    /// Bileşen başına en az ve aralık
    decode: Vec<(f32, f32)>,
    direct: bool,
    bits: usize,
    table: Vec<u32>,
    seen: Vec<(u32, u32)>,
    v: Vec<f32>,
}

impl<'a> Painter<'a> {
    fn new(space: &'a Space, given: &[f32], n: usize, bits: usize) -> Painter<'a> {
        let own = space.decode(bits);
        let d = if given.len() >= n * 2 { given } else { &own };
        let most = ((1u32 << bits) - 1) as f32;
        let decode: Vec<(f32, f32)> = d.chunks_exact(2).take(n).map(|c| (c[0], (c[1] - c[0]) / most)).collect();
        let direct = bits == 8 && matches!(space, Space::Rgb) && d[..6] == [0.0, 1.0, 0.0, 1.0, 0.0, 1.0];
        let table = if n == 1 && bits <= 8 { (0..1u32 << bits).map(|v| space.color(&[decode[0].0 + v as f32 * decode[0].1])).collect() } else { Vec::new() };
        Painter { space, decode, direct, bits, table, seen: vec![(0, 0); 4096], v: Vec::new() }
    }

    fn color(&mut self, c: &[u16]) -> u32 {
        if self.direct {
            return (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
        }
        if let ([v], false) = (c, self.table.is_empty()) {
            return self.table[*v as usize];
        }
        let small = c.len() <= 4;
        let shift = self.bits.saturating_sub(8);
        let k = if small { c.iter().fold(0u32, |k, v| k << 8 | (*v >> shift) as u32) } else { 0 };
        let slot = (k.wrapping_mul(0x9e37_79b1) >> 20) as usize;
        if small && self.seen[slot].0 == k && self.seen[slot].1 != 0 {
            return self.seen[slot].1;
        }
        self.v.clear();
        self.v.extend(c.iter().zip(&self.decode).map(|(v, d)| d.0 + *v as f32 * d.1));
        let p = self.space.color(&self.v);
        if small {
            self.seen[slot] = (k, p);
        }
        p
    }
}
