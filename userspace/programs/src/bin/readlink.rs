//! /bin/readlink — sembolik bağın hedefini yazar; `-f` ile tam kanonik yol.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() || a.help_requested() {
        cli::usage(dil!("[-f (bütün bağları çöz)] yol...", "[-f (resolve all links)] path..."));
        return 1;
    }
    let mut status = 0;
    for p in &a.free {
        let r = if a.has('f') { fs::canonicalize(p) } else { fs::read_link(p) };
        match r {
            Ok(t) => println!("{t}"),
            Err(e) => {
                if !a.has('f') {
                    cli::error(larp::format_args!("{p}: {e}"));
                }
                status = 1;
            }
        }
    }
    status
}
