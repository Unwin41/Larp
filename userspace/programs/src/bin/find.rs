//! /bin/find — dizin ağacında dosya arar.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;

use larp::abi::FileType;
use larp::{cli, env, fs, println};

larp::main!(main);

struct Filter {
    name: Option<Vec<char>>,
    iname: bool,
    kind: Option<FileType>,
    max_depth: usize,
}

fn glob(p: &[char], s: &[char]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some('*'), _) => glob(&p[1..], s) || (!s.is_empty() && glob(p, &s[1..])),
        (Some('?'), Some(_)) => glob(&p[1..], &s[1..]),
        (Some(a), Some(b)) if a == b => glob(&p[1..], &s[1..]),
        _ => false,
    }
}

fn visit(path: &str, name: &str, kind: FileType, depth: usize, f: &Filter) {
    let name_ok = f.name.as_ref().is_none_or(|p| {
        let n: Vec<char> = if f.iname { name.to_lowercase().chars().collect() } else { name.chars().collect() };
        glob(p, &n)
    });
    if name_ok && f.kind.is_none_or(|k| k == kind) {
        println!("{path}");
    }
    if kind == FileType::Directory && depth < f.max_depth {
        if let Ok(entries) = fs::read_dir(path) {
            for e in entries {
                let child = if path.ends_with('/') { larp::format!("{path}{}", e.name) } else { larp::format!("{path}/{}", e.name) };
                visit(&child, &e.name, e.kind, depth + 1, f);
            }
        }
    }
}

fn main() -> i32 {
    let args = &env::args()[1..];
    let mut roots: Vec<&str> = Vec::new();
    let mut f = Filter { name: None, iname: false, kind: None, max_depth: usize::MAX };
    let mut i = 0;
    while i < args.len() {
        let next = args.get(i + 1).copied();
        match args[i] {
            "-name" | "-iname" => {
                let Some(p) = next else { cli::fail("-name bir desen ister") };
                f.iname = args[i] == "-iname";
                f.name = Some(if f.iname { p.to_lowercase().chars().collect() } else { p.chars().collect() });
                i += 2;
            }
            "-type" => {
                f.kind = match next {
                    Some("f") => Some(FileType::File),
                    Some("d") => Some(FileType::Directory),
                    Some("l") => Some(FileType::Symlink),
                    _ => cli::fail("-type f|d"),
                };
                i += 2;
            }
            "-maxdepth" => {
                f.max_depth = next.and_then(|n| n.parse().ok()).unwrap_or_else(|| cli::fail("-maxdepth sayı ister"));
                i += 2;
            }
            "-h" | "--help" => {
                cli::usage("[yol...] [-name desen] [-iname desen] [-type f|d] [-maxdepth n]");
                return 0;
            }
            p => {
                roots.push(p);
                i += 1;
            }
        }
    }
    if roots.is_empty() {
        roots.push(".");
    }
    let mut status = 0;
    for r in roots {
        match fs::symlink_metadata(r) {
            Ok(st) => visit(r, fs::file_name(r), FileType::from_u8(st.kind).unwrap_or(FileType::File), 0, &f),
            Err(e) => {
                cli::error(larp::format_args!("{r}: {e}"));
                status = 1;
            }
        }
    }
    status
}
