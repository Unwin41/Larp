//! /bin/tr — karakterleri çevirir, siler ya da tekrarları sıkıştırır.
//!
//!   tr [-c] [-d] [-s] KÜME1 [KÜME2]
//! Kümeler: a-z aralıkları, \n \t \\ kaçışları, [:lower:] [:upper:] [:digit:]
//! [:alpha:] [:alnum:] [:space:] [:punct:] sınıfları.

#![no_std]
#![no_main]

use larp::{String, Vec, cli, io};

larp::main!(main);

fn expand(set: &str) -> Vec<char> {
    let c: Vec<char> = set.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let esc = |c: char| match c {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        '0' => '\0',
        o => o,
    };
    while i < c.len() {
        if c[i] == '[' && c.get(i + 1) == Some(&':') {
            if let Some(end) = (i + 2..c.len()).find(|&j| c[j] == ':' && c.get(j + 1) == Some(&']')) {
                let name: String = c[i + 2..end].iter().collect();
                let r: &[(char, char)] = match name.as_str() {
                    "lower" => &[('a', 'z')],
                    "upper" => &[('A', 'Z')],
                    "digit" => &[('0', '9')],
                    "alpha" => &[('A', 'Z'), ('a', 'z')],
                    "alnum" => &[('0', '9'), ('A', 'Z'), ('a', 'z')],
                    "space" => &[('\t', '\r'), (' ', ' ')],
                    "blank" => &[('\t', '\t'), (' ', ' ')],
                    "punct" => &[('!', '/'), (':', '@'), ('[', '`'), ('{', '~')],
                    _ => cli::fail(larp::format!("bilinmeyen sınıf: {name}")),
                };
                for &(a, b) in r {
                    out.extend((a as u32..=b as u32).filter_map(char::from_u32));
                }
                i = end + 2;
                continue;
            }
        }
        let (ch, next) = if c[i] == '\\' && i + 1 < c.len() { (esc(c[i + 1]), i + 2) } else { (c[i], i + 1) };
        if next + 1 < c.len() + 1 && c.get(next) == Some(&'-') && next + 1 < c.len() {
            let (hi, after) = if c[next + 1] == '\\' && next + 2 < c.len() { (esc(c[next + 2]), next + 3) } else { (c[next + 1], next + 2) };
            if hi >= ch {
                out.extend((ch as u32..=hi as u32).filter_map(char::from_u32));
                i = after;
                continue;
            }
        }
        out.push(ch);
        i = next;
    }
    out
}

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() || a.free.is_empty() || a.free.len() > 2 {
        cli::usage("tr [-c] [-d] [-s] KÜME1 [KÜME2]");
        return 2;
    }
    let (del, squeeze, comp) = (a.has('d'), a.has('s'), a.has('c'));
    let s1 = expand(a.free[0]);
    let s2 = a.free.get(1).map(|s| expand(s)).unwrap_or_default();
    if !del && !squeeze && s2.is_empty() {
        cli::fail("ikinci küme gerekli");
    }
    let in1 = |c: char| s1.contains(&c) != comp;
    let data = cli::read_input(None).unwrap_or_default();
    let text = String::from_utf8_lossy(&data);
    let mut out = String::with_capacity(text.len());
    let mut last: Option<char> = None;
    for ch in text.chars() {
        let mapped = if del {
            if in1(ch) {
                continue;
            }
            ch
        } else if !s2.is_empty() && in1(ch) {
            if comp {
                *s2.last().unwrap()
            } else {
                let i = s1.iter().position(|&x| x == ch).unwrap();
                *s2.get(i).unwrap_or(s2.last().unwrap())
            }
        } else {
            ch
        };
        // -s: son kümedeki karakterlerin tekrarını sıkıştır
        let sq_set = if del || s2.is_empty() { &s1 } else { &s2 };
        if squeeze && last == Some(mapped) && (sq_set.contains(&mapped) != (comp && (del || s2.is_empty()))) {
            continue;
        }
        last = Some(mapped);
        out.push(mapped);
    }
    let _ = io::write_all(io::STDOUT, out.as_bytes());
    0
}
