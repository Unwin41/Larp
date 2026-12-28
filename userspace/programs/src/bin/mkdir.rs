//! /bin/mkdir — dizin oluşturur.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() || a.help_requested() {
        cli::usage(dil!("[-p (ara dizinler)] dizin...", "[-p (parents)] directory..."));
        return if a.free.is_empty() { 1 } else { 0 };
    }
    let mut status = 0;
    for d in &a.free {
        let r = if a.has('p') { fs::create_dir_all(d) } else { fs::create_dir(d) };
        if let Err(e) = r {
            cli::error(larp::format_args!("{d}: {e}"));
            status = 1;
        }
    }
    status
}
