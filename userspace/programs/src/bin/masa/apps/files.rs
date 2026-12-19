//! Dosya yöneticisi: dizinlerde gezinme, dosyaları açma.

use alloc::string::String;
use alloc::vec::Vec;

use super::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, button, focus_ring, human, key, next_focus};
use larp::gui::widgets::ListView;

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
    /// Dosya listesi (seçim, kaydırma, üzerine gelme)
    list: ListView,
    back: Vec<String>,
    w: i32,
    h: i32,
    dirty: bool,
    pressed_btn: Option<usize>,
    /// Klavye odağı: 0 liste, 1-3 araç çubuğu düğmeleri
    focus: usize,
    error: Option<String>,
    /// Sürükleme başlangıcı: (x, y, satır); 8 pikselden fazla kayınca dosya sürüklenir
    press: Option<(i32, i32, usize)>,
}

impl Files {
    pub fn new(path: &str) -> Files {
        let mut f = Files {
            path: String::new(),
            entries: Vec::new(),
            list: ListView::new(ROW_H),
            back: Vec::new(),
            w: 0,
            h: 0,
            dirty: true,
            pressed_btn: None,
            focus: 0,
            error: None,
            press: None,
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
        self.list.len = self.entries.len();
        self.list.sel = if self.entries.is_empty() { None } else { Some(0) };
        self.list.scroll = 0;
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
        } else if [".wav", ".flac"].iter().any(|x| e.name.to_ascii_lowercase().ends_with(x)) {
            ctx.actions.push(Action::OpenAudio(full));
        } else if larp::image::is_image_name(&e.name) {
            ctx.actions.push(Action::OpenImage(full));
        } else if self.path == "/bin" {
            ctx.actions.push(Action::Run { cmd: quote(&full), title: e.name.clone(), hold: true });
        } else {
            ctx.actions.push(Action::OpenText(full));
        }
    }

    fn layout(&mut self) {
        self.list.rect = Rect::new(4, TOOLBAR_H, self.w - 8, self.h - TOOLBAR_H - STATUS_H);
        self.list.ensure_visible();
    }

    fn buttons(&self) -> [Rect; 3] {
        [
            Rect::new(8, 8, 32, 28),
            Rect::new(44, 8, 32, 28),
            Rect::new(80, 8, 32, 28),
        ]
    }

    fn icon_for(e: &Entry, in_bin: bool) -> Icon {
        if e.dir {
            Icon::Folder
        } else if in_bin {
            Icon::Program
        } else {
            let lower = e.name.to_lowercase();
            if larp::image::is_image_name(&lower) {
                return Icon::Image;
            }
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
    /// Başka bir Dosyalar penceresinden bırakılan dosyayı bu klasöre kopyalar
    fn drop_file(&mut self, path: &str, ctx: &mut Ctx) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        let dest = larp::fs::join(&self.path, name);
        if dest == path {
            return true;
        }
        let msg = match larp::fs::read(path).and_then(|d| larp::fs::write(&dest, &d)) {
            Ok(()) => alloc::format!("Kopyalandı: {name}"),
            Err(e) => alloc::format!("Kopyalanamadı: {}", e.describe()),
        };
        ctx.actions.push(Action::Notify(msg));
        let p = self.path.clone();
        self.load(&p);
        true
    }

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
        self.layout();
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect> {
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
        if let Some(err) = &self.error {
            c.text_fit(16, list.y + 12, err, RED, Font::Regular, w - 32);
        }
        if self.entries.is_empty() && self.error.is_none() {
            c.text_center(list, "Bu klasör boş", MUTED, Font::Regular);
        }
        self.layout();
        let entries = &self.entries;
        self.list.draw(c, focused && self.focus == 0, |c, i, r, _sel| {
            let e = &entries[i];
            icons::draw(c, Self::icon_for(e, in_bin), r.x + 8, r.y + 4, 20);
            let size_txt = if e.dir { String::from("klasör") } else { human(e.size) };
            let sw = Font::Regular.width(&size_txt);
            let right = r.right() - 8;
            c.text_fit(r.x + 38, r.y + 6, &e.name, if e.dir { TEXT } else { TEXT_DIM }, Font::Regular, right - sw - r.x - 60);
            c.text(right - sw, r.y + 6, &size_txt, MUTED, Font::Regular);
        });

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
            key::ENTER | key::KP_ENTER => {
                if let Some(s) = self.list.sel {
                    self.open(s, ctx);
                }
            }
            key::BACKSPACE => {
                let p = self.parent();
                self.navigate(&p);
            }
            _ => {
                if !self.list.key(ev) {
                    return;
                }
            }
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Down if ev.button == 1 => {
                if let Some(b) = self.buttons().iter().position(|r| r.contains(ev.x, ev.y)) {
                    self.pressed_btn = Some(b);
                    self.press(b);
                } else {
                    self.list.mouse(ev);
                    if ev.double
                        && let Some(i) = self.list.row_at(ev.y)
                    {
                        self.open(i, ctx);
                    } else if let Some(i) = self.list.row_at(ev.y) {
                        self.press = Some((ev.x, ev.y, i));
                    }
                }
                self.dirty = true;
            }
            MouseKind::Up => {
                self.press = None;
                if self.pressed_btn.take().is_some() {
                    self.dirty = true;
                }
            }
            MouseKind::Move if self.press.is_some() => {
                let (x0, y0, i) = self.press.unwrap();
                if (ev.x - x0).abs() + (ev.y - y0).abs() > 8 {
                    self.press = None;
                    if let Some(e) = self.entries.get(i).filter(|e| !e.dir) {
                        ctx.actions.push(Action::DragFile(larp::fs::join(&self.path, &e.name)));
                    }
                }
            }
            _ => {
                if self.list.mouse(ev) {
                    self.dirty = true;
                }
            }
        }
    }
}
