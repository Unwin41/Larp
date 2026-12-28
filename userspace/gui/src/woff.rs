//! Web yazı tipi kapları: WOFF (tablo başına zlib) ve WOFF2 (Brotli ve glif
//! dönüşümü). İkisi de [`crate::ttf::Face`]'in okuduğu düz TrueType'a açılır.
//!
//! Glif ipuçları (instructions) kullanılmadığından çıktıya yazılmaz.

use alloc::vec::Vec;

use larp::{brotli, deflate};

/// Açılmış yazı tipinin en büyük boyu
const LIMIT: usize = 32 << 20;

struct In<'a>(&'a [u8]);

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    /// UIntBase128
    fn base128(&mut self) -> Option<usize> {
        let mut v = 0u32;
        for i in 0..5 {
            let b = self.u8()?;
            if i == 0 && b == 0x80 || v & 0xfe00_0000 != 0 {
                return None;
            }
            v = v << 7 | b as u32 & 0x7f;
            if b & 0x80 == 0 {
                return Some(v as usize);
            }
        }
        None
    }
    /// 255UInt16
    fn short(&mut self) -> Option<usize> {
        Some(match self.u8()? {
            253 => self.u16()? as usize,
            254 => self.u8()? as usize + 506,
            255 => self.u8()? as usize + 253,
            v => v as usize,
        })
    }
}

type Table = ([u8; 4], Vec<u8>);

/// Sıkıştırılmış kapları açar; düz yazı tipi olduğu gibi döner.
pub fn unpack(data: Vec<u8>) -> Option<Vec<u8>> {
    match data.get(..4)? {
        b"wOFF" => woff1(&data),
        b"wOF2" => woff2(&data),
        _ => Some(data),
    }
}

fn build(flavor: u32, mut tables: Vec<Table>) -> Vec<u8> {
    tables.sort_by_key(|t| t.0);
    let mut out = Vec::new();
    out.extend_from_slice(&flavor.to_be_bytes());
    out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    let mut at = 12 + tables.len() * 16;
    for (tag, d) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(d.len() as u32).to_be_bytes());
        at += d.len().next_multiple_of(4);
    }
    for (_, d) in &tables {
        out.extend_from_slice(d);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

fn woff1(d: &[u8]) -> Option<Vec<u8>> {
    let mut r = In(d.get(4..)?);
    let flavor = r.u32()?;
    r.u32()?;
    let n = r.u16()?;
    let mut r = In(d.get(44..)?);
    let mut tables = Vec::new();
    let mut total = 0;
    for _ in 0..n {
        let tag = r.take(4)?.try_into().ok()?;
        let (off, comp, orig) = (r.u32()? as usize, r.u32()? as usize, r.u32()? as usize);
        r.u32()?;
        total += orig;
        if total > LIMIT {
            return None;
        }
        let raw = d.get(off..off.checked_add(comp)?)?;
        let t = if comp < orig { deflate::zlib_decompress_limit(raw, orig).ok()? } else { raw.to_vec() };
        if t.len() != orig {
            return None;
        }
        tables.push((tag, t));
    }
    Some(build(flavor, tables))
}

#[rustfmt::skip]
const TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf", b"loca", b"prep", b"CFF ", b"VORG", b"EBDT",
    b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT", b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC", b"JSTF", b"MATH",
    b"CBDT", b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar", b"fdsc", b"feat", b"fmtx", b"fvar",
    b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd", b"prop", b"trak", b"Zapf", b"Silf", b"Glat", b"Gloc", b"Feat", b"Sill",
];

fn woff2(d: &[u8]) -> Option<Vec<u8>> {
    let mut r = In(d.get(4..)?);
    let flavor = r.u32()?;
    if flavor == u32::from_be_bytes(*b"ttcf") {
        return None;
    }
    r.u32()?;
    let n = r.u16()?;
    r.u16()?;
    r.u32()?;
    let packed = r.u32()? as usize;
    let mut r = In(d.get(48..)?);
    // (etiket, dönüştürülmüş mü, akıştaki boy)
    let mut dir: Vec<([u8; 4], bool, usize)> = Vec::new();
    let mut total = 0;
    for _ in 0..n {
        let f = r.u8()?;
        let tag: [u8; 4] = match f & 63 {
            63 => r.take(4)?.try_into().ok()?,
            k => *TAGS[k as usize],
        };
        let mut len = r.base128()?;
        let transformed = (f >> 6 != 0) != matches!(&tag, b"glyf" | b"loca") && (f >> 6 == 0 || f >> 6 != 3);
        if transformed {
            len = r.base128()?;
        }
        total += len;
        if total > LIMIT {
            return None;
        }
        dir.push((tag, transformed, len));
    }
    let raw = brotli::decompress_limit(r.take(packed)?, total).ok()?;
    let mut r = In(&raw);
    let mut tables: Vec<Table> = Vec::new();
    let mut hmtx = None;
    let mut mins = Vec::new();
    for (tag, transformed, len) in dir {
        let t = r.take(len)?;
        match (&tag, transformed) {
            (b"glyf", true) => {
                let (glyf, loca, m) = glyphs(t)?;
                mins = m;
                tables.push((tag, glyf));
                tables.push((*b"loca", loca));
            }
            (b"loca", true) => {}
            (b"hmtx", true) => hmtx = Some(t),
            (_, true) => return None,
            _ => tables.push((tag, t.to_vec())),
        }
    }
    let find = |tables: &mut Vec<Table>, tag: &[u8; 4]| tables.iter().position(|t| t.0 == *tag);
    if !mins.is_empty() {
        // loca uzun biçimde yazıldı
        let i = find(&mut tables, b"head")?;
        tables[i].1.get_mut(50..52)?.copy_from_slice(&[0, 1]);
    }
    if let Some(t) = hmtx {
        let i = find(&mut tables, b"hhea")?;
        let n = In(tables[i].1.get(34..)?).u16()? as usize;
        tables.push((*b"hmtx", metrics(t, n, &mins)?));
    }
    Some(build(flavor, tables))
}

/// Dönüştürülmüş `hmtx`: sol boşluklar gliflerin en küçük x'idir.
fn metrics(t: &[u8], n: usize, mins: &[i16]) -> Option<Vec<u8>> {
    let mut r = In(t);
    let f = r.u8()?;
    let mut adv = In(r.take(n * 2)?);
    let mut out = Vec::new();
    for (i, &m) in mins.iter().enumerate() {
        let long = i < n;
        if long {
            out.extend_from_slice(adv.take(2)?);
        }
        let omitted = f & if long { 1 } else { 2 } != 0;
        out.extend_from_slice(&if omitted { m } else { r.u16()? as i16 }.to_be_bytes());
    }
    Some(out)
}

/// Dönüştürülmüş `glyf`: (glyf, uzun loca, her glifin en küçük x'i)
fn glyphs(t: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<i16>)> {
    let mut r = In(t);
    r.u16()?;
    r.u16()?;
    let n = r.u16()? as usize;
    r.u16()?;
    let mut sizes = [0usize; 7];
    for s in &mut sizes {
        *s = r.u32()? as usize;
    }
    let mut part = |i: usize| r.take(sizes[i]).map(In);
    let (mut contours, mut points, mut flags, mut coords, mut composite, mut boxes) = (part(0)?, part(1)?, part(2)?, part(3)?, part(4)?, part(5)?);
    let bitmap = boxes.take(n.div_ceil(32) * 4)?;
    let (mut glyf, mut loca, mut mins) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..n {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        let nc = contours.u16()? as i16;
        let bbox = if bitmap[i / 8] & 0x80 >> (i % 8) != 0 { Some(boxes.take(8)?) } else { None };
        if nc == 0 {
            mins.push(0);
            continue;
        }
        glyf.extend_from_slice(&nc.to_be_bytes());
        if nc < 0 {
            let b = bbox?;
            glyf.extend_from_slice(b);
            mins.push(i16::from_be_bytes([b[0], b[1]]));
            let mut hints = false;
            loop {
                let f = composite.u16()?;
                hints |= f & 0x100 != 0;
                glyf.extend_from_slice(&(f & !0x100).to_be_bytes());
                let scale = match f {
                    _ if f & 0x08 != 0 => 2,
                    _ if f & 0x40 != 0 => 4,
                    _ if f & 0x80 != 0 => 8,
                    _ => 0,
                };
                glyf.extend_from_slice(composite.take(2 + if f & 1 != 0 { 4 } else { 2 } + scale)?);
                if f & 0x20 == 0 {
                    break;
                }
            }
            if hints {
                coords.short()?;
            }
        } else {
            let mut ends = Vec::new();
            let mut total = 0;
            for _ in 0..nc {
                total += points.short()?;
                ends.extend_from_slice(&u16::try_from(total.checked_sub(1)?).ok()?.to_be_bytes());
            }
            let (mut fl, mut xs, mut ys) = (Vec::new(), Vec::new(), Vec::new());
            let (mut x, mut y) = (0i32, 0i32);
            let (mut lo, mut hi) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
            for f in flags.take(total)? {
                let (dx, dy) = triplet(f & 0x7f, &mut coords)?;
                x += dx;
                y += dy;
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
                // Noktalar tam 16 bit; sıfır fark yer tutmaz
                fl.push((f >> 7 ^ 1) | if dx == 0 { 0x10 } else { 0 } | if dy == 0 { 0x20 } else { 0 });
                if dx != 0 {
                    xs.extend_from_slice(&(dx as i16).to_be_bytes());
                }
                if dy != 0 {
                    ys.extend_from_slice(&(dy as i16).to_be_bytes());
                }
            }
            coords.short()?;
            if total == 0 {
                (lo, hi) = ((0, 0), (0, 0));
            }
            match bbox {
                Some(b) => {
                    glyf.extend_from_slice(b);
                    mins.push(i16::from_be_bytes([b[0], b[1]]));
                }
                None => {
                    for v in [lo.0, lo.1, hi.0, hi.1] {
                        glyf.extend_from_slice(&(v as i16).to_be_bytes());
                    }
                    mins.push(lo.0 as i16);
                }
            }
            glyf.extend_from_slice(&ends);
            glyf.extend_from_slice(&[0, 0]);
            glyf.extend_from_slice(&fl);
            glyf.extend_from_slice(&xs);
            glyf.extend_from_slice(&ys);
        }
        glyf.resize(glyf.len().next_multiple_of(4), 0);
        if glyf.len() > LIMIT {
            return None;
        }
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    Some((glyf, loca, mins))
}

/// Bir noktanın öncekinden farkı (WOFF2, 5.2)
fn triplet(f: u8, r: &mut In) -> Option<(i32, i32)> {
    let f = f as i32;
    let sign = |f: i32, v: i32| if f & 1 != 0 { v } else { -v };
    let mut b = || r.u8().map(i32::from);
    let a = b()?;
    Some(match f {
        0..10 => (0, sign(f, ((f & 14) << 7) + a)),
        10..20 => (sign(f, (((f - 10) & 14) << 7) + a), 0),
        20..84 => (sign(f, 1 + ((f - 20) & 0x30) + (a >> 4)), sign(f >> 1, 1 + (((f - 20) & 0x0c) << 2) + (a & 15))),
        84..120 => (sign(f, 1 + ((f - 84) / 12 << 8) + a), sign(f >> 1, 1 + ((f - 84) % 12 >> 2 << 8) + b()?)),
        120..124 => {
            let c = b()?;
            (sign(f, (a << 4) + (c >> 4)), sign(f >> 1, ((c & 15) << 8) + b()?))
        }
        _ => (sign(f, (a << 8) + b()?), sign(f >> 1, (b()? << 8) + b()?)),
    })
}
