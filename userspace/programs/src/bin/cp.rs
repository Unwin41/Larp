//! /bin/cp — dosya kopyalar.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;

use larp::abi::open;
use larp::fs::{self, File};
use larp::{cli, println};

larp::main!(main);

fn copy_file(src: &str, dst: &str) -> larp::Result<u64> {
    let i = File::open(src)?;
    let o = File::open_with(dst, open::WRITE | open::CREATE | open::TRUNCATE)?;
    let mut buf = alloc::vec![0u8; 64 * 1024];
    let mut total = 0;
    loop {
        let n = i.read(&mut buf)?;
        if n == 0 {
            break;
        }
        o.write_all(&buf[..n])?;
        total += n as u64;
    }
    Ok(total)
}

fn copy(src: &str, dst: &str, recursive: bool, verbose: bool) -> larp::Result<()> {
    // -r ile bağlar bağ olarak kopyalanır (izlenmez).
    if recursive && fs::is_symlink(src) {
        fs::symlink(&fs::read_link(src)?, dst)?;
        if verbose {
            dil!(println!("{src} → {dst} (bağ)" => "{src} → {dst} (link)"));
        }
        return Ok(());
    }
    if fs::is_dir(src) {
        if !recursive {
            return Err(larp::Error(larp::abi::errno::EISDIR));
        }
        if !fs::exists(dst) {
            fs::create_dir(dst)?;
        }
        for e in fs::read_dir(src)? {
            copy(&fs::join(src, &e.name), &fs::join(dst, &e.name), true, verbose)?;
        }
        return Ok(());
    }
    copy_file(src, dst)?;
    if verbose {
        println!("{src} → {dst}");
    }
    Ok(())
}

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.len() < 2 || a.help_requested() {
        cli::usage(dil!("[-r] [-v] kaynak... hedef", "[-r] [-v] source... destination"));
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
        if let Err(e) = copy(s, &target, a.has('r') || a.has('R'), a.has('v')) {
            cli::error(larp::format_args!("{s}: {e}"));
            status = 1;
        }
    }
    status
}
