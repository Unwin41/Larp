//! SVG çizici: yollar ve temel şekiller, dolgu/çizgi, renk geçişleri,
//! dönüşümler, `<use>`, basit stil kuralları ve yazı.
//!
//! Belge [`larp::web::html`] ile ayrıştırılır (adlar küçük harflidir); böylece
//! hem `.svg` dosyaları hem sayfa içindeki `<svg>` öğeleri aynı yoldan geçer.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use larp::web::color;
use larp::web::html::{Document, NodeId};
use larp::web::selector::{self, Order, Selector, Tree};

use crate::gfx::Style;
use crate::image::Image;
use crate::text::{Family, Type};
use crate::ttf::{ceil, floor};

pub(crate) type Pt = (f32, f32);
pub(crate) type Poly = Vec<Pt>;

/// x' = a·x + c·y + e, y' = b·x + d·y + f
#[derive(Clone, Copy, Debug)]
pub struct Matrix(pub [f32; 6]);

impl Matrix {
    pub const ID: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn then(self, m: Matrix) -> Matrix {
        let ([a, b, c, d, e, f], n) = (self.0, m.0);
        Matrix([a * n[0] + c * n[1], b * n[0] + d * n[1], a * n[2] + c * n[3], b * n[2] + d * n[3], a * n[4] + c * n[5] + e, b * n[4] + d * n[5] + f])
    }
    pub fn at(&self, p: (f32, f32)) -> (f32, f32) {
        let m = &self.0;
        (m[0] * p.0 + m[2] * p.1 + m[4], m[1] * p.0 + m[3] * p.1 + m[5])
    }
    pub fn scale(&self) -> f32 {
        let m = &self.0;
        libm::sqrtf(libm::fabsf(m[0] * m[3] - m[1] * m[2]))
    }
    pub fn inverse(&self) -> Option<Matrix> {
        let [a, b, c, d, e, f] = self.0;
        let k = a * d - b * c;
        if libm::fabsf(k) < 1e-9 {
            return None;
        }
        Some(Matrix([d / k, -b / k, -c / k, a / k, (c * f - d * e) / k, (b * e - a * f) / k]))
    }
}

/// Metindeki sayılar; harflerde durmaz, `e` üssünü tanır
struct Numbers<'a> {
    s: &'a [u8],
    i: usize,
}

impl Numbers<'_> {
    fn skip(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace() || *c == b',') {
            self.i += 1;
        }
    }
    fn next(&mut self) -> Option<f32> {
        self.skip();
        let from = self.i;
        let at = |i: usize| self.s.get(i).copied().unwrap_or(0);
        let mut i = from;
        if matches!(at(i), b'+' | b'-') {
            i += 1;
        }
        let mut dot = false;
        while at(i).is_ascii_digit() || at(i) == b'.' && !dot {
            dot |= at(i) == b'.';
            i += 1;
        }
        if matches!(at(i), b'e' | b'E') && (at(i + 1).is_ascii_digit() || matches!(at(i + 1), b'+' | b'-') && at(i + 2).is_ascii_digit()) {
            i += 2;
            while at(i).is_ascii_digit() {
                i += 1;
            }
        }
        let v = core::str::from_utf8(&self.s[from..i]).ok()?.parse::<f32>().ok().filter(|v| v.is_finite())?;
        self.i = i;
        Some(v.clamp(-1e6, 1e6))
    }
    /// Yay bayrağı: tek basamak, ayırıcısız yazılabilir
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        matches!(c, b'0' | b'1').then_some(c == b'1')
    }
}

fn numbers(s: &str) -> Vec<f32> {
    let mut n = Numbers { s: s.as_bytes(), i: 0 };
    let mut out = Vec::new();
    while let Some(v) = n.next() {
        out.push(v);
    }
    out
}

/// Uzunluk; yüzdeler `base`'e göre
fn length(s: &str, base: f32) -> Option<f32> {
    let s = s.trim();
    let mut n = Numbers { s: s.as_bytes(), i: 0 };
    let v = n.next()?;
    Some(v * match &s[n.i..] {
        "%" => base / 100.0,
        "em" | "rem" => 16.0,
        "pt" => 4.0 / 3.0,
        "mm" => 3.7795,
        "cm" => 37.795,
        "in" => 96.0,
        _ => 1.0,
    })
}

fn transform(s: &str) -> Matrix {
    let mut m = Matrix::ID;
    for part in s.split(')') {
        let Some((name, args)) = part.split_once('(') else { continue };
        let a = numbers(args);
        let g = |i: usize| a.get(i).copied();
        let (x, y) = (g(0).unwrap_or(0.0), g(1).unwrap_or(0.0));
        let rot = |deg: f32| {
            let (s, c) = (libm::sinf(deg.to_radians()), libm::cosf(deg.to_radians()));
            Matrix([c, s, -s, c, 0.0, 0.0])
        };
        let mv = |x: f32, y: f32| Matrix([1.0, 0.0, 0.0, 1.0, x, y]);
        m = m.then(match name.trim_matches(|c: char| c.is_whitespace() || c == ',') {
            "translate" | "translatex" => mv(x, y),
            "scale" => Matrix([x, 0.0, 0.0, g(1).unwrap_or(x), 0.0, 0.0]),
            "rotate" => match (g(1), g(2)) {
                (Some(cx), Some(cy)) => mv(cx, cy).then(rot(x)).then(mv(-cx, -cy)),
                _ => rot(x),
            },
            "skewX" | "skewx" => Matrix([1.0, 0.0, libm::tanf(x.to_radians()), 1.0, 0.0, 0.0]),
            "skewY" | "skewy" => Matrix([1.0, libm::tanf(x.to_radians()), 0.0, 1.0, 0.0, 0.0]),
            "matrix" if a.len() >= 6 => Matrix([a[0], a[1], a[2], a[3], a[4], a[5]]),
            _ => continue,
        });
    }
    m
}

// ─────────────────────────────── Yollar ───────────────────────────────

/// Çizgi parçalarına açılmış yol; `bool`: kapalı mı
#[derive(Default, Clone)]
pub(crate) struct Path {
    pub subs: Vec<(Poly, bool)>,
}

impl Path {
    pub fn start(&mut self, p: Pt) {
        self.subs.push((vec![p], false));
    }
    pub fn line(&mut self, p: Pt) {
        if let Some(s) = self.subs.last_mut() {
            s.0.push(p);
        }
    }
    pub fn close(&mut self) {
        if let Some(s) = self.subs.last_mut() {
            s.1 = true;
        }
    }
    pub fn cubic(&mut self, a: Pt, b: Pt, c: Pt, d: Pt, tol: f32) {
        let len = dist(a, b) + dist(b, c) + dist(c, d);
        let n = (libm::sqrtf(len * tol) as usize + 2).min(64);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let (k0, k1, k2, k3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.line((k0 * a.0 + k1 * b.0 + k2 * c.0 + k3 * d.0, k0 * a.1 + k1 * b.1 + k2 * c.1 + k3 * d.1));
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn arc(&mut self, from: Pt, rx: f32, ry: f32, phi: f32, large: bool, sweep: bool, to: Pt, tol: f32) {
        let (mut rx, mut ry) = (libm::fabsf(rx), libm::fabsf(ry));
        if rx < 1e-6 || ry < 1e-6 || from == to {
            return self.line(to);
        }
        let (s, c) = (libm::sinf(phi.to_radians()), libm::cosf(phi.to_radians()));
        let (dx, dy) = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
        let (x1, y1) = (c * dx + s * dy, -s * dx + c * dy);
        let k = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
        if k > 1.0 {
            rx *= libm::sqrtf(k);
            ry *= libm::sqrtf(k);
        }
        let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
        let q = libm::sqrtf(((rx * rx * ry * ry - den) / den).max(0.0)) * if large == sweep { -1.0 } else { 1.0 };
        let (cx1, cy1) = (q * rx * y1 / ry, -q * ry * x1 / rx);
        let (cx, cy) = (c * cx1 - s * cy1 + (from.0 + to.0) / 2.0, s * cx1 + c * cy1 + (from.1 + to.1) / 2.0);
        let a0 = libm::atan2f((y1 - cy1) / ry, (x1 - cx1) / rx);
        let mut da = libm::atan2f((-y1 - cy1) / ry, (-x1 - cx1) / rx) - a0;
        let tau = 2.0 * core::f32::consts::PI;
        if sweep && da < 0.0 {
            da += tau;
        } else if !sweep && da > 0.0 {
            da -= tau;
        }
        let n = (libm::fabsf(da) * libm::sqrtf(rx.max(ry) * tol) as f32) as usize + 2;
        let n = n.min(200);
        for i in 1..n {
            let a = a0 + da * i as f32 / n as f32;
            let (px, py) = (rx * libm::cosf(a), ry * libm::sinf(a));
            self.line((c * px - s * py + cx, s * px + c * py + cy));
        }
        self.line(to);
    }
    fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, tol: f32) {
        self.start((cx + rx, cy));
        self.arc((cx + rx, cy), rx, ry, 0.0, false, true, (cx - rx, cy), tol);
        self.arc((cx - rx, cy), rx, ry, 0.0, false, true, (cx + rx, cy), tol);
        self.close();
    }

    pub fn data(d: &str, tol: f32) -> Path {
        let mut p = Path::default();
        let mut n = Numbers { s: d.as_bytes(), i: 0 };
        let (mut cur, mut begin) = ((0.0f32, 0.0f32), (0.0, 0.0));
        let mut ctrl: Option<(Pt, bool)> = None; // (son denetim noktası, kübik mi)
        let mut cmd = 0u8;
        let mut fresh = true; // Z'den sonra yeni alt yol gerekir
        loop {
            n.skip();
            let Some(&c) = n.s.get(n.i) else { break };
            if c.is_ascii_alphabetic() {
                cmd = c;
                n.i += 1;
            } else if matches!(cmd, 0 | b'Z' | b'z') {
                break;
            }
            let rel = cmd.is_ascii_lowercase();
            let o = if rel { cur } else { (0.0, 0.0) };
            let pt = |n: &mut Numbers| Some((n.next()? + o.0, n.next()? + o.1));
            let up = cmd.to_ascii_uppercase();
            if fresh && !matches!(up, b'M' | b'Z') {
                p.start(cur);
                fresh = false;
            }
            let mut last = None;
            let ok = (|| {
                match up {
                    b'M' => {
                        cur = pt(&mut n)?;
                        begin = cur;
                        p.start(cur);
                        fresh = false;
                        cmd = if rel { b'l' } else { b'L' };
                    }
                    b'L' => {
                        cur = pt(&mut n)?;
                        p.line(cur);
                    }
                    b'H' => {
                        cur.0 = n.next()? + o.0;
                        p.line(cur);
                    }
                    b'V' => {
                        cur.1 = n.next()? + o.1;
                        p.line(cur);
                    }
                    b'C' | b'S' => {
                        let a = if up == b'C' { pt(&mut n)? } else { ctrl.filter(|c| c.1).map_or(cur, |c| (2.0 * cur.0 - c.0.0, 2.0 * cur.1 - c.0.1)) };
                        let b = pt(&mut n)?;
                        let e = pt(&mut n)?;
                        p.cubic(cur, a, b, e, tol);
                        last = Some((b, true));
                        cur = e;
                    }
                    b'Q' | b'T' => {
                        let a = if up == b'Q' { pt(&mut n)? } else { ctrl.filter(|c| !c.1).map_or(cur, |c| (2.0 * cur.0 - c.0.0, 2.0 * cur.1 - c.0.1)) };
                        let e = pt(&mut n)?;
                        let mid = |p: Pt| (p.0 + (a.0 - p.0) * 2.0 / 3.0, p.1 + (a.1 - p.1) * 2.0 / 3.0);
                        p.cubic(cur, mid(cur), mid(e), e, tol);
                        last = Some((a, false));
                        cur = e;
                    }
                    b'A' => {
                        let (rx, ry, phi) = (n.next()?, n.next()?, n.next()?);
                        let (l, s) = (n.flag()?, n.flag()?);
                        let e = pt(&mut n)?;
                        p.arc(cur, rx, ry, phi, l, s, e, tol);
                        cur = e;
                    }
                    b'Z' => {
                        p.close();
                        cur = begin;
                        fresh = true;
                    }
                    _ => return None,
                }
                Some(())
            })();
            ctrl = last;
            if ok.is_none() {
                break;
            }
        }
        p
    }
}

pub(crate) fn dist(a: Pt, b: Pt) -> f32 {
    libm::hypotf(a.0 - b.0, a.1 - b.1)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Cap {
    Butt,
    Round,
    Square,
}

/// Çizgiyi dolgu çokgenlerine çevirir (hepsi aynı yönde: birleşimleri dolar).
#[allow(clippy::too_many_arguments)]
pub(crate) fn stroke(p: &Path, w: f32, cap: Cap, join: Cap, miter: f32, dash: &[f32], shift: f32, tol: f32) -> Vec<Poly> {
    let r = w / 2.0;
    let mut out = Vec::new();
    let mut add = |mut q: Poly| {
        let area: f32 = (0..q.len()).map(|i| q[i].0 * q[(i + 1) % q.len()].1 - q[(i + 1) % q.len()].0 * q[i].1).sum();
        if area < 0.0 {
            q.reverse();
        }
        out.push(q);
    };
    let disc = |c: Pt| -> Poly {
        let n = ((libm::sqrtf(r * tol) * 6.0) as usize).clamp(8, 64);
        (0..n).map(|i| i as f32 / n as f32 * 2.0 * core::f32::consts::PI).map(|a| (c.0 + r * libm::cosf(a), c.1 + r * libm::sinf(a))).collect()
    };
    let mut runs: Vec<(Poly, bool)> = Vec::new();
    for (pts, closed) in &p.subs {
        let mut pts = pts.clone();
        pts.dedup_by(|a, b| dist(*a, *b) < 1e-4);
        if *closed && pts.len() > 1 && dist(pts[0], pts[pts.len() - 1]) < 1e-4 {
            pts.pop();
        }
        if dash.iter().sum::<f32>() > 0.01 && pts.len() > 1 {
            if *closed {
                pts.push(pts[0]);
            }
            // Desenin başlangıcı
            let whole = dash.iter().sum::<f32>() * if dash.len() % 2 == 1 { 2.0 } else { 1.0 };
            let mut skip = shift - floor(shift / whole) * whole;
            let mut k = 0usize;
            while skip >= dash[k % dash.len()] && k < dash.len() * 2 {
                skip -= dash[k % dash.len()];
                k += 1;
            }
            let (mut left, mut on) = ((dash[k % dash.len()] - skip).max(0.001), k % 2 == 0);
            let mut cur = vec![pts[0]];
            for s in pts.windows(2) {
                let len = dist(s[0], s[1]);
                let mut at = 0.0;
                while len - at > left && runs.len() < 5000 {
                    at += left;
                    let q = (s[0].0 + (s[1].0 - s[0].0) * at / len, s[0].1 + (s[1].1 - s[0].1) * at / len);
                    cur.push(q);
                    if on {
                        runs.push((core::mem::take(&mut cur), false));
                    }
                    cur = vec![q];
                    on = !on;
                    k += 1;
                    left = dash[k % dash.len()].max(0.01);
                }
                left -= len - at;
                cur.push(s[1]);
            }
            if on {
                runs.push((cur, false));
            }
        } else {
            runs.push((pts, *closed));
        }
    }
    for (pts, closed) in runs {
        if pts.len() < 2 {
            if cap == Cap::Round && !pts.is_empty() {
                add(disc(pts[0]));
            }
            continue;
        }
        let n = pts.len();
        let segs = if closed { n } else { n - 1 };
        let dir = |i: usize| {
            let (a, b) = (pts[i % n], pts[(i + 1) % n]);
            let l = dist(a, b).max(1e-6);
            ((b.0 - a.0) / l, (b.1 - a.1) / l)
        };
        for i in 0..segs {
            let (mut a, mut b) = (pts[i], pts[(i + 1) % n]);
            let (dx, dy) = dir(i);
            if !closed && cap == Cap::Square {
                if i == 0 {
                    a = (a.0 - dx * r, a.1 - dy * r);
                }
                if i == segs - 1 {
                    b = (b.0 + dx * r, b.1 + dy * r);
                }
            }
            let (nx, ny) = (-dy * r, dx * r);
            add(vec![(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)]);
        }
        for i in 0..segs {
            if !closed && i == segs - 1 {
                break;
            }
            let c = pts[(i + 1) % n];
            let (d0, d1) = (dir(i), dir(i + 1));
            let cross = d0.0 * d1.1 - d0.1 * d1.0;
            let dot = d0.0 * d1.0 + d0.1 * d1.1;
            if libm::fabsf(cross) < 0.02 && dot > 0.0 {
                continue;
            }
            if join == Cap::Round {
                add(disc(c));
                continue;
            }
            // Dış köşe: iki kenarın dış uçları, sivri birleşimde kesişimleri
            let k = if cross > 0.0 { -r } else { r };
            let (a, b) = ((c.0 - d0.1 * k, c.1 + d0.0 * k), (c.0 - d1.1 * k, c.1 + d1.0 * k));
            let mut q = vec![c, a];
            let half = libm::sqrtf(((1.0 + dot) / 2.0).max(0.0));
            if join == Cap::Butt && half > 1e-3 && 1.0 / half <= miter {
                let (mx, my) = ((a.0 + b.0) / 2.0 - c.0, (a.1 + b.1) / 2.0 - c.1);
                let l = libm::hypotf(mx, my).max(1e-6);
                let m = r / half / l;
                q.push((c.0 + mx * m, c.1 + my * m));
            }
            q.push(b);
            add(q);
        }
        if !closed && cap == Cap::Round {
            add(disc(pts[0]));
            add(disc(pts[n - 1]));
        }
    }
    out
}

// ─────────────────────────────── Tarama ───────────────────────────────

/// Çokgenlerin kaplama maskesi: (x, y, w, h, 0..255)
pub(crate) fn mask(polys: &[Poly], even_odd: bool, w: i32, h: i32) -> Option<(i32, i32, i32, i32, Vec<u8>)> {
    const SUB: i32 = 5;
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in polys.iter().flatten() {
        (x0, y0, x1, y1) = (x0.min(p.0), y0.min(p.1), x1.max(p.0), y1.max(p.1));
    }
    let (bx, by) = ((floor(x0.max(-1.0)) as i32).max(0), (floor(y0.max(-1.0)) as i32).max(0));
    let (ex, ey) = ((ceil(x1.min(w as f32 + 1.0)) as i32).min(w), (ceil(y1.min(h as f32 + 1.0)) as i32).min(h));
    if ex <= bx || ey <= by || x0 > x1 {
        return None;
    }
    let (mw, mh) = ((ex - bx) as usize, (ey - by) as usize);
    // Alt satırlara göre kesişimler
    let rows = mh * SUB as usize;
    let mut hits: Vec<Vec<(f32, i8)>> = vec![Vec::new(); rows];
    for p in polys.iter().filter(|p| p.len() > 1) {
        for i in 0..p.len() {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            let (dir, a, b) = if a.1 < b.1 { (1, a, b) } else { (-1, b, a) };
            if a.1 == b.1 {
                continue;
            }
            // Alt satırın ortası: by + (k + 0.5) / SUB
            let row = |y: f32| ceil((y - by as f32) * SUB as f32 - 0.5).clamp(0.0, rows as f32) as usize;
            let k = (b.0 - a.0) / (b.1 - a.1);
            for (r, list) in hits.iter_mut().enumerate().take(row(b.1)).skip(row(a.1)) {
                let y = by as f32 + (r as f32 + 0.5) / SUB as f32;
                list.push((a.0 + (y - a.1) * k - bx as f32, dir));
            }
        }
    }
    let mut out = vec![0u8; mw * mh];
    let mut acc = vec![0f32; mw + 2];
    for (y, sub) in hits.chunks_mut(SUB as usize).enumerate() {
        acc.fill(0.0);
        let mut any = false;
        for list in sub {
            list.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut wind = 0i32;
            for i in 0..list.len() {
                let was = if even_odd { wind & 1 != 0 } else { wind != 0 };
                if was && i > 0 {
                    let (a, b) = (list[i - 1].0.clamp(0.0, mw as f32), list[i].0.clamp(0.0, mw as f32));
                    if b > a {
                        any = true;
                        span(&mut acc, a, b);
                    }
                }
                wind += list[i].1 as i32;
            }
        }
        if any {
            let mut sum = 0.0;
            for x in 0..mw {
                sum += acc[x];
                out[y * mw + x] = (sum / SUB as f32 * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some((bx, by, mw as i32, mh as i32, out))
}

/// [a, b) aralığının kaplamasını fark dizisine ekler.
fn span(acc: &mut [f32], a: f32, b: f32) {
    // İki kenar için: kenarın sağında kaplama 1'e çıkar
    for (x, s) in [(a, 1.0), (b, -1.0)] {
        let i = x as usize;
        let f = x - i as f32;
        acc[i] += s * (1.0 - f);
        acc[i + 1] += s * f;
    }
}

// ─────────────────────────────── Belge ───────────────────────────────

#[derive(Clone, PartialEq)]
enum Paint {
    None,
    Color(u32),
    Current,
    /// Geçiş kimliği
    Url(String),
}

#[derive(Clone)]
struct State {
    m: Matrix,
    fill: Paint,
    stroke: Paint,
    width: f32,
    cap: Cap,
    join: Cap,
    miter: f32,
    dash: Vec<f32>,
    shift: f32,
    even_odd: bool,
    /// Maskesi zaten uygulanıyor
    bare: bool,
    opacity: f32,
    fill_opacity: f32,
    stroke_opacity: f32,
    color: u32,
    font: f32,
    bold: bool,
    family: Family,
    anchor: u8,
}

struct Gradient {
    linear: bool,
    /// Doğrusal: x1 y1 x2 y2; ışınsal: cx cy r
    p: [f32; 4],
    stops: Vec<(f32, u32)>,
    m: Matrix,
    boxed: bool,
    spread: u8,
}

struct Render<'a> {
    doc: &'a Document,
    order: Order,
    rules: Vec<(Selector, Vec<(String, String)>)>,
    img: Image,
    view: Pt,
    ops: usize,
    /// Maskeler için ayrılabilecek kalan piksel
    room: usize,
}

pub fn root(doc: &Document) -> Option<NodeId> {
    (0..doc.nodes.len()).find(|&n| doc.tag(n) == "svg")
}

fn viewbox(doc: &Document, n: NodeId) -> Option<[f32; 4]> {
    let v = numbers(doc.attr(n, "viewbox")?);
    (v.len() == 4 && v[2] > 0.0 && v[3] > 0.0).then(|| [v[0], v[1], v[2], v[3]])
}

/// Doğal boyut (CSS pikseli); verilmemiş boyut oran korunarak tamamlanır
pub fn size(doc: &Document, n: NodeId) -> (f32, f32) {
    let d = |k: &str| doc.attr(n, k).filter(|v| !v.trim().ends_with('%')).and_then(|v| length(v, 0.0)).filter(|v| *v > 0.0);
    match (d("width"), d("height"), viewbox(doc, n)) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some(v)) => (w, w * v[3] / v[2]),
        (None, Some(h), Some(v)) => (h * v[2] / v[3], h),
        (None, None, Some(v)) => (v[2], v[3]),
        (w, h, None) => (w.unwrap_or(300.0), h.unwrap_or(150.0)),
    }
}

/// Öğeyi `w`×`h` piksele çizer. `color`: `currentColor`; `fill`: sayfanın
/// stil kurallarından gelen dolgu.
pub fn render(doc: &Document, n: NodeId, w: i32, h: i32, color: u32, fill: Option<u32>) -> Image {
    let (w, h) = (w.clamp(1, 4096), h.clamp(1, 4096));
    let (nw, nh) = size(doc, n);
    let vb = viewbox(doc, n).unwrap_or([0.0, 0.0, nw, nh]);
    let mut r = Render { doc, order: Order::new(doc), rules: Vec::new(), img: Image::new(w, h, 0), view: (vb[2], vb[3]), ops: 0, room: 32 << 20 };
    r.styles(n);
    let (sx, sy) = (w as f32 / vb[2], h as f32 / vb[3]);
    let m = if doc.attr(n, "preserveaspectratio").is_some_and(|v| v.trim() == "none") {
        Matrix([sx, 0.0, 0.0, sy, -vb[0] * sx, -vb[1] * sy])
    } else {
        let k = sx.min(sy);
        Matrix([k, 0.0, 0.0, k, (w as f32 - vb[2] * k) / 2.0 - vb[0] * k, (h as f32 - vb[3] * k) / 2.0 - vb[1] * k])
    };
    let mut st = State {
        m,
        fill: Paint::Color(0xff00_0000),
        stroke: Paint::None,
        width: 1.0,
        cap: Cap::Butt,
        join: Cap::Butt,
        miter: 4.0,
        dash: Vec::new(),
        shift: 0.0,
        even_odd: false,
        bare: false,
        opacity: 1.0,
        fill_opacity: 1.0,
        stroke_opacity: 1.0,
        color,
        font: 16.0,
        bold: false,
        family: Family::Sans,
        anchor: 0,
    };
    r.apply(n, &mut st);
    // Sayfa kuralı öğenin kendi özniteliğinden güçlüdür
    if let Some(f) = fill {
        st.fill = Paint::Color(f);
    }
    st.color = if doc.attr(n, "color").is_some() { st.color } else { color };
    for &c in doc.children(n) {
        r.node(c, &st, 0);
    }
    r.img
}

impl Render<'_> {
    fn styles(&mut self, root: NodeId) {
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if self.doc.tag(n) == "style" {
                let css = self.doc.text(n);
                for rule in css.replace("<![CDATA[", "").split('}') {
                    let Some((sel, body)) = rule.split_once('{') else { continue };
                    let decls: Vec<_> = body.split(';').filter_map(|d| d.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), String::from(v.trim()))).collect();
                    for s in selector::parse_list(sel) {
                        self.rules.push((s, decls.clone()));
                    }
                }
            }
            stack.extend_from_slice(self.doc.children(n));
        }
        self.rules.sort_by_key(|r| r.0.specificity());
    }

    fn apply(&self, n: NodeId, s: &mut State) {
        const NAMES: [&str; 21] = [
            "color", "fill", "stroke", "stroke-width", "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "stroke-dasharray", "stroke-dashoffset", "fill-rule", "opacity", "fill-opacity", "stroke-opacity", "font-size", "font-weight", "font-family", "text-anchor", "stop-color", "stop-opacity", "display", "visibility",
        ];
        for k in NAMES {
            if let Some(v) = self.doc.attr(n, k) {
                self.set(s, k, v);
            }
        }
        let tree = Tree { doc: self.doc, order: &self.order };
        for (sel, decls) in &self.rules {
            if sel.matches(tree, n) {
                decls.iter().for_each(|(k, v)| self.set(s, k, v));
            }
        }
        if let Some(style) = self.doc.attr(n, "style") {
            for (k, v) in style.split(';').filter_map(|d| d.split_once(':')) {
                self.set(s, k.trim(), v);
            }
        }
        if let Some(t) = self.doc.attr(n, "transform") {
            s.m = s.m.then(transform(t));
        }
    }

    fn set(&self, s: &mut State, k: &str, v: &str) {
        let v = v.trim().trim_end_matches("!important").trim();
        let low = v.to_ascii_lowercase();
        let paint = |old: &Paint| match low.as_str() {
            "none" | "transparent" => Paint::None,
            "currentcolor" => Paint::Current,
            "inherit" => old.clone(),
            _ if low.starts_with("url(") => {
                let id = v[4..].split(')').next().unwrap_or("").trim_matches(['"', '\'', '#', ' ']);
                Paint::Url(id.into())
            }
            _ => color::parse(&low).map_or(old.clone(), Paint::Color),
        };
        let num = || length(v, 1.0);
        let cap = match low.as_str() {
            "round" => Cap::Round,
            "square" | "bevel" => Cap::Square,
            _ => Cap::Butt,
        };
        match k {
            "color" => s.color = color::parse(&low).unwrap_or(s.color),
            "fill" => s.fill = paint(&s.fill),
            "stroke" => s.stroke = paint(&s.stroke),
            "stroke-width" => s.width = num().unwrap_or(s.width).max(0.0),
            "stroke-linecap" => s.cap = cap,
            "stroke-linejoin" => s.join = cap,
            "stroke-miterlimit" => s.miter = num().unwrap_or(4.0),
            "stroke-dashoffset" => s.shift = num().unwrap_or(0.0),
            "stroke-dasharray" => s.dash = numbers(v).into_iter().map(|v| v.max(0.0)).collect(),
            "fill-rule" => s.even_odd = low == "evenodd",
            "opacity" => s.opacity *= num().unwrap_or(1.0).clamp(0.0, 1.0),
            "fill-opacity" => s.fill_opacity = num().unwrap_or(1.0).clamp(0.0, 1.0),
            "stroke-opacity" => s.stroke_opacity = num().unwrap_or(1.0).clamp(0.0, 1.0),
            "font-size" => s.font = num().unwrap_or(s.font),
            "font-weight" => s.bold = matches!(low.as_str(), "bold" | "bolder" | "600" | "700" | "800" | "900"),
            "font-family" => {
                s.family = if low.contains("mono") || low.contains("courier") {
                    Family::Mono
                } else if low.contains("serif") && !low.contains("sans") || low.contains("times") {
                    Family::Serif
                } else {
                    Family::Sans
                }
            }
            "text-anchor" => {
                s.anchor = match low.as_str() {
                    "middle" => 1,
                    "end" => 2,
                    _ => 0,
                }
            }
            "display" if low == "none" => s.opacity = 0.0,
            "visibility" if low == "hidden" => s.opacity = 0.0,
            _ => {}
        }
    }

    fn by_id(&self, id: &str) -> Option<NodeId> {
        (0..self.doc.nodes.len()).find(|&n| self.doc.attr(n, "id") == Some(id))
    }

    /// Öğenin maskesi ya da kırpma yolu: (tanım, kırpma mı)
    fn cut(&self, n: NodeId) -> Option<(NodeId, bool)> {
        let doc = self.doc;
        let get = |k: &str| {
            let style = doc.attr(n, "style").and_then(|s| s.split(';').filter_map(|d| d.split_once(':')).find(|d| d.0.trim() == k).map(|d| d.1.trim()));
            let id = style.or_else(|| doc.attr(n, k))?.strip_prefix("url(")?.trim_end_matches(')').trim_matches(['"', '\'']).strip_prefix('#')?;
            self.by_id(id)
        };
        // Kutuya göre ölçülenler desteklenmez: öğe kesilmeden çizilir
        if let Some(m) = get("mask").filter(|&m| doc.tag(m) == "mask" && doc.attr(m, "maskcontentunits") != Some("objectBoundingBox")) {
            return Some((m, false));
        }
        get("clip-path").filter(|&m| doc.tag(m) == "clippath" && doc.attr(m, "clippathunits") != Some("objectBoundingBox")).map(|m| (m, true))
    }

    /// Öğeyi ayrı bir resme çizip maskeyle çarparak ekler.
    fn masked(&mut self, n: NodeId, m: NodeId, clip: bool, st: &State, s: &State, depth: usize) {
        let (w, h) = (self.img.w, self.img.h);
        let size = 2 * (w * h) as usize;
        if self.room < size {
            return;
        }
        self.room -= size;
        let under = core::mem::replace(&mut self.img, Image::new(w, h, 0));
        let bare = State { bare: true, ..st.clone() };
        self.node(n, &bare, depth + 1);
        let top = core::mem::replace(&mut self.img, Image::new(w, h, 0));
        // Maskenin içi, kullanıldığı yerin koordinatlarında ama kendi stiliyle çizilir
        let mut own = State { m: s.m, fill: Paint::Color(0xff00_0000), stroke: Paint::None, opacity: 1.0, fill_opacity: 1.0, stroke_opacity: 1.0, bare: false, ..s.clone() };
        self.apply(m, &mut own);
        for &c in self.doc.children(m) {
            self.node(c, &own, depth + 1);
        }
        let mask = core::mem::replace(&mut self.img, under);
        let alpha = clip || self.doc.attr(m, "style").is_some_and(|s| s.replace(' ', "").contains("mask-type:alpha")) || self.doc.attr(m, "mask-type") == Some("alpha");
        for ((d, &t), &k) in self.img.px.iter_mut().zip(&top.px).zip(&mask.px) {
            let a = (k >> 24) as f32 / 255.0;
            let v = if alpha { a } else { a * (0.2126 * (k >> 16 & 0xff) as f32 + 0.7152 * (k >> 8 & 0xff) as f32 + 0.0722 * (k & 0xff) as f32) / 255.0 };
            if t >> 24 != 0 && v > 0.0 {
                *d = over(*d, t, v);
            }
        }
    }

    fn node(&mut self, n: NodeId, st: &State, depth: usize) {
        let doc = self.doc;
        let tag = doc.tag(n);
        self.ops += 1;
        if depth > 24 || self.ops > 20_000 || matches!(tag, "" | "defs" | "symbol" | "style" | "title" | "desc" | "metadata" | "clippath" | "mask" | "lineargradient" | "radialgradient" | "pattern" | "filter" | "marker" | "script" | "foreignobject") {
            return;
        }
        let mut s = st.clone();
        self.apply(n, &mut s);
        if s.opacity <= 0.0 {
            return;
        }
        if !core::mem::take(&mut s.bare)
            && let Some((m, clip)) = self.cut(n)
        {
            return self.masked(n, m, clip, st, &s, depth);
        }
        let (vw, vh) = self.view;
        let num = |k: &str, base: f32| doc.attr(n, k).and_then(|v| length(v, base)).unwrap_or(0.0);
        let tol = s.m.scale().max(0.01);
        let mut p = Path::default();
        match tag {
            "g" | "a" | "svg" | "switch" => {
                if tag == "svg" {
                    let (x, y) = (num("x", vw), num("y", vh));
                    s.m = s.m.then(Matrix([1.0, 0.0, 0.0, 1.0, x, y]));
                    self.fit(n, &mut s, num("width", vw), num("height", vh));
                }
                for &c in doc.children(n) {
                    self.node(c, &s, depth + 1);
                }
                return;
            }
            "use" => {
                let Some(t) = doc.attr(n, "href").or_else(|| doc.attr(n, "xlink:href")).and_then(|h| h.strip_prefix('#')).and_then(|h| self.by_id(h)) else { return };
                s.m = s.m.then(Matrix([1.0, 0.0, 0.0, 1.0, num("x", vw), num("y", vh)]));
                if matches!(doc.tag(t), "symbol" | "svg") {
                    self.apply(t, &mut s);
                    let (w, h) = (num("width", vw), num("height", vh));
                    self.fit(t, &mut s, if w > 0.0 { w } else { vw }, if h > 0.0 { h } else { vh });
                    for &c in doc.children(t) {
                        self.node(c, &s, depth + 1);
                    }
                } else {
                    self.node(t, &s, depth + 1);
                }
                return;
            }
            "text" => return self.text(n, &s),
            "path" => p = Path::data(doc.attr(n, "d").unwrap_or(""), tol),
            "rect" => {
                let (x, y, w, h) = (num("x", vw), num("y", vh), num("width", vw), num("height", vh));
                if w <= 0.0 || h <= 0.0 {
                    return;
                }
                let (rx, ry) = (doc.attr(n, "rx").and_then(|v| length(v, vw)), doc.attr(n, "ry").and_then(|v| length(v, vh)));
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0).clamp(0.0, w / 2.0), ry.or(rx).unwrap_or(0.0).clamp(0.0, h / 2.0));
                p.start((x + rx, y));
                p.line((x + w - rx, y));
                if rx > 0.0 && ry > 0.0 {
                    p.arc((x + w - rx, y), rx, ry, 0.0, false, true, (x + w, y + ry), tol);
                    p.line((x + w, y + h - ry));
                    p.arc((x + w, y + h - ry), rx, ry, 0.0, false, true, (x + w - rx, y + h), tol);
                    p.line((x + rx, y + h));
                    p.arc((x + rx, y + h), rx, ry, 0.0, false, true, (x, y + h - ry), tol);
                    p.line((x, y + ry));
                    p.arc((x, y + ry), rx, ry, 0.0, false, true, (x + rx, y), tol);
                } else {
                    p.line((x + w, y + h));
                    p.line((x, y + h));
                }
                p.close();
            }
            "circle" | "ellipse" => {
                let (rx, ry) = if tag == "circle" { (num("r", vw), num("r", vw)) } else { (num("rx", vw), num("ry", vh)) };
                if rx <= 0.0 || ry <= 0.0 {
                    return;
                }
                p.ellipse(num("cx", vw), num("cy", vh), rx, ry, tol);
            }
            "line" => {
                p.start((num("x1", vw), num("y1", vh)));
                p.line((num("x2", vw), num("y2", vh)));
            }
            "polyline" | "polygon" => {
                let v = numbers(doc.attr(n, "points").unwrap_or(""));
                for (i, c) in v.as_chunks::<2>().0.iter().enumerate() {
                    if i == 0 { p.start((c[0], c[1])) } else { p.line((c[0], c[1])) }
                }
                if tag == "polygon" {
                    p.close();
                }
            }
            _ => return,
        }
        self.shape(&p, &s, tol);
    }

    /// İç içe `<svg>`/`<symbol>` görünüm kutusu
    fn fit(&self, n: NodeId, s: &mut State, w: f32, h: f32) {
        if let Some(v) = viewbox(self.doc, n)
            && w > 0.0
            && h > 0.0
        {
            let k = (w / v[2]).min(h / v[3]);
            s.m = s.m.then(Matrix([k, 0.0, 0.0, k, (w - v[2] * k) / 2.0 - v[0] * k, (h - v[3] * k) / 2.0 - v[1] * k]));
        }
    }

    fn shape(&mut self, p: &Path, s: &State, tol: f32) {
        let polys: Vec<Poly> = p.subs.iter().map(|x| x.0.clone()).collect();
        if s.fill != Paint::None {
            self.fill(&polys, &s.fill, s.fill_opacity * s.opacity, s.even_odd, s);
        }
        if s.stroke != Paint::None && s.width > 0.0 {
            let st = stroke(p, s.width, s.cap, s.join, s.miter, &s.dash, s.shift, tol);
            self.fill(&st, &s.stroke, s.stroke_opacity * s.opacity, false, s);
        }
    }

    fn fill(&mut self, polys: &[Poly], paint: &Paint, opacity: f32, even_odd: bool, s: &State) {
        let dev: Vec<Poly> = polys.iter().map(|p| p.iter().map(|&q| s.m.at(q)).collect()).collect();
        let Some((x, y, w, h, m)) = mask(&dev, even_odd, self.img.w, self.img.h) else { return };
        let g = match paint {
            Paint::Url(id) => self.by_id(id).and_then(|n| self.gradient(n, 0)),
            _ => None,
        };
        let flat = match paint {
            Paint::Color(c) => *c,
            Paint::Current => s.color,
            Paint::Url(_) if g.is_none() => return,
            _ => 0,
        };
        // Aygıt pikseli → geçiş uzayı
        let shader = g.and_then(|g| {
            let mut m = s.m;
            if g.boxed {
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for p in polys.iter().flatten() {
                    (x0, y0, x1, y1) = (x0.min(p.0), y0.min(p.1), x1.max(p.0), y1.max(p.1));
                }
                m = m.then(Matrix([(x1 - x0).max(1e-3), 0.0, 0.0, (y1 - y0).max(1e-3), x0, y0]));
            }
            m.then(g.m).inverse().map(|i| (g, i))
        });
        for py in 0..h {
            for px in 0..w {
                let cov = m[(py * w + px) as usize] as f32 / 255.0;
                if cov == 0.0 {
                    continue;
                }
                let c = match &shader {
                    Some((g, i)) => g.at(i.at(((x + px) as f32 + 0.5, (y + py) as f32 + 0.5))),
                    None => flat,
                };
                let d = &mut self.img.px[((y + py) * self.img.w + x + px) as usize];
                *d = over(*d, c, cov * opacity);
            }
        }
    }

    fn gradient(&self, n: NodeId, depth: usize) -> Option<Gradient> {
        let doc = self.doc;
        let linear = match doc.tag(n) {
            "lineargradient" => true,
            "radialgradient" => false,
            _ => return None,
        };
        let base = doc.attr(n, "href").or_else(|| doc.attr(n, "xlink:href")).and_then(|h| h.strip_prefix('#')).filter(|_| depth < 4).and_then(|h| self.by_id(h)).and_then(|b| self.gradient(b, depth + 1));
        let boxed = doc.attr(n, "gradientunits").map_or(base.as_ref().is_none_or(|b| b.boxed), |u| u != "userSpaceOnUse");
        let (vw, vh) = if boxed { (1.0, 1.0) } else { self.view };
        let v = |k: &str, d: f32, base: f32| doc.attr(n, k).and_then(|v| length(v, base)).unwrap_or(d);
        let p = if linear { [v("x1", 0.0, vw), v("y1", 0.0, vh), v("x2", vw, vw), v("y2", 0.0, vh)] } else { [v("cx", vw / 2.0, vw), v("cy", vh / 2.0, vh), v("r", vw / 2.0, vw), 0.0] };
        let mut stops = Vec::new();
        for &c in doc.children(n).iter().filter(|&&c| doc.tag(c) == "stop") {
            let at = doc.attr(c, "offset").and_then(|o| length(o, 1.0)).unwrap_or(0.0).clamp(0.0, 1.0);
            let find = |k: &str| {
                let style = doc.attr(c, "style").and_then(|s| s.split(';').filter_map(|d| d.split_once(':')).find(|d| d.0.trim() == k).map(|d| String::from(d.1.trim())));
                let tree = Tree { doc, order: &self.order };
                let rule = || self.rules.iter().rev().filter(|r| r.0.matches(tree, c)).find_map(|r| r.1.iter().find(|d| d.0 == k)).map(|d| d.1.clone());
                style.or_else(rule).or_else(|| doc.attr(c, k).map(String::from))
            };
            let col = find("stop-color").and_then(|v| color::parse(&v.to_ascii_lowercase())).unwrap_or(0xff00_0000);
            let op = find("stop-opacity").and_then(|v| length(&v, 1.0)).unwrap_or(1.0).clamp(0.0, 1.0);
            stops.push((at, (((col >> 24) as f32 * op) as u32) << 24 | col & 0xff_ffff));
        }
        if stops.is_empty() {
            stops = base.map(|b| b.stops).unwrap_or_default();
        }
        if stops.is_empty() {
            return None;
        }
        let spread = match doc.attr(n, "spreadmethod") {
            Some("repeat") => 1,
            Some("reflect") => 2,
            _ => 0,
        };
        Some(Gradient { linear, p, stops, m: doc.attr(n, "gradienttransform").map_or(Matrix::ID, transform), boxed, spread })
    }

    fn text(&mut self, n: NodeId, s: &State) {
        let num = |n: NodeId, k: &str| self.doc.attr(n, k).and_then(|v| length(v, 0.0));
        let (mut x, mut y) = (num(n, "x").unwrap_or(0.0), num(n, "y").unwrap_or(0.0));
        let mut runs: Vec<(Pt, String, State)> = Vec::new();
        for &c in self.doc.children(n) {
            let mut st = s.clone();
            if self.doc.tag(c) == "tspan" {
                self.apply(c, &mut st);
                x = num(c, "x").unwrap_or(x) + num(c, "dx").unwrap_or(0.0);
                y = num(c, "y").unwrap_or(y) + num(c, "dy").unwrap_or(0.0);
            }
            let raw = self.doc.text(c);
            let mut t = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if t.is_empty() {
                continue;
            }
            if raw.ends_with(char::is_whitespace) {
                t.push(' ');
            }
            // Ölçü büyük boyda alınıp küçültülür
            let kind = Type { family: st.family, style: if st.bold { Style::Bold } else { Style::Regular }, px: 100.0 };
            let w = kind.width(t.trim_end()) * st.font / 100.0;
            let from = x - w * st.anchor as f32 / 2.0;
            runs.push(((from, y), t, st));
            x = from + w;
        }
        for ((x, y), t, st) in runs {
            let kind = Type { family: st.family, style: if st.bold { Style::Bold } else { Style::Regular }, px: 100.0 };
            let k = st.font / 100.0;
            let polys: Vec<Poly> = kind.outline(&t).into_iter().map(|c| c.into_iter().map(|(px, py)| (x + px * k, y + py * k)).collect()).collect();
            self.fill(&polys, &st.fill, st.fill_opacity * st.opacity, false, &st);
        }
    }
}

impl Gradient {
    fn at(&self, p: Pt) -> u32 {
        let [a, b, c, d] = self.p;
        let t = if self.linear {
            let (dx, dy) = (c - a, d - b);
            ((p.0 - a) * dx + (p.1 - b) * dy) / (dx * dx + dy * dy).max(1e-9)
        } else {
            dist(p, (a, b)) / c.max(1e-6)
        };
        let t = match self.spread {
            1 => t - floor(t),
            2 => {
                let u = t - 2.0 * floor(t / 2.0);
                if u > 1.0 { 2.0 - u } else { u }
            }
            _ => t.clamp(0.0, 1.0),
        };
        let i = self.stops.partition_point(|s| s.0 <= t);
        if i == 0 {
            return self.stops[0].1;
        }
        if i == self.stops.len() {
            return self.stops[i - 1].1;
        }
        let ((t0, c0), (t1, c1)) = (self.stops[i - 1], self.stops[i]);
        let k = (t - t0) / (t1 - t0).max(1e-6);
        [24, 16, 8, 0].iter().fold(0, |v, s| {
            let (x, y) = ((c0 >> s & 0xff) as f32, (c1 >> s & 0xff) as f32);
            v | ((x + (y - x) * k + 0.5) as u32) << s
        })
    }
}

/// `c` rengini `k` kaplamasıyla saydam olabilen zemine bindirir.
fn over(d: u32, c: u32, k: f32) -> u32 {
    let a = (c >> 24) as f32 / 255.0 * k;
    let da = (d >> 24) as f32 / 255.0;
    let out = a + da * (1.0 - a);
    if out <= 0.0 {
        return 0;
    }
    let ch = |s: u32| (((c >> s & 0xff) as f32 * a + (d >> s & 0xff) as f32 * da * (1.0 - a)) / out + 0.5) as u32;
    ((out * 255.0 + 0.5) as u32) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
}
