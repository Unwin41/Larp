//! /bin/tree — dizin ağacını çizer.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs, println};

larp::main!(main);

fn walk(path: &str, prefix: &str, all: bool, depth: usize, max: usize, counts: &mut (usize, usize)) {
    let Ok(entries) = fs::read_dir(path) else { return };
    let entries: larp::Vec<_> = entries.into_iter().filter(|e| all || !e.name.starts_with('.')).collect();
    for (i, e) in entries.iter().enumerate() {
        let last = i + 1 == entries.len();
        let branch = if last { "└── " } else { "├── " };
        if e.is_dir() {
            counts.0 += 1;
            println!("{prefix}{branch}\x1b[1;34m{}\x1b[0m", e.name);
            if depth + 1 < max {
                let next = larp::format!("{prefix}{}", if last { "    " } else { "│   " });
                walk(&fs::join(path, &e.name), &next, all, depth + 1, max, counts);
            }
        } else {
            counts.1 += 1;
            println!("{prefix}{branch}{}", e.name);
        }
    }
}

fn main() -> i32 {
    let a = cli::parse("L");
    let root = a.free.first().copied().unwrap_or(".");
    let max = a.num('L', i64::MAX) as usize;
    println!("\x1b[1;34m{root}\x1b[0m");
    let mut counts = (0, 0);
    walk(root, "", a.has('a'), 0, max, &mut counts);
    dil!(println!("\n{} dizin, {} dosya" => "\n{} directories, {} files", counts.0, counts.1));
    0
}
