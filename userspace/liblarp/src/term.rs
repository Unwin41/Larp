//! Tam ekran terminal uygulamaları için yardımcılar: ham mod, alternatif ekran
//! ve tuş çözümleme.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{io, sys, tty};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    CtrlLeft,
    CtrlRight,
    CtrlHome,
    CtrlEnd,
    /// F1..F4
    F(u8),
    /// Ctrl+harf ('a'..='z')
    Ctrl(char),
    Esc,
    Unknown,
}

/// Ham moddaki terminal. Bırakılınca eski mod ve ana ekran geri gelir.
pub struct Term {
    pending: Vec<u8>,
    old_mode: Option<usize>,
    alt: bool,
}

impl Term {
    /// Ham moda geçer; `alt_screen` ise alternatif ekranı açar.
    pub fn new(alt_screen: bool) -> Term {
        let old_mode = tty::set_raw(false).ok();
        if alt_screen {
            write("\x1b[?1049h\x1b[H\x1b[2J");
        }
        Term { pending: Vec::new(), old_mode, alt: alt_screen }
    }

    pub fn size(&self) -> (usize, usize) {
        tty::size()
    }

    fn byte(&mut self, timeout_ms: Option<u64>) -> Option<u8> {
        if !self.pending.is_empty() {
            return Some(self.pending.remove(0));
        }
        if let Some(t) = timeout_ms {
            if !io::wait_readable(io::STDIN, Some(t)) {
                return None;
            }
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

    /// Bir tuş okur; `timeout_ms` dolarsa `None`.
    pub fn read_key(&mut self, timeout_ms: Option<u64>) -> Option<Key> {
        let b = self.byte(timeout_ms)?;
        Some(match b {
            b'\r' | b'\n' => Key::Enter,
            b'\t' => Key::Tab,
            0x7F | 0x08 => Key::Backspace,
            0x1B => {
                let Some(b1) = self.byte(Some(30)) else { return Some(Key::Esc) };
                if b1 != b'[' && b1 != b'O' {
                    return Some(Key::Esc);
                }
                let mut params = Vec::new();
                let fin = loop {
                    match self.byte(Some(30)) {
                        Some(c @ (b'0'..=b'9' | b';')) => params.push(c),
                        Some(c) => break c,
                        None => return Some(Key::Unknown),
                    }
                };
                let p = core::str::from_utf8(&params).unwrap_or("");
                let ctrl = p.ends_with(";5");
                match (fin, b1) {
                    (b'A', _) => Key::Up,
                    (b'B', _) => Key::Down,
                    (b'C', _) if ctrl => Key::CtrlRight,
                    (b'D', _) if ctrl => Key::CtrlLeft,
                    (b'H', _) if ctrl => Key::CtrlHome,
                    (b'F', _) if ctrl => Key::CtrlEnd,
                    (b'C', _) => Key::Right,
                    (b'D', _) => Key::Left,
                    (b'H', _) => Key::Home,
                    (b'F', _) => Key::End,
                    (b'P', b'O') => Key::F(1),
                    (b'Q', b'O') => Key::F(2),
                    (b'R', b'O') => Key::F(3),
                    (b'S', b'O') => Key::F(4),
                    (b'~', _) => match p {
                        "1" | "7" => Key::Home,
                        "4" | "8" => Key::End,
                        "2" => Key::Insert,
                        "3" => Key::Delete,
                        "5" => Key::PageUp,
                        "6" => Key::PageDown,
                        _ => Key::Unknown,
                    },
                    _ => Key::Unknown,
                }
            }
            c @ 1..=26 => Key::Ctrl((b'a' + c - 1) as char),
            c if c < 0x80 => Key::Char(c as char),
            c => {
                let n = if c >= 0xF0 { 4 } else if c >= 0xE0 { 3 } else { 2 };
                let mut v = alloc::vec![c];
                for _ in 1..n {
                    v.push(self.byte(Some(30))?);
                }
                match core::str::from_utf8(&v).ok().and_then(|s| s.chars().next()) {
                    Some(ch) => Key::Char(ch),
                    None => Key::Unknown,
                }
            }
        })
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        if self.alt {
            write("\x1b[0m\x1b[?25h\x1b[?1049l");
        }
        if let Some(m) = self.old_mode {
            let _ = tty::set_mode(m);
        }
    }
}

/// Doğrudan (tamponsuz) yazar.
pub fn write(s: &str) {
    io::flush();
    let _ = io::write_all(io::STDOUT, s.as_bytes());
}

/// Satırları değişenleri yeniden çizerek güncelleyen ekran tamponu.
pub struct Screen {
    prev: Vec<String>,
}

impl Screen {
    pub fn new() -> Screen {
        Screen { prev: Vec::new() }
    }

    /// Tüm satırların yeniden çizilmesini zorlar.
    pub fn invalidate(&mut self) {
        self.prev.clear();
    }

    /// `rows` satırlarını çizer, imleci (satır, sütun) konumuna (0 tabanlı) koyar.
    pub fn draw(&mut self, rows: &[String], cursor: Option<(usize, usize)>) {
        let mut out = String::from("\x1b[?25l");
        for (i, r) in rows.iter().enumerate() {
            if self.prev.get(i) != Some(r) {
                out.push_str(&alloc::format!("\x1b[{};1H\x1b[0m{r}\x1b[0m\x1b[K", i + 1));
            }
        }
        if let Some((r, c)) = cursor {
            out.push_str(&alloc::format!("\x1b[{};{}H\x1b[?25h", r + 1, c + 1));
        }
        self.prev = rows.to_vec();
        write(&out);
    }
}

impl Default for Screen {
    fn default() -> Self {
        Self::new()
    }
}

/// Kaçış dizileri hariç görünür genişlik (her karakter bir hücre).
pub fn visible_width(s: &str) -> usize {
    let mut w = 0;
    let mut esc = 0u8; // 0 normal, 1 ESC görüldü, 2 CSI içinde
    for c in s.chars() {
        match esc {
            1 => esc = if c == '[' { 2 } else { 0 },
            2 => {
                if ('@'..='~').contains(&c) {
                    esc = 0;
                }
            }
            _ if c == '\x1b' => esc = 1,
            _ if !c.is_control() => w += 1,
            _ => {}
        }
    }
    w
}
