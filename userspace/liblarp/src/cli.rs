//! Komut satırı argümanı ayrıştırma ve hata bildirimi yardımcıları.
//!
//! Kısa seçenekler birleştirilebilir (`-la`); değer alan seçenekler bitişik
//! (`-n5`) ya da ayrı (`-n 5`) yazılabilir. `--` sonrasındaki her şey ve tek
//! başına `-` serbest argümandır. `-5` gibi sayılar, `n` değer alıyorsa `-n 5`
//! kabul edilir.

use crate::dil;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Display;

use crate::env;

pub struct Args {
    flags: Vec<char>,
    values: Vec<(char, &'static str)>,
    long: Vec<&'static str>,
    pub free: Vec<&'static str>,
}

impl Args {
    pub fn has(&self, c: char) -> bool {
        self.flags.contains(&c)
    }

    /// `--uzun` seçeneği verildi mi
    pub fn has_long(&self, name: &str) -> bool {
        self.long.contains(&name)
    }

    pub fn value(&self, c: char) -> Option<&'static str> {
        self.values.iter().rev().find(|(k, _)| *k == c).map(|(_, v)| *v)
    }

    /// Sayısal değer; yoksa varsayılan, hatalıysa programı bitirir.
    pub fn num(&self, c: char, default: i64) -> i64 {
        match self.value(c) {
            None => default,
            Some(v) => v.parse().unwrap_or_else(|_| fail(dil!(crate::format!("geçersiz sayı: {v}" => "invalid number: {v}")))),
        }
    }

    pub fn help_requested(&self) -> bool {
        self.has_long("help") || self.has('h') && !self.values.iter().any(|(k, _)| *k == 'h')
    }
}

/// Program argümanlarını ayrıştırır; `with_value`, değer alan seçeneklerdir.
pub fn parse(with_value: &str) -> Args {
    let all = env::args();
    let mut a = Args { flags: Vec::new(), values: Vec::new(), long: Vec::new(), free: Vec::new() };
    let mut i = 1;
    let mut only_free = false;
    while i < all.len() {
        let s = all[i];
        i += 1;
        if only_free || s == "-" || !s.starts_with('-') {
            a.free.push(s);
            continue;
        }
        if s == "--" {
            only_free = true;
            continue;
        }
        if let Some(l) = s.strip_prefix("--") {
            a.long.push(l);
            continue;
        }
        let body = &s[1..];
        if body.chars().all(|c| c.is_ascii_digit()) && with_value.contains('n') {
            a.values.push(('n', body));
            continue;
        }
        for (idx, c) in body.char_indices() {
            if with_value.contains(c) {
                let rest = &body[idx + c.len_utf8()..];
                if !rest.is_empty() {
                    a.values.push((c, rest));
                } else if i < all.len() {
                    a.values.push((c, all[i]));
                    i += 1;
                } else {
                    fail(dil!(crate::format!("-{c} seçeneği bir değer ister" => "option -{c} requires a value")));
                }
                break;
            }
            a.flags.push(c);
        }
    }
    a
}

/// "program: ileti" biçiminde hata yazar.
pub fn error(msg: impl Display) {
    crate::eprintln!("{}: {msg}", env::program_name());
}

/// Hata yazıp 1 koduyla çıkar.
pub fn fail(msg: impl Display) -> ! {
    error(msg);
    crate::io::flush();
    crate::sys::exit(1)
}

/// Basit kullanım metni yazar.
pub fn usage(text: &str) {
    dil!(crate::println!("Kullanım: {} {text}" => "Usage: {} {text}", env::program_name()));
}

/// Bir dosyanın içeriği ya da `-`/boşsa standart giriş.
pub fn read_input(path: Option<&str>) -> crate::Result<Vec<u8>> {
    match path {
        None | Some("-") => crate::io::read_to_end(crate::io::STDIN),
        Some(p) => crate::fs::read(p),
    }
}

/// UTF-8'e kayıplı çeviri.
pub fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Kullanıcı açıkça onayladı mı (iki dilde de; geri alınamaz işler için tam sözcük)
pub fn is_yes(answer: &str) -> bool {
    matches!(answer.trim(), "evet" | "Evet" | "yes" | "Yes")
}
