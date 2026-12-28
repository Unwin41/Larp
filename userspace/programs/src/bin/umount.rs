//! /bin/umount — dosya sistemini ayırır.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() {
        cli::usage(dil!("dizin...", "directory..."));
        return 1;
    }
    let mut status = 0;
    for d in &a.free {
        if let Err(e) = fs::unmount(d) {
            cli::error(larp::format_args!("{d}: {e}"));
            status = 1;
        }
    }
    status
}
