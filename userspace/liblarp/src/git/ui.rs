//! Çıktı: renkler, sayfalama, yol tırnaklama, ilerleme satırı.

use super::object::Res;
use super::os;
use crate::dil;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Default)]
pub struct Out {
    pub buf: Vec<u8>,
    pub color: bool,
    /// Terminal: denetim karakterleri süzülür, uzun çıktı sayfalanır
    pub tty: bool,
    page: bool,
    pub closed: bool,
}

impl Out {
    pub fn new(page: bool) -> Out {
        let tty = os::is_tty();
        Out { buf: Vec::new(), color: tty, tty, page: page && tty, closed: false }
    }

    pub fn raw(&mut self, d: &[u8]) {
        self.buf.extend_from_slice(d);
        if self.buf.len() > 64 << 10 && !self.page {
            self.flush();
        }
    }

    pub fn text(&mut self, s: &str) {
        if self.tty {
            let s = visible(s);
            self.raw(s.as_bytes());
        } else {
            self.raw(s.as_bytes());
        }
    }

    pub fn line(&mut self, s: &str) {
        self.text(s);
        self.raw(b"\n");
    }

    /// `code`: SGR kodu
    pub fn paint(&mut self, code: &str, s: &str) {
        if self.color {
            self.raw(format!("\x1b[{code}m").as_bytes());
            self.text(s);
            self.raw(b"\x1b[m");
        } else {
            self.text(s);
        }
    }

    pub fn paint_line(&mut self, code: &str, s: &str) {
        self.paint(code, s);
        self.raw(b"\n");
    }

    /// Dosya satırı: sonunda `\n` olabilir de olmayabilir de
    pub fn content(&mut self, code: &str, mark: &str, l: &[u8]) {
        let body = l.strip_suffix(b"\n").unwrap_or(l);
        if self.tty {
            let s = format!("{mark}{}", String::from_utf8_lossy(body));
            if code.is_empty() { self.text(&s) } else { self.paint(code, &s) }
        } else {
            self.raw(mark.as_bytes());
            self.raw(body);
        }
        self.raw(b"\n");
        if body.len() == l.len() {
            self.raw(b"\\ No newline at end of file\n");
        }
    }

    pub fn flush(&mut self) {
        if !self.buf.is_empty() && !self.closed {
            let long = self.page && self.buf.iter().filter(|b| **b == b'\n').count() + 1 > os::screen().1;
            if !(long && os::page(&self.buf)) && !os::out(&self.buf) {
                self.closed = true;
            }
        }
        self.buf.clear();
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Terminale gidecek metin: sekme, satır sonu ve renk kodu dışındaki denetim
/// karakterleri görünür yazılır.
fn visible(s: &str) -> String {
    if !s.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return s.into();
    }
    s.chars().flat_map(|c| if c.is_control() && c != '\n' && c != '\t' { ['^', char::from((c as u32 as u8 & 0x7f) ^ 0x40)] } else { ['\0', c] }).filter(|c| *c != '\0').collect()
}

/// Karşı tarafın metni: denetim karakterleri atılır.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r')).collect()
}

/// Özel karakterli yol git gibi tırnaklanır.
pub fn quote(p: &str) -> String {
    if !p.chars().any(|c| c.is_control() || c == '"' || c == '\\') {
        return p.into();
    }
    let mut s = String::from("\"");
    for c in p.chars() {
        match c {
            '"' | '\\' => s.extend(['\\', c]),
            '\n' => s.push_str("\\n"),
            '\t' => s.push_str("\\t"),
            '\r' => s.push_str("\\r"),
            c if c.is_control() => s += &format!("\\{:03o}", c as u32),
            c => s.push(c),
        }
    }
    s + "\""
}

/// Yolu bulunulan dizine göre yazar.
pub fn relative(path: &str, prefix: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (path.split('/').collect(), prefix.split('/').filter(|c| !c.is_empty()).collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count().min(a.len() - 1);
    let mut s = "../".repeat(b.len() - same);
    s += &a[same..].join("/");
    if s.is_empty() { "./".into() } else { s }
}

/// Uzun işlerde yenilenen durum satırı (yalnızca terminalde)
pub struct Progress {
    on: bool,
    last: core::cell::Cell<i64>,
    shown: core::cell::Cell<bool>,
}

impl Progress {
    pub fn new(quiet: bool) -> Progress {
        Progress { on: os::is_tty() && !quiet, last: Default::default(), shown: Default::default() }
    }

    pub fn show(&self, what: &str, done: usize, total: usize) {
        if !self.on {
            return;
        }
        let pct = (done * 100).checked_div(total).unwrap_or(0) as i64 + total as i64 * 128;
        if pct != self.last.replace(pct) {
            os::err(&format!("\r{what}: {} ({done}/{total})\x1b[K", dil!(format!("%{}" => "{}%", (done * 100).checked_div(total).unwrap_or(0)))));
            self.shown.set(true);
        }
    }

    pub fn bytes(&self, what: &str, n: usize) {
        if self.on {
            os::err(&format!("\r{what}: {} KiB\x1b[K", n / 1024));
            self.shown.set(true);
        }
    }

    pub fn end(&self) {
        if self.shown.replace(false) {
            os::err("\n");
        }
    }
}

pub fn fail<T>(tr: &str, en: &str) -> Res<T> {
    Err(if crate::dil::en() { en } else { tr }.into())
}
