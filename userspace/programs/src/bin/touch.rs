//! /bin/touch — yoksa boş dosya oluşturur, varsa zamanını günceller.

#![no_std]
#![no_main]

use larp::dil;
use larp::abi::open;
use larp::{cli, fs};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() {
        cli::usage(dil!("dosya...", "file..."));
        return 1;
    }
    let mut status = 0;
    for p in &a.free {
        // Var olan dosyanın zamanı güncellenir; yoksa oluşturulur.
        let r = if fs::exists(p) {
            fs::set_times(p, None, None)
        } else {
            fs::File::open_with(p, open::WRITE | open::CREATE).map(|_| ())
        };
        if let Err(e) = r {
            cli::error(larp::format_args!("{p}: {e}"));
            status = 1;
        }
    }
    status
}
