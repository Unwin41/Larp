//! BMP: BITMAPINFOHEADER ve üstü; 1/4/8 bit paletli, 16/24/32 bit,
//! sıkıştırmasız ya da BITFIELDS; aşağıdan yukarı ya da yukarıdan aşağı.

use alloc::vec::Vec;

use super::{Error, Image, argb, check_size};

fn u16le(d: &[u8], i: usize) -> Result<u32, Error> {
    d.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32).ok_or(Error::Corrupt("kısa başlık"))
}

fn u32le(d: &[u8], i: usize) -> Result<u32, Error> {
    d.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or(Error::Corrupt("kısa başlık"))
}

/// Maskeyle seçilen bileşeni 8 bite ölçekler
fn channel(v: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let x = ((v & mask) >> shift) as u64;
    (x * 255 / ((1u64 << bits.min(32)) - 1)) as u8
}

pub fn decode(d: &[u8]) -> Result<Image, Error> {
    if !d.starts_with(b"BM") {
        return Err(Error::Format);
    }
    let off = u32le(d, 10)? as usize;
    let hsize = u32le(d, 14)? as usize;
    if hsize < 40 {
        return Err(Error::Unsupported("eski BMP başlığı"));
    }
    let w = u32le(d, 18)? as i32;
    let h = u32le(d, 22)? as i32;
    let bpp = u16le(d, 28)?;
    let comp = u32le(d, 30)?;
    if w <= 0 || h == 0 || h == i32::MIN {
        return Err(Error::Corrupt("geçersiz boyut"));
    }
    let (width, height) = (w as usize, h.unsigned_abs() as usize);
    check_size(width, height)?;
    let top_down = h < 0;
    let (mut rm, mut gm, mut bm, mut am) = match bpp {
        16 => (0x7c00, 0x03e0, 0x001f, 0),
        32 => (0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0),
        _ => (0, 0, 0, 0),
    };
    match comp {
        0 => {}
        3 | 6 => {
            // BITFIELDS: maskeler başlıktan sonra (40 baytlık başlıkta) ya da V4/V5 başlığın içinde
            rm = u32le(d, 54)?;
            gm = u32le(d, 58)?;
            bm = u32le(d, 62)?;
            if hsize >= 56 || comp == 6 {
                am = u32le(d, 66)?;
            }
        }
        _ => return Err(Error::Unsupported("sıkıştırılmış BMP (RLE)")),
    }
    let palette: Vec<u32> = if bpp <= 8 {
        let n = match u32le(d, 46)? {
            0 => 1usize << bpp,
            n => (n as usize).min(256),
        };
        let start = 14 + hsize;
        (0..n)
            .map(|i| {
                let p = d.get(start + 4 * i..start + 4 * i + 3).ok_or(Error::Corrupt("palet eksik"))?;
                Ok(argb(255, p[2], p[1], p[0]))
            })
            .collect::<Result<_, Error>>()?
    } else {
        Vec::new()
    };
    let stride = (width * bpp as usize).div_ceil(32) * 4;
    let mut px = alloc::vec![0u32; width * height];
    let mut any_alpha = false;
    for row in 0..height {
        let src_row = if top_down { row } else { height - 1 - row };
        let line = d.get(off + src_row * stride..off + src_row * stride + stride).ok_or(Error::Corrupt("piksel verisi eksik"))?;
        let out = &mut px[row * width..(row + 1) * width];
        for (x, o) in out.iter_mut().enumerate() {
            *o = match bpp {
                1 | 4 | 8 => {
                    let bit = x * bpp as usize;
                    let byte = line[bit / 8];
                    let idx = (byte >> (8 - bpp as usize - bit % 8)) & ((1u16 << bpp) - 1) as u8;
                    *palette.get(idx as usize).ok_or(Error::Corrupt("palet dışı renk"))?
                }
                24 => argb(255, line[3 * x + 2], line[3 * x + 1], line[3 * x]),
                16 | 32 => {
                    let v = if bpp == 16 {
                        u16::from_le_bytes([line[2 * x], line[2 * x + 1]]) as u32
                    } else {
                        u32::from_le_bytes([line[4 * x], line[4 * x + 1], line[4 * x + 2], line[4 * x + 3]])
                    };
                    let a = if am != 0 { channel(v, am) } else { 255 };
                    if a != 255 {
                        any_alpha = true;
                    }
                    argb(a, channel(v, rm), channel(v, gm), channel(v, bm))
                }
                _ => return Err(Error::Unsupported("bu bit derinliği")),
            };
        }
    }
    // Alfa kanalı hep sıfırsa (çoğu 32 bit BMP) opak say
    if am != 0 && any_alpha && px.iter().all(|p| p >> 24 == 0) {
        for p in px.iter_mut() {
            *p |= 0xff00_0000;
        }
    }
    Ok(Image { width, height, pixels: px })
}
