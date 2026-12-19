//! /bin/cut — satırlardan alan ya da karakter seçer.
//!
//!   cut -f LİSTE [-d AYRAÇ] [-s] [DOSYA...]
//!   cut -c LİSTE [DOSYA...]
//! LİSTE: 1,3,5-7,9- ya da -4 (1 tabanlı). Öntanımlı ayraç sekme.

#![no_std]
#![no_main]

use larp::{String, Vec, cli, io};

larp::main!(main);

fn parse_list(s: &str) -> Option<Vec<(usize, usize)>> {
    let mut out = Vec::new();
    for part in s.split(',') {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (if a.is_empty() { 1 } else { a.parse().ok()? }, if b.is_empty() { usize::MAX } else { b.parse().ok()? }),
            None => {
                let n = part.parse().ok()?;
                (n, n)
            }
        };
        if a == 0 || b < a {
            return None;
        }
        out.push((a, b));
    }
    Some(out)
}

fn selected(list: &[(usize, usize)], i: usize) -> bool {
    list.iter().any(|&(a, b)| a <= i && i <= b)
}

fn main() -> i32 {
    let a = cli::parse("fcd");
    let (fields, chars) = (a.value('f'), a.value('c'));
    if a.help_requested() || fields.is_some() == chars.is_some() {
        cli::usage("cut -f LİSTE [-d AYRAÇ] [-s] [DOSYA...] | cut -c LİSTE [DOSYA...]");
        return 2;
    }
    let list = parse_list(fields.or(chars).unwrap()).unwrap_or_else(|| cli::fail("geçersiz liste"));
    let delim = a.value('d').map(|d| d.chars().next().unwrap_or('\t')).unwrap_or('\t');
    let files: Vec<Option<&str>> = if a.free.is_empty() { larp::vec![None] } else { a.free.iter().map(|f| Some(*f)).collect() };
    let mut out = String::new();
    for f in files {
        let data = cli::read_input(f).unwrap_or_else(|e| cli::fail(larp::format!("{}: {e}", f.unwrap_or("-"))));
        let text = String::from_utf8_lossy(&data);
        for line in text.lines() {
            if fields.is_some() {
                if !line.contains(delim) {
                    if !a.has('s') {
                        out.push_str(line);
                        out.push('\n');
                    }
                    continue;
                }
                let picked: Vec<&str> = line.split(delim).enumerate().filter(|(i, _)| selected(&list, i + 1)).map(|(_, s)| s).collect();
                let mut d = [0u8; 4];
                out.push_str(&picked.join(delim.encode_utf8(&mut d)));
            } else {
                out.extend(line.chars().enumerate().filter(|(i, _)| selected(&list, i + 1)).map(|(_, c)| c));
            }
            out.push('\n');
        }
    }
    let _ = io::write_all(io::STDOUT, out.as_bytes());
    0
}
