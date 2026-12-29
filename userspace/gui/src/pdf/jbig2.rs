//! JBIG2 (ITU-T T.88): taranmış siyah-beyaz sayfalar. PDF içindeki, dosya
//! başlığı olmayan biçim.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;

use super::fax;
use super::mq::Mq;

const MOST: usize = 1 << 27;

#[derive(Clone, Default)]
struct Bitmap {
    w: usize,
    h: usize,
    /// Piksel başına bir bayt, 1 siyah
    d: Vec<u8>,
}

impl Bitmap {
    fn new(w: usize, h: usize, v: u8) -> Option<Bitmap> {
        if w.checked_mul(h)? > MOST {
            return None;
        }
        Some(Bitmap { w, h, d: vec![v; w * h] })
    }

    #[inline]
    fn get(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h { 0 } else { self.d[y as usize * self.w + x as usize] as u32 }
    }

    fn draw(&mut self, b: &Bitmap, x: i32, y: i32, op: u32) {
        for j in 0..b.h as i32 {
            let v = y.saturating_add(j);
            if v < 0 || v as usize >= self.h {
                continue;
            }
            let (from, to) = ((-(x as i64)).max(0), (self.w as i64 - x as i64).min(b.w as i64));
            if from >= to {
                continue;
            }
            let src = &b.d[j as usize * b.w..][from as usize..to as usize];
            let dst = &mut self.d[v as usize * self.w..][(x as i64 + from) as usize..(x as i64 + to) as usize];
            for (d, s) in dst.iter_mut().zip(src) {
                *d = match op {
                    0 => *d | s,
                    1 => *d & s,
                    2 => *d ^ s,
                    3 => (*d ^ s) ^ 1,
                    _ => *s,
                };
            }
        }
    }

    fn cut(&self, x: usize, w: usize) -> Bitmap {
        let d = (0..self.h).flat_map(|y| self.d[y * self.w + x..y * self.w + x + w].iter().copied()).collect();
        Bitmap { w, h: self.h, d }
    }

    fn unpack(p: &[u8], w: usize, h: usize) -> Option<Bitmap> {
        let mut b = Bitmap::new(w, h, 0)?;
        let s = w.div_ceil(8);
        for y in 0..h {
            for x in 0..w {
                b.d[y * w + x] = p.get(y * s + x / 8).map_or(0, |v| v >> (7 - x % 8) & 1);
            }
        }
        Some(b)
    }
}

fn mmr(d: &[u8], w: usize, h: usize) -> Option<(Bitmap, usize)> {
    if w.checked_mul(h)? > MOST {
        return None;
    }
    let (p, n) = fax::decode(d, &fax::Options { k: -1, columns: w, rows: h, align: false, end_block: true });
    Some((Bitmap::unpack(&p, w, h)?, n))
}

// ─────────────────────────────── Sayılar ───────────────────────────────

/// Aritmetik tamsayı çözücülerinin bağlamları
struct Ints {
    /// DT FS DS IT RI RDW RDH RDX RDY DH DW EX AI
    cx: Vec<[u8; 512]>,
    id: Vec<u8>,
}

const DT: usize = 0;
const FS: usize = 1;
const DS: usize = 2;
const IT: usize = 3;
const RI: usize = 4;
const RDW: usize = 5;
const RDH: usize = 6;
const RDX: usize = 7;
const RDY: usize = 8;
const DH: usize = 9;
const DW: usize = 10;
const EX: usize = 11;
const AI: usize = 12;

impl Ints {
    fn new(bits: u32) -> Ints {
        Ints { cx: vec![[0; 512]; 13], id: vec![0; 1 << bits] }
    }

    /// `None`: bant dışı
    fn get(&mut self, m: &mut Mq, k: usize) -> Option<i32> {
        let cx = &mut self.cx[k];
        let mut prev = 1usize;
        let mut bits = |n: u32| {
            let mut v = 0u32;
            for _ in 0..n {
                let b = m.bit(&mut cx[prev]);
                prev = if prev < 256 { prev << 1 | b as usize } else { (prev << 1 | b as usize) & 511 | 256 };
                v = v << 1 | b;
            }
            v
        };
        let neg = bits(1) == 1;
        let mut v = None;
        for (n, base) in [(2, 0), (4, 4), (6, 20), (8, 84), (12, 340)] {
            if bits(1) == 0 {
                v = Some(bits(n) + base);
                break;
            }
        }
        let v = v.unwrap_or_else(|| bits(32).saturating_add(4436)).min(i32::MAX as u32) as i32;
        if neg && v == 0 { None } else { Some(if neg { -v } else { v }) }
    }

    fn symbol(&mut self, m: &mut Mq, bits: u32) -> usize {
        let mut prev = 1usize;
        for _ in 0..bits {
            prev = prev << 1 | m.bit(&mut self.id[prev]) as usize;
        }
        prev - (1 << bits)
    }
}

// ─────────────────────────────── Huffman ───────────────────────────────

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let v = *self.d.get(self.p / 8)? >> (7 - self.p % 8) & 1;
        self.p += 1;
        Some(v as u32)
    }
    fn get(&mut self, n: u32) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            v = v << 1 | self.bit()?;
        }
        Some(v)
    }
    fn align(&mut self) {
        self.p = self.p.next_multiple_of(8);
    }
    fn rest(&self) -> usize {
        (self.p / 8).min(self.d.len())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Up,
    Down,
    Oob,
}

/// ilk değer, ön ek boyu, aralık biti, tür
type Row = (i32, u8, u8, Kind);

struct Huff {
    rows: Vec<Row>,
    /// Uzunluğa göre: ilk kod, adet, `order` içindeki yer
    len: Vec<(u32, u32, usize)>,
    order: Vec<usize>,
}

impl Huff {
    fn new(rows: Vec<Row>) -> Huff {
        let mut len = Vec::new();
        let mut order = Vec::new();
        let mut code = 0u32;
        let top = rows.iter().map(|r| r.1).max().unwrap_or(0);
        for n in 1..=top {
            code = code.wrapping_shl(1);
            let at = order.len();
            order.extend(rows.iter().enumerate().filter(|r| r.1.1 == n).map(|r| r.0));
            let count = (order.len() - at) as u32;
            len.push((code, count, at));
            code = code.wrapping_add(count);
        }
        Huff { rows, len, order }
    }

    fn row(&self, b: &mut Bits) -> Option<usize> {
        let mut code = 0u32;
        for (first, count, at) in &self.len {
            code = code << 1 | b.bit()?;
            if code.wrapping_sub(*first) < *count {
                return Some(self.order[at + (code - first) as usize]);
            }
        }
        None
    }

    /// Dıştaki `None`: veri bozuk; içteki: bant dışı
    fn get(&self, b: &mut Bits) -> Option<Option<i32>> {
        let (low, _, n, kind) = self.rows[self.row(b)?];
        Some(match kind {
            Kind::Up => Some(low.wrapping_add(b.get(n as u32)? as i32)),
            Kind::Down => Some(low.wrapping_sub(b.get(n as u32)? as i32)),
            Kind::Oob => None,
        })
    }

    /// Hazır tablolar (B.1–B.15). Sonda: alt uç, üst uç, bant dışı (ön ek boyu 0: yok)
    fn standard(i: usize) -> Rc<Huff> {
        type T = (&'static [(i32, u8, u8)], (i32, u8), (i32, u8), u8);
        const T: [T; 15] = [
            (&[(0, 1, 4), (16, 2, 8), (272, 3, 16)], (0, 0), (65808, 3), 0),
            (&[(0, 1, 0), (1, 2, 0), (2, 3, 0), (3, 4, 3), (11, 5, 6)], (0, 0), (75, 6), 6),
            (&[(-256, 8, 8), (0, 1, 0), (1, 2, 0), (2, 3, 0), (3, 4, 3), (11, 5, 6)], (-257, 8), (75, 7), 6),
            (&[(1, 1, 0), (2, 2, 0), (3, 3, 0), (4, 4, 3), (12, 5, 6)], (0, 0), (76, 5), 0),
            (&[(-255, 7, 8), (1, 1, 0), (2, 2, 0), (3, 3, 0), (4, 4, 3), (12, 5, 6)], (-256, 7), (76, 6), 0),
            (
                &[
                    (-2048, 5, 10),
                    (-1024, 4, 9),
                    (-512, 4, 8),
                    (-256, 4, 7),
                    (-128, 5, 6),
                    (-64, 5, 5),
                    (-32, 4, 5),
                    (0, 2, 7),
                    (128, 3, 7),
                    (256, 3, 8),
                    (512, 4, 9),
                    (1024, 4, 10),
                ],
                (-2049, 6),
                (2048, 6),
                0,
            ),
            (
                &[
                    (-1024, 4, 9),
                    (-512, 3, 8),
                    (-256, 4, 7),
                    (-128, 5, 6),
                    (-64, 5, 5),
                    (-32, 4, 5),
                    (0, 4, 5),
                    (32, 5, 5),
                    (64, 5, 6),
                    (128, 4, 7),
                    (256, 3, 8),
                    (512, 3, 9),
                    (1024, 3, 10),
                ],
                (-1025, 5),
                (2048, 5),
                0,
            ),
            (
                &[
                    (-15, 8, 3),
                    (-7, 9, 1),
                    (-5, 8, 1),
                    (-3, 9, 0),
                    (-2, 7, 0),
                    (-1, 4, 0),
                    (0, 2, 1),
                    (2, 5, 0),
                    (3, 6, 0),
                    (4, 3, 4),
                    (20, 6, 1),
                    (22, 4, 4),
                    (38, 4, 5),
                    (70, 5, 6),
                    (134, 5, 7),
                    (262, 6, 7),
                    (390, 7, 8),
                    (646, 6, 10),
                ],
                (-16, 9),
                (1670, 9),
                2,
            ),
            (
                &[
                    (-31, 8, 4),
                    (-15, 9, 2),
                    (-11, 8, 2),
                    (-7, 9, 1),
                    (-5, 7, 1),
                    (-3, 4, 1),
                    (-1, 3, 1),
                    (1, 3, 1),
                    (3, 5, 1),
                    (5, 6, 1),
                    (7, 3, 5),
                    (39, 6, 2),
                    (43, 4, 5),
                    (75, 4, 6),
                    (139, 5, 7),
                    (267, 5, 8),
                    (523, 6, 8),
                    (779, 7, 9),
                    (1291, 6, 11),
                ],
                (-32, 9),
                (3339, 9),
                2,
            ),
            (
                &[
                    (-21, 7, 4),
                    (-5, 8, 0),
                    (-4, 7, 0),
                    (-3, 5, 0),
                    (-2, 2, 2),
                    (2, 5, 0),
                    (3, 6, 0),
                    (4, 7, 0),
                    (5, 8, 0),
                    (6, 2, 6),
                    (70, 5, 5),
                    (102, 6, 5),
                    (134, 6, 6),
                    (198, 6, 7),
                    (326, 6, 8),
                    (582, 6, 9),
                    (1094, 6, 10),
                    (2118, 7, 11),
                ],
                (-22, 8),
                (4166, 8),
                2,
            ),
            (&[(1, 1, 0), (2, 2, 1), (4, 4, 0), (5, 4, 1), (7, 5, 1), (9, 5, 2), (13, 6, 2), (17, 7, 2), (21, 7, 3), (29, 7, 4), (45, 7, 5), (77, 7, 6)], (0, 0), (141, 7), 0),
            (&[(1, 1, 0), (2, 2, 0), (3, 3, 1), (5, 5, 0), (6, 5, 1), (8, 6, 1), (10, 7, 0), (11, 7, 1), (13, 7, 2), (17, 7, 3), (25, 7, 4), (41, 8, 5)], (0, 0), (73, 8), 0),
            (&[(1, 1, 0), (2, 3, 0), (3, 4, 0), (4, 5, 0), (5, 4, 1), (7, 3, 3), (15, 6, 1), (17, 6, 2), (21, 6, 3), (29, 6, 4), (45, 6, 5), (77, 7, 6)], (0, 0), (141, 7), 0),
            (&[(-2, 3, 0), (-1, 3, 0), (0, 1, 0), (1, 3, 0), (2, 3, 0)], (0, 0), (0, 0), 0),
            (&[(-24, 7, 4), (-8, 6, 2), (-4, 5, 1), (-2, 4, 0), (-1, 3, 0), (0, 1, 0), (1, 3, 0), (2, 4, 0), (3, 5, 1), (5, 6, 2), (9, 7, 4)], (-25, 7), (25, 7), 0),
        ];
        let (rows, low, high, oob) = T[i - 1];
        let mut v: Vec<Row> = rows.iter().map(|r| (r.0, r.1, r.2, Kind::Up)).collect();
        v.push((low.0, low.1, 32, Kind::Down));
        v.push((high.0, high.1, 32, Kind::Up));
        v.push((0, oob, 0, Kind::Oob));
        Rc::new(Huff::new(v))
    }

    /// Dosyanın kendi tablosu (bölüm türü 53)
    fn custom(d: &[u8]) -> Option<Huff> {
        let flags = *d.first()?;
        let (low, high) = (be32(d, 1)? as i32, be32(d, 5)? as i32);
        let (ps, rs) = ((flags >> 1 & 7) as u32 + 1, (flags >> 4 & 7) as u32 + 1);
        let mut b = Bits { d: &d[9..], p: 0 };
        let mut v = Vec::new();
        let mut at = low as i64;
        while at < high as i64 {
            let (p, r) = (b.get(ps)? as u8, b.get(rs)? as u8);
            if r > 32 {
                return None;
            }
            v.push((at as i32, p, r, Kind::Up));
            at += 1i64 << r;
        }
        v.push((low.wrapping_sub(1), b.get(ps)? as u8, 32, Kind::Down));
        v.push((at as i32, b.get(ps)? as u8, 32, Kind::Up));
        if flags & 1 == 1 {
            v.push((0, b.get(ps)? as u8, 0, Kind::Oob));
        }
        Some(Huff::new(v))
    }
}

// ─────────────────────────────── Bölgeler ───────────────────────────────

struct Generic<'a> {
    w: usize,
    h: usize,
    template: u8,
    typical: bool,
    at: &'a [(i8, i8)],
    skip: Option<&'a Bitmap>,
}

fn contexts(template: u8) -> Vec<u8> {
    vec![0; if template == 0 { 1 << 16 } else { 1 << 13 }]
}

/// Bağlam pikselleri, düşük bitten başlayarak; `(0,0)`: sıradaki uyarlanır piksel
const NEAR: [&[(i8, i8)]; 4] = [
    &[(-1, 0), (-2, 0), (-3, 0), (-4, 0), (0, 0), (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), (0, 0), (0, 0), (1, -2), (0, -2), (-1, -2), (0, 0)],
    &[(-1, 0), (-2, 0), (-3, 0), (0, 0), (2, -1), (1, -1), (0, -1), (-1, -1), (-2, -1), (2, -2), (1, -2), (0, -2), (-1, -2)],
    &[(-1, 0), (-2, 0), (0, 0), (1, -1), (0, -1), (-1, -1), (-2, -1), (1, -2), (0, -2), (-1, -2)],
    &[(-1, 0), (-2, 0), (-3, 0), (-4, 0), (0, 0), (1, -1), (0, -1), (-1, -1), (-2, -1), (-3, -1)],
];

fn generic(m: &mut Mq, cx: &mut [u8], g: &Generic) -> Option<Bitmap> {
    let mut b = Bitmap::new(g.w, g.h, 0)?;
    let t = g.template as usize;
    let mut at = g.at.iter();
    // Satırlara göre öbekle: aynı satırda yan yana olanlar kaydırılarak bulunur
    let near: Vec<(i32, i32)> = NEAR[t].iter().map(|p| if *p == (0, 0) { at.next().copied().unwrap_or((0, 0)) } else { *p }).map(|p| (p.0 as i32, p.1 as i32)).collect();
    let n = near.len();
    // Bir sağa kayınca `i` bitine `i-1` bitindeki piksel gelir
    let carry: u32 = (1..n).filter(|&i| near[i].1 == near[i - 1].1 && near[i].0 + 1 == near[i - 1].0).map(|i| 1 << i).sum();
    let fresh: Vec<usize> = (0..n).filter(|i| carry >> i & 1 == 0).collect();
    const TYPICAL: [usize; 4] = [0x9b25, 0x0795, 0x00e5, 0x0195];
    let mut same = 0;
    for y in 0..g.h {
        if g.typical {
            same ^= m.bit(&mut cx[TYPICAL[t]]);
            if same == 1 {
                if y > 0 {
                    b.d.copy_within((y - 1) * g.w..y * g.w, y * g.w);
                }
                continue;
            }
        }
        let yi = y as i32;
        // x = -1'deki bağlam
        let mut c: u32 = (0..n).map(|i| b.get(near[i].0 - 1, yi + near[i].1) << i).sum();
        for x in 0..g.w {
            c = c << 1 & carry;
            for &i in &fresh {
                let (px, py) = (x as i32 + near[i].0, yi + near[i].1);
                c |= b.get(px, py) << i;
            }
            if g.skip.is_some_and(|s| s.d[y * g.w + x] == 1) {
                continue;
            }
            b.d[y * g.w + x] = m.bit(&mut cx[c as usize]) as u8;
        }
    }
    Some(b)
}

struct Refine<'a> {
    w: usize,
    h: usize,
    template: u8,
    from: &'a Bitmap,
    dx: i32,
    dy: i32,
    typical: bool,
    at: &'a [(i8, i8)],
}

fn refine(m: &mut Mq, cx: &mut [u8], r: &Refine) -> Option<Bitmap> {
    let mut b = Bitmap::new(r.w, r.h, 0)?;
    let at = |i: usize| r.at.get(i).map_or((-1, -1), |p| (p.0 as i32, p.1 as i32));
    let (a0, a1) = (at(0), at(1));
    let mut same = 0;
    for y in 0..r.h as i32 {
        if r.typical {
            same ^= m.bit(&mut cx[if r.template == 0 { 0x100 } else { 0x80 }]);
        }
        for x in 0..r.w as i32 {
            let f = |i: i32, j: i32| r.from.get(x - r.dx + i, y - r.dy + j);
            if same == 1 {
                let v = f(0, 0);
                if (-1..=1).all(|j| (-1..=1).all(|i| f(i, j) == v)) {
                    b.d[y as usize * r.w + x as usize] = v as u8;
                    continue;
                }
            }
            let c = if r.template == 0 {
                b.get(x - 1, y)
                    | b.get(x + 1, y - 1) << 1
                    | b.get(x, y - 1) << 2
                    | b.get(x + a0.0, y + a0.1) << 3
                    | f(1, 1) << 4
                    | f(0, 1) << 5
                    | f(-1, 1) << 6
                    | f(1, 0) << 7
                    | f(0, 0) << 8
                    | f(-1, 0) << 9
                    | f(1, -1) << 10
                    | f(0, -1) << 11
                    | f(a1.0, a1.1) << 12
            } else {
                b.get(x - 1, y)
                    | b.get(x + 1, y - 1) << 1
                    | b.get(x, y - 1) << 2
                    | b.get(x - 1, y - 1) << 3
                    | f(1, 1) << 4
                    | f(0, 1) << 5
                    | f(1, 0) << 6
                    | f(0, 0) << 7
                    | f(-1, 0) << 8
                    | f(0, -1) << 9
            };
            b.d[y as usize * r.w + x as usize] = m.bit(&mut cx[c as usize]) as u8;
        }
    }
    Some(b)
}

struct Text<'a> {
    w: usize,
    h: usize,
    count: u32,
    /// log2 şerit yüksekliği
    strip: u32,
    syms: &'a [Rc<Bitmap>],
    bits: u32,
    refine: bool,
    back: u8,
    op: u32,
    turned: bool,
    corner: u32,
    offset: i32,
    template: u8,
    at: &'a [(i8, i8)],
}

/// Aritmetik ya da Huffman kaynağı
enum Source<'a, 'b> {
    Mq(&'a mut Mq<'b>, &'a mut Ints),
    Huff(&'a mut Bits<'b>, &'a Tables),
}

struct Tables {
    fs: Rc<Huff>,
    ds: Rc<Huff>,
    dt: Rc<Huff>,
    r: [Rc<Huff>; 4],
    size: Rc<Huff>,
    ids: Huff,
}

fn text(src: &mut Source, gr: &mut [u8], t: &Text) -> Option<Bitmap> {
    let mut page = Bitmap::new(t.w, t.h, t.back)?;
    // Dış `None`: bozuk; iç: bant dışı
    let num = |src: &mut Source, k: usize| -> Option<Option<i32>> {
        match src {
            Source::Mq(m, i) => Some(i.get(m, k)),
            Source::Huff(b, h) => match k {
                DT => h.dt.get(b),
                FS => h.fs.get(b),
                DS => h.ds.get(b),
                IT => Some(Some(b.get(t.strip)? as i32)),
                RI => Some(Some(b.bit()? as i32)),
                k => h.r[k - RDW].get(b),
            },
        }
    };
    let mut y = -(num(src, DT)??.checked_shl(t.strip)?);
    let (mut first, mut n) = (0i32, 0);
    while n < t.count {
        y = y.checked_add(num(src, DT)??.checked_shl(t.strip)?)?;
        first = first.checked_add(num(src, FS)??)?;
        let mut s = first;
        loop {
            let cur = if t.strip == 0 { 0 } else { num(src, IT)?? };
            let at = y.checked_add(cur)?;
            let id = match src {
                Source::Mq(m, i) => i.symbol(m, t.bits),
                Source::Huff(b, h) => h.ids.row(b)?,
            };
            let mut sym = t.syms.get(id)?.clone();
            if t.refine && num(src, RI)?? == 1 {
                let v: [i32; 4] = [num(src, RDW)??, num(src, RDH)??, num(src, RDX)??, num(src, RDY)??];
                let (w, h) = ((sym.w as i32).checked_add(v[0])?, (sym.h as i32).checked_add(v[1])?);
                let r = Refine {
                    w: usize::try_from(w).ok()?,
                    h: usize::try_from(h).ok()?,
                    template: t.template,
                    from: &sym,
                    dx: (v[0] >> 1).checked_add(v[2])?,
                    dy: (v[1] >> 1).checked_add(v[3])?,
                    typical: false,
                    at: t.at,
                };
                let b = match src {
                    Source::Mq(m, _) => refine(m, gr, &r)?,
                    Source::Huff(b, h) => {
                        let size = h.size.get(b)?? as usize;
                        b.align();
                        let from = b.rest();
                        let part = b.d.get(from..from + size).unwrap_or(&b.d[from..]);
                        let out = refine(&mut Mq::new(part), gr, &r)?;
                        b.p = (from + size) * 8;
                        out
                    }
                };
                sym = Rc::new(b);
            }
            let (w, h) = (sym.w as i32, sym.h as i32);
            // 0 sol alt, 1 sol üst, 2 sağ alt, 3 sağ üst
            let (right, low) = (t.corner >= 2, t.corner == 0 || t.corner == 2);
            let grow = if t.turned { h - 1 } else { w - 1 };
            let before = if t.turned { low } else { right };
            if before {
                s = s.checked_add(grow)?;
            }
            let (px, py) = if t.turned { (at, s) } else { (s, at) };
            page.draw(&sym, if right { px.checked_sub(w - 1)? } else { px }, if low { py.checked_sub(h - 1)? } else { py }, t.op);
            if !before {
                s = s.checked_add(grow)?;
            }
            n += 1;
            match num(src, DS)? {
                Some(d) if n <= t.count => s = s.checked_add(d)?.checked_add(t.offset)?,
                _ => break,
            }
        }
    }
    Some(page)
}

// ─────────────────────────────── Bölümler ───────────────────────────────

fn be16(d: &[u8], p: usize) -> Option<u32> {
    Some(u16::from_be_bytes(d.get(p..p + 2)?.try_into().ok()?) as u32)
}

fn be32(d: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(p..p + 4)?.try_into().ok()?))
}

/// Bölümün baştan okunan alanları
struct Read<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Read<'a> {
    fn u8(&mut self) -> Option<u32> {
        self.p += 1;
        self.d.get(self.p - 1).map(|v| *v as u32)
    }
    fn u16(&mut self) -> Option<u32> {
        self.p += 2;
        be16(self.d, self.p - 2)
    }
    fn u32(&mut self) -> Option<u32> {
        self.p += 4;
        be32(self.d, self.p - 4)
    }
    fn at(&mut self, n: usize) -> Option<Vec<(i8, i8)>> {
        (0..n).map(|_| Some((self.u8()? as i8, self.u8()? as i8))).collect()
    }
    fn rest(&self) -> &'a [u8] {
        &self.d[self.p.min(self.d.len())..]
    }
}

struct Symbols {
    syms: Vec<Rc<Bitmap>>,
    /// Sonraki sözlüğe aktarılan bağlamlar
    kept: Option<(Vec<u8>, Vec<u8>)>,
}

enum Item {
    Symbols(Symbols),
    Patterns(Vec<Bitmap>),
    Table(Rc<Huff>),
    Region(Bitmap),
}

struct Page {
    b: Bitmap,
    items: BTreeMap<u32, Item>,
}

fn log2(n: usize) -> u32 {
    if n <= 1 { 0 } else { usize::BITS - (n - 1).leading_zeros() }
}

/// Seçime göre hazır tablo ya da sıradaki özel tablo
fn choose(pick: u32, std: &[usize], own: &mut dyn Iterator<Item = Rc<Huff>>) -> Option<Rc<Huff>> {
    match std.get(pick as usize) {
        Some(i) => Some(Huff::standard(*i)),
        None => own.next(),
    }
}

impl Page {
    fn segments(&mut self, d: &[u8]) -> Option<()> {
        let mut r = Read { d, p: 0 };
        while r.p + 11 <= d.len() {
            let id = r.u32()?;
            let flags = r.u8()?;
            let mut n = r.u8()?;
            if n >> 5 == 7 {
                r.p -= 1;
                n = r.u32()? & 0x1fff_ffff;
                r.p += (n as usize + 1).div_ceil(8);
            } else {
                n >>= 5;
            }
            let mut refs = Vec::new();
            for _ in 0..n.min(100_000) {
                refs.push(if id <= 256 {
                    r.u8()?
                } else if id <= 65536 {
                    r.u16()?
                } else {
                    r.u32()?
                });
            }
            r.p += if flags & 0x40 != 0 { 4 } else { 1 };
            let size = r.u32()?;
            let from = r.p.min(d.len());
            let end = if size == u32::MAX { d.len() } else { from.saturating_add(size as usize).min(d.len()) };
            // Bozuk bir bölüm diğerlerini engellemez
            let _ = self.segment(id, flags & 63, &refs, &d[from..end]);
            r.p = end;
        }
        Some(())
    }

    fn segment(&mut self, id: u32, kind: u32, refs: &[u32], d: &[u8]) -> Option<()> {
        let mut r = Read { d, p: 0 };
        match kind {
            0 => {
                let s = self.symbols(&mut r, refs)?;
                self.items.insert(id, Item::Symbols(s));
            }
            16 => {
                let p = patterns(&mut r)?;
                self.items.insert(id, Item::Patterns(p));
            }
            53 => {
                self.items.insert(id, Item::Table(Rc::new(Huff::custom(d)?)));
            }
            48 => {
                let (w, h) = (r.u32()?, r.u32()?);
                r.p += 8;
                let back = (r.u8()? >> 2 & 1) as u8;
                let h = if h == u32::MAX { self.b.h } else { h as usize };
                self.b = Bitmap::new(w as usize, h, back)?;
            }
            4 | 6 | 7 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 => {
                let (w, h, x, y) = (r.u32()? as usize, r.u32()? as usize, r.u32()? as i32, r.u32()? as i32);
                let op = r.u8()? & 7;
                if w.checked_mul(h)? > MOST {
                    return None;
                }
                let b = match kind {
                    4 | 6 | 7 => self.text(&mut r, refs, w, h)?,
                    20 | 22 | 23 => self.halftone(&mut r, refs, w, h)?,
                    36 | 38 | 39 => {
                        let f = r.u8()?;
                        let template = (f >> 1 & 3) as u8;
                        if f & 1 == 1 {
                            mmr(r.rest(), w, h)?.0
                        } else {
                            let at = r.at(if template == 0 { 4 } else { 1 })?;
                            generic(&mut Mq::new(r.rest()), &mut contexts(template), &Generic { w, h, template, typical: f & 8 != 0, at: &at, skip: None })?
                        }
                    }
                    _ => {
                        let f = r.u8()?;
                        let template = (f & 1) as u8;
                        let at = if template == 0 { r.at(2)? } else { Vec::new() };
                        let from = refs.iter().find_map(|i| if let Some(Item::Region(b)) = self.items.get(i) { Some(b.clone()) } else { None });
                        let from = from.unwrap_or_else(|| {
                            let d =
                                (0..h as i32).flat_map(|j| (0..w as i32).map(move |i| (i, j))).map(|(i, j)| self.b.get(x.saturating_add(i), y.saturating_add(j)) as u8).collect();
                            Bitmap { w, h, d }
                        });
                        refine(&mut Mq::new(r.rest()), &mut vec![0; 1 << 13], &Refine { w, h, template, from: &from, dx: 0, dy: 0, typical: f & 2 != 0, at: &at })?
                    }
                };
                if matches!(kind, 4 | 20 | 36 | 40) {
                    self.items.insert(id, Item::Region(b));
                } else {
                    self.b.draw(&b, x, y, op);
                }
            }
            _ => {}
        }
        Some(())
    }

    fn given(&self, refs: &[u32]) -> Vec<Rc<Bitmap>> {
        refs.iter().filter_map(|i| if let Some(Item::Symbols(s)) = self.items.get(i) { Some(&s.syms) } else { None }).flatten().cloned().collect()
    }

    fn tables(&self, refs: &[u32]) -> Vec<Rc<Huff>> {
        refs.iter().filter_map(|i| if let Some(Item::Table(h)) = self.items.get(i) { Some(h.clone()) } else { None }).collect()
    }

    fn symbols(&self, r: &mut Read, refs: &[u32]) -> Option<Symbols> {
        let f = r.u16()?;
        let (huff, agg) = (f & 1 != 0, f & 2 != 0);
        let (template, rtemplate) = ((f >> 10 & 3) as u8, (f >> 12 & 1) as u8);
        let at = if huff { Vec::new() } else { r.at(if template == 0 { 4 } else { 1 })? };
        let rat = if agg && rtemplate == 0 { r.at(2)? } else { Vec::new() };
        let (out, new) = (r.u32()? as usize, r.u32()? as usize);
        let mut syms = self.given(refs);
        let old = syms.len();
        if new > 1 << 20 || out > old + new {
            return None;
        }
        let mut own = self.tables(refs).into_iter();
        let dh = choose(f >> 2 & 3, &[4, 5], &mut own).filter(|_| huff);
        let dw = choose(f >> 4 & 3, &[2, 3], &mut own).filter(|_| huff);
        let size = choose(f >> 6 & 1, &[1], &mut own).filter(|_| huff);
        let inst = choose(f >> 7 & 1, &[1], &mut own).filter(|_| huff);
        let bits = log2(old + new).max(huff as u32);
        let data = r.rest();
        let mut m = Mq::new(data);
        let mut b = Bits { d: data, p: 0 };
        let mut ints = Ints::new(bits);
        let (mut gb, mut gr) = (contexts(template), vec![0u8; 1 << 13]);
        if f & 0x100 != 0
            && let Some(k) = refs.iter().rev().find_map(|i| if let Some(Item::Symbols(s)) = self.items.get(i) { s.kept.clone() } else { None })
            && k.0.len() == gb.len()
        {
            (gb, gr) = k;
        }
        let tables = Tables {
            fs: Huff::standard(6),
            ds: Huff::standard(8),
            dt: Huff::standard(11),
            r: core::array::from_fn(|_| Huff::standard(15)),
            size: Huff::standard(1),
            ids: Huff::new(if huff && agg { (0..old + new).map(|i| (i as i32, bits as u8, 0, Kind::Up)).collect() } else { Vec::new() }),
        };
        let mut h = 0i32;
        while syms.len() < old + new {
            h = h.checked_add(if let Some(t) = &dh { t.get(&mut b)?? } else { ints.get(&mut m, DH)? })?;
            let (mut w, mut total) = (0i32, 0usize);
            let mut widths = Vec::new();
            let tall = usize::try_from(h).ok()?;
            loop {
                let d = if let Some(t) = &dw { t.get(&mut b)? } else { ints.get(&mut m, DW) };
                let Some(d) = d else { break };
                if syms.len() + widths.len() >= old + new {
                    return None;
                }
                w = w.checked_add(d)?;
                let wide = usize::try_from(w).ok()?;
                if huff && !agg {
                    widths.push(wide);
                    total += wide;
                    continue;
                }
                let bm = if !agg {
                    generic(&mut m, &mut gb, &Generic { w: wide, h: tall, template, typical: false, at: &at, skip: None })?
                } else {
                    let count = if let Some(t) = &inst { t.get(&mut b)?? } else { ints.get(&mut m, AI)? };
                    if count != 1 {
                        let t = Text {
                            w: wide,
                            h: tall,
                            count: count.max(0) as u32,
                            strip: 0,
                            syms: &syms,
                            bits,
                            refine: true,
                            back: 0,
                            op: 0,
                            turned: false,
                            corner: 1,
                            offset: 0,
                            template: rtemplate,
                            at: &rat,
                        };
                        let mut src = if huff { Source::Huff(&mut b, &tables) } else { Source::Mq(&mut m, &mut ints) };
                        text(&mut src, &mut gr, &t)?
                    } else {
                        let (id, dx, dy);
                        if huff {
                            id = b.get(bits)? as usize;
                            (dx, dy) = (tables.r[0].get(&mut b)??, tables.r[0].get(&mut b)??);
                        } else {
                            id = ints.symbol(&mut m, bits);
                            (dx, dy) = (ints.get(&mut m, RDX)?, ints.get(&mut m, RDY)?);
                        }
                        let from = syms.get(id)?.clone();
                        let rf = Refine { w: wide, h: tall, template: rtemplate, from: &from, dx, dy, typical: false, at: &rat };
                        if huff {
                            let n = tables.size.get(&mut b)?? as usize;
                            b.align();
                            let at = b.rest();
                            let part = data.get(at..at + n).unwrap_or(&data[at..]);
                            let out = refine(&mut Mq::new(part), &mut gr, &rf)?;
                            b.p = (at + n) * 8;
                            out
                        } else {
                            refine(&mut m, &mut gr, &rf)?
                        }
                    }
                };
                syms.push(Rc::new(bm));
            }
            if huff && !agg {
                // Aynı yükseklikteki simgeler tek resimde yan yanadır
                let n = size.as_ref()?.get(&mut b)?? as usize;
                b.align();
                let at = b.rest();
                let all = if n == 0 {
                    let bytes = total.div_ceil(8) * tall;
                    b.p = (at + bytes) * 8;
                    Bitmap::unpack(&data[at..], total, tall)?
                } else {
                    b.p = (at + n) * 8;
                    mmr(data.get(at..at + n).unwrap_or(&data[at..]), total, tall)?.0
                };
                let mut x = 0;
                for w in widths {
                    syms.push(Rc::new(all.cut(x, w)));
                    x += w;
                }
            }
        }
        // Dışarı verilenler
        let one = Huff::standard(1);
        let (mut i, mut on) = (0usize, false);
        let mut list = Vec::with_capacity(out);
        let mut idle = 0;
        while i < syms.len() {
            let n = if huff { one.get(&mut b)?? } else { ints.get(&mut m, EX)? };
            let n = usize::try_from(n).ok()?;
            idle = if n == 0 { idle + 1 } else { 0 };
            if idle > 4 {
                return None;
            }
            let end = i.checked_add(n)?.min(syms.len());
            if on {
                list.extend(syms[i..end].iter().cloned());
            }
            i = end;
            on = !on;
        }
        Some(Symbols { syms: list, kept: (f & 0x200 != 0).then_some((gb, gr)) })
    }

    fn text(&self, r: &mut Read, refs: &[u32], w: usize, h: usize) -> Option<Bitmap> {
        let f = r.u16()?;
        let (huff, again) = (f & 1 != 0, f & 2 != 0);
        let hf = if huff { r.u16()? } else { 0 };
        let template = (f >> 15) as u8;
        let at = if again && template == 0 { r.at(2)? } else { Vec::new() };
        let count = r.u32()?;
        let syms = self.given(refs);
        let bits = log2(syms.len());
        let offset = (f >> 10 & 31) as i32;
        let t = Text {
            w,
            h,
            count,
            strip: f >> 2 & 3,
            syms: &syms,
            bits,
            refine: again,
            back: (f >> 9 & 1) as u8,
            op: f >> 7 & 3,
            turned: f & 0x40 != 0,
            corner: f >> 4 & 3,
            offset: if offset > 15 { offset - 32 } else { offset },
            template,
            at: &at,
        };
        let mut gr = vec![0u8; 1 << 13];
        if !huff {
            let mut ints = Ints::new(bits);
            return text(&mut Source::Mq(&mut Mq::new(r.rest()), &mut ints), &mut gr, &t);
        }
        let mut own = self.tables(refs).into_iter();
        let fs = choose(hf & 3, &[6, 7], &mut own)?;
        let ds = choose(hf >> 2 & 3, &[8, 9, 10], &mut own)?;
        let dt = choose(hf >> 4 & 3, &[11, 12, 13], &mut own)?;
        let mut four = Vec::new();
        for i in 0..4 {
            four.push(choose(hf >> (6 + 2 * i) & 3, &[14, 15], &mut own)?);
        }
        let size = choose(hf >> 14 & 1, &[1], &mut own)?;
        let mut b = Bits { d: r.rest(), p: 0 };
        // Simge numaralarının kodları
        let runs = Huff::new((0..35).map(|i| Some((i, b.get(4)? as u8, 0, Kind::Up))).collect::<Option<_>>()?);
        let mut lens: Vec<u8> = Vec::with_capacity(syms.len());
        while lens.len() < syms.len() {
            let (v, n) = match runs.row(&mut b)? {
                32 => (*lens.last()?, 3 + b.get(2)?),
                33 => (0, 3 + b.get(3)?),
                34 => (0, 11 + b.get(7)?),
                k => (k as u8, 1),
            };
            lens.extend((0..n).map(|_| v));
        }
        lens.truncate(syms.len());
        b.align();
        let ids = Huff::new(lens.iter().enumerate().map(|(i, n)| (i as i32, *n, 0, Kind::Up)).collect());
        let tables = Tables { fs, ds, dt, r: four.try_into().ok()?, size, ids };
        text(&mut Source::Huff(&mut b, &tables), &mut gr, &t)
    }

    fn halftone(&self, r: &mut Read, refs: &[u32], w: usize, h: usize) -> Option<Bitmap> {
        let f = r.u8()?;
        let (gw, gh) = (r.u32()? as usize, r.u32()? as usize);
        let (gx, gy) = (r.u32()? as i32 as i64, r.u32()? as i32 as i64);
        let (rx, ry) = (r.u16()? as i64, r.u16()? as i64);
        let pats = refs.iter().find_map(|i| if let Some(Item::Patterns(p)) = self.items.get(i) { Some(p) } else { None })?;
        let mut page = Bitmap::new(w, h, (f >> 7) as u8)?;
        if gw.checked_mul(gh)? > MOST / 8 {
            return None;
        }
        let (pw, ph) = (pats[0].w as i64, pats[0].h as i64);
        let place = |m: usize, n: usize| ((gx + m as i64 * ry + n as i64 * rx) >> 8, (gy + m as i64 * rx - n as i64 * ry) >> 8);
        let skip = (f & 8 != 0).then(|| {
            let d = (0..gh)
                .flat_map(|m| (0..gw).map(move |n| (m, n)))
                .map(|(m, n)| place(m, n))
                .map(|(x, y)| (x + pw <= 0 || x >= w as i64 || y + ph <= 0 || y >= h as i64) as u8)
                .collect();
            Bitmap { w: gw, h: gh, d }
        });
        let template = (f >> 1 & 3) as u8;
        let at = [(if template <= 1 { 3 } else { 2 }, -1), (-3, -1), (2, -2), (-2, -2)];
        let mut data = r.rest();
        let mut m = Mq::new(data);
        let mut cx = contexts(template);
        let mut gray = vec![0u32; gw * gh];
        let mut last = vec![0u8; gw * gh];
        // Gri kodlu bit düzlemleri, en yüksekten başlayarak
        for _ in 0..log2(pats.len()) {
            let b = if f & 1 == 1 {
                let (b, n) = mmr(data, gw, gh)?;
                data = &data[n.min(data.len())..];
                b
            } else {
                generic(&mut m, &mut cx, &Generic { w: gw, h: gh, template, typical: false, at: &at, skip: skip.as_ref() })?
            };
            for ((g, l), v) in gray.iter_mut().zip(&mut last).zip(&b.d) {
                *l ^= v;
                *g = *g << 1 | *l as u32;
            }
        }
        for j in 0..gh {
            for i in 0..gw {
                let (x, y) = place(j, i);
                if x.abs() < 1 << 28 && y.abs() < 1 << 28 {
                    page.draw(&pats[(gray[j * gw + i] as usize).min(pats.len() - 1)], x as i32, y as i32, f >> 4 & 7);
                }
            }
        }
        Some(page)
    }
}

fn patterns(r: &mut Read) -> Option<Vec<Bitmap>> {
    let f = r.u8()?;
    let (w, h) = (r.u8()? as usize, r.u8()? as usize);
    let n = r.u32()? as usize + 1;
    if w == 0 || h == 0 || n > 1 << 20 {
        return None;
    }
    let template = (f >> 1 & 3) as u8;
    let all = if f & 1 == 1 {
        mmr(r.rest(), w * n, h)?.0
    } else {
        let at = [(-(w as i32) as i8, 0), (-3, -1), (2, -2), (-2, -2)];
        generic(&mut Mq::new(r.rest()), &mut contexts(template), &Generic { w: w * n, h, template, typical: false, at: &at, skip: None })?
    };
    Some((0..n).map(|i| all.cut(i * w, w)).collect())
}

/// Bayta hizalı satırlar, 1 = siyah
pub fn decode(d: &[u8], shared: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let mut p = Page { b: Bitmap::new(w, h, 0)?, items: BTreeMap::new() };
    let _ = p.segments(shared);
    let _ = p.segments(d);
    let s = w.div_ceil(8);
    let mut out = vec![0u8; s * h];
    for y in 0..h.min(p.b.h) {
        for x in 0..w.min(p.b.w) {
            out[y * s + x / 8] |= p.b.d[y * p.b.w + x] << (7 - x % 8);
        }
    }
    Some(out)
}
