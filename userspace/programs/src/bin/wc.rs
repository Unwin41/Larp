//! /bin/wc — satır, sözcük ve bayt sayısı.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    let (show_l, show_w, show_c) = if a.has('l') || a.has('w') || a.has('c') || a.has('m') {
        (a.has('l'), a.has('w'), a.has('c') || a.has('m'))
    } else {
        (true, true, true)
    };
    let inputs: larp::Vec<&str> = if a.free.is_empty() { larp::vec!["-"] } else { a.free.clone() };
    let mut total = (0usize, 0usize, 0usize);
    let mut status = 0;
    let print_row = |l: usize, w: usize, c: usize, name: &str| {
        let mut s = larp::String::new();
        if show_l {
            s.push_str(&larp::format!("{l:>8}"));
        }
        if show_w {
            s.push_str(&larp::format!("{w:>8}"));
        }
        if show_c {
            s.push_str(&larp::format!("{c:>9}"));
        }
        println!("{s} {name}");
    };
    for p in &inputs {
        let data = match cli::read_input(Some(p)) {
            Ok(d) => d,
            Err(e) => {
                cli::error(larp::format_args!("{p}: {e}"));
                status = 1;
                continue;
            }
        };
        let lines = data.iter().filter(|&&b| b == b'\n').count();
        let words = cli::lossy(&data).split_whitespace().count();
        let bytes = if a.has('m') { cli::lossy(&data).chars().count() } else { data.len() };
        total.0 += lines;
        total.1 += words;
        total.2 += bytes;
        print_row(lines, words, bytes, if *p == "-" { "" } else { p });
    }
    if inputs.len() > 1 {
        print_row(total.0, total.1, total.2, dil!("toplam", "total"));
    }
    status
}
