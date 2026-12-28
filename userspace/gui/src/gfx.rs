//! Çizim katmanı: dikdörtgenler, piksel tamponları ve temel şekiller.
//!
//! Tüm renkler 0xRRGGBB biçimindedir. Her `Canvas` bir kırpma dikdörtgeni
//! taşır; çizimler onun dışına taşmaz (birleştirici yalnızca hasarlı
//! bölgeleri yeniden çizer). Şekiller tamsayı aritmetiğiyle ve alt
//! örneklemeyle yumuşatılır; orantılı yazı [`crate::text`] ile çizilir.

use alloc::vec;
use alloc::vec::Vec;

use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster, get_raster_width};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        !self.intersect(o).is_empty()
    }

    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = self.right().max(o.right());
        let y1 = self.bottom().max(o.bottom());
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.right() && py < self.bottom()
    }

    pub fn inset(&self, d: i32) -> Rect {
        Rect::new(self.x + d, self.y + d, self.w - 2 * d, self.h - 2 * d)
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    pub fn area(&self) -> i64 {
        if self.is_empty() { 0 } else { self.w as i64 * self.h as i64 }
    }
}

/// İki rengi karıştırır: `t` = 0 → `a`, 255 → `b`.
#[inline]
pub fn mix(a: u32, b: u32, t: u32) -> u32 {
    if t == 0 {
        return a;
    }
    if t >= 255 {
        return b;
    }
    let inv = 255 - t;
    let rb = ((a & 0xFF00FF) * inv + (b & 0xFF00FF) * t) >> 8;
    let g = ((a & 0x00FF00) * inv + (b & 0x00FF00) * t) >> 8;
    (rb & 0xFF00FF) | (g & 0x00FF00)
}

// ─────────────────────────────── Yazı tipleri ───────────────────────────────

/// Orantılı yazı tipinin biçemi
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Style {
    Regular = 0,
    Bold = 1,
    Italic = 2,
    BoldItalic = 3,
}

/// Yazı tipi. Orantılı olanlar `/usr/share/fonts` altındaki TrueType
/// dosyalarıyla kendi çizicimizle çizilir (dosya yoksa eşaralıklı bitmap
/// yazı tipine düşülür); `Mono*` her zaman eşaralıklı bitmaptir (terminal).
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Font {
    Regular,
    Bold,
    Italic,
    Small,
    SmallBold,
    Large,
    LargeBold,
    Huge,
    Mono,
    MonoBold,
    /// Belirli biçem ve piksel boyutu
    Px(Style, u8),
}

impl Font {
    /// Orantılı yazı tipiyse (biçem, piksel boyutu)
    pub fn ttf(self) -> Option<(Style, u8)> {
        Some(match self {
            Font::Regular => (Style::Regular, 15),
            Font::Bold => (Style::Bold, 15),
            Font::Italic => (Style::Italic, 15),
            Font::Small => (Style::Regular, 13),
            Font::SmallBold => (Style::Bold, 13),
            Font::Large => (Style::Regular, 19),
            Font::LargeBold => (Style::Bold, 22),
            Font::Huge => (Style::Bold, 44),
            Font::Px(st, px) => (st, px.max(6)),
            Font::Mono | Font::MonoBold => return None,
        })
    }

    /// Bitmap karşılığı (eşaralıklı ya da yedek)
    fn params(self) -> (FontWeight, RasterHeight) {
        let (bold, big) = match self {
            Font::Mono => (false, false),
            Font::MonoBold => (true, false),
            f => {
                let (st, px) = f.ttf().unwrap();
                (matches!(st, Style::Bold | Style::BoldItalic), px >= 20)
            }
        };
        (
            if bold { FontWeight::Bold } else { FontWeight::Regular },
            if big { RasterHeight::Size24 } else { RasterHeight::Size16 },
        )
    }

    /// Bitmap karşılığının karakter genişliği
    pub(crate) fn bitmap_w(self) -> i32 {
        let (w, h) = self.params();
        get_raster_width(w, h) as i32
    }

    /// Eşaralıklı yazı tiplerinde hücre genişliği; orantılılarda ortalama
    /// karakter genişliği.
    pub fn char_w(self) -> i32 {
        if let Some((st, px)) = self.ttf() {
            if let Some(w) = crate::text::advance_of(st, px, 'n') {
                return (w + 0.5) as i32;
            }
        }
        let (w, h) = self.params();
        get_raster_width(w, h) as i32
    }

    /// Satır yüksekliği
    pub fn height(self) -> i32 {
        if let Some((st, px)) = self.ttf() {
            if let Some(h) = crate::text::line_height(st, px) {
                return h;
            }
        }
        self.params().1.val() as i32
    }

    /// Metnin piksel genişliği
    pub fn width(self, s: &str) -> i32 {
        if let Some((st, px)) = self.ttf() {
            if let Some(w) = crate::text::measure(st, px, s) {
                return ceil_i(w);
            }
        }
        s.chars().count() as i32 * self.char_w()
    }

    /// `x` piksel konumuna en yakın karakter sınırının (karakter sayısı
    /// olarak) indeksi
    pub fn hit(self, s: &str, x: i32) -> usize {
        let mut best = 0;
        let mut prev = 0;
        for (i, (bi, ch)) in s.char_indices().enumerate() {
            let w = self.width(&s[..bi + ch.len_utf8()]);
            if x < (prev + w) / 2 {
                return i;
            }
            prev = w;
            best = i + 1;
        }
        best
    }
}

fn ceil_i(v: f32) -> i32 {
    let i = v as i32;
    if (i as f32) < v { i + 1 } else { i }
}

/// Fontta olmayan çizim karakterleri (kutu çizgileri, bloklar, oklar) için
/// hesaplanmış kaplama maskelerinin önbelleği.
struct SynthCache {
    items: Vec<(char, Font, Vec<u8>)>,
}

struct Global<T>(core::cell::UnsafeCell<T>);
// Süreç tek iş parçacıklıdır.
unsafe impl<T> Sync for Global<T> {}

#[cfg(not(test))]
static SYNTH: Global<SynthCache> = Global(core::cell::UnsafeCell::new(SynthCache { items: Vec::new() }));
#[cfg(test)]
std::thread_local!(static SYNTH: &'static Global<SynthCache> = std::boxed::Box::leak(std::boxed::Box::new(Global(core::cell::UnsafeCell::new(SynthCache { items: Vec::new() })))));

fn synth_mask(ch: char, font: Font, w: i32, h: i32) -> Option<&'static [u8]> {
    #[cfg(test)]
    let cache = unsafe { &mut *SYNTH.with(|s| s.0.get()) };
    #[cfg(not(test))]
    let cache = unsafe { &mut *SYNTH.0.get() };
    if let Some(i) = cache.items.iter().position(|(c, f, _)| *c == ch && *f == font) {
        return Some(&cache.items[i].2);
    }
    let shape = crate::glyphs::synth(ch)?;
    let (w, h) = (w as usize, h as usize);
    let mut m = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            m[y * w + x] = shape.coverage(x, y, w, h, h);
        }
    }
    cache.items.push((ch, font, m));
    Some(&cache.items.last().unwrap().2)
}

// ─────────────────────────────── Piksel tamponu ───────────────────────────────

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
    pub clip: Rect,
}

impl Canvas {
    pub fn new(w: i32, h: i32, fill: u32) -> Canvas {
        let (w, h) = (w.max(1), h.max(1));
        Canvas { w, h, px: vec![fill; (w * h) as usize], clip: Rect::new(0, 0, w, h) }
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    pub fn resize(&mut self, w: i32, h: i32, fill: u32) {
        let (w, h) = (w.max(1), h.max(1));
        if w == self.w && h == self.h {
            return;
        }
        self.w = w;
        self.h = h;
        self.px.clear();
        self.px.resize((w * h) as usize, fill);
        self.clip = self.bounds();
    }

    pub fn set_clip(&mut self, r: Rect) {
        self.clip = r.intersect(&self.bounds());
    }

    pub fn reset_clip(&mut self) {
        self.clip = self.bounds();
    }

    #[inline]
    fn idx(&self, x: i32, y: i32) -> usize {
        (y * self.w + x) as usize
    }

    /// Kırpmaya uyan tek pikseli `a` (0-255) oranında boyar.
    #[inline]
    pub fn blend_px(&mut self, x: i32, y: i32, c: u32, a: u32) {
        if a == 0 || !self.clip.contains(x, y) {
            return;
        }
        let i = self.idx(x, y);
        self.px[i] = mix(self.px[i], c, a);
    }

    pub fn fill(&mut self, r: Rect, c: u32) {
        let r = r.intersect(&self.clip);
        if r.is_empty() {
            return;
        }
        for y in r.y..r.bottom() {
            let i = self.idx(r.x, y);
            self.px[i..i + r.w as usize].fill(c);
        }
    }

    /// Yarı saydam doldurma.
    pub fn blend(&mut self, r: Rect, c: u32, a: u32) {
        if a >= 255 {
            return self.fill(r, c);
        }
        let r = r.intersect(&self.clip);
        if r.is_empty() || a == 0 {
            return;
        }
        for y in r.y..r.bottom() {
            let i = self.idx(r.x, y);
            for p in &mut self.px[i..i + r.w as usize] {
                *p = mix(*p, c, a);
            }
        }
    }

    /// Dikey renk geçişi.
    pub fn gradient_v(&mut self, r: Rect, top: u32, bottom: u32) {
        let cr = r.intersect(&self.clip);
        if cr.is_empty() {
            return;
        }
        for y in cr.y..cr.bottom() {
            let t = ((y - r.y) * 255 / r.h.max(1)) as u32;
            let c = mix(top, bottom, t);
            let i = self.idx(cr.x, y);
            self.px[i..i + cr.w as usize].fill(c);
        }
    }

    pub fn hline(&mut self, x: i32, y: i32, w: i32, c: u32) {
        self.fill(Rect::new(x, y, w, 1), c);
    }

    pub fn vline(&mut self, x: i32, y: i32, h: i32, c: u32) {
        self.fill(Rect::new(x, y, 1, h), c);
    }

    pub fn outline(&mut self, r: Rect, c: u32) {
        self.hline(r.x, r.y, r.w, c);
        self.hline(r.x, r.bottom() - 1, r.w, c);
        self.vline(r.x, r.y, r.h, c);
        self.vline(r.right() - 1, r.y, r.h, c);
    }

    /// Köşeleri yuvarlatılmış, kenarları yumuşatılmış dikdörtgen.
    pub fn round_rect(&mut self, r: Rect, radius: i32, c: u32) {
        self.round_rect_alpha(r, radius, c, 255);
    }

    pub fn round_rect_alpha(&mut self, r: Rect, radius: i32, c: u32, alpha: u32) {
        let rad = radius.min(r.w / 2).min(r.h / 2).max(0);
        if rad == 0 {
            return self.blend(r, c, alpha);
        }
        // Orta bantlar
        self.blend(Rect::new(r.x, r.y + rad, r.w, r.h - 2 * rad), c, alpha);
        self.blend(Rect::new(r.x + rad, r.y, r.w - 2 * rad, rad), c, alpha);
        self.blend(Rect::new(r.x + rad, r.bottom() - rad, r.w - 2 * rad, rad), c, alpha);
        // Köşeler: 4×4 alt örnekleme
        let cl = self.clip;
        let corners = [
            (r.x, r.y, false, false),
            (r.right() - rad, r.y, true, false),
            (r.x, r.bottom() - rad, false, true),
            (r.right() - rad, r.bottom() - rad, true, true),
        ];
        for (cx, cy, fx, fy) in corners {
            if !Rect::new(cx, cy, rad, rad).intersects(&cl) {
                continue;
            }
            for dy in 0..rad {
                for dx in 0..rad {
                    // Köşe karesinde merkeze göre konum (sol üst yönünde)
                    let lx = if fx { dx } else { rad - 1 - dx };
                    let ly = if fy { dy } else { rad - 1 - dy };
                    let cov = corner_coverage(lx, ly, rad);
                    if cov > 0 {
                        self.blend_px(cx + dx, cy + dy, c, cov * alpha / 255);
                    }
                }
            }
        }
    }

    /// Kenarı yumuşatılmış daire (merkez ve yarıçap piksel).
    pub fn circle(&mut self, cx: i32, cy: i32, r: i32, c: u32) {
        let box_ = Rect::new(cx - r, cy - r, 2 * r, 2 * r);
        let cr = box_.intersect(&self.clip);
        for y in cr.y..cr.bottom() {
            for x in cr.x..cr.right() {
                let mut n = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        // 1/8 piksel birimiyle merkeze uzaklık
                        let px = (x - cx) * 8 + sx * 2 + 1;
                        let py = (y - cy) * 8 + sy * 2 + 1;
                        if px * px + py * py <= r * r * 64 {
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    self.blend_px(x, y, c, (n * 255 / 16) as u32);
                }
            }
        }
    }

    /// Kalınlığı `w` piksel olan, uçları yuvarlak yumuşak çizgi.
    /// Koordinatlar 1/4 piksel birimindedir (ince ikon çizimleri için).
    pub fn line_q(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, w4: i32, c: u32) {
        let pad = w4 / 4 + 2;
        let bx = Rect::new(
            x0.min(x1) / 4 - pad,
            y0.min(y1) / 4 - pad,
            (x0.max(x1) - x0.min(x1)) / 4 + 2 * pad,
            (y0.max(y1) - y0.min(y1)) / 4 + 2 * pad,
        )
        .intersect(&self.clip);
        let (dx, dy) = ((x1 - x0) as i64, (y1 - y0) as i64);
        let len2 = dx * dx + dy * dy;
        let half2 = (w4 as i64 * w4 as i64) * 4; // (w4/2 * 4)^2 alt örnek biriminde: ölçek 4 → 16
        for y in bx.y..bx.bottom() {
            for x in bx.x..bx.right() {
                let mut n = 0;
                for sy in 0..2 {
                    for sx in 0..2 {
                        // Alt örnek konumu 1/16 piksel biriminde
                        let px = (x * 16 + sx * 8 + 4) as i64;
                        let py = (y * 16 + sy * 8 + 4) as i64;
                        let (ax, ay) = (x0 as i64 * 4, y0 as i64 * 4);
                        let (ux, uy) = (dx * 4, dy * 4);
                        let t_num = ((px - ax) * ux + (py - ay) * uy).clamp(0, len2 * 16);
                        let (qx, qy) = if len2 == 0 {
                            (ax, ay)
                        } else {
                            (ax + ux * t_num / (len2 * 16), ay + uy * t_num / (len2 * 16))
                        };
                        let (ex, ey) = (px - qx, py - qy);
                        if ex * ex + ey * ey <= half2 {
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    self.blend_px(x, y, c, n * 255 / 4);
                }
            }
        }
    }

    /// Piksel koordinatlı çizgi.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, w: i32, c: u32) {
        self.line_q(x0 * 4 + 2, y0 * 4 + 2, x1 * 4 + 2, y1 * 4 + 2, w * 4, c);
    }

    /// Başka bir tamponun (sx, sy) konumundan `dst` dikdörtgenine kopyalar.
    pub fn blit(&mut self, src: &Canvas, sx: i32, sy: i32, dst: Rect) {
        let d = dst.intersect(&self.clip);
        if d.is_empty() {
            return;
        }
        let (ox, oy) = (sx + d.x - dst.x, sy + d.y - dst.y);
        let s = Rect::new(ox, oy, d.w, d.h).intersect(&src.bounds());
        if s.is_empty() {
            return;
        }
        let (dx, dy) = (d.x + s.x - ox, d.y + s.y - oy);
        for row in 0..s.h {
            let si = src.idx(s.x, s.y + row);
            let di = self.idx(dx, dy + row);
            self.px[di..di + s.w as usize].copy_from_slice(&src.px[si..si + s.w as usize]);
        }
    }

    // ─────────────────────────── Metin ───────────────────────────

    /// Tek karakteri eşaralıklı bitmap yazı tipiyle çizer; genişliğini döner.
    pub fn glyph(&mut self, x: i32, y: i32, ch: char, c: u32, font: Font) -> i32 {
        let (wt, sz) = font.params();
        let cw = get_raster_width(wt, sz) as i32;
        if ch == ' ' {
            return cw;
        }
        if !Rect::new(x, y, cw, sz.val() as i32).intersects(&self.clip) {
            return cw;
        }
        let ch = crate::glyphs::substitute(ch).unwrap_or(ch);
        match get_raster(ch, wt, sz) {
            Some(g) => {
                for (gy, row) in g.rows().enumerate() {
                    for (gx, &a) in row.iter().enumerate() {
                        if a != 0 {
                            self.blend_px(x + gx as i32, y + gy as i32, c, a as u32);
                        }
                    }
                }
            }
            None => {
                let bfont = if sz == RasterHeight::Size24 { Font::LargeBold } else { Font::Mono };
                if let Some(m) = synth_mask(ch, bfont, cw, sz.val() as i32) {
                    let h = sz.val() as i32;
                    for gy in 0..h {
                        for gx in 0..cw {
                            let a = m[(gy * cw + gx) as usize];
                            if a != 0 {
                                self.blend_px(x + gx, y + gy, c, a as u32);
                            }
                        }
                    }
                } else if let Some(g) = get_raster('?', wt, sz) {
                    for (gy, row) in g.rows().enumerate() {
                        for (gx, &a) in row.iter().enumerate() {
                            self.blend_px(x + gx as i32, y + gy as i32, c, a as u32);
                        }
                    }
                }
            }
        }
        cw
    }

    /// 0-255 kaplama maskesini `c` rengiyle karıştırır.
    pub fn mask(&mut self, x: i32, y: i32, w: i32, h: i32, m: &[u8], c: u32) {
        self.mask_alpha(x, y, w, h, m, c, 255);
    }

    /// [`Canvas::mask`], ayrıca `alpha` saydamlığıyla.
    #[allow(clippy::too_many_arguments)]
    pub fn mask_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, m: &[u8], c: u32, alpha: u32) {
        let r = Rect::new(x, y, w, h).intersect(&self.clip);
        if r.is_empty() {
            return;
        }
        for py in r.y..r.bottom() {
            let row = ((py - y) * w) as usize;
            let di = (py * self.w) as usize;
            for px in r.x..r.right() {
                let mut a = m[row + (px - x) as usize] as u32;
                if alpha < 255 {
                    a = a * alpha / 255;
                }
                if a == 0 {
                    continue;
                }
                let d = &mut self.px[di + px as usize];
                *d = if a >= 255 { c } else { mix(*d, c, a) };
            }
        }
    }

    /// Metin çizer (`y` satırın üstü); genişliği döner.
    pub fn text(&mut self, x: i32, y: i32, s: &str, c: u32, font: Font) -> i32 {
        if let Some((st, px)) = font.ttf() {
            if let Some(w) = crate::text::draw(self, x, y, s, c, st, px, font.height()) {
                return w;
            }
        }
        let mut cx = x;
        for ch in s.chars() {
            if cx >= self.clip.right() {
                break;
            }
            cx += self.glyph(cx, y, ch, c, font);
        }
        cx - x
    }

    /// En fazla `max_w` genişliğe sığdırarak (gerekirse "…" ile) çizer.
    pub fn text_fit(&mut self, x: i32, y: i32, s: &str, c: u32, font: Font, max_w: i32) -> i32 {
        if font.width(s) <= max_w {
            return self.text(x, y, s, c, font);
        }
        let ell = font.width("…");
        if max_w < ell {
            return 0;
        }
        // En uzun sığan öneki ikili aramayla bul
        let ends: Vec<usize> = s.char_indices().map(|(i, ch)| i + ch.len_utf8()).collect();
        let prefix = |k: usize| if k == 0 { "" } else { &s[..ends[k - 1]] };
        let (mut lo, mut hi) = (0usize, ends.len());
        while lo < hi {
            let m = (lo + hi).div_ceil(2);
            if font.width(prefix(m)) + ell <= max_w {
                lo = m;
            } else {
                hi = m - 1;
            }
        }
        let cut = prefix(lo).len();
        let mut t = alloc::string::String::from(s[..cut].trim_end());
        t.push('…');
        self.text(x, y, &t, c, font)
    }

    /// Metni `max_w` genişliğinde sözcük sınırlarından satırlara böler ve
    /// çizer; kullanılan yüksekliği döner.
    pub fn text_wrap(&mut self, x: i32, y: i32, s: &str, c: u32, font: Font, max_w: i32) -> i32 {
        let lines = wrap(s, font, max_w);
        let lh = font.height();
        for (i, l) in lines.iter().enumerate() {
            self.text(x, y + i as i32 * lh, l, c, font);
        }
        lines.len() as i32 * lh
    }

    /// Dikdörtgen içinde ortalanmış metin.
    pub fn text_center(&mut self, r: Rect, s: &str, c: u32, font: Font) {
        let w = font.width(s).min(r.w);
        let x = r.x + (r.w - w) / 2;
        let y = r.y + (r.h - font.height()) / 2;
        self.text_fit(x, y, s, c, font, r.w);
    }
}

/// Yarıçapı `r` olan çeyrek dairenin (lx, ly) pikselindeki kaplaması (0-255).
/// (0,0) köşenin iç tarafı, (r-1, r-1) dış köşedir.
fn corner_coverage(lx: i32, ly: i32, r: i32) -> u32 {
    let mut n = 0;
    for sy in 0..4 {
        for sx in 0..4 {
            // Daire merkezi (0,0) noktasında; 1/8 piksel biriminde
            let px = lx * 8 + sx * 2 + 1;
            let py = ly * 8 + sy * 2 + 1;
            if px * px + py * py <= r * r * 64 {
                n += 1;
            }
        }
    }
    n * 255 / 16
}

/// Yuvarlak köşeli bir alanın alt köşelerinde, `dy` satırında soldan/sağdan
/// kaç pikselin dışarıda kaldığını hesaplar (pencere içeriğini maskelemek için).
pub fn corner_inset(dy_from_edge: i32, r: i32) -> i32 {
    if dy_from_edge >= r {
        return 0;
    }
    let ly = r - 1 - dy_from_edge;
    let mut lx = 0;
    while lx < r && corner_coverage(lx, ly, r) > 127 {
        lx += 1;
    }
    r - lx
}

/// Metni sözcük sınırlarından `max_w` genişliğinde satırlara böler (açık
/// satır sonları korunur; tek başına sığmayan sözcük karakterden bölünür).
pub fn wrap(s: &str, font: Font, max_w: i32) -> Vec<alloc::string::String> {
    use alloc::string::String;
    let mut out = Vec::new();
    for para in s.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let cand = if line.is_empty() { String::from(word) } else { alloc::format!("{line} {word}") };
            if font.width(&cand) <= max_w || line.is_empty() && font.width(word) <= max_w {
                line = cand;
                continue;
            }
            if !line.is_empty() {
                out.push(core::mem::take(&mut line));
            }
            // Sözcük tek başına sığmıyorsa karakterden böl
            let mut cur = String::new();
            for ch in word.chars() {
                cur.push(ch);
                if font.width(&cur) > max_w && cur.chars().count() > 1 {
                    cur.pop();
                    out.push(core::mem::take(&mut cur));
                    cur.push(ch);
                }
            }
            line = cur;
        }
        out.push(line);
    }
    out
}
