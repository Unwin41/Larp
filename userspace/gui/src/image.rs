//! Resim çözücüler ve kodlayıcı: BMP, PNG, JPEG (temel), PPM/PGM okuma;
//! PNG yazma; ölçekleme ve tuvale çizme.
//!
//! Pikseller 0xAARRGGBB biçimindedir (AA = 255 tam opak).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::gfx::{Canvas, Rect, mix};

pub struct Image {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

pub type Result<T> = core::result::Result<T, &'static str>;

impl Image {
    pub fn new(w: i32, h: i32, fill: u32) -> Image {
        Image { w, h, px: vec![fill; (w.max(0) * h.max(0)) as usize] }
    }

    /// Tuvalin bir bölgesinden (opak) resim
    pub fn from_canvas(c: &Canvas, r: Rect) -> Image {
        let r = r.intersect(&c.bounds());
        let mut img = Image::new(r.w, r.h, 0);
        for y in 0..r.h {
            for x in 0..r.w {
                img.px[(y * r.w + x) as usize] = 0xFF00_0000 | c.px[((r.y + y) * c.w + r.x + x) as usize];
            }
        }
        img
    }

    /// Alfa kanalı var mı
    pub fn has_alpha(&self) -> bool {
        self.px.iter().any(|p| p >> 24 != 0xFF)
    }

    /// `w`×`h` boyutuna ölçekler (küçültmede alan ortalaması, büyütmede
    /// çift doğrusal ara değer).
    pub fn scaled(&self, w: i32, h: i32) -> Image {
        let (w, h) = (w.max(1), h.max(1));
        if w == self.w && h == self.h {
            return Image { w, h, px: self.px.clone() };
        }
        if w <= self.w && h <= self.h {
            return self.box_down(w, h);
        }
        let mut out = Image::new(w, h, 0);
        let sx = (self.w as f32) / w as f32;
        let sy = (self.h as f32) / h as f32;
        for y in 0..h {
            let fy = ((y as f32 + 0.5) * sy - 0.5).max(0.0);
            let y0 = (fy as i32).min(self.h - 1);
            let y1 = (y0 + 1).min(self.h - 1);
            let ty = ((fy - y0 as f32) * 256.0) as u32;
            for x in 0..w {
                let fx = ((x as f32 + 0.5) * sx - 0.5).max(0.0);
                let x0 = (fx as i32).min(self.w - 1);
                let x1 = (x0 + 1).min(self.w - 1);
                let tx = ((fx - x0 as f32) * 256.0) as u32;
                let p = |xx: i32, yy: i32| self.px[(yy * self.w + xx) as usize];
                let top = lerp4(p(x0, y0), p(x1, y0), tx);
                let bot = lerp4(p(x0, y1), p(x1, y1), tx);
                out.px[(y * w + x) as usize] = lerp4(top, bot, ty);
            }
        }
        out
    }

    fn box_down(&self, w: i32, h: i32) -> Image {
        let mut out = Image::new(w, h, 0);
        for y in 0..h {
            let y0 = (y as i64 * self.h as i64 / h as i64) as i32;
            let y1 = (((y + 1) as i64 * self.h as i64 / h as i64) as i32).max(y0 + 1);
            for x in 0..w {
                let x0 = (x as i64 * self.w as i64 / w as i64) as i32;
                let x1 = (((x + 1) as i64 * self.w as i64 / w as i64) as i32).max(x0 + 1);
                let (mut a, mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
                for yy in y0..y1 {
                    let row = (yy * self.w) as usize;
                    for xx in x0..x1 {
                        let p = self.px[row + xx as usize];
                        let pa = p >> 24;
                        a += pa;
                        // alfa ağırlıklı renk (kenarlarda koyu hale önlenir)
                        r += ((p >> 16) & 0xFF) * pa;
                        g += ((p >> 8) & 0xFF) * pa;
                        b += (p & 0xFF) * pa;
                        n += 1;
                    }
                }
                let px = if a == 0 {
                    0
                } else {
                    ((a / n) << 24) | ((r / a) << 16) | ((g / a) << 8) | (b / a)
                };
                out.px[(y * w + x) as usize] = px;
            }
        }
        out
    }

    /// En-boy oranını koruyarak `max_w`×`max_h` içine sığan boyut
    pub fn fit(&self, max_w: i32, max_h: i32) -> (i32, i32) {
        if self.w <= 0 || self.h <= 0 {
            return (0, 0);
        }
        let s = (max_w as f32 / self.w as f32).min(max_h as f32 / self.h as f32);
        (((self.w as f32 * s) as i32).max(1), ((self.h as f32 * s) as i32).max(1))
    }

    /// Alanı tamamen kaplayacak şekilde ölçekler ve ortadan kırpar (duvar kâğıdı)
    pub fn cover(&self, w: i32, h: i32) -> Image {
        let s = (w as f32 / self.w as f32).max(h as f32 / self.h as f32);
        let (sw, sh) = (((self.w as f32 * s) as i32).max(w), ((self.h as f32 * s) as i32).max(h));
        let big = self.scaled(sw, sh);
        let (ox, oy) = ((sw - w) / 2, (sh - h) / 2);
        let mut out = Image::new(w, h, 0);
        for y in 0..h {
            let s0 = ((y + oy) * sw + ox) as usize;
            out.px[(y * w) as usize..((y + 1) * w) as usize].copy_from_slice(&big.px[s0..s0 + w as usize]);
        }
        out
    }
}

fn lerp4(a: u32, b: u32, t: u32) -> u32 {
    let mut out = 0;
    for sh in [0, 8, 16, 24] {
        let ca = (a >> sh) & 0xFF;
        let cb = (b >> sh) & 0xFF;
        let v = (ca * (256 - t) + cb * t) >> 8;
        out |= v << sh;
    }
    out
}

impl Canvas {
    /// Resmi (x, y) konumuna alfa karıştırmayla çizer.
    pub fn image(&mut self, img: &Image, x: i32, y: i32) {
        let r = Rect::new(x, y, img.w, img.h).intersect(&self.clip);
        if r.is_empty() {
            return;
        }
        for py in r.y..r.bottom() {
            let si = ((py - y) * img.w) as usize;
            let di = (py * self.w) as usize;
            for px in r.x..r.right() {
                let p = img.px[si + (px - x) as usize];
                let a = p >> 24;
                if a == 0 {
                    continue;
                }
                let d = &mut self.px[di + px as usize];
                *d = if a == 255 { p & 0xFFFFFF } else { mix(*d, p & 0xFFFFFF, a) };
            }
        }
    }
}

/// Dosya türünü içeriğinden tanır ve çözer.
pub fn decode(data: &[u8]) -> Result<Image> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(data)
    } else if data.starts_with(&[0xFF, 0xD8]) {
        jpeg(data)
    } else if data.starts_with(b"BM") {
        bmp(data)
    } else if data.starts_with(b"P6") || data.starts_with(b"P5") {
        ppm(data)
    } else {
        Err("tanınmayan resim biçimi")
    }
}

pub fn load(path: &str) -> core::result::Result<Image, String> {
    let data = larp::fs::read(path).map_err(|e| alloc::format!("{e}"))?;
    decode(&data).map_err(String::from)
}

/// Çok büyük resimleri reddet (bellek)
const MAX_PIXELS: u64 = 40_000_000;

fn check_size(w: u64, h: u64) -> Result<()> {
    if w == 0 || h == 0 {
        return Err("resim boyutu sıfır");
    }
    if w * h > MAX_PIXELS || w > 32768 || h > 32768 {
        return Err("resim çok büyük");
    }
    Ok(())
}

// ─────────────────────────────── BMP ───────────────────────────────

fn le16(d: &[u8], o: usize) -> u32 {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32).unwrap_or(0)
}

fn le32(d: &[u8], o: usize) -> u32 {
    d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0)
}

pub fn bmp(d: &[u8]) -> Result<Image> {
    if d.len() < 26 {
        return Err("BMP kısa");
    }
    let off = le32(d, 10) as usize;
    let hsz = le32(d, 14) as usize;
    let (w, h, bpp, comp, ncolors);
    if hsz == 12 {
        w = le16(d, 18) as i32;
        h = le16(d, 20) as i16 as i32;
        bpp = le16(d, 24);
        comp = 0;
        ncolors = 0;
    } else {
        w = le32(d, 18) as i32;
        h = le32(d, 22) as i32;
        bpp = le16(d, 28);
        comp = le32(d, 30);
        ncolors = le32(d, 46);
    }
    let top_down = h < 0;
    let h = h.unsigned_abs() as i32;
    if w <= 0 {
        return Err("BMP genişliği geçersiz");
    }
    check_size(w as u64, h as u64)?;
    if comp != 0 && comp != 3 && comp != 6 {
        return Err("sıkıştırılmış BMP desteklenmiyor");
    }
    // Bit alanları
    let (mut rm, mut gm, mut bm, mut am) = match bpp {
        16 => (0x7C00u32, 0x03E0u32, 0x001Fu32, 0u32),
        _ => (0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0),
    };
    if comp == 3 || comp == 6 {
        let mo = if hsz >= 52 { 14 + 40 } else { 14 + hsz };
        rm = le32(d, mo);
        gm = le32(d, mo + 4);
        bm = le32(d, mo + 8);
        if hsz >= 56 || comp == 6 {
            am = le32(d, mo + 12);
        }
    } else if bpp == 32 && hsz >= 56 {
        am = le32(d, 14 + 52);
    }
    // Palet
    let pal_entry = if hsz == 12 { 3 } else { 4 };
    let npal = if bpp <= 8 { if ncolors == 0 { 1usize << bpp } else { ncolors as usize } } else { 0 };
    let mut pal = vec![0xFF00_0000u32; npal.min(256)];
    for (i, p) in pal.iter_mut().enumerate() {
        let o = 14 + hsz + i * pal_entry;
        if o + 3 > d.len() {
            break;
        }
        *p = 0xFF00_0000 | (d[o + 2] as u32) << 16 | (d[o + 1] as u32) << 8 | d[o] as u32;
    }
    let stride = ((w as usize * bpp as usize).div_ceil(32)) * 4;
    if off + stride * h as usize > d.len() {
        return Err("BMP verisi eksik");
    }
    let field = |v: u32, m: u32| -> u32 {
        if m == 0 {
            return 255;
        }
        let shift = m.trailing_zeros();
        let bits = (m >> shift).count_ones();
        let x = (v & m) >> shift;
        if bits >= 8 { x >> (bits - 8) } else { (x * 255) / ((1 << bits) - 1) }
    };
    let mut img = Image::new(w, h, 0);
    for row in 0..h as usize {
        let src = &d[off + row * stride..off + (row + 1) * stride];
        let y = if top_down { row } else { h as usize - 1 - row };
        let out = &mut img.px[y * w as usize..(y + 1) * w as usize];
        for (x, o) in out.iter_mut().enumerate() {
            *o = match bpp {
                1 | 2 | 4 | 8 => {
                    let bit = x * bpp as usize;
                    let byte = src[bit / 8];
                    let idx = (byte >> (8 - bpp as usize - bit % 8)) & ((1u16 << bpp) - 1) as u8;
                    *pal.get(idx as usize).unwrap_or(&0xFF00_0000)
                }
                16 => {
                    let v = le16(src, x * 2);
                    (field(v, am) << 24) | (field(v, rm) << 16) | (field(v, gm) << 8) | field(v, bm)
                }
                24 => 0xFF00_0000 | (src[x * 3 + 2] as u32) << 16 | (src[x * 3 + 1] as u32) << 8 | src[x * 3] as u32,
                32 => {
                    let v = le32(src, x * 4);
                    (field(v, am) << 24) | (field(v, rm) << 16) | (field(v, gm) << 8) | field(v, bm)
                }
                _ => return Err("desteklenmeyen BMP bit derinliği"),
            };
        }
    }
    // Alfa maskesi olan ama hep 0 alfa taşıyan 32 bitlik dosyalar opak sayılır
    if bpp == 32 && img.px.iter().all(|p| p >> 24 == 0) {
        for p in img.px.iter_mut() {
            *p |= 0xFF00_0000;
        }
    }
    Ok(img)
}

// ─────────────────────────────── PPM ───────────────────────────────

pub fn ppm(d: &[u8]) -> Result<Image> {
    let gray = d.starts_with(b"P5");
    let mut i = 2;
    let mut nums = [0u32; 3];
    for n in nums.iter_mut() {
        loop {
            while i < d.len() && d[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < d.len() && d[i] == b'#' {
                while i < d.len() && d[i] != b'\n' {
                    i += 1;
                }
            } else {
                break;
            }
        }
        let s = i;
        while i < d.len() && d[i].is_ascii_digit() {
            i += 1;
        }
        *n = core::str::from_utf8(&d[s..i]).ok().and_then(|t| t.parse().ok()).ok_or("PPM başlığı bozuk")?;
    }
    i += 1;
    let (w, h, max) = (nums[0], nums[1], nums[2]);
    check_size(w as u64, h as u64)?;
    if max == 0 || max > 255 {
        return Err("16 bitlik PPM desteklenmiyor");
    }
    let ch = if gray { 1 } else { 3 };
    let need = (w * h) as usize * ch;
    if d.len() < i + need {
        return Err("PPM verisi eksik");
    }
    let sc = |v: u8| (v as u32 * 255 / max) & 0xFF;
    let mut img = Image::new(w as i32, h as i32, 0);
    for (k, p) in img.px.iter_mut().enumerate() {
        let o = i + k * ch;
        *p = if gray {
            let g = sc(d[o]);
            0xFF00_0000 | g << 16 | g << 8 | g
        } else {
            0xFF00_0000 | sc(d[o]) << 16 | sc(d[o + 1]) << 8 | sc(d[o + 2])
        };
    }
    Ok(img)
}

// ─────────────────────────────── PNG ───────────────────────────────

fn be32(d: &[u8], o: usize) -> u32 {
    d.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0)
}

pub fn png(d: &[u8]) -> Result<Image> {
    let mut p = 8;
    let (mut w, mut h, mut depth, mut ctype, mut interlace) = (0u32, 0u32, 0u8, 0u8, 0u8);
    let mut pal: Vec<u32> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();
    let mut seen_ihdr = false;
    while p + 8 <= d.len() {
        let len = be32(d, p) as usize;
        let ty = &d[p + 4..p + 8];
        let body = d.get(p + 8..p + 8 + len).ok_or("PNG parçası eksik")?;
        match ty {
            b"IHDR" => {
                if len < 13 {
                    return Err("PNG başlığı bozuk");
                }
                w = be32(body, 0);
                h = be32(body, 4);
                depth = body[8];
                ctype = body[9];
                interlace = body[12];
                seen_ihdr = true;
            }
            b"PLTE" => {
                pal = body.chunks_exact(3).map(|c| 0xFF00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect();
            }
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        p += 12 + len;
    }
    if !seen_ihdr {
        return Err("PNG başlığı yok");
    }
    check_size(w as u64, h as u64)?;
    let channels = match ctype {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err("geçersiz PNG renk türü"),
    };
    if !matches!(depth, 1 | 2 | 4 | 8 | 16) || (ctype == 3 && depth == 16) || (matches!(ctype, 2 | 4 | 6) && depth < 8) {
        return Err("geçersiz PNG bit derinliği");
    }
    for (i, a) in trns.iter().enumerate() {
        if ctype == 3 && i < pal.len() {
            pal[i] = (pal[i] & 0xFFFFFF) | (*a as u32) << 24;
        }
    }
    let raw = larp::deflate::zlib_decompress(&idat).map_err(|_| "PNG verisi açılamadı")?;
    let bits_pp = depth as usize * channels;
    let bpp = bits_pp.div_ceil(8).max(1);
    let mut img = Image::new(w as i32, h as i32, 0);
    // Saydam renk (tür 0 ve 2)
    let key: Option<[u16; 3]> = match ctype {
        0 if trns.len() >= 2 => Some([u16::from_be_bytes([trns[0], trns[1]]), 0, 0]),
        2 if trns.len() >= 6 => Some([
            u16::from_be_bytes([trns[0], trns[1]]),
            u16::from_be_bytes([trns[2], trns[3]]),
            u16::from_be_bytes([trns[4], trns[5]]),
        ]),
        _ => None,
    };
    let passes: &[(usize, usize, usize, usize)] = if interlace == 1 {
        &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    } else {
        &[(0, 0, 1, 1)]
    };
    let mut pos = 0usize;
    for &(x0, y0, dx, dy) in passes {
        let (w, h) = (w as usize, h as usize);
        if x0 >= w || y0 >= h {
            continue;
        }
        let pw = (w - x0).div_ceil(dx);
        let ph = (h - y0).div_ceil(dy);
        let stride = (pw * bits_pp).div_ceil(8);
        let mut prev = vec![0u8; stride];
        let mut cur = vec![0u8; stride];
        for row in 0..ph {
            let ft = *raw.get(pos).ok_or("PNG verisi eksik")?;
            let src = raw.get(pos + 1..pos + 1 + stride).ok_or("PNG verisi eksik")?;
            pos += 1 + stride;
            cur.copy_from_slice(src);
            unfilter(ft, &mut cur, &prev, bpp)?;
            let y = y0 + row * dy;
            for i in 0..pw {
                let x = x0 + i * dx;
                img.px[y * w + x] = png_pixel(&cur, i, ctype, depth, &pal, key);
            }
            core::mem::swap(&mut prev, &mut cur);
        }
    }
    Ok(img)
}

fn unfilter(ft: u8, cur: &mut [u8], prev: &[u8], bpp: usize) -> Result<()> {
    let n = cur.len();
    match ft {
        0 => {}
        1 => {
            for i in bpp..n {
                cur[i] = cur[i].wrapping_add(cur[i - bpp]);
            }
        }
        2 => {
            for i in 0..n {
                cur[i] = cur[i].wrapping_add(prev[i]);
            }
        }
        3 => {
            for i in 0..n {
                let a = if i >= bpp { cur[i - bpp] as u16 } else { 0 };
                cur[i] = cur[i].wrapping_add(((a + prev[i] as u16) / 2) as u8);
            }
        }
        4 => {
            for i in 0..n {
                let a = if i >= bpp { cur[i - bpp] as i16 } else { 0 };
                let b = prev[i] as i16;
                let c = if i >= bpp { prev[i - bpp] as i16 } else { 0 };
                let p = a + b - c;
                let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                let pr = if pa <= pb && pa <= pc {
                    a
                } else if pb <= pc {
                    b
                } else {
                    c
                };
                cur[i] = cur[i].wrapping_add(pr as u8);
            }
        }
        _ => return Err("geçersiz PNG süzgeci"),
    }
    Ok(())
}

fn png_pixel(row: &[u8], i: usize, ctype: u8, depth: u8, pal: &[u32], key: Option<[u16; 3]>) -> u32 {
    let sample = |k: usize| -> u16 {
        // k: satırdaki örnek indeksi
        match depth {
            16 => u16::from_be_bytes([row[k * 2], row[k * 2 + 1]]),
            8 => row[k] as u16,
            d => {
                let bit = k * d as usize;
                ((row[bit / 8] >> (8 - d as usize - bit % 8)) & ((1u8 << d) - 1)) as u16
            }
        }
    };
    let to8 = |v: u16| -> u32 {
        match depth {
            16 => (v >> 8) as u32,
            8 => v as u32,
            d => (v as u32 * 255) / ((1u32 << d) - 1),
        }
    };
    match ctype {
        0 => {
            let v = sample(i);
            let g = to8(v);
            let a = if key.is_some_and(|k| k[0] == v) { 0 } else { 255 };
            a << 24 | g << 16 | g << 8 | g
        }
        2 => {
            let (r, g, b) = (sample(i * 3), sample(i * 3 + 1), sample(i * 3 + 2));
            let a = if key == Some([r, g, b]) { 0 } else { 255 };
            a << 24 | to8(r) << 16 | to8(g) << 8 | to8(b)
        }
        3 => *pal.get(sample(i) as usize).unwrap_or(&0xFF00_0000),
        4 => {
            let g = to8(sample(i * 2));
            to8(sample(i * 2 + 1)) << 24 | g << 16 | g << 8 | g
        }
        _ => to8(sample(i * 4 + 3)) << 24 | to8(sample(i * 4)) << 16 | to8(sample(i * 4 + 1)) << 8 | to8(sample(i * 4 + 2)),
    }
}

/// Resmi PNG olarak kodlar (8 bit RGB ya da alfa varsa RGBA).
pub fn encode_png(img: &Image) -> Vec<u8> {
    let alpha = img.has_alpha();
    let ch = if alpha { 4 } else { 3 };
    let (w, h) = (img.w as usize, img.h as usize);
    let stride = w * ch;
    let mut raw = Vec::with_capacity((stride + 1) * h);
    let mut prev = vec![0u8; stride];
    let mut cur = vec![0u8; stride];
    let mut cand = vec![0u8; stride];
    for y in 0..h {
        for x in 0..w {
            let p = img.px[y * w + x];
            let o = x * ch;
            cur[o] = (p >> 16) as u8;
            cur[o + 1] = (p >> 8) as u8;
            cur[o + 2] = p as u8;
            if alpha {
                cur[o + 3] = (p >> 24) as u8;
            }
        }
        // Süzgeç seçimi: mutlak toplamı en küçük olan (None, Sub, Up, Paeth)
        let mut best = (u64::MAX, 0u8);
        let mut best_row = vec![0u8; stride];
        for ft in [0u8, 1, 2, 4] {
            for i in 0..stride {
                let a = if i >= ch { cur[i - ch] } else { 0 };
                let b = prev[i];
                let c = if i >= ch { prev[i - ch] } else { 0 };
                let pred = match ft {
                    0 => 0,
                    1 => a,
                    2 => b,
                    _ => {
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
                };
                cand[i] = cur[i].wrapping_sub(pred);
            }
            let score: u64 = cand.iter().map(|&v| (v as i8).unsigned_abs() as u64).sum();
            if score < best.0 {
                best = (score, ft);
                best_row.copy_from_slice(&cand);
            }
        }
        raw.push(best.1);
        raw.extend_from_slice(&best_row);
        core::mem::swap(&mut prev, &mut cur);
    }
    let z = larp::deflate::zlib_compress(&raw, 6);
    let mut out = Vec::with_capacity(z.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, if alpha { 6 } else { 2 }, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(ty);
    out.extend_from_slice(body);
    let crc = larp::disk::crc32_update(larp::disk::crc32(ty), body);
    out.extend_from_slice(&crc.to_be_bytes());
}

// ─────────────────────────────── JPEG ───────────────────────────────

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47,
    55, 62, 63,
];

#[derive(Clone)]
struct Huff {
    /// (uzunluk, kod) → sembol aramak için: her uzunluk için en büyük kod
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    vals: Vec<u8>,
    /// 9 bitlik hızlı tablo: (uzunluk << 8) | sembol, 0 = yok
    fast: Vec<u16>,
}

impl Huff {
    fn new(counts: &[u8; 16], vals: &[u8]) -> Huff {
        let mut h = Huff { maxcode: [-1; 18], valptr: [0; 17], mincode: [0; 17], vals: vals.to_vec(), fast: vec![0; 512] };
        let mut code = 0i32;
        let mut k = 0i32;
        for l in 1..=16usize {
            let n = counts[l - 1] as i32;
            if n > 0 {
                h.valptr[l] = k;
                h.mincode[l] = code;
                code += n;
                k += n;
                h.maxcode[l] = code - 1;
                // hızlı tablo
                if l <= 9 {
                    for c in h.mincode[l]..=h.maxcode[l] {
                        let sym = h.vals.get((h.valptr[l] + c - h.mincode[l]) as usize).copied().unwrap_or(0);
                        let base = (c as usize) << (9 - l);
                        for j in 0..(1usize << (9 - l)) {
                            if base + j < 512 {
                                h.fast[base + j] = ((l as u16) << 8) | sym as u16;
                            }
                        }
                    }
                }
            }
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        h
    }
}

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
    acc: u32,
    n: u32,
    /// Bir işaretçiye (marker) ulaşıldı
    marker: bool,
}

impl<'a> Bits<'a> {
    fn fill(&mut self) {
        while self.n <= 24 {
            let mut b = 0u32;
            if !self.marker && self.p < self.d.len() {
                let v = self.d[self.p];
                if v == 0xFF {
                    let nx = self.d.get(self.p + 1).copied().unwrap_or(0);
                    if nx == 0 {
                        self.p += 2;
                        b = 0xFF;
                    } else {
                        self.marker = true;
                    }
                } else {
                    self.p += 1;
                    b = v as u32;
                }
            }
            self.acc |= b << (24 - self.n);
            self.n += 8;
        }
    }

    fn get(&mut self, k: u32) -> u32 {
        if k == 0 {
            return 0;
        }
        self.fill();
        let v = self.acc >> (32 - k);
        self.acc <<= k;
        self.n -= k;
        v
    }

    fn decode(&mut self, h: &Huff) -> Result<u8> {
        self.fill();
        let f = h.fast[(self.acc >> 23) as usize];
        if f != 0 {
            let l = (f >> 8) as u32;
            self.acc <<= l;
            self.n -= l;
            return Ok(f as u8);
        }
        let mut code = 0i32;
        for l in 1..=16usize {
            code = (code << 1) | self.get(1) as i32;
            if code <= h.maxcode[l] {
                let i = (h.valptr[l] + code - h.mincode[l]) as usize;
                return h.vals.get(i).copied().ok_or("JPEG Huffman tablosu bozuk");
            }
        }
        Err("JPEG Huffman kodu bozuk")
    }

    fn receive_extend(&mut self, s: u32) -> i32 {
        if s == 0 {
            return 0;
        }
        let v = self.get(s) as i32;
        if v < (1 << (s - 1)) { v - (1 << s) + 1 } else { v }
    }

    /// Yeniden başlatma işaretçisinden sonra hizala
    fn restart(&mut self) {
        self.acc = 0;
        self.n = 0;
        self.marker = false;
        // RSTn işaretçisini atla
        while self.p + 1 < self.d.len() {
            if self.d[self.p] == 0xFF && (0xD0..=0xD7).contains(&self.d[self.p + 1]) {
                self.p += 2;
                return;
            }
            self.p += 1;
        }
    }
}

struct Comp {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    td: usize,
    ta: usize,
    /// Bileşen düzlemi (MCU'ya göre doldurulmuş)
    plane: Vec<u8>,
    pw: usize,
    pred: i32,
}

pub fn jpeg(d: &[u8]) -> Result<Image> {
    let mut qt = [[0u16; 64]; 4];
    let mut dc: [Option<Huff>; 4] = [None, None, None, None];
    let mut ac: [Option<Huff>; 4] = [None, None, None, None];
    let mut comps: Vec<Comp> = Vec::new();
    let (mut w, mut h) = (0usize, 0usize);
    let mut restart = 0usize;
    let mut adobe_rgb = false;
    let mut p = 2;
    let idct = IdctTable::new();
    loop {
        // Bir sonraki işaretçi
        while p < d.len() && d[p] != 0xFF {
            p += 1;
        }
        while p < d.len() && d[p] == 0xFF {
            p += 1;
        }
        if p >= d.len() {
            return Err("JPEG beklenmedik biçimde bitti");
        }
        let m = d[p];
        p += 1;
        if m == 0xD8 || (0xD0..=0xD7).contains(&m) || m == 0x01 {
            continue;
        }
        if m == 0xD9 {
            return Err("JPEG'de görüntü verisi yok");
        }
        let len = ((*d.get(p).ok_or("JPEG kısa")? as usize) << 8) | *d.get(p + 1).ok_or("JPEG kısa")? as usize;
        let seg = d.get(p + 2..p + len).ok_or("JPEG kesimi eksik")?;
        match m {
            0xDB => {
                let mut i = 0;
                while i < seg.len() {
                    let pq = seg[i] >> 4;
                    let tq = (seg[i] & 3) as usize;
                    i += 1;
                    for k in 0..64 {
                        let v = if pq == 0 {
                            *seg.get(i + k).ok_or("JPEG niceleme tablosu bozuk")? as u16
                        } else {
                            u16::from_be_bytes([*seg.get(i + 2 * k).ok_or("bozuk")?, *seg.get(i + 2 * k + 1).ok_or("bozuk")?])
                        };
                        qt[tq][ZIGZAG[k]] = v;
                    }
                    i += if pq == 0 { 64 } else { 128 };
                }
            }
            0xC4 => {
                let mut i = 0;
                while i + 17 <= seg.len() {
                    let tc = seg[i] >> 4;
                    let th = (seg[i] & 3) as usize;
                    let mut counts = [0u8; 16];
                    counts.copy_from_slice(&seg[i + 1..i + 17]);
                    let n: usize = counts.iter().map(|&c| c as usize).sum();
                    let vals = seg.get(i + 17..i + 17 + n).ok_or("JPEG Huffman tablosu eksik")?;
                    let t = Huff::new(&counts, vals);
                    if tc == 0 {
                        dc[th] = Some(t);
                    } else {
                        ac[th] = Some(t);
                    }
                    i += 17 + n;
                }
            }
            0xDD => restart = ((seg[0] as usize) << 8) | seg[1] as usize,
            0xEE => {
                if seg.starts_with(b"Adobe") && seg.len() >= 12 {
                    adobe_rgb = seg[11] == 0;
                }
            }
            0xC0 | 0xC1 => {
                if seg[0] != 8 {
                    return Err("12 bitlik JPEG desteklenmiyor");
                }
                h = ((seg[1] as usize) << 8) | seg[2] as usize;
                w = ((seg[3] as usize) << 8) | seg[4] as usize;
                check_size(w as u64, h as u64)?;
                let n = seg[5] as usize;
                if n != 1 && n != 3 {
                    return Err("CMYK JPEG desteklenmiyor");
                }
                for k in 0..n {
                    let o = 6 + k * 3;
                    let c = seg.get(o..o + 3).ok_or("JPEG çerçeve başlığı eksik")?;
                    let (hh, vv) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
                    if !(1..=4).contains(&hh) || !(1..=4).contains(&vv) {
                        return Err("JPEG örnekleme oranı geçersiz");
                    }
                    comps.push(Comp { id: c[0], h: hh, v: vv, tq: (c[2] & 3) as usize, td: 0, ta: 0, plane: Vec::new(), pw: 0, pred: 0 });
                }
            }
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err("aşamalı (progressive) JPEG desteklenmiyor");
            }
            0xDA => {
                if comps.is_empty() {
                    return Err("JPEG çerçeve başlığı yok");
                }
                let ns = seg[0] as usize;
                for k in 0..ns {
                    let id = seg[1 + k * 2];
                    let t = seg[2 + k * 2];
                    if let Some(c) = comps.iter_mut().find(|c| c.id == id) {
                        c.td = (t >> 4) as usize & 3;
                        c.ta = (t & 15) as usize & 3;
                    }
                }
                if ns != comps.len() {
                    return Err("JPEG çok taramalı (desteklenmiyor)");
                }
                let data = &d[p + len..];
                return decode_scan(data, w, h, &mut comps, &qt, &dc, &ac, restart, adobe_rgb, &idct);
            }
            _ => {}
        }
        p += len;
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_scan(
    data: &[u8],
    w: usize,
    h: usize,
    comps: &mut [Comp],
    qt: &[[u16; 64]; 4],
    dc: &[Option<Huff>; 4],
    ac: &[Option<Huff>; 4],
    restart: usize,
    adobe_rgb: bool,
    idct: &IdctTable,
) -> Result<Image> {
    let hmax = comps.iter().map(|c| c.h).max().unwrap();
    let vmax = comps.iter().map(|c| c.v).max().unwrap();
    let mcux = w.div_ceil(8 * hmax);
    let mcuy = h.div_ceil(8 * vmax);
    let single = comps.len() == 1;
    for c in comps.iter_mut() {
        c.pw = mcux * c.h * 8;
        c.plane = vec![0; c.pw * mcuy * c.v * 8];
    }
    let mut bits = Bits { d: data, p: 0, acc: 0, n: 0, marker: false };
    let mut blk = [0i32; 64];
    let mut out8 = [0u8; 64];
    // Tek bileşenli taramada MCU tek bloktur (bileşenin kendi ızgarası)
    let (bx_n, by_n) = if single { (w.div_ceil(8), h.div_ceil(8)) } else { (mcux, mcuy) };
    let total = bx_n * by_n;
    for m in 0..total {
        if restart > 0 && m > 0 && m % restart == 0 {
            bits.restart();
            for c in comps.iter_mut() {
                c.pred = 0;
            }
        }
        let (mx, my) = (m % bx_n, m / bx_n);
        for c in comps.iter_mut() {
            let dct = dc[c.td].as_ref().ok_or("JPEG DC tablosu eksik")?;
            let act = ac[c.ta].as_ref().ok_or("JPEG AC tablosu eksik")?;
            let q = &qt[c.tq];
            let (nh, nv) = if single { (1, 1) } else { (c.h, c.v) };
            for by in 0..nv {
                for bx in 0..nh {
                    blk.fill(0);
                    let s = bits.decode(dct)? as u32;
                    c.pred += bits.receive_extend(s);
                    blk[0] = c.pred * q[0] as i32;
                    let mut k = 1;
                    while k < 64 {
                        let rs = bits.decode(act)?;
                        let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
                        if s == 0 {
                            if r == 15 {
                                k += 16;
                                continue;
                            }
                            break;
                        }
                        k += r;
                        if k > 63 {
                            break;
                        }
                        blk[ZIGZAG[k]] = bits.receive_extend(s) * q[ZIGZAG[k]] as i32;
                        k += 1;
                    }
                    idct.run(&blk, &mut out8);
                    let px0 = (mx * nh + bx) * 8;
                    let py0 = (my * nv + by) * 8;
                    for yy in 0..8 {
                        let row = (py0 + yy) * c.pw + px0;
                        if row + 8 <= c.plane.len() {
                            c.plane[row..row + 8].copy_from_slice(&out8[yy * 8..yy * 8 + 8]);
                        }
                    }
                }
            }
        }
    }
    // Renk dönüşümü (üst örnekleme: en yakın komşu, yatay 2x için ortalama)
    let mut img = Image::new(w as i32, h as i32, 0);
    if comps.len() == 1 {
        let c = &comps[0];
        for y in 0..h {
            for x in 0..w {
                let g = c.plane[y * c.pw + x] as u32;
                img.px[y * w + x] = 0xFF00_0000 | g << 16 | g << 8 | g;
            }
        }
        return Ok(img);
    }
    // Alt örneklenmiş bileşenler örnek merkezleri arasında çift doğrusal
    // ara değerle büyütülür (keskin renk kenarlarında basamaklanma olmaz).
    let sample = |c: &Comp, x: usize, y: usize| -> i32 {
        if c.h == hmax && c.v == vmax {
            return c.plane[y * c.pw + x] as i32;
        }
        let (fx, fy) = (hmax / c.h, vmax / c.v);
        // 1/16 hassasiyetle konum: ((x + 0.5) / f - 0.5)
        let px = ((x * 2 + 1) * 8 / fx) as i32 - 8;
        let py = ((y * 2 + 1) * 8 / fy) as i32 - 8;
        let (x0, y0) = (px.max(0) >> 4, py.max(0) >> 4);
        let (tx, ty) = (if px < 0 { 0 } else { px & 15 }, if py < 0 { 0 } else { py & 15 });
        let maxx = (w.div_ceil(fx) as i32 - 1).max(0);
        let maxy = (h.div_ceil(fy) as i32 - 1).max(0);
        let x1 = (x0 + 1).min(maxx);
        let y1 = (y0 + 1).min(maxy);
        let g = |xx: i32, yy: i32| c.plane[yy as usize * c.pw + xx as usize] as i32;
        let top = g(x0, y0) * (16 - tx) + g(x1, y0) * tx;
        let bot = g(x0, y1) * (16 - tx) + g(x1, y1) * tx;
        (top * (16 - ty) + bot * ty + 128) >> 8
    };
    for y in 0..h {
        for x in 0..w {
            let (a, b, cc) = (sample(&comps[0], x, y), sample(&comps[1], x, y), sample(&comps[2], x, y));
            let (r, g, bl) = if adobe_rgb {
                (a, b, cc)
            } else {
                let (yy, cb, cr) = (a << 16, b - 128, cc - 128);
                (
                    (yy + 91881 * cr + 32768) >> 16,
                    (yy - 22554 * cb - 46802 * cr + 32768) >> 16,
                    (yy + 116130 * cb + 32768) >> 16,
                )
            };
            img.px[y * w + x] =
                0xFF00_0000 | (r.clamp(0, 255) as u32) << 16 | (g.clamp(0, 255) as u32) << 8 | bl.clamp(0, 255) as u32;
        }
    }
    Ok(img)
}

/// Ayrılabilir kayan noktalı ters DCT
struct IdctTable {
    c: [[f32; 8]; 8],
}

impl IdctTable {
    fn new() -> IdctTable {
        let mut c = [[0f32; 8]; 8];
        for (x, row) in c.iter_mut().enumerate() {
            for (u, v) in row.iter_mut().enumerate() {
                let cu = if u == 0 { core::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                *v = cu * libm::cosf((2 * x + 1) as f32 * u as f32 * core::f32::consts::PI / 16.0) / 2.0;
            }
        }
        IdctTable { c }
    }

    fn run(&self, inp: &[i32; 64], out: &mut [u8; 64]) {
        let mut tmp = [0f32; 64];
        // Satırlar
        for y in 0..8 {
            let row = &inp[y * 8..y * 8 + 8];
            if row[1..].iter().all(|&v| v == 0) {
                let v = row[0] as f32 * self.c[0][0];
                for x in 0..8 {
                    tmp[y * 8 + x] = v;
                }
                continue;
            }
            for x in 0..8 {
                let mut s = 0.0;
                for u in 0..8 {
                    s += self.c[x][u] * row[u] as f32;
                }
                tmp[y * 8 + x] = s;
            }
        }
        // Sütunlar
        for x in 0..8 {
            for y in 0..8 {
                let mut s = 0.0;
                for v in 0..8 {
                    s += self.c[y][v] * tmp[v * 8 + x];
                }
                let p = s + 128.0;
                out[y * 8 + x] = if p <= 0.0 {
                    0
                } else if p >= 255.0 {
                    255
                } else {
                    (p + 0.5) as u8
                };
            }
        }
    }
}
