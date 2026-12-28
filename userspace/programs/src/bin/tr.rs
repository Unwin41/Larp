//! /bin/tr — karakterleri çevirir, siler ya da tekrarlarını sıkıştırır.
//!
//! `tr KÜME1 KÜME2`, `tr -d KÜME`, `tr -s KÜME`, `tr -c` (KÜME1'in tümleyeni).
//! Kümeler: aralıklar (`a-z`), kaçışlar (`\n`, `\t`, `\\`, `\NNN`) ve
//! sınıflar (`[:upper:]`, `[:lower:]`, `[:digit:]`, `[:alpha:]`, `[:alnum:]`,
//! `[:space:]`, `[:punct:]`). `[:lower:]` → `[:upper:]` Türkçe harfleri de çevirir.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::{cli, io, sys};

larp::main!(main);

const LOWER: &str = "abcçdefgğhıijklmnoöpqrsştuüvwxyz";
const UPPER: &str = "ABCÇDEFGĞHIİJKLMNOÖPQRSŞTUÜVWXYZ";

/// Kümeyi karakter listesine açar.
fn expand(set: &str) -> Result<Vec<char>, String> {
    let c: Vec<char> = set.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let unescape = |c: &[char], i: &mut usize| -> char {
        if c[*i] != '\\' || *i + 1 >= c.len() {
            let ch = c[*i];
            *i += 1;
            return ch;
        }
        *i += 1;
        let e = c[*i];
        *i += 1;
        match e {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'a' => '\x07',
            'b' => '\x08',
            'f' => '\x0c',
            'v' => '\x0b',
            '0'..='7' => {
                let mut v = e.to_digit(8).unwrap();
                let mut n = 1;
                while n < 3 && *i < c.len() && c[*i].is_digit(8) {
                    v = v * 8 + c[*i].to_digit(8).unwrap();
                    *i += 1;
                    n += 1;
                }
                char::from_u32(v).unwrap_or('\0')
            }
            o => o,
        }
    };
    while i < c.len() {
        if c[i] == '[' && c.get(i + 1) == Some(&':') {
            let rest: String = c[i + 2..].iter().collect();
            if let Some(end) = rest.find(":]") {
                let name = &rest[..end];
                let class: Vec<char> = match name {
                    "upper" => UPPER.chars().collect(),
                    "lower" => LOWER.chars().collect(),
                    "digit" => ('0'..='9').collect(),
                    "alpha" => LOWER.chars().chain(UPPER.chars()).collect(),
                    "alnum" => LOWER.chars().chain(UPPER.chars()).chain('0'..='9').collect(),
                    "space" => alloc::vec![' ', '\t', '\n', '\r', '\x0b', '\x0c'],
                    "blank" => alloc::vec![' ', '\t'],
                    "punct" => ('!'..='~').filter(|c| c.is_ascii_punctuation()).collect(),
                    "xdigit" => ('0'..='9').chain('a'..='f').chain('A'..='F').collect(),
                    _ => return Err(dil!(larp::format!("[:{name}:]: bilinmeyen sınıf" => "[:{name}:]: unknown class"))),
                };
                out.extend(class);
                i += 2 + name.chars().count() + 2;
                continue;
            }
        }
        let lo = unescape(&c, &mut i);
        if i + 1 < c.len() && c[i] == '-' {
            i += 1;
            let hi = unescape(&c, &mut i);
            if hi < lo {
                return Err(dil!(larp::format!("{lo}-{hi}: aralık ters" => "{lo}-{hi}: reversed range")));
            }
            out.extend((lo as u32..=hi as u32).filter_map(char::from_u32));
        } else {
            out.push(lo);
        }
    }
    Ok(out)
}

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() || a.free.is_empty() {
        cli::usage(dil!("[-c] [-d] [-s] KÜME1 [KÜME2]", "[-c] [-d] [-s] SET1 [SET2]"));
        dil!(larp::println!("  -d  KÜME1'deki karakterleri sil\n  -s  tekrarlanan karakterleri teke indir\n  -c  KÜME1'in tümleyenini kullan" => "  -d  delete the characters in SET1\n  -s  squeeze repeated characters into one\n  -c  use the complement of SET1"));
        return if a.free.is_empty() { 1 } else { 0 };
    }
    let delete = a.has('d');
    let squeeze = a.has('s');
    let complement = a.has('c') || a.has('C');
    let set1 = expand(a.free[0]).unwrap_or_else(|e| cli::fail(e));
    let set2 = match a.free.get(1) {
        Some(s) => expand(s).unwrap_or_else(|e| cli::fail(e)),
        None => Vec::new(),
    };
    if !delete && !squeeze && set2.is_empty() {
        cli::fail(dil!("ikinci küme gerekli (silmek için -d)", "a second set is required (-d to delete)"));
    }
    let in1 = |c: char| set1.contains(&c) != complement;
    // Çeviri tablosu: KÜME2 kısaysa son karakteri yinelenir.
    let translate = |c: char| -> char {
        if delete || set2.is_empty() {
            return c;
        }
        if complement {
            return if in1(c) { *set2.last().unwrap() } else { c };
        }
        match set1.iter().rposition(|&x| x == c) {
            Some(i) => set2[i.min(set2.len() - 1)],
            None => c,
        }
    };
    // Sıkıştırma kümesi: silme/çeviri varsa KÜME2, yoksa KÜME1
    let squeeze_set: &[char] = if !set2.is_empty() { &set2 } else { &set1 };
    let in_squeeze = |c: char| if set2.is_empty() { in1(c) } else { squeeze_set.contains(&c) };

    let mut buf = [0u8; 65536];
    let mut pending: Vec<u8> = Vec::new();
    let mut last: Option<char> = None;
    let mut out = String::new();
    loop {
        let n = match sys::read(io::STDIN, &mut buf) {
            Ok(0) => 0,
            Ok(n) => n,
            Err(e) => cli::fail(e),
        };
        pending.extend_from_slice(&buf[..n]);
        // Tam UTF-8 karakterlerini işle; yarım kalanı sonraki okumaya bırak.
        let valid = match core::str::from_utf8(&pending) {
            Ok(s) => s.len(),
            // Sonda yarım karakter: dosya sonu değilse beklet
            Err(e) if n > 0 && e.error_len().is_none() => e.valid_up_to(),
            Err(_) => pending.len(),
        };
        let text = String::from_utf8_lossy(&pending[..valid]).into_owned();
        pending.drain(..valid);
        for c in text.chars() {
            if delete && in1(c) {
                continue;
            }
            let t = translate(c);
            if squeeze && last == Some(t) && in_squeeze(t) {
                continue;
            }
            last = Some(t);
            out.push(t);
        }
        io::write_bytes(io::STDOUT, out.as_bytes()).ok();
        out.clear();
        if n == 0 {
            break;
        }
    }
    io::flush();
    0
}
