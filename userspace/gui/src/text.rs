//! Orantılı yazı: TrueType yazı tiplerini yükler, metni yerleştirir
//! (ilerleme + karakter aralığı ayarı) ve önbellekli glif bitmapleriyle çizer.
//!
//! Yazı tipleri ilk kullanımda `/usr/share/fonts` dizininden okunur: arayüz
//! Instrument Sans, web sayfaları ([`Type`]) Liberation ailesini kullanır. Bir biçemin dosyası yoksa en yakını kullanılır
//! (italik yoksa düz yazı eğiltilir); hiçbiri yoksa çağıran eşaralıklı
//! bitmap yazı tipine düşer. Yazı tipinde olmayan karakterler (oklar, kutu
//! çizgileri…) bitmap yazı tipinden alınır.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::gfx::{Canvas, Font, Style};
use crate::ttf::{self, Bitmap, Face};

/// Her ailenin dört dosyası `Style` sırasındadır; olmayan dosya boştur.
const FILES: [&str; COUNT] = [
    "InstrumentSans-Regular.ttf",
    "InstrumentSans-Bold.ttf",
    "InstrumentSans-Italic.ttf",
    "InstrumentSans-BoldItalic.ttf",
    "LiberationSans-Regular.ttf",
    "LiberationSans-Bold.ttf",
    "LiberationSans-Italic.ttf",
    "LiberationSans-BoldItalic.ttf",
    "LiberationSerif-Regular.ttf",
    "LiberationSerif-Bold.ttf",
    "LiberationSerif-Italic.ttf",
    "LiberationSerif-BoldItalic.ttf",
    "LiberationMono-Regular.ttf",
    "LiberationMono-Bold.ttf",
    "",
    "",
    "DejaVuSans.ttf",
    "",
    "",
    "",
];
const COUNT: usize = 20;

/// Yazı tipi ailesi; değeri `FILES` içindeki yeridir.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    /// Arayüz yazısı (Instrument Sans)
    Ui = 0,
    Sans = 4,
    Serif = 8,
    Mono = 12,
    /// Başka yazı tiplerinde olmayan karakterler (simgeler, Yunanca, Kiril…)
    Symbols = 16,
}

/// Piksel altı konum sayısı (yatay)
const SUBPX: f32 = 4.0;
/// Önbellekteki en fazla glif
const CACHE_MAX: usize = 3000;

struct State {
    tried: [bool; COUNT],
    faces: [Option<Face>; COUNT],
    /// (yüz + biçim bitleri, boyut × 8, glif, piksel altı konum)
    cache: BTreeMap<(u8, u16, u16, u8), Option<Bitmap>>,
    gamma: [u8; 256],
    /// Açık zemin üzerindeki koyu yazı için
    flat: [u8; 256],
}

struct Global<T>(core::cell::UnsafeCell<T>);
// Süreç tek iş parçacıklıdır (GUI döngüsü).
unsafe impl<T> Sync for Global<T> {}

#[cfg(not(test))]
static STATE: Global<Option<State>> = Global(core::cell::UnsafeCell::new(None));
// Birim testleri paralel koşar: her iş parçacığının kendi önbelleği olur
#[cfg(test)]
std::thread_local!(static STATE: &'static Global<Option<State>> = std::boxed::Box::leak(std::boxed::Box::new(Global(core::cell::UnsafeCell::new(None)))));

fn state() -> &'static mut State {
    #[cfg(test)]
    let s = unsafe { &mut *STATE.with(|s| s.0.get()) };
    #[cfg(not(test))]
    let s = unsafe { &mut *STATE.0.get() };
    s.get_or_insert_with(|| {
        // Koyu zemin üzerinde açık renk yazı ince görünmesin diye kaplamayı
        // hafifçe kalınlaştıran gama eğrisi
        let mut gamma = [0u8; 256];
        for (i, g) in gamma.iter_mut().enumerate() {
            let v = libm::powf(i as f32 / 255.0, 0.80);
            *g = (v * 255.0 + 0.5) as u8;
        }
        let mut flat = [0u8; 256];
        for (i, g) in flat.iter_mut().enumerate() {
            *g = (libm::powf(i as f32 / 255.0, 0.92) * 255.0 + 0.5) as u8;
        }
        State { tried: [false; COUNT], faces: [const { None }; COUNT], cache: BTreeMap::new(), gamma, flat }
    })
}

/// Yazı tipi dosyası istendiğinde yüklenir; (yüz indeksi, eğiklik)
fn face_for(st: &mut State, family: Family, style: Style) -> Option<(usize, f32)> {
    let order: [(usize, f32); 4] = match style {
        Style::Regular => [(0, 0.0), (1, 0.0), (2, 0.0), (3, 0.0)],
        Style::Bold => [(1, 0.0), (0, 0.0), (3, 0.0), (2, 0.0)],
        Style::Italic => [(2, 0.0), (0, 0.2), (3, 0.0), (1, 0.2)],
        Style::BoldItalic => [(3, 0.0), (1, 0.2), (2, 0.0), (0, 0.2)],
    };
    for (i, slant) in order {
        let i = family as usize + i;
        if !st.tried[i] {
            st.tried[i] = true;
            if !FILES[i].is_empty() {
                st.faces[i] = larp::fs::read(&alloc::format!("/usr/share/fonts/{}", FILES[i])).ok().and_then(Face::parse);
            }
        }
        if st.faces[i].is_some() {
            return Some((i, slant));
        }
    }
    None
}

/// Yazı tipi dosyaları var mı
pub fn available() -> bool {
    face_for(state(), Family::Ui, Style::Regular).is_some()
}

pub fn line_height(style: Style, px: u8) -> Option<i32> {
    let st = state();
    let (fi, _) = face_for(st, Family::Ui, style)?;
    let f = st.faces[fi].as_ref()?;
    Some((f.line_height(px as f32) + 0.5) as i32)
}

fn ascent(f: &Face, px: u8) -> f32 {
    f.ascent * f.scale(px as f32)
}

/// Tek karakterin ilerlemesi (piksel)
pub fn advance_of(style: Style, px: u8, ch: char) -> Option<f32> {
    let st = state();
    let (fi, _) = face_for(st, Family::Ui, style)?;
    let f = st.faces[fi].as_mut()?;
    let g = f.glyph_id(ch);
    Some(f.advance(g) * f.scale(px as f32))
}

enum Item {
    Glyph(u16),
    /// Yazı tipinde yok: bitmap yazı tipinden
    Fallback(char),
}

/// Metni yerleştirir: her öğe için (öğe, kalem x konumu) çağırır; toplam
/// ilerlemeyi döner.
fn layout(f: &mut Face, px: u8, s: &str, fallback_w: f32, mut cb: impl FnMut(Item, f32)) -> f32 {
    let scale = f.scale(px as f32);
    let mut pen = 0.0f32;
    let mut prev: Option<u16> = None;
    for ch in s.chars() {
        let ch = if ch == '\t' { ' ' } else { ch };
        let g = f.glyph_id(ch);
        if g == 0 && !ch.is_whitespace() {
            cb(Item::Fallback(ch), pen);
            pen += fallback_w;
            prev = None;
            continue;
        }
        if let Some(p) = prev {
            pen += f.kern(p, g) * scale;
        }
        cb(Item::Glyph(g), pen);
        pen += f.advance(g) * scale;
        prev = Some(g);
    }
    pen
}

fn fallback_font(px: u8) -> Font {
    if px >= 20 { Font::LargeBold } else { Font::Mono }
}

fn fallback_w(px: u8) -> f32 {
    fallback_font(px).bitmap_w() as f32
}

/// Metnin genişliği (piksel, kesirli)
pub fn measure(style: Style, px: u8, s: &str) -> Option<f32> {
    let st = state();
    let (fi, _) = face_for(st, Family::Ui, style)?;
    let fw = fallback_w(px);
    let f = st.faces[fi].as_mut()?;
    Some(layout(f, px, s, fw, |_, _| {}))
}

/// Metni çizer (`y` satırın üstü, `line_h` satır yüksekliği); genişliği döner.
#[allow(clippy::too_many_arguments)]
pub fn draw(c: &mut Canvas, x: i32, y: i32, s: &str, color: u32, style: Style, px: u8, line_h: i32) -> Option<i32> {
    let st = state();
    let (fi, slant) = face_for(st, Family::Ui, style)?;
    let fw = fallback_w(px);
    // Yerleşimi önce topla (yüz ve önbellek ayrı ödünç alınır)
    let mut items: Vec<(Item, f32)> = Vec::with_capacity(s.len());
    let (total, asc) = {
        let f = st.faces[fi].as_mut()?;
        let asc = ascent(f, px);
        (layout(f, px, s, fw, |it, pen| items.push((it, pen))), asc)
    };
    let base = y + ((asc + 0.5) as i32);
    let clip = c.clip;
    let max_x = clip.right();
    for (it, pen) in items {
        let gx = x as f32 + pen;
        if gx as i32 > max_x {
            break;
        }
        match it {
            Item::Glyph(g) => {
                let ix = ttf::floor(gx);
                let sub = (((gx - ix) * SUBPX) as u8).min(SUBPX as u8 - 1);
                let key = (fi as u8 | (((slant != 0.0) as u8) << 5), px as u16 * 8, g, sub);
                if !st.cache.contains_key(&key) {
                    if st.cache.len() >= CACHE_MAX {
                        st.cache.clear();
                    }
                    let face = st.faces[fi].as_ref()?;
                    let bm = ttf::rasterize(face, g, px as f32, sub as f32 / SUBPX, slant, &st.gamma);
                    st.cache.insert(key, bm);
                }
                if let Some(Some(bm)) = st.cache.get(&key) {
                    c.mask(ix as i32 + bm.left, base + bm.top, bm.w, bm.h, &bm.data, color);
                }
            }
            Item::Fallback(ch) => {
                let ff = fallback_font(px);
                let fh = if px >= 20 { 24 } else { 16 };
                c.glyph(gx as i32, y + (line_h - fh) / 2, ch, color, ff);
            }
        }
    }
    Some((total + 0.999) as i32)
}

// ─────────────────────────────── Belge yazısı ───────────────────────────────

/// Web sayfalarındaki gibi serbest boyutlu yazı. Yazı tipinde olmayan
/// karakter sırayla [`Family::Symbols`]'tan ve bitmap yazı tipinden alınır.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Type {
    pub family: Family,
    pub style: Style,
    pub px: f32,
}

/// Yüz seçilmiş glif: (yüz, eğiklik, glif)
type Pick = Option<(usize, f32, u16)>;

impl Type {
    /// (taban çizgisinin üstü, altı, satır boşluğu); piksele yuvarlanır
    pub fn metrics(&self) -> (f32, f32, f32) {
        let st = state();
        let Some((fi, _)) = face_for(st, self.family, self.style) else { return (12.0, 4.0, 0.0) };
        let f = st.faces[fi].as_ref().unwrap();
        let k = f.scale(self.px);
        let round = |v: f32| ttf::floor(v + 0.5);
        (round(f.ascent * k), round(-f.descent * k), round(f.line_gap * k))
    }

    /// Glifleri kalem konumlarıyla dolaşır; toplam ilerlemeyi döner. `space`
    /// boşluklara, `letter` her karaktere eklenir.
    fn walk(&self, st: &mut State, s: &str, letter: f32, space: f32, mut cb: impl FnMut(&mut State, Pick, char, f32)) -> f32 {
        let main = face_for(st, self.family, self.style);
        let mut pen = 0.0f32;
        let mut prev: Option<(usize, u16)> = None;
        for ch in s.chars() {
            let ch = if matches!(ch, '\t' | '\n' | '\u{a0}' | '\u{202f}' | '\u{2007}') { ' ' } else { ch };
            let mut pick = None;
            if let Some((fi, slant)) = main {
                let g = st.faces[fi].as_mut().unwrap().glyph_id(ch);
                if g != 0 || ch == ' ' {
                    pick = Some((fi, slant, g));
                }
            }
            if pick.is_none()
                && let Some((fi, _)) = face_for(st, Family::Symbols, Style::Regular)
            {
                let g = st.faces[fi].as_mut().unwrap().glyph_id(ch);
                let slant = if matches!(self.style, Style::Italic | Style::BoldItalic) { 0.2 } else { 0.0 };
                pick = (g != 0).then_some((fi, slant, g));
            }
            let adv = match pick {
                Some((fi, _, g)) => {
                    let f = st.faces[fi].as_mut().unwrap();
                    let k = f.scale(self.px);
                    if let Some((_, p)) = prev.filter(|p| p.0 == fi && letter == 0.0) {
                        pen += f.kern(p, g) * k;
                    }
                    prev = Some((fi, g));
                    f.advance(g) * k
                }
                None => {
                    prev = None;
                    // Doğu Asya yazıları kare hücre kaplar
                    if ch as u32 >= 0x2e80 { self.px } else { self.px * 0.6 }
                }
            };
            cb(st, pick, ch, pen);
            pen += adv + letter + if ch == ' ' { space } else { 0.0 };
        }
        pen
    }

    pub fn width(&self, s: &str) -> f32 {
        self.walk(state(), s, 0.0, 0.0, |_, _, _, _| {})
    }

    /// Yazıyı `base` taban çizgisine çizer; `alpha` 0-255.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&self, c: &mut Canvas, x: f32, base: i32, s: &str, color: u32, alpha: u32, letter: f32, space: f32) -> f32 {
        let (color, px8) = (color & 0xff_ffff, (self.px * 8.0 + 0.5) as u16);
        let clip = c.clip;
        let above = self.px as i32 * 2;
        if base + above < clip.y || base - above > clip.bottom() || alpha == 0 {
            return 0.0;
        }
        // Koyu yazı zaten belirgindir; açık yazı biraz kalınlaştırılır
        let luma = (color >> 16) * 3 + (color >> 8 & 0xff) * 6 + (color & 0xff);
        let light = luma > 1400;
        self.walk(state(), s, letter, space, |st, pick, ch, pen| {
            let gx = x + pen;
            if ch == ' ' || gx > clip.right() as f32 || gx + self.px * 3.0 < clip.x as f32 {
                return;
            }
            let ix = ttf::floor(gx);
            let Some((fi, slant, g)) = pick else {
                if !ch.is_control() {
                    let f = if self.px >= 20.0 { Font::LargeBold } else { Font::Mono };
                    c.glyph(ix as i32, base - if self.px >= 20.0 { 18 } else { 12 }, ch, color, f);
                }
                return;
            };
            let sub = (((gx - ix) * SUBPX) as u8).min(SUBPX as u8 - 1);
            let key = (fi as u8 | ((slant != 0.0) as u8) << 5 | (light as u8) << 6 | 0x80, px8, g, sub);
            if !st.cache.contains_key(&key) {
                if st.cache.len() >= CACHE_MAX {
                    st.cache.clear();
                }
                let gamma = if light { &st.gamma } else { &st.flat };
                let bm = ttf::rasterize(st.faces[fi].as_ref().unwrap(), g, self.px, sub as f32 / SUBPX, slant, gamma);
                st.cache.insert(key, bm);
            }
            if let Some(Some(bm)) = st.cache.get(&key) {
                c.mask_alpha(ix as i32 + bm.left, base + bm.top, bm.w, bm.h, &bm.data, color, alpha);
            }
        })
    }

    /// Yazının dış çizgileri; (0, 0) taban çizgisinin başı, y aşağı
    pub fn outline(&self, s: &str) -> Vec<Vec<(f32, f32)>> {
        let mut out = Vec::new();
        self.walk(state(), s, 0.0, 0.0, |st, pick, _, pen| {
            let Some((fi, slant, g)) = pick else { return };
            let f = st.faces[fi].as_ref().unwrap();
            let k = f.scale(self.px);
            for c in f.contours(g) {
                out.push(c.into_iter().map(|(x, y)| (pen + x * k + y * k * slant, -y * k)).collect());
            }
        });
        out
    }

    /// `x` konumuna en yakın karakter sınırının bayt konumu
    pub fn index_at(&self, s: &str, x: f32, letter: f32, space: f32) -> usize {
        let mut at = Vec::new();
        let end = self.walk(state(), s, letter, space, |_, _, _, pen| at.push(pen));
        at.push(end);
        let i = at.windows(2).position(|w| x < (w[0] + w[1]) / 2.0).unwrap_or(at.len() - 1);
        s.char_indices().nth(i).map_or(s.len(), |c| c.0)
    }
}
