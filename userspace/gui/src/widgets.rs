//! Arayüz bileşenleri: düğme, metin kutusu, çok satırlı düzenleyici, liste,
//! kaydırma çubuğu, açılır menü ve menü çubuğu, onay kutusu, anahtar,
//! kaydırıcı, sekmeler, ileti kutusu ve dosya seçme penceresi.
//!
//! Bileşenler durumlarını kendileri taşır; uygulama yerleşimi `rect`
//! alanlarını ayarlayarak yapar, olayları ilgili bileşene iletir ve
//! dönen sonuca göre davranır. Hepsi `paint` ile tuvale çizilir; uygulama
//! değişen bir şey olduğunda yeniden çizer.

use larp::dil;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::{format, vec};

use crate::app::{Action, Ctx, KeyEv, MouseEv, MouseKind, key};
use crate::gfx::{Canvas, Font, Rect, mix};
use crate::icons::{self, Icon};
use crate::theme::*;

fn ev_down(ev: &MouseEv) -> bool {
    ev.kind == MouseKind::Down && ev.button & 1 != 0
}

fn ev_up(ev: &MouseEv) -> bool {
    ev.kind == MouseKind::Up && ev.button & 1 != 0
}

// ─────────────────────────────── Düğme ───────────────────────────────

pub struct Button {
    pub rect: Rect,
    pub label: String,
    pub icon: Option<Icon>,
    /// Vurgulu (birincil eylem) düğme
    pub accent: bool,
    pub enabled: bool,
    /// Basılı kalan (açma/kapama) düğme durumu
    pub active: bool,
    hover: bool,
    pressed: bool,
}

impl Button {
    pub fn new(label: &str) -> Button {
        Button {
            rect: Rect::default(),
            label: label.to_string(),
            icon: None,
            accent: false,
            enabled: true,
            active: false,
            hover: false,
            pressed: false,
        }
    }

    pub fn accent(mut self) -> Button {
        self.accent = true;
        self
    }

    pub fn with_icon(mut self, icon: Icon) -> Button {
        self.icon = Some(icon);
        self
    }

    /// Önerilen genişlik
    pub fn pref_w(&self) -> i32 {
        let t = if self.label.is_empty() { 0 } else { Font::Regular.width(&self.label) };
        let i = if self.icon.is_some() { 20 + if t > 0 { 6 } else { 0 } } else { 0 };
        (t + i + 28).max(36)
    }

    pub fn paint(&self, c: &mut Canvas) {
        let r = self.rect;
        let bg = if !self.enabled {
            SURFACE
        } else if self.accent {
            if self.pressed { mix(ACCENT_STRONG, BLACK, 50) } else if self.hover { ACCENT_HOVER } else { ACCENT_STRONG }
        } else if self.pressed || self.active {
            SELECTION
        } else if self.hover {
            HOVER
        } else {
            SURFACE_2
        };
        c.round_rect(r, 6, bg);
        let fg = if !self.enabled {
            MUTED
        } else if self.accent {
            WHITE
        } else {
            TEXT
        };
        let tw = if self.label.is_empty() { 0 } else { Font::Regular.width(&self.label) };
        let iw = if self.icon.is_some() { 18 } else { 0 };
        let gap = if iw > 0 && tw > 0 { 6 } else { 0 };
        let total = (tw + iw + gap).min(r.w - 8);
        let mut x = r.x + (r.w - total) / 2;
        if let Some(i) = self.icon {
            icons::draw(c, i, x, r.y + (r.h - 18) / 2, 18);
            x += iw + gap;
        }
        if tw > 0 {
            let fh = Font::Regular.height();
            c.text_fit(x, r.y + (r.h - fh) / 2, &self.label, fg, Font::Regular, r.right() - x - 4);
        }
    }

    /// Tıklandıysa `true`
    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        if !self.enabled {
            self.hover = false;
            self.pressed = false;
            return false;
        }
        let inside = self.rect.contains(ev.x, ev.y);
        match ev.kind {
            MouseKind::Move => self.hover = inside,
            MouseKind::Down if ev.button & 1 != 0 => self.pressed = inside,
            MouseKind::Up if ev.button & 1 != 0 => {
                let was = self.pressed;
                self.pressed = false;
                self.hover = inside;
                return was && inside;
            }
            _ => {}
        }
        false
    }

    /// Fare penceredeki başka bir yere geçti
    pub fn leave(&mut self) {
        self.hover = false;
        self.pressed = false;
    }
}

// ─────────────────────────────── Metin düzenleme yardımcıları ───────────────────────────────

fn prev_char(s: &str, i: usize) -> usize {
    s[..i].char_indices().next_back().map(|(j, _)| j).unwrap_or(0)
}

fn next_char(s: &str, i: usize) -> usize {
    s[i..].chars().next().map(|c| i + c.len_utf8()).unwrap_or(s.len())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_word(s: &str, mut i: usize) -> usize {
    while i > 0 && !is_word(s[..i].chars().next_back().unwrap()) {
        i = prev_char(s, i);
    }
    while i > 0 && is_word(s[..i].chars().next_back().unwrap()) {
        i = prev_char(s, i);
    }
    i
}

fn next_word(s: &str, mut i: usize) -> usize {
    while i < s.len() && !is_word(s[i..].chars().next().unwrap()) {
        i = next_char(s, i);
    }
    while i < s.len() && is_word(s[i..].chars().next().unwrap()) {
        i = next_char(s, i);
    }
    i
}

/// Bir konumdaki sözcüğün sınırları
fn word_at(s: &str, i: usize) -> (usize, usize) {
    let mut a = i;
    while a > 0 && is_word(s[..a].chars().next_back().unwrap()) {
        a = prev_char(s, a);
    }
    let mut b = i;
    while b < s.len() && is_word(s[b..].chars().next().unwrap()) {
        b = next_char(s, b);
    }
    (a, b)
}

/// Karakter indeksini bayt indeksine çevirir
fn byte_of(s: &str, ci: usize) -> usize {
    s.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(s.len())
}

// ─────────────────────────────── Metin kutusu ───────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InputEvent {
    None,
    /// Metin değişti
    Changed,
    /// Enter
    Submit,
    /// Esc
    Cancel,
    /// Yalnızca imleç/seçim değişti (yeniden çiz)
    Moved,
}

/// Tek satırlık metin kutusu
pub struct TextInput {
    pub rect: Rect,
    pub text: String,
    pub placeholder: String,
    pub focused: bool,
    /// Gizli (parola) giriş
    pub password: bool,
    pub font: Font,
    cursor: usize,
    anchor: Option<usize>,
    scroll: i32,
    dragging: bool,
}

impl TextInput {
    pub fn new(placeholder: &str) -> TextInput {
        TextInput {
            rect: Rect::default(),
            text: String::new(),
            placeholder: placeholder.to_string(),
            focused: false,
            password: false,
            font: Font::Regular,
            cursor: 0,
            anchor: None,
            scroll: 0,
            dragging: false,
        }
    }

    pub fn set_text(&mut self, s: &str) {
        self.text = s.to_string();
        self.cursor = self.text.len();
        self.anchor = None;
        self.scroll = 0;
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
    }

    /// Seçili aralık (bayt)
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        if a == self.cursor {
            return None;
        }
        Some((a.min(self.cursor), a.max(self.cursor)))
    }

    fn shown(&self) -> String {
        if self.password { "•".repeat(self.text.chars().count()) } else { self.text.clone() }
    }

    /// Gösterilen metinde bayt konumunun x'i
    fn x_of(&self, b: usize) -> i32 {
        if self.password {
            let n = self.text[..b].chars().count();
            self.font.width(&"•".repeat(n))
        } else {
            self.font.width(&self.text[..b])
        }
    }

    fn inner(&self) -> Rect {
        Rect::new(self.rect.x + 10, self.rect.y, self.rect.w - 20, self.rect.h)
    }

    fn delete_selection(&mut self) -> bool {
        if let Some((a, b)) = self.selection() {
            self.text.replace_range(a..b, "");
            self.cursor = a;
            self.anchor = None;
            return true;
        }
        self.anchor = None;
        false
    }

    /// Yapıştırılan metni ekler (satır sonları boşluğa çevrilir)
    pub fn insert(&mut self, s: &str) {
        self.delete_selection();
        let clean: String = s.chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }).collect();
        self.text.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
    }

    pub fn paste(&mut self, s: &str) -> InputEvent {
        if !self.focused {
            return InputEvent::None;
        }
        self.insert(s);
        InputEvent::Changed
    }

    fn keep_visible(&mut self) {
        let iw = self.inner().w.max(1);
        let cx = self.x_of(self.cursor);
        if cx - self.scroll > iw - 2 {
            self.scroll = cx - iw + 2;
        }
        if cx - self.scroll < 0 {
            self.scroll = cx;
        }
        let total = self.font.width(&self.shown());
        if total - self.scroll < iw - 2 {
            self.scroll = (total - iw + 2).max(0);
        }
    }

    pub fn paint(&mut self, c: &mut Canvas) {
        self.keep_visible();
        let r = self.rect;
        c.round_rect(r, 6, if self.focused { ACCENT } else { BORDER });
        c.round_rect(r.inset(1), 5, INSET);
        let inner = self.inner();
        let old = c.clip;
        c.set_clip(inner.intersect(&old));
        let fh = self.font.height();
        let ty = r.y + (r.h - fh) / 2;
        let x0 = inner.x - self.scroll;
        if self.text.is_empty() {
            c.text(inner.x, ty, &self.placeholder, MUTED, self.font);
        } else {
            if let Some((a, b)) = self.selection() {
                let xa = x0 + self.x_of(a);
                let xb = x0 + self.x_of(b);
                c.fill(Rect::new(xa, ty, xb - xa, fh), if self.focused { SELECTION } else { HOVER });
            }
            c.text(x0, ty, &self.shown(), TEXT, self.font);
        }
        if self.focused {
            let cx = x0 + self.x_of(self.cursor);
            c.fill(Rect::new(cx, ty, 2, fh), ACCENT);
        }
        c.clip = old;
    }

    fn hit(&self, x: i32) -> usize {
        let local = x - self.inner().x + self.scroll;
        let ci = self.font.hit(&self.shown(), local);
        byte_of(&self.text, ci)
    }

    /// Fare olayı; kutunun içine tıklanınca odaklanır, dışına tıklanınca
    /// odağı bırakır.
    pub fn mouse(&mut self, ev: &MouseEv) -> InputEvent {
        let inside = self.rect.contains(ev.x, ev.y);
        match ev.kind {
            MouseKind::Down if ev.button & 1 != 0 => {
                if !inside {
                    let was = self.focused;
                    self.focused = false;
                    self.anchor = None;
                    return if was { InputEvent::Moved } else { InputEvent::None };
                }
                self.focused = true;
                let p = self.hit(ev.x);
                if ev.double {
                    let (a, b) = word_at(&self.text, p);
                    self.anchor = Some(a);
                    self.cursor = b;
                } else {
                    self.cursor = p;
                    self.anchor = Some(p);
                    self.dragging = true;
                }
                InputEvent::Moved
            }
            MouseKind::Move if self.dragging => {
                self.cursor = self.hit(ev.x);
                InputEvent::Moved
            }
            MouseKind::Up => {
                self.dragging = false;
                InputEvent::None
            }
            _ => InputEvent::None,
        }
    }

    pub fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) -> InputEvent {
        if !self.focused || !ev.pressed {
            return InputEvent::None;
        }
        let shift = ev.shift();
        let ctrl = ev.ctrl();
        let mv = |me: &mut TextInput, to: usize| {
            if shift {
                if me.anchor.is_none() {
                    me.anchor = Some(me.cursor);
                }
            } else {
                me.anchor = None;
            }
            me.cursor = to;
            InputEvent::Moved
        };
        if ctrl {
            match ev.ctrl_letter() {
                Some('a') => {
                    self.select_all();
                    return InputEvent::Moved;
                }
                Some('c') | Some('x') => {
                    if let Some((a, b)) = self.selection() {
                        if !self.password {
                            ctx.actions.push(Action::CopyText(self.text[a..b].to_string()));
                        }
                        if ev.ctrl_letter() == Some('x') {
                            self.delete_selection();
                            return InputEvent::Changed;
                        }
                    }
                    return InputEvent::None;
                }
                Some('v') => {
                    ctx.actions.push(Action::RequestPaste);
                    return InputEvent::None;
                }
                _ => {}
            }
        }
        match ev.code {
            key::ENTER | key::KP_ENTER => InputEvent::Submit,
            key::ESC => InputEvent::Cancel,
            key::LEFT => {
                if !shift && let Some((a, _)) = self.selection() {
                    self.anchor = None;
                    self.cursor = a;
                    return InputEvent::Moved;
                }
                let to = if ctrl { prev_word(&self.text, self.cursor) } else { prev_char(&self.text, self.cursor) };
                mv(self, to)
            }
            key::RIGHT => {
                if !shift && let Some((_, b)) = self.selection() {
                    self.anchor = None;
                    self.cursor = b;
                    return InputEvent::Moved;
                }
                let to = if ctrl { next_word(&self.text, self.cursor) } else { next_char(&self.text, self.cursor) };
                mv(self, to)
            }
            key::HOME => mv(self, 0),
            key::END => {
                let l = self.text.len();
                mv(self, l)
            }
            key::BACKSPACE => {
                if self.delete_selection() {
                    return InputEvent::Changed;
                }
                if self.cursor == 0 {
                    return InputEvent::None;
                }
                let p = if ctrl { prev_word(&self.text, self.cursor) } else { prev_char(&self.text, self.cursor) };
                self.text.replace_range(p..self.cursor, "");
                self.cursor = p;
                InputEvent::Changed
            }
            key::DELETE => {
                if self.delete_selection() {
                    return InputEvent::Changed;
                }
                if self.cursor >= self.text.len() {
                    return InputEvent::None;
                }
                let n = if ctrl { next_word(&self.text, self.cursor) } else { next_char(&self.text, self.cursor) };
                self.text.replace_range(self.cursor..n, "");
                InputEvent::Changed
            }
            _ => match ev.ch {
                Some(ch) if !ch.is_control() && (!ctrl || ev.alt()) => {
                    self.delete_selection();
                    self.text.insert(self.cursor, ch);
                    self.cursor += ch.len_utf8();
                    InputEvent::Changed
                }
                _ => InputEvent::None,
            },
        }
    }
}

// ─────────────────────────────── Kaydırma çubuğu ───────────────────────────────

/// Dikey kaydırma çubuğu. Birimler satır ya da piksel olabilir.
pub struct ScrollBar {
    pub rect: Rect,
    /// İçeriğin toplam boyu
    pub total: i32,
    /// Görünen kısım
    pub page: i32,
    /// İlk görünen konum (0..total-page)
    pub pos: i32,
    drag: Option<(i32, i32)>,
    hover: bool,
}

impl Default for ScrollBar {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrollBar {
    pub const W: i32 = 10;

    pub fn new() -> ScrollBar {
        ScrollBar { rect: Rect::default(), total: 0, page: 0, pos: 0, drag: None, hover: false }
    }

    pub fn max_pos(&self) -> i32 {
        (self.total - self.page).max(0)
    }

    pub fn needed(&self) -> bool {
        self.total > self.page
    }

    pub fn clamp(&mut self) {
        self.pos = self.pos.clamp(0, self.max_pos());
    }

    fn thumb(&self) -> Rect {
        let r = self.rect;
        if !self.needed() {
            return r;
        }
        let h = (r.h as i64 * self.page as i64 / self.total.max(1) as i64).max(24).min(r.h as i64) as i32;
        let y = r.y + ((r.h - h) as i64 * self.pos as i64 / self.max_pos().max(1) as i64) as i32;
        Rect::new(r.x, y, r.w, h)
    }

    pub fn paint(&self, c: &mut Canvas) {
        if !self.needed() {
            return;
        }
        let t = self.thumb();
        let col = if self.drag.is_some() {
            mix(BORDER_ACTIVE, TEXT, 60)
        } else if self.hover {
            mix(BORDER_ACTIVE, TEXT, 30)
        } else {
            BORDER_ACTIVE
        };
        c.round_rect(Rect::new(t.x + 2, t.y + 2, t.w - 4, t.h - 4), (t.w - 4) / 2, col);
    }

    /// Konum değiştiyse `true`
    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        if !self.needed() {
            return false;
        }
        match ev.kind {
            MouseKind::Down if ev.button & 1 != 0 && self.rect.contains(ev.x, ev.y) => {
                let t = self.thumb();
                if t.contains(ev.x, ev.y) {
                    self.drag = Some((ev.y, self.pos));
                } else {
                    // Sayfa sayfa atla
                    let old = self.pos;
                    self.pos += if ev.y < t.y { -self.page } else { self.page };
                    self.clamp();
                    return old != self.pos;
                }
                true
            }
            MouseKind::Move => {
                let h = self.rect.contains(ev.x, ev.y);
                let mut ch = h != self.hover;
                self.hover = h;
                if let Some((y0, p0)) = self.drag {
                    let t = self.thumb();
                    let track = (self.rect.h - t.h).max(1);
                    let old = self.pos;
                    self.pos = p0 + ((ev.y - y0) as i64 * self.max_pos() as i64 / track as i64) as i32;
                    self.clamp();
                    ch |= old != self.pos;
                }
                ch
            }
            MouseKind::Up => {
                let was = self.drag.is_some();
                self.drag = None;
                was
            }
            _ => false,
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }
}

// ─────────────────────────────── Liste ───────────────────────────────

#[derive(Clone)]
pub struct ListItem {
    pub icon: Option<Icon>,
    pub text: String,
    /// Sağa yaslı ek bilgi
    pub detail: String,
    /// Metin rengi (0: varsayılan)
    pub color: u32,
}

impl ListItem {
    pub fn new(text: &str) -> ListItem {
        ListItem { icon: None, text: text.to_string(), detail: String::new(), color: 0 }
    }

    pub fn icon(mut self, i: Icon) -> ListItem {
        self.icon = Some(i);
        self
    }

    pub fn detail(mut self, d: &str) -> ListItem {
        self.detail = d.to_string();
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListEvent {
    None,
    /// Yalnızca görünüm değişti (yeniden çiz)
    Redraw,
    Select(usize),
    /// Çift tıklama ya da Enter
    Activate(usize),
}

pub struct ListView {
    pub rect: Rect,
    pub items: Vec<ListItem>,
    pub selected: Option<usize>,
    pub row_h: i32,
    pub focused: bool,
    pub bar: ScrollBar,
    hover: Option<usize>,
    /// Arka plan rengi
    pub bg: u32,
}

impl Default for ListView {
    fn default() -> Self {
        Self::new()
    }
}

impl ListView {
    pub fn new() -> ListView {
        ListView {
            rect: Rect::default(),
            items: Vec::new(),
            selected: None,
            row_h: 28,
            bg: WIN_BG,
            focused: false,
            bar: ScrollBar::new(),
            hover: None,
        }
    }

    pub fn set_items(&mut self, items: Vec<ListItem>) {
        self.items = items;
        self.selected = None;
        self.hover = None;
        self.bar.pos = 0;
        self.layout();
    }

    fn layout(&mut self) {
        let r = self.rect;
        self.bar.rect = Rect::new(r.right() - ScrollBar::W, r.y, ScrollBar::W, r.h);
        self.bar.total = self.items.len() as i32 * self.row_h;
        self.bar.page = r.h;
        self.bar.clamp();
    }

    pub fn set_rect(&mut self, r: Rect) {
        self.rect = r;
        self.layout();
    }

    /// Seçili satırı görünür yapar
    pub fn reveal(&mut self, i: usize) {
        let y = i as i32 * self.row_h;
        if y < self.bar.pos {
            self.bar.pos = y;
        } else if y + self.row_h > self.bar.pos + self.rect.h {
            self.bar.pos = y + self.row_h - self.rect.h;
        }
        self.bar.clamp();
    }

    pub fn select(&mut self, i: Option<usize>) {
        self.selected = i.filter(|&i| i < self.items.len());
        if let Some(i) = self.selected {
            self.reveal(i);
        }
    }

    fn row_at(&self, y: i32) -> Option<usize> {
        if y < self.rect.y || y >= self.rect.bottom() {
            return None;
        }
        let i = ((y - self.rect.y + self.bar.pos) / self.row_h) as usize;
        (i < self.items.len()).then_some(i)
    }

    pub fn paint(&mut self, c: &mut Canvas) {
        self.layout();
        let r = self.rect;
        let old = c.clip;
        c.set_clip(r.intersect(&old));
        c.fill(r, self.bg);
        let first = (self.bar.pos / self.row_h) as usize;
        let text_w = r.w - if self.bar.needed() { ScrollBar::W + 4 } else { 0 };
        let fh = Font::Regular.height();
        for i in first..self.items.len() {
            let y = r.y + i as i32 * self.row_h - self.bar.pos;
            if y >= r.bottom() {
                break;
            }
            let row = Rect::new(r.x + 4, y + 1, text_w - 8, self.row_h - 2);
            if self.selected == Some(i) {
                c.round_rect(row, 6, if self.focused { SELECTION } else { HOVER });
            } else if self.hover == Some(i) {
                c.round_rect(row, 6, SURFACE);
            }
            let it = &self.items[i];
            let mut x = row.x + 8;
            if let Some(ic) = it.icon {
                let s = (self.row_h - 8).min(20);
                icons::draw(c, ic, x, y + (self.row_h - s) / 2, s);
                x += s + 8;
            }
            let ty = y + (self.row_h - fh) / 2;
            let dw = if it.detail.is_empty() { 0 } else { Font::Small.width(&it.detail) + 12 };
            if dw > 0 {
                let sh = Font::Small.height();
                c.text(row.right() - dw + 4, y + (self.row_h - sh) / 2, &it.detail, MUTED, Font::Small);
            }
            let col = if it.color != 0 { it.color } else { TEXT };
            c.text_fit(x, ty, &it.text, col, Font::Regular, row.right() - dw - x - 4);
        }
        self.bar.paint(c);
        c.clip = old;
    }

    pub fn mouse(&mut self, ev: &MouseEv) -> ListEvent {
        self.layout();
        if self.bar.mouse(ev) {
            return ListEvent::Redraw;
        }
        if self.bar.dragging() {
            return ListEvent::None;
        }
        let inside = self.rect.contains(ev.x, ev.y);
        match ev.kind {
            MouseKind::Move => {
                let h = if inside { self.row_at(ev.y) } else { None };
                if h != self.hover {
                    self.hover = h;
                    return ListEvent::Redraw;
                }
                ListEvent::None
            }
            MouseKind::Wheel(d) if inside => {
                self.bar.pos += d * self.row_h * 3;
                self.bar.clamp();
                self.hover = self.row_at(ev.y);
                ListEvent::Redraw
            }
            MouseKind::Down if inside && ev.button & 1 != 0 => {
                self.focused = true;
                match self.row_at(ev.y) {
                    Some(i) => {
                        self.selected = Some(i);
                        if ev.double { ListEvent::Activate(i) } else { ListEvent::Select(i) }
                    }
                    None => ListEvent::Redraw,
                }
            }
            MouseKind::Down if !inside && ev.button & 1 != 0 => {
                if self.focused {
                    self.focused = false;
                    return ListEvent::Redraw;
                }
                ListEvent::None
            }
            _ => ListEvent::None,
        }
    }

    pub fn key(&mut self, ev: &KeyEv) -> ListEvent {
        if !self.focused || !ev.pressed || self.items.is_empty() {
            return ListEvent::None;
        }
        let n = self.items.len();
        let page = (self.rect.h / self.row_h).max(1) as usize;
        let cur = self.selected;
        let to = match ev.code {
            key::UP => cur.map(|i| i.saturating_sub(1)).unwrap_or(0),
            key::DOWN => cur.map(|i| (i + 1).min(n - 1)).unwrap_or(0),
            key::PAGE_UP => cur.unwrap_or(0).saturating_sub(page),
            key::PAGE_DOWN => (cur.unwrap_or(0) + page).min(n - 1),
            key::HOME => 0,
            key::END => n - 1,
            key::ENTER | key::KP_ENTER => {
                return cur.map(ListEvent::Activate).unwrap_or(ListEvent::None);
            }
            _ => return ListEvent::None,
        };
        self.select(Some(to));
        ListEvent::Select(to)
    }
}

// ─────────────────────────────── Menü ───────────────────────────────

#[derive(Clone)]
pub struct MenuItem {
    pub id: u32,
    pub label: String,
    pub shortcut: String,
    pub enabled: bool,
    /// Onay işareti (açma/kapama seçenekleri)
    pub checked: Option<bool>,
    pub separator: bool,
}

impl MenuItem {
    pub fn new(id: u32, label: &str) -> MenuItem {
        MenuItem {
            id,
            label: label.to_string(),
            shortcut: String::new(),
            enabled: true,
            checked: None,
            separator: false,
        }
    }

    pub fn key(mut self, s: &str) -> MenuItem {
        self.shortcut = s.to_string();
        self
    }

    pub fn check(mut self, on: bool) -> MenuItem {
        self.checked = Some(on);
        self
    }

    pub fn disabled(mut self) -> MenuItem {
        self.enabled = false;
        self
    }

    pub fn separator() -> MenuItem {
        MenuItem { separator: true, ..MenuItem::new(0, "") }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuEvent {
    None,
    Redraw,
    Chosen(u32),
    Closed,
}

/// Açılır menü (sağ tık menüsü ya da menü çubuğunun alt menüsü)
pub struct Menu {
    pub items: Vec<MenuItem>,
    pub open: bool,
    pub rect: Rect,
    hover: Option<usize>,
}

const MENU_ROW: i32 = 28;
const MENU_SEP: i32 = 9;

impl Menu {
    pub fn new(items: Vec<MenuItem>) -> Menu {
        Menu { items, open: false, rect: Rect::default(), hover: None }
    }

    fn size(&self) -> (i32, i32) {
        let mut w = 160;
        let mut h = 8;
        for it in &self.items {
            if it.separator {
                h += MENU_SEP;
            } else {
                let sw = if it.shortcut.is_empty() { 0 } else { Font::Small.width(&it.shortcut) + 24 };
                w = w.max(Font::Regular.width(&it.label) + sw + 48);
                h += MENU_ROW;
            }
        }
        (w, h)
    }

    /// (x, y) noktasında açar; `bounds` içine sığacak şekilde kaydırır.
    pub fn open_at(&mut self, x: i32, y: i32, bounds: Rect) {
        let (w, h) = self.size();
        let x = if x + w > bounds.right() { (bounds.right() - w).max(bounds.x) } else { x };
        let y = if y + h > bounds.bottom() { (y - h).max(bounds.y) } else { y };
        self.rect = Rect::new(x, y, w, h);
        self.open = true;
        self.hover = None;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.hover = None;
    }

    fn row_rects(&self) -> Vec<(usize, Rect)> {
        let mut y = self.rect.y + 4;
        let mut v = Vec::new();
        for (i, it) in self.items.iter().enumerate() {
            let h = if it.separator { MENU_SEP } else { MENU_ROW };
            v.push((i, Rect::new(self.rect.x + 4, y, self.rect.w - 8, h)));
            y += h;
        }
        v
    }

    pub fn paint(&self, c: &mut Canvas) {
        if !self.open {
            return;
        }
        let r = self.rect;
        // gölge
        for i in 1..6 {
            c.round_rect_alpha(r.offset(0, 3).inset(-i), 10 + i, 0x000000, 14);
        }
        c.round_rect(r, 8, BORDER_ACTIVE);
        c.round_rect(r.inset(1), 7, SURFACE);
        let fh = Font::Regular.height();
        for (i, row) in self.row_rects() {
            let it = &self.items[i];
            if it.separator {
                c.hline(row.x + 6, row.y + row.h / 2, row.w - 12, BORDER);
                continue;
            }
            if self.hover == Some(i) && it.enabled {
                c.round_rect(row, 5, SELECTION);
            }
            let col = if it.enabled { TEXT } else { MUTED };
            if let Some(on) = it.checked {
                if on {
                    let cx = row.x + 12;
                    let cy = row.y + row.h / 2;
                    c.line(cx - 4, cy, cx - 1, cy + 3, 2, ACCENT);
                    c.line(cx - 1, cy + 3, cx + 5, cy - 4, 2, ACCENT);
                }
            }
            c.text(row.x + 26, row.y + (row.h - fh) / 2, &it.label, col, Font::Regular);
            if !it.shortcut.is_empty() {
                let sw = Font::Small.width(&it.shortcut);
                let sh = Font::Small.height();
                c.text(row.right() - sw - 10, row.y + (row.h - sh) / 2, &it.shortcut, MUTED, Font::Small);
            }
        }
    }

    pub fn mouse(&mut self, ev: &MouseEv) -> MenuEvent {
        if !self.open {
            return MenuEvent::None;
        }
        let inside = self.rect.contains(ev.x, ev.y);
        let hit = self
            .row_rects()
            .into_iter()
            .find(|(i, r)| r.contains(ev.x, ev.y) && !self.items[*i].separator)
            .map(|(i, _)| i);
        match ev.kind {
            MouseKind::Move => {
                if hit != self.hover {
                    self.hover = hit;
                    return MenuEvent::Redraw;
                }
                MenuEvent::None
            }
            MouseKind::Down => {
                if !inside {
                    self.close();
                    return MenuEvent::Closed;
                }
                MenuEvent::None
            }
            MouseKind::Up => {
                if let Some(i) = hit
                    && self.items[i].enabled
                {
                    self.close();
                    return MenuEvent::Chosen(self.items[i].id);
                }
                MenuEvent::None
            }
            _ => MenuEvent::None,
        }
    }

    pub fn key(&mut self, ev: &KeyEv) -> MenuEvent {
        if !self.open || !ev.pressed {
            return MenuEvent::None;
        }
        let n = self.items.len();
        let usable = |i: usize| !self.items[i].separator && self.items[i].enabled;
        match ev.code {
            key::ESC => {
                self.close();
                MenuEvent::Closed
            }
            key::DOWN | key::UP => {
                let down = ev.code == key::DOWN;
                let mut i = self.hover.unwrap_or(if down { n - 1 } else { 0 });
                for _ in 0..n {
                    i = if down { (i + 1) % n } else { (i + n - 1) % n };
                    if usable(i) {
                        break;
                    }
                }
                self.hover = Some(i);
                MenuEvent::Redraw
            }
            key::ENTER | key::KP_ENTER => {
                if let Some(i) = self.hover
                    && usable(i)
                {
                    self.close();
                    return MenuEvent::Chosen(self.items[i].id);
                }
                MenuEvent::None
            }
            _ => MenuEvent::None,
        }
    }
}

/// Pencerenin üstündeki menü çubuğu ("Dosya  Düzen  Görünüm")
pub struct MenuBar {
    pub rect: Rect,
    pub menus: Vec<(String, Menu)>,
    open: Option<usize>,
    hover: Option<usize>,
}

impl MenuBar {
    pub const H: i32 = 30;

    pub fn new(menus: Vec<(&str, Vec<MenuItem>)>) -> MenuBar {
        MenuBar {
            rect: Rect::default(),
            menus: menus.into_iter().map(|(t, i)| (t.to_string(), Menu::new(i))).collect(),
            open: None,
            hover: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Bir öğeyi bulur (onay durumunu değiştirmek için)
    pub fn item_mut(&mut self, id: u32) -> Option<&mut MenuItem> {
        self.menus.iter_mut().flat_map(|(_, m)| m.items.iter_mut()).find(|i| i.id == id && !i.separator)
    }

    fn titles(&self) -> Vec<Rect> {
        let mut x = self.rect.x + 6;
        self.menus
            .iter()
            .map(|(t, _)| {
                let w = Font::Regular.width(t) + 20;
                let r = Rect::new(x, self.rect.y + 3, w, self.rect.h - 6);
                x += w;
                r
            })
            .collect()
    }

    pub fn paint_bar(&self, c: &mut Canvas) {
        c.fill(self.rect, SURFACE);
        c.hline(self.rect.x, self.rect.bottom() - 1, self.rect.w, BORDER);
        let fh = Font::Regular.height();
        for (i, r) in self.titles().into_iter().enumerate() {
            if self.open == Some(i) {
                c.round_rect(r, 5, SELECTION);
            } else if self.hover == Some(i) {
                c.round_rect(r, 5, HOVER);
            }
            c.text(r.x + 10, r.y + (r.h - fh) / 2, &self.menus[i].0, TEXT, Font::Regular);
        }
    }

    /// Açık alt menüyü çizer (içerik çizildikten sonra çağrılmalı)
    pub fn paint_menu(&self, c: &mut Canvas) {
        if let Some(i) = self.open {
            self.menus[i].1.paint(c);
        }
    }

    fn open_menu(&mut self, i: usize, bounds: Rect) {
        let r = self.titles()[i];
        for (_, m) in self.menus.iter_mut() {
            m.close();
        }
        self.menus[i].1.open_at(r.x, self.rect.bottom(), bounds);
        self.open = Some(i);
    }

    /// `bounds`: menünün sığması gereken alan (tüm istemci alanı)
    pub fn mouse(&mut self, ev: &MouseEv, bounds: Rect) -> MenuEvent {
        let titles = self.titles();
        let on_title = titles.iter().position(|r| r.contains(ev.x, ev.y));
        if let Some(i) = self.open {
            match ev.kind {
                MouseKind::Move => {
                    if let Some(t) = on_title
                        && t != i
                    {
                        self.open_menu(t, bounds);
                        return MenuEvent::Redraw;
                    }
                }
                MouseKind::Down if on_title.is_some() => {
                    self.menus[i].1.close();
                    self.open = None;
                    return MenuEvent::Closed;
                }
                _ => {}
            }
            let r = self.menus[i].1.mouse(ev);
            if matches!(r, MenuEvent::Chosen(_) | MenuEvent::Closed) {
                self.open = None;
            }
            return r;
        }
        match ev.kind {
            MouseKind::Move => {
                if on_title != self.hover {
                    self.hover = on_title;
                    return MenuEvent::Redraw;
                }
                MenuEvent::None
            }
            MouseKind::Down if ev.button & 1 != 0 => {
                if let Some(t) = on_title {
                    self.open_menu(t, bounds);
                    return MenuEvent::Redraw;
                }
                MenuEvent::None
            }
            _ => MenuEvent::None,
        }
    }

    pub fn key(&mut self, ev: &KeyEv, bounds: Rect) -> MenuEvent {
        let Some(i) = self.open else { return MenuEvent::None };
        if ev.pressed && (ev.code == key::LEFT || ev.code == key::RIGHT) {
            let n = self.menus.len();
            let j = if ev.code == key::RIGHT { (i + 1) % n } else { (i + n - 1) % n };
            self.open_menu(j, bounds);
            return MenuEvent::Redraw;
        }
        let r = self.menus[i].1.key(ev);
        if matches!(r, MenuEvent::Chosen(_) | MenuEvent::Closed) {
            self.open = None;
        }
        r
    }
}

// ─────────────────────────────── Onay kutusu, anahtar, kaydırıcı ───────────────────────────────

pub struct Checkbox {
    pub rect: Rect,
    pub label: String,
    pub checked: bool,
    hover: bool,
}

impl Checkbox {
    pub fn new(label: &str, checked: bool) -> Checkbox {
        Checkbox { rect: Rect::default(), label: label.to_string(), checked, hover: false }
    }

    pub fn paint(&self, c: &mut Canvas) {
        let r = self.rect;
        let b = Rect::new(r.x, r.y + (r.h - 18) / 2, 18, 18);
        if self.checked {
            c.round_rect(b, 5, ACCENT);
            let (cx, cy) = (b.x + 9, b.y + 9);
            c.line(cx - 5, cy, cx - 1, cy + 4, 2, INSET);
            c.line(cx - 1, cy + 4, cx + 5, cy - 4, 2, INSET);
        } else {
            c.round_rect(b, 5, if self.hover { ACCENT } else { BORDER_ACTIVE });
            c.round_rect(b.inset(2), 3, INSET);
        }
        let fh = Font::Regular.height();
        c.text(b.right() + 10, r.y + (r.h - fh) / 2, &self.label, TEXT, Font::Regular);
    }

    /// Durum değiştiyse `true`
    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        let inside = self.rect.contains(ev.x, ev.y);
        if ev.kind == MouseKind::Move {
            self.hover = inside;
        }
        if ev_up(ev) && inside {
            self.checked = !self.checked;
            return true;
        }
        false
    }
}

/// Açma/kapama anahtarı
pub struct Switch {
    pub rect: Rect,
    pub on: bool,
}

impl Switch {
    pub const W: i32 = 42;
    pub const H: i32 = 24;

    pub fn new(on: bool) -> Switch {
        Switch { rect: Rect::default(), on }
    }

    pub fn paint(&self, c: &mut Canvas) {
        let r = Rect::new(self.rect.x, self.rect.y + (self.rect.h - Self::H) / 2, Self::W, Self::H);
        c.round_rect(r, Self::H / 2, if self.on { ACCENT } else { BORDER_ACTIVE });
        let kx = if self.on { r.right() - Self::H / 2 } else { r.x + Self::H / 2 };
        c.circle(kx, r.y + Self::H / 2, Self::H / 2 - 3, WHITE);
    }

    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        if ev_up(ev) && self.rect.contains(ev.x, ev.y) {
            self.on = !self.on;
            return true;
        }
        false
    }
}

/// Yatay kaydırıcı
pub struct Slider {
    pub rect: Rect,
    pub min: i32,
    pub max: i32,
    pub value: i32,
    drag: bool,
}

impl Slider {
    pub fn new(min: i32, max: i32, value: i32) -> Slider {
        Slider { rect: Rect::default(), min, max, value: value.clamp(min, max), drag: false }
    }

    fn track(&self) -> Rect {
        Rect::new(self.rect.x + 9, self.rect.y + self.rect.h / 2 - 2, self.rect.w - 18, 4)
    }

    pub fn paint(&self, c: &mut Canvas) {
        let t = self.track();
        c.round_rect(t, 2, BORDER_ACTIVE);
        let span = (self.max - self.min).max(1);
        let fx = t.x + ((self.value - self.min) as i64 * t.w as i64 / span as i64) as i32;
        c.round_rect(Rect::new(t.x, t.y, fx - t.x, t.h), 2, ACCENT);
        c.circle(fx, t.y + 2, 8, if self.drag { WHITE } else { TEXT });
    }

    fn set_from(&mut self, x: i32) -> bool {
        let t = self.track();
        let span = (self.max - self.min).max(1);
        let v = self.min + (((x - t.x).clamp(0, t.w)) as i64 * span as i64 / t.w.max(1) as i64) as i32;
        let ch = v != self.value;
        self.value = v;
        ch
    }

    /// Değer değiştiyse `true`
    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        match ev.kind {
            MouseKind::Down if ev.button & 1 != 0 && self.rect.contains(ev.x, ev.y) => {
                self.drag = true;
                self.set_from(ev.x);
                true
            }
            MouseKind::Move if self.drag => self.set_from(ev.x),
            MouseKind::Up if self.drag => {
                self.drag = false;
                true
            }
            MouseKind::Wheel(d) if self.rect.contains(ev.x, ev.y) => {
                let step = ((self.max - self.min) / 20).max(1);
                let old = self.value;
                self.value = (self.value - d * step).clamp(self.min, self.max);
                old != self.value
            }
            _ => false,
        }
    }
}

// ─────────────────────────────── Sekmeler ───────────────────────────────

pub struct Tabs {
    pub rect: Rect,
    pub labels: Vec<String>,
    pub current: usize,
    hover: Option<usize>,
}

impl Tabs {
    pub fn new(labels: &[&str]) -> Tabs {
        Tabs { rect: Rect::default(), labels: labels.iter().map(|s| s.to_string()).collect(), current: 0, hover: None }
    }

    fn rects(&self) -> Vec<Rect> {
        let mut x = self.rect.x;
        self.labels
            .iter()
            .map(|l| {
                let w = Font::Regular.width(l) + 28;
                let r = Rect::new(x, self.rect.y, w, self.rect.h);
                x += w + 4;
                r
            })
            .collect()
    }

    pub fn paint(&self, c: &mut Canvas) {
        let fh = Font::Regular.height();
        for (i, r) in self.rects().into_iter().enumerate() {
            let cur = i == self.current;
            if cur {
                c.round_rect(r, 7, SELECTION);
            } else if self.hover == Some(i) {
                c.round_rect(r, 7, HOVER);
            }
            let f = if cur { Font::Bold } else { Font::Regular };
            c.text(r.x + 14, r.y + (r.h - fh) / 2, &self.labels[i], if cur { WHITE } else { TEXT_DIM }, f);
        }
    }

    /// Sekme değiştiyse `true`
    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        let hit = self.rects().iter().position(|r| r.contains(ev.x, ev.y));
        if ev.kind == MouseKind::Move {
            self.hover = hit;
        }
        if ev_down(ev)
            && let Some(i) = hit
            && i != self.current
        {
            self.current = i;
            return true;
        }
        false
    }
}

// ─────────────────────────────── Çok satırlı düzenleyici ───────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub line: usize,
    /// Satır içi bayt konumu
    pub col: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

struct Snapshot {
    lines: Vec<String>,
    cursor: Pos,
}

/// Çok satırlı metin düzenleyici (Not Defteri'nin çekirdeği): seçim, pano,
/// geri al/yinele, satır numaraları, sözcük atlama, arama.
pub struct TextArea {
    pub rect: Rect,
    pub lines: Vec<String>,
    pub font: Font,
    pub focused: bool,
    pub line_numbers: bool,
    pub modified: bool,
    pub cursor: Pos,
    anchor: Option<Pos>,
    pub bar: ScrollBar,
    scroll_x: i32,
    goal_x: Option<i32>,
    dragging: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_kind: EditKind,
}

impl Default for TextArea {
    fn default() -> Self {
        Self::new()
    }
}

impl TextArea {
    pub fn new() -> TextArea {
        TextArea {
            rect: Rect::default(),
            lines: vec![String::new()],
            font: Font::Mono,
            focused: true,
            line_numbers: true,
            modified: false,
            cursor: Pos::default(),
            anchor: None,
            bar: ScrollBar::new(),
            scroll_x: 0,
            goal_x: None,
            dragging: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_kind: EditKind::Other,
        }
    }

    pub fn set_text(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n");
        self.lines = s.split('\n').map(|l| l.replace('\t', "    ")).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor = Pos::default();
        self.anchor = None;
        self.bar.pos = 0;
        self.scroll_x = 0;
        self.undo.clear();
        self.redo.clear();
        self.modified = false;
        self.last_kind = EditKind::Other;
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    fn line_h(&self) -> i32 {
        self.font.height() + 2
    }

    fn gutter(&self) -> i32 {
        if !self.line_numbers {
            return 8;
        }
        let digits = format!("{}", self.lines.len()).len().max(3) as i32;
        digits * Font::Mono.char_w() + 20
    }

    fn text_rect(&self) -> Rect {
        let r = self.rect;
        let g = self.gutter();
        Rect::new(r.x + g, r.y, r.w - g - ScrollBar::W, r.h)
    }

    fn layout(&mut self) {
        let r = self.rect;
        self.bar.rect = Rect::new(r.right() - ScrollBar::W, r.y, ScrollBar::W, r.h);
        self.bar.total = self.lines.len() as i32 + (r.h / self.line_h()) - 1;
        self.bar.page = r.h / self.line_h();
        self.bar.clamp();
    }

    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        if a == self.cursor {
            return None;
        }
        Some((a.min(self.cursor), a.max(self.cursor)))
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection()?;
        Some(self.range_text(a, b))
    }

    fn range_text(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            return self.lines[a.line][a.col..b.col].to_string();
        }
        let mut s = String::from(&self.lines[a.line][a.col..]);
        for l in a.line + 1..b.line {
            s.push('\n');
            s.push_str(&self.lines[l]);
        }
        s.push('\n');
        s.push_str(&self.lines[b.line][..b.col]);
        s
    }

    fn snapshot(&mut self, kind: EditKind) {
        if kind == EditKind::Other || kind != self.last_kind || self.undo.is_empty() {
            self.undo.push(Snapshot { lines: self.lines.clone(), cursor: self.cursor });
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.last_kind = kind;
        self.redo.clear();
        self.modified = true;
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.redo.push(Snapshot { lines: core::mem::replace(&mut self.lines, s.lines), cursor: self.cursor });
        self.cursor = s.cursor;
        self.anchor = None;
        self.last_kind = EditKind::Other;
        self.modified = true;
        self.clamp_cursor();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.undo.push(Snapshot { lines: core::mem::replace(&mut self.lines, s.lines), cursor: self.cursor });
        self.cursor = s.cursor;
        self.anchor = None;
        self.last_kind = EditKind::Other;
        self.modified = true;
        self.clamp_cursor();
        true
    }

    fn clamp_cursor(&mut self) {
        self.cursor.line = self.cursor.line.min(self.lines.len() - 1);
        self.cursor.col = self.cursor.col.min(self.lines[self.cursor.line].len());
        while !self.lines[self.cursor.line].is_char_boundary(self.cursor.col) {
            self.cursor.col -= 1;
        }
    }

    fn delete_range(&mut self, a: Pos, b: Pos) {
        if a.line == b.line {
            self.lines[a.line].replace_range(a.col..b.col, "");
        } else {
            let tail = self.lines[b.line][b.col..].to_string();
            self.lines[a.line].truncate(a.col);
            self.lines[a.line].push_str(&tail);
            self.lines.drain(a.line + 1..=b.line);
        }
        self.cursor = a;
    }

    fn delete_selection(&mut self) -> bool {
        if let Some((a, b)) = self.selection() {
            self.delete_range(a, b);
            self.anchor = None;
            return true;
        }
        self.anchor = None;
        false
    }

    /// Metni imlece ekler (seçim varsa yerine)
    pub fn insert(&mut self, s: &str) {
        self.snapshot(if s.len() == 1 && s != "\n" { EditKind::Insert } else { EditKind::Other });
        self.delete_selection();
        let s = s.replace("\r\n", "\n").replace('\t', "    ");
        let mut parts = s.split('\n');
        let first = parts.next().unwrap_or("");
        let line = self.cursor.line;
        let tail = self.lines[line][self.cursor.col..].to_string();
        self.lines[line].truncate(self.cursor.col);
        self.lines[line].push_str(first);
        let mut cur_line = line;
        let mut col = self.lines[line].len();
        for p in parts {
            cur_line += 1;
            self.lines.insert(cur_line, p.to_string());
            col = p.len();
        }
        self.lines[cur_line].push_str(&tail);
        self.cursor = Pos { line: cur_line, col };
        self.goal_x = None;
    }

    /// Seçimi siler ve metnini döner
    pub fn cut(&mut self) -> Option<String> {
        let t = self.selected_text()?;
        self.snapshot(EditKind::Other);
        self.delete_selection();
        self.reveal();
        Some(t)
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(Pos::default());
        let l = self.lines.len() - 1;
        self.cursor = Pos { line: l, col: self.lines[l].len() };
    }

    fn x_of(&self, p: Pos) -> i32 {
        self.font.width(&self.lines[p.line][..p.col])
    }

    fn col_at(&self, line: usize, x: i32) -> usize {
        let s = &self.lines[line];
        byte_of(s, self.font.hit(s, x))
    }

    /// İmleci görünür alana getirir
    pub fn reveal(&mut self) {
        self.layout();
        let page = self.bar.page.max(1);
        let l = self.cursor.line as i32;
        if l < self.bar.pos {
            self.bar.pos = l;
        } else if l >= self.bar.pos + page {
            self.bar.pos = l - page + 1;
        }
        self.bar.clamp();
        let tw = self.text_rect().w - 8;
        let cx = self.x_of(self.cursor);
        if cx - self.scroll_x > tw {
            self.scroll_x = cx - tw + 40;
        }
        if cx < self.scroll_x {
            self.scroll_x = (cx - 40).max(0);
        }
    }

    /// `needle` metnini imleçten sonra arar (büyük/küçük harf duyarsız);
    /// bulunursa seçer.
    pub fn find_next(&mut self, needle: &str) -> bool {
        if needle.is_empty() {
            return false;
        }
        let nl = needle.to_lowercase();
        let start = self.selection().map(|(_, b)| b).unwrap_or(self.cursor);
        let n = self.lines.len();
        for k in 0..=n {
            let li = (start.line + k) % n;
            let line = self.lines[li].to_lowercase();
            // Küçük harfe çevirme bayt uzunluğunu değiştirebilir (İ → i̇);
            // eşleşmeyi karakter sayısıyla geri eşleriz.
            let from = if k == 0 { line.char_indices().nth(self.lines[li][..start.col].chars().count()).map(|(b, _)| b).unwrap_or(line.len()) } else { 0 };
            if let Some(off) = line[from..].find(&nl) {
                let cstart = line[..from + off].chars().count();
                let clen = nl.chars().count();
                let a = byte_of(&self.lines[li], cstart);
                let b = byte_of(&self.lines[li], cstart + clen);
                self.anchor = Some(Pos { line: li, col: a });
                self.cursor = Pos { line: li, col: b };
                self.reveal();
                return true;
            }
        }
        false
    }

    pub fn paint(&mut self, c: &mut Canvas) {
        self.layout();
        let r = self.rect;
        let old = c.clip;
        c.set_clip(r.intersect(&old));
        c.fill(r, TERM_BG);
        let lh = self.line_h();
        let g = self.gutter();
        let tr = self.text_rect();
        let fh = self.font.height();
        if self.line_numbers {
            c.fill(Rect::new(r.x, r.y, g - 8, r.h), INSET);
        }
        let sel = self.selection();
        let first = self.bar.pos.max(0) as usize;
        for li in first..self.lines.len() {
            let y = r.y + (li - first) as i32 * lh;
            if y >= r.bottom() {
                break;
            }
            let cur_line = li == self.cursor.line;
            if self.line_numbers {
                let n = format!("{}", li + 1);
                let nw = Font::Mono.width(&n);
                c.text(r.x + g - 16 - nw, y + 1, &n, if cur_line { TEXT_DIM } else { BORDER_ACTIVE }, Font::Mono);
            }
            c.set_clip(tr.intersect(&old));
            if cur_line && self.focused && sel.is_none() {
                c.fill(Rect::new(tr.x, y, tr.w, lh), SURFACE);
            }
            let x0 = tr.x + 4 - self.scroll_x;
            if let Some((a, b)) = sel
                && li >= a.line
                && li <= b.line
            {
                let s = if li == a.line { self.x_of(a) } else { 0 };
                let e = if li == b.line { self.x_of(b) } else { self.font.width(&self.lines[li]) + 8 };
                c.fill(Rect::new(x0 + s, y, (e - s).max(0), lh), SELECTION);
            }
            c.text(x0, y + (lh - fh) / 2, &self.lines[li], TERM_FG, self.font);
            if cur_line && self.focused {
                let cx = x0 + self.x_of(self.cursor);
                c.fill(Rect::new(cx, y + 1, 2, lh - 2), ACCENT);
            }
            c.set_clip(r.intersect(&old));
        }
        self.bar.paint(c);
        c.clip = old;
    }

    fn pos_at(&self, x: i32, y: i32) -> Pos {
        let lh = self.line_h();
        let line = ((y - self.rect.y).max(0) / lh + self.bar.pos) as usize;
        let line = line.min(self.lines.len() - 1);
        let tr = self.text_rect();
        let col = self.col_at(line, x - tr.x - 4 + self.scroll_x);
        Pos { line, col }
    }

    /// Yeniden çizim gerekiyorsa `true`
    pub fn mouse(&mut self, ev: &MouseEv) -> bool {
        self.layout();
        if self.bar.mouse(ev) {
            return true;
        }
        if self.bar.dragging() {
            return false;
        }
        let inside = self.rect.contains(ev.x, ev.y);
        match ev.kind {
            MouseKind::Wheel(d) if inside => {
                self.bar.pos += d * 3;
                self.bar.clamp();
                true
            }
            MouseKind::Down if ev.button & 1 != 0 && inside => {
                self.focused = true;
                let p = self.pos_at(ev.x, ev.y);
                if ev.double {
                    let (a, b) = word_at(&self.lines[p.line], p.col);
                    self.anchor = Some(Pos { line: p.line, col: a });
                    self.cursor = Pos { line: p.line, col: b };
                } else {
                    self.cursor = p;
                    self.anchor = Some(p);
                    self.dragging = true;
                }
                self.goal_x = None;
                true
            }
            MouseKind::Move if self.dragging => {
                let p = self.pos_at(ev.x, ev.y.clamp(self.rect.y - 1, self.rect.bottom()));
                let ch = p != self.cursor;
                self.cursor = p;
                if ch {
                    self.reveal();
                }
                ch
            }
            MouseKind::Up => {
                self.dragging = false;
                false
            }
            _ => false,
        }
    }

    /// Klavye; yeniden çizim gerekiyorsa `true`. Ctrl+C/X/V/Z/Y/A burada
    /// işlenir.
    pub fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) -> bool {
        if !self.focused || !ev.pressed {
            return false;
        }
        let shift = ev.shift();
        let ctrl = ev.ctrl();
        if let Some(ch) = ev.ctrl_letter() {
            match ch {
                'a' => {
                    self.select_all();
                    return true;
                }
                'c' | 'x' => {
                    if let Some(t) = self.selected_text() {
                        ctx.actions.push(Action::CopyText(t));
                        if ch == 'x' {
                            self.snapshot(EditKind::Other);
                            self.delete_selection();
                            self.reveal();
                            return true;
                        }
                    }
                    return false;
                }
                'v' => {
                    ctx.actions.push(Action::RequestPaste);
                    return false;
                }
                'z' => {
                    let r = if shift { self.redo() } else { self.undo() };
                    self.reveal();
                    return r;
                }
                'y' => {
                    let r = self.redo();
                    self.reveal();
                    return r;
                }
                _ => {}
            }
        }
        let start_sel = |me: &mut TextArea| {
            if shift {
                if me.anchor.is_none() {
                    me.anchor = Some(me.cursor);
                }
            } else {
                me.anchor = None;
            }
        };
        let page = self.bar.page.max(1) as usize;
        let cur = self.cursor;
        match ev.code {
            key::LEFT | key::RIGHT | key::UP | key::DOWN | key::HOME | key::END | key::PAGE_UP | key::PAGE_DOWN => {
                if !shift
                    && let Some((a, b)) = self.selection()
                    && (ev.code == key::LEFT || ev.code == key::RIGHT)
                {
                    self.cursor = if ev.code == key::LEFT { a } else { b };
                    self.anchor = None;
                    self.reveal();
                    return true;
                }
                start_sel(self);
                let line = &self.lines[cur.line];
                let mut keep_goal = false;
                self.cursor = match ev.code {
                    key::LEFT => {
                        if cur.col > 0 {
                            Pos { line: cur.line, col: if ctrl { prev_word(line, cur.col) } else { prev_char(line, cur.col) } }
                        } else if cur.line > 0 {
                            Pos { line: cur.line - 1, col: self.lines[cur.line - 1].len() }
                        } else {
                            cur
                        }
                    }
                    key::RIGHT => {
                        if cur.col < line.len() {
                            Pos { line: cur.line, col: if ctrl { next_word(line, cur.col) } else { next_char(line, cur.col) } }
                        } else if cur.line + 1 < self.lines.len() {
                            Pos { line: cur.line + 1, col: 0 }
                        } else {
                            cur
                        }
                    }
                    key::HOME => {
                        if ctrl {
                            Pos::default()
                        } else {
                            // Önce girintinin sonuna, sonra satır başına
                            let ind = line.len() - line.trim_start().len();
                            Pos { line: cur.line, col: if cur.col == ind { 0 } else { ind } }
                        }
                    }
                    key::END => {
                        if ctrl {
                            let l = self.lines.len() - 1;
                            Pos { line: l, col: self.lines[l].len() }
                        } else {
                            Pos { line: cur.line, col: line.len() }
                        }
                    }
                    _ => {
                        keep_goal = true;
                        let gx = *self.goal_x.get_or_insert(self.font.width(&line[..cur.col]));
                        let nl = match ev.code {
                            key::UP => cur.line.saturating_sub(1),
                            key::DOWN => (cur.line + 1).min(self.lines.len() - 1),
                            key::PAGE_UP => cur.line.saturating_sub(page),
                            _ => (cur.line + page).min(self.lines.len() - 1),
                        };
                        Pos { line: nl, col: self.col_at(nl, gx) }
                    }
                };
                if !keep_goal {
                    self.goal_x = None;
                }
                self.last_kind = EditKind::Other;
                self.reveal();
                true
            }
            key::ENTER | key::KP_ENTER => {
                let line = &self.lines[cur.line];
                let indent: String = line.chars().take_while(|c| *c == ' ').collect();
                let indent = if indent.len() > cur.col { String::new() } else { indent };
                self.insert(&format!("\n{indent}"));
                self.reveal();
                true
            }
            key::TAB => {
                self.insert("    ");
                self.reveal();
                true
            }
            key::BACKSPACE => {
                if self.selection().is_some() {
                    self.snapshot(EditKind::Other);
                    self.delete_selection();
                } else if cur.col > 0 || cur.line > 0 {
                    self.snapshot(EditKind::Delete);
                    let from = if cur.col > 0 {
                        let l = &self.lines[cur.line];
                        Pos { line: cur.line, col: if ctrl { prev_word(l, cur.col) } else { prev_char(l, cur.col) } }
                    } else {
                        Pos { line: cur.line - 1, col: self.lines[cur.line - 1].len() }
                    };
                    self.delete_range(from, cur);
                } else {
                    return false;
                }
                self.goal_x = None;
                self.reveal();
                true
            }
            key::DELETE => {
                if self.selection().is_some() {
                    self.snapshot(EditKind::Other);
                    self.delete_selection();
                } else {
                    let l = &self.lines[cur.line];
                    let to = if cur.col < l.len() {
                        Pos { line: cur.line, col: if ctrl { next_word(l, cur.col) } else { next_char(l, cur.col) } }
                    } else if cur.line + 1 < self.lines.len() {
                        Pos { line: cur.line + 1, col: 0 }
                    } else {
                        return false;
                    };
                    self.snapshot(EditKind::Delete);
                    self.delete_range(cur, to);
                }
                self.reveal();
                true
            }
            _ => match ev.ch {
                Some(ch) if !ch.is_control() && (!ctrl || ev.alt()) => {
                    let mut b = [0u8; 4];
                    self.insert(ch.encode_utf8(&mut b));
                    self.reveal();
                    true
                }
                _ => false,
            },
        }
    }

    pub fn paste(&mut self, s: &str) {
        if !s.is_empty() {
            self.insert(s);
            self.reveal();
        }
    }
}

// ─────────────────────────────── İleti kutusu ───────────────────────────────

/// Pencere içinde açılan kalıcı ileti kutusu ("Kaydedilsin mi?")
pub struct MessageBox {
    pub title: String,
    pub text: String,
    pub buttons: Vec<Button>,
    pub rect: Rect,
}

impl MessageBox {
    /// İlk düğme vurgulu (varsayılan) olur.
    pub fn new(title: &str, text: &str, buttons: &[&str]) -> MessageBox {
        let mut bs: Vec<Button> = buttons.iter().map(|b| Button::new(b)).collect();
        if let Some(b) = bs.first_mut() {
            b.accent = true;
        }
        MessageBox { title: title.to_string(), text: text.to_string(), buttons: bs, rect: Rect::default() }
    }

    fn layout(&mut self, area: Rect) {
        let w = 400.min(area.w - 20);
        let lines = crate::gfx::wrap(&self.text, Font::Regular, w - 40).len() as i32;
        let h = 56 + lines * Font::Regular.height() + 70;
        self.rect = Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h);
        let mut x = self.rect.right() - 20;
        for b in self.buttons.iter_mut() {
            let bw = b.pref_w().max(90);
            x -= bw;
            b.rect = Rect::new(x, self.rect.bottom() - 52, bw, 34);
            x -= 10;
        }
    }

    pub fn paint(&mut self, c: &mut Canvas, area: Rect) {
        self.layout(area);
        c.blend(area, 0x000000, 110);
        let r = self.rect;
        c.round_rect(r, 12, BORDER_ACTIVE);
        c.round_rect(r.inset(1), 11, SURFACE);
        c.text(r.x + 20, r.y + 18, &self.title, WHITE, Font::Bold);
        c.text_wrap(r.x + 20, r.y + 48, &self.text, TEXT_DIM, Font::Regular, r.w - 40);
        for b in &self.buttons {
            b.paint(c);
        }
    }

    /// Basılan düğmenin indeksi
    pub fn mouse(&mut self, ev: &MouseEv) -> Option<usize> {
        for (i, b) in self.buttons.iter_mut().enumerate() {
            if b.mouse(ev) {
                return Some(i);
            }
        }
        None
    }

    /// Enter: ilk düğme; Esc: son düğme
    pub fn key(&mut self, ev: &KeyEv) -> Option<usize> {
        if !ev.pressed {
            return None;
        }
        match ev.code {
            key::ENTER | key::KP_ENTER => Some(0),
            key::ESC => Some(self.buttons.len().saturating_sub(1)),
            _ => None,
        }
    }
}

// ─────────────────────────────── Dosya seçme penceresi ───────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileMode {
    Open,
    Save,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DialogEvent {
    None,
    Redraw,
    Done(String),
    Cancel,
}

/// Dosya aç/kaydet penceresi: klasör listesi, üst klasöre çıkma, dosya adı
/// kutusu, uzantı süzgeci.
pub struct FileDialog {
    pub mode: FileMode,
    pub dir: String,
    /// İzin verilen uzantılar (küçük harf, noktasız); boşsa hepsi
    pub filter: Vec<String>,
    list: ListView,
    name: TextInput,
    ok: Button,
    cancel: Button,
    up: Button,
    rect: Rect,
    entries: Vec<(String, bool)>,
    error: String,
}

impl FileDialog {
    pub fn new(mode: FileMode, dir: &str, filter: &[&str]) -> FileDialog {
        let mut d = FileDialog {
            mode,
            dir: dir.to_string(),
            filter: filter.iter().map(|s| s.to_string()).collect(),
            list: ListView::new(),
            name: TextInput::new(dil!("Dosya adı", "File name")),
            ok: Button::new(if mode == FileMode::Open { dil!("Aç", "Open") } else { dil!("Kaydet", "Save") }).accent(),
            cancel: Button::new(dil!("İptal", "Cancel")),
            up: Button::new("").with_icon(Icon::Folder),
            rect: Rect::default(),
            entries: Vec::new(),
            error: String::new(),
        };
        d.name.focused = mode == FileMode::Save;
        d.list.focused = mode == FileMode::Open;
        d.refresh();
        d
    }

    pub fn set_name(&mut self, n: &str) {
        self.name.set_text(n);
        self.name.select_all();
    }

    fn refresh(&mut self) {
        let mut v: Vec<(String, bool)> = match larp::fs::read_dir(&self.dir) {
            Ok(es) => es
                .into_iter()
                .filter(|e| !e.name.starts_with('.'))
                .map(|e| {
                    let d = e.is_dir() || larp::fs::is_dir(&larp::fs::join(&self.dir, &e.name));
                    (e.name, d)
                })
                .filter(|(n, d)| *d || self.filter.is_empty() || self.filter.iter().any(|f| n.to_lowercase().ends_with(&format!(".{f}"))))
                .collect(),
            Err(e) => {
                self.error = format!("{}: {}", self.dir, e);
                Vec::new()
            }
        };
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        self.list.set_items(
            v.iter()
                .map(|(n, d)| ListItem::new(n).icon(if *d { Icon::Folder } else { file_icon(n) }))
                .collect(),
        );
        self.entries = v;
    }

    fn enter(&mut self, name: &str) {
        self.dir = if name == ".." {
            match self.dir.rfind('/') {
                Some(0) | None => "/".to_string(),
                Some(i) => self.dir[..i].to_string(),
            }
        } else {
            larp::fs::join(&self.dir, name)
        };
        self.error.clear();
        self.refresh();
    }

    fn layout(&mut self, area: Rect) {
        let w = 520.min(area.w - 16);
        let h = 420.min(area.h - 16);
        self.rect = Rect::new(area.x + (area.w - w) / 2, area.y + (area.h - h) / 2, w, h);
        let r = self.rect;
        self.up.rect = Rect::new(r.x + 16, r.y + 46, 34, 30);
        self.list.set_rect(Rect::new(r.x + 16, r.y + 84, r.w - 32, r.h - 84 - 100));
        self.name.rect = Rect::new(r.x + 16, r.bottom() - 92, r.w - 32, 32);
        self.cancel.rect = Rect::new(r.right() - 16 - 100, r.bottom() - 48, 100, 34);
        self.ok.rect = Rect::new(r.right() - 16 - 210, r.bottom() - 48, 100, 34);
    }

    pub fn paint(&mut self, c: &mut Canvas, area: Rect) {
        self.layout(area);
        c.blend(area, 0x000000, 110);
        let r = self.rect;
        c.round_rect(r, 12, BORDER_ACTIVE);
        c.round_rect(r.inset(1), 11, SURFACE);
        let title = if self.mode == FileMode::Open { dil!("Dosya Aç", "Open File") } else { dil!("Farklı Kaydet", "Save As") };
        c.text(r.x + 16, r.y + 14, title, WHITE, Font::Bold);
        self.up.paint(c);
        c.text(self.up.rect.right() + 10, self.up.rect.y + 7, "↑", MUTED, Font::Regular);
        c.text_fit(self.up.rect.right() + 26, self.up.rect.y + 6, &self.dir, TEXT_DIM, Font::Regular, r.right() - self.up.rect.right() - 44);
        c.round_rect(self.list.rect.inset(-1), 6, BORDER);
        self.list.paint(c);
        self.name.paint(c);
        if !self.error.is_empty() {
            c.text_fit(r.x + 16, r.bottom() - 40, &self.error, RED, Font::Small, r.w - 250);
        }
        self.ok.paint(c);
        self.cancel.paint(c);
    }

    fn accept(&mut self) -> DialogEvent {
        let n = self.name.text.trim().to_string();
        if n.is_empty() {
            if let Some(i) = self.list.selected
                && self.entries[i].1
            {
                let name = self.entries[i].0.clone();
                self.enter(&name);
                return DialogEvent::Redraw;
            }
            self.error = dil!("Bir dosya adı yazın", "Type a file name").into();
            return DialogEvent::Redraw;
        }
        let path = if n.starts_with('/') { n } else { larp::fs::join(&self.dir, &n) };
        if larp::fs::is_dir(&path) {
            self.dir = path;
            self.name.set_text("");
            self.refresh();
            return DialogEvent::Redraw;
        }
        if self.mode == FileMode::Open && !larp::fs::exists(&path) {
            self.error = dil!(format!("Böyle bir dosya yok: {}" => "No such file: {}", larp::fs::file_name(&path)));
            return DialogEvent::Redraw;
        }
        DialogEvent::Done(path)
    }

    pub fn mouse(&mut self, ev: &MouseEv) -> DialogEvent {
        if self.up.mouse(ev) {
            self.enter("..");
            return DialogEvent::Redraw;
        }
        if self.cancel.mouse(ev) {
            return DialogEvent::Cancel;
        }
        if self.ok.mouse(ev) {
            return self.accept();
        }
        let mut redraw = self.name.mouse(ev) != InputEvent::None;
        if self.name.focused {
            self.list.focused = false;
        }
        match self.list.mouse(ev) {
            ListEvent::Select(i) => {
                if !self.entries[i].1 {
                    let n = self.entries[i].0.clone();
                    self.name.set_text(&n);
                }
                self.name.focused = false;
                redraw = true;
            }
            ListEvent::Activate(i) => {
                let (n, d) = self.entries[i].clone();
                if d {
                    self.enter(&n);
                    return DialogEvent::Redraw;
                }
                self.name.set_text(&n);
                return self.accept();
            }
            ListEvent::Redraw => redraw = true,
            ListEvent::None => {}
        }
        if ev.kind != MouseKind::Move || redraw {
            DialogEvent::Redraw
        } else {
            DialogEvent::None
        }
    }

    pub fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) -> DialogEvent {
        if !ev.pressed {
            return DialogEvent::None;
        }
        if ev.code == key::ESC {
            return DialogEvent::Cancel;
        }
        if ev.code == key::TAB {
            self.name.focused = !self.name.focused;
            self.list.focused = !self.name.focused;
            return DialogEvent::Redraw;
        }
        if self.name.focused {
            return match self.name.key(ev, ctx) {
                InputEvent::Submit => self.accept(),
                InputEvent::Cancel => DialogEvent::Cancel,
                InputEvent::None => DialogEvent::None,
                _ => DialogEvent::Redraw,
            };
        }
        if ev.code == key::BACKSPACE {
            self.enter("..");
            return DialogEvent::Redraw;
        }
        match self.list.key(ev) {
            ListEvent::Select(i) => {
                if !self.entries[i].1 {
                    let n = self.entries[i].0.clone();
                    self.name.set_text(&n);
                }
                DialogEvent::Redraw
            }
            ListEvent::Activate(i) => {
                let (n, d) = self.entries[i].clone();
                if d {
                    self.enter(&n);
                    return DialogEvent::Redraw;
                }
                self.name.set_text(&n);
                self.accept()
            }
            _ => DialogEvent::None,
        }
    }

    pub fn paste(&mut self, s: &str) {
        self.name.paste(s);
    }
}

/// Dosya adına göre ikon
pub fn file_icon(name: &str) -> Icon {
    let l = name.to_lowercase();
    let ext = l.rsplit('.').next().unwrap_or("");
    match ext {
        "txt" | "md" | "rs" | "c" | "h" | "lua" | "sh" | "conf" | "cfg" | "ini" | "log" | "json" | "toml" | "html"
        | "css" | "csv" => Icon::TextFile,
        "png" | "bmp" | "jpg" | "jpeg" | "ppm" | "gif" | "webp" | "svg" => Icon::Image,
        "pdf" => Icon::Pdf,
        "wad" => Icon::Doom,
        "wav" | "flac" => Icon::Audio,
        _ => Icon::File,
    }
}

/// İki rengi karıştırarak hafif vurgulu kart arka planı çizer.
pub fn card(c: &mut Canvas, r: Rect) {
    c.round_rect(r, 10, mix(SURFACE, BORDER, 90));
    c.round_rect(r.inset(1), 9, SURFACE);
}
