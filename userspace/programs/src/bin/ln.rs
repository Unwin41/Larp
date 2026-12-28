//! /bin/ln — bağ oluşturur: `ln -s hedef bağ` (sembolik) ya da `ln dosya bağ` (sabit).

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use larp::{cli, fs};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() || a.free.len() > 2 || a.help_requested() {
        cli::usage(dil!("[-s (sembolik)] [-f (varsa üzerine yaz)] hedef [bağ]", "[-s (symbolic)] [-f (overwrite)] target [link]"));
        return 1;
    }
    let target = a.free[0];
    // Bağ adı verilmezse geçerli dizinde hedefin adıyla; dizin verilirse içine.
    let mut link = alloc::string::String::from(a.free.get(1).copied().unwrap_or_else(|| fs::file_name(target)));
    if fs::is_dir(&link) && !fs::is_symlink(&link) {
        link = fs::join(&link, fs::file_name(target));
    }
    if a.has('f') && fs::symlink_metadata(&link).is_ok() {
        if let Err(e) = fs::remove(&link) {
            cli::error(larp::format_args!("{link}: {e}"));
            return 1;
        }
    }
    let r = if a.has('s') { fs::symlink(target, &link) } else { fs::hard_link(target, &link) };
    match r {
        Ok(()) => 0,
        Err(e) => {
            cli::error(larp::format_args!("{link}: {e}"));
            1
        }
    }
}
