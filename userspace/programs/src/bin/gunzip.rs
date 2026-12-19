//! /bin/gunzip — gzip -d ile aynı.

#![no_std]
#![no_main]

use larp::process::Command;
use larp::{cli, env};

larp::main!(main);

fn main() -> i32 {
    let args = env::args();
    let mut c = Command::new("/bin/gzip");
    c.arg("-d").args(args[1..].iter().copied());
    cli::fail(c.exec())
}
