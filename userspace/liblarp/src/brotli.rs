//! Brotli (RFC 7932) açıcı: web sayfaları (`Content-Encoding: br`) ve WOFF2
//! yazı tipleri için.
//!
//! Sıkıştırıcı yoktur. `brotli.sozluk`, belgenin ekindeki 122 784 baytlık sabit
//! sözlüktür.

use crate::deflate::{Error, Result};
use crate::dil;
use crate::prefix::{Bits, Code};
use alloc::vec;
use alloc::vec::Vec;

static DICTIONARY: &[u8; 122_784] = include_bytes!("brotli.sozluk");
/// Sözlükte her uzunluktaki kelime sayısının ikilik logaritması
const SIZE_BITS: [u8; 25] = [0, 0, 0, 0, 10, 10, 11, 11, 10, 10, 10, 10, 10, 9, 9, 8, 7, 7, 8, 7, 7, 6, 6, 5, 5];

const AFFIXES: [&str; 50] = [
    " ", ", ", " of the ", " of ", "s ", ".", " and ", " in ", "\"", " to ", "\">", "\n", ". ", "]", " for ", " a ", " that ", "'", " with ", " from ", " by ", "(", ". The ",
    " on ", " as ", " is ", "ing ", "\n\t", ":", "ed ", "=\"", " at ", "ly ", ",", "='", ".com/", ". This ", " not ", "er ", "al ", "ful ", "ive ", "less ", "est ", "ize ",
    "\u{a0}", "ous ", " the ", "e ", "",
];

/// Dönüşümler: (ön ek, tür, son ek)
#[rustfmt::skip]
const TRANSFORMS: [u8; 363] = [
    49, 0, 49, 49, 0, 0, 0, 0, 0, 49, 12, 49, 49, 10, 0, 49, 0, 47, 0, 0, 49, 4, 0, 0, 49, 0, 3, 49, 10, 49, 49, 0, 6, 49, 13, 49,
    49, 1, 49, 1, 0, 0, 49, 0, 1, 0, 10, 0, 49, 0, 7, 49, 0, 9, 48, 0, 0, 49, 0, 8, 49, 0, 5, 49, 0, 10, 49, 0, 11, 49, 3, 49,
    49, 0, 13, 49, 0, 14, 49, 14, 49, 49, 2, 49, 49, 0, 15, 49, 0, 16, 0, 10, 49, 49, 0, 12, 5, 0, 49, 0, 0, 1, 49, 15, 49, 49, 0, 18,
    49, 0, 17, 49, 0, 19, 49, 0, 20, 49, 16, 49, 49, 17, 49, 47, 0, 49, 49, 4, 49, 49, 0, 22, 49, 11, 49, 49, 0, 23, 49, 0, 24, 49, 0, 25,
    49, 7, 49, 49, 1, 26, 49, 0, 27, 49, 0, 28, 0, 0, 12, 49, 0, 29, 49, 20, 49, 49, 18, 49, 49, 6, 49, 49, 0, 21, 49, 10, 1, 49, 8, 49,
    49, 0, 31, 49, 0, 32, 47, 0, 3, 49, 5, 49, 49, 9, 49, 0, 10, 1, 49, 10, 8, 5, 0, 21, 49, 11, 0, 49, 10, 10, 49, 0, 30, 0, 0, 5,
    35, 0, 49, 47, 0, 2, 49, 10, 17, 49, 0, 36, 49, 0, 33, 5, 0, 0, 49, 10, 21, 49, 10, 5, 49, 0, 37, 0, 0, 30, 49, 0, 38, 0, 11, 0,
    49, 0, 39, 0, 11, 49, 49, 0, 34, 49, 11, 8, 49, 10, 12, 0, 0, 21, 49, 0, 40, 0, 10, 12, 49, 0, 41, 49, 0, 42, 49, 11, 17, 49, 0, 43,
    0, 10, 5, 49, 11, 10, 0, 0, 34, 49, 10, 33, 49, 0, 44, 49, 11, 5, 45, 0, 49, 0, 0, 33, 49, 10, 30, 49, 11, 30, 49, 0, 46, 49, 11, 1,
    49, 10, 34, 0, 10, 33, 0, 11, 30, 0, 11, 1, 49, 11, 33, 49, 11, 21, 49, 11, 12, 0, 11, 5, 49, 11, 34, 0, 11, 12, 0, 10, 30, 0, 11, 34,
    0, 10, 34,
];

/// UTF-8 bağlamı: önce son bayt, sonra ondan önceki için
#[rustfmt::skip]
const UTF8: [u8; 512] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 12, 16, 12, 12, 20, 12, 16, 24, 28, 12, 12, 32, 12, 36, 12,
    44, 44, 44, 44, 44, 44, 44, 44, 44, 44, 32, 32, 24, 40, 28, 12, 12, 48, 52, 52, 52, 48, 52, 52, 52, 48, 52, 52, 52, 52, 52, 48, 52, 52, 52, 52, 52, 48, 52, 52, 52, 52, 52, 24, 12, 28, 12, 12,
    12, 56, 60, 60, 60, 56, 60, 60, 60, 56, 60, 60, 60, 60, 60, 56, 60, 60, 60, 60, 60, 56, 60, 60, 60, 60, 60, 24, 12, 28, 12, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1,
    0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1,
    2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3,
    2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 1, 1, 1, 1, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
];

/// Akıştan kod okur (RFC 7932, 3.4 ve 3.5)
fn parse_code(b: &mut Bits, alphabet: usize) -> Result<Code> {
    let mut lengths = vec![0u8; alphabet];
    let skip = b.get(2);
    if skip == 1 {
        let n = b.get(2) + 1;
        let bits = usize::BITS - (alphabet - 1).leading_zeros();
        let mut s = [0usize; 4];
        for i in 0..n {
            s[i] = b.get(bits);
            if s[i] >= alphabet || s[..i].contains(&s[i]) {
                return Err(Error::Corrupt(dil!("basit kodun simgesi", "simple code symbol")));
            }
        }
        let l: [u8; 4] = match n {
            1 => return Ok(Code::single(s[0] as u16)),
            2 => [1, 1, 0, 0],
            3 => [1, 2, 2, 0],
            _ if b.get(1) == 0 => [2; 4],
            _ => [1, 2, 3, 3],
        };
        for i in 0..n {
            lengths[s[i]] = l[i];
        }
        return Ok(Code::new(&lengths));
    }
    const ORDER: [u8; 18] = [1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    const VALUE: [u8; 16] = [0, 4, 3, 2, 0, 4, 3, 1, 0, 4, 3, 2, 0, 4, 3, 5];
    const LENGTH: [u8; 16] = [2, 2, 2, 3, 2, 2, 2, 4, 2, 2, 2, 3, 2, 2, 2, 4];
    let mut cl = [0u8; 18];
    let (mut space, mut n) = (32i32, 0);
    for &o in &ORDER[skip..] {
        if space <= 0 {
            break;
        }
        let v = b.peek() as usize & 15;
        b.skip(LENGTH[v] as u32);
        cl[o as usize] = VALUE[v];
        if VALUE[v] != 0 {
            space -= 32 >> VALUE[v];
            n += 1;
        }
    }
    if space < 0 || n == 0 || n > 1 && space != 0 {
        return Err(Error::Corrupt(dil!("kod uzunluğu kodu", "code length code")));
    }
    let cl = Code::new(&cl);
    let (mut i, mut space) = (0, 32768i32);
    let (mut last, mut repeat, mut of) = (8u8, 0usize, 0u8);
    while i < alphabet && space > 0 {
        let s = cl.read(b) as u8;
        if s < 16 {
            (lengths[i], repeat) = (s, 0);
            i += 1;
            if s != 0 {
                last = s;
                space -= 32768 >> s;
            }
            continue;
        }
        let (extra, v) = if s == 16 { (2, last) } else { (3, 0) };
        if repeat > 0 && of != v {
            repeat = 0;
        }
        of = v;
        let old = repeat;
        repeat = if repeat > 0 { (repeat - 2) << extra } else { 0 } + 3 + b.get(extra);
        let more = repeat - old;
        if i + more > alphabet {
            return Err(Error::Corrupt(dil!("tekrar sayısı", "repeat count")));
        }
        lengths[i..i + more].fill(v);
        i += more;
        if v != 0 {
            space -= (more as i32) << (15 - v);
        }
    }
    if space != 0 {
        return Err(Error::Corrupt(dil!("eksik ön ek kodu", "incomplete prefix code")));
    }
    Ok(Code::new(&lengths))
}

/// Blok sayıları ve ağaç sayıları: 1..=256
fn small(b: &mut Bits) -> usize {
    if b.get(1) == 0 {
        return 1;
    }
    let n = b.get(3) as u32;
    1 + (1 << n) + b.get(n)
}

/// Bir türün (harf, komut, uzaklık) blok bölünmesi
struct Blocks {
    n: usize,
    codes: Option<(Code, Code)>,
    left: usize,
    now: usize,
    before: usize,
}

impl Blocks {
    fn parse(b: &mut Bits) -> Result<Blocks> {
        let n = small(b);
        let mut s = Blocks { n, codes: None, left: usize::MAX, now: 0, before: 1 };
        if n > 1 {
            s.codes = Some((parse_code(b, n + 2)?, parse_code(b, 26)?));
            s.count(b);
        }
        Ok(s)
    }

    fn count(&mut self, b: &mut Bits) {
        const BASE: [u16; 26] = [1, 5, 9, 13, 17, 25, 33, 41, 49, 65, 81, 97, 113, 145, 177, 209, 241, 305, 369, 497, 753, 1265, 2289, 4337, 8433, 16625];
        const EXTRA: [u8; 26] = [2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 7, 8, 9, 10, 11, 12, 13, 24];
        if let Some((_, c)) = &self.codes {
            let s = c.read(b);
            self.left = BASE[s] as usize + b.get(EXTRA[s] as u32);
        }
    }

    /// Sıradaki öğe için; blok değiştiyse `true`
    #[inline]
    fn step(&mut self, b: &mut Bits) -> bool {
        let new = self.left == 0;
        if new && let Some((c, _)) = &self.codes {
            let t = match c.read(b) {
                0 => self.before,
                1 => (self.now + 1) % self.n,
                t => t - 2,
            };
            (self.before, self.now) = (self.now, t);
            self.count(b);
        }
        self.left -= 1;
        new
    }
}

fn context_map(b: &mut Bits, size: usize) -> Result<(Vec<u8>, usize)> {
    let trees = small(b);
    let mut map = vec![0u8; size];
    if trees < 2 {
        return Ok((map, trees));
    }
    let run = if b.get(1) == 1 { b.get(4) + 1 } else { 0 };
    let code = parse_code(b, trees + run)?;
    let mut i = 0;
    while i < size {
        match code.read(b) {
            0 => i += 1,
            s if s <= run => {
                i += (1 << s) + b.get(s as u32);
                if i > size {
                    return Err(Error::Corrupt(dil!("bağlam haritası", "context map")));
                }
            }
            s => {
                map[i] = (s - run) as u8;
                i += 1;
            }
        }
    }
    if b.get(1) == 1 {
        let mut mtf: [u8; 256] = core::array::from_fn(|i| i as u8);
        for m in &mut map {
            let k = *m as usize;
            *m = mtf[k];
            mtf[..=k].rotate_right(1);
        }
    }
    Ok((map, trees))
}

fn upper(w: &mut [u8]) -> usize {
    match w[0] {
        0..0xc0 => {
            w[0] ^= if w[0].is_ascii_lowercase() { 32 } else { 0 };
            1
        }
        0xc0..0xe0 => {
            w.get_mut(1).map(|c| *c ^= 32);
            2
        }
        _ => {
            w.get_mut(2).map(|c| *c ^= 5);
            3
        }
    }
}

fn dictionary_word(out: &mut Vec<u8>, len: usize, id: usize) -> Result<()> {
    let bits = SIZE_BITS.get(len).copied().filter(|b| *b > 0).ok_or(Error::Corrupt(dil!("sözlük kelimesi", "dictionary word")))? as usize;
    let t = TRANSFORMS.get((id >> bits) * 3..(id >> bits) * 3 + 3).ok_or(Error::Corrupt(dil!("sözlük dönüşümü", "dictionary transform")))?;
    let base: usize = (4..len).map(|l| l << SIZE_BITS[l]).sum();
    let at = base + (id & ((1 << bits) - 1)) * len;
    let mut w = &DICTIONARY[at..at + len];
    match t[1] {
        k @ 1..=9 => w = &w[..len.saturating_sub(k as usize)],
        k @ 12..=20 => w = &w[(k as usize - 11).min(len)..],
        _ => {}
    }
    out.extend_from_slice(AFFIXES[t[0] as usize].as_bytes());
    let s = out.len();
    out.extend_from_slice(w);
    match t[1] {
        10 => _ = upper(&mut out[s..]),
        11 => {
            let mut i = s;
            while i < out.len() {
                i += upper(&mut out[i..]);
            }
        }
        _ => {}
    }
    out.extend_from_slice(AFFIXES[t[2] as usize].as_bytes());
    Ok(())
}

const INSERT: [(u16, u8); 24] = [
    (0, 0),
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 1),
    (8, 1),
    (10, 2),
    (14, 2),
    (18, 3),
    (26, 3),
    (34, 4),
    (50, 4),
    (66, 5),
    (98, 5),
    (130, 6),
    (194, 7),
    (322, 8),
    (578, 9),
    (1090, 10),
    (2114, 12),
    (6210, 14),
    (22594, 24),
];
const COPY: [(u16, u8); 24] = [
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 1),
    (12, 1),
    (14, 2),
    (18, 2),
    (22, 3),
    (30, 3),
    (38, 4),
    (54, 4),
    (70, 5),
    (102, 5),
    (134, 6),
    (198, 7),
    (326, 8),
    (582, 9),
    (1094, 10),
    (2118, 24),
];
/// Komut simgesinin üst bitlerinden (ekleme, kopyalama) kod aralıkları
const CELLS: [(u8, u8); 11] = [(0, 0), (0, 8), (0, 0), (0, 8), (8, 0), (8, 8), (0, 16), (16, 0), (8, 16), (16, 8), (16, 16)];

/// İmzalı bağlam için bayt sınıfı
fn signed(b: u8) -> u8 {
    match b {
        0 => 0,
        1..16 => 1,
        16..64 => 2,
        64..128 => 3,
        128..192 => 4,
        192..240 => 5,
        240..255 => 6,
        255 => 7,
    }
}

/// Açar; sonuç `limit` baytı aşarsa [`Error::TooLarge`].
pub fn decompress_limit(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut b = Bits::new(data);
    let mut out: Vec<u8> = Vec::new();
    let wbits = if b.get(1) == 0 {
        16
    } else {
        match b.get(3) {
            0 => match b.get(3) {
                0 => 17,
                1 => return Err(Error::BadHeader),
                n => 8 + n,
            },
            n => 17 + n,
        }
    };
    let window = (1usize << wbits) - 16;
    let mut ring = [4usize, 11, 15, 16];
    loop {
        let last = b.get(1) == 1;
        if last && b.get(1) == 1 {
            break;
        }
        let nibbles = 4 + b.get(2) as u32;
        if nibbles == 7 {
            // Üst veri: atlanır
            if b.get(1) != 0 {
                return Err(Error::Corrupt(dil!("ayrılmış bit", "reserved bit")));
            }
            let n = b.get(2) as u32;
            let len = if n == 0 { 0 } else { b.get(8 * n) + 1 };
            if n > 1 && (len - 1) >> (8 * (n - 1)) == 0 {
                return Err(Error::Corrupt(dil!("üst veri boyu", "metadata length")));
            }
            b.align()?;
            b.bytes(len)?;
            if last {
                break;
            }
            continue;
        }
        let len = b.get(4 * nibbles) + 1;
        if nibbles > 4 && (len - 1) >> (4 * (nibbles - 1)) == 0 {
            return Err(Error::Corrupt(dil!("blok boyu", "block length")));
        }
        let end = out.len() + len;
        if end > limit {
            return Err(Error::TooLarge);
        }
        if !last && b.get(1) == 1 {
            b.align()?;
            out.extend_from_slice(b.bytes(len)?);
            continue;
        }
        let mut lit = Blocks::parse(&mut b)?;
        let mut cmd = Blocks::parse(&mut b)?;
        let mut dst = Blocks::parse(&mut b)?;
        let postfix = b.get(2) as u32;
        let direct = b.get(4) << postfix;
        let modes: Vec<u8> = (0..lit.n).map(|_| b.get(2) as u8).collect();
        let (lit_map, lit_trees) = context_map(&mut b, lit.n * 64)?;
        let (dst_map, dst_trees) = context_map(&mut b, dst.n * 4)?;
        let codes = |b: &mut Bits, n: usize, alphabet: usize| -> Result<Vec<Code>> {
            (0..n)
                .map(|_| {
                    // Bozuk veri binlerce boş ağaç kurdurmasın
                    if b.over() { Err(Error::Truncated) } else { parse_code(b, alphabet) }
                })
                .collect()
        };
        let lits = codes(&mut b, lit_trees, 256)?;
        let cmds = codes(&mut b, cmd.n, 704)?;
        let dsts = codes(&mut b, dst_trees, 16 + direct + (48 << postfix))?;
        if b.over() {
            return Err(Error::Truncated);
        }
        while out.len() < end {
            cmd.step(&mut b);
            let s = cmds[cmd.now].read(&mut b);
            let (i, c) = CELLS[s >> 6];
            let (base, extra) = INSERT[i as usize + (s >> 3 & 7)];
            let insert = base as usize + b.get(extra as u32);
            let (base, extra) = COPY[c as usize + (s & 7)];
            let copy = base as usize + b.get(extra as u32);
            if insert > end - out.len() {
                return Err(Error::Corrupt(dil!("blok sınırı aşıldı", "past the block's end")));
            }
            let (mut p1, mut p2) = (out.last().copied().unwrap_or(0), if out.len() > 1 { out[out.len() - 2] } else { 0 });
            for _ in 0..insert {
                lit.step(&mut b);
                let ctx = match modes[lit.now] {
                    0 => p1 & 63,
                    1 => p1 >> 2,
                    2 => UTF8[p1 as usize] | UTF8[256 + p2 as usize],
                    _ => signed(p1) << 3 | signed(p2),
                };
                let v = lits[lit_map[lit.now * 64 + ctx as usize] as usize].read(&mut b) as u8;
                out.push(v);
                (p2, p1) = (p1, v);
            }
            if b.over() {
                return Err(Error::Truncated);
            }
            if out.len() >= end {
                break;
            }
            let max = window.min(out.len());
            let mut code = 0;
            let distance = if s < 128 {
                ring[0]
            } else {
                dst.step(&mut b);
                code = dsts[dst_map[dst.now * 4 + (copy - 2).min(3)] as usize].read(&mut b);
                if code < 16 {
                    let (k, d) = match code {
                        0..4 => (code, 0),
                        4..10 => (0, [-1, 1, -2, 2, -3, 3][code - 4]),
                        _ => (1, [-1, 1, -2, 2, -3, 3][code - 10]),
                    };
                    let d = ring[k] as isize + d;
                    if d <= 0 {
                        return Err(Error::Corrupt(dil!("uzaklık", "distance")));
                    }
                    d as usize
                } else if code < 16 + direct {
                    code - 15
                } else {
                    let c = code - direct - 16;
                    let n = 1 + (c >> (postfix + 1)) as u32;
                    let h = c >> postfix;
                    let off = ((2 + (h & 1)) << n) - 4;
                    ((off + b.get(n)) << postfix) + (c & ((1 << postfix) - 1)) + direct + 1
                }
            };
            if distance > max {
                dictionary_word(&mut out, copy, distance - max - 1)?;
                if out.len() > end {
                    return Err(Error::Corrupt(dil!("blok sınırı aşıldı", "past the block's end")));
                }
                continue;
            }
            if s >= 128 && code != 0 {
                ring.rotate_right(1);
                ring[0] = distance;
            }
            if copy > end - out.len() {
                return Err(Error::Corrupt(dil!("blok sınırı aşıldı", "past the block's end")));
            }
            let from = out.len() - distance;
            if distance >= copy {
                out.extend_from_within(from..from + copy);
            } else {
                for i in from..from + copy {
                    out.push(out[i]);
                }
            }
        }
        if last {
            break;
        }
    }
    if b.over() {
        return Err(Error::Truncated);
    }
    Ok(out)
}
