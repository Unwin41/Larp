//! /bin/yes — durdurulana dek aynı satırı yazar.

#![no_std]
#![no_main]

use larp::{env, io};

larp::main!(main);

fn main() -> i32 {
    let args = &env::args()[1..];
    let mut line = if args.is_empty() { larp::String::from("y") } else { args.join(" ") };
    line.push('\n');
    let mut block = larp::String::new();
    while block.len() < 4096 {
        block.push_str(&line);
    }
    while io::write_all(io::STDOUT, block.as_bytes()).is_ok() {}
    0
}
