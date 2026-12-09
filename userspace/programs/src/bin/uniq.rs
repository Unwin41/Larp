//! /bin/uniq — ardışık tekrarlanan satırları birleştirir.

#![no_std]
#![no_main]

use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    let data = match cli::read_input(a.free.first().copied()) {
        Ok(d) => d,
        Err(e) => cli::fail(e),
    };
    let text = cli::lossy(&data);
    let mut prev: Option<&str> = None;
    let mut count = 0;
    let emit = |l: &str, n: usize| {
        if (a.has('d') && n < 2) || (a.has('u') && n > 1) {
            return;
        }
        if a.has('c') {
            println!("{n:>7} {l}");
        } else {
            println!("{l}");
        }
    };
    for l in text.lines() {
        if prev == Some(l) {
            count += 1;
            continue;
        }
        if let Some(p) = prev {
            emit(p, count);
        }
        prev = Some(l);
        count = 1;
    }
    if let Some(p) = prev {
        emit(p, count);
    }
    0
}
