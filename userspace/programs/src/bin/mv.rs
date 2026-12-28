//! /bin/mv — dosya taşır ya da yeniden adlandırır.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;

use larp::{cli, fs};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.len() < 2 || a.help_requested() {
        cli::usage(dil!("kaynak... hedef", "source... destination"));
        return 1;
    }
    let (srcs, dst) = a.free.split_at(a.free.len() - 1);
    let dst = dst[0];
    let dst_is_dir = fs::is_dir(dst);
    if srcs.len() > 1 && !dst_is_dir {
        cli::error(dil!(larp::format!("{dst}: dizin değil" => "{dst}: not a directory")));
        return 1;
    }
    let mut status = 0;
    for s in srcs {
        let target: String = if dst_is_dir { fs::join(dst, fs::file_name(s)) } else { String::from(dst) };
        if let Err(e) = fs::rename(s, &target) {
            // Farklı dosya sistemleri arasında: kopyala + sil
            if e.0 == larp::abi::errno::EXDEV {
                let r = larp::process::Command::new("/bin/cp").args(["-r", s, &target]).status();
                if r == Ok(0) && larp::process::Command::new("/bin/rm").args(["-r", s]).status() == Ok(0) {
                    continue;
                }
            }
            cli::error(larp::format_args!("{s}: {e}"));
            status = 1;
        }
    }
    status
}
