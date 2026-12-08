//! /bin/clear — ekranı temizler.

#![no_std]
#![no_main]

larp::main!(main);

fn main() -> i32 {
    larp::print!("\x1b[2J\x1b[H");
    0
}
