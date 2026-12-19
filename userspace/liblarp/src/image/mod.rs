//! Resim çözücüler: BMP, PNG ve JPEG (temel, Huffman). Yalnızca `core`/`alloc`
//! ve `crate::deflate` kullanır; ana makine testleri dosya yoluyla derler.
//! Çıktı her zaman 0xAARRGGBB biçiminde 32 bit piksellerdir.

pub mod bmp;
pub mod jpeg;
pub mod png;

use alloc::vec::Vec;

/// Çözülmüş resim: satır satır, soldan sağa 0xAARRGGBB pikseller
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

/// Kabul edilen en büyük piksel sayısı (32 megapiksel: çıktı 128 MiB)
pub const MAX_PIXELS: usize = 32 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Tanınmayan biçim
    Format,
    /// Dosya bozuk ya da eksik
    Corrupt(&'static str),
    /// Desteklenmeyen özellik (ör. aşamalı JPEG)
    Unsupported(&'static str),
    /// Resim çok büyük
    TooLarge,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Format => write!(f, "tanınmayan resim biçimi"),
            Error::Corrupt(m) => write!(f, "bozuk resim: {m}"),
            Error::Unsupported(m) => write!(f, "desteklenmiyor: {m}"),
            Error::TooLarge => write!(f, "resim çok büyük"),
        }
    }
}

pub(crate) fn check_size(w: usize, h: usize) -> Result<(), Error> {
    if w == 0 || h == 0 {
        return Err(Error::Corrupt("boyut sıfır"));
    }
    if w.checked_mul(h).is_none_or(|n| n > MAX_PIXELS) {
        return Err(Error::TooLarge);
    }
    Ok(())
}

pub(crate) fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

/// Biçimi baştaki sihirli baytlardan tanır ve çözer.
pub fn decode(data: &[u8]) -> Result<Image, Error> {
    if data.starts_with(&png::SIGNATURE) {
        png::decode(data)
    } else if data.starts_with(&[0xff, 0xd8]) {
        jpeg::decode(data)
    } else if data.starts_with(b"BM") {
        bmp::decode(data)
    } else {
        Err(Error::Format)
    }
}

/// Dosya uzantısı resim mi (görüntüleyici ve dosya yöneticisi için)
pub fn is_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".bmp"].iter().any(|e| lower.ends_with(e))
}

impl Image {
    /// En yakın komşu yerine alan ortalamalı küçültme / çift doğrusal büyütme:
    /// `w`×`h` boyutunda yeni resim.
    pub fn scaled(&self, w: usize, h: usize) -> Image {
        let mut out = alloc::vec![0u32; w * h];
        if w == 0 || h == 0 {
            return Image { width: w, height: h, pixels: out };
        }
        let sx = (self.width as u64) << 16;
        let sy = (self.height as u64) << 16;
        if w <= self.width && h <= self.height {
            // Alan ortalaması: her hedef piksel kaynaktaki dikdörtgenin ortalaması
            for y in 0..h {
                let y0 = y * self.height / h;
                let y1 = ((y + 1) * self.height / h).max(y0 + 1);
                for x in 0..w {
                    let x0 = x * self.width / w;
                    let x1 = ((x + 1) * self.width / w).max(x0 + 1);
                    let mut acc = [0u64; 4];
                    for yy in y0..y1 {
                        for &p in &self.pixels[yy * self.width + x0..yy * self.width + x1] {
                            for (i, a) in acc.iter_mut().enumerate() {
                                *a += (p >> (24 - 8 * i) & 0xff) as u64;
                            }
                        }
                    }
                    let n = ((y1 - y0) * (x1 - x0)) as u64;
                    out[y * w + x] = acc.iter().fold(0u32, |v, a| v << 8 | (a / n) as u32);
                }
            }
        } else {
            // Çift doğrusal
            for y in 0..h {
                let fy = ((y as u64 * sy) / h as u64).saturating_sub(0) as usize;
                let y0 = (fy >> 16).min(self.height - 1);
                let y1 = (y0 + 1).min(self.height - 1);
                let ty = (fy & 0xffff) as u64;
                for x in 0..w {
                    let fx = ((x as u64 * sx) / w as u64) as usize;
                    let x0 = (fx >> 16).min(self.width - 1);
                    let x1 = (x0 + 1).min(self.width - 1);
                    let tx = (fx & 0xffff) as u64;
                    let p = |xx: usize, yy: usize| self.pixels[yy * self.width + xx];
                    let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
                    let mut v = 0u32;
                    for sh in [24, 16, 8, 0] {
                        let ch = |q: u32| (q >> sh & 0xff) as u64;
                        let top = ch(a) * (65536 - tx) + ch(b) * tx;
                        let bot = ch(c) * (65536 - tx) + ch(d) * tx;
                        let val = (top * (65536 - ty) + bot * ty) >> 32;
                        v |= (val as u32 & 0xff) << sh;
                    }
                    out[y * w + x] = v;
                }
            }
        }
        Image { width: w, height: h, pixels: out }
    }

    /// Oranı koruyarak `max_w`×`max_h` kutusuna sığan boyut (büyütmeden)
    pub fn fit(&self, max_w: usize, max_h: usize) -> (usize, usize) {
        if self.width <= max_w && self.height <= max_h {
            return (self.width, self.height);
        }
        let by_w = (max_w, (self.height * max_w / self.width).max(1));
        if by_w.1 <= max_h { by_w } else { ((self.width * max_h / self.height).max(1), max_h) }
    }

    /// Oranı koruyarak `w`×`h`'yi tamamen kaplar, taşan kısmı ortadan kırpar
    pub fn cover(&self, w: usize, h: usize) -> Image {
        let (sw, sh) = if self.width * h >= self.height * w {
            ((self.width * h).div_ceil(self.height), h)
        } else {
            (w, (self.height * w).div_ceil(self.width))
        };
        let big = self.scaled(sw.max(w), sh.max(h));
        let ox = (big.width - w) / 2;
        let oy = (big.height - h) / 2;
        let mut out = alloc::vec![0u32; w * h];
        for y in 0..h {
            out[y * w..(y + 1) * w].copy_from_slice(&big.pixels[(y + oy) * big.width + ox..(y + oy) * big.width + ox + w]);
        }
        Image { width: w, height: h, pixels: out }
    }
}
