//! WebP çözücü: kayıplı (VP8 anahtar karesi, RFC 6386) ve kayıpsız (RFC 9649)
//! resimler, alfa kanalı ve animasyon.
//!
//! Sonuç libwebp'ninkiyle bayt bayt aynıdır (renk örnekleri de onun gibi
//! yumuşatılır).

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use larp::dil;
use larp::prefix::{Bits, Code};

use crate::image::{Animation, Image, Result, check_size};
use crate::webp_tablo as tablo;

fn cut() -> &'static str {
    dil!("WebP dosyası eksik", "WebP file truncated")
}

fn bad() -> &'static str {
    dil!("WebP verisi bozuk", "corrupt WebP data")
}

fn le(d: &[u8], at: usize, n: usize) -> Option<usize> {
    Some(d.get(at..at + n)?.iter().rev().fold(0, |v, &b| v << 8 | b as usize))
}

/// RIFF parçaları
struct Chunks<'a>(&'a [u8]);

impl<'a> Iterator for Chunks<'a> {
    type Item = (&'a [u8], &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let tag = self.0.get(..4)?;
        let n = le(self.0, 4, 4)?;
        // Yarım inmiş son parça olduğu kadar kullanılır
        let body = &self.0[8..8 + n.min(self.0.len() - 8)];
        self.0 = self.0.get(8 + n.next_multiple_of(2)..).unwrap_or(&[]);
        Some((tag, body))
    }
}

pub fn is_webp(d: &[u8]) -> bool {
    d.starts_with(b"RIFF") && d.get(8..12) == Some(b"WEBP")
}

/// Durağan resim ya da ilk kare
pub fn decode(d: &[u8]) -> Result<Image> {
    match animation(d, 1)? {
        Some(a) => a.frames.into_iter().next().map(|f| f.0).ok_or(cut()),
        None => still(Chunks(&d[12..])),
    }
}

fn still(chunks: Chunks) -> Result<Image> {
    let mut alpha = None;
    for (tag, b) in chunks {
        match tag {
            b"ALPH" => alpha = Some(b),
            b"VP8L" => return lossless(b),
            b"VP8 " => {
                let mut img = Lossy::decode(b)?;
                // Alfası bozuk resim opak gösterilir
                if let Some(a) = alpha.and_then(|a| alpha_plane(a, img.w as usize, img.h as usize)) {
                    for (p, a) in img.px.iter_mut().zip(a) {
                        *p = *p & 0xff_ffff | (a as u32) << 24;
                    }
                }
                return Ok(img);
            }
            _ => {}
        }
    }
    Err(cut())
}

/// Animasyonun kareleri, tuvale yerleştirilmiş olarak; durağan resimde `None`.
/// En çok `limit` kare çözülür.
pub fn animation(d: &[u8], limit: usize) -> Result<Option<Animation>> {
    let body = d.get(12..).ok_or(cut())?;
    let (w, h) = match Chunks(body).next() {
        Some((b"VP8X", b)) if b.first().is_some_and(|f| f & 2 != 0) => (le(b, 4, 3).ok_or(cut())? + 1, le(b, 7, 3).ok_or(cut())? + 1),
        _ => return Ok(None),
    };
    check_size(w as u64, h as u64)?;
    let mut canvas = Image::new(w as i32, h as i32, 0);
    let mut out = Animation::new(0);
    for (tag, b) in Chunks(body) {
        match tag {
            b"ANIM" => out.loops = le(b, 4, 2).unwrap_or(0) as u32,
            b"ANMF" => {
                let g = |at| le(b, at, 3).ok_or(cut());
                let (x, y, ms) = (g(0)? * 2, g(3)? * 2, g(12)? as u32);
                let flags = *b.get(15).ok_or(cut())?;
                let img = still(Chunks(&b[16..]))?;
                let (fw, fh) = (img.w as usize, img.h as usize);
                if x + fw > w || y + fh > h {
                    return Err(bad());
                }
                for r in 0..fh {
                    let at = (y + r) * w + x;
                    for (o, &p) in canvas.px[at..at + fw].iter_mut().zip(&img.px[r * fw..(r + 1) * fw]) {
                        *o = if flags & 2 != 0 { p } else { over(p, *o) };
                    }
                }
                out.push(&canvas, ms);
                if out.frames.len() >= limit {
                    break;
                }
                if flags & 1 != 0 {
                    for r in 0..fh {
                        canvas.px[(y + r) * w + x..][..fw].fill(0);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Some(out))
}

/// `p`yi `q`nun üstüne koyar (düz alfa)
fn over(p: u32, q: u32) -> u32 {
    let (a, b) = (p >> 24, q >> 24);
    if a == 255 || b == 0 {
        return p;
    }
    if a == 0 {
        return q;
    }
    let rest = b * (255 - a) / 255;
    let t = a + rest;
    let c = |s: u32| ((p >> s & 255) * a + (q >> s & 255) * rest) / t;
    t << 24 | c(16) << 16 | c(8) << 8 | c(0)
}

// ─────────────────────────────── Kayıpsız ───────────────────────────────

/// Yeşil/uzunluk, kırmızı, mavi, alfa, uzaklık kodları
struct Group([Code; 5]);

enum Transform {
    Predict(u32, Vec<u32>),
    Color(u32, Vec<u32>),
    Green,
    /// (paket biti, palet, önceki genişlik)
    Palette(u32, Vec<u32>, usize),
}

fn lossless(d: &[u8]) -> Result<Image> {
    if d.first() != Some(&0x2f) {
        return Err(bad());
    }
    let mut b = Bits::new(&d[1..]);
    let (w, h) = (b.get(14) + 1, b.get(14) + 1);
    let alpha = b.get(1) == 1;
    if b.get(3) != 0 {
        return Err(bad());
    }
    check_size(w as u64, h as u64)?;
    let mut px = pixels(&mut b, w, h)?;
    if !alpha {
        px.iter_mut().for_each(|p| *p |= 0xff00_0000);
    }
    Ok(Image { w: w as i32, h: h as i32, px })
}

/// Dönüşümleriyle ana resim
fn pixels(b: &mut Bits, w: usize, h: usize) -> Result<Vec<u32>> {
    let mut list = Vec::new();
    let mut seen = 0;
    let mut xs = w;
    while b.get(1) == 1 {
        let kind = b.get(2);
        if seen >> kind & 1 != 0 {
            return Err(bad());
        }
        seen |= 1 << kind;
        list.push(match kind {
            0 | 1 => {
                let bits = b.get(3) as u32 + 2;
                let t = entropy(b, xs.div_ceil(1 << bits), h.div_ceil(1 << bits), false)?;
                if kind == 0 { Transform::Predict(bits, t) } else { Transform::Color(bits, t) }
            }
            2 => Transform::Green,
            _ => {
                let n = b.get(8) + 1;
                let bits = match n {
                    17.. => 0,
                    5.. => 1,
                    3.. => 2,
                    _ => 3,
                };
                let mut t = entropy(b, n, 1, false)?;
                for i in 1..n {
                    t[i] = add(t[i], t[i - 1]);
                }
                t.resize(256, 0);
                let old = xs;
                xs = xs.div_ceil(1 << bits);
                Transform::Palette(bits, t, old)
            }
        });
    }
    let mut px = entropy(b, xs, h, true)?;
    while let Some(t) = list.pop() {
        match t {
            Transform::Green => {
                for p in &mut px {
                    let g = *p >> 8 & 255;
                    *p = *p & 0xff00_ff00 | (*p & 0xff_00ff).wrapping_add(g << 16 | g) & 0xff_00ff;
                }
            }
            Transform::Color(bits, t) => {
                let tw = xs.div_ceil(1 << bits);
                let d = |k: u32, c: u32| (k as u8 as i8 as i32 * (c as u8 as i8 as i32)) >> 5;
                for (i, p) in px.iter_mut().enumerate() {
                    let k = t[(i / xs >> bits) * tw + (i % xs >> bits)];
                    let g = *p >> 8;
                    let r = (*p >> 16) as i32 + d(k, g) & 255;
                    let bl = *p as i32 + d(k >> 8, g) + d(k >> 16, r as u32) & 255;
                    *p = *p & 0xff00_ff00 | (r as u32) << 16 | bl as u32;
                }
            }
            Transform::Predict(bits, t) => predict(&mut px, xs, bits, &t),
            Transform::Palette(bits, t, old) => {
                let mut out = Vec::with_capacity(old * h);
                let per = 8 >> bits;
                for row in px.chunks_exact(xs) {
                    for x in 0..old {
                        let v = row[x >> bits] >> 8 & 255;
                        let i = v >> (per * (x & ((1 << bits) - 1)) as u32) & ((1 << per) - 1);
                        out.push(t[i as usize]);
                    }
                }
                px = out;
                xs = old;
            }
        }
    }
    Ok(px)
}

/// Bileşen bileşen toplam
fn add(a: u32, b: u32) -> u32 {
    (a & 0xff00_ff00).wrapping_add(b & 0xff00_ff00) & 0xff00_ff00 | (a & 0xff_00ff).wrapping_add(b & 0xff_00ff) & 0xff_00ff
}

fn avg(a: u32, b: u32) -> u32 {
    ((a ^ b) & 0xfefe_fefe) / 2 + (a & b)
}

fn each(f: impl Fn(i32) -> i32) -> u32 {
    (0..4).fold(0, |v, i| v | (f(i * 8).clamp(0, 255) as u32) << (i * 8))
}

fn predict(px: &mut [u32], w: usize, bits: u32, t: &[u32]) {
    let tw = w.div_ceil(1 << bits);
    let c = |v: u32, s: i32| (v >> s & 255) as i32;
    for i in 0..px.len() {
        let (x, y) = (i % w, i / w);
        let p = match (x, y) {
            (0, 0) => 0xff00_0000,
            (_, 0) => px[i - 1],
            (0, _) => px[i - w],
            _ => {
                let (l, up, tr, tl) = (px[i - 1], px[i - w], px[i - w + 1], px[i - w - 1]);
                match t[(y >> bits) * tw + (x >> bits)] >> 8 & 15 {
                    1 => l,
                    2 => up,
                    3 => tr,
                    4 => tl,
                    5 => avg(avg(l, tr), up),
                    6 => avg(l, tl),
                    7 => avg(l, up),
                    8 => avg(tl, up),
                    9 => avg(up, tr),
                    10 => avg(avg(l, tl), avg(up, tr)),
                    11 => {
                        let d = |a: u32| (0..4).map(|k| (c(a, k * 8) - c(tl, k * 8)).abs()).sum::<i32>();
                        if d(l) - d(up) <= 0 { up } else { l }
                    }
                    12 => each(|s| c(l, s) + c(up, s) - c(tl, s)),
                    13 => {
                        let a = avg(l, up);
                        each(|s| c(a, s) + (c(a, s) - c(tl, s)) / 2)
                    }
                    _ => 0xff00_0000,
                }
            }
        };
        px[i] = add(px[i], p);
    }
}

fn code(b: &mut Bits, alphabet: usize) -> Result<Code> {
    let mut lengths = vec![0u8; alphabet];
    if b.get(1) == 1 {
        let two = b.get(1) == 1;
        let bits = if b.get(1) == 1 { 8 } else { 1 };
        let first = b.get(bits);
        *lengths.get_mut(first).ok_or(bad())? = 1;
        if two {
            *lengths.get_mut(b.get(8)).ok_or(bad())? = 1;
        }
        return Ok(Code::new(&lengths));
    }
    const ORDER: [u8; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    let mut cl = [0u8; 19];
    let n = b.get(4) + 4;
    for &o in &ORDER[..n] {
        cl[o as usize] = b.get(3) as u8;
    }
    if !complete(&cl) {
        return Err(bad());
    }
    let cl = Code::new(&cl);
    let mut left = alphabet;
    if b.get(1) == 1 {
        let n = 2 + 2 * b.get(3) as u32;
        left = 2 + b.get(n);
        if left > alphabet {
            return Err(bad());
        }
    }
    let (mut i, mut last) = (0, 8);
    while i < alphabet && left > 0 {
        left -= 1;
        let s = cl.read(b) as u8;
        if s < 16 {
            lengths[i] = s;
            i += 1;
            last = if s != 0 { s } else { last };
            continue;
        }
        let (v, n) = match s {
            16 => (last, 3 + b.get(2)),
            17 => (0, 3 + b.get(3)),
            _ => (0, 11 + b.get(7)),
        };
        lengths.get_mut(i..i + n).ok_or(bad())?.fill(v);
        i += n;
    }
    if !complete(&lengths) {
        return Err(bad());
    }
    Ok(Code::new(&lengths))
}

/// Kodlar uzayı tam dolduruyor mu (ya da tek simge mi)
fn complete(l: &[u8]) -> bool {
    let used = l.iter().filter(|l| **l != 0);
    used.clone().count() == 1 || used.map(|l| 32768u32 >> l).sum::<u32>() == 32768
}

fn extended(b: &mut Bits, s: usize) -> usize {
    if s < 4 {
        return s + 1;
    }
    let extra = (s - 2) >> 1;
    ((2 + (s & 1)) << extra) + b.get(extra as u32) + 1
}

/// Ön ek kodlu, geri başvurulu resim
fn entropy(b: &mut Bits, w: usize, h: usize, main: bool) -> Result<Vec<u32>> {
    let mut cache: Vec<u32> = Vec::new();
    let mut shift = 0;
    if b.get(1) == 1 {
        let bits = b.get(4) as u32;
        if !(1..=11).contains(&bits) {
            return Err(bad());
        }
        cache = vec![0; 1 << bits];
        shift = 32 - bits;
    }
    let (mut bits, mut map) = (0, Vec::new());
    if main && b.get(1) == 1 {
        bits = b.get(3) as u32 + 2;
        map = entropy(b, w.div_ceil(1 << bits), h.div_ceil(1 << bits), false)?;
        map.iter_mut().for_each(|p| *p = *p >> 8 & 0xffff);
    }
    let n = map.iter().max().map_or(1, |m| *m as usize + 1);
    let mut groups = Vec::new();
    for _ in 0..n {
        if b.over() {
            return Err(cut());
        }
        groups.push(Group([code(b, 280 + cache.len())?, code(b, 256)?, code(b, 256)?, code(b, 256)?, code(b, 40)?]));
    }
    let tw = w.div_ceil(1 << bits);
    let total = w * h;
    let mut px: Vec<u32> = Vec::with_capacity(total);
    let mut g = &groups[0].0;
    let mask = if map.is_empty() { usize::MAX } else { (1 << bits) - 1 };
    let (mut x, mut y) = (0, 0);
    let hash = |p: u32| (p.wrapping_mul(0x1e35_a7bd) >> shift) as usize;
    while px.len() < total {
        if x & mask == 0 && !map.is_empty() {
            g = &groups[map[(y >> bits) * tw + (x >> bits)] as usize].0;
        }
        let s = g[0].read(b);
        let mut n = 1;
        match s {
            0..256 => {
                let r = g[1].read(b);
                let bl = g[2].read(b);
                let a = g[3].read(b);
                px.push((a << 24 | r << 16 | s << 8 | bl) as u32);
            }
            256..280 => {
                n = extended(b, s - 256);
                let s = g[4].read(b);
                let d = extended(b, s);
                let d = if d > 120 {
                    d - 120
                } else {
                    let c = tablo::PLANE[d - 1] as usize;
                    ((c >> 4) * w + 8).saturating_sub(c & 15).max(1)
                };
                if d > px.len() || n > total - px.len() || b.over() {
                    return Err(if b.over() { cut() } else { bad() });
                }
                let from = px.len() - d;
                for i in from..from + n {
                    px.push(px[i]);
                }
                if map.len() > 1 {
                    // Kopya başka bir gruba geçmiş olabilir
                    let x2 = (x + n) % w;
                    let y2 = y + (x + n) / w;
                    if x2 & mask != 0 && y2 < h {
                        g = &groups[map[(y2 >> bits) * tw + (x2 >> bits)] as usize].0;
                    }
                }
            }
            _ => px.push(*cache.get(s - 280).ok_or(bad())?),
        }
        if !cache.is_empty() {
            for &p in &px[px.len() - n..] {
                cache[hash(p)] = p;
            }
        }
        x += n;
        while x >= w {
            x -= w;
            y += 1;
        }
        if x == 0 && b.over() {
            return Err(cut());
        }
    }
    Ok(px)
}

fn alpha_plane(d: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let (&f, d) = d.split_first()?;
    let mut a: Vec<u8> = match f & 3 {
        0 => d.get(..w * h)?.to_vec(),
        1 => pixels(&mut Bits::new(d), w, h).ok()?.into_iter().map(|p| (p >> 8) as u8).collect(),
        _ => return None,
    };
    let filter = f >> 2 & 3;
    if filter != 0 {
        for i in 0..a.len() {
            let (x, y) = (i % w, i / w);
            let p = match (x, y, filter) {
                (0, 0, _) => 0,
                (_, 0, _) => a[i - 1],
                (0, _, _) => a[i - w],
                (_, _, 1) => a[i - 1],
                (_, _, 2) => a[i - w],
                _ => (a[i - 1] as i32 + a[i - w] as i32 - a[i - w - 1] as i32).clamp(0, 255) as u8,
            };
            a[i] = a[i].wrapping_add(p);
        }
    }
    Some(a)
}

// ─────────────────────────────── Kayıplı ───────────────────────────────

/// Aritmetik (boolean) çözücü
struct Bool<'a> {
    d: &'a [u8],
    val: u64,
    cnt: i32,
    range: u32,
}

impl<'a> Bool<'a> {
    fn new(d: &'a [u8]) -> Self {
        Bool { d, val: 0, cnt: -8, range: 255 }
    }

    #[inline]
    fn bit(&mut self, prob: u8) -> bool {
        if self.cnt < 0 {
            while self.cnt < 40 {
                let (b, rest) = self.d.split_first().map_or((0, self.d), |(b, r)| (*b, r));
                self.d = rest;
                self.val = self.val << 8 | b as u64;
                self.cnt += 8;
            }
        }
        let split = 1 + (((self.range - 1) * prob as u32) >> 8);
        let top = (split as u64) << self.cnt;
        let one = self.val >= top;
        if one {
            self.range -= split;
            self.val -= top;
        } else {
            self.range = split;
        }
        let k = self.range.leading_zeros() - 24;
        self.range <<= k;
        self.cnt -= k as i32;
        one
    }

    fn flag(&mut self) -> bool {
        self.bit(128)
    }

    fn value(&mut self, n: u32) -> i32 {
        (0..n).fold(0, |v, _| v << 1 | self.flag() as i32)
    }

    fn signed(&mut self, n: u32) -> i32 {
        let v = self.value(n);
        if self.flag() { -v } else { v }
    }

    /// Bayrak açıksa işaretli değer
    fn maybe(&mut self, n: u32) -> i32 {
        if self.flag() { self.signed(n) } else { 0 }
    }
}

type Probs = [[[[u8; 11]; 3]; 8]; 4];
const BANDS: [u8; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];
const ZIGZAG: [u8; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];

/// Katsayıları okur; sıfırdan farklı sonuncunun bir fazlasını döner.
fn coefficients(b: &mut Bool, probs: &[[[u8; 11]; 3]; 8], ctx: usize, dq: [i32; 2], first: usize, out: &mut [i16]) -> usize {
    let band = |n: usize| &probs[BANDS[n] as usize];
    let mut n = first;
    let mut p = &band(n)[ctx];
    while n < 16 {
        if !b.bit(p[0]) {
            return n;
        }
        while !b.bit(p[1]) {
            n += 1;
            if n == 16 {
                return 16;
            }
            p = &band(n)[0];
        }
        let next = band(n + 1);
        let v = if !b.bit(p[2]) {
            p = &next[1];
            1
        } else {
            let v = if !b.bit(p[3]) {
                if !b.bit(p[4]) { 2 } else { 3 + b.bit(p[5]) as i32 }
            } else if !b.bit(p[6]) {
                if !b.bit(p[7]) {
                    5 + b.bit(159) as i32
                } else {
                    let v = 7 + 2 * b.bit(165) as i32;
                    v + b.bit(145) as i32
                }
            } else {
                let hi = b.bit(p[8]) as usize;
                let cat = 2 * hi + b.bit(p[9 + hi]) as usize;
                let tab: &[u8] = [&[173, 148, 140][..], &[176, 155, 140, 135], &[180, 157, 141, 134, 130], &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129]][cat];
                tab.iter().fold(0, |v, &p| v << 1 | b.bit(p) as i32) + 3 + (8 << cat)
            };
            p = &next[2];
            v
        };
        let v = if b.flag() { -v } else { v };
        out[ZIGZAG[n] as usize] = (v * dq[(n > 0) as usize]) as i16;
        n += 1;
    }
    16
}

const DC: u8 = 0;
const TM: u8 = 1;
const VE: u8 = 2;
const HE: u8 = 3;

/// Bir makro bloğun süzgeç ayarı
#[derive(Clone, Copy, Default)]
struct Filter {
    limit: i32,
    inner: i32,
    hev: i32,
    all: bool,
}

/// Çalışma alanının satır boyu; kestirim, bloğun üst ve sol komşularıyla
/// birlikte burada yapılır.
const S: usize = 32;
const Y: usize = S + 8;

/// Çözülmüş düzlemler
struct Lossy {
    ys: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

fn clip(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

impl Lossy {
    fn decode(d: &[u8]) -> Result<Image> {
        let head = d.get(..10).ok_or(cut())?;
        let tag = le(head, 0, 3).unwrap();
        if tag & 1 != 0 || head[3..6] != [0x9d, 1, 0x2a] {
            return Err(bad());
        }
        let (w, h) = (le(head, 6, 2).unwrap() & 0x3fff, le(head, 8, 2).unwrap() & 0x3fff);
        check_size(w as u64, h as u64)?;
        let (part, rest) = d[10..].split_at_checked(tag >> 5).ok_or(cut())?;
        let (mw, mh) = (w.div_ceil(16), h.div_ceil(16));
        let mut b = Bool::new(part);
        b.value(2);
        // Bölütler
        let segments = b.flag();
        let (mut map, mut absolute, mut quant, mut level, mut tree) = (false, true, [0; 4], [0; 4], [255u8; 3]);
        if segments {
            map = b.flag();
            if b.flag() {
                absolute = b.flag();
                quant = core::array::from_fn(|_| b.maybe(7));
                level = core::array::from_fn(|_| b.maybe(6));
            }
            if map {
                tree = core::array::from_fn(|_| if b.flag() { b.value(8) as u8 } else { 255 });
            }
        }
        // Süzgeç
        let simple = b.flag();
        let strength = b.value(6);
        let sharp = b.value(3);
        let (mut by_ref, mut by_mode) = ([0; 4], [0; 4]);
        let deltas = b.flag();
        if deltas && b.flag() {
            by_ref = core::array::from_fn(|_| b.maybe(6));
            by_mode = core::array::from_fn(|_| b.maybe(6));
        }
        // Katsayı bölümleri
        let n = 1usize << b.value(2);
        let mut data = rest.get(3 * (n - 1)..).ok_or(cut())?;
        let mut parts: Vec<Bool> = (0..n)
            .map(|i| {
                let size = if i + 1 < n { le(rest, 3 * i, 3).unwrap_or(0) } else { data.len() };
                let (a, r) = data.split_at(size.min(data.len()));
                data = r;
                Bool::new(a)
            })
            .collect();
        // Niceleyiciler
        let base = b.value(7);
        let [y1dc, y2dc, y2ac, uvdc, uvac]: [i32; 5] = core::array::from_fn(|_| b.maybe(4));
        let q: [[[i32; 2]; 3]; 4] = core::array::from_fn(|i| {
            let q = if segments { quant[i] + if absolute { 0 } else { base } } else { base };
            let dc = |d: i32, m| tablo::DC[(q + d).clamp(0, m) as usize] as i32;
            let ac = |d: i32| tablo::AC[(q + d).clamp(0, 127) as usize] as i32;
            [[dc(y1dc, 127), ac(0)], [dc(y2dc, 127) * 2, (ac(y2ac) * 155 / 100).max(8)], [dc(uvdc, 117), ac(uvac)]]
        });
        // Bölüt ve blok türüne göre süzgeç
        let filters: [[Filter; 2]; 4] = core::array::from_fn(|s| {
            core::array::from_fn(|small| {
                let mut l = if segments { level[s] + if absolute { 0 } else { strength } } else { strength };
                if deltas {
                    l += by_ref[0] + if small == 1 { by_mode[0] } else { 0 };
                }
                let l = l.clamp(0, 63);
                if l == 0 || strength == 0 {
                    return Filter::default();
                }
                let mut i = l;
                if sharp > 0 {
                    i = (i >> if sharp > 4 { 2 } else { 1 }).min(9 - sharp);
                }
                let i = i.max(1);
                Filter { limit: 2 * l + i, inner: i, hev: if l >= 40 { 2 } else { (l >= 15) as i32 }, all: small == 1 }
            })
        });
        b.flag();
        let mut probs: Box<Probs> = Box::new([[[[0; 11]; 3]; 8]; 4]);
        for (i, p) in probs.as_flattened_mut().as_flattened_mut().as_flattened_mut().iter_mut().enumerate() {
            *p = if b.bit(tablo::UPDATES[i]) { b.value(8) as u8 } else { tablo::COEFFS[i] };
        }
        let skip = b.flag().then(|| b.value(8) as u8);

        let mut img = Lossy { ys: mw * 16, y: vec![0; mw * mh * 256], u: vec![0; mw * mh * 64], v: vec![0; mw * mh * 64] };
        // Üst komşular: kipler, sıfır olmayan katsayı bitleri (Y×4, U×2, V×2, DC), süzülmemiş son satırlar
        let mut top_modes = vec![[DC; 4]; mw];
        let mut top_nz = vec![[false; 9]; mw];
        let mut top_y = vec![[0u8; 16]; mw];
        let mut top_uv = vec![[[0u8; 8]; 2]; mw];
        let mut applied = vec![Filter::default(); mw * mh];
        let mut co = [0i16; 400];
        for my in 0..mh {
            let tokens = &mut parts[my & (n - 1)];
            let (mut left_modes, mut left_nz) = ([DC; 4], [false; 9]);
            let mut wy = [0u8; S * 17 + 8];
            let mut wc = [[0u8; S * 9 + 8]; 2];
            // Kenar dışındaki örnekler: üstte 127, solda 129
            wy[Y - S - 1..Y - S + 20].fill(127);
            wc.iter_mut().for_each(|c| c[Y - S - 1..Y - S + 8].fill(127));
            let corner = if my > 0 { 129 } else { 127 };
            wy[Y - S - 1] = corner;
            wc.iter_mut().for_each(|c| c[Y - S - 1] = corner);
            (0..16).for_each(|j| wy[Y + j * S - 1] = 129);
            (0..8).for_each(|j| wc.iter_mut().for_each(|c| c[Y + j * S - 1] = 129));
            for mx in 0..mw {
                // Kipler (ilk bölümde)
                let seg = if !map {
                    0
                } else if !b.bit(tree[0]) {
                    b.bit(tree[1]) as usize
                } else {
                    2 + b.bit(tree[2]) as usize
                };
                let mut skipped = skip.is_some_and(|p| b.bit(p));
                let small = !b.bit(145);
                let mut modes = [DC; 16];
                if small {
                    for y in 0..4 {
                        let mut m = left_modes[y];
                        for x in 0..4 {
                            let p = &tablo::MODES[(top_modes[mx][x] as usize * 10 + m as usize) * 9..][..9];
                            m = if !b.bit(p[0]) {
                                0
                            } else if !b.bit(p[1]) {
                                1
                            } else if !b.bit(p[2]) {
                                2
                            } else if !b.bit(p[3]) {
                                if !b.bit(p[4]) { 3 } else { 4 + b.bit(p[5]) as u8 }
                            } else if !b.bit(p[6]) {
                                6
                            } else if !b.bit(p[7]) {
                                7
                            } else {
                                8 + b.bit(p[8]) as u8
                            };
                            top_modes[mx][x] = m;
                            modes[y * 4 + x] = m;
                        }
                        left_modes[y] = m;
                    }
                } else {
                    let m = if b.bit(156) {
                        if b.bit(128) { TM } else { HE }
                    } else if b.bit(163) {
                        VE
                    } else {
                        DC
                    };
                    modes[0] = m;
                    (top_modes[mx], left_modes) = ([m; 4], [m; 4]);
                }
                let uv = if !b.bit(142) {
                    DC
                } else if !b.bit(114) {
                    VE
                } else if b.bit(183) {
                    TM
                } else {
                    HE
                };
                // Katsayılar
                co.fill(0);
                let (t, l) = (&mut top_nz[mx], &mut left_nz);
                // Her 4×4 bloğun katsayı sayısı
                let mut counts = [0usize; 24];
                if skipped {
                    let (a, c) = (t[8], l[8]);
                    (*t, *l) = ([false; 9], [false; 9]);
                    if small {
                        (t[8], l[8]) = (a, c);
                    }
                } else {
                    let mut first = 0;
                    if !small {
                        let mut dc = [0i16; 16];
                        let n = coefficients(tokens, &probs[1], t[8] as usize + l[8] as usize, q[seg][1], 0, &mut dc);
                        (t[8], l[8]) = (n > 0, n > 0);
                        hadamard(&dc, &mut co);
                        first = 1;
                    }
                    let kind = &probs[if small { 3 } else { 0 }];
                    for i in 0..16 {
                        let (x, y) = (i & 3, i >> 2);
                        let n = coefficients(tokens, kind, t[x] as usize + l[y] as usize, q[seg][0], first, &mut co[i * 16..][..16]);
                        (t[x], l[y]) = (n > first, n > first);
                        counts[i] = n;
                    }
                    for i in 0..8 {
                        let (x, y) = (4 + i / 4 * 2 + (i & 1), 4 + i / 4 * 2 + (i >> 1 & 1));
                        let n = coefficients(tokens, &probs[2], t[x] as usize + l[y] as usize, q[seg][2], 0, &mut co[(16 + i) * 16..][..16]);
                        (t[x], l[y]) = (n > 0, n > 0);
                        counts[16 + i] = n;
                    }
                    // Katsayısı olmayan blok da atlanmış sayılır (iç kenarları süzülmez)
                    skipped = (0..24).all(|i| counts[i] <= 1 && co[i * 16] == 0);
                }
                let mut f = filters[seg][small as usize];
                f.all |= !skipped;
                applied[my * mw + mx] = f;

                // Kestirim
                if mx > 0 {
                    for j in 0..17 {
                        let r = Y - S + j * S;
                        wy.copy_within(r + 12..r + 16, r - 4);
                    }
                    for c in &mut wc {
                        for j in 0..9 {
                            let r = Y - S + j * S;
                            c.copy_within(r + 4..r + 8, r - 4);
                        }
                    }
                }
                if my > 0 {
                    wy[Y - S..Y - S + 16].copy_from_slice(&top_y[mx]);
                    wc[0][Y - S..Y - S + 8].copy_from_slice(&top_uv[mx][0]);
                    wc[1][Y - S..Y - S + 8].copy_from_slice(&top_uv[mx][1]);
                }
                if small {
                    if my > 0 {
                        let r = if mx + 1 < mw { top_y[mx + 1][..4].try_into().unwrap() } else { [top_y[mx][15]; 4] };
                        wy[Y - S + 16..Y - S + 20].copy_from_slice(&r);
                    }
                    for j in 1..4 {
                        wy.copy_within(Y - S + 16..Y - S + 20, Y - S + 16 + j * 4 * S);
                    }
                    for i in 0..16 {
                        let at = Y + (i >> 2) * 4 * S + (i & 3) * 4;
                        predict4(&mut wy, at, modes[i]);
                        inverse(&co[i * 16..][..16], &mut wy, at);
                    }
                } else {
                    predict_big(&mut wy, 16, modes[0], mx > 0, my > 0);
                    for i in 0..16 {
                        inverse(&co[i * 16..][..16], &mut wy, Y + (i >> 2) * 4 * S + (i & 3) * 4);
                    }
                }
                for (k, c) in wc.iter_mut().enumerate() {
                    predict_big(c, 8, uv, mx > 0, my > 0);
                    for i in 0..4 {
                        inverse(&co[(16 + k * 4 + i) * 16..][..16], c, Y + (i >> 1) * 4 * S + (i & 1) * 4);
                    }
                }
                top_y[mx].copy_from_slice(&wy[Y + 15 * S..][..16]);
                for j in 0..16 {
                    img.y[(my * 16 + j) * img.ys + mx * 16..][..16].copy_from_slice(&wy[Y + j * S..][..16]);
                }
                for (k, out) in [&mut img.u, &mut img.v].into_iter().enumerate() {
                    top_uv[mx][k].copy_from_slice(&wc[k][Y + 7 * S..][..8]);
                    for j in 0..8 {
                        out[(my * 8 + j) * mw * 8 + mx * 8..][..8].copy_from_slice(&wc[k][Y + j * S..][..8]);
                    }
                }
            }
        }
        for (i, f) in applied.iter().enumerate().filter(|(_, f)| f.limit != 0) {
            img.filter(i % mw, i / mw, f, simple);
        }
        Ok(img.rgb(w, h))
    }

    fn filter(&mut self, mx: usize, my: usize, f: &Filter, simple: bool) {
        let ys = self.ys;
        let at = my * 16 * ys + mx * 16;
        if simple {
            let mut run = |at: usize, across: usize, along: usize, limit: i32| {
                for i in 0..16 {
                    let p = at + i * along;
                    if quiet(&self.y, p, across, limit * 2 + 1) {
                        filter2(&mut self.y, p, across);
                    }
                }
            };
            for (across, along, edge) in [(1, ys, mx > 0), (ys, 1, my > 0)] {
                if edge {
                    run(at, across, along, f.limit + 4);
                }
                if f.all {
                    (1..4).for_each(|k| run(at + k * 4 * across, across, along, f.limit));
                }
            }
            return;
        }
        let cs = ys / 2;
        let c = my * 8 * cs + mx * 8;
        for (down, edge) in [(false, mx > 0), (true, my > 0)] {
            let step = |s: usize| if down { (s, 1) } else { (1, s) };
            let ((ya, yl), (ca, cl)) = (step(ys), step(cs));
            if edge {
                strong(&mut self.y, at, ya, yl, 16, f, f.limit + 4);
                strong(&mut self.u, c, ca, cl, 8, f, f.limit + 4);
                strong(&mut self.v, c, ca, cl, 8, f, f.limit + 4);
            }
            if f.all {
                (1..4).for_each(|k| normal(&mut self.y, at + k * 4 * ya, ya, yl, 16, f));
                normal(&mut self.u, c + 4 * ca, ca, cl, 8, f);
                normal(&mut self.v, c + 4 * ca, ca, cl, 8, f);
            }
        }
    }

    /// Renk düzlemleri iki yönde yumuşatılarak RGB'ye çevrilir.
    fn rgb(&self, w: usize, h: usize) -> Image {
        let mut img = Image::new(w as i32, h as i32, 0);
        let cs = self.ys / 2;
        let ch = h.div_ceil(2);
        let cw = w.div_ceil(2);
        for y in 0..h {
            let near = y / 2;
            let far = if y & 1 == 0 { near.saturating_sub(1) } else { (near + 1).min(ch - 1) };
            let row = &self.y[y * self.ys..][..w];
            let line = |p: &'_ [u8], r: usize| -> *const [u8] { &p[r * cs..][..cw] };
            // Ödünç kuralları için değil, kısalık için: dört dilim
            let (un, uf, vn, vf) = unsafe { (&*line(&self.u, near), &*line(&self.u, far), &*line(&self.v, near), &*line(&self.v, far)) };
            let out = &mut img.px[y * w..][..w];
            for (x, o) in out.iter_mut().enumerate() {
                let a = x / 2;
                let b = if x & 1 == 0 { a.wrapping_sub(1) } else { a + 1 };
                let mix = |n: &[u8], f: &[u8]| -> i32 {
                    let (na, fa) = (n[a] as i32, f[a] as i32);
                    if b >= cw {
                        return (3 * na + fa + 2) >> 2;
                    }
                    let (nb, fb) = (n[b] as i32, f[b] as i32);
                    // libwebp'nin iki aşamalı yuvarlaması
                    let diag = (na + nb + fa + fb + 8 + 2 * (nb + fa)) >> 3;
                    (diag + na) >> 1
                };
                *o = color(row[x] as i32, mix(un, uf), mix(vn, vf));
            }
        }
        img
    }
}

#[inline]
fn color(y: i32, u: i32, v: i32) -> u32 {
    let m = |v: i32, k: i32| (v * k) >> 8;
    let c = |v: i32| (v >> 6).clamp(0, 255) as u32;
    let y = m(y, 19077);
    0xff00_0000 | c(y + m(v, 26149) - 14234) << 16 | c(y - m(u, 6419) - m(v, 13320) + 8708) << 8 | c(y + m(u, 33050) - 17685)
}

/// Doğru akım bloklarının ters Walsh–Hadamard dönüşümü
fn hadamard(d: &[i16; 16], out: &mut [i16]) {
    let mut t = [0i32; 16];
    let d: [i32; 16] = core::array::from_fn(|i| d[i] as i32);
    for i in 0..4 {
        let (a0, a1, a2, a3) = (d[i] + d[12 + i], d[4 + i] + d[8 + i], d[4 + i] - d[8 + i], d[i] - d[12 + i]);
        (t[i], t[8 + i], t[4 + i], t[12 + i]) = (a0 + a1, a0 - a1, a3 + a2, a3 - a2);
    }
    for i in 0..4 {
        let r = &t[i * 4..][..4];
        let dc = r[0] + 3;
        let (a0, a1, a2, a3) = (dc + r[3], r[1] + r[2], r[1] - r[2], dc - r[3]);
        for (k, v) in [a0 + a1, a3 + a2, a0 - a1, a3 - a2].into_iter().enumerate() {
            out[(i * 4 + k) * 16] = (v >> 3) as i16;
        }
    }
}

/// Ters kosinüs dönüşümünü kestirime ekler.
fn inverse(c: &[i16], w: &mut [u8], at: usize) {
    if c.iter().all(|c| *c == 0) {
        return;
    }
    // Bozuk veride taşabilir; sonuç zaten anlamsızdır
    let m1 = |v: i32| (v.wrapping_mul(20091) >> 16) + v;
    let m2 = |v: i32| v.wrapping_mul(35468) >> 16;
    let mut t = [0i32; 16];
    for i in 0..4 {
        let k = |j: usize| c[i + j * 4] as i32;
        let (a, b) = (k(0) + k(2), k(0) - k(2));
        let (e, d) = (m2(k(1)) - m1(k(3)), m1(k(1)) + m2(k(3)));
        t[i * 4..i * 4 + 4].copy_from_slice(&[a + d, b + e, b - e, a - d]);
    }
    for i in 0..4 {
        let dc = t[i] + 4;
        let (a, b) = (dc + t[8 + i], dc - t[8 + i]);
        let (e, d) = (m2(t[4 + i]) - m1(t[12 + i]), m1(t[4 + i]) + m2(t[12 + i]));
        for (x, v) in [a + d, b + e, b - e, a - d].into_iter().enumerate() {
            let p = &mut w[at + i * S + x];
            *p = clip(*p as i32 + (v >> 3));
        }
    }
}

/// 16×16 ve 8×8 kestirimi
fn predict_big(w: &mut [u8], n: usize, mode: u8, left: bool, up: bool) {
    match mode {
        VE => (0..n).for_each(|j| w.copy_within(Y - S..Y - S + n, Y + j * S)),
        HE => {
            for j in 0..n {
                let v = w[Y + j * S - 1];
                w[Y + j * S..][..n].fill(v);
            }
        }
        TM => motion(w, Y, n),
        _ => {
            let bits = n.trailing_zeros();
            let mut s = 0;
            if left {
                s += (0..n).map(|j| w[Y + j * S - 1] as u32).sum::<u32>();
            }
            if up {
                s += w[Y - S..Y - S + n].iter().map(|v| *v as u32).sum::<u32>();
            }
            let v = match left as u32 + up as u32 {
                0 => 128,
                k => (s + (1 << (bits + k - 2))) >> (bits + k - 1),
            };
            (0..n).for_each(|j| w[Y + j * S..][..n].fill(v as u8));
        }
    }
}

fn motion(w: &mut [u8], at: usize, n: usize) {
    let c = w[at - S - 1] as i32;
    for j in 0..n {
        let l = w[at + j * S - 1] as i32 - c;
        for i in 0..n {
            w[at + j * S + i] = clip(w[at - S + i] as i32 + l);
        }
    }
}

fn predict4(w: &mut [u8], at: usize, mode: u8) {
    // Kenar: e[0..4] sol (alttan üste), e[4] köşe, e[5..13] üst
    let e: [u32; 13] = core::array::from_fn(|i| if i < 4 { w[at + (3 - i) * S - 1] } else { w[at - S + i - 5] } as u32);
    let a3 = |i: usize| ((e[i - 1] + 2 * e[i] + e[i + 1] + 2) >> 2) as u8;
    let a2 = |i: usize| ((e[i] + e[i + 1] + 1) >> 1) as u8;
    let mut put = |f: &dyn Fn(usize, usize) -> u8| {
        for y in 0..4 {
            for x in 0..4 {
                w[at + y * S + x] = f(x, y);
            }
        }
    };
    match mode {
        0 => {
            let v = (e[..4].iter().sum::<u32>() + e[5..9].iter().sum::<u32>() + 4) >> 3;
            put(&|_, _| v as u8);
        }
        1 => motion(w, at, 4),
        2 => put(&|x, _| a3(5 + x)),
        3 => put(&|_, y| if y == 3 { ((e[1] + 3 * e[0] + 2) >> 2) as u8 } else { a3(3 - y) }),
        4 => put(&|x, y| a3(4 + x - y)),
        5 => put(&|x, y| match (2 * x as i32) - y as i32 {
            -1 => a3(4),
            -2 => a3(3),
            -3 => a3(2),
            k if k & 1 == 0 => a2(4 + k as usize / 2),
            k => a3(4 + (k as usize + 1) / 2),
        }),
        6 => put(&|x, y| if x + y == 6 { ((e[11] + 3 * e[12] + 2) >> 2) as u8 } else { a3(6 + x + y) }),
        7 => put(&|x, y| match (x, y) {
            (3, 2) => a3(10),
            (3, 3) => a3(11),
            _ if y & 1 == 0 => a2(5 + x + y / 2),
            _ => a3(6 + x + y / 2),
        }),
        8 => put(&|x, y| match (2 * y as i32) - x as i32 {
            -1 => a3(4),
            -2 => a3(5),
            -3 => a3(6),
            k if k & 1 == 0 => a2(3 - k as usize / 2),
            k => a3(3 - k as usize / 2),
        }),
        _ => put(&|x, y| match x + 2 * y {
            k @ (0 | 2 | 4) => a2(2 - k / 2),
            k @ (1 | 3) => a3(2 - k / 2),
            5 => ((e[1] + 3 * e[0] + 2) >> 2) as u8,
            _ => e[0] as u8,
        }),
    }
}

// Süzgeçler: `p` kenarın hemen ardındaki örnek, `s` kenara dik adım

fn quiet(d: &[u8], p: usize, s: usize, t: i32) -> bool {
    let g = |i: usize| d[i] as i32;
    4 * (g(p - s) - g(p)).abs() + (g(p - 2 * s) - g(p + s)).abs() <= t
}

fn smooth(d: &[u8], p: usize, s: usize, t: i32, inner: i32) -> bool {
    quiet(d, p, s, t) && [p - 4 * s, p - 3 * s, p - 2 * s, p, p + s, p + 2 * s].into_iter().all(|i| (d[i] as i32 - d[i + s] as i32).abs() <= inner)
}

fn signed(v: i32) -> i32 {
    v.clamp(-128, 127)
}

fn bump(d: &mut [u8], i: usize, v: i32) {
    d[i] = clip(d[i] as i32 + v);
}

fn step(d: &[u8], p: usize, s: usize) -> (i32, i32) {
    let g = |i: usize| d[i] as i32;
    (3 * (g(p) - g(p - s)), signed(g(p - 2 * s) - g(p + s)))
}

fn filter2(d: &mut [u8], p: usize, s: usize) {
    let (a, b) = step(d, p, s);
    let a = a + b;
    let t = |v: i32| (v >> 3).clamp(-16, 15);
    bump(d, p - s, t(a + 3));
    bump(d, p, -t(a + 4));
}

fn high(d: &[u8], p: usize, s: usize, t: i32) -> bool {
    let g = |i: usize| d[i] as i32;
    (g(p - 2 * s) - g(p - s)).abs() > t || (g(p + s) - g(p)).abs() > t
}

/// Makro blok kenarı
fn strong(d: &mut [u8], at: usize, s: usize, along: usize, n: usize, f: &Filter, limit: i32) {
    for p in (0..n).map(|i| at + i * along) {
        if !smooth(d, p, s, 2 * limit + 1, f.inner) {
            continue;
        }
        if high(d, p, s, f.hev) {
            filter2(d, p, s);
            continue;
        }
        let (a, b) = step(d, p, s);
        let a = signed(a + b);
        for (k, m) in [27, 18, 9].into_iter().enumerate() {
            let v = (m * a + 63) >> 7;
            bump(d, p - (k + 1) * s, v);
            bump(d, p + k * s, -v);
        }
    }
}

/// 4×4 blokların iç kenarı
fn normal(d: &mut [u8], at: usize, s: usize, along: usize, n: usize, f: &Filter) {
    for p in (0..n).map(|i| at + i * along) {
        if !smooth(d, p, s, 2 * f.limit + 1, f.inner) {
            continue;
        }
        if high(d, p, s, f.hev) {
            filter2(d, p, s);
            continue;
        }
        let a = step(d, p, s).0;
        let t = |v: i32| (v >> 3).clamp(-16, 15);
        let (a1, a2) = (t(a + 4), t(a + 3));
        let a3 = (a1 + 1) >> 1;
        bump(d, p - 2 * s, a3);
        bump(d, p - s, a2);
        bump(d, p, -a1);
        bump(d, p + s, -a3);
    }
}
