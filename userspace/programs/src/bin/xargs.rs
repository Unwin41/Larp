//! /bin/xargs — standart girişten okunan argümanlarla komut çalıştırır.
//!
//! `find . -name '*.txt' | xargs wc -l`, `-n N` (her çağrıda en çok N
//! argüman), `-I {}` (her satır için, {} yerine koyarak), `-0` (NUL ayraçlı),
//! `-d AYRAÇ`, `-t` (komutu yaz), `-r` (girdi boşsa çalıştırma), `-P N` (paralel).

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::process::Command;
use larp::{cli, env, eprintln, fs, io};

larp::main!(main);

/// Tırnak ve `\` kaçışlarını gözeterek boşluklardan böler.
fn split_args(text: &str) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut any = false;
    let mut it = text.chars();
    while let Some(c) = it.next() {
        match c {
            '\'' | '"' => {
                any = true;
                loop {
                    match it.next() {
                        None => return Err(dil!("kapanmamış tırnak", "unclosed quote")),
                        Some(q) if q == c => break,
                        Some(o) => cur.push(o),
                    }
                }
            }
            '\\' => {
                if let Some(n) = it.next() {
                    cur.push(n);
                    any = true;
                }
            }
            c if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(core::mem::take(&mut cur));
                    any = false;
                }
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

fn resolve(name: &str) -> Option<String> {
    if name.contains('/') {
        return fs::exists(name).then(|| String::from(name));
    }
    let path = env::var("PATH").unwrap_or_else(|| String::from("/bin"));
    path.split(':').filter(|d| !d.is_empty()).map(|d| fs::join(d, name)).find(|p| fs::exists(p) && !fs::is_dir(p))
}

fn main() -> i32 {
    // Komuttan önceki seçenekler: ilk seçenek olmayan argüman komuttur.
    let all = env::args();
    let mut i = 1;
    let mut max_args: Option<usize> = None;
    let mut replace: Option<&str> = None;
    let mut delim: Option<char> = None;
    let mut trace = false;
    let mut no_empty = false;
    let mut parallel = 1usize;
    while i < all.len() && all[i].starts_with('-') && all[i] != "-" {
        let o = all[i];
        i += 1;
        let mut val = |name: &str| -> &str {
            if i < all.len() {
                i += 1;
                all[i - 1]
            } else {
                cli::fail(dil!(larp::format!("{name} bir değer ister" => "{name} requires a value")))
            }
        };
        match o {
            "--" => break,
            "-n" => max_args = Some(val("-n").parse().unwrap_or_else(|_| cli::fail(dil!("-n: sayı bekleniyordu", "-n: number expected")))),
            "-I" => replace = Some(val("-I")),
            "-0" => delim = Some('\0'),
            "-d" => delim = Some(unescape(val("-d"))),
            "-t" => trace = true,
            "-r" => no_empty = true,
            "-P" => parallel = val("-P").parse::<usize>().unwrap_or(1).max(1),
            "-h" | "--help" => {
                cli::usage(dil!("[-n N] [-I YER] [-0] [-d AYRAÇ] [-t] [-r] [-P N] [komut [argüman...]]", "[-n N] [-I PLACEHOLDER] [-0] [-d DELIMITER] [-t] [-r] [-P N] [command [argument...]]"));
                return 0;
            }
            _ => cli::fail(dil!(larp::format!("{o}: bilinmeyen seçenek" => "{o}: unknown option"))),
        }
    }
    let cmd: Vec<&str> = if i < all.len() { all[i..].to_vec() } else { alloc::vec!["echo"] };
    let input = io::read_to_end(io::STDIN).unwrap_or_else(|e| cli::fail(e));
    let text = String::from_utf8_lossy(&input);
    let items: Vec<String> = if replace.is_some() && delim.is_none() {
        // -I: her satır bir argüman (baştaki boşluklar atılır)
        text.lines().map(|l| String::from(l.trim_start())).filter(|l| !l.is_empty()).collect()
    } else if let Some(d) = delim {
        let mut v: Vec<String> = text.split(d).map(String::from).collect();
        if v.last().is_some_and(|s| s.is_empty() || (d != '\n' && s == "\n")) {
            v.pop();
        }
        v
    } else {
        split_args(&text).unwrap_or_else(|e| cli::fail(e))
    };
    if items.is_empty() && no_empty {
        return 0;
    }
    let Some(path) = resolve(cmd[0]) else {
        dil!(eprintln!("xargs: {}: komut bulunamadı" => "xargs: {}: command not found", cmd[0]));
        return 127;
    };
    // Çağrı listesi
    let mut calls: Vec<Vec<String>> = Vec::new();
    if let Some(r) = replace {
        for it in &items {
            calls.push(cmd[1..].iter().map(|a| a.replace(r, it)).collect());
        }
    } else {
        let per = max_args.unwrap_or(usize::MAX).max(1);
        if items.is_empty() {
            calls.push(cmd[1..].iter().map(|s| String::from(*s)).collect());
        }
        for chunk in items.chunks(per.min(items.len().max(1))) {
            let mut v: Vec<String> = cmd[1..].iter().map(|s| String::from(*s)).collect();
            v.extend(chunk.iter().cloned());
            calls.push(v);
        }
    }
    let mut status = 0;
    let mut running: Vec<larp::process::Child> = Vec::new();
    let reap = |running: &mut Vec<larp::process::Child>, status: &mut i32| {
        if running.is_empty() {
            return;
        }
        let c = running.remove(0);
        match c.wait() {
            Ok(0) => {}
            Ok(255) => *status = 124,
            Ok(_) => *status = 123,
            Err(_) => *status = 125,
        }
    };
    for args in calls {
        if trace {
            eprintln!("{} {}", cmd[0], args.join(" "));
        }
        io::flush();
        let mut c = Command::new(&path);
        c.args(args.iter().map(String::as_str));
        c.inherit_stdio();
        match c.spawn() {
            Ok(child) => running.push(child),
            Err(e) => {
                eprintln!("xargs: {}: {e}", cmd[0]);
                return 126;
            }
        }
        if running.len() >= parallel {
            reap(&mut running, &mut status);
        }
    }
    while !running.is_empty() {
        reap(&mut running, &mut status);
    }
    status
}

fn unescape(s: &str) -> char {
    match s {
        "\\n" => '\n',
        "\\t" => '\t',
        "\\0" => '\0',
        _ => s.chars().next().unwrap_or('\n'),
    }
}
