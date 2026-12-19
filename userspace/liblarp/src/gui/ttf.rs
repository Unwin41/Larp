//! TrueType çizici: `glyf` (ikinci derece eğriler, bileşik glifler), `cmap`
//! (biçim 4 ve 12), `hmtx`, `kern` (biçim 0). Glifler alan biriktirmeyle
//! kenar yumuşatmalı alfa maskesine çizilir; eğiklik (italik) ve
//! kalınlaştırma isteğe bağlı. Yalnızca `core`/`alloc` kullanır.

use alloc::vec::Vec;

fn u16be(d: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?]))
}
fn i16be(d: &[u8], i: usize) -> Option<i16> {
    u16be(d, i).map(|v| v as i16)
}
fn u32be(d: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*d.get(i)?, *d.get(i + 1)?, *d.get(i + 2)?, *d.get(i + 3)?]))
}

pub struct Face {
    data: Vec<u8>,
    pub units_per_em: u16,
    pub ascent: i16,
    pub descent: i16,
    pub line_gap: i16,
    loca_long: bool,
    num_glyphs: u16,
    loca: usize,
    glyf: usize,
    glyf_len: usize,
    hmtx: usize,
    num_hmetrics: u16,
    cmap: usize,
    cmap_fmt: u16,
    kern: Option<(usize, usize)>,
}

/// Çizilmiş glif: `left`/`top` taban çizgisi noktasına göre kaydırma
#[derive(Clone, Debug, Default)]
pub struct Bitmap {
    pub w: usize,
    pub h: usize,
    pub left: i32,
    pub top: i32,
    pub alpha: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Pt {
    x: f32,
    y: f32,
    on: bool,
}

impl Face {
    pub fn parse(data: Vec<u8>) -> Option<Face> {
        let n = u16be(&data, 4)? as usize;
        let mut tables = [0usize; 9];
        let mut lens = [0usize; 9];
        const TAGS: [&[u8; 4]; 9] = [b"head", b"hhea", b"maxp", b"loca", b"glyf", b"hmtx", b"cmap", b"kern", b"OS/2"];
        for i in 0..n {
            let rec = 12 + 16 * i;
            let tag = data.get(rec..rec + 4)?;
            if let Some(t) = TAGS.iter().position(|t| *t == tag) {
                tables[t] = u32be(&data, rec + 8)? as usize;
                lens[t] = u32be(&data, rec + 12)? as usize;
            }
        }
        let [head, hhea, maxp, loca, glyf, hmtx, cmap, kern, _] = tables;
        if head == 0 || hhea == 0 || maxp == 0 || loca == 0 || glyf == 0 || hmtx == 0 || cmap == 0 {
            return None;
        }
        // cmap: önce biçim 12 (tam Unicode), sonra 4
        let mut cm = (0usize, 0u16);
        let nsub = u16be(&data, cmap + 2)? as usize;
        for i in 0..nsub {
            let off = cmap + u32be(&data, cmap + 4 + 8 * i + 4)? as usize;
            let fmt = u16be(&data, off)?;
            let (pid, eid) = (u16be(&data, cmap + 4 + 8 * i)?, u16be(&data, cmap + 6 + 8 * i)?);
            let unicode = pid == 0 || (pid == 3 && (eid == 1 || eid == 10));
            if unicode && (fmt == 12 || (fmt == 4 && cm.1 != 12)) {
                cm = (off, fmt);
            }
        }
        if cm.1 == 0 {
            return None;
        }
        let kern = if kern != 0 && u16be(&data, kern + 4 + 4)? & 0xff00 == 0 && u16be(&data, kern + 4)? == 0 {
            // Biçim 0 alt tablo: çift sayısı ve çiftlerin başı
            Some((u16be(&data, kern + 4 + 6)? as usize, kern + 4 + 14))
        } else {
            None
        };
        Some(Face {
            units_per_em: u16be(&data, head + 18)?,
            loca_long: i16be(&data, head + 50)? == 1,
            ascent: i16be(&data, hhea + 4)?,
            descent: i16be(&data, hhea + 6)?,
            line_gap: i16be(&data, hhea + 8)?,
            num_hmetrics: u16be(&data, hhea + 34)?,
            num_glyphs: u16be(&data, maxp + 4)?,
            loca,
            glyf,
            glyf_len: lens[4],
            hmtx,
            cmap: cm.0,
            cmap_fmt: cm.1,
            kern,
            data,
        })
    }

    pub fn glyph_index(&self, ch: char) -> u16 {
        let c = ch as u32;
        let d = &self.data;
        let t = self.cmap;
        let r = || -> Option<u16> {
            if self.cmap_fmt == 12 {
                let n = u32be(d, t + 12)? as usize;
                let (mut lo, mut hi) = (0usize, n);
                while lo < hi {
                    let mid = (lo + hi) / 2;
                    let g = t + 16 + 12 * mid;
                    let (start, end) = (u32be(d, g)?, u32be(d, g + 4)?);
                    if c < start {
                        hi = mid;
                    } else if c > end {
                        lo = mid + 1;
                    } else {
                        return Some((u32be(d, g + 8)? + c - start) as u16);
                    }
                }
                return Some(0);
            }
            if c > 0xffff {
                return Some(0);
            }
            let segx2 = u16be(d, t + 6)? as usize;
            let ends = t + 14;
            let starts = ends + segx2 + 2;
            let deltas = starts + segx2;
            let ranges = deltas + segx2;
            for s in 0..segx2 / 2 {
                if c as u16 <= u16be(d, ends + 2 * s)? {
                    let start = u16be(d, starts + 2 * s)?;
                    if (c as u16) < start {
                        return Some(0);
                    }
                    let delta = u16be(d, deltas + 2 * s)?;
                    let ro = u16be(d, ranges + 2 * s)? as usize;
                    if ro == 0 {
                        return Some((c as u16).wrapping_add(delta));
                    }
                    let gi = u16be(d, ranges + 2 * s + ro + 2 * (c as usize - start as usize))?;
                    return Some(if gi == 0 { 0 } else { gi.wrapping_add(delta) });
                }
            }
            Some(0)
        };
        r().unwrap_or(0)
    }

    /// İlerleme (font birimi)
    pub fn advance(&self, gid: u16) -> i32 {
        let i = (gid.min(self.num_hmetrics.saturating_sub(1))) as usize;
        u16be(&self.data, self.hmtx + 4 * i).unwrap_or(0) as i32
    }

    /// İki glif arası aralık düzeltmesi (font birimi)
    pub fn kerning(&self, a: u16, b: u16) -> i32 {
        let Some((n, pairs)) = self.kern else { return 0 };
        let key = (a as u32) << 16 | b as u32;
        let (mut lo, mut hi) = (0usize, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let p = pairs + 6 * mid;
            let k = u32be(&self.data, p).unwrap_or(0);
            if k == key {
                return i16be(&self.data, p + 4).unwrap_or(0) as i32;
            } else if k < key {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        0
    }

    fn glyph_range(&self, gid: u16) -> Option<(usize, usize)> {
        if gid >= self.num_glyphs {
            return None;
        }
        let (a, b) = if self.loca_long {
            (u32be(&self.data, self.loca + 4 * gid as usize)? as usize, u32be(&self.data, self.loca + 4 * gid as usize + 4)? as usize)
        } else {
            (u16be(&self.data, self.loca + 2 * gid as usize)? as usize * 2, u16be(&self.data, self.loca + 2 * gid as usize + 2)? as usize * 2)
        };
        if b <= a || b > self.glyf_len {
            return None;
        }
        Some((self.glyf + a, self.glyf + b))
    }

    /// Glifin konturları (font birimi; bileşikler dönüşümleriyle açılır)
    fn contours(&self, gid: u16, depth: u32, out: &mut Vec<Vec<Pt>>, xf: [f32; 6]) -> Option<()> {
        if depth > 8 {
            return None;
        }
        let Some((s, _e)) = self.glyph_range(gid) else { return Some(()) };
        let d = &self.data;
        let nc = i16be(d, s)?;
        let apply = |x: f32, y: f32| (xf[0] * x + xf[2] * y + xf[4], xf[1] * x + xf[3] * y + xf[5]);
        if nc >= 0 {
            let nc = nc as usize;
            let mut ends = Vec::with_capacity(nc);
            for i in 0..nc {
                ends.push(u16be(d, s + 10 + 2 * i)? as usize);
            }
            let npts = ends.last().map_or(0, |e| e + 1);
            let ins = u16be(d, s + 10 + 2 * nc)? as usize;
            let mut p = s + 12 + 2 * nc + ins;
            let mut flags = Vec::with_capacity(npts);
            while flags.len() < npts {
                let f = *d.get(p)?;
                p += 1;
                flags.push(f);
                if f & 8 != 0 {
                    let r = *d.get(p)?;
                    p += 1;
                    for _ in 0..r {
                        flags.push(f);
                    }
                }
            }
            flags.truncate(npts);
            let mut xs = Vec::with_capacity(npts);
            let mut v = 0i32;
            for &f in &flags {
                if f & 2 != 0 {
                    let dx = *d.get(p)? as i32;
                    p += 1;
                    v += if f & 16 != 0 { dx } else { -dx };
                } else if f & 16 == 0 {
                    v += i16be(d, p)? as i32;
                    p += 2;
                }
                xs.push(v);
            }
            let mut v = 0i32;
            let mut pts = Vec::with_capacity(npts);
            for (i, &f) in flags.iter().enumerate() {
                if f & 4 != 0 {
                    let dy = *d.get(p)? as i32;
                    p += 1;
                    v += if f & 32 != 0 { dy } else { -dy };
                } else if f & 32 == 0 {
                    v += i16be(d, p)? as i32;
                    p += 2;
                }
                let (x, y) = apply(xs[i] as f32, v as f32);
                pts.push(Pt { x, y, on: f & 1 != 0 });
            }
            let mut start = 0;
            for &e in &ends {
                if e >= pts.len() || e < start {
                    return None;
                }
                out.push(pts[start..=e].to_vec());
                start = e + 1;
            }
        } else {
            let mut p = s + 10;
            loop {
                let flags = u16be(d, p)?;
                let g = u16be(d, p + 2)?;
                p += 4;
                let (a1, a2) = if flags & 1 != 0 {
                    let r = (i16be(d, p)? as f32, i16be(d, p + 2)? as f32);
                    p += 4;
                    r
                } else {
                    let r = (*d.get(p)? as i8 as f32, *d.get(p + 1)? as i8 as f32);
                    p += 2;
                    r
                };
                let f2 = |v: i16| v as f32 / 16384.0;
                let mut m = [1.0, 0.0, 0.0, 1.0];
                if flags & 8 != 0 {
                    let sc = f2(i16be(d, p)?);
                    p += 2;
                    m = [sc, 0.0, 0.0, sc];
                } else if flags & 0x40 != 0 {
                    m = [f2(i16be(d, p)?), 0.0, 0.0, f2(i16be(d, p + 2)?)];
                    p += 4;
                } else if flags & 0x80 != 0 {
                    m = [f2(i16be(d, p)?), f2(i16be(d, p + 2)?), f2(i16be(d, p + 4)?), f2(i16be(d, p + 6)?)];
                    p += 8;
                }
                // Yalnızca x/y kaydırması (nokta eşleme desteklenmez)
                let (dx, dy) = if flags & 2 != 0 { (a1, a2) } else { (0.0, 0.0) };
                let comp = [
                    xf[0] * m[0] + xf[2] * m[1],
                    xf[1] * m[0] + xf[3] * m[1],
                    xf[0] * m[2] + xf[2] * m[3],
                    xf[1] * m[2] + xf[3] * m[3],
                    xf[0] * dx + xf[2] * dy + xf[4],
                    xf[1] * dx + xf[3] * dy + xf[5],
                ];
                self.contours(g, depth + 1, out, comp)?;
                if flags & 0x20 == 0 {
                    break;
                }
            }
        }
        Some(())
    }

    /// Glifi `px` piksel boyunda çizer. `skew`: italik eğimi (ör. 0.2),
    /// `bold`: kalınlaştırma (piksel; çizgiler yatayda kaydırılarak üst üste).
    pub fn render(&self, gid: u16, px: f32, skew: f32, bold: f32) -> Bitmap {
        let sc = px / self.units_per_em as f32;
        let mut cs = Vec::new();
        // y yukarı (font) → aşağı (ekran)
        let xf = [sc, 0.0, -skew * sc, -sc, 0.0, 0.0];
        if self.contours(gid, 0, &mut cs, xf).is_none() || cs.is_empty() {
            return Bitmap::default();
        }
        // Kontur noktalarından düz çizgi parçaları (eğriler düzleştirilir)
        let mut segs: Vec<(f32, f32, f32, f32)> = Vec::new();
        for c in &cs {
            let n = c.len();
            if n < 2 {
                continue;
            }
            // Başlangıç: ilk eğri-üstü nokta (yoksa ilk iki kontrol noktasının ortası)
            let first = c.iter().position(|p| p.on);
            let (sx, sy, rot) = match first {
                Some(i) => (c[i].x, c[i].y, i),
                None => ((c[0].x + c[1].x) / 2.0, (c[0].y + c[1].y) / 2.0, 0),
            };
            let (mut cx, mut cy) = (sx, sy);
            let mut ctrl: Option<(f32, f32)> = None;
            for k in 1..=n {
                let p = c[(rot + k) % n];
                if first.is_none() && k == n {
                    // Hepsi kontrol noktası: kapat
                }
                if p.on {
                    match ctrl.take() {
                        Some((qx, qy)) => quad(&mut segs, (cx, cy), (qx, qy), (p.x, p.y)),
                        None => segs.push((cx, cy, p.x, p.y)),
                    }
                    cx = p.x;
                    cy = p.y;
                } else if let Some((qx, qy)) = ctrl {
                    let (mx, my) = ((qx + p.x) / 2.0, (qy + p.y) / 2.0);
                    quad(&mut segs, (cx, cy), (qx, qy), (mx, my));
                    cx = mx;
                    cy = my;
                    ctrl = Some((p.x, p.y));
                } else {
                    ctrl = Some((p.x, p.y));
                }
            }
            match ctrl {
                Some((qx, qy)) => quad(&mut segs, (cx, cy), (qx, qy), (sx, sy)),
                None => {
                    if (cx, cy) != (sx, sy) {
                        segs.push((cx, cy, sx, sy));
                    }
                }
            }
        }
        if segs.is_empty() {
            return Bitmap::default();
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for s in &segs {
            x0 = x0.min(s.0).min(s.2);
            x1 = x1.max(s.0).max(s.2);
            y0 = y0.min(s.1).min(s.3);
            y1 = y1.max(s.1).max(s.3);
        }
        let left = floor(x0) as i32;
        let top = floor(y0) as i32;
        let w = (ceil(x1) as i32 - left + 1 + ceil(bold) as i32).clamp(1, 512) as usize;
        let h = (ceil(y1) as i32 - top + 1).clamp(1, 512) as usize;
        let mut acc = alloc::vec![0f32; w * h + w + 4];
        for s in &segs {
            line(&mut acc, w, h, s.0 - left as f32, s.1 - top as f32, s.2 - left as f32, s.3 - top as f32);
        }
        let mut alpha = alloc::vec![0u8; w * h];
        let mut sum = 0f32;
        for (i, a) in alpha.iter_mut().enumerate() {
            sum += acc[i];
            let v = if sum < 0.0 { -sum } else { sum };
            *a = if v >= 1.0 { 255 } else { (v * 255.0 + 0.5) as u8 };
        }
        if bold > 0.0 {
            // Yatay kalınlaştırma: maskeyi sağa kaydırıp en büyüğünü al
            let shift = bold as usize;
            let frac = ((bold - shift as f32) * 255.0) as u32;
            let src = alpha.clone();
            for y in 0..h {
                for x in 0..w {
                    let mut v = src[y * w + x] as u32;
                    for k in 1..=shift {
                        if x >= k {
                            v = v.max(src[y * w + x - k] as u32);
                        }
                    }
                    if frac > 0 && x > shift {
                        v = v.max(src[y * w + x - shift - 1] as u32 * frac / 255);
                    }
                    alpha[y * w + x] = v as u8;
                }
            }
        }
        Bitmap { w, h, left, top, alpha }
    }
}

fn floor(v: f32) -> f32 {
    let t = v as i32 as f32;
    if t > v { t - 1.0 } else { t }
}

fn ceil(v: f32) -> f32 {
    let t = v as i32 as f32;
    if t < v { t + 1.0 } else { t }
}

fn quad(segs: &mut Vec<(f32, f32, f32, f32)>, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32)) {
    let ddx = p0.0 - 2.0 * p1.0 + p2.0;
    let ddy = p0.1 - 2.0 * p1.1 + p2.1;
    let dd = (ddx * ddx + ddy * ddy) as f64;
    let n = (1 + crate::math::sqrt(crate::math::sqrt(dd) * 2.0) as usize).min(32);
    let mut prev = p0;
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let mt = 1.0 - t;
        let p = (mt * mt * p0.0 + 2.0 * mt * t * p1.0 + t * t * p2.0, mt * mt * p0.1 + 2.0 * mt * t * p1.1 + t * t * p2.1);
        segs.push((prev.0, prev.1, p.0, p.1));
        prev = p;
    }
}

/// İşaretli alan biriktirme: her satırda çizginin kapladığı alan, sağındaki
/// hücrelere taşınacak biçimde dağıtılır; satır boyunca toplam kaplamayı verir.
fn line(acc: &mut [f32], w: usize, h: usize, ax: f32, ay: f32, bx: f32, by: f32) {
    if ay == by {
        return;
    }
    let (dir, (x0, y0), (x1, y1)) = if ay < by { (1.0f32, (ax, ay), (bx, by)) } else { (-1.0f32, (bx, by), (ax, ay)) };
    let dxdy = (x1 - x0) / (y1 - y0);
    let mut x = x0;
    let ystart = if y0 < 0.0 { 0usize } else { y0 as usize };
    if y0 < 0.0 {
        x -= y0 * dxdy;
    }
    let yend = (ceil(y1) as usize).min(h);
    let clampx = |v: f32| v.clamp(0.0, w as f32);
    for y in ystart..yend {
        let ls = y * w;
        let dy = y1.min(y as f32 + 1.0) - y0.max(y as f32);
        let xnext = x + dxdy * dy;
        let d = dy * dir;
        let (xa, xb) = if x < xnext { (clampx(x), clampx(xnext)) } else { (clampx(xnext), clampx(x)) };
        let xa_floor = floor(xa);
        let xai = xa_floor as usize;
        let xb_ceil = ceil(xb);
        let xbi = xb_ceil as usize;
        if xbi <= xai + 1 {
            let xmf = 0.5 * (xa + xb) - xa_floor;
            acc[ls + xai] += d - d * xmf;
            acc[ls + xai + 1] += d * xmf;
        } else {
            let s = 1.0 / (xb - xa);
            let x0f = xa - xa_floor;
            let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
            let x1f = xb - xb_ceil + 1.0;
            let am = 0.5 * s * x1f * x1f;
            acc[ls + xai] += d * a0;
            if xbi == xai + 2 {
                acc[ls + xai + 1] += d * (1.0 - a0 - am);
            } else {
                let a1 = s * (1.5 - x0f);
                acc[ls + xai + 1] += d * (a1 - a0);
                for xi in xai + 2..xbi - 1 {
                    acc[ls + xi] += d * s;
                }
                let a2 = a1 + (xbi - xai - 3) as f32 * s;
                acc[ls + xbi - 1] += d * (1.0 - a2 - am);
            }
            acc[ls + xbi] += d * am;
        }
        x = xnext;
    }
}
