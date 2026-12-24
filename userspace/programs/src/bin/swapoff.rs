//! /bin/swapoff — takas alanını kapatır; içindeki sayfalar belleğe döner.

#![no_std]
#![no_main]

use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() || a.help_requested() {
        cli::usage("aygıt|dosya ...   ör: swapoff vdb2");
        return 1;
    }
    let mut rc = 0;
    for t in &a.free {
        let path = if t.contains('/') { larp::String::from(*t) } else { larp::format!("/dev/{t}") };
        match fs::swapoff(&path) {
            Ok(()) => println!("{path}: takas kapatıldı"),
            Err(e) => {
                cli::error(larp::format_args!("{path}: {e}"));
                rc = 1;
            }
        }
    }
    rc
}
