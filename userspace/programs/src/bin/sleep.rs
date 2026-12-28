//! /bin/sleep — belirtilen saniye kadar bekler (ondalık olabilir).

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, time};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    let Some(arg) = a.free.first() else {
        cli::usage(dil!("saniye   (ör: 1.5)", "seconds   (e.g. 1.5)"));
        return 1;
    };
    let (int, frac) = arg.split_once('.').unwrap_or((arg, ""));
    let secs: u64 = int.parse().unwrap_or_else(|_| cli::fail(dil!(larp::format!("geçersiz süre: {arg}" => "invalid duration: {arg}"))));
    let mut ms = secs * 1000;
    for (i, c) in frac.chars().take(3).enumerate() {
        ms += c.to_digit(10).unwrap_or(0) as u64 * [100, 10, 1][i];
    }
    time::sleep_ms(ms);
    0
}
