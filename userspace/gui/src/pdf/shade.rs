//! Renk geçişleri: işlevli, doğrusal, dairesel ve ağ biçimli (1–7).

use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;

use super::Doc;
use super::color::Space;
use super::filter;
use super::func::Func;
use super::object::{Dict, File, Obj, Stream};
use super::render::rect;
use crate::image::Image;
use crate::svg::Matrix;
use crate::ttf::{ceil, floor};
use crate::tuval::Ink;

type Pt = (f32, f32);

/// Bir işlev ya da bileşen başına bir işlev
struct Funcs(Vec<Func>);

impl Funcs {
    fn new(f: &File, o: &Obj) -> Option<Funcs> {
        let o = f.get(o);
        let v: Vec<Func> = match &o {
            Obj::Null => return None,
            Obj::Arr(a) => a.iter().map(|x| Func::new(f, x)).collect::<Option<_>>()?,
            o => vec![Func::new(f, o)?],
        };
        (!v.is_empty()).then_some(Funcs(v))
    }

    fn call(&self, x: &[f32]) -> Vec<f32> {
        self.0.iter().flat_map(|f| f.call(x)).collect()
    }

    /// `d` aralığının 512 noktadaki renkleri
    fn table(&self, s: &Space, d: (f32, f32)) -> Vec<u32> {
        (0..512).map(|i| s.color(&self.call(&[d.0 + (d.1 - d.0) * i as f32 / 511.0]))).collect()
    }
}

fn pick(t: &[u32], v: f32) -> u32 {
    t[((v * 511.0 + 0.5).max(0.0) as usize).min(511)]
}

/// `m`: geçişin kendi uzayından tuvale; `pattern`: desen olarak mı kullanılıyor
pub fn ink(doc: &Doc, o: &Obj, m: Matrix, w: i32, h: i32, pattern: bool, res: Option<&Dict>) -> Option<Ink> {
    let f = &doc.file;
    let d = o.dict()?.clone();
    let space = Space::new(f, d.get("ColorSpace"), res)?;
    let back = f.nums(d.get("Background"));
    let back = if pattern && !back.is_empty() { space.color(&back) } else { 0 };
    let bbox = rect(&f.nums(d.get("BBox")));
    let inv = m.inverse()?;
    let funcs = Funcs::new(f, d.get("Function"));
    let coords = f.nums(d.get("Coords"));
    let extend = f.of(&d, "Extend");
    let ext = |i: usize| extend.arr().get(i).and_then(|v| f.get(v).bool()).unwrap_or(false);
    let ext = (ext(0), ext(1));
    let dom = f.nums(d.get("Domain"));
    let pair = if let [a, b] = dom[..] { (a, b) } else { (0.0, 1.0) };
    let inside = move |p: Pt| bbox.is_none_or(|b| p.0 >= b[0] && p.0 <= b[2] && p.1 >= b[1] && p.1 <= b[3]);
    let at = move |x: i32, y: i32| inv.at((x as f32 + 0.5, y as f32 + 0.5));
    let run: Rc<dyn Fn(i32, i32) -> u32> = match f.of(&d, "ShadingType").int()? {
        1 => {
            let fs = funcs?;
            let dom: [f32; 4] = dom.try_into().unwrap_or([0.0, 1.0, 0.0, 1.0]);
            let own = super::render::matrix(&f.nums(d.get("Matrix"))).inverse()?;
            Rc::new(move |x, y| {
                let p = at(x, y);
                let q = own.at(p);
                if !inside(p) || q.0 < dom[0] || q.0 > dom[1] || q.1 < dom[2] || q.1 > dom[3] {
                    return back;
                }
                space.color(&fs.call(&[q.0, q.1]))
            })
        }
        2 => {
            let t = funcs?.table(&space, pair);
            let [x0, y0, x1, y1] = coords[..] else { return None };
            let (dx, dy) = (x1 - x0, y1 - y0);
            let len = dx * dx + dy * dy;
            Rc::new(move |x, y| {
                let p = at(x, y);
                let s = if len > 0.0 { ((p.0 - x0) * dx + (p.1 - y0) * dy) / len } else { 1.0 };
                if !inside(p) || s < 0.0 && !ext.0 || s > 1.0 && !ext.1 {
                    return back;
                }
                pick(&t, s)
            })
        }
        3 => {
            let t = funcs?.table(&space, pair);
            let [x0, y0, r0, x1, y1, r1] = coords[..] else { return None };
            let (dx, dy, dr) = (x1 - x0, y1 - y0, r1 - r0);
            let a = dx * dx + dy * dy - dr * dr;
            Rc::new(move |x, y| {
                let p = at(x, y);
                if !inside(p) {
                    return back;
                }
                // Noktadan geçen en ileri çember
                let (px, py) = (p.0 - x0, p.1 - y0);
                let b = px * dx + py * dy + r0 * dr;
                let c = px * px + py * py - r0 * r0;
                let ok = |s: f32| r0 + s * dr >= 0.0 && (s >= 0.0 || ext.0) && (s <= 1.0 || ext.1);
                let s = if libm::fabsf(a) < 1e-6 * (dx * dx + dy * dy + dr * dr).max(1e-9) {
                    if b == 0.0 {
                        return back;
                    }
                    Some(c / (2.0 * b)).filter(|s| ok(*s))
                } else {
                    let q = b * b - a * c;
                    if q < 0.0 {
                        return back;
                    }
                    let q = libm::sqrtf(q);
                    let (s, r) = ((b + q) / a, (b - q) / a);
                    let (hi, lo) = (s.max(r), s.min(r));
                    if ok(hi) { Some(hi) } else { Some(lo).filter(|s| ok(*s)) }
                };
                s.map_or(back, |s| pick(&t, s))
            })
        }
        k @ 4..=7 => {
            let s = o.stream()?;
            let n = if funcs.is_some() { 1 } else { space.n() };
            let img = Image::new(w, h, back);
            let table = funcs.map(|fs| {
                let r = f.nums(d.get("Decode"));
                let r = if r.len() >= 6 { (r[4], r[5]) } else { pair };
                (fs.table(&space, r), r)
            });
            let mut mesh = Mesh { img, m, space: &space, n, table };
            mesh.read(f, s, k)?;
            let img = mesh.img;
            Rc::new(move |x, y| if inside(at(x, y)) { img.px[(y * w + x) as usize] } else { back })
        }
        _ => return None,
    };
    Some(Ink::Each(run))
}

/// Köşe: yer ve renk (işlev varsa ilk bileşen 0–1 arası t)
#[derive(Clone, Copy, Default)]
struct Corner {
    p: Pt,
    c: [f32; 3],
}

struct Mesh<'a> {
    img: Image,
    m: Matrix,
    space: &'a Space,
    n: usize,
    table: Option<(Vec<u32>, (f32, f32))>,
}

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
}

impl Bits<'_> {
    fn get(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u64;
        if self.p + n > self.d.len() * 8 {
            return None;
        }
        for _ in 0..n {
            v = v << 1 | (self.d[self.p / 8] >> (7 - self.p % 8) & 1) as u64;
            self.p += 1;
        }
        Some(v as u32)
    }
    fn align(&mut self) {
        self.p = self.p.next_multiple_of(8);
    }
}

impl Mesh<'_> {
    fn read(&mut self, f: &File, s: &Stream, kind: i64) -> Option<()> {
        let d = &s.dict;
        let int = |k: &str| f.of(d, k).int().filter(|v| (0..=32).contains(v)).map(|v| v as usize);
        let (bc, bn) = (int("BitsPerCoordinate")?, int("BitsPerComponent")?);
        let bf = int("BitsPerFlag").unwrap_or(0);
        let dec = f.nums(d.get("Decode"));
        if dec.len() < 4 + self.n * 2 || bc == 0 || bn == 0 {
            return None;
        }
        let data = filter::data(f, s, false);
        let mut b = Bits { d: &data, p: 0 };
        let span = |v: u32, n: usize, i: usize| dec[i * 2] + v as f32 / ((1u64 << n) - 1) as f32 * (dec[i * 2 + 1] - dec[i * 2]);
        let point = |b: &mut Bits| Some((span(b.get(bc)?, bc, 0), span(b.get(bc)?, bc, 1)));
        let m = self.m;
        let (space, n) = (self.space, self.n);
        let range = self.table.as_ref().map(|t| t.1);
        let color = |b: &mut Bits| -> Option<[f32; 3]> {
            let v: Vec<f32> = (0..n).map(|i| Some(span(b.get(bn)?, bn, 2 + i))).collect::<Option<_>>()?;
            Some(match range {
                Some((lo, hi)) => [if hi != lo { (v[0] - lo) / (hi - lo) } else { 0.0 }, 0.0, 0.0],
                None => space.rgb(&v),
            })
        };
        let mut left = 400_000;
        match kind {
            4 => {
                let mut v: Vec<Corner> = Vec::new();
                while let Some(flag) = b.get(bf) {
                    let (Some(p), Some(c)) = (point(&mut b), color(&mut b)) else { break };
                    b.align();
                    let c = Corner { p: m.at(p), c };
                    let n = v.len();
                    if flag & 3 == 0 || n < 3 {
                        if n >= 3 {
                            v.clear();
                        }
                        v.push(c);
                        if v.len() < 3 {
                            continue;
                        }
                    } else if flag & 3 == 1 {
                        v = vec![v[n - 2], v[n - 1], c];
                    } else {
                        v = vec![v[n - 3], v[n - 1], c];
                    }
                    self.triangle([v[0], v[1], v[2]]);
                    left -= 1;
                    if left == 0 {
                        break;
                    }
                }
            }
            5 => {
                let across = f.of(d, "VerticesPerRow").int().filter(|v| (2..100_000).contains(v))? as usize;
                let mut old: Vec<Corner> = Vec::new();
                'all: loop {
                    let mut row = Vec::with_capacity(across);
                    for _ in 0..across {
                        let (Some(p), Some(c)) = (point(&mut b), color(&mut b)) else { break 'all };
                        b.align();
                        row.push(Corner { p: m.at(p), c });
                    }
                    if !old.is_empty() {
                        for i in 1..across {
                            self.triangle([old[i - 1], old[i], row[i - 1]]);
                            self.triangle([old[i], row[i - 1], row[i]]);
                        }
                    }
                    old = row;
                }
            }
            _ => {
                let all = if kind == 6 { 12 } else { 16 };
                let mut p: Vec<Pt> = Vec::new();
                let mut c = [[0f32; 3]; 4];
                while let Some(flag) = b.get(bf) {
                    let flag = (flag & 3) as usize;
                    // Komşu yamadan gelen kenar
                    let mut q = Vec::with_capacity(16);
                    let mut k = 0;
                    if flag > 0 && !p.is_empty() {
                        q.extend((0..4).map(|i| p[(flag * 3 + i) % 12]));
                        c = [c[flag], c[(flag + 1) % 4], [0.0; 3], [0.0; 3]];
                        k = 2;
                    }
                    let mut ok = true;
                    while q.len() < all {
                        let Some(v) = point(&mut b) else {
                            ok = false;
                            break;
                        };
                        q.push(m.at(v));
                    }
                    for v in &mut c[k..] {
                        match color(&mut b) {
                            Some(x) => *v = x,
                            None => ok = false,
                        }
                    }
                    if !ok {
                        break;
                    }
                    b.align();
                    self.patch(&q, &c);
                    p = q;
                    left -= 1;
                    if left == 0 {
                        break;
                    }
                }
            }
        }
        Some(())
    }

    /// Bézier yaması küçük karelere bölünerek boyanır.
    fn patch(&mut self, p: &[Pt], c: &[[f32; 3]; 4]) {
        // Sıra dıştan dolanır; 4×4 düzene yerleştir
        const AT: [(usize, usize); 16] = [(0, 0), (0, 1), (0, 2), (0, 3), (1, 3), (2, 3), (3, 3), (3, 2), (3, 1), (3, 0), (2, 0), (1, 0), (1, 1), (1, 2), (2, 2), (2, 1)];
        let mut g = [[(0f32, 0f32); 4]; 4];
        for (q, (i, j)) in p.iter().zip(AT) {
            g[i][j] = *q;
        }
        if p.len() < 16 {
            let mix = |t: &[(f32, Pt)]| t.iter().fold((0.0, 0.0), |s, (k, p)| (s.0 + k * p.0 / 9.0, s.1 + k * p.1 / 9.0));
            let inner = |g: &[[Pt; 4]; 4], i: usize, j: usize| {
                let (a, b) = (if i == 1 { 0 } else { 3 }, if j == 1 { 0 } else { 3 });
                let (na, nb) = (3 - a, 3 - b);
                mix(&[(-4.0, g[a][b]), (6.0, g[a][j]), (6.0, g[i][b]), (-2.0, g[a][nb]), (-2.0, g[na][b]), (3.0, g[na][j]), (3.0, g[i][nb]), (-1.0, g[na][nb])])
            };
            for (i, j) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
                g[i][j] = inner(&g, i, j);
            }
        }
        let all = || g.iter().flatten();
        let wide = all().map(|p| p.0).fold(f32::MIN, f32::max) - all().map(|p| p.0).fold(f32::MAX, f32::min);
        let tall = all().map(|p| p.1).fold(f32::MIN, f32::max) - all().map(|p| p.1).fold(f32::MAX, f32::min);
        if !(wide < 1e6 && tall < 1e6) {
            return;
        }
        let n = (wide.max(tall) / 6.0).clamp(2.0, 40.0) as usize;
        let bern = |t: f32| {
            let s = 1.0 - t;
            [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
        };
        let corner = |u: f32, v: f32| {
            let (bu, bv) = (bern(u), bern(v));
            let mut q = (0.0, 0.0);
            for (i, row) in g.iter().enumerate() {
                for (j, p) in row.iter().enumerate() {
                    q = (q.0 + bu[i] * bv[j] * p.0, q.1 + bu[i] * bv[j] * p.1);
                }
            }
            // Renkler köşelerde: (0,0) (0,1) (1,1) (1,0)
            let c = core::array::from_fn(|i| (1.0 - u) * ((1.0 - v) * c[0][i] + v * c[1][i]) + u * ((1.0 - v) * c[3][i] + v * c[2][i]));
            Corner { p: q, c }
        };
        let k = 1.0 / n as f32;
        let mut old: Vec<Corner> = (0..=n).map(|j| corner(0.0, j as f32 * k)).collect();
        for i in 1..=n {
            let row: Vec<Corner> = (0..=n).map(|j| corner(i as f32 * k, j as f32 * k)).collect();
            for j in 1..=n {
                self.triangle([old[j - 1], old[j], row[j - 1]]);
                self.triangle([old[j], row[j - 1], row[j]]);
            }
            old = row;
        }
    }

    fn triangle(&mut self, t: [Corner; 3]) {
        let [a, b, c] = t;
        let area = (b.p.0 - a.p.0) * (c.p.1 - a.p.1) - (c.p.0 - a.p.0) * (b.p.1 - a.p.1);
        if area == 0.0 || !area.is_finite() {
            return;
        }
        let low = |f: fn(&Corner) -> f32| t.iter().map(f).fold(f32::MAX, f32::min);
        let high = |f: fn(&Corner) -> f32| t.iter().map(f).fold(f32::MIN, f32::max);
        let (x0, x1) = ((floor(low(|c| c.p.0)).max(0.0)) as i32, (ceil(high(|c| c.p.0)).min(self.img.w as f32)) as i32);
        let (y0, y1) = ((floor(low(|c| c.p.1)).max(0.0)) as i32, (ceil(high(|c| c.p.1)).min(self.img.h as f32)) as i32);
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let wa = ((b.p.0 - px) * (c.p.1 - py) - (c.p.0 - px) * (b.p.1 - py)) / area;
                let wb = ((c.p.0 - px) * (a.p.1 - py) - (a.p.0 - px) * (c.p.1 - py)) / area;
                let wc = 1.0 - wa - wb;
                if wa < -1e-4 || wb < -1e-4 || wc < -1e-4 {
                    continue;
                }
                let v: [f32; 3] = core::array::from_fn(|i| wa * a.c[i] + wb * b.c[i] + wc * c.c[i]);
                self.img.px[(y * self.img.w + x) as usize] = match &self.table {
                    Some((t, _)) => pick(t, v[0]),
                    None => super::color::pack(v[0], v[1], v[2]),
                };
            }
        }
    }
}
