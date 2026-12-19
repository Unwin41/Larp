//! Bileşenler: düğme, kaydırıcı, anahtar, seçenek grubu, metin kutusu, liste
//! ve kaydırma çubuğu.
//!
//! Her bileşen kendi dikdörtgenini (`rect`, pencere istemci alanına göre) ve
//! durumunu tutar. Uygulama yerleşimi belirleyip `rect`'i atar, `draw` ile
//! çizer, olayları `mouse` / `key` ile iletir; bunlar durum değiştiyse `true`
//! döner (yeniden çizim gerekir). Klavye odağı uygulamadadır: odaktaki
//! bileşen `draw(.., true)` ile halkasını çizer.

use alloc::string::String;
use alloc::vec::Vec;

use super::event::{KeyEv, MouseEv, MouseKind, key};
use super::gfx::{Canvas, Font, Rect, mix};
use super::theme::*;

/// Düz bir düğme çizer. `state`: 0 normal, 1 üzerinde, 2 basılı/vurgulu.
pub fn button(c: &mut Canvas, r: Rect, label: &str, state: u8, accent: bool) {
    let bg = match (accent, state) {
        (true, 0) => ACCENT_STRONG,
        (true, _) => ACCENT_HOVER,
        (false, 0) => SURFACE_2,
        (false, 1) => HOVER,
        (false, _) => SELECTION,
    };
    c.round_rect(r, 8, bg);
    c.text_center(r, label, if accent { WHITE } else { TEXT }, Font::Regular);
}

/// Klavye odağı halkası: `r` çevresinde 2 px vurgu çizgisi. Denetimden önce çizilir;
/// `bg` halkayla denetim arasındaki 1 px boşluğun rengidir.
pub fn focus_ring(c: &mut Canvas, r: Rect, radius: i32, bg: u32) {
    c.round_rect(r.inset(-3), radius + 3, ACCENT);
    c.round_rect(r.inset(-1), radius + 1, bg);
}

/// Tab / Shift+Tab ile odak sırasında ilerler (`n` öğe).
pub fn next_focus(cur: usize, n: usize, ev: &KeyEv) -> usize {
    if ev.shift() { (cur + n - 1) % n } else { (cur + 1) % n }
}

/// Kaydırma çubuğu: `total` öğeden `visible` kadarı, `offset`'ten başlayarak görünüyor.
pub fn scrollbar(c: &mut Canvas, track: Rect, total: usize, visible: usize, offset: usize) {
    if total <= visible || track.h <= 0 {
        return;
    }
    let h = (track.h as i64 * visible as i64 / total as i64).max(24) as i32;
    let range = (total - visible) as i64;
    let y = track.y + ((track.h - h) as i64 * offset.min(total - visible) as i64 / range.max(1)) as i32;
    c.round_rect(Rect::new(track.x, y, track.w, h), track.w / 2, HOVER);
}

// ───────────────────────────── Kaydırıcı ─────────────────────────────

/// Yatay kaydırıcı: `min..=max` arasında bir değer.
pub struct Slider {
    pub rect: Rect,
    pub value: i32,
    pub min: i32,
    pub max: i32,
    /// Ok tuşlarıyla adım
    pub step: i32,
    dragging: bool,
}

impl Slider {
    pub fn new(min: i32, max: i32, value: i32) -> Slider {
        Slider { rect: Rect::default(), value: value.clamp(min, max), min, max, step: ((max - min) / 20).max(1), dragging: false }
    }

    fn knob_x(&self) -> i32 {
        let span = (self.max - self.min).max(1);
        self.rect.x + 8 + (self.rect.w - 16) * (self.value - self.min) / span
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        let r = self.rect;
        let cy = r.y + r.h / 2;
        let track = Rect::new(r.x + 8, cy - 2, r.w - 16, 4);
        c.round_rect(track, 2, SURFACE_2);
        let kx = self.knob_x();
        c.round_rect(Rect::new(track.x, track.y, kx - track.x, 4), 2, ACCENT);
        if focused {
            c.circle(kx, cy, 11, ACCENT);
        }
        c.circle(kx, cy, 8, TEXT);
    }

    fn set_from_x(&mut self, x: i32) -> bool {
        let span = self.max - self.min;
        let w = (self.rect.w - 16).max(1);
        let v = self.min + ((x - self.rect.x - 8).clamp(0, w) * span + w / 2) / w;
        let changed = v != self.value;
        self.value = v;
        changed
    }

    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        match ev.kind {
            MouseKind::Down if ev.button == 1 && self.rect.inset(-4).contains(ev.x, ev.y) => {
                self.dragging = true;
                self.set_from_x(ev.x);
                true
            }
            MouseKind::Move if self.dragging => self.set_from_x(ev.x),
            MouseKind::Up if self.dragging => {
                self.dragging = false;
                false
            }
            _ => false,
        }
    }

    pub fn key(&mut self, ev: &KeyEv) -> bool {
        let v = match ev.code {
            key::LEFT | key::DOWN => self.value - self.step,
            key::RIGHT | key::UP => self.value + self.step,
            key::HOME => self.min,
            key::END => self.max,
            _ => return false,
        }
        .clamp(self.min, self.max);
        let changed = v != self.value;
        self.value = v;
        changed
    }
}

// ───────────────────────────── Anahtar ─────────────────────────────

/// Açık/kapalı anahtarı (36 × 20).
pub struct Switch {
    pub rect: Rect,
    pub on: bool,
}

impl Switch {
    pub fn new(on: bool) -> Switch {
        Switch { rect: Rect::default(), on }
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        let r = Rect::new(self.rect.x, self.rect.y + (self.rect.h - 20) / 2, 36, 20);
        if focused {
            focus_ring(c, r, 10, WIN_BG);
        }
        c.round_rect(r, 10, if self.on { ACCENT_STRONG } else { SURFACE_2 });
        let kx = if self.on { r.right() - 10 } else { r.x + 10 };
        c.circle(kx, r.y + 10, 7, if self.on { WHITE } else { TEXT_DIM });
    }

    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        if matches!(ev.kind, MouseKind::Down) && ev.button == 1 && self.rect.contains(ev.x, ev.y) {
            self.on = !self.on;
            return true;
        }
        false
    }

    pub fn key(&mut self, ev: &KeyEv) -> bool {
        if matches!(ev.code, key::SPACE | key::ENTER | key::KP_ENTER) {
            self.on = !self.on;
            return true;
        }
        false
    }
}

// ───────────────────────────── Seçenek grubu ─────────────────────────────

/// Alt alta seçenekler; biri seçilidir.
pub struct Radio {
    pub rect: Rect,
    pub options: Vec<String>,
    pub sel: usize,
    pub row_h: i32,
}

impl Radio {
    pub fn new(options: &[&str], sel: usize) -> Radio {
        Radio {
            rect: Rect::default(),
            options: options.iter().map(|s| String::from(*s)).collect(),
            sel: sel.min(options.len().saturating_sub(1)),
            row_h: 32,
        }
    }

    /// Gereken yükseklik
    pub fn height(&self) -> i32 {
        self.options.len() as i32 * self.row_h
    }

    pub fn draw(&self, c: &mut Canvas, focused: bool) {
        for (i, label) in self.options.iter().enumerate() {
            let row = Rect::new(self.rect.x, self.rect.y + i as i32 * self.row_h, self.rect.w, self.row_h);
            let (cx, cy) = (row.x + 10, row.y + row.h / 2);
            let selected = i == self.sel;
            if focused && selected {
                c.circle(cx, cy, 12, ACCENT);
                c.circle(cx, cy, 10, WIN_BG);
            }
            c.circle(cx, cy, 8, if selected { ACCENT } else { BORDER_ACTIVE });
            c.circle(cx, cy, if selected { 4 } else { 7 }, if selected { WIN_BG } else { WIN_BG });
            if !selected {
                c.circle(cx, cy, 7, INSET);
            }
            c.text(row.x + 28, cy - 8, label, if selected { TEXT } else { TEXT_DIM }, Font::Regular);
        }
    }

    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        if !matches!(ev.kind, MouseKind::Down) || ev.button != 1 || !self.rect.contains(ev.x, ev.y) {
            return false;
        }
        let i = ((ev.y - self.rect.y) / self.row_h) as usize;
        if i < self.options.len() && i != self.sel {
            self.sel = i;
            return true;
        }
        false
    }

    pub fn key(&mut self, ev: &KeyEv) -> bool {
        let n = self.options.len();
        let s = match ev.code {
            key::UP | key::LEFT => self.sel.saturating_sub(1),
            key::DOWN | key::RIGHT => (self.sel + 1).min(n.saturating_sub(1)),
            _ => return false,
        };
        let changed = s != self.sel;
        self.sel = s;
        changed
    }
}

// ───────────────────────────── Metin kutusu ─────────────────────────────

/// Tek satırlık düzenlenebilir metin.
pub struct TextBox {
    pub rect: Rect,
    pub text: String,
    /// İmleç (karakter sırası)
    pub cursor: usize,
    pub max_len: usize,
    /// Görünen ilk karakter (uzun metinde yatay kaydırma)
    scroll: usize,
    /// Yalnızca bu karakterlere izin verilir (None: her yazdırılabilir karakter)
    pub allowed: Option<fn(char) -> bool>,
}

impl TextBox {
    pub fn new(text: &str) -> TextBox {
        TextBox {
            rect: Rect::default(),
            text: String::from(text),
            cursor: text.chars().count(),
            max_len: 128,
            scroll: 0,
            allowed: None,
        }
    }

    /// Metni değiştirir, imleci sona taşır.
    pub fn set_text(&mut self, text: &str) {
        self.text = String::from(text);
        self.cursor = self.len();
        self.scroll = 0;
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    fn byte_at(&self, ci: usize) -> usize {
        self.text.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(self.text.len())
    }

    fn visible_chars(&self) -> usize {
        ((self.rect.w - 20) / Font::Regular.char_w()).max(1) as usize
    }

    fn keep_cursor_visible(&mut self) {
        let vis = self.visible_chars();
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor > self.scroll + vis {
            self.scroll = self.cursor - vis;
        }
    }

    pub fn draw(&mut self, c: &mut Canvas, focused: bool) {
        let r = self.rect;
        if focused {
            focus_ring(c, r, 8, WIN_BG);
        }
        c.round_rect(r, 8, BORDER);
        c.round_rect(r.inset(1), 7, INSET);
        self.keep_cursor_visible();
        let vis = self.visible_chars();
        let shown: String = self.text.chars().skip(self.scroll).take(vis).collect();
        let ty = r.y + (r.h - 16) / 2;
        c.text(r.x + 10, ty, &shown, TEXT, Font::Regular);
        if focused {
            let cx = r.x + 10 + (self.cursor - self.scroll) as i32 * Font::Regular.char_w();
            c.fill(Rect::new(cx, ty, 2, 16), ACCENT);
        }
    }

    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        if matches!(ev.kind, MouseKind::Down) && ev.button == 1 && self.rect.contains(ev.x, ev.y) {
            let col = ((ev.x - self.rect.x - 10 + Font::Regular.char_w() / 2) / Font::Regular.char_w()).max(0) as usize;
            self.cursor = (self.scroll + col).min(self.len());
            return true;
        }
        false
    }

    /// Düzenleme tuşları; Enter/Tab/Esc işlenmez (uygulamaya kalır).
    pub fn key(&mut self, ev: &KeyEv) -> bool {
        let n = self.len();
        match ev.code {
            key::LEFT => self.cursor = self.cursor.saturating_sub(1),
            key::RIGHT => self.cursor = (self.cursor + 1).min(n),
            key::HOME => self.cursor = 0,
            key::END => self.cursor = n,
            key::BACKSPACE => {
                if self.cursor == 0 {
                    return false;
                }
                let b = self.byte_at(self.cursor - 1);
                self.text.remove(b);
                self.cursor -= 1;
            }
            key::DELETE => {
                if self.cursor >= n {
                    return false;
                }
                let b = self.byte_at(self.cursor);
                self.text.remove(b);
            }
            key::ENTER | key::KP_ENTER | key::TAB | key::ESC => return false,
            // Pano: metin kutusunda seçim yok; Ctrl+C/X bütün metni alır
            key::C if ev.ctrl() => {
                super::clipboard::set(&self.text);
                return false;
            }
            key::X if ev.ctrl() => {
                super::clipboard::set(&self.text);
                self.text.clear();
                self.cursor = 0;
            }
            key::V if ev.ctrl() => {
                let clip = super::clipboard::get();
                let mut added = false;
                for ch in clip.chars().filter(|c| !c.is_control()) {
                    if self.len() >= self.max_len || self.allowed.is_some_and(|f| !f(ch)) {
                        continue;
                    }
                    let b = self.byte_at(self.cursor);
                    self.text.insert(b, ch);
                    self.cursor += 1;
                    added = true;
                }
                return added;
            }
            _ => {
                let Some(ch) = ev.ch.filter(|c| !c.is_control()) else { return false };
                if ev.ctrl() || n >= self.max_len || self.allowed.is_some_and(|f| !f(ch)) {
                    return false;
                }
                let b = self.byte_at(self.cursor);
                self.text.insert(b, ch);
                self.cursor += 1;
            }
        }
        true
    }
}

// ───────────────────────────── Liste ─────────────────────────────

/// Kaydırılabilir, seçilebilir satır listesi. Satır içeriğini uygulama çizer.
pub struct ListView {
    pub rect: Rect,
    pub len: usize,
    pub sel: Option<usize>,
    pub scroll: usize,
    pub row_h: i32,
    pub hover: Option<usize>,
}

impl ListView {
    pub fn new(row_h: i32) -> ListView {
        ListView { rect: Rect::default(), len: 0, sel: None, scroll: 0, row_h, hover: None }
    }

    pub fn visible_rows(&self) -> usize {
        (self.rect.h / self.row_h).max(1) as usize
    }

    pub fn row_at(&self, y: i32) -> Option<usize> {
        if y < self.rect.y || y >= self.rect.bottom() {
            return None;
        }
        let i = self.scroll + ((y - self.rect.y) / self.row_h) as usize;
        (i < self.len).then_some(i)
    }

    pub fn ensure_visible(&mut self) {
        let vis = self.visible_rows();
        if let Some(s) = self.sel {
            if s < self.scroll {
                self.scroll = s;
            } else if s >= self.scroll + vis {
                self.scroll = s + 1 - vis;
            }
        }
        self.scroll = self.scroll.min(self.len.saturating_sub(vis));
    }

    /// Satırları çizer: `row(c, i, satır_dikdörtgeni, seçili)`.
    pub fn draw(&self, c: &mut Canvas, focused: bool, mut row: impl FnMut(&mut Canvas, usize, Rect, bool)) {
        let vis = self.visible_rows();
        let bar = self.len > vis;
        let w = self.rect.w - if bar { 10 } else { 0 };
        for (k, i) in (self.scroll..self.len).take(vis).enumerate() {
            let r = Rect::new(self.rect.x, self.rect.y + k as i32 * self.row_h, w, self.row_h);
            let selected = self.sel == Some(i);
            if selected {
                c.round_rect(r, 8, if focused { SELECTION } else { mix(SELECTION, WIN_BG, 110) });
            } else if self.hover == Some(i) {
                c.round_rect(r, 8, SURFACE);
            }
            row(c, i, r, selected);
        }
        if bar {
            scrollbar(c, Rect::new(self.rect.right() - 6, self.rect.y + 2, 4, self.rect.h - 4), self.len, vis, self.scroll);
        }
    }

    /// Fare olayı; seçim değiştiyse ya da kaydırıldıysa true.
    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        match ev.kind {
            MouseKind::Down if ev.button == 1 && self.rect.contains(ev.x, ev.y) => {
                let i = self.row_at(ev.y);
                if i.is_some() && i != self.sel {
                    self.sel = i;
                    return true;
                }
                false
            }
            MouseKind::Move => {
                let h = if self.rect.contains(ev.x, ev.y) { self.row_at(ev.y) } else { None };
                let changed = h != self.hover;
                self.hover = h;
                changed
            }
            MouseKind::Wheel(d) if self.rect.contains(ev.x, ev.y) => {
                let max = self.len.saturating_sub(self.visible_rows());
                let s = (self.scroll as i64 + d as i64 * 3).clamp(0, max as i64) as usize;
                let changed = s != self.scroll;
                self.scroll = s;
                changed
            }
            _ => false,
        }
    }

    pub fn key(&mut self, ev: &KeyEv) -> bool {
        if self.len == 0 {
            return false;
        }
        let last = self.len - 1;
        let page = self.visible_rows();
        let cur = self.sel;
        let s = match ev.code {
            key::UP => cur.map_or(0, |s| s.saturating_sub(1)),
            key::DOWN => cur.map_or(0, |s| (s + 1).min(last)),
            key::HOME => 0,
            key::END => last,
            key::PAGE_UP => cur.map_or(0, |s| s.saturating_sub(page)),
            key::PAGE_DOWN => cur.map_or(0, |s| (s + page).min(last)),
            _ => return false,
        };
        self.sel = Some(s);
        self.ensure_visible();
        cur != self.sel
    }
}
