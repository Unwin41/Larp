//! /bin/dmesg — çekirdek günlüğü.

#![no_std]
#![no_main]

use larp::{cli, fs, print};

larp::main!(main);

fn main() -> i32 {
    match fs::read_to_string("/proc/kmsg") {
        Ok(s) => {
            print!("{s}");
            0
        }
        Err(e) => cli::fail(e),
    }
}
