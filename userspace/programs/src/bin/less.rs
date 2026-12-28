//! /bin/less — sayfalayıcı (`more` adıyla da çalışır).
//!
//! ↑/↓ satır, Boşluk/PgDn sayfa, b/PgUp geri, g/G baş/son, /desen ara, n sonraki, q çıkış.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::term::{self, Key, Screen, Term};
use larp::{cli, format, fs, io, print, tty};

larp::main!(main);

/// Satırı ekran genişliğinde parçalara böler (kaçış dizileri korunur).
fn wrap(line: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut w = 0;
    let mut esc = 0;
    for c in line.chars() {
        let c = if c == '\t' { ' ' } else { c };
        cur.push(c);
        match esc {
            1 => esc = if c == '[' { 2 } else { 0 },
            2 => {
                if ('@'..='~').contains(&c) {
                    esc = 0;
                }
            }
            _ if c == '\x1b' => esc = 1,
            _ => {
                w += 1;
                if w == width {
                    out.push(core::mem::take(&mut cur));
                    w = 0;
                }
            }
        }
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

fn main() -> i32 {
    let a = cli::parse("");
    let path = a.free.first().copied();
    let data = match cli::read_input(path) {
        Ok(d) => d,
        Err(e) => cli::fail(larp::format_args!("{}: {e}", path.unwrap_or("-"))),
    };
    let text = cli::lossy(&data);
    // Çıkış terminal değilse ya da girdi borudan geliyor ve terminal yoksa: düz yaz
    if !tty::is_tty(1) {
        print!("{text}");
        return 0;
    }
    // Standart giriş borudan geldiyse tuşları terminalden okuyamayız: düz yaz
    if path.is_none() && !tty::is_tty(0) {
        print!("{text}");
        return 0;
    }
    let raw_lines: Vec<&str> = text.lines().collect();
    let mut term = Term::new(true);
    let mut screen = Screen::new();
    let mut top = 0usize;
    let mut search = String::new();
    let mut message = String::new();
    let mut cols_cached = 0;
    let mut lines: Vec<String> = Vec::new();
    loop {
        let (cols, rows) = term.size();
        if cols != cols_cached {
            cols_cached = cols;
            lines = raw_lines.iter().flat_map(|l| wrap(l, cols)).collect();
            screen.invalidate();
        }
        let h = rows.saturating_sub(1).max(1);
        let max_top = lines.len().saturating_sub(h);
        top = top.min(max_top);
        let mut out: Vec<String> = Vec::with_capacity(rows);
        for i in 0..h {
            match lines.get(top + i) {
                Some(l) => out.push(l.clone()),
                None => out.push(String::from("\x1b[90m~")),
            }
        }
        let pct = if lines.len() <= h { 100 } else { (top + h) * 100 / lines.len() };
        let name = path.unwrap_or(dil!("(standart giriş)", "(standard input)"));
        let status = if message.is_empty() {
            dil!(format!(" {name}  satır {}-{}/{}  %{pct}  (q: çık, /: ara, h: yardım)" => " {name}  lines {}-{}/{}  {pct}%  (q: quit, /: search, h: help)", top + 1, (top + h).min(lines.len()), lines.len()))
        } else {
            format!(" {message}")
        };
        out.push(format!("\x1b[7m{status}{}\x1b[0m", " ".repeat(cols.saturating_sub(term::visible_width(&status)))));
        screen.draw(&out, None);
        message.clear();
        let Some(k) = term.read_key(None) else { break };
        match k {
            Key::Char('q') | Key::Char('Q') | Key::Esc | Key::Ctrl('c') => break,
            Key::Down | Key::Enter | Key::Char('j') => top += 1,
            Key::Up | Key::Char('k') => top = top.saturating_sub(1),
            Key::Char(' ') | Key::PageDown | Key::Char('f') => top += h,
            Key::PageUp | Key::Char('b') => top = top.saturating_sub(h),
            Key::Home | Key::Char('g') => top = 0,
            Key::End | Key::Char('G') => top = max_top,
            Key::Char('/') => {
                term::write(&format!("\x1b[{rows};1H\x1b[0m\x1b[K/"));
                let mut q = String::new();
                loop {
                    match term.read_key(None) {
                        Some(Key::Enter) => break,
                        Some(Key::Esc) | None => {
                            q.clear();
                            break;
                        }
                        Some(Key::Backspace) => {
                            q.pop();
                        }
                        Some(Key::Char(c)) => q.push(c),
                        _ => continue,
                    }
                    term::write(&format!("\x1b[{rows};1H\x1b[K/{q}"));
                }
                screen.invalidate();
                if !q.is_empty() {
                    search = q.to_lowercase();
                    match lines.iter().skip(top + 1).position(|l| l.to_lowercase().contains(&search)) {
                        Some(p) => top = top + 1 + p,
                        None => message = dil!(format!("Bulunamadı: {search}" => "Not found: {search}")),
                    }
                }
            }
            Key::Char('n') if !search.is_empty() => match lines.iter().skip(top + 1).position(|l| l.to_lowercase().contains(&search)) {
                Some(p) => top = top + 1 + p,
                None => message = String::from(dil!("Başka eşleşme yok", "No more matches")),
            },
            Key::Char('h') => message = String::from(dil!("↑↓ satır  Boşluk/b sayfa  g/G baş/son  /ara  n sonraki  q çık", "↑↓ line  Space/b page  g/G top/bottom  /search  n next  q quit")),
            _ => {}
        }
    }
    drop(term);
    io::flush();
    let _ = fs::exists("/");
    0
}
