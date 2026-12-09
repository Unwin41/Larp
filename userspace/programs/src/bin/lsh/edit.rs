//! Satır düzenleyici: imleç hareketi, geçmiş, sekme tamamlama.
//!
//! Terminal ham moda alınır; satır her değişiklikte istem başından yeniden
//! çizilir. Satır ekran genişliğini aşınca alt satırlara sarar; imleç konumu
//! (istem başına göre) satır/sütun olarak izlenir.

use alloc::string::String;
use alloc::vec::Vec;

use larp::{format, fs, io, sys, tty};

pub enum ReadResult {
    Line(String),
    /// Ctrl+C: satır iptal
    Interrupted,
    /// Ctrl+D boş satırda
    Eof,
}

/// Tamamlama bağlamı (kabuk tarafından sağlanır).
pub trait Completer {
    /// İlk sözcük için aday komut adları
    fn commands(&self) -> Vec<String>;
}

pub struct Editor {
    pub history: Vec<String>,
    /// İstemin ekrandaki genişliği (hücre)
    prompt_w: usize,
    prompt: String,
    buf: Vec<char>,
    pos: usize,
    /// Terminal imlecinin istem başına göre satırı
    cur_row: usize,
    cols: usize,
    /// Okunmuş ama işlenmemiş baytlar
    pending: Vec<u8>,
    last_was_tab: bool,
}

const MAX_HISTORY: usize = 500;

/// Kaçış dizileri hariç görünür genişlik.
fn visible_width(s: &str) -> usize {
    let mut w = 0;
    let mut esc = false;
    let mut csi = false;
    for c in s.chars() {
        if esc {
            if csi {
                if ('@'..='~').contains(&c) {
                    esc = false;
                    csi = false;
                }
            } else if c == '[' {
                csi = true;
            } else {
                esc = false;
            }
            continue;
        }
        match c {
            '\x1b' => esc = true,
            '\n' => w = 0,
            c if !c.is_control() => w += 1,
            _ => {}
        }
    }
    w
}

#[derive(Debug)]
enum Key {
    Char(char),
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    WordLeft,
    WordRight,
    Tab,
    Ctrl(char),
    Unknown,
}

impl Editor {
    pub fn new() -> Self {
        Self {
            history: Vec::new(),
            prompt_w: 0,
            prompt: String::new(),
            buf: Vec::new(),
            pos: 0,
            cur_row: 0,
            cols: 80,
            pending: Vec::new(),
            last_was_tab: false,
        }
    }

    pub fn add_history(&mut self, line: &str) {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with(' ') {
            return;
        }
        if self.history.last().is_some_and(|l| l == line) {
            return;
        }
        self.history.push(String::from(line));
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
    }

    pub fn load_history(&mut self, path: &str) {
        if let Ok(s) = fs::read_to_string(path) {
            for l in s.lines() {
                self.add_history(l);
            }
        }
    }

    pub fn save_history(&self, path: &str) {
        let mut s = String::new();
        for l in &self.history {
            s.push_str(l);
            s.push('\n');
        }
        let _ = fs::write(path, s.as_bytes());
    }

    fn read_byte(&mut self) -> Option<u8> {
        if !self.pending.is_empty() {
            return Some(self.pending.remove(0));
        }
        let mut b = [0u8; 64];
        match sys::read(io::STDIN, &mut b) {
            Ok(0) | Err(_) => None,
            Ok(n) => {
                self.pending.extend_from_slice(&b[1..n]);
                Some(b[0])
            }
        }
    }

    fn read_key(&mut self) -> Option<Key> {
        let b = self.read_byte()?;
        Some(match b {
            b'\r' | b'\n' => Key::Enter,
            0x7F | 0x08 => Key::Backspace,
            b'\t' => Key::Tab,
            0x1B => {
                let Some(b1) = self.read_byte() else { return Some(Key::Unknown) };
                if b1 != b'[' && b1 != b'O' {
                    // Alt+b / Alt+f
                    return Some(match b1 {
                        b'b' => Key::WordLeft,
                        b'f' => Key::WordRight,
                        _ => Key::Unknown,
                    });
                }
                let mut params = Vec::new();
                let fin = loop {
                    match self.read_byte() {
                        Some(c @ b'0'..=b'9') | Some(c @ b';') => params.push(c),
                        Some(c) => break c,
                        None => return Some(Key::Unknown),
                    }
                };
                let p = core::str::from_utf8(&params).unwrap_or("");
                let ctrl = p.ends_with(";5");
                match fin {
                    b'A' => Key::Up,
                    b'B' => Key::Down,
                    b'C' if ctrl => Key::WordRight,
                    b'D' if ctrl => Key::WordLeft,
                    b'C' => Key::Right,
                    b'D' => Key::Left,
                    b'H' => Key::Home,
                    b'F' => Key::End,
                    b'~' => match p {
                        "1" | "7" => Key::Home,
                        "4" | "8" => Key::End,
                        "3" => Key::Delete,
                        _ => Key::Unknown,
                    },
                    _ => Key::Unknown,
                }
            }
            c @ 1..=26 => Key::Ctrl((b'a' + c - 1) as char),
            c if c < 0x80 => Key::Char(c as char),
            c => {
                // UTF-8 çok baytlı karakter
                let n = if c >= 0xF0 {
                    4
                } else if c >= 0xE0 {
                    3
                } else {
                    2
                };
                let mut v = alloc::vec![c];
                for _ in 1..n {
                    v.push(self.read_byte()?);
                }
                match core::str::from_utf8(&v).ok().and_then(|s| s.chars().next()) {
                    Some(ch) => Key::Char(ch),
                    None => Key::Unknown,
                }
            }
        })
    }

    fn out(&self, s: &str) {
        let _ = io::write_all(io::STDOUT, s.as_bytes());
    }

    /// İstemi ve satırı yeniden çizer; imleci `pos`'a getirir.
    fn refresh(&mut self) {
        let mut s = String::new();
        if self.cur_row > 0 {
            s.push_str(&format!("\x1b[{}A", self.cur_row));
        }
        s.push('\r');
        s.push_str(&self.prompt);
        s.extend(self.buf.iter());
        s.push_str("\x1b[J");
        let end = self.prompt_w + self.buf.len();
        let cols = self.cols.max(1);
        // Tam sınırda biten satırda imleç "sarma bekliyor" durumunda kalır: alt satıra geç.
        if end > 0 && end % cols == 0 {
            s.push_str("\r\n");
        }
        let end_row = end / cols;
        let target = self.prompt_w + self.pos;
        let (trow, tcol) = (target / cols, target % cols);
        if end_row > trow {
            s.push_str(&format!("\x1b[{}A", end_row - trow));
        }
        s.push_str(&format!("\x1b[{}G", tcol + 1));
        self.cur_row = trow;
        self.out(&s);
    }

    /// Ekranı temizledikten sonra yeniden çizim için.
    fn reset_position(&mut self) {
        self.cur_row = 0;
    }

    fn insert_str(&mut self, s: &str) {
        for c in s.chars() {
            self.buf.insert(self.pos, c);
            self.pos += 1;
        }
    }

    fn word_left(&self) -> usize {
        let mut p = self.pos;
        while p > 0 && self.buf[p - 1].is_whitespace() {
            p -= 1;
        }
        while p > 0 && !self.buf[p - 1].is_whitespace() && self.buf[p - 1] != '/' {
            p -= 1;
        }
        if p == self.pos && p > 0 {
            p -= 1;
        }
        p
    }

    fn word_right(&self) -> usize {
        let mut p = self.pos;
        let n = self.buf.len();
        while p < n && self.buf[p].is_whitespace() {
            p += 1;
        }
        while p < n && !self.buf[p].is_whitespace() && self.buf[p] != '/' {
            p += 1;
        }
        if p == self.pos && p < n {
            p += 1;
        }
        p
    }

    /// Bir satır okur.
    pub fn read_line(&mut self, prompt: &str, comp: &impl Completer) -> ReadResult {
        io::flush();
        self.prompt = String::from(prompt);
        self.prompt_w = visible_width(prompt);
        self.cols = tty::size().0;
        self.buf.clear();
        self.pos = 0;
        self.cur_row = 0;
        self.last_was_tab = false;
        let old_mode = tty::set_raw(false).ok();
        self.refresh();

        let mut hist_idx = self.history.len();
        let mut saved_current: Vec<char> = Vec::new();

        let result = loop {
            let Some(key) = self.read_key() else {
                break ReadResult::Eof;
            };
            let was_tab = core::mem::replace(&mut self.last_was_tab, false);
            match key {
                Key::Enter => {
                    if self.pos != self.buf.len() {
                        self.pos = self.buf.len();
                        self.refresh();
                    }
                    self.out("\r\n");
                    break ReadResult::Line(self.buf.iter().collect());
                }
                Key::Ctrl('c') => {
                    self.pos = self.buf.len();
                    self.refresh();
                    self.out("\x1b[90m^C\x1b[0m\r\n");
                    break ReadResult::Interrupted;
                }
                Key::Ctrl('d') => {
                    if self.buf.is_empty() {
                        self.out("\r\n");
                        break ReadResult::Eof;
                    }
                    if self.pos < self.buf.len() {
                        self.buf.remove(self.pos);
                    }
                }
                Key::Char(c) => {
                    self.buf.insert(self.pos, c);
                    self.pos += 1;
                    // Hızlı yol: satır sonuna ekleme, sarma yok
                    if self.pos == self.buf.len() && (self.prompt_w + self.pos) % self.cols.max(1) != 0 {
                        let mut b = [0u8; 4];
                        self.out(c.encode_utf8(&mut b));
                        continue;
                    }
                }
                Key::Backspace | Key::Ctrl('h') => {
                    if self.pos > 0 {
                        self.pos -= 1;
                        self.buf.remove(self.pos);
                    }
                }
                Key::Delete => {
                    if self.pos < self.buf.len() {
                        self.buf.remove(self.pos);
                    }
                }
                Key::Left | Key::Ctrl('b') => self.pos = self.pos.saturating_sub(1),
                Key::Right | Key::Ctrl('f') => self.pos = (self.pos + 1).min(self.buf.len()),
                Key::Home | Key::Ctrl('a') => self.pos = 0,
                Key::End | Key::Ctrl('e') => self.pos = self.buf.len(),
                Key::WordLeft => self.pos = self.word_left(),
                Key::WordRight => self.pos = self.word_right(),
                Key::Ctrl('u') => {
                    self.buf.drain(..self.pos);
                    self.pos = 0;
                }
                Key::Ctrl('k') => self.buf.truncate(self.pos),
                Key::Ctrl('w') => {
                    let p = self.word_left();
                    self.buf.drain(p..self.pos);
                    self.pos = p;
                }
                Key::Ctrl('l') => {
                    self.out("\x1b[2J\x1b[H");
                    self.reset_position();
                }
                Key::Up | Key::Ctrl('p') => {
                    if hist_idx > 0 {
                        if hist_idx == self.history.len() {
                            saved_current = self.buf.clone();
                        }
                        hist_idx -= 1;
                        self.buf = self.history[hist_idx].chars().collect();
                        self.pos = self.buf.len();
                    }
                }
                Key::Down | Key::Ctrl('n') => {
                    if hist_idx < self.history.len() {
                        hist_idx += 1;
                        self.buf = if hist_idx == self.history.len() {
                            saved_current.clone()
                        } else {
                            self.history[hist_idx].chars().collect()
                        };
                        self.pos = self.buf.len();
                    }
                }
                Key::Tab => {
                    self.complete(comp, was_tab);
                    self.last_was_tab = true;
                }
                _ => continue,
            }
            self.refresh();
        };
        if let Some(m) = old_mode {
            let _ = tty::set_mode(m);
        }
        result
    }

    /// Sekme tamamlama: ilk sözcükte komutlar, sonrakilerde dosya yolları.
    fn complete(&mut self, comp: &impl Completer, show_list: bool) {
        let before: String = self.buf[..self.pos].iter().collect();
        let start = before
            .char_indices()
            .rev()
            .find(|&(_, c)| c.is_whitespace() || matches!(c, '|' | ';' | '&' | '<' | '>'))
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        let word = &before[start..];
        let head = before[..start].trim_end();
        let is_command = head.is_empty() || head.ends_with(['|', ';', '&']);

        let (dir_part, prefix) = match word.rfind('/') {
            Some(i) => (&word[..=i], &word[i + 1..]),
            None => ("", word),
        };
        let mut cands: Vec<(String, bool)> = Vec::new();
        if is_command && !word.contains('/') {
            for c in comp.commands() {
                if c.starts_with(prefix) {
                    cands.push((c, false));
                }
            }
        } else {
            let dir = if dir_part.is_empty() {
                String::from(".")
            } else if let Some(rest) = dir_part.strip_prefix('~') {
                format!("/home/larp{rest}")
            } else {
                String::from(dir_part)
            };
            if let Ok(entries) = fs::read_dir(&dir) {
                for e in entries {
                    if e.name.starts_with(prefix) && (prefix.starts_with('.') || !e.name.starts_with('.')) {
                        let d = e.is_dir();
                        cands.push((e.name, d));
                    }
                }
            }
        }
        cands.sort();
        cands.dedup();
        if cands.is_empty() {
            self.out("\x07");
            return;
        }
        // Ortak önek
        let first: Vec<char> = cands[0].0.chars().collect();
        let mut common = first.len();
        for (c, _) in &cands[1..] {
            let cc: Vec<char> = c.chars().collect();
            common = common.min(first.iter().zip(cc.iter()).take_while(|(a, b)| a == b).count());
        }
        let prefix_len = prefix.chars().count();
        if cands.len() == 1 {
            let (name, is_dir) = &cands[0];
            let rest: String = name.chars().skip(prefix_len).collect();
            self.insert_str(&escape(&rest));
            self.insert_str(if *is_dir { "/" } else { " " });
            return;
        }
        if common > prefix_len {
            let rest: String = first[prefix_len..common].iter().collect();
            self.insert_str(&escape(&rest));
            return;
        }
        if !show_list {
            self.out("\x07");
            return;
        }
        // Adayları sütunlar hâlinde listele
        let width = cands.iter().map(|(c, d)| c.chars().count() + *d as usize).max().unwrap_or(1) + 2;
        let per_row = (self.cols / width).max(1);
        let mut s = String::new();
        // İmleci satır sonuna taşı, sonra alt satıra geç
        let save = self.pos;
        self.pos = self.buf.len();
        self.refresh();
        s.push_str("\r\n");
        for (i, (c, d)) in cands.iter().enumerate() {
            let name = if *d { format!("\x1b[1;34m{c}\x1b[0m/") } else { c.clone() };
            s.push_str(&name);
            if (i + 1) % per_row == 0 || i + 1 == cands.len() {
                s.push_str("\r\n");
            } else {
                for _ in c.chars().count() + *d as usize..width {
                    s.push(' ');
                }
            }
        }
        self.out(&s);
        self.pos = save;
        self.reset_position();
    }
}

/// Tamamlanan addaki özel karakterleri kaçışlar.
fn escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if c.is_whitespace() || matches!(c, '\'' | '"' | '\\' | '$' | '*' | '?' | '|' | '&' | ';' | '<' | '>' | '#') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}
