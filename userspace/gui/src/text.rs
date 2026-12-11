//! Orantılı yazı: TrueType yazı tiplerini yükler, metni yerleştirir
//! (ilerleme + karakter aralığı ayarı) ve önbellekli glif bitmapleriyle çizer.
//!
//! Yazı tipleri ilk kullanımda `/usr/share/fonts/InstrumentSans-*.ttf`
//! dosyalarından okunur. Bir biçemin dosyası yoksa en yakını kullanılır
//! (italik yoksa düz yazı eğiltilir); hiçbiri yoksa çağıran eşaralıklı
//! bitmap yazı tipine düşer. Yazı tipinde olmayan karakterler (oklar, kutu
//! çizgileri…) bitmap yazı tipinden alınır.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use crate::gfx::{Canvas, Font, Style};
use crate::ttf::{self, Bitmap, Face};

const FILES: [&str; 4] = [
    "/usr/share/fonts/InstrumentSans-Regular.ttf",
    "/usr/share/fonts/InstrumentSans-Bold.ttf",
    "/usr/share/fonts/InstrumentSans-Italic.ttf",
    "/usr/share/fonts/InstrumentSans-BoldItalic.ttf",
];

/// Piksel altı konum sayısı (yatay)
const SUBPX: f32 = 4.0;
/// Önbellekteki en fazla glif
const CACHE_MAX: usize = 3000;

struct State {
    tried: [bool; 4],
    faces: [Option<Face>; 4],
    cache: BTreeMap<(u8, u8, u16, u8), Option<Bitmap>>,
    gamma: [u8; 256],
}

struct Global<T>(core::cell::UnsafeCell<T>);
// Süreç tek iş parçacıklıdır (GUI döngüsü).
unsafe impl<T> Sync for Global<T> {}

static STATE: Global<Option<State>> = Global(core::cell::UnsafeCell::new(None));

fn state() -> &'static mut State {
    let s = unsafe { &mut *STATE.0.get() };
    s.get_or_insert_with(|| {
        // Koyu zemin üzerinde açık renk yazı ince görünmesin diye kaplamayı
        // hafifçe kalınlaştıran gama eğrisi
        let mut gamma = [0u8; 256];
        for (i, g) in gamma.iter_mut().enumerate() {
            let v = libm::powf(i as f32 / 255.0, 0.80);
            *g = (v * 255.0 + 0.5) as u8;
        }
        State { tried: [false; 4], faces: [None, None, None, None], cache: BTreeMap::new(), gamma }
    })
}

/// Yazı tipi dosyası istendiğinde yüklenir; (yüz indeksi, eğiklik)
fn face_for(st: &mut State, style: Style) -> Option<(usize, f32)> {
    let order: [(usize, f32); 4] = match style {
        Style::Regular => [(0, 0.0), (1, 0.0), (2, 0.0), (3, 0.0)],
        Style::Bold => [(1, 0.0), (0, 0.0), (3, 0.0), (2, 0.0)],
        Style::Italic => [(2, 0.0), (0, 0.2), (3, 0.0), (1, 0.2)],
        Style::BoldItalic => [(3, 0.0), (1, 0.2), (2, 0.0), (0, 0.2)],
    };
    for (i, slant) in order {
        if !st.tried[i] {
            st.tried[i] = true;
            st.faces[i] = larp::fs::read(FILES[i]).ok().and_then(Face::parse);
        }
        if st.faces[i].is_some() {
            return Some((i, slant));
        }
    }
    None
}

/// Yazı tipi dosyaları var mı
pub fn available() -> bool {
    face_for(state(), Style::Regular).is_some()
}

pub fn line_height(style: Style, px: u8) -> Option<i32> {
    let st = state();
    let (fi, _) = face_for(st, style)?;
    let f = st.faces[fi].as_ref()?;
    Some((f.line_height(px as f32) + 0.5) as i32)
}

fn ascent(f: &Face, px: u8) -> f32 {
    f.ascent * f.scale(px as f32)
}

/// Tek karakterin ilerlemesi (piksel)
pub fn advance_of(style: Style, px: u8, ch: char) -> Option<f32> {
    let st = state();
    let (fi, _) = face_for(st, style)?;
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
    let (fi, _) = face_for(st, style)?;
    let fw = fallback_w(px);
    let f = st.faces[fi].as_mut()?;
    Some(layout(f, px, s, fw, |_, _| {}))
}

/// Metni çizer (`y` satırın üstü, `line_h` satır yüksekliği); genişliği döner.
#[allow(clippy::too_many_arguments)]
pub fn draw(c: &mut Canvas, x: i32, y: i32, s: &str, color: u32, style: Style, px: u8, line_h: i32) -> Option<i32> {
    let st = state();
    let (fi, slant) = face_for(st, style)?;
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
                let key = (fi as u8 | (((slant != 0.0) as u8) << 4), px, g, sub);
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
