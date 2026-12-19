//! Dosya yöneticisi: dizinlerde gezinme, dosyaları açma.

use alloc::string::String;
use alloc::vec::Vec;

use super::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, button, focus_ring, human, key, next_focus};
use crate::gfx::{Canvas, Font, Rect};
use crate::icons::{self, Icon};
use crate::theme::*;

const TOOLBAR_H: i32 = 44;
const STATUS_H: i32 = 26;
const ROW_H: i32 = 28;

struct Entry {
    name: String,
    dir: bool,
    size: u64,
}

pub struct Files {
    path: String,
    entries: Vec<Entry>,
    sel: Option<usize>,
    scroll: usize,
    back: Vec<String>,
    w: i32,
    h: i32,
    dirty: bool,
    hover: Option<usize>,
    pressed_btn: Option<usize>,
    /// Klavye odağı: 0 liste, 1-3 araç çubuğu düğmeleri
    focus: usize,
    error: Option<String>,
}

impl Files {
    pub fn new(path: &str) -> Files {
        let mut f = Files {
            path: String::new(),
            entries: Vec::new(),
            sel: None,
            scroll: 0,
            back: Vec::new(),
            w: 0,
            h: 0,
            dirty: true,
            hover: None,
            pressed_btn: None,
            focus: 0,
            error: None,
        };
        f.load(path);
        f
    }

    /// Araç çubuğu düğmesi: 0 geri, 1 üst dizin, 2 ev dizini.
    fn press(&mut self, b: usize) {
        match b {
            0 => {
                if let Some(p) = self.back.pop() {
                    self.load(&p);
                }
            }
            1 => {
                let p = self.parent();
                self.navigate(&p);
            }
            _ => self.navigate("/home/larp"),
        }
    }

    fn load(&mut self, path: &str) {
        let path = if path.is_empty() { "/" } else { path };
        match larp::fs::read_dir(path) {
            Ok(list) => {
                let mut entries: Vec<Entry> = list
                    .into_iter()
                    .filter(|e| e.name != "." && e.name != "..")
                    .map(|e| {
                        let full = larp::fs::join(path, &e.name);
                        let size = if e.is_dir() { 0 } else { larp::fs::metadata(&full).map(|s| s.size).unwrap_or(0) };
                        Entry { name: e.name.clone(), dir: e.is_dir(), size }
                    })
                    .collect();
                entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
                self.entries = entries;
                self.path = String::from(path);
                self.error = None;
            }
            Err(e) => {
                self.error = Some(alloc::format!("{path}: {}", e.describe()));
            }
        }
        self.sel = if self.entries.is_empty() { None } else { Some(0) };
        self.scroll = 0;
        self.dirty = true;
    }

    fn navigate(&mut self, path: &str) {
        let old = self.path.clone();
        self.load(path);
        if self.error.is_none() && old != self.path {
            self.back.push(old);
        }
    }

    fn parent(&self) -> String {
        let p = self.path.trim_end_matches('/');
        match p.rfind('/') {
            Some(0) | None => String::from("/"),
            Some(i) => String::from(&p[..i]),
        }
    }

    fn open(&mut self, i: usize, ctx: &mut Ctx) {
        let Some(e) = self.entries.get(i) else { return };
        let full = larp::fs::join(&self.path, &e.name);
        if e.dir {
            self.navigate(&full);
        } else if self.path == "/bin" {
            ctx.actions.push(Action::Run { cmd: quote(&full), title: e.name.clone(), hold: true });
        } else {
            let cmd = alloc::format!("edit {}", quote(&full));
            ctx.actions.push(Action::Run { cmd, title: alloc::format!("{} — edit", e.name), hold: false });
        }
    }

    fn visible_rows(&self) -> usize {
        ((self.h - TOOLBAR_H - STATUS_H) / ROW_H).max(1) as usize
    }

    fn ensure_visible(&mut self) {
        if let Some(s) = self.sel {
            let vis = self.visible_rows();
            if s < self.scroll {
                self.scroll = s;
            } else if s >= self.scroll + vis {
                self.scroll = s + 1 - vis;
            }
        }
    }

    fn buttons(&self) -> [Rect; 3] {
        [
            Rect::new(8, 8, 32, 28),
            Rect::new(44, 8, 32, 28),
            Rect::new(80, 8, 32, 28),
        ]
    }

    fn row_at(&self, y: i32) -> Option<usize> {
        if y < TOOLBAR_H || y >= self.h - STATUS_H {
            return None;
        }
        let i = self.scroll + ((y - TOOLBAR_H) / ROW_H) as usize;
        (i < self.entries.len()).then_some(i)
    }

    fn icon_for(e: &Entry, in_bin: bool) -> Icon {
        if e.dir {
            Icon::Folder
        } else if in_bin {
            Icon::Program
        } else {
            let lower = e.name.to_lowercase();
            if [".txt", ".sh", ".md", ".rs", ".conf", "rc"].iter().any(|s| lower.ends_with(s)) || !lower.contains('.') {
                Icon::TextFile
            } else {
                Icon::File
            }
        }
    }
}

/// Kabuk için tek tırnaklı alıntı.
fn quote(s: &str) -> String {
    let mut o = String::from("'");
    for ch in s.chars() {
        if ch == '\'' {
            o.push_str("'\\''");
        } else {
            o.push(ch);
        }
    }
    o.push('\'');
    o
}

impl App for Files {
    fn title(&self) -> String {
        alloc::format!("Dosyalar — {}", self.path)
    }

    fn icon(&self) -> Icon {
        Icon::Folder
    }

    fn initial_size(&self) -> (i32, i32) {
        (620, 420)
    }

    fn min_size(&self) -> (i32, i32) {
        (320, 200)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.ensure_visible();
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        let (w, h) = (self.w, self.h);
        c.fill(c.bounds(), WIN_BG);

        // Araç çubuğu
        c.fill(Rect::new(0, 0, w, TOOLBAR_H), SURFACE);
        c.hline(0, TOOLBAR_H - 1, w, BORDER);
        let labels = ["←", "↑", "~"];
        for (i, r) in self.buttons().iter().enumerate() {
            if self.focus == i + 1 {
                focus_ring(c, *r, 8, SURFACE);
            }
            let state = if self.pressed_btn == Some(i) { 2 } else { 0 };
            button(c, *r, labels[i], state, false);
        }
        let path_r = Rect::new(120, 8, w - 128, 28);
        c.round_rect(path_r, 8, INSET);
        c.text_fit(path_r.x + 10, path_r.y + 6, &self.path, TEXT, Font::Regular, path_r.w - 20);

        // Liste
        let list = Rect::new(0, TOOLBAR_H, w, h - TOOLBAR_H - STATUS_H);
        let in_bin = self.path == "/bin";
        let vis = self.visible_rows();
        if let Some(err) = &self.error {
            c.text_fit(16, list.y + 12, err, RED, Font::Regular, w - 32);
        }
        if self.entries.is_empty() && self.error.is_none() {
            c.text_center(list, "Bu klasör boş", MUTED, Font::Regular);
        }
        let size_x = w - 16;
        for (row, i) in (self.scroll..self.entries.len()).take(vis).enumerate() {
            let e = &self.entries[i];
            let y = list.y + row as i32 * ROW_H;
            let r = Rect::new(4, y + 1, w - 8, ROW_H - 2);
            if self.sel == Some(i) {
                c.round_rect(r, 5, SELECTION);
            } else if self.hover == Some(i) {
                c.round_rect(r, 5, SURFACE);
            }
            icons::draw(c, Self::icon_for(e, in_bin), 12, y + 4, 20);
            let size_txt = if e.dir { String::from("klasör") } else { human(e.size) };
            let sw = Font::Regular.width(&size_txt);
            c.text_fit(42, y + 6, &e.name, if e.dir { TEXT } else { TEXT_DIM }, Font::Regular, size_x - sw - 60);
            c.text(size_x - sw, y + 6, &size_txt, MUTED, Font::Regular);
        }
        // Kaydırma çubuğu
        if self.entries.len() > vis {
            let track = list.h - 8;
            let bar = (track * vis as i32 / self.entries.len() as i32).max(16);
            let y = list.y + 4 + (track - bar) * self.scroll as i32 / (self.entries.len() - vis) as i32;
            c.round_rect(Rect::new(w - 6, y, 4, bar), 2, MUTED);
        }

        // Durum çubuğu
        c.fill(Rect::new(0, h - STATUS_H, w, STATUS_H), SURFACE);
        c.hline(0, h - STATUS_H, w, BORDER);
        let dirs = self.entries.iter().filter(|e| e.dir).count();
        let files = self.entries.len() - dirs;
        let total: u64 = self.entries.iter().map(|e| e.size).sum();
        let status = alloc::format!("{dirs} klasör, {files} dosya ({})  ·  çift tıklayarak açın", human(total));
        c.text_fit(10, h - STATUS_H + 5, &status, MUTED, Font::Regular, w - 20);
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        let n = self.entries.len();
        if ev.code == key::TAB {
            self.focus = next_focus(self.focus, 4, ev);
            self.dirty = true;
            return;
        }
        if self.focus > 0 && matches!(ev.code, key::ENTER | key::KP_ENTER | key::SPACE) {
            self.press(self.focus - 1);
            self.dirty = true;
            return;
        }
        self.focus = 0;
        match ev.code {
            key::UP => self.sel = self.sel.map(|s| s.saturating_sub(1)).or(Some(0)),
            key::DOWN => self.sel = self.sel.map(|s| (s + 1).min(n.saturating_sub(1))).or(Some(0)),
            key::HOME => self.sel = Some(0),
            key::END => self.sel = Some(n.saturating_sub(1)),
            key::PAGE_UP => self.sel = self.sel.map(|s| s.saturating_sub(self.visible_rows())),
            key::PAGE_DOWN => self.sel = self.sel.map(|s| (s + self.visible_rows()).min(n.saturating_sub(1))),
            key::ENTER | key::KP_ENTER => {
                if let Some(s) = self.sel {
                    self.open(s, ctx);
                }
            }
            key::BACKSPACE => {
                let p = self.parent();
                self.navigate(&p);
            }
            _ => return,
        }
        if n == 0 {
            self.sel = None;
        }
        self.ensure_visible();
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Wheel(d) => {
                let vis = self.visible_rows();
                let max = self.entries.len().saturating_sub(vis);
                self.scroll = (self.scroll as isize + d as isize * 3).clamp(0, max as isize) as usize;
                self.dirty = true;
            }
            MouseKind::Move => {
                let h = self.row_at(ev.y);
                if h != self.hover {
                    self.hover = h;
                    self.dirty = true;
                }
            }
            MouseKind::Down if ev.button == 1 => {
                if let Some(b) = self.buttons().iter().position(|r| r.contains(ev.x, ev.y)) {
                    self.pressed_btn = Some(b);
                    self.press(b);
                } else if let Some(i) = self.row_at(ev.y) {
                    self.sel = Some(i);
                    if ev.double {
                        self.open(i, ctx);
                    }
                }
                self.dirty = true;
            }
            MouseKind::Up => {
                if self.pressed_btn.take().is_some() {
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }
}
