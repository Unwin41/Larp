//! JPEG (JFIF/Exif): temel (baseline), genişletilmiş ve aşamalı (progressive)
//! Huffman kodlaması; 8 bit örnekler, her alt örnekleme, yeniden başlatma
//! işaretleri, gri tonlama, YCbCr, Adobe RGB/CMYK/YCCK. Aritmetik kodlama
//! ve kayıpsız kip desteklenmez.

use larp::dil;
use alloc::vec::Vec;

use crate::image::{MAX_PIXELS, Image, Result, check_size};

fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

/// Zikzak sırasındaki k'inci katsayının 8×8 blokta doğal konumu
const ZZ: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42,
    49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone, Default)]
struct Huffman {
    /// Uzunluk başına en büyük kod (+1), değer dizisindeki başlangıç
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    vals: Vec<u8>,
    /// 9 bitlik hızlı tablo: (uzunluk << 8) | değer, 0: yok
    fast: Vec<u16>,
}

impl Huffman {
    fn new(counts: &[u8; 16], vals: &[u8]) -> Result<Huffman> {
        let mut h = Huffman { vals: vals.to_vec(), fast: alloc::vec![0; 512], ..Default::default() };
        let mut code = 0i32;
        let mut k = 0i32;
        for len in 1..=16 {
            let n = counts[len - 1] as i32;
            h.valptr[len] = k;
            h.mincode[len] = code;
            code += n;
            k += n;
            h.maxcode[len] = if n > 0 { code - 1 } else { -1 };
            if code > (1 << len) {
                return Err(dil!("bozuk JPEG: Huffman tablosu", "corrupt JPEG: Huffman table"));
            }
            if len <= 9 {
                for c in h.mincode[len]..code {
                    let v = vals[(h.valptr[len] + c - h.mincode[len]) as usize];
                    let shift = 9 - len;
                    for j in 0..(1 << shift) {
                        h.fast[((c << shift) | j) as usize] = ((len as u16) << 8) | v as u16;
                    }
                }
            }
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        if k as usize > vals.len() {
            return Err(dil!("bozuk JPEG: Huffman tablosu", "corrupt JPEG: Huffman table"));
        }
        Ok(h)
    }
}

/// Entropi kodlu veri okuyucusu: 0xFF00 doldurma baytlarını atar, işarette durur
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    acc: u32,
    n: u32,
    /// Bir işarete ulaşıldı: sonrası sıfır bitlerle doldurulur
    marker: bool,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.n <= 24 {
            let mut b = 0u32;
            if !self.marker && self.pos < self.d.len() {
                let c = self.d[self.pos];
                if c == 0xff {
                    let nx = self.d.get(self.pos + 1).copied().unwrap_or(0xd9);
                    if nx == 0 {
                        self.pos += 2;
                        b = 0xff;
                    } else {
                        self.marker = true;
                    }
                } else {
                    self.pos += 1;
                    b = c as u32;
                }
            }
            self.acc |= b << (24 - self.n);
            self.n += 8;
        }
    }
    fn bits(&mut self, k: u32) -> u32 {
        if k == 0 {
            return 0;
        }
        self.fill();
        let v = self.acc >> (32 - k);
        self.acc <<= k;
        self.n -= k;
        v
    }
    fn bit(&mut self) -> bool {
        self.bits(1) == 1
    }
    fn decode(&mut self, h: &Huffman) -> Result<u8> {
        if h.fast.is_empty() {
            return Err(dil!("bozuk JPEG: tanımlanmamış Huffman tablosu", "corrupt JPEG: undefined Huffman table"));
        }
        self.fill();
        let f = h.fast[(self.acc >> 23) as usize];
        if f != 0 {
            let len = (f >> 8) as u32;
            self.acc <<= len;
            self.n -= len;
            return Ok(f as u8);
        }
        let mut code = 0i32;
        for len in 1..=16 {
            code = (code << 1) | self.bits(1) as i32;
            if code <= h.maxcode[len] {
                return h.vals.get((h.valptr[len] + code - h.mincode[len]) as usize).copied().ok_or(dil!("bozuk JPEG: Huffman kodu", "corrupt JPEG: Huffman code"));
            }
        }
        Err(dil!("bozuk JPEG: Huffman kodu", "corrupt JPEG: Huffman code"))
    }
    /// İşaret öncesine hizala (yeniden başlatma)
    fn reset(&mut self) {
        self.acc = 0;
        self.n = 0;
        self.marker = false;
    }
}

fn extend(v: u32, s: u32) -> i32 {
    if s == 0 {
        0
    } else if v < (1 << (s - 1)) {
        v as i32 - (1 << s) + 1
    } else {
        v as i32
    }
}

#[derive(Clone, Default)]
struct Comp {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    /// Blok ızgarası (MCU dolgusuyla)
    bw: usize,
    bh: usize,
    /// Yalnızca aşamalı dosyalarda: katsayılar taramalar arasında birikir
    coefs: Vec<i16>,
    plane: Vec<u8>,
    dc: usize,
    ac: usize,
    pred: i32,
}

/// cos(m·π/16)
fn cosm(m: usize) -> f32 {
    const C: [f32; 9] = [1.0, 0.980_785_3, 0.923_879_5, 0.831_469_6, 0.707_106_8, 0.555_570_2, 0.382_683_43, 0.195_090_32, 0.0];
    let m = m % 32;
    let m = if m > 16 { 32 - m } else { m };
    if m > 8 { -C[16 - m] } else { C[m] }
}

/// Ters DCT'nin tabanı: ilk `8 / shrink` satır, komşu `shrink` satırın ortalamasıdır.
/// Böylece küçültülmüş blok doğrudan hesaplanır.
fn cosines(shrink: usize) -> [[f32; 8]; 8] {
    let mut table = [[0f32; 8]; 8];
    for (i, row) in table.iter_mut().take(8 / shrink).enumerate() {
        for (u, t) in row.iter_mut().enumerate() {
            let sum: f32 = (0..shrink).map(|k| cosm((2 * (i * shrink + k) + 1) * u)).sum();
            *t = if u == 0 { core::f32::consts::FRAC_1_SQRT_2 } else { 1.0 } * sum / shrink as f32;
        }
    }
    table
}

impl Comp {
    /// Bloğu çözüp düzleme yazar; `q` zikzak sırasındadır
    fn put(&mut self, coefs: &[i16; 64], q: &[u16; 64], at: (usize, usize), side: usize, table: &[[f32; 8]; 8]) {
        let mut block = [0f32; 64];
        for k in 0..64 {
            block[ZZ[k]] = (coefs[ZZ[k]] as i32 * q[k] as i32) as f32;
        }
        let mut tmp = [0f32; 64];
        for x in 0..8 {
            for y in 0..side {
                tmp[y * 8 + x] = (0..8).map(|v| if block[v * 8 + x] == 0.0 { 0.0 } else { table[y][v] * block[v * 8 + x] }).sum();
            }
        }
        let pw = self.bw * side;
        for y in 0..side {
            let row = &mut self.plane[(at.1 * side + y) * pw + at.0 * side..][..side];
            for (x, o) in row.iter_mut().enumerate() {
                let s: f32 = (0..8).map(|u| table[x][u] * tmp[y * 8 + u]).sum();
                let v = s / 4.0 + 128.5;
                *o = if v <= 0.0 { 0 } else if v >= 255.0 { 255 } else { v as u8 };
            }
        }
    }
}

fn be16(d: &[u8], i: usize) -> Result<usize> {
    d.get(i..i + 2).map(|b| (b[0] as usize) << 8 | b[1] as usize).ok_or(dil!("bozuk JPEG: kesik", "corrupt JPEG: truncated"))
}

pub fn decode(d: &[u8]) -> Result<Image> {
    let s = samples(d, None, None)?;
    let px = s
        .data
        .chunks_exact(s.n)
        .map(|c| match *c {
            [g] => argb(255, g, g, g),
            [r, g, b] => argb(255, r, g, b),
            // Adobe CMYK'yi ters çevrilmiş saklar
            [c, m, y, k] => {
                let f = |v: u8| ((v as u32 * k as u32 + 127) / 255) as u8;
                argb(255, f(c), f(m), f(y))
            }
            _ => 0,
        })
        .collect();
    Ok(Image { w: s.w as i32, h: s.h as i32, px })
}

/// Çözülmüş örnekler: gri, RGB ya da dosyadaki haliyle CMYK
pub struct Samples {
    pub w: usize,
    pub h: usize,
    pub n: usize,
    pub data: Vec<u8>,
}

/// `transform`: dosyada Adobe işareti yoksa renk dönüşümü (0 yok, 1 var).
/// `need`: gösterileceği boy; bunun iki katından büyük resimler çözülürken
/// 2, 4 ya da 8 kat küçültülür, böylece dev fotoğraflar belleğe sığar.
pub fn samples(d: &[u8], transform: Option<u8>, need: Option<(f32, f32)>) -> Result<Samples> {
    if !d.starts_with(&[0xff, 0xd8]) {
        return Err(dil!("JPEG değil", "not a JPEG"));
    }
    let mut qt = [[0u16; 64]; 4];
    let mut dc_tables: [Huffman; 4] = Default::default();
    let mut ac_tables: [Huffman; 4] = Default::default();
    let mut comps: Vec<Comp> = Vec::new();
    let (mut width, mut height) = (0usize, 0usize);
    let mut progressive = false;
    let mut restart = 0usize;
    let mut adobe: Option<u8> = None;
    let (mut hmax, mut vmax, mut mcux, mut mcuy) = (1, 1, 0, 0);
    let mut i = 2;
    let mut frame = false;
    let mut shrink = 1;
    let mut scans = 0;
    let mut table = cosines(1);
    loop {
        // Sonraki işaret (dolgu 0xFF'leri atlanır)
        while i < d.len() && d[i] != 0xff {
            i += 1;
        }
        while i < d.len() && d[i] == 0xff {
            i += 1;
        }
        if i >= d.len() {
            break; // EOI'siz bitmiş dosya: elde olanı göster
        }
        let m = d[i];
        i += 1;
        if m == 0xd9 {
            break;
        }
        if (0xd0..=0xd7).contains(&m) || m == 0x01 {
            continue;
        }
        let len = be16(d, i).unwrap_or(0);
        let Some(seg) = d.get(i + 2..i + len) else {
            // Resmin ardındaki çöp, okunmuş resmi bozmaz
            if scans > 0 {
                break;
            }
            return Err(dil!("bozuk JPEG: kesik bölüt", "corrupt JPEG: truncated segment"));
        };
        i += len;
        match m {
            0xdb => {
                let mut j = 0;
                while j < seg.len() {
                    let (pq, tq) = ((seg[j] >> 4) as usize, (seg[j] & 3) as usize);
                    j += 1;
                    for k in 0..64 {
                        qt[tq][k] = if pq == 1 {
                            be16(seg, j + 2 * k)? as u16
                        } else {
                            *seg.get(j + k).ok_or(dil!("bozuk JPEG: DQT", "corrupt JPEG: DQT"))? as u16
                        };
                    }
                    j += if pq == 1 { 128 } else { 64 };
                }
            }
            0xc4 => {
                let mut j = 0;
                while j + 17 <= seg.len() {
                    let (tc, th) = (seg[j] >> 4, (seg[j] & 3) as usize);
                    let counts: [u8; 16] = seg[j + 1..j + 17].try_into().unwrap();
                    let n: usize = counts.iter().map(|&c| c as usize).sum();
                    let vals = seg.get(j + 17..j + 17 + n).ok_or(dil!("bozuk JPEG: DHT", "corrupt JPEG: DHT"))?;
                    let h = Huffman::new(&counts, vals)?;
                    if tc == 0 {
                        dc_tables[th] = h;
                    } else {
                        ac_tables[th] = h;
                    }
                    j += 17 + n;
                }
            }
            0xdd => restart = be16(seg, 0)?,
            0xee if seg.starts_with(b"Adobe") && seg.len() >= 12 => adobe = Some(seg[11]),
            0xc0 | 0xc1 | 0xc2 => {
                if frame {
                    return Err(dil!("bozuk JPEG: birden çok çerçeve", "corrupt JPEG: multiple frames"));
                }
                frame = true;
                progressive = m == 0xc2;
                if seg.first() != Some(&8) {
                    return Err(dil!("JPEG desteklenmiyor: 8 bitten farklı örnek derinliği", "JPEG not supported: sample depth other than 8 bits"));
                }
                height = be16(seg, 1)?;
                width = be16(seg, 3)?;
                if let Some((w, h)) = need {
                    while shrink < 8 && width as f32 / w.max(1.0) >= shrink as f32 * 4.0 && height as f32 / h.max(1.0) >= shrink as f32 * 4.0 {
                        shrink *= 2;
                    }
                    // Yer yoksa inceliğinden vazgeçilir
                    while shrink < 8 && (width / shrink) as u64 * (height / shrink) as u64 > MAX_PIXELS {
                        shrink *= 2;
                    }
                }
                table = cosines(shrink);
                check_size(width.div_ceil(shrink) as u64, height.div_ceil(shrink) as u64)?;
                if progressive {
                    check_size(width as u64, height as u64)?;
                }
                let n = *seg.get(5).ok_or(dil!("bozuk JPEG: SOF", "corrupt JPEG: SOF"))? as usize;
                if !matches!(n, 1 | 3 | 4) {
                    return Err(dil!("JPEG desteklenmiyor: bileşen sayısı", "JPEG not supported: component count"));
                }
                for c in 0..n {
                    let b = seg.get(6 + 3 * c..9 + 3 * c).ok_or(dil!("bozuk JPEG: SOF", "corrupt JPEG: SOF"))?;
                    let (h, v) = ((b[1] >> 4) as usize, (b[1] & 15) as usize);
                    if !(1..=4).contains(&h) || !(1..=4).contains(&v) {
                        return Err(dil!("bozuk JPEG: örnekleme çarpanı", "corrupt JPEG: sampling factor"));
                    }
                    comps.push(Comp { id: b[0], h, v, tq: (b[2] & 3) as usize, ..Default::default() });
                }
                hmax = comps.iter().map(|c| c.h).max().unwrap();
                vmax = comps.iter().map(|c| c.v).max().unwrap();
                mcux = width.div_ceil(8 * hmax);
                mcuy = height.div_ceil(8 * vmax);
                for c in comps.iter_mut() {
                    c.bw = mcux * c.h;
                    c.bh = mcuy * c.v;
                    if progressive {
                        c.coefs = alloc::vec![0; c.bw * c.bh * 64];
                    }
                    let side = 8 / shrink;
                    c.plane = alloc::vec![128; c.bw * side * c.bh * side];
                }
            }
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return Err(dil!("JPEG desteklenmiyor: kayıpsız ya da aritmetik JPEG", "JPEG not supported: lossless or arithmetic JPEG")),
            0xda => {
                if !frame {
                    return Err(dil!("bozuk JPEG: SOF'tan önce SOS", "corrupt JPEG: SOS before SOF"));
                }
                let ns = *seg.first().ok_or(dil!("bozuk JPEG: SOS", "corrupt JPEG: SOS"))? as usize;
                let mut sc: Vec<usize> = Vec::new();
                for k in 0..ns {
                    let b = seg.get(1 + 2 * k..3 + 2 * k).ok_or(dil!("bozuk JPEG: SOS", "corrupt JPEG: SOS"))?;
                    let ci = comps.iter().position(|c| c.id == b[0]).ok_or(dil!("bozuk JPEG: bilinmeyen bileşen", "corrupt JPEG: unknown component"))?;
                    comps[ci].dc = (b[1] >> 4) as usize & 3;
                    comps[ci].ac = (b[1] & 15) as usize & 3;
                    sc.push(ci);
                }
                let p = seg.get(1 + 2 * ns..4 + 2 * ns).ok_or(dil!("bozuk JPEG: SOS", "corrupt JPEG: SOS"))?;
                let (ss, se, ah, al) = (p[0] as usize, (p[1] as usize).min(63), p[2] >> 4, (p[2] & 15).min(13) as u32);
                // Entropi kodlu veri
                let mut br = Bits { d, pos: i, acc: 0, n: 0, marker: false };
                for c in comps.iter_mut() {
                    c.pred = 0;
                }
                let mut eobrun = 0u32;
                let single = ns == 1;
                let (ux, uy) = if single {
                    let c = &comps[sc[0]];
                    ((width * c.h).div_ceil(8 * hmax), (height * c.v).div_ceil(8 * vmax))
                } else {
                    (mcux, mcuy)
                };
                let total = ux * uy;
                let decode_block = |br: &mut Bits, c: &mut Comp, bx: usize, by: usize, eobrun: &mut u32| -> Result<()> {
                    let base = (by * c.bw + bx) * 64;
                    if !progressive {
                        let mut blk = [0i16; 64];
                        let t = br.decode(&dc_tables[c.dc])? as u32;
                        if t > 16 {
                            return Err(dil!("bozuk JPEG: DC", "corrupt JPEG: DC"));
                        }
                        c.pred = c.pred.wrapping_add(extend(br.bits(t), t));
                        blk[0] = c.pred as i16;
                        let mut k = 1;
                        while k < 64 {
                            let rs = br.decode(&ac_tables[c.ac])? as usize;
                            let (r, s) = (rs >> 4, (rs & 15) as u32);
                            if s == 0 {
                                if r != 15 {
                                    break;
                                }
                                k += 16;
                                continue;
                            }
                            k += r;
                            if k > 63 {
                                return Err(dil!("bozuk JPEG: AC", "corrupt JPEG: AC"));
                            }
                            blk[ZZ[k]] = extend(br.bits(s), s) as i16;
                            k += 1;
                        }
                        c.put(&blk, &qt[c.tq], (bx, by), 8 / shrink, &table);
                        return Ok(());
                    }
                    let blk = &mut c.coefs[base..base + 64];
                    if ss == 0 {
                        // DC taraması
                        if ah == 0 {
                            let t = br.decode(&dc_tables[c.dc])? as u32;
                            if t > 16 {
                                return Err(dil!("bozuk JPEG: DC", "corrupt JPEG: DC"));
                            }
                            c.pred = c.pred.wrapping_add(extend(br.bits(t), t));
                            blk[0] = (c.pred << al) as i16;
                        } else if br.bit() {
                            blk[0] |= (1 << al) as i16;
                        }
                    } else if ah == 0 {
                        // AC ilk geçiş
                        if *eobrun > 0 {
                            *eobrun -= 1;
                            return Ok(());
                        }
                        let mut k = ss;
                        while k <= se {
                            let rs = br.decode(&ac_tables[c.ac])? as usize;
                            let (r, s) = (rs >> 4, (rs & 15) as u32);
                            if s == 0 {
                                if r == 15 {
                                    k += 16;
                                    continue;
                                }
                                *eobrun = (1 << r) - 1;
                                if r > 0 {
                                    *eobrun += br.bits(r as u32);
                                }
                                break;
                            }
                            k += r;
                            if k > 63 {
                                return Err(dil!("bozuk JPEG: AC", "corrupt JPEG: AC"));
                            }
                            blk[ZZ[k]] = extend(br.bits(s), s).wrapping_mul(1 << al) as i16;
                            k += 1;
                        }
                    } else {
                        // AC iyileştirme
                        let p1 = (1i32 << al) as i16;
                        let m1 = (-1i32 << al) as i16;
                        let mut k = ss;
                        let refine = |br: &mut Bits, coef: &mut i16| {
                            if br.bit() && *coef & p1 == 0 {
                                *coef = coef.wrapping_add(if *coef >= 0 { p1 } else { m1 });
                            }
                        };
                        if *eobrun == 0 {
                            while k <= se {
                                let rs = br.decode(&ac_tables[c.ac])? as usize;
                                let mut r = (rs >> 4) as i32;
                                let s = rs & 15;
                                let mut val = 0;
                                if s != 0 {
                                    val = if br.bit() { p1 } else { m1 };
                                } else if r != 15 {
                                    *eobrun = 1 << r;
                                    if r > 0 {
                                        *eobrun += br.bits(r as u32);
                                    }
                                    break;
                                }
                                while k <= se {
                                    let z = ZZ[k];
                                    if blk[z] != 0 {
                                        refine(br, &mut blk[z]);
                                    } else {
                                        if r == 0 {
                                            break;
                                        }
                                        r -= 1;
                                    }
                                    k += 1;
                                }
                                if val != 0 && k <= 63 {
                                    blk[ZZ[k]] = val;
                                }
                                k += 1;
                            }
                        }
                        if *eobrun > 0 {
                            while k <= se {
                                let z = ZZ[k];
                                if blk[z] != 0 {
                                    refine(br, &mut blk[z]);
                                }
                                k += 1;
                            }
                            *eobrun -= 1;
                        }
                    }
                    Ok(())
                };
                let mut u = 0;
                while u < total {
                    if restart > 0 && u > 0 && u % restart == 0 {
                        // RSTn: bitleri at, işareti geç, kestirimleri sıfırla
                        br.reset();
                        while br.pos + 1 < d.len() && !(d[br.pos] == 0xff && (0xd0..=0xd7).contains(&d[br.pos + 1])) {
                            br.pos += 1;
                        }
                        br.pos += 2;
                        for c in comps.iter_mut() {
                            c.pred = 0;
                        }
                        eobrun = 0;
                    }
                    let (mx, my) = (u % ux, u / ux);
                    let unit: Result<()> = (|| {
                        if single {
                            return decode_block(&mut br, &mut comps[sc[0]], mx, my, &mut eobrun);
                        }
                        for &ci in &sc {
                            let c = &mut comps[ci];
                            for v in 0..c.v {
                                for h in 0..c.h {
                                    decode_block(&mut br, c, mx * c.h + h, my * c.v + v, &mut eobrun)?;
                                }
                            }
                        }
                        Ok(())
                    })();
                    u += 1;
                    if let Err(e) = unit {
                        // Bozuk ya da yarım veri: sonraki yeniden başlatma işaretinden
                        // sürdürülür, yoksa buraya kadar okunan gösterilir
                        if restart > 0 {
                            u = u.next_multiple_of(restart);
                        } else if u == 1 {
                            return Err(e);
                        } else {
                            break;
                        }
                    }
                }
                // Taramanın sonu: bir sonraki işarete git
                i = br.pos;
                scans += 1;
            }
            _ => {} // APPn, COM vb.
        }
    }
    if !frame {
        return Err(dil!("bozuk JPEG: çerçeve yok", "corrupt JPEG: no frame"));
    }
    if progressive {
        for c in comps.iter_mut() {
            let coefs = core::mem::take(&mut c.coefs);
            for (i, blk) in coefs.chunks_exact(64).enumerate() {
                c.put(blk.try_into().unwrap(), &qt[c.tq], (i % c.bw, i / c.bw), 8 / shrink, &table);
            }
        }
    }
    let (width, height) = (width.div_ceil(shrink), height.div_ceil(shrink));
    // Renk dönüşümü (alt örneklenmiş bileşenler en yakın örnekle büyütülür)
    let mut data = Vec::with_capacity(width * height * comps.len());
    let ids: Vec<u8> = comps.iter().map(|c| c.id).collect();
    let transform = adobe.or(transform).unwrap_or(if comps.len() == 3 && ids != *b"RGB" { 1 } else { 0 });
    let clamp = |v: f32| -> u8 { if v <= 0.0 { 0 } else if v >= 255.0 { 255 } else { (v + 0.5) as u8 } };
    for y in 0..height {
        for x in 0..width {
            let s = |ci: usize| -> f32 {
                let c = &comps[ci];
                let (pl, pw) = (&c.plane, c.bw * 8 / shrink);
                if c.h == hmax && c.v == vmax {
                    return pl[y * pw + x] as f32;
                }
                // Alt örneklenmiş bileşen: örnek merkezlerine göre çift doğrusal (libjpeg'in "fancy" büyütmesi gibi)
                let cw = (width * c.h).div_ceil(hmax);
                let ch = (height * c.v).div_ceil(vmax);
                let fx = ((x as f32 + 0.5) * c.h as f32 / hmax as f32 - 0.5).max(0.0);
                let fy = ((y as f32 + 0.5) * c.v as f32 / vmax as f32 - 0.5).max(0.0);
                let (x0, y0) = ((fx as usize).min(cw - 1), (fy as usize).min(ch - 1));
                let (x1, y1) = ((x0 + 1).min(cw - 1), (y0 + 1).min(ch - 1));
                let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                let p = |xx: usize, yy: usize| pl[yy * pw + xx] as f32;
                let top = p(x0, y0) * (1.0 - tx) + p(x1, y0) * tx;
                let bot = p(x0, y1) * (1.0 - tx) + p(x1, y1) * tx;
                top * (1.0 - ty) + bot * ty
            };
            match comps.len() {
                1 => data.push(s(0) as u8),
                n if transform == 0 => data.extend((0..n).map(|i| s(i) as u8)),
                n => {
                    let (yy, cb, cr) = (s(0), s(1) - 128.0, s(2) - 128.0);
                    let rgb = [clamp(yy + 1.402 * cr), clamp(yy - 0.344_136 * cb - 0.714_136 * cr), clamp(yy + 1.772 * cb)];
                    if n == 3 {
                        data.extend_from_slice(&rgb);
                    } else {
                        data.extend(rgb.map(|v| 255 - v));
                        data.push(s(3) as u8);
                    }
                }
            }
        }
    }
    Ok(Samples { w: width, h: height, n: comps.len(), data })
}
