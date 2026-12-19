//! /bin/xargs — standart girişteki öğelerle komut çalıştırır.
//!
//!   xargs [-n N] [-I YER] [-0] [-d AYRAÇ] [-t] [-r] [KOMUT [ARG...]]
//! Öğeler boşluk ve satır sonuyla ayrılır; tırnak ve \ kaçışı anlaşılır.
//! Komut verilmezse echo. Çıkış kodu: herhangi bir çalıştırma başarısızsa 123.

#![no_std]
#![no_main]

use larp::process::Command;
use larp::{String, Vec, cli, eprintln};

larp::main!(main);

fn split_items(input: &str, delim: Option<char>) -> Vec<String> {
    if let Some(d) = delim {
        let mut v: Vec<String> = input.split(d).map(String::from).collect();
        if v.last().is_some_and(|s| s.is_empty()) {
            v.pop();
        }
        return v;
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut have = false;
    let mut quote: Option<char> = None;
    let mut it = input.chars();
    while let Some(c) = it.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                have = true;
            }
            (None, '\\') => {
                if let Some(n) = it.next() {
                    cur.push(n);
                    have = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if have || !cur.is_empty() {
                    out.push(core::mem::take(&mut cur));
                    have = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if have || !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn main() -> i32 {
    // Komut başladıktan sonraki seçenekleri xargs'a ait sayma
    let args = larp::env::args();
    let (mut n, mut repl, mut delim, mut trace, mut no_empty) = (0usize, None::<&str>, None::<char>, false, false);
    let mut i = 1;
    while i < args.len() && args[i].starts_with('-') {
        match args[i] {
            "-n" if i + 1 < args.len() => {
                n = args[i + 1].parse().unwrap_or_else(|_| cli::fail("geçersiz -n"));
                i += 1;
            }
            "-I" if i + 1 < args.len() => {
                repl = Some(args[i + 1]);
                i += 1;
            }
            "-d" if i + 1 < args.len() => {
                delim = Some(match args[i + 1] {
                    "\\n" => '\n',
                    "\\t" => '\t',
                    d => d.chars().next().unwrap_or('\n'),
                });
                i += 1;
            }
            "-0" => delim = Some('\0'),
            "-t" => trace = true,
            "-r" => no_empty = true,
            "-h" | "--help" => {
                cli::usage("xargs [-n N] [-I YER] [-0] [-d AYRAÇ] [-t] [-r] [KOMUT [ARG...]]");
                return 0;
            }
            "--" => {
                i += 1;
                break;
            }
            o => cli::fail(larp::format!("bilinmeyen seçenek: {o}")),
        }
        i += 1;
    }
    let base: Vec<&str> = if i < args.len() { args[i..].to_vec() } else { larp::vec!["echo"] };
    let input = String::from_utf8_lossy(&cli::read_input(None).unwrap_or_default()).into_owned();
    // -I: satır başına bir çalıştırma
    let items = if repl.is_some() && delim.is_none() {
        input.lines().map(|l| String::from(l.trim())).filter(|l| !l.is_empty()).collect()
    } else {
        split_items(&input, delim)
    };
    if items.is_empty() && (no_empty || repl.is_some()) {
        return 0;
    }
    let batches: Vec<Vec<String>> = if repl.is_some() {
        items.into_iter().map(|x| larp::vec![x]).collect()
    } else if n > 0 {
        items.chunks(n).map(|c| c.to_vec()).collect()
    } else {
        larp::vec![items]
    };
    let mut status = 0;
    for b in batches {
        let argv: Vec<String> = match repl {
            Some(r) => base.iter().map(|a| a.replace(r, &b[0])).collect(),
            None => base.iter().map(|a| String::from(*a)).chain(b.into_iter()).collect(),
        };
        if trace {
            eprintln!("{}", argv.join(" "));
        }
        let prog = if argv[0].contains('/') { argv[0].clone() } else { larp::format!("/bin/{}", argv[0]) };
        let mut c = Command::new(&prog);
        c.args(argv[1..].iter().map(String::as_str));
        c.inherit_stdio();
        match c.status() {
            Ok(0) => {}
            Ok(255) => {
                eprintln!("xargs: {}: 255 ile çıktı, duruluyor", argv[0]);
                return 124;
            }
            Ok(_) => status = 123,
            Err(e) => {
                eprintln!("xargs: {}: {e}", argv[0]);
                return 127;
            }
        }
    }
    status
}
