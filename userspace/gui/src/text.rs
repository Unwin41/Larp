//! Orantılı yazı: TrueType yazı tiplerini yükler, metni yerleştirir
//! (ilerleme + karakter aralığı ayarı) ve önbellekli glif bitmapleriyle çizer.
//!
//! Yazı tipleri ilk kullanımda `/usr/share/fonts` dizininden okunur: arayüz
//! Instrument Sans, web sayfaları ([`Type`]) Liberation ailesini kullanır. Bir biçemin dosyası yoksa en yakını kullanılır
//! (italik yoksa düz yazı eğiltilir); hiçbiri yoksa çağıran eşaralıklı
//! bitmap yazı tipine düşer. Yazı tipinde olmayan karakterler (oklar, kutu
//! çizgileri…) bitmap yazı tipinden alınır.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use larp::web::fonts;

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
    /// İlk `COUNT` tanesi `FILES`, sonrakiler sayfaların yazı tipleri
    faces: Vec<Option<Face>>,
    /// Adresinden yüzün yeri; `None`: yüklenemedi
    web: BTreeMap<String, Option<usize>>,
    /// Gereken ama daha yüklenmemiş adresler
    wanted: BTreeSet<String>,
    /// Gereken ve henüz gelmemiş bütün adresler (istenmişler de)
    missing: BTreeSet<String>,
    /// (yüz + biçim bitleri, boyut × 8, glif, piksel altı konum)
    cache: BTreeMap<(u32, u16, u16, u8), Option<Bitmap>>,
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
        State { tried: [false; COUNT], faces: (0..COUNT).map(|_| None).collect(), web: BTreeMap::new(), wanted: BTreeSet::new(), missing: BTreeSet::new(), cache: BTreeMap::new(), gamma, flat }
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

// ─────────────────────────────── Sayfanın yazı tipleri ───────────────────────────────

/// Bellekte tutulan sayfa yazı tiplerinin toplam boyu
const WEB_MAX: usize = 48 << 20;

/// Çizilen yazının gerektirdiği, daha istenmemiş yazı tipi adresleri
pub fn wanted() -> Vec<String> {
    core::mem::take(&mut state().wanted).into_iter().collect()
}

/// Henüz gelmemiş, ama çizilen yazının gerektirdiği adresler
pub fn missing() -> Vec<String> {
    state().missing.iter().cloned().collect()
}

pub fn still_missing(url: &str) {
    let st = state();
    if !st.web.contains_key(url) {
        st.missing.insert(url.into());
    }
}

/// Eksiklerin listesini boşaltır (çizim gerekenleri yeniden ekler).
pub fn forget_missing() {
    state().missing.clear();
}

/// İnen yazı tipini tanıtır (`None`: yüklenemedi, sıradaki adres denenir).
pub fn add_web(url: &str, face: Option<Face>) {
    let st = state();
    st.missing.remove(url);
    st.wanted.remove(url);
    let used: usize = st.faces[COUNT..].iter().flatten().map(Face::size).sum();
    if used + face.as_ref().map_or(0, Face::size) > WEB_MAX {
        st.faces.truncate(COUNT);
        st.web.clear();
        st.cache.clear();
    }
    let at = face.map(|f| {
        st.faces.push(Some(f));
        st.faces.len() - 1
    });
    st.web.insert(url.into(), at);
}

enum Web {
    Face(usize, f32),
    Loading,
    None,
}

/// Karakterin sayfa yazı tipindeki yüzü; dosyası yoksa istenir.
fn web_face(st: &mut State, set: &fonts::Set, weight: u16, italic: bool, ch: char) -> Web {
    let mut best: Option<(u32, usize, bool)> = None;
    for f in set.faces.iter().filter(|f| f.covers(ch)) {
        let d = f.distance(weight, italic);
        if best.is_some_and(|b| b.0 <= d) {
            continue;
        }
        for u in &f.src {
            match st.web.get(u) {
                Some(None) => continue,
                Some(Some(i)) => best = Some((d, *i, f.italic)),
                None => best = Some((d, usize::MAX, false)),
            }
            break;
        }
    }
    match best {
        None => Web::None,
        Some((d, usize::MAX, _)) => {
            let f = set.faces.iter().filter(|f| f.covers(ch) && f.distance(weight, italic) == d);
            let urls: Vec<&String> = f.filter_map(|f| f.src.iter().find(|u| st.web.get(*u) != Some(&None))).filter(|u| !st.web.contains_key(*u)).collect();
            if let Some(u) = urls.first() {
                st.missing.insert((*u).clone());
                st.wanted.insert((*u).clone());
            }
            Web::Loading
        }
        Some((_, i, it)) => Web::Face(i, if italic && !it { 0.2 } else { 0.0 }),
    }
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
                let key = (fi as u32 | ((slant != 0.0) as u32) << 29, px as u16 * 8, g, sub);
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
    /// Sayfanın yazı tipi ([`fonts::get`]); 0: yok
    pub web: u16,
    pub weight: u16,
}

/// Yüz seçilmiş glif: (yüz, eğiklik, glif)
type Pick = Option<(usize, f32, u16)>;

impl Type {
    pub fn new(family: Family, style: Style, px: f32) -> Type {
        Type { family, style, px, web: 0, weight: if matches!(style, Style::Bold | Style::BoldItalic) { 700 } else { 400 } }
    }

    fn italic(&self) -> bool {
        matches!(self.style, Style::Italic | Style::BoldItalic)
    }

    /// (taban çizgisinin üstü, altı, satır boşluğu); piksele yuvarlanır
    pub fn metrics(&self) -> (f32, f32, f32) {
        let st = state();
        let web = fonts::get(self.web).map(|s| web_face(st, &s, self.weight, self.italic(), ' '));
        let fi = match web {
            Some(Web::Face(fi, _)) => fi,
            _ => match face_for(st, self.family, self.style) {
                Some((fi, _)) => fi,
                None => return (12.0, 4.0, 0.0),
            },
        };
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
        let web = fonts::get(self.web);
        let plain = |ch: char| if matches!(ch, '\t' | '\n' | '\u{a0}' | '\u{202f}' | '\u{2007}') { ' ' } else { ch };
        let mut rest = s.chars();
        while let Some(ch) = rest.next() {
            let ch = plain(ch);
            let mut pick = None;
            // Bitişik harflerin yuttuğu karakter sayısı
            let mut joined = 0;
            let found = web.as_ref().map(|s| web_face(st, s, self.weight, self.italic(), ch));
            if let Some(Web::Face(fi, slant)) = found {
                let f = st.faces[fi].as_mut().unwrap();
                let g = f.glyph_id(ch);
                if g != 0 {
                    pick = Some((fi, slant, g));
                    if letter == 0.0 && f.joins(g) {
                        let next: Vec<u16> = rest.clone().take(40).map(|c| f.glyph_id(plain(c))).collect();
                        if let Some((g, n)) = f.ligature(g, &next) {
                            pick = Some((fi, slant, g));
                            joined = n;
                        }
                    }
                }
            }
            if pick.is_none()
                && let Some((fi, slant)) = main
            {
                let g = st.faces[fi].as_mut().unwrap().glyph_id(ch);
                if g != 0 || ch == ' ' {
                    pick = Some((fi, slant, g));
                }
            }
            if pick.is_none()
                && let Some((fi, _)) = face_for(st, Family::Symbols, Style::Regular)
            {
                let g = st.faces[fi].as_mut().unwrap().glyph_id(ch);
                let slant = if self.italic() { 0.2 } else { 0.0 };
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
            // Simge yazı tipi gelene dek yerine anlamsız işaret çizilmez
            let shown = if pick.is_none() && matches!(ch, '\u{e000}'..='\u{f8ff}') { ' ' } else { ch };
            cb(st, pick, shown, pen);
            pen += adv + letter + if ch == ' ' { space } else { 0.0 };
            for _ in rest.by_ref().take(joined) {
                cb(st, None, ' ', pen);
            }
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
            let key = (fi as u32 | ((slant != 0.0) as u32) << 29 | (light as u32) << 30 | 1 << 31, px8, g, sub);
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
