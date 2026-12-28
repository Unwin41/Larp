//! /bin/dirname — yolun dizin kısmı.

#![no_std]
#![no_main]

use larp::dil;
use larp::{env, println};

larp::main!(main);

fn main() -> i32 {
    let Some(p) = env::args().get(1) else {
        larp::cli::usage(dil!("yol", "path"));
        return 1;
    };
    let t = p.trim_end_matches('/');
    let d = match t.rfind('/') {
        Some(0) => "/",
        Some(i) => &t[..i],
        None => ".",
    };
    println!("{}", if t.is_empty() { "/" } else { d });
    0
}
