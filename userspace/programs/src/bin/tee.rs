//! /bin/tee — girişi hem çıkışa hem dosyalara yazar.

#![no_std]
#![no_main]

use larp::abi::open;
use larp::fs::File;
use larp::{cli, io, sys};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    let flags = open::WRITE | open::CREATE | if a.has('a') { open::APPEND } else { open::TRUNCATE };
    let mut files = larp::Vec::new();
    for p in &a.free {
        match File::open_with(p, flags) {
            Ok(f) => files.push(f),
            Err(e) => cli::error(larp::format_args!("{p}: {e}")),
        }
    }
    let mut buf = [0u8; 4096];
    loop {
        let n = match sys::read(io::STDIN, &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let _ = io::write_all(io::STDOUT, &buf[..n]);
        for f in &files {
            let _ = f.write_all(&buf[..n]);
        }
    }
    0
}
