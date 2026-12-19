//! PNG: tüm renk türleri ve bit derinlikleri (1–16), paletler ve tRNS
//! saydamlığı, Adam7 aralama. Sıkıştırma `crate::deflate` (zlib) ile açılır;
//! parça CRC'leri denetlenir.

use alloc::vec::Vec;

use super::{Error, Image, argb, check_size};
use crate::deflate;

pub const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn be32(d: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])
}

struct Header {
    width: usize,
    height: usize,
    depth: u8,
    color: u8,
    interlace: bool,
}

impl Header {
    /// Piksel başına kanal sayısı
    fn channels(&self) -> usize {
        match self.color {
            0 | 3 => 1,
            2 => 3,
            4 => 2,
            _ => 4,
        }
    }
    /// Süzgeç için piksel bayt sayısı (en az 1)
    fn bpp(&self) -> usize {
        (self.channels() * self.depth as usize).div_ceil(8)
    }
    fn stride(&self, w: usize) -> usize {
        (w * self.channels() * self.depth as usize).div_ceil(8)
    }
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Süzgeçleri geri alır: `data` satır başına bir süzgeç baytı + `stride` bayt
fn unfilter(data: &[u8], stride: usize, rows: usize, bpp: usize) -> Result<Vec<u8>, Error> {
    if data.len() < rows * (stride + 1) {
        return Err(Error::Corrupt("piksel verisi eksik"));
    }
    let mut out = alloc::vec![0u8; rows * stride];
    for y in 0..rows {
        let ft = data[y * (stride + 1)];
        let src = &data[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        let (prev, cur) = out.split_at_mut(y * stride);
        let prev = if y > 0 { &prev[(y - 1) * stride..] } else { &[][..] };
        let cur = &mut cur[..stride];
        for x in 0..stride {
            let a = if x >= bpp { cur[x - bpp] } else { 0 };
            let b = if y > 0 { prev[x] } else { 0 };
            let c = if x >= bpp && y > 0 { prev[x - bpp] } else { 0 };
            cur[x] = src[x].wrapping_add(match ft {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) / 2) as u8,
                4 => paeth(a, b, c),
                _ => return Err(Error::Corrupt("bilinmeyen süzgeç")),
            });
        }
    }
    Ok(out)
}

/// Bir satırdaki x'inci örnek (bit derinliğine göre), 16 bitte üst bayt
fn sample(row: &[u8], depth: u8, idx: usize) -> u16 {
    match depth {
        8 => row[idx] as u16,
        16 => u16::from_be_bytes([row[2 * idx], row[2 * idx + 1]]),
        _ => {
            let bit = idx * depth as usize;
            let v = row[bit / 8] >> (8 - depth as usize - bit % 8);
            (v & ((1u16 << depth) - 1) as u8) as u16
        }
    }
}

pub fn decode(d: &[u8]) -> Result<Image, Error> {
    if !d.starts_with(&SIGNATURE) {
        return Err(Error::Format);
    }
    let mut i = 8;
    let mut hdr: Option<Header> = None;
    let mut idat = Vec::new();
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    loop {
        if i + 12 > d.len() {
            return Err(Error::Corrupt("IEND yok"));
        }
        let len = be32(d, i) as usize;
        let ty = &d[i + 4..i + 8];
        let body = d.get(i + 8..i + 8 + len).ok_or(Error::Corrupt("parça kesik"))?;
        let crc = d.get(i + 8 + len..i + 12 + len).ok_or(Error::Corrupt("parça kesik"))?;
        if deflate::crc32(&d[i + 4..i + 8 + len]) != be32(crc, 0) {
            return Err(Error::Corrupt("CRC tutmuyor"));
        }
        match ty {
            b"IHDR" => {
                if len < 13 {
                    return Err(Error::Corrupt("IHDR kısa"));
                }
                let h = Header {
                    width: be32(body, 0) as usize,
                    height: be32(body, 4) as usize,
                    depth: body[8],
                    color: body[9],
                    interlace: body[12] == 1,
                };
                let ok = matches!(
                    (h.color, h.depth),
                    (0, 1 | 2 | 4 | 8 | 16) | (2 | 4 | 6, 8 | 16) | (3, 1 | 2 | 4 | 8)
                );
                if !ok || body[10] != 0 || body[11] != 0 || body[12] > 1 {
                    return Err(Error::Corrupt("geçersiz IHDR"));
                }
                check_size(h.width, h.height)?;
                hdr = Some(h);
            }
            b"PLTE" => palette = body.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {
                // Bilinmeyen kritik parça (büyük harfle başlar) çözülemez
                if ty[0] & 0x20 == 0 {
                    return Err(Error::Unsupported("bilinmeyen kritik PNG parçası"));
                }
            }
        }
        i += 12 + len;
    }
    let h = hdr.ok_or(Error::Corrupt("IHDR yok"))?;
    if h.color == 3 && palette.is_empty() {
        return Err(Error::Corrupt("palet yok"));
    }
    let (w, ht) = (h.width, h.height);
    // Açılmış verinin en büyük boyu: aralamada her geçiş için satır başı bayt da var
    let limit = if h.interlace { (h.stride(w) + 1) * ht * 2 + 1024 } else { (h.stride(w) + 1) * ht };
    let raw = deflate::zlib_decompress(&idat, limit + 64).map_err(|_| Error::Corrupt("sıkıştırılmış veri bozuk"))?;
    let mut px = alloc::vec![0u32; w * ht];
    // tRNS: gri ya da RGB için saydam renk
    let key: Option<[u16; 3]> = match (h.color, trns.len()) {
        (0, n) if n >= 2 => {
            let g = u16::from_be_bytes([trns[0], trns[1]]);
            Some([g, g, g])
        }
        (2, n) if n >= 6 => Some([
            u16::from_be_bytes([trns[0], trns[1]]),
            u16::from_be_bytes([trns[2], trns[3]]),
            u16::from_be_bytes([trns[4], trns[5]]),
        ]),
        _ => None,
    };
    let to8 = |v: u16| -> u8 {
        match h.depth {
            16 => (v >> 8) as u8,
            8 => v as u8,
            dp => (v as u32 * 255 / ((1u32 << dp) - 1)) as u8,
        }
    };
    let mut put = |row: &[u8], y: usize, xs: &mut dyn Iterator<Item = usize>| -> Result<(), Error> {
        for (n, x) in xs.enumerate() {
            let c = h.channels();
            let s = |k: usize| sample(row, h.depth, n * c + k);
            px[y * w + x] = match h.color {
                0 => {
                    let g = s(0);
                    let a = if key.is_some_and(|k| k[0] == g) { 0 } else { 255 };
                    let g8 = to8(g);
                    argb(a, g8, g8, g8)
                }
                2 => {
                    let (r, g, b) = (s(0), s(1), s(2));
                    let a = if key == Some([r, g, b]) { 0 } else { 255 };
                    argb(a, to8(r), to8(g), to8(b))
                }
                3 => {
                    let idx = s(0) as usize;
                    let p = palette.get(idx).ok_or(Error::Corrupt("palet dışı renk"))?;
                    argb(*trns.get(idx).unwrap_or(&255), p[0], p[1], p[2])
                }
                4 => {
                    let g = to8(s(0));
                    argb(to8(s(1)), g, g, g)
                }
                _ => argb(to8(s(3)), to8(s(0)), to8(s(1)), to8(s(2))),
            };
        }
        Ok(())
    };
    if !h.interlace {
        let st = h.stride(w);
        let rows = unfilter(&raw, st, ht, h.bpp())?;
        for y in 0..ht {
            put(&rows[y * st..(y + 1) * st], y, &mut (0..w))?;
        }
    } else {
        // Adam7: (x0, y0, dx, dy)
        const PASSES: [(usize, usize, usize, usize); 7] =
            [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)];
        let mut off = 0;
        for (x0, y0, dx, dy) in PASSES {
            let pw = (w + dx - 1 - x0) / dx;
            let ph = (ht + dy - 1 - y0) / dy;
            if x0 >= w || y0 >= ht || pw == 0 || ph == 0 {
                continue;
            }
            let st = h.stride(pw);
            let len = ph * (st + 1);
            let rows = unfilter(raw.get(off..off + len).ok_or(Error::Corrupt("aralanmış veri eksik"))?, st, ph, h.bpp())?;
            off += len;
            for py in 0..ph {
                put(&rows[py * st..(py + 1) * st], y0 + py * dy, &mut (0..pw).map(|i| x0 + i * dx))?;
            }
        }
    }
    Ok(Image { width: w, height: ht, pixels: px })
}

/// Resmi PNG olarak kodlar (RGBA 8 bit, süzgeç: Paeth ya da yok; ekran görüntüsü için)
pub fn encode(img: &Image) -> Vec<u8> {
    let opaque = img.pixels.iter().all(|p| p >> 24 == 0xff);
    let c = if opaque { 3 } else { 4 };
    let st = img.width * c;
    let mut raw = Vec::with_capacity((st + 1) * img.height);
    let mut prev = alloc::vec![0u8; st];
    let mut cur = alloc::vec![0u8; st];
    for y in 0..img.height {
        for (x, &p) in img.pixels[y * img.width..(y + 1) * img.width].iter().enumerate() {
            let px = [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8];
            cur[x * c..x * c + c].copy_from_slice(&px[..c]);
        }
        raw.push(4);
        for x in 0..st {
            let a = if x >= c { cur[x - c] } else { 0 };
            let cc = if x >= c { prev[x - c] } else { 0 };
            raw.push(cur[x].wrapping_sub(paeth(a, prev[x], cc)));
        }
        core::mem::swap(&mut prev, &mut cur);
    }
    let mut out = SIGNATURE.to_vec();
    let mut chunk = |ty: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(ty);
        out.extend_from_slice(body);
        let crc = deflate::crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(img.width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(img.height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, if opaque { 2 } else { 6 }, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &deflate::zlib_compress(&raw, 6));
    chunk(b"IEND", &[]);
    out
}
