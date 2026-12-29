//! TrueType yazı tipi okuyucu ve kenar yumuşatmalı çizici.
//!
//! - Tablolar: `head`, `hhea`, `hmtx`, `maxp`, `loca`, `glyf`, `cmap`
//!   (biçim 4 ve 12), `GPOS` çift ayarı (karakter aralığı/kerning; arama
//!   türü 2 ve onu saran uzantı türü 9, biçim 1 ve 2).
//! - Basit ve bileşik (aksanlı harfler) glifler; ikinci derece Bézier
//!   eğrileri doğru parçalarına bölünür.
//! - Çizici: her pikselin kapladığı işaretli alan biriktirilerek tam
//!   kaplama hesaplanır (alt örnekleme yok, yuvarlama hatası yok).
//! - Gliflerin bitmapleri yazı tipi, boyut, glif ve piksel altı konum
//!   (1/4 piksel) için önbelleğe alınır.

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;

fn rd16(d: &[u8], o: usize) -> u16 {
    if o + 2 > d.len() {
        return 0;
    }
    u16::from_be_bytes([d[o], d[o + 1]])
}

fn rdi16(d: &[u8], o: usize) -> i16 {
    rd16(d, o) as i16
}

fn rd32(d: &[u8], o: usize) -> u32 {
    if o + 4 > d.len() {
        return 0;
    }
    u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

pub fn floor(x: f32) -> f32 {
    libm::floorf(x)
}

pub fn ceil(x: f32) -> f32 {
    libm::ceilf(x)
}

#[derive(Clone, Copy, Default)]
struct Pt {
    x: f32,
    y: f32,
}

/// Okunmuş bir yazı tipi dosyası.
pub struct Face {
    data: Vec<u8>,
    units_per_em: f32,
    long_loca: bool,
    num_glyphs: u16,
    num_hmetrics: u16,
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    loca: usize,
    loca_len: usize,
    glyf: usize,
    glyf_len: usize,
    hmtx: usize,
    cmap: usize,
    cmap_fmt: u16,
    /// GPOS çift ayarı alt tabloları (dosya içi konum)
    pairs: Vec<usize>,
    /// GSUB bitişik harf alt tabloları
    joins: Vec<usize>,
    kern_memo: BTreeMap<(u16, u16), i16>,
    gid_memo: BTreeMap<char, u16>,
}

impl Face {
    pub fn parse(data: Vec<u8>) -> Option<Face> {
        Face::read(crate::woff::unpack(data)?, false)
    }

    /// Belgelere gömülü yazı tipleri: karakter tablosu eksik, tablolar kesik olabilir.
    pub fn parse_loose(data: Vec<u8>) -> Option<Face> {
        Face::read(data, true)
    }

    fn read(data: Vec<u8>, loose: bool) -> Option<Face> {
        let d = &data[..];
        let ver = rd32(d, 0);
        if ver != 0x0001_0000 && ver != 0x7472_7565 {
            return None; // CFF (OTTO) ve koleksiyonlar desteklenmiyor
        }
        let n = rd16(d, 4) as usize;
        let tbl = |tag: &[u8; 4]| -> Option<(usize, usize)> {
            for i in 0..n {
                let r = 12 + i * 16;
                if r + 16 > d.len() {
                    return None;
                }
                if &d[r..r + 4] == tag {
                    let off = rd32(d, r + 8) as usize;
                    let len = rd32(d, r + 12) as usize;
                    if off.checked_add(len)? > d.len() {
                        return (loose && off < d.len()).then(|| (off, d.len() - off));
                    }
                    return Some((off, len));
                }
            }
            None
        };
        // Dosyanın sonu sıfır okunur
        let need = |tag| tbl(tag).or(loose.then_some((d.len(), 0)));
        let (head, _) = tbl(b"head")?;
        let (hhea, _) = need(b"hhea")?;
        let (maxp, _) = tbl(b"maxp")?;
        let (hmtx, _) = need(b"hmtx")?;
        let (loca, loca_len) = tbl(b"loca")?;
        let (glyf, glyf_len) = tbl(b"glyf")?;
        let (cmap, _) = need(b"cmap")?;
        let gpos = tbl(b"GPOS");

        let units_per_em = rd16(d, head + 18) as f32;
        if units_per_em < 16.0 {
            return None;
        }
        let mut long_loca = rdi16(d, head + 50) != 0;
        let num_glyphs = rd16(d, maxp + 4);
        if loose && num_glyphs > 0 {
            // Başlık yanlış söylüyorsa tablonun boyu belirler
            // Kesik tablolar da olur: uzun okununca sıra bozulmuyorsa uzundur
            let in_order = || {
                let mut last = 0;
                (0..loca_len / 4).all(|i| {
                    let v = rd32(d, loca + i * 4) as usize;
                    let ok = v >= last && v <= glyf_len;
                    last = v;
                    ok
                })
            };
            long_loca = loca_len >= num_glyphs as usize * 4 || long_loca && in_order();
        }

        // cmap: tercihen tam Unicode (biçim 12), yoksa BMP (biçim 4)
        let nsub = rd16(d, cmap + 2) as usize;
        let mut best: Option<(usize, u16)> = None;
        for i in 0..nsub {
            let r = cmap + 4 + i * 8;
            let (pid, eid) = (rd16(d, r), rd16(d, r + 2));
            let off = cmap + rd32(d, r + 4) as usize;
            let fmt = rd16(d, off);
            let unicode = pid == 0 || (pid == 3 && (eid == 1 || eid == 10));
            if !unicode || (fmt != 4 && fmt != 12) {
                continue;
            }
            if best.is_none_or(|(_, f)| fmt == 12 && f != 12) {
                best = Some((off, fmt));
            }
        }
        let (cmap, cmap_fmt) = best.or(loose.then_some((d.len(), 4)))?;

        let mut face = Face {
            units_per_em,
            long_loca,
            num_glyphs,
            num_hmetrics: rd16(d, hhea + 34),
            ascent: rdi16(d, hhea + 4) as f32,
            descent: rdi16(d, hhea + 6) as f32,
            line_gap: rdi16(d, hhea + 8) as f32,
            loca,
            loca_len,
            glyf,
            glyf_len,
            hmtx,
            cmap,
            cmap_fmt,
            pairs: Vec::new(),
            joins: Vec::new(),
            kern_memo: BTreeMap::new(),
            gid_memo: BTreeMap::new(),
            data: Vec::new(),
        };
        if let Some((g, _)) = gpos {
            face.pairs = find_tables(d, g, &[b"kern"], 2, 9);
        }
        if let Some((g, _)) = tbl(b"GSUB") {
            face.joins = find_tables(d, g, &[b"liga", b"rlig"], 4, 7);
        }
        face.data = data;
        Some(face)
    }

    pub fn scale(&self, px: f32) -> f32 {
        px / self.units_per_em
    }

    /// Satır yüksekliği (piksel)
    pub fn line_height(&self, px: f32) -> f32 {
        (self.ascent - self.descent + self.line_gap) * self.scale(px)
    }

    /// Karakterin glif numarası (yoksa 0)
    pub fn glyph_id(&mut self, ch: char) -> u16 {
        if let Some(&g) = self.gid_memo.get(&ch) {
            return g;
        }
        let g = self.lookup_cmap(ch as u32);
        if self.gid_memo.len() < 4096 {
            self.gid_memo.insert(ch, g);
        }
        g
    }

    /// Dosyanın ham içeriği
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn glyphs(&self) -> u16 {
        self.num_glyphs
    }

    pub fn units(&self) -> f32 {
        self.units_per_em
    }

    pub fn lookup_cmap(&self, cp: u32) -> u16 {
        let d = &self.data[..];
        let t = self.cmap;
        if self.cmap_fmt == 12 {
            let n = rd32(d, t + 12) as usize;
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let r = t + 16 + mid * 12;
                let (s, e) = (rd32(d, r), rd32(d, r + 4));
                if cp < s {
                    hi = mid;
                } else if cp > e {
                    lo = mid + 1;
                } else {
                    let g = rd32(d, r + 8) + (cp - s);
                    return if g < self.num_glyphs as u32 { g as u16 } else { 0 };
                }
            }
            return 0;
        }
        if cp > 0xFFFF {
            return 0;
        }
        let cp = cp as u16;
        let segx2 = rd16(d, t + 6) as usize;
        let ends = t + 14;
        let starts = ends + segx2 + 2;
        let deltas = starts + segx2;
        let ranges = deltas + segx2;
        let (mut lo, mut hi) = (0usize, segx2 / 2);
        while lo < hi {
            let mid = (lo + hi) / 2;
            let end = rd16(d, ends + mid * 2);
            if end < cp {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let i = lo;
        if i >= segx2 / 2 {
            return 0;
        }
        let start = rd16(d, starts + i * 2);
        if cp < start {
            return 0;
        }
        let delta = rd16(d, deltas + i * 2);
        let ro = rd16(d, ranges + i * 2) as usize;
        if ro == 0 {
            return cp.wrapping_add(delta);
        }
        let addr = ranges + i * 2 + ro + (cp - start) as usize * 2;
        let g = rd16(d, addr);
        if g == 0 { 0 } else { g.wrapping_add(delta) }
    }

    /// Glifin çizgi parçalarına açılmış dış hatları (yazı tipi birimi, y yukarı)
    pub fn contours(&self, gid: u16) -> Vec<Vec<(f32, f32)>> {
        let mut c = Vec::new();
        self.outline(gid, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut c);
        c.into_iter().map(|c| c.into_iter().map(|p| (p.x, p.y)).collect()).collect()
    }

    /// Glifin ilerleme genişliği (yazı tipi birimi)
    pub fn advance(&self, gid: u16) -> f32 {
        let n = self.num_hmetrics.max(1);
        let i = gid.min(n - 1) as usize;
        rd16(&self.data, self.hmtx + i * 4) as f32
    }

    /// İki glif arasındaki karakter aralığı ayarı (yazı tipi birimi)
    pub fn kern(&mut self, a: u16, b: u16) -> f32 {
        if self.pairs.is_empty() {
            return 0.0;
        }
        if let Some(&k) = self.kern_memo.get(&(a, b)) {
            return k as f32;
        }
        let mut k = 0i16;
        for &st in &self.pairs {
            if let Some(v) = pair_adjust(&self.data, st, a, b) {
                k = v;
                break;
            }
        }
        if self.kern_memo.len() > 8192 {
            self.kern_memo.clear();
        }
        self.kern_memo.insert((a, b), k);
        k as f32
    }

    /// Bellekteki boyu
    pub fn size(&self) -> usize {
        self.data.len()
    }

    /// `g` ile başlayan bitişik harfler
    fn joined(&self, g: u16) -> impl Iterator<Item = usize> + '_ {
        let d = &self.data[..];
        self.joins.iter().filter_map(move |&st| {
            let i = coverage_index(d, st + rd16(d, st + 2) as usize, g)?;
            (i < rd16(d, st + 4) as usize).then(|| st + rd16(d, st + 6 + i * 2) as usize)
        })
    }

    pub fn joins(&self, g: u16) -> bool {
        !self.joins.is_empty() && self.joined(g).next().is_some()
    }

    /// `g`den sonra `next` gelirse yerine geçen glif ve yutulan karakter sayısı
    pub fn ligature(&self, g: u16, next: &[u16]) -> Option<(u16, usize)> {
        let d = &self.data[..];
        self.joined(g).find_map(|set| {
            (0..rd16(d, set) as usize).find_map(|j| {
                let l = set + rd16(d, set + 2 + j * 2) as usize;
                let n = (rd16(d, l + 2) as usize).checked_sub(1)?;
                (n > 0 && n <= next.len() && (0..n).all(|k| rd16(d, l + 4 + k * 2) == next[k])).then(|| (rd16(d, l), n))
            })
        })
    }

    fn glyph_range(&self, gid: u16) -> Option<(usize, usize)> {
        if gid >= self.num_glyphs {
            return None;
        }
        let d = &self.data[..];
        if (gid as usize + 2) * if self.long_loca { 4 } else { 2 } > self.loca_len {
            return None;
        }
        let (s, e) = if self.long_loca {
            (rd32(d, self.loca + gid as usize * 4) as usize, rd32(d, self.loca + gid as usize * 4 + 4) as usize)
        } else {
            (
                rd16(d, self.loca + gid as usize * 2) as usize * 2,
                rd16(d, self.loca + gid as usize * 2 + 2) as usize * 2,
            )
        };
        if e <= s || e > self.glyf_len {
            return None; // boş glif (boşluk)
        }
        Some((self.glyf + s, e - s))
    }

    /// Glifin çizgilerini toplar (yazı tipi birimi, y yukarı). Her kontur
    /// kapalı bir çokgen olarak `out`a eklenir.
    fn outline(&self, gid: u16, xf: [f32; 6], depth: u32, out: &mut Vec<Vec<Pt>>) {
        let Some((g, len)) = self.glyph_range(gid) else { return };
        let d = &self.data[..];
        let end = g + len;
        let nc = rdi16(d, g);
        if nc >= 0 {
            self.simple(g, nc as usize, end, xf, out);
            return;
        }
        if depth > 8 || out.len() > 4096 {
            return;
        }
        // Bileşik glif
        let mut p = g + 10;
        loop {
            if p + 4 > end {
                return;
            }
            let flags = rd16(d, p);
            let comp = rd16(d, p + 2);
            p += 4;
            let (dx, dy);
            if flags & 1 != 0 {
                dx = rdi16(d, p) as f32;
                dy = rdi16(d, p + 2) as f32;
                p += 4;
            } else {
                dx = (d.get(p).copied().unwrap_or(0) as i8) as f32;
                dy = (d.get(p + 1).copied().unwrap_or(0) as i8) as f32;
                p += 2;
            }
            let f2 = |o: usize| rdi16(d, o) as f32 / 16384.0;
            let (mut a, mut b, mut c, mut e) = (1.0, 0.0, 0.0, 1.0);
            if flags & 0x08 != 0 {
                a = f2(p);
                e = a;
                p += 2;
            } else if flags & 0x40 != 0 {
                a = f2(p);
                e = f2(p + 2);
                p += 4;
            } else if flags & 0x80 != 0 {
                a = f2(p);
                b = f2(p + 2);
                c = f2(p + 4);
                e = f2(p + 6);
                p += 8;
            }
            // Nokta eşleme (ARGS_ARE_XY_VALUES yok) desteklenmiyor: kaydırma 0
            let (dx, dy) = if flags & 2 != 0 { (dx, dy) } else { (0.0, 0.0) };
            // Bileşen dönüşümü, ardından üst dönüşüm
            let m = [a, b, c, e, dx, dy];
            let comb = [
                xf[0] * m[0] + xf[2] * m[1],
                xf[1] * m[0] + xf[3] * m[1],
                xf[0] * m[2] + xf[2] * m[3],
                xf[1] * m[2] + xf[3] * m[3],
                xf[0] * m[4] + xf[2] * m[5] + xf[4],
                xf[1] * m[4] + xf[3] * m[5] + xf[5],
            ];
            self.outline(comp, comb, depth + 1, out);
            if flags & 0x20 == 0 {
                return;
            }
        }
    }

    fn simple(&self, g: usize, nc: usize, end: usize, xf: [f32; 6], out: &mut Vec<Vec<Pt>>) {
        let d = &self.data[..];
        let mut ends = Vec::with_capacity(nc);
        for i in 0..nc {
            ends.push(rd16(d, g + 10 + i * 2) as usize);
        }
        let Some(&last) = ends.last() else { return };
        let npts = last + 1;
        let ins_len = rd16(d, g + 10 + nc * 2) as usize;
        let mut p = g + 12 + nc * 2 + ins_len;
        // Bayraklar
        let mut flags = Vec::with_capacity(npts);
        while flags.len() < npts {
            if p >= end {
                return;
            }
            let f = d[p];
            p += 1;
            flags.push(f);
            if f & 8 != 0 {
                if p >= end {
                    return;
                }
                let r = d[p];
                p += 1;
                for _ in 0..r {
                    if flags.len() < npts {
                        flags.push(f);
                    }
                }
            }
        }
        // Koordinatlar
        let mut xs = Vec::with_capacity(npts);
        let mut v = 0i32;
        for &f in &flags {
            if f & 2 != 0 {
                let b = *d.get(p).unwrap_or(&0) as i32;
                p += 1;
                v += if f & 0x10 != 0 { b } else { -b };
            } else if f & 0x10 == 0 {
                v += rdi16(d, p) as i32;
                p += 2;
            }
            xs.push(v);
        }
        let mut ys = Vec::with_capacity(npts);
        v = 0;
        for &f in &flags {
            if f & 4 != 0 {
                let b = *d.get(p).unwrap_or(&0) as i32;
                p += 1;
                v += if f & 0x20 != 0 { b } else { -b };
            } else if f & 0x20 == 0 {
                v += rdi16(d, p) as i32;
                p += 2;
            }
            ys.push(v);
        }
        if p > end + 1 {
            return;
        }
        let tp = |i: usize| -> (Pt, bool) {
            let (x, y) = (xs[i] as f32, ys[i] as f32);
            (
                Pt { x: xf[0] * x + xf[2] * y + xf[4], y: xf[1] * x + xf[3] * y + xf[5] },
                flags[i] & 1 != 0,
            )
        };
        let mut start = 0;
        for &e in &ends {
            if e < start || e >= npts {
                return;
            }
            let pts: Vec<(Pt, bool)> = (start..=e).map(tp).collect();
            start = e + 1;
            if pts.len() < 2 {
                continue;
            }
            out.push(flatten_contour(&pts));
        }
    }
}

/// Bir konturu (eğri noktaları dahil) doğru parçalarına çevirir.
fn flatten_contour(pts: &[(Pt, bool)]) -> Vec<Pt> {
    let n = pts.len();
    // Eğri üzerindeki bir başlangıç noktası bul (yoksa iki kontrol noktasının ortası)
    let first_on = pts.iter().position(|p| p.1);
    let (start, s_idx) = match first_on {
        Some(i) => (pts[i].0, i),
        None => (mid(pts[0].0, pts[1].0), 0),
    };
    let mut out = Vec::with_capacity(n * 3);
    out.push(start);
    let mut cur = start;
    let mut ctrl: Option<Pt> = None;
    let begin = if first_on.is_some() { s_idx + 1 } else { 1 };
    for k in 0..n {
        let (p, on) = pts[(begin + k) % n];
        if on {
            match ctrl.take() {
                Some(c) => quad(&mut out, cur, c, p),
                None => out.push(p),
            }
            cur = p;
        } else {
            if let Some(c) = ctrl {
                let m = mid(c, p);
                quad(&mut out, cur, c, m);
                cur = m;
            }
            ctrl = Some(p);
        }
    }
    // Kapat
    match ctrl {
        Some(c) => quad(&mut out, cur, c, start),
        None => out.push(start),
    }
    out
}

fn mid(a: Pt, b: Pt) -> Pt {
    Pt { x: (a.x + b.x) * 0.5, y: (a.y + b.y) * 0.5 }
}

/// İkinci derece eğriyi parçalara böler (bitiş noktası dahil, başlangıç hariç).
/// Bölme sayısı yazı tipi birimindeki sapmaya göre seçilir; ekranda en büyük
/// boyutlarda bile çokgen köşeleri görünmeyecek kadar sıktır.
fn quad(out: &mut Vec<Pt>, p0: Pt, p1: Pt, p2: Pt) {
    // Sapma (yazı tipi birimi): |p0 - 2p1 + p2|
    let ddx = p0.x - 2.0 * p1.x + p2.x;
    let ddy = p0.y - 2.0 * p1.y + p2.y;
    let dev = libm::sqrtf(ddx * ddx + ddy * ddy);
    // ~1000 birimlik em için 1 birim hata altı yeterince düzgündür
    let n = (libm::sqrtf(dev * 0.5) as usize).clamp(1, 16);
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let mt = 1.0 - t;
        out.push(Pt {
            x: mt * mt * p0.x + 2.0 * mt * t * p1.x + t * t * p2.x,
            y: mt * mt * p0.y + 2.0 * mt * t * p1.y + t * t * p2.y,
        });
    }
}

// ─────────────────────────────── GPOS ───────────────────────────────

/// GPOS ya da GSUB'da özelliklere bağlı, türü `want` olan alt tablolar;
/// `far`: uzak tablo sarmalının türü
fn find_tables(d: &[u8], gpos: usize, tags: &[&[u8; 4]], want: u16, far: u16) -> Vec<usize> {
    let mut out = Vec::new();
    let feat_list = gpos + rd16(d, gpos + 6) as usize;
    let lookup_list = gpos + rd16(d, gpos + 8) as usize;
    let mut lookups: Vec<u16> = Vec::new();
    let nf = rd16(d, feat_list) as usize;
    for i in 0..nf {
        let r = feat_list + 2 + i * 6;
        if r + 6 > d.len() {
            break;
        }
        if tags.iter().any(|t| d[r..r + 4] == **t) {
            let f = feat_list + rd16(d, r + 4) as usize;
            let n = rd16(d, f + 2) as usize;
            for j in 0..n {
                let l = rd16(d, f + 4 + j * 2);
                if !lookups.contains(&l) {
                    lookups.push(l);
                }
            }
        }
    }
    lookups.sort_unstable();
    let nl = rd16(d, lookup_list) as usize;
    for &li in &lookups {
        if li as usize >= nl {
            continue;
        }
        let l = lookup_list + rd16(d, lookup_list + 2 + li as usize * 2) as usize;
        let ty = rd16(d, l);
        let nsub = rd16(d, l + 4) as usize;
        for s in 0..nsub {
            let mut st = l + rd16(d, l + 6 + s * 2) as usize;
            let mut t = ty;
            if t == far {
                t = rd16(d, st + 2);
                st += rd32(d, st + 4) as usize;
            }
            if t == want && st < d.len() {
                out.push(st);
            }
        }
    }
    out
}

fn coverage_index(d: &[u8], cov: usize, g: u16) -> Option<usize> {
    match rd16(d, cov) {
        1 => {
            let n = rd16(d, cov + 2) as usize;
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let m = (lo + hi) / 2;
                let v = rd16(d, cov + 4 + m * 2);
                if v < g {
                    lo = m + 1;
                } else if v > g {
                    hi = m;
                } else {
                    return Some(m);
                }
            }
            None
        }
        2 => {
            let n = rd16(d, cov + 2) as usize;
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let m = (lo + hi) / 2;
                let r = cov + 4 + m * 6;
                let (s, e) = (rd16(d, r), rd16(d, r + 2));
                if g < s {
                    hi = m;
                } else if g > e {
                    lo = m + 1;
                } else {
                    return Some(rd16(d, r + 4) as usize + (g - s) as usize);
                }
            }
            None
        }
        _ => None,
    }
}

fn class_of(d: &[u8], cd: usize, g: u16) -> u16 {
    match rd16(d, cd) {
        1 => {
            let start = rd16(d, cd + 2);
            let n = rd16(d, cd + 4);
            if g >= start && g - start < n { rd16(d, cd + 6 + (g - start) as usize * 2) } else { 0 }
        }
        2 => {
            let n = rd16(d, cd + 2) as usize;
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let m = (lo + hi) / 2;
                let r = cd + 4 + m * 6;
                let (s, e) = (rd16(d, r), rd16(d, r + 2));
                if g < s {
                    hi = m;
                } else if g > e {
                    lo = m + 1;
                } else {
                    return rd16(d, r + 4);
                }
            }
            0
        }
        _ => 0,
    }
}

/// Değer kaydının boyutu ve içindeki XAdvance konumu
fn value_layout(fmt: u16) -> (usize, Option<usize>) {
    let size = (fmt & 0xFF).count_ones() as usize * 2;
    let xadv = if fmt & 4 != 0 { Some((fmt & 3).count_ones() as usize * 2) } else { None };
    (size, xadv)
}

fn pair_adjust(d: &[u8], st: usize, a: u16, b: u16) -> Option<i16> {
    let fmt = rd16(d, st);
    let ci = coverage_index(d, st + rd16(d, st + 2) as usize, a)?;
    let vf1 = rd16(d, st + 4);
    let vf2 = rd16(d, st + 6);
    let (s1, x1) = value_layout(vf1);
    let (s2, _) = value_layout(vf2);
    let x1 = x1?;
    match fmt {
        1 => {
            let n = rd16(d, st + 8) as usize;
            if ci >= n {
                return None;
            }
            let ps = st + rd16(d, st + 10 + ci * 2) as usize;
            let cnt = rd16(d, ps) as usize;
            let rec = 2 + s1 + s2;
            let (mut lo, mut hi) = (0, cnt);
            while lo < hi {
                let m = (lo + hi) / 2;
                let r = ps + 2 + m * rec;
                let g2 = rd16(d, r);
                if g2 < b {
                    lo = m + 1;
                } else if g2 > b {
                    hi = m;
                } else {
                    return Some(rdi16(d, r + 2 + x1));
                }
            }
            None
        }
        2 => {
            let cd1 = st + rd16(d, st + 8) as usize;
            let cd2 = st + rd16(d, st + 10) as usize;
            let n1 = rd16(d, st + 12) as usize;
            let n2 = rd16(d, st + 14) as usize;
            let c1 = class_of(d, cd1, a) as usize;
            let c2 = class_of(d, cd2, b) as usize;
            if c1 >= n1 || c2 >= n2 {
                return None;
            }
            let r = st + 16 + (c1 * n2 + c2) * (s1 + s2);
            let v = rdi16(d, r + x1);
            // Biçim 2'de ilk glif kapsamdaysa tablo bu çifti "işlemiş" sayılır
            Some(v)
        }
        _ => None,
    }
}

// ─────────────────────────────── Çizici ───────────────────────────────

/// Bir glifin kaplama bitmapi
pub struct Bitmap {
    /// Kalem konumuna göre sol üst köşe (piksel; y aşağı, taban çizgisinden)
    pub left: i32,
    pub top: i32,
    pub w: i32,
    pub h: i32,
    pub data: Vec<u8>,
}

/// İşaretli alan biriktiricisi
struct Raster {
    w: usize,
    h: usize,
    a: Vec<f32>,
}

impl Raster {
    fn new(w: usize, h: usize) -> Raster {
        Raster { w, h, a: vec![0.0; w * h + 4] }
    }

    fn line(&mut self, p0: Pt, p1: Pt) {
        if libm::fabsf(p0.y - p1.y) <= 1e-6 {
            return;
        }
        let (dir, p0, p1) = if p0.y < p1.y { (1.0f32, p0, p1) } else { (-1.0f32, p1, p0) };
        let dxdy = (p1.x - p0.x) / (p1.y - p0.y);
        let mut x = p0.x;
        let y0 = if p0.y < 0.0 { 0 } else { p0.y as usize };
        if p0.y < 0.0 {
            x -= p0.y * dxdy;
        }
        let yend = (ceil(p1.y) as usize).min(self.h);
        for y in y0..yend {
            let ls = y * self.w;
            let dy = ((y + 1) as f32).min(p1.y) - (y as f32).max(p0.y);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (x0, x1) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let x0f = floor(x0);
            let x0i = x0f as i32;
            let x1c = ceil(x1);
            let x1i = x1c as i32;
            let alen = self.a.len();
            let idx = |xi: i32| -> Option<usize> {
                let i = ls as i64 + xi as i64;
                if i < 0 || i as usize >= alen { None } else { Some(i as usize) }
            };
            if x1i <= x0i + 1 {
                let xmf = 0.5 * (x + xnext) - x0f;
                if let Some(i) = idx(x0i) {
                    self.a[i] += d - d * xmf;
                }
                if let Some(i) = idx(x0i + 1) {
                    self.a[i] += d * xmf;
                }
            } else {
                let s = 1.0 / (x1 - x0);
                let x0frac = x0 - x0f;
                let a0 = 0.5 * s * (1.0 - x0frac) * (1.0 - x0frac);
                let x1frac = x1 - x1c + 1.0;
                let am = 0.5 * s * x1frac * x1frac;
                if let Some(i) = idx(x0i) {
                    self.a[i] += d * a0;
                }
                if x1i == x0i + 2 {
                    if let Some(i) = idx(x0i + 1) {
                        self.a[i] += d * (1.0 - a0 - am);
                    }
                } else {
                    let a1 = s * (1.5 - x0frac);
                    if let Some(i) = idx(x0i + 1) {
                        self.a[i] += d * (a1 - a0);
                    }
                    for xi in x0i + 2..x1i - 1 {
                        if let Some(i) = idx(xi) {
                            self.a[i] += d * s;
                        }
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                    if let Some(i) = idx(x1i - 1) {
                        self.a[i] += d * (1.0 - a2 - am);
                    }
                }
                if let Some(i) = idx(x1i) {
                    self.a[i] += d * am;
                }
            }
            x = xnext;
        }
    }

    fn finish(self, gamma: &[u8; 256]) -> Vec<u8> {
        let mut acc = 0.0f32;
        let mut out = Vec::with_capacity(self.w * self.h);
        for i in 0..self.w * self.h {
            acc += self.a[i];
            let v = libm::fabsf(acc).min(1.0);
            out.push(gamma[(v * 255.0 + 0.5) as usize]);
        }
        out
    }
}

/// Aygıt koordinatındaki (y aşağı) kapalı çokgenlerin kaplaması. Eğrileri
/// düzleştirilmiş harfler için; `max` pikselden büyükse `None`.
pub fn cover(polys: &[Vec<(f32, f32)>], max: i32) -> Option<Bitmap> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in polys.iter().flatten() {
        (x0, y0, x1, y1) = (x0.min(p.0), y0.min(p.1), x1.max(p.0), y1.max(p.1));
    }
    if !(x1 - x0 < max as f32 && y1 - y0 < max as f32) || !(libm::fabsf(x0) < 1e6 && libm::fabsf(y0) < 1e6) {
        return None;
    }
    let (left, top) = (floor(x0) as i32 - 1, floor(y0) as i32 - 1);
    let (w, h) = (ceil(x1) as i32 - left + 2, ceil(y1) as i32 - top + 2);
    let mut r = Raster::new(w as usize, h as usize);
    for c in polys {
        for i in 0..c.len() {
            let (a, b) = (c[i], c[(i + 1) % c.len()]);
            r.line(Pt { x: a.0 - left as f32, y: a.1 - top as f32 }, Pt { x: b.0 - left as f32, y: b.1 - top as f32 });
        }
    }
    let gamma = core::array::from_fn(|i| i as u8);
    Some(Bitmap { left, top, w, h, data: r.finish(&gamma) })
}

/// Bir glifi `px` boyutunda, `sub` (0..1) piksel altı yatay kaymayla çizer.
pub fn rasterize(face: &Face, gid: u16, px: f32, sub: f32, slant: f32, gamma: &[u8; 256]) -> Option<Bitmap> {
    let s = face.scale(px);
    let mut contours = Vec::new();
    face.outline(gid, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut contours);
    if contours.is_empty() {
        return None;
    }
    // Piksel uzayına çevir (y aşağı) ve sınır kutusunu bul
    let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for c in contours.iter_mut() {
        for p in c.iter_mut() {
            let y = -p.y * s;
            p.x = p.x * s + sub - y * slant;
            p.y = y;
            minx = minx.min(p.x);
            maxx = maxx.max(p.x);
            miny = miny.min(p.y);
            maxy = maxy.max(p.y);
        }
    }
    let left = floor(minx) as i32 - 1;
    let top = floor(miny) as i32 - 1;
    let w = (ceil(maxx) as i32 - left + 2).max(1);
    let h = (ceil(maxy) as i32 - top + 2).max(1);
    if w > 512 || h > 512 {
        return None;
    }
    let mut r = Raster::new(w as usize, h as usize);
    for c in &contours {
        for i in 0..c.len() {
            let a = c[i];
            let b = c[(i + 1) % c.len()];
            r.line(
                Pt { x: a.x - left as f32, y: a.y - top as f32 },
                Pt { x: b.x - left as f32, y: b.y - top as f32 },
            );
        }
    }
    Some(Bitmap { left, top, w, h, data: r.finish(gamma) })
}
