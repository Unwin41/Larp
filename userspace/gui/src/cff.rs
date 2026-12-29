//! CFF (Compact Font Format) yazı tipleri ve Type 2 harf programları.
//! OpenType kabındaki (`OTTO`) CFF tablosu da okunur.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::pdf::tablo;

type Pt = (f32, f32);

/// Dış hat toplayıcı (yazı tipi birimi, y yukarı); eğriler doğrulara bölünür.
#[derive(Default)]
pub struct Pen {
    pub out: Vec<Vec<Pt>>,
    pub at: Pt,
}

impl Pen {
    pub fn move_by(&mut self, dx: f32, dy: f32) {
        self.at = (self.at.0 + dx, self.at.1 + dy);
        self.out.push(vec![self.at]);
    }
    fn add(&mut self, p: Pt) {
        if self.out.is_empty() {
            self.out.push(vec![self.at]);
        }
        self.out.last_mut().unwrap().push(p);
        self.at = p;
    }
    pub fn line_by(&mut self, dx: f32, dy: f32) {
        self.add((self.at.0 + dx, self.at.1 + dy));
    }
    /// Art arda göreli üç nokta
    pub fn curve_by(&mut self, v: [f32; 6]) {
        let a = self.at;
        let b = (a.0 + v[0], a.1 + v[1]);
        let c = (b.0 + v[2], b.1 + v[3]);
        let d = (c.0 + v[4], c.1 + v[5]);
        let len = libm::hypotf(v[0], v[1]) + libm::hypotf(v[2], v[3]) + libm::hypotf(v[4], v[5]);
        let n = (libm::sqrtf(len) * 0.6) as usize;
        let n = n.clamp(3, 20);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let (k0, k1, k2, k3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.add((k0 * a.0 + k1 * b.0 + k2 * c.0 + k3 * d.0, k0 * a.1 + k1 * b.1 + k2 * c.1 + k3 * d.1));
        }
        self.at = d;
    }
}

fn be(d: &[u8], at: usize, n: usize) -> usize {
    (0..n).fold(0, |v, i| v << 8 | d.get(at + i).copied().unwrap_or(0) as usize)
}

#[derive(Clone, Default)]
struct Index {
    count: usize,
    size: usize,
    offs: usize,
    data: usize,
    end: usize,
}

impl Index {
    fn new(d: &[u8], at: usize) -> Option<Index> {
        if at + 2 > d.len() {
            return None;
        }
        let count = be(d, at, 2);
        if count == 0 {
            return Some(Index { end: at + 2, ..Default::default() });
        }
        let size = *d.get(at + 2)? as usize;
        if !(1..=4).contains(&size) {
            return None;
        }
        let offs = at + 3;
        let data = offs + (count + 1) * size - 1;
        let end = data + be(d, offs + count * size, size);
        Some(Index { count, size, offs, data, end })
    }
    fn get<'a>(&self, d: &'a [u8], i: usize) -> Option<&'a [u8]> {
        if i >= self.count {
            return None;
        }
        let a = self.data + be(d, self.offs + i * self.size, self.size);
        let b = self.data + be(d, self.offs + (i + 1) * self.size, self.size);
        d.get(a..b.min(d.len()))
    }
}

/// Sözlük: (işleç, işlenenler); iki baytlık işleçler 1200 + ikinci bayt
fn dict(d: &[u8]) -> Vec<(u16, Vec<f32>)> {
    let mut out = Vec::new();
    let mut args = Vec::new();
    let mut p = 0;
    while p < d.len() {
        let b = d[p];
        p += 1;
        match b {
            12 => {
                out.push((1200 + be(d, p, 1) as u16, core::mem::take(&mut args)));
                p += 1;
            }
            0..=21 => out.push((b as u16, core::mem::take(&mut args))),
            28 => {
                args.push(be(d, p, 2) as u16 as i16 as f32);
                p += 2;
            }
            29 => {
                args.push(be(d, p, 4) as u32 as i32 as f32);
                p += 4;
            }
            30 => {
                let mut s = String::new();
                'num: while p < d.len() {
                    for n in [d[p] >> 4, d[p] & 15] {
                        match n {
                            0..=9 => s.push((b'0' + n) as char),
                            10 => s.push('.'),
                            11 => s.push('E'),
                            12 => s.push_str("E-"),
                            14 => s.push('-'),
                            _ => {
                                p += 1;
                                break 'num;
                            }
                        }
                    }
                    p += 1;
                }
                args.push(s.parse().unwrap_or(0.0));
            }
            32..=246 => args.push(b as f32 - 139.0),
            247..=250 => {
                args.push((b as f32 - 247.0) * 256.0 + be(d, p, 1) as f32 + 108.0);
                p += 1;
            }
            251..=254 => {
                args.push(-(b as f32 - 251.0) * 256.0 - be(d, p, 1) as f32 - 108.0);
                p += 1;
            }
            _ => {}
        }
    }
    out
}

fn arg(d: &[(u16, Vec<f32>)], op: u16) -> Option<&[f32]> {
    d.iter().find(|x| x.0 == op).map(|x| &x.1[..])
}

#[derive(Clone, Default)]
struct Private {
    subrs: Index,
    base: f32,
    nominal: f32,
    m: Option<[f32; 6]>,
}

pub struct Cff {
    data: Vec<u8>,
    chars: Index,
    gsubrs: Index,
    strings: Index,
    fds: Vec<Private>,
    /// Glifin alt yazı tipi (CID)
    select: Vec<u8>,
    /// Glifin adı (SID) ya da CID'si
    pub charset: Vec<u16>,
    pub cid: bool,
    /// Yazı tipinin kendi kodlaması
    pub encoding: Vec<u16>,
    m: [f32; 6],
}

fn private(d: &[u8], font: &[(u16, Vec<f32>)]) -> Private {
    let mut out = Private::default();
    if let Some([n, at]) = arg(font, 18) {
        let (n, at) = (*n as usize, *at as usize);
        if let Some(p) = d.get(at..at.saturating_add(n)) {
            let p = dict(p);
            out.base = arg(&p, 20).and_then(|a| a.first()).copied().unwrap_or(0.0);
            out.nominal = arg(&p, 21).and_then(|a| a.first()).copied().unwrap_or(0.0);
            if let Some([o, ..]) = arg(&p, 19) {
                out.subrs = Index::new(d, at + *o as usize).unwrap_or_default();
            }
        }
    }
    out.m = arg(font, 1207).and_then(|a| a.try_into().ok());
    out
}

impl Cff {
    pub fn parse(data: Vec<u8>) -> Option<Cff> {
        // OpenType kabı
        if data.starts_with(b"OTTO") || data.starts_with(&[0, 1, 0, 0]) {
            for i in 0..be(&data, 4, 2) {
                let r = 12 + i * 16;
                if data.get(r..r + 4)? == b"CFF " {
                    let (at, n) = (be(&data, r + 8, 4), be(&data, r + 12, 4));
                    let end = at.checked_add(n)?.min(data.len());
                    return Cff::parse(data.get(at..end)?.to_vec());
                }
            }
            if data[3] == 0 {
                return Cff::bare(data);
            }
            return None;
        }
        Cff::bare(data)
    }

    fn bare(mut data: Vec<u8>) -> Option<Cff> {
        // Başındaki çöp: başlık 1 0 4 [1-4]
        let head = (0..data.len().saturating_sub(4).min(64)).find(|&i| data[i] == 1 && data[i + 2] >= 4 && (1..=4).contains(&data[i + 3]))?;
        data.drain(..head);
        let d = &data[..];
        let names = Index::new(d, d[2] as usize)?;
        let tops = Index::new(d, names.end)?;
        let strings = Index::new(d, tops.end)?;
        let gsubrs = Index::new(d, strings.end)?;
        let top = dict(tops.get(d, 0)?);
        let one = |op: u16| arg(&top, op).and_then(|a| a.first()).map(|v| *v as usize);
        let chars = Index::new(d, one(17)?)?;
        let n = chars.count;
        let cid = arg(&top, 1230).is_some();
        let m = arg(&top, 1207).and_then(|a| <[f32; 6]>::try_from(a).ok());
        let (mut fds, mut select) = (Vec::new(), Vec::new());
        if cid {
            let list = Index::new(d, one(1236)?)?;
            for i in 0..list.count {
                fds.push(private(d, &dict(list.get(d, i)?)));
            }
            if let Some(at) = one(1237) {
                select = vec![0; n];
                if d.get(at) == Some(&0) {
                    for (i, s) in select.iter_mut().enumerate() {
                        *s = d.get(at + 1 + i).copied().unwrap_or(0);
                    }
                } else {
                    let k = be(d, at + 1, 2);
                    for i in 0..k {
                        let r = at + 3 + i * 3;
                        let (a, b) = (be(d, r, 2).min(n), be(d, r + 3, 2).min(n));
                        if a < b {
                            select[a..b].fill(d.get(r + 2).copied().unwrap_or(0));
                        }
                    }
                }
            }
            if fds.is_empty() {
                return None;
            }
        } else {
            let mut p = private(d, &top);
            p.m = None;
            fds.push(p);
        }
        // Glif adları
        let mut charset: Vec<u16> = vec![0];
        match one(15).unwrap_or(0) {
            0 if !cid => charset.extend(1..=228),
            1 if !cid => charset = tablo::EXPERT_SET.to_vec(),
            2 if !cid => charset = tablo::EXPERT_SUBSET.to_vec(),
            0..=2 => charset.extend(1..n.min(65535) as u16),
            at => {
                let kind = d.get(at).copied().unwrap_or(0);
                let mut p = at + 1;
                while charset.len() < n && p < d.len() {
                    let first = be(d, p, 2);
                    p += 2;
                    let left = match kind {
                        0 => 0,
                        1 => be(d, p, 1),
                        _ => be(d, p, 2),
                    };
                    p += kind.min(2) as usize;
                    for i in 0..=left {
                        charset.push((first + i) as u16);
                    }
                }
            }
        }
        charset.resize(n, 0);
        let mut encoding = vec![0u16; 256];
        match one(16).unwrap_or(0) {
            0 | 1 => {
                for (code, name) in tablo::STANDARD.split(' ').enumerate() {
                    if name != "-"
                        && let Some(sid) = tablo::CFF.split(' ').position(|s| s == name)
                        && let Some(g) = charset.iter().position(|s| *s as usize == sid)
                    {
                        encoding[code] = g as u16;
                    }
                }
            }
            at => {
                let kind = d.get(at).copied().unwrap_or(0);
                let k = be(d, at + 1, 1);
                let mut p = at + 2;
                let mut g = 1u16;
                for _ in 0..k {
                    if kind & 127 == 0 {
                        encoding[be(d, p, 1)] = g;
                        g += 1;
                        p += 1;
                    } else {
                        for c in 0..=be(d, p + 1, 1) {
                            if let Some(e) = encoding.get_mut(be(d, p, 1) + c) {
                                *e = g;
                            }
                            g = g.wrapping_add(1);
                        }
                        p += 2;
                    }
                }
                if kind & 128 != 0 {
                    for i in 0..be(d, p, 1) {
                        let r = p + 1 + i * 3;
                        if let Some(g) = charset.iter().position(|s| *s as usize == be(d, r + 1, 2)) {
                            encoding[be(d, r, 1)] = g as u16;
                        }
                    }
                }
            }
        }
        let m = m.unwrap_or(if cid && fds[0].m.is_some() { [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] } else { [0.001, 0.0, 0.0, 0.001, 0.0, 0.0] });
        Some(Cff { chars, gsubrs, strings, fds, select, charset, cid, encoding, m, data })
    }

    pub fn glyphs(&self) -> usize {
        self.chars.count
    }

    pub fn name(&self, g: usize) -> Option<&str> {
        let sid = *self.charset.get(g)? as usize;
        if sid < 391 {
            return tablo::CFF.split(' ').nth(sid);
        }
        core::str::from_utf8(self.strings.get(&self.data, sid - 391)?).ok()
    }

    /// Dış hatlar; 1.0 = em
    pub fn outline(&self, g: usize) -> Vec<Vec<Pt>> {
        let mut pen = Pen::default();
        let fd = self.run(g, &mut pen, 0);
        let k = |m: &[f32; 6], p: Pt| (m[0] * p.0 + m[2] * p.1 + m[4], m[1] * p.0 + m[3] * p.1 + m[5]);
        for p in pen.out.iter_mut().flatten() {
            if let Some(m) = fd.and_then(|i| self.fds[i].m.as_ref()) {
                *p = k(m, *p);
            }
            *p = k(&self.m, *p);
        }
        pen.out
    }

    fn run(&self, g: usize, pen: &mut Pen, depth: u32) -> Option<usize> {
        let fd = (self.select.get(g).copied().unwrap_or(0) as usize).min(self.fds.len() - 1);
        let mut m = Machine { f: self, p: &self.fds[fd], s: Vec::new(), hints: 0, wide: false, pen, fuel: 200_000, seac: None };
        m.exec(self.chars.get(&self.data, g)?, 0);
        if let Some([dx, dy, a, b]) = m.seac
            && depth == 0
        {
            // Eski usul aksanlı harf: iki glifin üst üste konması
            let find = |c: f32| {
                let name = tablo::STANDARD.split(' ').nth(c as usize)?;
                (0..self.glyphs()).find(|&g| self.name(g) == Some(name))
            };
            pen.at = (0.0, 0.0);
            if let Some(g) = find(a) {
                self.run(g, pen, 1);
            }
            pen.at = (dx, dy);
            if let Some(g) = find(b) {
                self.run(g, pen, 1);
            }
        }
        Some(fd)
    }
}

struct Machine<'a> {
    f: &'a Cff,
    p: &'a Private,
    s: Vec<f32>,
    hints: usize,
    /// Genişlik okundu mu
    wide: bool,
    pen: &'a mut Pen,
    fuel: u32,
    seac: Option<[f32; 4]>,
}

impl Machine<'_> {
    fn width(&mut self, odd: bool) {
        if !self.wide {
            self.wide = true;
            if odd && !self.s.is_empty() {
                self.s.remove(0);
            }
        }
    }

    /// `true`: program bitti
    fn exec(&mut self, d: &[u8], depth: u32) -> bool {
        let mut p = 0;
        while p < d.len() {
            if self.fuel == 0 || self.s.len() > 600 {
                return true;
            }
            self.fuel -= 1;
            let b = d[p];
            p += 1;
            match b {
                28 => {
                    self.s.push(be(d, p, 2) as u16 as i16 as f32);
                    p += 2;
                    continue;
                }
                32..=246 => {
                    self.s.push(b as f32 - 139.0);
                    continue;
                }
                247..=250 => {
                    self.s.push((b as f32 - 247.0) * 256.0 + be(d, p, 1) as f32 + 108.0);
                    p += 1;
                    continue;
                }
                251..=254 => {
                    self.s.push(-(b as f32 - 251.0) * 256.0 - be(d, p, 1) as f32 - 108.0);
                    p += 1;
                    continue;
                }
                255 => {
                    self.s.push(be(d, p, 4) as u32 as i32 as f32 / 65536.0);
                    p += 4;
                    continue;
                }
                _ => {}
            }
            match b {
                1 | 3 | 18 | 23 => {
                    self.width(self.s.len() % 2 == 1);
                    self.hints += self.s.len() / 2;
                }
                19 | 20 => {
                    self.width(self.s.len() % 2 == 1);
                    self.hints += self.s.len() / 2;
                    p += self.hints.div_ceil(8);
                }
                21 => {
                    self.width(self.s.len() > 2);
                    if let [.., x, y] = self.s[..] {
                        self.pen.move_by(x, y);
                    }
                }
                22 | 4 => {
                    self.width(self.s.len() > 1);
                    let v = self.s.last().copied().unwrap_or(0.0);
                    if b == 22 { self.pen.move_by(v, 0.0) } else { self.pen.move_by(0.0, v) }
                }
                5 => {
                    for c in self.s.chunks_exact(2) {
                        self.pen.line_by(c[0], c[1]);
                    }
                }
                6 | 7 => {
                    let mut across = b == 6;
                    for v in &self.s {
                        if across {
                            self.pen.line_by(*v, 0.0)
                        } else {
                            self.pen.line_by(0.0, *v)
                        }
                        across = !across;
                    }
                }
                8 => self.curves(0, self.s.len()),
                24 => {
                    let n = self.s.len().saturating_sub(2);
                    self.curves(0, n);
                    if let [.., x, y] = self.s[..] {
                        self.pen.line_by(x, y);
                    }
                }
                25 => {
                    let n = self.s.len().saturating_sub(6);
                    for c in self.s[..n].chunks_exact(2) {
                        self.pen.line_by(c[0], c[1]);
                    }
                    self.curves(n, self.s.len());
                }
                26 | 27 => {
                    let odd = self.s.len() % 4 == 1;
                    let mut first = if odd { self.s[0] } else { 0.0 };
                    for c in self.s[odd as usize..].chunks_exact(4) {
                        self.pen.curve_by(if b == 26 { [first, c[0], c[1], c[2], 0.0, c[3]] } else { [c[0], first, c[1], c[2], c[3], 0.0] });
                        first = 0.0;
                    }
                }
                30 | 31 => {
                    let mut across = b == 31;
                    let n = self.s.len();
                    let mut i = 0;
                    while i + 4 <= n {
                        let last = if n - i == 5 { self.s[i + 4] } else { 0.0 };
                        let c = &self.s[i..i + 4];
                        self.pen.curve_by(if across { [c[0], 0.0, c[1], c[2], last, c[3]] } else { [0.0, c[0], c[1], c[2], c[3], last] });
                        across = !across;
                        i += 4;
                    }
                }
                10 | 29 => {
                    let set = if b == 10 { &self.p.subrs } else { &self.f.gsubrs };
                    let bias = if set.count < 1240 {
                        107
                    } else if set.count < 33900 {
                        1131
                    } else {
                        32768
                    };
                    let i = self.s.pop().unwrap_or(0.0) as i64 + bias;
                    if let Some(sub) = usize::try_from(i).ok().and_then(|i| set.get(&self.f.data, i))
                        && depth < 12
                        && self.exec(sub, depth + 1)
                    {
                        return true;
                    }
                    continue;
                }
                11 => return false,
                14 => {
                    self.width(self.s.len() == 1 || self.s.len() == 5);
                    if let [x, y, a, b] = self.s[..] {
                        self.seac = Some([x, y, a, b]);
                    }
                    return true;
                }
                12 => {
                    let op = be(d, p, 1);
                    p += 1;
                    if self.escape(op) {
                        continue;
                    }
                }
                _ => {}
            }
            self.s.clear();
        }
        false
    }

    fn curves(&mut self, a: usize, b: usize) {
        for c in self.s[a..b].chunks_exact(6) {
            self.pen.curve_by(c.try_into().unwrap());
        }
    }

    /// Esnek eğriler ve aritmetik; `true`: yığın korunur
    fn escape(&mut self, op: usize) -> bool {
        let n = self.s.len();
        match op {
            34 if n >= 7 => {
                let v = &self.s;
                self.pen.curve_by([v[0], 0.0, v[1], v[2], v[3], 0.0]);
                self.pen.curve_by([v[4], 0.0, v[5], -v[2], v[6], 0.0]);
            }
            35 if n >= 12 => self.curves(0, 12),
            36 if n >= 9 => {
                let v = &self.s;
                self.pen.curve_by([v[0], v[1], v[2], v[3], v[4], 0.0]);
                self.pen.curve_by([v[5], 0.0, v[6], v[7], v[8], -(v[1] + v[3] + v[7])]);
            }
            37 if n >= 11 => {
                let v = &self.s;
                let (dx, dy) = (v[0] + v[2] + v[4] + v[6] + v[8], v[1] + v[3] + v[5] + v[7] + v[9]);
                let flat = libm::fabsf(dx) > libm::fabsf(dy);
                self.pen.curve_by([v[0], v[1], v[2], v[3], v[4], v[5]]);
                self.pen.curve_by([v[6], v[7], v[8], v[9], if flat { v[10] } else { -dx }, if flat { -dy } else { v[10] }]);
            }
            34..=37 => {}
            _ => {
                let mut pop = || self.s.pop().unwrap_or(0.0);
                let v = match op {
                    9 => libm::fabsf(pop()),
                    10 => pop() + pop(),
                    11 => {
                        let b = pop();
                        pop() - b
                    }
                    12 => {
                        let b = pop();
                        pop() / if b == 0.0 { 1.0 } else { b }
                    }
                    14 => -pop(),
                    18 => {
                        pop();
                        return true;
                    }
                    24 => pop() * pop(),
                    26 => libm::sqrtf(pop().max(0.0)),
                    27 => {
                        let a = pop();
                        self.s.push(a);
                        a
                    }
                    28 => {
                        let (b, a) = (pop(), pop());
                        self.s.push(b);
                        a
                    }
                    _ => return true,
                };
                self.s.push(v);
                return true;
            }
        }
        false
    }
}
