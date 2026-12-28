//! /bin/edit — Larp metin düzenleyicisi.
//!
//! nano benzeri, kipsiz bir düzenleyici: satır numaraları, sözdizimi
//! renklendirme (Rust, kabuk betikleri, C, yapılandırma dosyaları), arama ve
//! değiştirme, geri alma, satır kes/kopyala/yapıştır, otomatik girinti.

#![no_std]
#![no_main]

extern crate alloc;

mod highlight;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::term::{Key, Screen, Term};
use larp::{env, format, fs, println};

use highlight::{Lang, Style};

larp::main!(main);

const TAB: usize = 4;
const MAX_UNDO: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

struct Snapshot {
    lines: Vec<Vec<char>>,
    cy: usize,
    cx: usize,
}

struct Editor {
    path: Option<String>,
    lines: Vec<Vec<char>>,
    cy: usize,
    cx: usize,
    /// Dikey harekette korunan görüntü sütunu
    want_col: usize,
    top: usize,
    left: usize,
    rows: usize,
    cols: usize,
    modified: bool,
    trailing_newline: bool,
    message: String,
    message_is_error: bool,
    clipboard: Vec<Vec<char>>,
    /// Ardışık kesmeler panoya eklenir
    last_was_cut: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: EditKind,
    search: String,
    lang: Lang,
    screen: Screen,
    quit: bool,
}

/// Bir karakterin satırdaki görüntü sütunu (sekmeler genişletilmiş).
fn display_col(line: &[char], cx: usize) -> usize {
    let mut col = 0;
    for &c in &line[..cx.min(line.len())] {
        col = if c == '\t' { (col / TAB + 1) * TAB } else { col + 1 };
    }
    col
}

/// Görüntü sütununa karşılık gelen karakter indeksi.
fn index_for_col(line: &[char], target: usize) -> usize {
    let mut col = 0;
    for (i, &c) in line.iter().enumerate() {
        let next = if c == '\t' { (col / TAB + 1) * TAB } else { col + 1 };
        if next > target {
            return i;
        }
        col = next;
    }
    line.len()
}

fn digits(mut n: usize) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

impl Editor {
    fn new(path: Option<&str>) -> Editor {
        let (cols, rows) = larp::tty::size();
        let mut e = Editor {
            path: path.map(String::from),
            lines: alloc::vec![Vec::new()],
            cy: 0,
            cx: 0,
            want_col: 0,
            top: 0,
            left: 0,
            rows,
            cols,
            modified: false,
            trailing_newline: true,
            message: String::new(),
            message_is_error: false,
            clipboard: Vec::new(),
            last_was_cut: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: EditKind::Other,
            search: String::new(),
            lang: Lang::from_path(path.unwrap_or("")),
            screen: Screen::new(),
            quit: false,
        };
        if let Some(p) = path {
            match fs::read(p) {
                Ok(data) => {
                    let text = String::from_utf8_lossy(&data);
                    e.trailing_newline = text.ends_with('\n') || text.is_empty();
                    let body = text.strip_suffix('\n').unwrap_or(&text);
                    e.lines = body.split('\n').map(|l| l.trim_end_matches('\r').chars().collect()).collect();
                    if e.lines.is_empty() {
                        e.lines.push(Vec::new());
                    }
                    e.info(dil!(format!("{} satır okundu" => "{} lines read", e.lines.len())));
                }
                Err(err) if err.0 == larp::abi::errno::ENOENT => e.info(String::from(dil!("Yeni dosya", "New file"))),
                Err(err) => e.error(format!("{p}: {err}")),
            }
        }
        e
    }

    fn info(&mut self, m: String) {
        self.message = m;
        self.message_is_error = false;
    }

    fn error(&mut self, m: String) {
        self.message = m;
        self.message_is_error = true;
    }

    fn text_rows(&self) -> usize {
        self.rows.saturating_sub(3).max(1)
    }

    fn gutter(&self) -> usize {
        digits(self.lines.len()).max(3) + 2
    }

    fn text_cols(&self) -> usize {
        self.cols.saturating_sub(self.gutter()).max(1)
    }

    // ---- geri alma ----

    fn snapshot(&mut self, kind: EditKind) {
        // Aynı türden ardışık düzenlemeler tek adımda geri alınır.
        if kind != EditKind::Other && kind == self.last_edit {
            return;
        }
        self.last_edit = kind;
        self.undo.push(Snapshot { lines: self.lines.clone(), cy: self.cy, cx: self.cx });
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.modified = true;
    }

    fn undo_step(&mut self, redo: bool) {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some(s) = from.pop() else {
            self.info(String::from(if redo { dil!("Yinelenecek bir şey yok", "Nothing to redo") } else { dil!("Geri alınacak bir şey yok", "Nothing to undo") }));
            return;
        };
        to.push(Snapshot { lines: core::mem::replace(&mut self.lines, s.lines), cy: self.cy, cx: self.cx });
        self.cy = s.cy.min(self.lines.len() - 1);
        self.cx = s.cx.min(self.lines[self.cy].len());
        self.modified = true;
        self.last_edit = EditKind::Other;
    }

    // ---- düzenleme ----

    fn insert_char(&mut self, c: char) {
        self.snapshot(EditKind::Insert);
        self.lines[self.cy].insert(self.cx, c);
        self.cx += 1;
    }

    fn newline(&mut self) {
        self.snapshot(EditKind::Other);
        let rest = self.lines[self.cy].split_off(self.cx);
        // Otomatik girinti: önceki satırın baştaki boşlukları
        let mut indent: Vec<char> = self.lines[self.cy].iter().take_while(|c| **c == ' ' || **c == '\t').copied().collect();
        // Açılan bloktan sonra bir düzey daha
        if matches!(self.lines[self.cy].iter().rev().find(|c| !c.is_whitespace()), Some('{' | '(' | '[')) {
            indent.extend(core::iter::repeat_n(' ', TAB));
        }
        let mut new_line = indent.clone();
        let rest_trimmed: Vec<char> = rest.into_iter().skip_while(|c| *c == ' ').collect();
        // `{|}` arasında Enter: kapanış parantezi ayrı satıra
        if rest_trimmed.first().is_some_and(|c| matches!(c, '}' | ')' | ']')) && indent.len() >= TAB
            && matches!(self.lines[self.cy].iter().rev().find(|c| !c.is_whitespace()), Some('{' | '(' | '['))
        {
            let mut closing: Vec<char> = indent[..indent.len() - TAB].to_vec();
            closing.extend(rest_trimmed);
            self.lines.insert(self.cy + 1, closing);
        } else {
            new_line.extend(rest_trimmed);
        }
        self.lines.insert(self.cy + 1, new_line);
        self.cy += 1;
        self.cx = indent.len();
    }

    fn backspace(&mut self) {
        if self.cx > 0 {
            self.snapshot(EditKind::Delete);
            // Girintideysek bir sekme genişliği kadar sil
            let line = &self.lines[self.cy];
            if self.cx >= TAB && line[..self.cx].iter().all(|c| *c == ' ') && self.cx % TAB == 0 {
                self.lines[self.cy].drain(self.cx - TAB..self.cx);
                self.cx -= TAB;
            } else {
                self.cx -= 1;
                self.lines[self.cy].remove(self.cx);
            }
        } else if self.cy > 0 {
            self.snapshot(EditKind::Other);
            let line = self.lines.remove(self.cy);
            self.cy -= 1;
            self.cx = self.lines[self.cy].len();
            self.lines[self.cy].extend(line);
        }
    }

    fn delete(&mut self) {
        if self.cx < self.lines[self.cy].len() {
            self.snapshot(EditKind::Delete);
            self.lines[self.cy].remove(self.cx);
        } else if self.cy + 1 < self.lines.len() {
            self.snapshot(EditKind::Other);
            let next = self.lines.remove(self.cy + 1);
            self.lines[self.cy].extend(next);
        }
    }

    fn cut_line(&mut self) {
        self.snapshot(EditKind::Other);
        if !self.last_was_cut {
            self.clipboard.clear();
        }
        let line = if self.lines.len() > 1 {
            self.lines.remove(self.cy)
        } else {
            core::mem::take(&mut self.lines[0])
        };
        self.clipboard.push(line);
        self.cy = self.cy.min(self.lines.len() - 1);
        self.cx = 0;
        self.info(dil!(format!("{} satır panoda" => "{} lines on the clipboard", self.clipboard.len())));
    }

    fn copy_line(&mut self) {
        self.clipboard = alloc::vec![self.lines[self.cy].clone()];
        self.info(String::from(dil!("Satır kopyalandı", "Line copied")));
    }

    fn paste(&mut self) {
        if self.clipboard.is_empty() {
            self.info(String::from(dil!("Pano boş", "The clipboard is empty")));
            return;
        }
        self.snapshot(EditKind::Other);
        for (i, l) in self.clipboard.clone().into_iter().enumerate() {
            self.lines.insert(self.cy + i, l);
        }
        self.cy += self.clipboard.len();
        self.cy = self.cy.min(self.lines.len() - 1);
        self.cx = 0;
    }

    fn duplicate_line(&mut self) {
        self.snapshot(EditKind::Other);
        let l = self.lines[self.cy].clone();
        self.lines.insert(self.cy + 1, l);
        self.cy += 1;
    }

    // ---- hareket ----

    fn move_vertical(&mut self, delta: isize) {
        let target = (self.cy as isize + delta).clamp(0, self.lines.len() as isize - 1) as usize;
        self.cy = target;
        self.cx = index_for_col(&self.lines[self.cy], self.want_col);
    }

    fn word_left(&mut self) {
        if self.cx == 0 {
            if self.cy > 0 {
                self.cy -= 1;
                self.cx = self.lines[self.cy].len();
            }
            return;
        }
        let l = &self.lines[self.cy];
        let mut x = self.cx;
        while x > 0 && !l[x - 1].is_alphanumeric() {
            x -= 1;
        }
        while x > 0 && l[x - 1].is_alphanumeric() {
            x -= 1;
        }
        self.cx = x;
    }

    fn word_right(&mut self) {
        let l = &self.lines[self.cy];
        if self.cx >= l.len() {
            if self.cy + 1 < self.lines.len() {
                self.cy += 1;
                self.cx = 0;
            }
            return;
        }
        let mut x = self.cx;
        while x < l.len() && l[x].is_alphanumeric() {
            x += 1;
        }
        while x < l.len() && !l[x].is_alphanumeric() {
            x += 1;
        }
        self.cx = x;
    }

    fn scroll(&mut self) {
        let h = self.text_rows();
        if self.cy < self.top {
            self.top = self.cy;
        }
        if self.cy >= self.top + h {
            self.top = self.cy + 1 - h;
        }
        let col = display_col(&self.lines[self.cy], self.cx);
        let w = self.text_cols();
        if col < self.left {
            self.left = col;
        }
        if col >= self.left + w {
            self.left = col + 1 - w;
        }
    }

    // ---- dosya ----

    fn save(&mut self) -> bool {
        let path = match &self.path {
            Some(p) => p.clone(),
            None => match self.prompt(dil!("Dosya adı: ", "File name: "), "") {
                Some(p) if !p.is_empty() => {
                    self.lang = Lang::from_path(&p);
                    self.path = Some(p.clone());
                    p
                }
                _ => {
                    self.info(String::from(dil!("Kaydetme iptal edildi", "Save canceled")));
                    return false;
                }
            },
        };
        let mut out = String::new();
        for (i, l) in self.lines.iter().enumerate() {
            out.extend(l.iter());
            if i + 1 < self.lines.len() || self.trailing_newline {
                out.push('\n');
            }
        }
        match fs::write(&path, out.as_bytes()) {
            Ok(()) => {
                self.modified = false;
                self.info(dil!(format!("{} satır yazıldı → {path}" => "{} lines written → {path}", self.lines.len())));
                fs::sync();
                true
            }
            Err(e) => {
                self.error(dil!(format!("Kaydedilemedi: {path}: {e}" => "Could not save: {path}: {e}")));
                false
            }
        }
    }

    // ---- arama ----

    fn find_next(&mut self, from_next: bool) -> bool {
        if self.search.is_empty() {
            return false;
        }
        let needle: Vec<char> = self.search.to_lowercase().chars().collect();
        let n = self.lines.len();
        let (oy, ox) = (self.cy, self.cx);
        for step in 0..=n {
            let y = (oy + step) % n;
            let line: Vec<char> = self.lines[y].iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
            let start = if step == 0 { ox + from_next as usize } else { 0 };
            if start > line.len() || line.len() < needle.len() {
                continue;
            }
            let Some(pos) = line[start..].windows(needle.len()).position(|w| w == needle.as_slice()) else { continue };
            let x = start + pos;
            // Tam tur: başlangıç noktasını geçmeden dur.
            if step == n && x >= ox {
                break;
            }
            self.cy = y;
            self.cx = x;
            self.want_col = display_col(&self.lines[y], x);
            if y < oy || (y == oy && step > 0) {
                self.info(String::from(dil!("Aramada başa dönüldü", "Search wrapped to the start")));
            }
            return true;
        }
        self.error(dil!(format!("Bulunamadı: {}" => "Not found: {}", self.search)));
        false
    }

    fn replace_all(&mut self) {
        let Some(from) = self.prompt(dil!("Değiştirilecek: ", "Replace: "), &self.search.clone()) else { return };
        if from.is_empty() {
            return;
        }
        let Some(to) = self.prompt(&dil!(format!("'{from}' yerine: " => "Replace '{from}' with: ")), "") else { return };
        self.snapshot(EditKind::Other);
        let mut count = 0;
        for l in self.lines.iter_mut() {
            let s: String = l.iter().collect();
            let c = s.matches(from.as_str()).count();
            if c > 0 {
                count += c;
                *l = s.replace(from.as_str(), &to).chars().collect();
            }
        }
        self.cx = self.cx.min(self.lines[self.cy].len());
        self.search = from;
        self.info(dil!(format!("{count} yer değiştirildi" => "{count} replaced")));
    }

    fn goto_line(&mut self) {
        let Some(s) = self.prompt(dil!("Satır: ", "Line: "), "") else { return };
        match s.trim().parse::<usize>() {
            Ok(n) if n > 0 => {
                self.cy = (n - 1).min(self.lines.len() - 1);
                self.cx = 0;
                self.want_col = 0;
            }
            _ => self.error(String::from(dil!("Geçersiz satır numarası", "Invalid line number"))),
        }
    }

    // ---- çizim ----

    fn render_line(&self, y: usize, width: usize) -> String {
        let line = &self.lines[y];
        let styles = highlight::highlight(self.lang, line);
        // Sekmeleri genişletilmiş hücreler
        let mut cells: Vec<(char, Style)> = Vec::new();
        for (i, &c) in line.iter().enumerate() {
            let st = styles.get(i).copied().unwrap_or(Style::Normal);
            if c == '\t' {
                let next = (cells.len() / TAB + 1) * TAB;
                while cells.len() < next {
                    cells.push((' ', st));
                }
            } else {
                cells.push((c, st));
            }
        }
        let mut out = String::new();
        let mut cur = Style::Normal;
        for &(c, st) in cells.iter().skip(self.left).take(width) {
            if st != cur {
                out.push_str(st.ansi());
                cur = st;
            }
            out.push(c);
        }
        if cur != Style::Normal {
            out.push_str("\x1b[0m");
        }
        // Arama eşleşmelerini vurgulamak yerine sağ kenarda taşma işareti
        if cells.len() > self.left + width {
            out.push_str("\x1b[0m\x1b[90m›");
        }
        out
    }

    fn draw(&mut self) {
        let (cols, rows) = larp::tty::size();
        if (cols, rows) != (self.cols, self.rows) {
            self.cols = cols;
            self.rows = rows;
            self.screen.invalidate();
        }
        self.scroll();
        let gutter = self.gutter();
        let width = self.text_cols().saturating_sub(1);
        let mut out: Vec<String> = Vec::with_capacity(self.rows);

        // Başlık çubuğu
        let name = self.path.clone().unwrap_or_else(|| String::from(dil!("[adsız]", "[untitled]")));
        let left = format!(" edit  {}{}", name, if self.modified { " ●" } else { "" });
        let right = dil!(format!("{}  satır {}/{}, sütun {} " => "{}  line {}/{}, column {} ", self.lang.name(), self.cy + 1, self.lines.len(), display_col(&self.lines[self.cy], self.cx) + 1));
        let pad = self.cols.saturating_sub(left.chars().count() + right.chars().count());
        out.push(format!("\x1b[44;30;1m{left}{}{right}\x1b[0m", " ".repeat(pad)));

        for r in 0..self.text_rows() {
            let y = self.top + r;
            if y < self.lines.len() {
                let num_style = if y == self.cy { "\x1b[33m" } else { "\x1b[90m" };
                out.push(format!("{num_style}{:>w$} \x1b[90m│\x1b[0m{}", y + 1, self.render_line(y, width), w = gutter - 2));
            } else {
                out.push(format!("\x1b[90m{:>w$} \x1b[0m", "~", w = gutter - 2));
            }
        }

        // İleti satırı
        let msg = if self.message_is_error {
            format!("\x1b[1;31m {}\x1b[0m", self.message)
        } else {
            format!("\x1b[32m {}\x1b[0m", self.message)
        };
        out.push(msg);
        // Kısayol çubuğu
        let keys = [("^S", dil!("Kaydet", "Save")), ("^Q", dil!("Çık", "Quit")), ("^F", dil!("Bul", "Find")), ("^R", dil!("Değiştir", "Replace")), ("^G", dil!("Satır", "Line")), ("^K", dil!("Kes", "Cut")), ("^C", dil!("Kopyala", "Copy")), ("^U", dil!("Yapıştır", "Paste")), ("^Z", dil!("Geri al", "Undo")), ("^Y", dil!("Yinele", "Redo"))];
        let mut bar = String::new();
        let mut w = 0;
        for (k, d) in keys {
            let item_w = k.len() + d.chars().count() + 3;
            if w + item_w > self.cols {
                break;
            }
            bar.push_str(&format!("\x1b[7m{k}\x1b[0m {d}  "));
            w += item_w;
        }
        out.push(bar);
        out.truncate(self.rows);

        let cur_row = 1 + self.cy - self.top;
        let cur_col = gutter + display_col(&self.lines[self.cy], self.cx) - self.left;
        self.screen.draw(&out, Some((cur_row, cur_col)));
    }

    /// İleti satırında metin sorar (Esc: iptal).
    fn prompt(&mut self, label: &str, initial: &str) -> Option<String> {
        let mut input: Vec<char> = initial.chars().collect();
        let mut term = Term::new(false);
        loop {
            let row = self.rows.saturating_sub(1);
            let text: String = input.iter().collect();
            larp::term::write(&format!("\x1b[{row};1H\x1b[0m\x1b[K\x1b[1;33m {label}\x1b[0m{text}\x1b[?25h"));
            self.screen.invalidate();
            match term.read_key(None)? {
                Key::Enter => {
                    self.message.clear();
                    return Some(text);
                }
                Key::Esc | Key::Ctrl('c') | Key::Ctrl('q') => {
                    self.info(String::from(dil!("İptal edildi", "Canceled")));
                    return None;
                }
                Key::Backspace => {
                    input.pop();
                }
                Key::Char(c) => input.push(c),
                _ => {}
            }
        }
    }

    fn confirm_quit(&mut self) {
        if !self.modified {
            self.quit = true;
            return;
        }
        let Some(ans) = self.prompt(dil!("Değişiklikler kaydedilsin mi? (e/h) ", "Save changes? (y/n) "), "") else { return };
        match ans.trim().to_lowercase().as_str() {
            "e" | "evet" | "y" | "yes" => {
                if self.save() {
                    self.quit = true;
                }
            }
            "h" | "hayır" | "n" | "no" => self.quit = true,
            _ => self.info(String::from(dil!("Çıkış iptal edildi", "Quit canceled"))),
        }
    }

    fn handle(&mut self, key: Key) {
        let was_cut = core::mem::replace(&mut self.last_was_cut, false);
        let mut keep_col = false;
        let edit_kind_before = self.last_edit;
        match key {
            Key::Char(c) => self.insert_char(c),
            Key::Tab => {
                let col = display_col(&self.lines[self.cy], self.cx);
                for _ in 0..TAB - col % TAB {
                    self.insert_char(' ');
                }
            }
            Key::Enter => self.newline(),
            Key::Backspace => self.backspace(),
            Key::Delete => self.delete(),
            Key::Left => {
                if self.cx > 0 {
                    self.cx -= 1;
                } else if self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.lines[self.cy].len();
                }
            }
            Key::Right => {
                if self.cx < self.lines[self.cy].len() {
                    self.cx += 1;
                } else if self.cy + 1 < self.lines.len() {
                    self.cy += 1;
                    self.cx = 0;
                }
            }
            Key::Up => {
                self.move_vertical(-1);
                keep_col = true;
            }
            Key::Down => {
                self.move_vertical(1);
                keep_col = true;
            }
            Key::PageUp => {
                self.move_vertical(-(self.text_rows() as isize));
                keep_col = true;
            }
            Key::PageDown => {
                self.move_vertical(self.text_rows() as isize);
                keep_col = true;
            }
            Key::Home | Key::Ctrl('a') => {
                // Önce girintinin sonuna, tekrar basılırsa satır başına
                let indent = self.lines[self.cy].iter().take_while(|c| c.is_whitespace()).count();
                self.cx = if self.cx == indent { 0 } else { indent };
            }
            Key::End | Key::Ctrl('e') => self.cx = self.lines[self.cy].len(),
            Key::CtrlHome => {
                self.cy = 0;
                self.cx = 0;
            }
            Key::CtrlEnd => {
                self.cy = self.lines.len() - 1;
                self.cx = self.lines[self.cy].len();
            }
            Key::CtrlLeft => self.word_left(),
            Key::CtrlRight => self.word_right(),
            Key::Ctrl('s') => {
                self.save();
            }
            Key::Ctrl('q') | Key::Ctrl('x') => self.confirm_quit(),
            Key::Ctrl('f') => {
                if let Some(s) = self.prompt(dil!("Ara: ", "Find: "), &self.search.clone()) {
                    if !s.is_empty() {
                        self.search = s;
                        self.find_next(false);
                    }
                }
            }
            Key::Ctrl('n') | Key::F(3) => {
                self.find_next(true);
            }
            Key::Ctrl('r') => self.replace_all(),
            Key::Ctrl('g') => self.goto_line(),
            Key::Ctrl('k') => {
                self.last_was_cut = was_cut;
                self.cut_line();
                self.last_was_cut = true;
            }
            Key::Ctrl('c') => self.copy_line(),
            Key::Ctrl('u') | Key::Ctrl('v') => self.paste(),
            Key::Ctrl('d') => self.duplicate_line(),
            Key::Ctrl('z') => self.undo_step(false),
            Key::Ctrl('y') => self.undo_step(true),
            Key::Ctrl('l') => self.screen.invalidate(),
            Key::F(1) => self.info(String::from(
                dil!("^S kaydet ^Q çık ^F bul ^N sonraki ^R değiştir ^G satıra git ^K kes ^C kopyala ^U yapıştır ^D çoğalt ^Z/^Y geri al/yinele", "^S save ^Q quit ^F find ^N next ^R replace ^G go to line ^K cut ^C copy ^U paste ^D duplicate ^Z/^Y undo/redo"),
            )),
            _ => {}
        }
        // Düzenleme dışı tuşlar geri alma gruplamasını bitirir.
        if self.last_edit == edit_kind_before && !matches!(key, Key::Char(_) | Key::Backspace | Key::Delete | Key::Tab) {
            self.last_edit = EditKind::Other;
        }
        if !keep_col {
            self.want_col = display_col(&self.lines[self.cy], self.cx);
        }
    }
}

fn main() -> i32 {
    let args = env::args();
    if args.get(1).is_some_and(|a| *a == "-h" || *a == "--help") {
        dil!(println!("Kullanım: edit [dosya]" => "Usage: edit [file]"));
        return 0;
    }
    if !larp::tty::is_tty(0) {
        dil!(larp::eprintln!("edit: bir terminal gerekli" => "edit: a terminal is required"));
        return 1;
    }
    let mut ed = Editor::new(args.get(1).copied());
    let mut term = Term::new(true);
    while !ed.quit {
        ed.draw();
        let Some(key) = term.read_key(None) else { break };
        if !matches!(key, Key::Unknown) {
            ed.message.clear();
            ed.message_is_error = false;
        }
        ed.handle(key);
    }
    drop(term);
    0
}
