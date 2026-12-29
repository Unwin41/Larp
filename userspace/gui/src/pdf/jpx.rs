//! JPEG 2000 (ITU-T T.800): JP2 kabı ya da çıplak kod akışı.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

use super::mq::Mq;
use crate::ttf::floor;

pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub n: usize,
    /// 8 bit örnekler; `raw` istenirse ölçeklenmeden
    pub data: Vec<u8>,
    pub alpha: Option<Vec<u8>>,
}

const MOST: usize = 1 << 27;

fn be(d: &[u8], p: usize, n: usize) -> Option<usize> {
    Some(d.get(p..p.checked_add(n)?)?.iter().fold(0, |v, b| v << 8 | *b as usize))
}

// ─────────────────────────────── Kap ───────────────────────────────

#[derive(Default)]
struct Box_ {
    /// Sıralı renk uzayı: 16 sRGB, 17 gri, 18 sYCC, 12 CMYK
    space: usize,
    /// Palet: sütun sayısı, değerler (8 bit)
    palette: Option<(usize, Vec<u8>)>,
    /// (bileşen, palet mi, sütun)
    map: Vec<(usize, bool, usize)>,
    /// (kanal, tür, ilgi)
    defs: Vec<(usize, usize, usize)>,
    code: Option<(usize, usize)>,
}

fn boxes(d: &[u8], mut p: usize, end: usize, b: &mut Box_, depth: u32) {
    while p + 8 <= end && depth < 4 {
        let (Some(mut n), Some(kind)) = (be(d, p, 4), d.get(p + 4..p + 8)) else { return };
        let mut from = p + 8;
        if n == 1 {
            n = be(d, p + 8, 8).unwrap_or(0);
            from += 8;
        }
        let to = if n == 0 { end } else { p.saturating_add(n).min(end) };
        if to < from {
            return;
        }
        match kind {
            b"jp2h" => boxes(d, from, to, b, depth + 1),
            b"colr" if d.get(from) == Some(&1) && b.space == 0 => b.space = be(d, from + 3, 4).unwrap_or(0),
            b"pclr" => {
                let (rows, cols) = (be(d, from, 2).unwrap_or(0), be(d, from + 2, 1).unwrap_or(0));
                let bits: Vec<usize> = (0..cols).map(|i| be(d, from + 3 + i, 1).unwrap_or(7) % 128 + 1).collect();
                let mut q = from + 3 + cols;
                let mut v = Vec::new();
                for _ in 0..rows {
                    for b in &bits {
                        let n = b.div_ceil(8);
                        v.push((be(d, q, n).unwrap_or(0) * 255 / ((1 << b) - 1)) as u8);
                        q += n;
                    }
                }
                b.palette = Some((cols, v));
            }
            b"cmap" => b.map = (from..to).step_by(4).filter_map(|q| Some((be(d, q, 2)?, d.get(q + 2)? == &1, be(d, q + 3, 1)?))).collect(),
            b"cdef" => b.defs = (from + 2..to).step_by(6).filter_map(|q| Some((be(d, q, 2)?, be(d, q + 2, 2)?, be(d, q + 4, 2)?))).collect(),
            b"jp2c" if b.code.is_none() => b.code = Some((from, to)),
            _ => {}
        }
        p = to;
    }
}

/// `skip`: atılacak en ince çözünürlük basamağı; `raw`: örnekler 8 bite ölçeklenmez
pub fn decode(d: &[u8], size: (f32, f32), raw: bool) -> Option<Picture> {
    let mut b = Box_::default();
    if d.starts_with(&[0xff, 0x4f]) {
        b.code = Some((0, d.len()));
    } else {
        boxes(d, 0, d.len(), &mut b, 0);
    }
    if b.code.is_none() {
        // Kabı bozuk olabilir: kod akışının başı aranır
        b.code = d.windows(4).position(|w| w == [0xff, 0x4f, 0xff, 0x51]).map(|p| (p, d.len()));
    }
    let (from, to) = b.code?;
    let s = stream(&d[from..to], size)?;
    let (w, h) = (s.w, s.h);
    if w * h > MOST || w == 0 || h == 0 {
        return None;
    }
    // Bileşenler tam boya ve 8 bite getirilir
    let full = |c: &Plane, scale: bool| -> Vec<u8> {
        let top = ((1u64 << c.prec) - 1) as f32;
        let k = if scale { 255.0 / top } else { 1.0 };
        let off = if c.signed { (1u64 << (c.prec - 1)) as f32 } else { 0.0 };
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let row = &c.d[(y / c.dy).min(c.h.saturating_sub(1)) * c.w..];
            out.extend((0..w).map(|x| row.get((x / c.dx).min(c.w.saturating_sub(1))).map_or(0, |v| ((v + off).clamp(0.0, top) * k + 0.5) as u8)));
        }
        out
    };
    let mut ch: Vec<Vec<u8>> = Vec::new();
    match &b.palette {
        Some((cols, pal)) if *cols > 0 && !raw => {
            let map = if b.map.is_empty() { (0..*cols).map(|i| (0, true, i)).collect() } else { b.map.clone() };
            for (c, through, col) in map {
                let p = full(s.planes.get(c)?, !through);
                ch.push(if through { p.iter().map(|v| pal.get(*v as usize * cols + col).copied().unwrap_or(0)).collect() } else { p });
            }
        }
        _ => ch.extend(s.planes.iter().take(5).map(|c| full(c, !raw))),
    }
    let mut alpha = None;
    // Kanal tanımları: 1 ve 2 saydamlık; renkler ilgilerine göre dizilir
    let mut order: Vec<usize> = (0..ch.len()).collect();
    if !b.defs.is_empty() {
        alpha = b.defs.iter().find(|c| c.1 == 1 || c.1 == 2).and_then(|c| ch.get(c.0).cloned());
        let mut v: Vec<(usize, usize)> = b.defs.iter().filter(|c| c.1 == 0 && c.0 < ch.len()).map(|c| (c.2, c.0)).collect();
        v.sort_unstable();
        if !v.is_empty() {
            order = v.into_iter().map(|c| c.1).collect();
        }
    } else if b.space == 17 && ch.len() == 2 || b.space == 16 && ch.len() == 4 {
        alpha = ch.pop();
        order.pop();
    }
    let n = match order.len() {
        0 => return None,
        2 => 1,
        n => n.min(4),
    };
    if raw {
        return Some(Picture { w, h, n: 1, data: ch.swap_remove(order[0]), alpha });
    }
    if b.space == 18 && n == 3 {
        for i in 0..w * h {
            let (y, cb, cr) = (ch[order[0]][i] as f32, ch[order[1]][i] as f32 - 128.0, ch[order[2]][i] as f32 - 128.0);
            for (c, v) in [y + 1.402 * cr, y - 0.344_136 * cb - 0.714_136 * cr, y + 1.772 * cb].into_iter().enumerate() {
                ch[order[c]][i] = (v + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
    let mut data = Vec::with_capacity(w * h * n);
    for i in 0..w * h {
        data.extend(order[..n].iter().map(|c| ch[*c][i]));
    }
    Some(Picture { w, h, n, data, alpha })
}

// ─────────────────────────────── Kod akışı ───────────────────────────────

struct Comp {
    prec: u32,
    signed: bool,
    dx: usize,
    dy: usize,
}

struct Plane {
    w: usize,
    h: usize,
    /// Tam boya göre aralık
    dx: usize,
    dy: usize,
    prec: u32,
    signed: bool,
    d: Vec<f32>,
    /// Bu çözünürlükteki başlangıç
    x0: usize,
    y0: usize,
}

struct Pixels {
    w: usize,
    h: usize,
    planes: Vec<Plane>,
}

#[derive(Clone, Default)]
struct Cod {
    order: u8,
    layers: usize,
    mix: bool,
    eph: bool,
    levels: usize,
    /// log2 kod bloğu boyu
    cw: u32,
    ch: u32,
    style: u8,
    exact: bool,
    precincts: Vec<(u32, u32)>,
}

#[derive(Clone, Default)]
struct Qcd {
    style: u8,
    guard: u32,
    steps: Vec<(u32, u32)>,
}

/// Bileşen başına ayarlar; `None` ise genel olan
#[derive(Clone, Default)]
struct Set {
    cod: Cod,
    coc: BTreeMap<usize, Cod>,
    qcd: Qcd,
    qcc: BTreeMap<usize, Qcd>,
    roi: BTreeMap<usize, u32>,
    poc: Vec<Poc>,
}

#[derive(Clone)]
struct Poc {
    r0: usize,
    c0: usize,
    l1: usize,
    r1: usize,
    c1: usize,
    order: u8,
}

fn coding(d: &[u8], p: usize, own: bool, c: &mut Cod) -> Option<()> {
    c.levels = be(d, p, 1)?.min(32);
    c.cw = (be(d, p + 1, 1)? as u32 & 15) + 2;
    c.ch = (be(d, p + 2, 1)? as u32 & 15) + 2;
    if c.cw + c.ch > 12 || c.cw > 10 || c.ch > 10 {
        return None;
    }
    c.style = d[p + 2 + 1..].first().copied()?;
    c.exact = be(d, p + 4, 1)? == 1;
    c.precincts = (0..=c.levels).map(|i| if own { d.get(p + 5 + i).map(|v| ((*v & 15) as u32, (*v >> 4) as u32)) } else { Some((15, 15)) }).collect::<Option<_>>()?;
    Some(())
}

fn quant(d: &[u8]) -> Option<Qcd> {
    let s = *d.first()?;
    let steps = match s & 31 {
        0 => d[1..].iter().map(|v| ((*v >> 3) as u32, 0)).collect(),
        _ => d[1..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]]) as u32).map(|v| (v >> 11, v & 2047)).collect(),
    };
    Some(Qcd { style: s & 31, guard: (s >> 5) as u32, steps })
}

impl Set {
    fn marker(&mut self, kind: u8, d: &[u8], comps: usize) -> Option<()> {
        let wide = if comps < 257 { 1 } else { 2 };
        match kind {
            0x52 => {
                let s = be(d, 0, 1)?;
                let mut c = Cod { eph: s & 4 != 0, order: d.get(1).copied()?, layers: be(d, 2, 2)?, mix: be(d, 4, 1)? != 0, ..Cod::default() };
                coding(d, 5, s & 1 != 0, &mut c)?;
                self.cod = c;
                self.coc.clear();
            }
            0x53 => {
                let i = be(d, 0, wide)?;
                let mut c = self.cod.clone();
                coding(d, wide + 1, be(d, wide, 1)? & 1 != 0, &mut c)?;
                self.coc.insert(i, c);
            }
            0x5c => {
                self.qcd = quant(d)?;
                self.qcc.clear();
            }
            0x5d => {
                self.qcc.insert(be(d, 0, wide)?, quant(&d[wide..])?);
            }
            0x5e => {
                self.roi.insert(be(d, 0, wide)?, be(d, wide + 1, 1)?.min(31) as u32);
            }
            0x5f => {
                let n = 5 + 2 * wide;
                for c in d.chunks_exact(n) {
                    let mut c1 = be(c, 4 + wide, wide)?;
                    if c1 == 0 {
                        c1 = 1 << 14;
                    }
                    self.poc.push(Poc { r0: be(c, 0, 1)?, c0: be(c, 1, wide)?, l1: be(c, 1 + wide, 2)?, r1: be(c, 3 + wide, 1)?, c1, order: c[n - 1] });
                }
            }
            _ => {}
        }
        Some(())
    }

    fn cod(&self, c: usize) -> &Cod {
        self.coc.get(&c).unwrap_or(&self.cod)
    }

    fn qcd(&self, c: usize) -> &Qcd {
        self.qcc.get(&c).unwrap_or(&self.qcd)
    }
}

struct Tile {
    set: Set,
    data: Vec<u8>,
    /// Ayrı verilen paket başlıkları (PPT/PPM)
    heads: Vec<u8>,
}

fn stream(d: &[u8], size: (f32, f32)) -> Option<Pixels> {
    if !d.starts_with(&[0xff, 0x4f]) {
        return None;
    }
    let mut p = 2;
    let mut set = Set::default();
    let mut comps: Vec<Comp> = Vec::new();
    // x1 y1 x0 y0 karo boyu ve başlangıcı
    let mut z = [0usize; 8];
    let mut tiles: BTreeMap<usize, Tile> = BTreeMap::new();
    let mut cur: Option<(usize, usize)> = None;
    let mut ppm: Vec<u8> = Vec::new();
    while p + 4 <= d.len() {
        if d[p] != 0xff {
            break;
        }
        let kind = d[p + 1];
        if kind == 0xd9 {
            break;
        }
        if kind == 0x93 {
            // Karo parçasının verisi
            let (i, end) = cur.take()?;
            let end = if end <= p { d.len() } else { end.min(d.len()) };
            let t = tiles.get_mut(&i)?;
            let from = (p + 2).min(end);
            if !ppm.is_empty() {
                let n = be(&ppm, 0, 4)?.min(ppm.len() - 4);
                t.heads.extend_from_slice(&ppm[4..4 + n]);
                ppm.drain(..4 + n);
            }
            t.data.extend_from_slice(&d[from..end]);
            p = end;
            continue;
        }
        let n = be(d, p + 2, 2)?;
        let body = d.get(p + 4..(p + 2 + n).min(d.len()))?;
        match kind {
            0x51 => {
                for (i, v) in z.iter_mut().enumerate() {
                    *v = be(body, 2 + i * 4, 4)?;
                }
                let n = be(body, 34, 2)?;
                for i in 0..n {
                    let b = be(body, 36 + i * 3, 1)?;
                    comps.push(Comp { prec: (b & 127) as u32 + 1, signed: b & 128 != 0, dx: be(body, 37 + i * 3, 1)?.max(1), dy: be(body, 38 + i * 3, 1)?.max(1) });
                }
                if z[4] == 0 || z[5] == 0 || z[0] <= z[2] || z[1] <= z[3] || comps.iter().any(|c| c.prec > 31) || comps.is_empty() || z[6] > z[2] || z[7] > z[3] {
                    return None;
                }
            }
            0x90 => {
                let i = be(body, 0, 2)?;
                let len = be(body, 2, 4)?;
                cur = Some((i, if len == 0 { d.len() } else { p + len }));
                tiles.entry(i).or_insert_with(|| Tile { set: set.clone(), data: Vec::new(), heads: Vec::new() });
            }
            0x60 => ppm.extend_from_slice(body.get(1..)?),
            0x61 => {
                if let Some((i, _)) = cur {
                    tiles.get_mut(&i)?.heads.extend_from_slice(body.get(1..)?);
                }
            }
            k => match cur {
                Some((i, _)) => tiles.get_mut(&i)?.set.marker(k, body, comps.len())?,
                None => set.marker(k, body, comps.len())?,
            },
        }
        p += 2 + n;
    }
    let [x1, y1, x0, y0, tw, th, tx, ty] = z;
    if comps.is_empty() {
        return None;
    }
    // Gösterilecek boydan çok büyükse ince basamaklar hiç çözülmez
    let least = tiles.values().flat_map(|t| (0..comps.len()).map(|c| t.set.cod(c).levels)).min()?;
    let mut skip = 0;
    while skip < least && ((x1 - x0) >> (skip + 1)) as f32 >= size.0 && ((y1 - y0) >> (skip + 1)) as f32 >= size.1 && size.0 > 0.0 {
        skip += 1;
    }
    let up = |v: usize| v.div_ceil(1 << skip);
    let (w, h) = (up(x1) - up(x0), up(y1) - up(y0));
    if w.checked_mul(h)?.checked_mul(comps.len())? > MOST * 2 {
        return None;
    }
    let mut planes: Vec<Plane> = comps
        .iter()
        .map(|c| {
            let (cx0, cy0) = (up(x0.div_ceil(c.dx)), up(y0.div_ceil(c.dy)));
            let (w, h) = (up(x1.div_ceil(c.dx)) - cx0, up(y1.div_ceil(c.dy)) - cy0);
            Plane { w, h, dx: c.dx, dy: c.dy, prec: c.prec, signed: c.signed, d: vec![0.0; w * h], x0: cx0, y0: cy0 }
        })
        .collect();
    let across = (x1 - tx).div_ceil(tw);
    for (i, t) in &tiles {
        let (px, py) = (i % across, i / across);
        let area = [(tx + px * tw).max(x0), (ty + py * th).max(y0), (tx + (px + 1) * tw).min(x1), (ty + (py + 1) * th).min(y1)];
        if area[0] < area[2] && area[1] < area[3] {
            tile(t, &comps, area, skip, &mut planes);
        }
    }
    Some(Pixels { w, h, planes })
}

// ─────────────────────────────── Karo ───────────────────────────────

/// Etiket ağacı
struct Tree {
    /// Basamaklar: genişlik, ilk düğüm
    levels: Vec<(usize, usize)>,
    /// değer, bilinen alt sınır
    nodes: Vec<(u32, bool)>,
}

impl Tree {
    fn new(w: usize, h: usize) -> Tree {
        let (mut w, mut h, mut n) = (w, h, 0);
        let mut levels = Vec::new();
        loop {
            levels.push((w, n));
            n += w * h;
            if w * h <= 1 {
                break;
            }
            (w, h) = (w.div_ceil(2), h.div_ceil(2));
        }
        Tree { levels, nodes: vec![(0, false); n] }
    }

    /// Değer `limit`ten küçükse değeri verir.
    fn get(&mut self, b: &mut Head, x: usize, y: usize, limit: u32) -> Option<u32> {
        let mut low = 0;
        for l in (0..self.levels.len()).rev() {
            let (w, from) = self.levels[l];
            let n = &mut self.nodes[from + (y >> l) * w + (x >> l)];
            n.0 = n.0.max(low);
            while !n.1 && n.0 < limit {
                if b.bit() == 1 { n.1 = true } else { n.0 += 1 }
            }
            low = n.0;
            if !n.1 {
                return None;
            }
        }
        Some(low)
    }
}

/// Paket başlığı bitleri: 0xff'ten sonra bir bit doldurulur
struct Head<'a> {
    d: &'a [u8],
    p: usize,
    buf: u8,
    left: u32,
}

impl Head<'_> {
    fn bit(&mut self) -> u32 {
        if self.left == 0 {
            let old = self.buf;
            self.buf = self.d.get(self.p).copied().unwrap_or(0xff);
            self.p += 1;
            self.left = if old == 0xff { 7 } else { 8 };
        }
        self.left -= 1;
        (self.buf >> self.left & 1) as u32
    }
    fn get(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |v, _| v << 1 | self.bit())
    }
    fn end(&mut self) {
        if self.buf == 0xff {
            self.p += 1;
        }
        (self.left, self.buf) = (0, 0);
    }
}

struct Block {
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    seen: bool,
    zeros: u32,
    lblock: u32,
    passes: u32,
    /// Kod parçaları: geçiş sayısı, en çok geçiş, veri aralıkları
    parts: Vec<(u32, u32, Vec<(usize, usize)>)>,
}

struct Precinct {
    /// Bant başına: blokların en ve boy sayısı, bloklar, ağaçlar
    bands: Vec<(usize, Vec<Block>, Tree, Tree)>,
}

struct Band {
    /// 0 LL, 1 HL, 2 LH, 3 HH
    kind: usize,
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    /// Mb: bit düzlemi sayısı
    planes: u32,
    step: f32,
}

struct Res {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    /// log2 bölge boyu, bölge sayıları
    pw: u32,
    ph: u32,
    across: usize,
    down: usize,
    bands: Vec<Band>,
    precincts: Vec<Precinct>,
}

/// Bir kod parçasının alabileceği geçiş sayısı
fn room(style: u8, passes: u32) -> u32 {
    if style & 4 != 0 {
        1
    } else if style & 1 != 0 {
        if passes < 10 {
            10 - passes
        } else if (passes - 10).is_multiple_of(3) {
            2
        } else {
            1
        }
    } else {
        u32::MAX
    }
}

fn tile(t: &Tile, comps: &[Comp], area: [usize; 4], skip: usize, planes: &mut [Plane]) -> Option<()> {
    let set = &t.set;
    let mut all: Vec<Vec<Res>> = Vec::new();
    for (ci, c) in comps.iter().enumerate() {
        let cod = set.cod(ci);
        let q = set.qcd(ci);
        let l = cod.levels;
        let tc = [area[0].div_ceil(c.dx), area[1].div_ceil(c.dy), area[2].div_ceil(c.dx), area[3].div_ceil(c.dy)];
        let mut list = Vec::new();
        for r in 0..=l {
            let k = 1usize.checked_shl((l - r) as u32)?;
            let [x0, y0, x1, y1] = tc.map(|v| v.div_ceil(k));
            let (pw, ph) = cod.precincts[r];
            let count = |a: usize, b: usize, p: u32| if b > a { b.div_ceil(1 << p) - (a >> p) } else { 0 };
            let (across, down) = (count(x0, x1, pw), count(y0, y1, ph));
            if across.checked_mul(down)? > 1 << 22 || r > 0 && (pw == 0 || ph == 0) {
                return None;
            }
            let nb = if r == 0 { l } else { l - r + 1 } as u32;
            let mut bands = Vec::new();
            for kind in if r == 0 { 0..1 } else { 1..4usize } {
                let half = if nb == 0 { 0 } else { 1usize << (nb - 1) };
                let cut = |v: usize, odd: usize| v.saturating_sub(half * odd).div_ceil(1 << nb);
                let (xo, yo) = (kind & 1, kind >> 1);
                let b = [cut(tc[0], xo), cut(tc[1], yo), cut(tc[2], xo), cut(tc[3], yo)];
                let i = if r == 0 { 0 } else { 3 * (r - 1) + kind };
                let (e, m) = if q.style == 1 {
                    let s = q.steps.first()?;
                    (s.0.saturating_sub(if r == 0 { 0 } else { r as u32 - 1 }), s.1)
                } else {
                    q.steps.get(i).copied().unwrap_or((c.prec, 0))
                };
                let gain = [0, 1, 1, 2][kind];
                let step = if cod.exact { 1.0 } else { libm::powf(2.0, (c.prec + gain) as f32 - e as f32) * (1.0 + m as f32 / 2048.0) };
                bands.push(Band { kind, x0: b[0], y0: b[1], w: b[2] - b[0].min(b[2]), h: b[3] - b[1].min(b[3]), planes: (q.guard + e).saturating_sub(1), step });
            }
            // Bölgelere düşen kod blokları
            let s = (r > 0) as u32;
            let (bw, bh) = (cod.cw.min(pw - s.min(pw)), cod.ch.min(ph - s.min(ph)));
            let mut precincts = Vec::new();
            for py in 0..down {
                for px in 0..across {
                    let mut v = Vec::new();
                    for b in &bands {
                        let side = |i: usize, first: usize, p: u32, lo: usize, n: usize| {
                            let a = (((first >> p) + i) << p) >> s;
                            let e = (((first >> p) + i + 1) << p) >> s;
                            (a.max(lo), e.min(lo + n))
                        };
                        let (bx0, bx1) = side(px, x0, pw, b.x0, b.w);
                        let (by0, by1) = side(py, y0, ph, b.y0, b.h);
                        let mut blocks = Vec::new();
                        let (mut nx, mut ny) = (0, 0);
                        if bx0 < bx1 && by0 < by1 {
                            let (cx, cy) = (bx0 >> bw, by0 >> bh);
                            (nx, ny) = (bx1.div_ceil(1 << bw) - cx, by1.div_ceil(1 << bh) - cy);
                            for j in cy..cy + ny {
                                for i in cx..cx + nx {
                                    let (x, y) = ((i << bw).max(bx0), (j << bh).max(by0));
                                    let (xe, ye) = (((i + 1) << bw).min(bx1), ((j + 1) << bh).min(by1));
                                    blocks.push(Block { x0: x - b.x0, y0: y - b.y0, w: xe - x, h: ye - y, seen: false, zeros: 0, lblock: 3, passes: 0, parts: Vec::new() });
                                }
                            }
                        }
                        v.push((nx, blocks, Tree::new(nx, ny), Tree::new(nx, ny)));
                    }
                    precincts.push(Precinct { bands: v });
                }
            }
            list.push(Res { x0, y0, x1, y1, pw, ph, across, down, bands, precincts });
        }
        all.push(list);
    }
    packets(t, comps, area, &mut all);
    // Kod blokları, ters dalgacık
    let mut out: Vec<(Vec<f32>, usize, usize)> = Vec::new();
    for (ci, list) in all.iter().enumerate() {
        let cod = set.cod(ci);
        let roi = set.roi.get(&ci).copied().unwrap_or(0);
        let top = cod.levels - skip.min(cod.levels);
        let mut low: Vec<f32> = Vec::new();
        for (r, res) in list.iter().enumerate().take(top + 1) {
            let mut bands: Vec<Vec<f32>> = res.bands.iter().map(|b| vec![0.0; b.w * b.h]).collect();
            for p in &res.precincts {
                for (bi, (_, blocks, ..)) in p.bands.iter().enumerate() {
                    for b in blocks.iter().filter(|b| b.passes > 0) {
                        block(b, &t.data, &res.bands[bi], cod, roi, &mut bands[bi]);
                    }
                }
            }
            low = if r == 0 { bands.swap_remove(0) } else { join(&low, &bands, &list[r - 1], res, cod.exact) };
        }
        let r = &list[top];
        out.push((low, r.x1 - r.x0, r.y1 - r.y0));
    }
    if set.cod.mix && out.len() >= 3 && out[0].0.len() == out[1].0.len() && out[0].0.len() == out[2].0.len() {
        for i in 0..out[0].0.len() {
            let (a, b, c) = (out[0].0[i], out[1].0[i], out[2].0[i]);
            let v = if set.cod(0).exact {
                let g = a - floor((b + c) / 4.0);
                [c + g, g, b + g]
            } else {
                [a + 1.402 * c, a - 0.344_136 * b - 0.714_136 * c, a + 1.772 * b]
            };
            for (o, v) in out.iter_mut().zip(v) {
                o.0[i] = v;
            }
        }
    }
    for (ci, (d, w, _)) in out.iter().enumerate() {
        let r = &all[ci][set.cod(ci).levels - skip.min(set.cod(ci).levels)];
        let p = &mut planes[ci];
        let off = if p.signed { 0.0 } else { (1u64 << (p.prec - 1)) as f32 };
        for (j, row) in d.chunks_exact((*w).max(1)).enumerate() {
            let at = (r.y0 + j - p.y0) * p.w + r.x0 - p.x0;
            let Some(o) = p.d.get_mut(at..at + *w) else { break };
            for (o, v) in o.iter_mut().zip(row) {
                *o = v + off;
            }
        }
    }
    Some(())
}

/// Paketlerin sırası ve okunması
fn packets(t: &Tile, comps: &[Comp], area: [usize; 4], all: &mut [Vec<Res>]) {
    let set = &t.set;
    let most = all.iter().map(|r| r.len()).max().unwrap_or(0);
    let layers = set.cod.layers;
    let whole = [Poc { r0: 0, c0: 0, l1: layers, r1: most, c1: comps.len(), order: set.cod.order }];
    let list: &[Poc] = if set.poc.is_empty() { &whole } else { &set.poc };
    // Katman sırası bölge başına ilerler
    let mut done: BTreeMap<(usize, usize, usize), usize> = BTreeMap::new();
    let mut at = Cursor { p: 0, h: 0 };
    for o in list {
        let (c1, r1, l1) = (o.c1.min(comps.len()), o.r1.min(most), o.l1.min(layers));
        let mut go = |all: &mut [Vec<Res>], l: usize, r: usize, c: usize, k: usize| -> bool {
            let next = done.entry((c, r, k)).or_insert(0);
            if *next > l {
                return true;
            }
            *next = l + 1;
            packet(t, set.cod(c), &mut all[c][r].precincts[k], l as u32, &mut at).is_some()
        };
        // Konuma göre sıralar: bölgenin sol üst köşesi
        let spots = |all: &[Vec<Res>], c: usize, r: usize| -> Vec<(usize, usize, usize)> {
            let res = &all[c][r];
            let k = all[c].len() - 1 - r;
            let mut v = Vec::new();
            for j in 0..res.down {
                for i in 0..res.across {
                    let y = if j == 0 { area[1] } else { ((res.y0 >> res.ph) + j) << (res.ph as usize + k) };
                    let x = if i == 0 { area[0] } else { ((res.x0 >> res.pw) + i) << (res.pw as usize + k) };
                    v.push((if j == 0 { y } else { y * comps[c].dy }, if i == 0 { x } else { x * comps[c].dx }, j * res.across + i));
                }
            }
            v
        };
        let mut seq: Vec<(usize, usize, usize, usize)> = Vec::new();
        match o.order {
            0 | 1 => {
                let (a, b) = if o.order == 0 { (l1, r1) } else { (r1, l1) };
                'all: for i in 0..a {
                    for j in 0..b {
                        let (l, r) = if o.order == 0 { (i, j) } else { (j, i) };
                        if r < o.r0 {
                            continue;
                        }
                        for c in o.c0..c1 {
                            if r >= all[c].len() {
                                continue;
                            }
                            for k in 0..all[c][r].precincts.len() {
                                if !go(all, l, r, c, k) {
                                    break 'all;
                                }
                            }
                        }
                    }
                }
                continue;
            }
            2 => {
                for r in o.r0..r1 {
                    let mut v: Vec<(usize, usize, usize, usize)> = Vec::new();
                    for c in (o.c0..c1).filter(|c| r < all[*c].len()) {
                        v.extend(spots(all, c, r).into_iter().map(|s| (s.0, s.1, c, s.2)));
                    }
                    v.sort_unstable();
                    seq.extend(v.into_iter().map(|s| (r, s.2, s.3, 0)));
                }
            }
            3 => {
                let mut v = Vec::new();
                for c in o.c0..c1 {
                    for r in o.r0..r1.min(all[c].len()) {
                        v.extend(spots(all, c, r).into_iter().map(|s| (s.0, s.1, c, r, s.2)));
                    }
                }
                v.sort_unstable();
                seq.extend(v.into_iter().map(|s| (s.3, s.2, s.4, 0)));
            }
            _ => {
                for c in o.c0..c1 {
                    let mut v = Vec::new();
                    for r in o.r0..r1.min(all[c].len()) {
                        v.extend(spots(all, c, r).into_iter().map(|s| (s.0, s.1, r, s.2)));
                    }
                    v.sort_unstable();
                    seq.extend(v.into_iter().map(|s| (s.2, c, s.3, 0)));
                }
            }
        }
        'seq: for (r, c, k, _) in seq {
            for l in 0..l1 {
                if !go(all, l, r, c, k) {
                    break 'seq;
                }
            }
        }
    }
}

struct Cursor {
    p: usize,
    /// Ayrı başlık akışındaki yer
    h: usize,
}

fn packet(t: &Tile, cod: &Cod, p: &mut Precinct, layer: u32, at: &mut Cursor) -> Option<()> {
    let d = &t.data;
    let apart = !t.heads.is_empty();
    if at.p >= d.len() && !apart || apart && at.h >= t.heads.len() {
        return None;
    }
    if d.get(at.p..at.p + 2) == Some(&[0xff, 0x91]) {
        at.p += 6;
    }
    let src: &[u8] = if apart { &t.heads } else { d };
    let mut b = Head { d: src, p: if apart { at.h } else { at.p }, buf: 0, left: 0 };
    // (bant, blok, parça, uzunluk)
    let mut todo: Vec<(usize, usize, usize, usize)> = Vec::new();
    if b.bit() == 1 {
        for (bi, (nx, blocks, inc, zero)) in p.bands.iter_mut().enumerate() {
            for (i, k) in blocks.iter_mut().enumerate() {
                let (x, y) = (i % *nx, i / *nx);
                if k.seen {
                    if b.bit() == 0 {
                        continue;
                    }
                } else {
                    if inc.get(&mut b, x, y, layer + 1).is_none() {
                        continue;
                    }
                    let mut z = 1;
                    k.zeros = loop {
                        if let Some(v) = zero.get(&mut b, x, y, z) {
                            break v;
                        }
                        z += 1;
                        if z > 80 {
                            return None;
                        }
                    };
                    k.seen = true;
                }
                let mut n = if b.bit() == 0 {
                    1
                } else if b.bit() == 0 {
                    2
                } else {
                    match b.get(2) {
                        3 => match b.get(5) {
                            31 => 37 + b.get(7),
                            v => 6 + v,
                        },
                        v => 3 + v,
                    }
                };
                while b.bit() == 1 {
                    k.lblock += 1;
                    if k.lblock > 31 {
                        return None;
                    }
                }
                while n > 0 {
                    if k.parts.last().is_none_or(|s| s.0 >= s.1) {
                        k.parts.push((0, room(cod.style, k.passes), Vec::new()));
                    }
                    let i2 = k.parts.len() - 1;
                    let s = &mut k.parts[i2];
                    let take = n.min(s.1 - s.0);
                    let len = b.get((k.lblock + take.ilog2()).min(32)) as usize;
                    s.0 += take;
                    k.passes += take;
                    n -= take;
                    todo.push((bi, i, i2, len));
                }
            }
        }
    }
    b.end();
    if apart {
        at.h = b.p
    } else {
        at.p = b.p
    }
    let src: &[u8] = if apart { &t.heads } else { d };
    let h = if apart { &mut at.h } else { &mut at.p };
    if cod.eph && src.get(*h..*h + 2) == Some(&[0xff, 0x92]) {
        *h += 2;
    }
    for (bi, i, s, len) in todo {
        let from = at.p.min(d.len());
        let to = from.saturating_add(len).min(d.len());
        p.bands[bi].1[i].parts[s].2.push((from, to));
        at.p = from.saturating_add(len);
    }
    Some(())
}

// ─────────────────────────────── Kod bloğu ───────────────────────────────

const SIG: u8 = 1;
const NEG: u8 = 2;
const DONE: u8 = 4;
const AGAIN: u8 = 8;

/// Aritmetik ya da ham bitler
enum Coder<'a> {
    Mq(Mq<'a>),
    Raw(Head<'a>),
}

fn block(b: &Block, data: &[u8], band: &Band, cod: &Cod, roi: u32, out: &mut [f32]) {
    let (w, h) = (b.w, b.h);
    let s = w + 2;
    // Kenarlıklı bayraklar
    let mut fl = vec![0u8; s * (h + 2)];
    let mut mag = vec![0u32; w * h];
    let planes = band.planes + roi;
    let Some(mut bit) = planes.checked_sub(b.zeros + 1).filter(|v| *v < 31) else { return };
    let fresh = || {
        let mut c = [0u8; 19];
        (c[0], c[17], c[18]) = (4 << 1, 3 << 1, 46 << 1);
        c
    };
    let mut cx = fresh();
    let causal = cod.style & 8 != 0;
    let mut kind = 2;
    let mut count = 0u32;
    let hv = band.kind;
    let mut last = bit;
    'all: for part in &b.parts {
        let joined: Vec<u8> = part.2.iter().flat_map(|r| data[r.0..r.1].iter().copied()).collect();
        let raw = cod.style & 1 != 0 && count >= 10 && kind != 2;
        let mut m = if raw { Coder::Raw(Head { d: &joined, p: 0, buf: 0, left: 0 }) } else { Coder::Mq(Mq::new(&joined)) };
        for _ in 0..part.0 {
            let one = 1u32 << bit;
            last = bit;
            // Komşu bayrakları; `causal`: alttaki şerit görülmez
            let near = |fl: &[u8], p: usize, low: bool| -> [u8; 8] {
                let z = |v: u8| if low { 0 } else { v };
                [fl[p - 1], fl[p + 1], fl[p - s], z(fl[p + s]), fl[p - s - 1], fl[p - s + 1], z(fl[p + s - 1]), z(fl[p + s + 1])]
            };
            let zero = |n: &[u8; 8]| -> usize {
                let c = |i: usize| (n[i] & SIG) as usize;
                let (mut x, mut y, d) = (c(0) + c(1), c(2) + c(3), c(4) + c(5) + c(6) + c(7));
                if hv == 3 {
                    return match (d, x + y) {
                        (3.., _) => 8,
                        (2, 1..) => 7,
                        (2, 0) => 6,
                        (1, 2..) => 5,
                        (1, 1) => 4,
                        (1, 0) => 3,
                        (_, v) => v.min(2),
                    };
                }
                if hv == 1 {
                    core::mem::swap(&mut x, &mut y);
                }
                match (x, y, d) {
                    (2, ..) => 8,
                    (1, 1.., _) => 7,
                    (1, 0, 1..) => 6,
                    (1, 0, 0) => 5,
                    (0, 2, _) => 4,
                    (0, 1, _) => 3,
                    (0, 0, d) => d.min(2),
                    _ => 0,
                }
            };
            let sign = |m: &mut Coder, cx: &mut [u8; 19], n: &[u8; 8]| -> u8 {
                let v = |i: usize| {
                    if n[i] & SIG == 0 {
                        0i32
                    } else if n[i] & NEG != 0 {
                        -1
                    } else {
                        1
                    }
                };
                let (x, y) = ((v(0) + v(1)).clamp(-1, 1), (v(2) + v(3)).clamp(-1, 1));
                let (c, flip) = match (x, y) {
                    (1, 1) => (13, 0),
                    (1, 0) => (12, 0),
                    (1, -1) => (11, 0),
                    (0, 1) => (10, 0),
                    (0, 0) => (9, 0),
                    (0, -1) => (10, 1),
                    (-1, 1) => (11, 1),
                    (-1, 0) => (12, 1),
                    _ => (13, 1),
                };
                let b = match m {
                    Coder::Mq(m) => m.bit(&mut cx[c]) ^ flip,
                    Coder::Raw(r) => r.bit(),
                };
                if b == 1 { NEG } else { 0 }
            };
            for y0 in (0..h).step_by(4) {
                for x in 0..w {
                    let mut y = y0;
                    let end = (y0 + 4).min(h);
                    if kind == 2 && end == y0 + 4 {
                        // Dört pikselin hepsi ve komşuları boşsa tek bit
                        let quiet = (y0..end).all(|y| {
                            let p = (y + 1) * s + x + 1;
                            fl[p] & (SIG | DONE) == 0 && near(&fl, p, causal && y == end - 1).iter().all(|v| v & SIG == 0)
                        });
                        if quiet && let Coder::Mq(m2) = &mut m {
                            if m2.bit(&mut cx[17]) == 0 {
                                continue;
                            }
                            let r = m2.bit(&mut cx[18]) << 1;
                            y += (r | m2.bit(&mut cx[18])) as usize;
                            let p = (y + 1) * s + x + 1;
                            let n = near(&fl, p, causal && y == end - 1);
                            fl[p] |= SIG | sign(&mut m, &mut cx, &n);
                            mag[y * w + x] |= one;
                            y += 1;
                        }
                    }
                    for y in y..end {
                        let p = (y + 1) * s + x + 1;
                        let f = fl[p];
                        let low = causal && y == y0 + 3;
                        match kind {
                            0 | 2 => {
                                if f & SIG != 0 || kind == 2 && f & DONE != 0 {
                                    continue;
                                }
                                let n = near(&fl, p, low);
                                let c = zero(&n);
                                if kind == 0 && c == 0 {
                                    continue;
                                }
                                let v = match &mut m {
                                    Coder::Mq(m) => m.bit(&mut cx[c]),
                                    Coder::Raw(r) => r.bit(),
                                };
                                if v == 1 {
                                    fl[p] |= SIG | sign(&mut m, &mut cx, &n);
                                    mag[y * w + x] |= one;
                                }
                                if kind == 0 {
                                    fl[p] |= DONE;
                                }
                            }
                            _ => {
                                if f & SIG == 0 || f & DONE != 0 {
                                    continue;
                                }
                                let c = if f & AGAIN != 0 {
                                    16
                                } else if near(&fl, p, low).iter().any(|v| v & SIG != 0) {
                                    15
                                } else {
                                    14
                                };
                                let v = match &mut m {
                                    Coder::Mq(m) => m.bit(&mut cx[c]),
                                    Coder::Raw(r) => r.bit(),
                                };
                                mag[y * w + x] |= v << bit;
                                fl[p] |= AGAIN;
                            }
                        }
                    }
                }
            }
            if kind == 2 {
                if cod.style & 32 != 0
                    && let Coder::Mq(m) = &mut m
                {
                    for _ in 0..4 {
                        m.bit(&mut cx[18]);
                    }
                }
                fl.iter_mut().for_each(|f| *f &= !DONE);
                kind = 0;
                if bit == 0 {
                    break 'all;
                }
                bit -= 1;
            } else {
                kind += 1;
            }
            if cod.style & 2 != 0 {
                cx = fresh();
            }
            count += 1;
        }
    }
    let half = if cod.exact && last == 0 { 0.0 } else { 0.5 * (1u32 << last) as f32 };
    for y in 0..h {
        let row = &mut out[(b.y0 + y) * band.w + b.x0..][..w];
        for (x, o) in row.iter_mut().enumerate() {
            let mut m = mag[y * w + x];
            if m == 0 {
                continue;
            }
            let mut half = half;
            if roi > 0 && m >> roi != 0 {
                m >>= roi;
                half /= (1u32 << roi) as f32;
            }
            let mut v = m as f32 + half;
            if cod.exact {
                v = floor(v);
            }
            v *= band.step;
            *o = if fl[(y + 1) * s + x + 1] & NEG != 0 { -v } else { v };
        }
    }
}

// ─────────────────────────────── Dalgacık ───────────────────────────────

/// Alt çözünürlük ve üç banttan bir üst çözünürlük
fn join(low: &[f32], bands: &[Vec<f32>], under: &Res, r: &Res, exact: bool) -> Vec<f32> {
    let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
    let mut out = vec![0f32; w * h];
    let (lw, _) = (under.x1 - under.x0, 0);
    // Çift koordinatlar alçak, tekler yüksek geçiren
    for y in 0..h {
        let (yo, j) = ((r.y0 + y) & 1, y);
        for x in 0..w {
            let xo = (r.x0 + x) & 1;
            let (src, sw, bx, by): (&[f32], usize, usize, usize) = match (xo, yo) {
                (0, 0) => (low, lw, under.x0, under.y0),
                (1, 0) => (&bands[0], r.bands[0].w, r.bands[0].x0, r.bands[0].y0),
                (0, 1) => (&bands[1], r.bands[1].w, r.bands[1].x0, r.bands[1].y0),
                _ => (&bands[2], r.bands[2].w, r.bands[2].x0, r.bands[2].y0),
            };
            let (i, k) = ((r.x0 + x) / 2 - bx, (r.y0 + j) / 2 - by);
            out[y * w + x] = src.get(k * sw + i).copied().unwrap_or(0.0);
        }
    }
    let mut line = vec![0f32; w.max(h) + 8];
    for row in out.chunks_exact_mut(w.max(1)) {
        line[4..4 + w].copy_from_slice(row);
        lift(&mut line[..w + 8], r.x0 & 1, exact);
        row.copy_from_slice(&line[4..4 + w]);
    }
    for x in 0..w {
        for y in 0..h {
            line[4 + y] = out[y * w + x];
        }
        lift(&mut line[..h + 8], r.y0 & 1, exact);
        for y in 0..h {
            out[y * w + x] = line[4 + y];
        }
    }
    out
}

/// `v[4..n+4]` yerinde çevrilir; `odd`: ilk örnek tek koordinatta
fn lift(v: &mut [f32], odd: usize, exact: bool) {
    let n = v.len() - 8;
    if n == 0 {
        return;
    }
    if n == 1 {
        if odd == 1 && exact {
            v[4] /= 2.0;
        }
        return;
    }
    // Uçlar aynalanır
    let mirror = |i: isize| {
        let p = 2 * (n as isize - 1);
        let m = i.rem_euclid(p);
        m.min(p - m) as usize
    };
    for k in 1..=4usize {
        v[4 - k] = v[4 + mirror(-(k as isize))];
        v[3 + n + k] = v[4 + mirror((n - 1 + k) as isize)];
    }
    let len = v.len();
    // `side` 0: çift koordinatlar; kenarda `edge` örnek hesaplanmaz
    let step = |v: &mut [f32], side: usize, edge: usize, k: f32| {
        let mut i = edge + (edge + odd + side) % 2;
        while i < len - edge {
            v[i] -= k * (v[i - 1] + v[i + 1]);
            i += 2;
        }
    };
    if exact {
        let mut i = 1 + (1 + odd) % 2;
        while i < len - 1 {
            v[i] -= floor((v[i - 1] + v[i + 1] + 2.0) / 4.0);
            i += 2;
        }
        let mut i = 2 + (3 + odd) % 2;
        while i < len - 2 {
            v[i] += floor((v[i - 1] + v[i + 1]) / 2.0);
            i += 2;
        }
        return;
    }
    const K: f32 = 1.230_174_1;
    for (i, x) in v.iter_mut().enumerate() {
        *x *= if (i + odd).is_multiple_of(2) { K } else { 1.0 / K };
    }
    step(v, 0, 1, 0.443_506_85);
    step(v, 1, 2, 0.882_911_1);
    step(v, 0, 3, -0.052_980_12);
    step(v, 1, 4, -1.586_134_3);
}
