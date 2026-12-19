//! Not Defteri: grafik metin düzenleyici. Seçim (Shift+ok, fareyle sürükleme),
//! pano (Ctrl+C/X/V), geri al / yinele (Ctrl+Z/Y), arama (Ctrl+F), açma /
//! kaydetme (Ctrl+O / Ctrl+S) ve yeni belge (Ctrl+N). Yazı tipi eşaralıklı.

use alloc::string::String;
use alloc::vec::Vec;

use larp::gui::clipboard;
use larp::gui::widgets::{TextBox, scrollbar};

use super::{App, Ctx, KeyEv, MouseEv, MouseKind, key};
use crate::gfx::{Canvas, Font, Rect};
use crate::icons::Icon;
use crate::theme::*;

const LINE_H: i32 = 20;
const PAD: i32 = 8;
const GUTTER_CH: usize = 4;
const STATUS_H: i32 = 26;
const BAR_H: i32 = 40;

/// İmleç konumu: (satır, karakter sütunu)
type Pos = (usize, usize);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prompt {
    Open,
    SaveAs,
    Find,
}

#[derive(Clone)]
struct Snapshot {
    lines: Vec<String>,
    cur: Pos,
}

pub struct Notepad {
    path: Option<String>,
    lines: Vec<String>,
    cur: Pos,
    /// Seçimin sabit ucu
    anchor: Option<Pos>,
    /// Dikey harekette korunan sütun
    want_col: usize,
    top: usize,
    left: usize,
    modified: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Son düzenleme türü (art arda yazılan karakterler tek geri alma adımı)
    last_typing: bool,
    prompt: Option<(Prompt, TextBox)>,
    note: Option<String>,
    dragging: bool,
    w: i32,
    h: i32,
    cw: i32,
    dirty: bool,
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn byte_at(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(i, _)| i)
}

impl Notepad {
    pub fn new(path: Option<&str>) -> Notepad {
        let mut n = Notepad {
            path: None,
            lines: alloc::vec![String::new()],
            cur: (0, 0),
            anchor: None,
            want_col: 0,
            top: 0,
            left: 0,
            modified: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_typing: false,
            prompt: None,
            note: None,
            dragging: false,
            w: 0,
            h: 0,
            cw: Font::Regular.char_w(),
            dirty: true,
        };
        if let Some(p) = path {
            n.open(p);
        }
        n
    }

    fn open(&mut self, path: &str) {
        match larp::fs::read(path) {
            Ok(data) => {
                let text = String::from_utf8_lossy(&data).replace("\r\n", "\n").replace('\t', "    ");
                self.lines = text.split('\n').map(String::from).collect();
                if self.lines.len() > 1 && self.lines.last().is_some_and(|l| l.is_empty()) {
                    self.lines.pop();
                }
                self.path = Some(String::from(path));
                self.note = None;
            }
            Err(e) if e.code() == larp::abi::errno::ENOENT => {
                // Yeni dosya: kaydedince oluşur
                self.lines = alloc::vec![String::new()];
                self.path = Some(String::from(path));
                self.note = Some(String::from("Yeni dosya"));
            }
            Err(e) => {
                self.note = Some(alloc::format!("{path}: {}", e.describe()));
                return;
            }
        }
        self.cur = (0, 0);
        self.anchor = None;
        self.top = 0;
        self.left = 0;
        self.modified = false;
        self.undo.clear();
        self.redo.clear();
        self.dirty = true;
    }

    fn save(&mut self) {
        let Some(p) = self.path.clone() else {
            let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
            self.ask(Prompt::SaveAs, &alloc::format!("{}/", home.trim_end_matches('/')));
            return;
        };
        let mut text = self.lines.join("\n");
        text.push('\n');
        match larp::fs::write(&p, text.as_bytes()) {
            Ok(()) => {
                self.modified = false;
                self.note = Some(alloc::format!("Kaydedildi: {p}"));
            }
            Err(e) => self.note = Some(alloc::format!("Kaydedilemedi: {}", e.describe())),
        }
    }

    fn ask(&mut self, kind: Prompt, initial: &str) {
        let mut tb = TextBox::new(initial);
        tb.max_len = 256;
        self.prompt = Some((kind, tb));
        self.dirty = true;
    }

    fn text_rect(&self) -> Rect {
        let top = if self.prompt.is_some() { BAR_H } else { 0 };
        Rect::new(0, top, self.w, self.h - STATUS_H - top)
    }

    fn gutter_w(&self) -> i32 {
        (GUTTER_CH as i32 + 1) * self.cw + PAD
    }

    fn visible_rows(&self) -> usize {
        ((self.text_rect().h - 2 * PAD) / LINE_H).max(1) as usize
    }

    fn visible_cols(&self) -> usize {
        ((self.w - self.gutter_w() - 2 * PAD - 8) / self.cw).max(1) as usize
    }

    fn line_len(&self, r: usize) -> usize {
        char_len(&self.lines[r])
    }

    fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        if a == self.cur {
            return None;
        }
        Some(if a < self.cur { (a, self.cur) } else { (self.cur, a) })
    }

    fn selected_text(&self) -> Option<String> {
        let (s, e) = self.selection()?;
        let mut out = String::new();
        for r in s.0..=e.0 {
            let line = &self.lines[r];
            let from = if r == s.0 { byte_at(line, s.1) } else { 0 };
            let to = if r == e.0 { byte_at(line, e.1) } else { line.len() };
            out.push_str(&line[from..to]);
            if r != e.0 {
                out.push('\n');
            }
        }
        Some(out)
    }

    fn snapshot(&mut self, typing: bool) {
        if !(typing && self.last_typing) {
            self.undo.push(Snapshot { lines: self.lines.clone(), cur: self.cur });
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.last_typing = typing;
        self.redo.clear();
        self.modified = true;
    }

    fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection() else { return false };
        let tail = {
            let l = &self.lines[e.0];
            String::from(&l[byte_at(l, e.1)..])
        };
        let head_b = byte_at(&self.lines[s.0], s.1);
        self.lines[s.0].truncate(head_b);
        self.lines[s.0].push_str(&tail);
        self.lines.drain(s.0 + 1..=e.0);
        self.cur = s;
        self.anchor = None;
        true
    }

    fn insert(&mut self, text: &str) {
        self.delete_selection();
        let (r, c) = self.cur;
        let b = byte_at(&self.lines[r], c);
        let tail = self.lines[r].split_off(b);
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        self.lines[r].push_str(first);
        let mut row = r;
        let mut col = c + char_len(first);
        for p in parts {
            row += 1;
            self.lines.insert(row, String::from(p));
            col = char_len(p);
        }
        self.lines[row].push_str(&tail);
        self.cur = (row, col);
    }

    fn move_to(&mut self, p: Pos, select: bool) {
        if select {
            if self.anchor.is_none() {
                self.anchor = Some(self.cur);
            }
        } else {
            self.anchor = None;
        }
        self.cur = p;
    }

    fn ensure_visible(&mut self) {
        let rows = self.visible_rows();
        if self.cur.0 < self.top {
            self.top = self.cur.0;
        } else if self.cur.0 >= self.top + rows {
            self.top = self.cur.0 + 1 - rows;
        }
        let cols = self.visible_cols();
        if self.cur.1 < self.left {
            self.left = self.cur.1;
        } else if self.cur.1 >= self.left + cols {
            self.left = self.cur.1 + 1 - cols;
        }
    }

    fn pos_at(&self, x: i32, y: i32) -> Pos {
        let t = self.text_rect();
        let row = (self.top as i32 + ((y - t.y - PAD).max(0) / LINE_H)).min(self.lines.len() as i32 - 1).max(0) as usize;
        let col = (self.left as i32 + ((x - self.gutter_w() - PAD + self.cw / 2).max(0) / self.cw)) as usize;
        (row, col.min(self.line_len(row)))
    }

    fn find(&mut self, needle: &str) {
        if needle.is_empty() {
            return;
        }
        let lower = needle.to_lowercase();
        let n = self.lines.len();
        // İmleçten sonra ara, sonda başa dön
        for k in 0..=n {
            let r = (self.cur.0 + k) % n;
            let line = self.lines[r].to_lowercase();
            let start = if k == 0 { byte_at(&line, self.cur.1) } else { 0 };
            if let Some(i) = line.get(start..).and_then(|s| s.find(&lower)) {
                let col = char_len(&line[..start + i]);
                self.anchor = Some((r, col));
                self.cur = (r, col + char_len(needle));
                self.note = None;
                return;
            }
        }
        self.note = Some(alloc::format!("Bulunamadı: {needle}"));
    }

    fn prompt_key(&mut self, ev: &KeyEv) {
        let Some((kind, tb)) = self.prompt.as_mut() else { return };
        match ev.code {
            key::ESC => self.prompt = None,
            key::ENTER | key::KP_ENTER => {
                let text = String::from(tb.text.trim());
                let kind = *kind;
                if kind != Prompt::Find {
                    self.prompt = None;
                }
                match kind {
                    Prompt::Open if !text.is_empty() => self.open(&text),
                    Prompt::SaveAs if !text.is_empty() => {
                        self.path = Some(text);
                        self.save();
                    }
                    Prompt::Find => self.find(&text),
                    _ => {}
                }
            }
            _ => {
                tb.key(ev);
            }
        }
        self.dirty = true;
    }
}

impl App for Notepad {
    fn drop_file(&mut self, path: &str, _ctx: &mut Ctx) -> bool {
        self.open(path);
        true
    }

    fn title(&self) -> String {
        let name = self.path.as_deref().map(|p| p.rsplit('/').next().unwrap_or(p)).unwrap_or("Adsız");
        alloc::format!("{}{name} — Not Defteri", if self.modified { "• " } else { "" })
    }

    fn icon(&self) -> Icon {
        Icon::TextFile
    }

    fn initial_size(&self) -> (i32, i32) {
        (640, 440)
    }

    fn min_size(&self) -> (i32, i32) {
        (320, 200)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        let (w, h) = (self.w, self.h);
        c.fill(c.bounds(), TERM_BG);
        // İstem çubuğu
        if let Some((kind, tb)) = self.prompt.as_mut() {
            c.fill(Rect::new(0, 0, w, BAR_H), SURFACE);
            c.hline(0, BAR_H - 1, w, BORDER);
            let label = match kind {
                Prompt::Open => "Aç:",
                Prompt::SaveAs => "Farklı kaydet:",
                Prompt::Find => "Bul:",
            };
            let lw = c.text(10, 12, label, TEXT_DIM, Font::Regular) - 10;
            tb.rect = Rect::new(20 + lw, 6, w - lw - 30, 28);
            tb.draw(c, focused);
        }
        let t = self.text_rect();
        let gw = self.gutter_w();
        c.fill(Rect::new(0, t.y, gw, t.h), SURFACE);
        c.vline(gw, t.y, t.h, HAIRLINE);
        let rows = self.visible_rows();
        let sel = self.selection();
        let cols = self.visible_cols();
        for i in 0..rows {
            let r = self.top + i;
            if r >= self.lines.len() {
                break;
            }
            let y = t.y + PAD + i as i32 * LINE_H;
            let num = alloc::format!("{:>4}", r + 1);
            c.text(PAD / 2, y + 2, &num, if r == self.cur.0 { TEXT_DIM } else { MUTED }, Font::Regular);
            if r == self.cur.0 && sel.is_none() {
                c.fill(Rect::new(gw + 1, y, w - gw - 1, LINE_H), mix_line());
            }
            let line = &self.lines[r];
            let n = char_len(line);
            // Seçim arka planı
            if let Some((s, e)) = sel
                && r >= s.0
                && r <= e.0
            {
                let from = if r == s.0 { s.1 } else { 0 };
                let to = if r == e.0 { e.1 } else { n + 1 };
                let a = from.max(self.left);
                let b = to.min(self.left + cols);
                if b > a {
                    let x = gw + PAD + (a - self.left) as i32 * self.cw;
                    c.fill(Rect::new(x, y, (b - a) as i32 * self.cw, LINE_H), SELECTION);
                }
            }
            let mut x = gw + PAD;
            for ch in line.chars().skip(self.left).take(cols) {
                if ch != ' ' {
                    c.glyph(x, y + 2, ch, TERM_FG, Font::Regular);
                }
                x += self.cw;
            }
            if r == self.cur.0 && focused && self.prompt.is_none() && self.cur.1 >= self.left && self.cur.1 <= self.left + cols {
                let cx = gw + PAD + (self.cur.1 - self.left) as i32 * self.cw;
                c.fill(Rect::new(cx, y + 1, 2, LINE_H - 2), ACCENT);
            }
        }
        if self.lines.len() > rows {
            scrollbar(c, Rect::new(w - 8, t.y + 2, 6, t.h - 4), self.lines.len(), rows, self.top);
        }
        // Durum çubuğu
        c.fill(Rect::new(0, h - STATUS_H, w, STATUS_H), SURFACE);
        c.hline(0, h - STATUS_H, w, BORDER);
        let pos = alloc::format!("Satır {}, Sütun {}", self.cur.0 + 1, self.cur.1 + 1);
        let pw = Font::Regular.width(&pos);
        c.text(w - pw - 10, h - STATUS_H + 5, &pos, MUTED, Font::Regular);
        let msg = self.note.clone().unwrap_or_else(|| String::from("Ctrl+S kaydet · Ctrl+O aç · Ctrl+F bul · Ctrl+Z geri al"));
        c.text_fit(10, h - STATUS_H + 5, &msg, MUTED, Font::Regular, w - pw - 30);
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        let _ = ctx;
        if !ev.pressed {
            return;
        }
        if self.prompt.is_some() {
            self.prompt_key(ev);
            return;
        }
        self.dirty = true;
        let shift = ev.shift();
        let (r, c) = self.cur;
        let rows = self.visible_rows();
        if ev.ctrl() {
            match ev.code {
                key::S => self.save(),
                key::O => {
                    let start = self.path.clone().unwrap_or_else(|| String::from("/home/larp/"));
                    self.ask(Prompt::Open, &start);
                }
                key::N => {
                    *self = Notepad { w: self.w, h: self.h, ..Notepad::new(None) };
                }
                key::F => self.ask(Prompt::Find, ""),
                key::A => {
                    self.anchor = Some((0, 0));
                    let last = self.lines.len() - 1;
                    self.cur = (last, self.line_len(last));
                }
                key::C | key::X => {
                    if let Some(t) = self.selected_text() {
                        clipboard::set(&t);
                        if ev.code == key::X {
                            self.snapshot(false);
                            self.delete_selection();
                        }
                    }
                }
                key::V => {
                    let t = clipboard::get().replace("\r\n", "\n").replace('\t', "    ");
                    if !t.is_empty() {
                        self.snapshot(false);
                        self.insert(&t);
                    }
                }
                key::Z => {
                    if let Some(s) = self.undo.pop() {
                        self.redo.push(Snapshot { lines: core::mem::take(&mut self.lines), cur: self.cur });
                        self.lines = s.lines;
                        self.cur = s.cur;
                        self.anchor = None;
                        self.modified = true;
                        self.last_typing = false;
                    }
                }
                key::Y => {
                    if let Some(s) = self.redo.pop() {
                        self.undo.push(Snapshot { lines: core::mem::take(&mut self.lines), cur: self.cur });
                        self.lines = s.lines;
                        self.cur = s.cur;
                        self.anchor = None;
                        self.modified = true;
                    }
                }
                key::HOME => self.move_to((0, 0), shift),
                key::END => {
                    let last = self.lines.len() - 1;
                    self.move_to((last, self.line_len(last)), shift);
                }
                _ => return,
            }
            self.ensure_visible();
            return;
        }
        match ev.code {
            key::LEFT => {
                let p = if let (Some((s, _)), false) = (self.selection(), shift) {
                    s
                } else if c > 0 {
                    (r, c - 1)
                } else if r > 0 {
                    (r - 1, self.line_len(r - 1))
                } else {
                    (r, c)
                };
                self.move_to(p, shift);
                self.want_col = self.cur.1;
            }
            key::RIGHT => {
                let p = if let (Some((_, e)), false) = (self.selection(), shift) {
                    e
                } else if c < self.line_len(r) {
                    (r, c + 1)
                } else if r + 1 < self.lines.len() {
                    (r + 1, 0)
                } else {
                    (r, c)
                };
                self.move_to(p, shift);
                self.want_col = self.cur.1;
            }
            key::UP | key::DOWN | key::PAGE_UP | key::PAGE_DOWN => {
                let step = if matches!(ev.code, key::PAGE_UP | key::PAGE_DOWN) { rows } else { 1 };
                let nr = if matches!(ev.code, key::UP | key::PAGE_UP) { r.saturating_sub(step) } else { (r + step).min(self.lines.len() - 1) };
                let want = self.want_col.max(c);
                self.move_to((nr, want.min(self.line_len(nr))), shift);
                self.want_col = want;
            }
            key::HOME => {
                // Önce girintinin sonuna, sonra satır başına
                let indent = self.lines[r].chars().take_while(|c| *c == ' ').count();
                self.move_to((r, if c == indent { 0 } else { indent }), shift);
                self.want_col = self.cur.1;
            }
            key::END => {
                self.move_to((r, self.line_len(r)), shift);
                self.want_col = self.cur.1;
            }
            key::BACKSPACE => {
                self.snapshot(false);
                if !self.delete_selection() {
                    if c > 0 {
                        let b = byte_at(&self.lines[r], c - 1);
                        self.lines[r].remove(b);
                        self.cur = (r, c - 1);
                    } else if r > 0 {
                        let line = self.lines.remove(r);
                        let pc = self.line_len(r - 1);
                        self.lines[r - 1].push_str(&line);
                        self.cur = (r - 1, pc);
                    }
                }
            }
            key::DELETE => {
                self.snapshot(false);
                if !self.delete_selection() {
                    if c < self.line_len(r) {
                        let b = byte_at(&self.lines[r], c);
                        self.lines[r].remove(b);
                    } else if r + 1 < self.lines.len() {
                        let next = self.lines.remove(r + 1);
                        self.lines[r].push_str(&next);
                    }
                }
            }
            key::ENTER | key::KP_ENTER => {
                self.snapshot(false);
                // Girintiyi koru
                let indent: String = self.lines[r].chars().take_while(|c| *c == ' ').take(c).collect();
                let mut t = String::from("\n");
                t.push_str(&indent);
                self.insert(&t);
            }
            key::TAB => {
                self.snapshot(true);
                let n = 4 - self.cur.1 % 4;
                self.insert(&" ".repeat(n));
            }
            key::ESC => self.anchor = None,
            _ => {
                let Some(ch) = ev.ch.filter(|c| !c.is_control()) else { return };
                self.snapshot(true);
                let mut b = [0u8; 4];
                self.insert(ch.encode_utf8(&mut b));
                self.note = None;
            }
        }
        if !matches!(ev.code, key::LEFT | key::RIGHT | key::UP | key::DOWN | key::PAGE_UP | key::PAGE_DOWN | key::HOME | key::END) {
            self.want_col = self.cur.1;
        }
        self.ensure_visible();
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Down if ev.button == 1 => {
                if let Some((_, tb)) = self.prompt.as_mut()
                    && ev.y < BAR_H
                {
                    tb.mouse(ev);
                    self.dirty = true;
                    return;
                }
                let p = self.pos_at(ev.x, ev.y);
                if ev.double {
                    // Sözcüğü seç
                    let chars: Vec<char> = self.lines[p.0].chars().collect();
                    let is_w = |c: char| c.is_alphanumeric() || c == '_';
                    let mut a = p.1;
                    while a > 0 && chars.get(a - 1).is_some_and(|c| is_w(*c)) {
                        a -= 1;
                    }
                    let mut b = p.1;
                    while chars.get(b).is_some_and(|c| is_w(*c)) {
                        b += 1;
                    }
                    self.anchor = Some((p.0, a));
                    self.cur = (p.0, b);
                } else {
                    self.anchor = Some(p);
                    self.cur = p;
                    self.dragging = true;
                }
                self.want_col = self.cur.1;
                self.dirty = true;
            }
            MouseKind::Move if self.dragging => {
                let p = self.pos_at(ev.x, ev.y);
                if p != self.cur {
                    self.cur = p;
                    self.ensure_visible();
                    self.dirty = true;
                }
            }
            MouseKind::Up => self.dragging = false,
            MouseKind::Wheel(d) => {
                let max = self.lines.len().saturating_sub(self.visible_rows());
                self.top = (self.top as isize - d as isize * 3).clamp(0, max as isize) as usize;
                self.dirty = true;
            }
            _ => {}
        }
    }
}

/// Geçerli satırın çok hafif vurgusu
fn mix_line() -> u32 {
    crate::gfx::mix(TERM_BG, TERM_FG, 10)
}
