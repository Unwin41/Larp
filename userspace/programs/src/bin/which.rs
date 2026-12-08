//! /bin/which — komutun yolunu bulur.

#![no_std]
#![no_main]

use larp::{env, fs, println};

larp::main!(main);

fn main() -> i32 {
    let mut status = 0;
    for name in &env::args()[1..] {
        let p = if name.contains('/') { larp::String::from(*name) } else { fs::join("/bin", name) };
        if fs::exists(&p) && !fs::is_dir(&p) {
            println!("{p}");
        } else {
            status = 1;
        }
    }
    status
}
