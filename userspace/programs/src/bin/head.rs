//! /bin/head — ilk satırlar.

#![no_std]
#![no_main]

use larp::{cli, fs, io, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("n");
    let n = a.num('n', 10).max(0) as usize;
    let inputs: larp::Vec<&str> = if a.free.is_empty() { larp::vec!["-"] } else { a.free.clone() };
    let mut status = 0;
    for (i, p) in inputs.iter().enumerate() {
        let fd = if *p == "-" {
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
        if inputs.len() > 1 {
            println!("{}==> {p} <==", if i > 0 { "\n" } else { "" });
        }
        for l in io::lines(fd).take(n) {
            println!("{l}");
        }
        if fd != io::STDIN {
            let _ = larp::sys::close(fd);
        }
    }
    status
}
