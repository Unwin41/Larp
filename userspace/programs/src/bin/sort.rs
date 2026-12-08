//! /bin/sort — satırları sıralar.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

use larp::{cli, println};

larp::main!(main);

/// Türkçe harf sırasına yakın karşılaştırma anahtarı.
fn key(s: &str, fold: bool) -> Vec<u32> {
    s.chars()
        .map(|c| {
            let c = if fold { c.to_lowercase().next().unwrap_or(c) } else { c };
            // Türkçe harfleri komşularının hemen ardına yerleştir.
            match c {
                'ç' => 'c' as u32 * 2 + 1,
                'ğ' => 'g' as u32 * 2 + 1,
                'ı' => 'h' as u32 * 2 + 1,
                'ö' => 'o' as u32 * 2 + 1,
                'ş' => 's' as u32 * 2 + 1,
                'ü' => 'u' as u32 * 2 + 1,
                'Ç' => 'C' as u32 * 2 + 1,
                'Ğ' => 'G' as u32 * 2 + 1,
                'İ' => 'I' as u32 * 2 + 1,
                'Ö' => 'O' as u32 * 2 + 1,
                'Ş' => 'S' as u32 * 2 + 1,
                'Ü' => 'U' as u32 * 2 + 1,
                c => c as u32 * 2,
            }
        })
        .collect()
}

fn num(s: &str) -> f64 {
    let t = s.trim_start();
    let end = t.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).unwrap_or(t.len());
    t[..end].parse().unwrap_or(0.0)
}

fn main() -> i32 {
    let a = cli::parse("k");
    let mut lines: Vec<String> = Vec::new();
    let inputs: Vec<&str> = if a.free.is_empty() { alloc::vec!["-"] } else { a.free.clone() };
    for p in inputs {
        match cli::read_input(Some(p)) {
            Ok(d) => lines.extend(cli::lossy(&d).lines().map(String::from)),
            Err(e) => cli::fail(larp::format_args!("{p}: {e}")),
        }
    }
    let field = a.value('k').and_then(|k| k.parse::<usize>().ok()).unwrap_or(0);
    let pick = |l: &String| -> String {
        if field == 0 {
            l.clone()
        } else {
            String::from(l.split_whitespace().nth(field - 1).unwrap_or(""))
        }
    };
    if a.has('n') {
        lines.sort_by(|x, y| num(&pick(x)).partial_cmp(&num(&pick(y))).unwrap_or(core::cmp::Ordering::Equal));
    } else {
        let fold = a.has('f');
        lines.sort_by_cached_key(|l| key(&pick(l), fold));
    }
    if a.has('r') {
        lines.reverse();
    }
    if a.has('u') {
        lines.dedup();
    }
    for l in lines {
        println!("{l}");
    }
    0
}
