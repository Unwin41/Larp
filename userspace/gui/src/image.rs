//! Resim çözücüler ve kodlayıcı: BMP, PNG, JPEG ([`crate::jpeg`]), GIF ([`crate::gif`]), WebP ([`crate::webp`]), PPM/PGM okuma;
//! PNG yazma; ölçekleme ve tuvale çizme.
//!
//! Pikseller 0xAARRGGBB biçimindedir (AA = 255 tam opak).

use larp::dil;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::gfx::{Canvas, Rect, mix};

#[derive(Clone)]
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

    /// Ara değer hesaplamadan ölçekler (piksel sanatı)
    pub fn scaled_sharp(&self, w: i32, h: i32) -> Image {
        let mut out = Image::new(w.max(1), h.max(1), 0);
        for y in 0..out.h {
            let row = (y as i64 * self.h as i64 / out.h as i64) as i32 * self.w;
            for x in 0..out.w {
                out.px[(y * out.w + x) as usize] = self.px[(row + (x as i64 * self.w as i64 / out.w as i64) as i32) as usize];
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

/// Dosya türünün adı (içeriğinden)
pub fn kind(data: &[u8]) -> &'static str {
    match data {
        [0x89, b'P', b'N', b'G', ..] => "PNG",
        [0xFF, 0xD8, ..] => "JPEG",
        [b'B', b'M', ..] => "BMP",
        [b'P', b'5' | b'6', ..] => "PPM",
        [b'G', b'I', b'F', b'8', ..] => "GIF",
        d if crate::webp::is_webp(d) => "WebP",
        _ => "?",
    }
}

/// Hareketli resim: her kare bütün tuvaldir (süreleri ms)
pub struct Animation {
    pub frames: Vec<(Image, u32)>,
    /// Kaç kez oynar (0: durmadan)
    pub loops: u32,
    /// Bellek sınırı için karelerin kaç kez yarıya küçültüldüğü
    halved: u32,
}

/// Bir hareketli resmin karelerinin toplam piksel sınırı
const MAX_MOVIE: usize = 10 << 20;

impl Animation {
    pub fn new(loops: u32) -> Animation {
        Animation { frames: Vec::new(), loops, halved: 0 }
    }

    /// Kareyi ekler; toplam büyüdükçe bütün kareler küçültülür.
    pub fn push(&mut self, img: &Image, ms: u32) {
        let small = |i: &Image| i.scaled((i.w + 1) / 2, (i.h + 1) / 2);
        let mut img = img.clone();
        (0..self.halved).for_each(|_| img = small(&img));
        // Tarayıcılar gibi: çok kısa süre "belirtilmemiş" sayılır
        self.frames.push((img, if ms <= 10 { 100 } else { ms }));
        while self.frames.len() > 1 && self.frames.len() * self.frames[0].0.px.len() > MAX_MOVIE && self.frames[0].0.px.len() > 64 {
            self.halved += 1;
            self.frames.iter_mut().for_each(|f| f.0 = small(&f.0));
        }
    }
}

/// Resmin bütün kareleri; durağan resimde tek kare
pub fn frames(data: &[u8]) -> Result<Animation> {
    if data.starts_with(b"GIF8") {
        return crate::gif::animation(data, usize::MAX);
    }
    if crate::webp::is_webp(data)
        && let Some(a) = crate::webp::animation(data, usize::MAX)?
        && !a.frames.is_empty()
    {
        return Ok(a);
    }
    let mut a = Animation::new(1);
    a.push(&decode(data)?, 0);
    Ok(a)
}

/// Dosya türünü içeriğinden tanır ve çözer.
pub fn decode(data: &[u8]) -> Result<Image> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(data)
    } else if data.starts_with(&[0xFF, 0xD8]) {
        crate::jpeg::decode(data)
    } else if data.starts_with(b"BM") {
        bmp(data)
    } else if data.starts_with(b"GIF8") {
        crate::gif::decode(data)
    } else if crate::webp::is_webp(data) {
        crate::webp::decode(data)
    } else if data.starts_with(b"P6") || data.starts_with(b"P5") {
        ppm(data)
    } else {
        Err(dil!("tanınmayan resim biçimi", "unknown image format"))
    }
}

pub fn load(path: &str) -> core::result::Result<Image, String> {
    let data = larp::fs::read(path).map_err(|e| alloc::format!("{e}"))?;
    decode(&data).map_err(String::from)
}

/// Çok büyük resimleri reddet (bellek)
pub(crate) const MAX_PIXELS: u64 = 40_000_000;

pub(crate) fn check_size(w: u64, h: u64) -> Result<()> {
    if w == 0 || h == 0 {
        return Err(dil!("resim boyutu sıfır", "image size is zero"));
    }
    if w * h > MAX_PIXELS || w > 65535 || h > 65535 {
        return Err(dil!("resim çok büyük", "image too large"));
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
        return Err(dil!("BMP kısa", "BMP truncated"));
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
        return Err(dil!("BMP genişliği geçersiz", "invalid BMP width"));
    }
    check_size(w as u64, h as u64)?;
    if comp != 0 && comp != 3 && comp != 6 {
        return Err(dil!("sıkıştırılmış BMP desteklenmiyor", "compressed BMP is not supported"));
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
        return Err(dil!("BMP verisi eksik", "BMP data missing"));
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
                _ => return Err(dil!("desteklenmeyen BMP bit derinliği", "unsupported BMP bit depth")),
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
        *n = core::str::from_utf8(&d[s..i]).ok().and_then(|t| t.parse().ok()).ok_or(dil!("PPM başlığı bozuk", "corrupt PPM header"))?;
    }
    i += 1;
    let (w, h, max) = (nums[0], nums[1], nums[2]);
    check_size(w as u64, h as u64)?;
    if max == 0 || max > 255 {
        return Err(dil!("16 bitlik PPM desteklenmiyor", "16-bit PPM is not supported"));
    }
    let ch = if gray { 1 } else { 3 };
    let need = (w * h) as usize * ch;
    if d.len() < i + need {
        return Err(dil!("PPM verisi eksik", "PPM data missing"));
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
        let body = d.get(p + 8..p + 8 + len).ok_or(dil!("PNG parçası eksik", "PNG chunk missing"))?;
        match ty {
            b"IHDR" => {
                if len < 13 {
                    return Err(dil!("PNG başlığı bozuk", "corrupt PNG header"));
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
        return Err(dil!("PNG başlığı yok", "PNG header missing"));
    }
    check_size(w as u64, h as u64)?;
    let channels = match ctype {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err(dil!("geçersiz PNG renk türü", "invalid PNG color type")),
    };
    if !matches!(depth, 1 | 2 | 4 | 8 | 16) || (ctype == 3 && depth == 16) || (matches!(ctype, 2 | 4 | 6) && depth < 8) {
        return Err(dil!("geçersiz PNG bit derinliği", "invalid PNG bit depth"));
    }
    for (i, a) in trns.iter().enumerate() {
        if ctype == 3 && i < pal.len() {
            pal[i] = (pal[i] & 0xFFFFFF) | (*a as u32) << 24;
        }
    }
    let bits_pp = depth as usize * channels;
    // Açılmış veri bundan büyük olamaz (Adam7 satır başına en çok birkaç bayt
    // ekler); sıkıştırma bombaları belleği doldurmadan reddedilir.
    let limit = (w as usize * bits_pp).div_ceil(8).saturating_add(8).saturating_mul(h as usize).saturating_mul(2).saturating_add(4096);
    let raw = larp::deflate::zlib_decompress_limit(&idat, limit).map_err(|_| dil!("PNG verisi açılamadı", "could not decompress PNG data"))?;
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
            let ft = *raw.get(pos).ok_or(dil!("PNG verisi eksik", "PNG data missing"))?;
            let src = raw.get(pos + 1..pos + 1 + stride).ok_or(dil!("PNG verisi eksik", "PNG data missing"))?;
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
        _ => return Err(dil!("geçersiz PNG süzgeci", "invalid PNG filter")),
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
