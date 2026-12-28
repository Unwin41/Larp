//! /bin/swapon — takas alanını açar ya da (argümansız) açık alanları listeler.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs, print, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        cli::usage(dil!("[aygıt|dosya ...]   ör: swapon vdb2, swapon /takas", "[device|file ...]   e.g. swapon vdb2, swapon /takas"));
        return 1;
    }
    if a.free.is_empty() {
        print!("{}", fs::read_to_string("/proc/takas").unwrap_or_default());
        return 0;
    }
    let mut rc = 0;
    for t in &a.free {
        let path = if t.contains('/') { larp::String::from(*t) } else { larp::format!("/dev/{t}") };
        match fs::swapon(&path) {
            Ok(()) => dil!(println!("{path}: takas açıldı" => "{path}: swap enabled")),
            Err(e) => {
                cli::error(larp::format_args!("{path}: {e}"));
                rc = 1;
            }
        }
    }
    rc
}
