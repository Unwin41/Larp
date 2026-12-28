//! /bin/grep — desene uyan satırları bulur.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;

use larp::regex::Regex;
use larp::{cli, fs, io, println, tty};

larp::main!(main);

fn search(re: &Regex, fd: usize, name: Option<&str>, a: &cli::Args, color: bool, count: &mut usize) {
    let invert = a.has('v');
    for (i, line) in io::lines(fd).enumerate() {
        let m = re.find(&line);
        if m.is_some() == invert {
            continue;
        }
        *count += 1;
        if a.has('c') || a.has('q') || a.has('l') {
            continue;
        }
        let mut out = String::new();
        if let Some(n) = name {
            out.push_str(&if color { larp::format!("\x1b[35m{n}\x1b[0m:") } else { larp::format!("{n}:") });
        }
        if a.has('n') {
            out.push_str(&if color { larp::format!("\x1b[32m{}\x1b[0m:", i + 1) } else { larp::format!("{}:", i + 1) });
        }
        match m {
            Some((s, e)) if color && !invert && e > s => {
                let chars: alloc::vec::Vec<char> = line.chars().collect();
                out.extend(chars[..s].iter());
                out.push_str("\x1b[1;31m");
                out.extend(chars[s..e].iter());
                out.push_str("\x1b[0m");
                out.extend(chars[e..].iter());
            }
            _ => out.push_str(&line),
        }
        println!("{out}");
    }
}

fn walk(re: &Regex, path: &str, a: &cli::Args, color: bool, total: &mut usize) {
    if fs::is_dir(path) {
        if let Ok(entries) = fs::read_dir(path) {
            for e in entries {
                walk(re, &fs::join(path, &e.name), a, color, total);
            }
        }
        return;
    }
    let Ok(f) = fs::File::open(path) else { return };
    let mut count = 0;
    search(re, f.fd(), Some(path), a, color, &mut count);
    if a.has('l') && count > 0 {
        println!("{path}");
    }
    *total += count;
}

fn main() -> i32 {
    let a = cli::parse("e");
    let mut free = a.free.clone();
    let pattern = match a.value('e') {
        Some(p) => p,
        None if !free.is_empty() => free.remove(0),
        None => {
            cli::usage(dil!("[-i] [-v] [-n] [-c] [-l] [-r] [-q] desen [dosya...]", "[-i] [-v] [-n] [-c] [-l] [-r] [-q] pattern [file...]"));
            dil!(println!("  Desen: . * + ? ^ $ [a-z] [^0-9] \\d \\w \\s a|b" => "  Pattern: . * + ? ^ $ [a-z] [^0-9] \\d \\w \\s a|b"));
            return 2;
        }
    };
    let re = match Regex::new(pattern, a.has('i')) {
        Ok(r) => r,
        Err(e) => {
            cli::error(dil!(larp::format!("geçersiz desen: {e}" => "invalid pattern: {e}")));
            return 2;
        }
    };
    let color = tty::is_tty(1);
    let mut total = 0;
    if free.is_empty() {
        search(&re, io::STDIN, None, &a, color, &mut total);
    } else {
        let many = free.len() > 1 || a.has('r');
        for p in &free {
            if a.has('r') {
                walk(&re, p, &a, color, &mut total);
                continue;
            }
            match fs::File::open(p) {
                Ok(f) => {
                    let mut count = 0;
                    search(&re, f.fd(), if many { Some(p) } else { None }, &a, color, &mut count);
                    if a.has('c') {
                        if many {
                            println!("{p}:{count}");
                        } else {
                            println!("{count}");
                        }
                    }
                    if a.has('l') && count > 0 {
                        println!("{p}");
                    }
                    total += count;
                }
                Err(e) => cli::error(larp::format_args!("{p}: {e}")),
            }
        }
    }
    if a.has('c') && free.is_empty() {
        println!("{total}");
    }
    if total > 0 { 0 } else { 1 }
}
