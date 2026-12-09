//! /bin/uname — sistem adı ve sürümü.

#![no_std]
#![no_main]

use larp::system::{self, cstr};
use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    let si = system::info().unwrap_or_default();
    let host = fs::read_to_string("/etc/hostname").map(|s| larp::String::from(s.trim())).unwrap_or_else(|_| "larp".into());
    if a.has('a') {
        println!("Larp {host} {} x86_64 {}", cstr(&si.kernel_version), cstr(&si.cpu_brand));
    } else if a.has('r') {
        println!("{}", cstr(&si.kernel_version));
    } else if a.has('n') {
        println!("{host}");
    } else if a.has('m') {
        println!("x86_64");
    } else {
        println!("Larp");
    }
    0
}
