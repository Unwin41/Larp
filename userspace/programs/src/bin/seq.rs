//! /bin/seq — sayı dizisi.

#![no_std]
#![no_main]

use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("s");
    let nums: larp::Vec<i64> = a.free.iter().map(|s| s.parse().unwrap_or_else(|_| cli::fail(larp::format_args!("geçersiz sayı: {s}")))).collect();
    let (first, step, last) = match nums.as_slice() {
        [l] => (1, 1, *l),
        [f, l] => (*f, 1, *l),
        [f, s, l] => (*f, *s, *l),
        _ => {
            cli::usage("[ilk [artış]] son");
            return 1;
        }
    };
    if step == 0 {
        cli::fail("artış 0 olamaz");
    }
    let sep = a.value('s').unwrap_or("\n");
    let mut i = first;
    let mut out = larp::String::new();
    while (step > 0 && i <= last) || (step < 0 && i >= last) {
        if !out.is_empty() {
            out.push_str(sep);
        }
        out.push_str(&larp::format!("{i}"));
        if out.len() > 4096 {
            larp::print!("{out}");
            out.clear();
            out.push_str(""); // ayırıcı bir sonraki sayıda eklenir
            i += step;
            if (step > 0 && i <= last) || (step < 0 && i >= last) {
                larp::print!("{sep}");
            }
            continue;
        }
        i += step;
    }
    println!("{out}");
    0
}
