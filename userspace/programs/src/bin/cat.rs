//! /bin/cat — dosyaları birleştirip yazar.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs, io, print};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        cli::usage(dil!("[-n (satır numarası)] [dosya...]   (dosya yoksa ya da '-': standart giriş)", "[-n (line numbers)] [file...]   (no file or '-': standard input)"));
        return 0;
    }
    let number = a.has('n');
    let inputs: alloc::vec::Vec<&str> = if a.free.is_empty() { alloc::vec!["-"] } else { a.free.clone() };
    let mut status = 0;
    let mut line_no = 1;
    for p in inputs {
        if number {
            let lines = if p == "-" {
                io::lines(io::STDIN)
            } else {
                match fs::File::open(p) {
                    Ok(f) => io::lines(f.into_fd()),
                    Err(e) => {
                        cli::error(larp::format_args!("{p}: {e}"));
                        status = 1;
                        continue;
                    }
                }
            };
            for l in lines {
                print!("{line_no:6}  {l}\n");
                line_no += 1;
            }
            continue;
        }
        let fd = if p == "-" {
            io::STDIN
        } else {
            match fs::File::open(p) {
                Ok(f) => f.into_fd(),
                Err(e) => {
                    cli::error(larp::format_args!("{p}: {e}"));
                    status = 1;
                    continue;
                }
            }
        };
        let mut buf = [0u8; 8192];
        loop {
            match larp::sys::read(fd, &mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if io::write_bytes(io::STDOUT, &buf[..n]).is_err() {
                        return 1;
                    }
                }
                Err(e) => {
                    cli::error(larp::format_args!("{p}: {e}"));
                    status = 1;
                    break;
                }
            }
        }
        if fd != io::STDIN {
            let _ = larp::sys::close(fd);
        }
    }
    io::flush();
    status
}

extern crate alloc;
