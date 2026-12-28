//! /bin/basename — yolun son bileşeni.

#![no_std]
#![no_main]

use larp::dil;
use larp::{env, fs, println};

larp::main!(main);

fn main() -> i32 {
    let args = env::args();
    let Some(p) = args.get(1) else {
        larp::cli::usage(dil!("yol [sonek]", "path [suffix]"));
        return 1;
    };
    let mut name = fs::file_name(p);
    if let Some(suffix) = args.get(2) {
        if name != *suffix {
            name = name.strip_suffix(suffix).unwrap_or(name);
        }
    }
    println!("{}", if name.is_empty() { "/" } else { name });
    0
}
