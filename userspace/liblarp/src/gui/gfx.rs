//! Çizim katmanı: dikdörtgenler, piksel tamponları ve temel şekiller.
//!
//! Tüm renkler 0xRRGGBB biçimindedir. Her `Canvas` bir kırpma dikdörtgeni
//! taşır; çizimler onun dışına taşmaz (birleştirici yalnızca hasarlı
//! bölgeleri yeniden çizer). Kullanıcı alanı yazılım kayan noktası kullandığından
//! şekiller tamsayı aritmetiğiyle ve alt örneklemeyle yumuşatılır.

use alloc::string::String;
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

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Font {
    /// Orantılı arayüz yazısı (TrueType; yüklenemezse eşaralıklı bitmap)
    Regular,
    Bold,
    Large,
    /// İtalik (eğik çizilmiş düz yazı)
    Italic,
    /// Eşaralıklı (terminal, düzenleyici, metin kutuları)
    Mono,
    MonoBold,
}

impl Font {
    fn params(self) -> (FontWeight, RasterHeight) {
        match self {
            Font::Regular | Font::Mono | Font::Italic => (FontWeight::Regular, RasterHeight::Size16),
            Font::Bold | Font::MonoBold => (FontWeight::Bold, RasterHeight::Size16),
            Font::Large => (FontWeight::Regular, RasterHeight::Size24),
        }
    }

    /// Eşaralıklı karakter genişliği (orantılı yazılarda ortalama değil, bitmap genişliği)
    pub fn char_w(self) -> i32 {
        let (w, h) = self.params();
        get_raster_width(w, h) as i32
    }

    pub fn height(self) -> i32 {
        self.params().1.val() as i32
    }

    /// TrueType ile mi çiziliyor
    fn proportional(self) -> bool {
        !matches!(self, Font::Mono | Font::MonoBold) && ttf_faces().is_some()
    }

    /// (yüz sırası, piksel boyu, eğiklik)
    fn ttf_params(self) -> (usize, f32, f32) {
        match self {
            Font::Bold => (1, 13.0, 0.0),
            Font::Large => (0, 20.0, 0.0),
            Font::Italic => (0, 13.0, 0.2),
            _ => (0, 13.0, 0.0),
        }
    }

    pub fn width(self, s: &str) -> i32 {
        if !self.proportional() {
            return s.chars().count() as i32 * self.char_w();
        }
        let mut pen = 0i32;
        let mut prev: Option<char> = None;
        for ch in s.chars() {
            pen += ttf_advance(self, prev, ch);
            prev = Some(ch);
        }
        (pen + 32) >> 6
    }
}

// ─────────────────────────────── TrueType ───────────────────────────────

const FONT_FILES: [&str; 2] = ["/usr/share/fonts/DejaVuSans.ttf", "/usr/share/fonts/DejaVuSans-Bold.ttf"];

struct TtfState {
    loaded: bool,
    faces: Option<[super::ttf::Face; 2]>,
    /// (karakter, yazı tipi) → (glif, ilerleme 26.6)
    cache: alloc::collections::BTreeMap<(char, Font), (super::ttf::Bitmap, i32)>,
}

static TTF: Global<TtfState> =
    Global(core::cell::UnsafeCell::new(TtfState { loaded: false, faces: None, cache: alloc::collections::BTreeMap::new() }));

fn ttf_state() -> &'static mut TtfState {
    let st = unsafe { &mut *TTF.0.get() };
    if !st.loaded {
        st.loaded = true;
        let load = |p: &str| crate::fs::read(p).ok().and_then(super::ttf::Face::parse);
        if let (Some(a), Some(b)) = (load(FONT_FILES[0]), load(FONT_FILES[1])) {
            st.faces = Some([a, b]);
        }
    }
    st
}

fn ttf_faces() -> Option<&'static [super::ttf::Face; 2]> {
    ttf_state().faces.as_ref()
}

/// Glif ve ilerlemesi (1/64 piksel), önbellekli
fn ttf_glyph(font: Font, ch: char) -> &'static (super::ttf::Bitmap, i32) {
    let st = ttf_state();
    if !st.cache.contains_key(&(ch, font)) {
        let (fi, px, skew) = font.ttf_params();
        let face = &st.faces.as_ref().unwrap()[fi];
        let mut g = face.glyph_index(ch);
        let ch2 = if g == 0 { super::glyphs::substitute(ch).unwrap_or(ch) } else { ch };
        if g == 0 {
            g = face.glyph_index(ch2);
        }
        let bm = face.render(g, px, skew, 0.0);
        let adv = (face.advance(g) as f32 * px * 64.0 / face.units_per_em as f32 + 0.5) as i32;
        st.cache.insert((ch, font), (bm, adv));
    }
    st.cache.get(&(ch, font)).unwrap()
}

/// `prev`'den sonra gelen `ch`'nin ilerlemesi (aralık düzeltmesi dahil, 1/64 px)
fn ttf_advance(font: Font, prev: Option<char>, ch: char) -> i32 {
    let adv = ttf_glyph(font, ch).1;
    let Some(p) = prev else { return adv };
    let (fi, px, _) = font.ttf_params();
    let face = &ttf_faces().unwrap()[fi];
    let k = face.kerning(face.glyph_index(p), face.glyph_index(ch));
    adv + (k as f32 * px * 64.0 / face.units_per_em as f32) as i32
}

/// Fontta olmayan çizim karakterleri (kutu çizgileri, bloklar, oklar) için
/// hesaplanmış kaplama maskelerinin önbelleği.
struct SynthCache {
    items: Vec<(char, Font, Vec<u8>)>,
}

struct Global<T>(core::cell::UnsafeCell<T>);
// Süreç tek iş parçacıklıdır.
unsafe impl<T> Sync for Global<T> {}

static SYNTH: Global<SynthCache> = Global(core::cell::UnsafeCell::new(SynthCache { items: Vec::new() }));

fn synth_mask(ch: char, font: Font) -> Option<&'static [u8]> {
    let cache = unsafe { &mut *SYNTH.0.get() };
    if let Some(i) = cache.items.iter().position(|(c, f, _)| *c == ch && *f == font) {
        return Some(&cache.items[i].2);
    }
    let shape = super::glyphs::synth(ch)?;
    let (w, h) = (font.char_w() as usize, font.height() as usize);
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

    /// Tek karakter çizer; genişliğini döner.
    pub fn glyph(&mut self, x: i32, y: i32, ch: char, c: u32, font: Font) -> i32 {
        if font.proportional() {
            let (bm, adv) = ttf_glyph(font, ch);
            self.ttf_draw(x, y, bm, c, font);
            return (adv + 32) >> 6;
        }
        let cw = font.char_w();
        if ch == ' ' {
            return cw;
        }
        if !Rect::new(x, y, cw, font.height()).intersects(&self.clip) {
            return cw;
        }
        let ch = super::glyphs::substitute(ch).unwrap_or(ch);
        let (wt, sz) = font.params();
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
                if let Some(m) = synth_mask(ch, font) {
                    let h = font.height();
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

    /// TrueType glifini `y` satırının (yazı yüksekliği içinde ortalanmış) taban çizgisine çizer
    fn ttf_draw(&mut self, x: i32, y: i32, bm: &super::ttf::Bitmap, c: u32, font: Font) {
        if bm.w == 0 {
            return;
        }
        let (_, px, _) = font.ttf_params();
        // Taban çizgisi: büyük harf yüksekliği satırın ortasına gelecek biçimde
        let base = y + (font.height() as f32 * 0.5 + px * 0.36 + 0.5) as i32;
        let (ox, oy) = (x + bm.left, base + bm.top);
        let r = Rect::new(ox, oy, bm.w as i32, bm.h as i32).intersect(&self.clip);
        for py in r.y..r.bottom() {
            let row = ((py - oy) as usize) * bm.w;
            for px_ in r.x..r.right() {
                let a = bm.alpha[row + (px_ - ox) as usize];
                if a != 0 {
                    self.blend_px(px_, py, c, a as u32);
                }
            }
        }
    }

    /// Metin çizer; genişliği döner.
    pub fn text(&mut self, x: i32, y: i32, s: &str, c: u32, font: Font) -> i32 {
        if font.proportional() {
            let mut pen = x << 6;
            let mut prev = None;
            for ch in s.chars() {
                if (pen >> 6) >= self.clip.right() {
                    break;
                }
                pen += ttf_advance(font, prev, ch) - ttf_glyph(font, ch).1;
                let (bm, adv) = ttf_glyph(font, ch);
                if ch != ' ' {
                    self.ttf_draw((pen + 32) >> 6, y, bm, c, font);
                }
                pen += adv;
                prev = Some(ch);
            }
            return ((pen + 32) >> 6) - x;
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
        if font.proportional() {
            if font.width(s) <= max_w {
                return self.text(x, y, s, c, font);
            }
            let ell = font.width("…");
            let mut cut = String::new();
            for ch in s.chars() {
                cut.push(ch);
                if font.width(&cut) + ell > max_w {
                    cut.pop();
                    break;
                }
            }
            cut.push('…');
            return self.text(x, y, &cut, c, font);
        }
        let cw = font.char_w();
        let max_chars = (max_w / cw).max(0) as usize;
        let n = s.chars().count();
        if n <= max_chars {
            return self.text(x, y, s, c, font);
        }
        if max_chars == 0 {
            return 0;
        }
        let mut cx = x;
        for ch in s.chars().take(max_chars - 1) {
            cx += self.glyph(cx, y, ch, c, font);
        }
        cx += self.glyph(cx, y, '…', c, font);
        cx - x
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
