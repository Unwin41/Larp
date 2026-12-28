//! /bin/rmdir — boş dizinleri siler.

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
        if !fs::is_dir(d) {
            cli::error(dil!(larp::format!("{d}: dizin değil" => "{d}: not a directory")));
            status = 1;
        } else if let Err(e) = fs::remove(d) {
            cli::error(larp::format_args!("{d}: {e}"));
            status = 1;
        }
    }
    status
}
