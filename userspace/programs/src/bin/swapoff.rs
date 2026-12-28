//! /bin/swapoff — takas alanını kapatır; içindeki sayfalar belleğe döner.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() || a.help_requested() {
        cli::usage(dil!("aygıt|dosya ...   ör: swapoff vdb2", "device|file ...   e.g. swapoff vdb2"));
        return 1;
    }
    let mut rc = 0;
    for t in &a.free {
        let path = if t.contains('/') { larp::String::from(*t) } else { larp::format!("/dev/{t}") };
        match fs::swapoff(&path) {
            Ok(()) => dil!(println!("{path}: takas kapatıldı" => "{path}: swap disabled")),
            Err(e) => {
                cli::error(larp::format_args!("{path}: {e}"));
                rc = 1;
            }
        }
    }
    rc
}
