//! /bin/kill — süreç sonlandırır.

#![no_std]
#![no_main]

use larp::{cli, process};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() {
        cli::usage("pid...   (ya da süreç adı)");
        return 1;
    }
    let mut status = 0;
    for p in &a.free {
        let pids: alloc::vec::Vec<u64> = match p.parse::<u64>() {
            Ok(n) => alloc::vec![n],
            Err(_) => process::list()
                .unwrap_or_default()
                .iter()
                .filter(|i| process::proc_name(i) == *p)
                .map(|i| i.pid as u64)
                .collect(),
        };
        if pids.is_empty() {
            cli::error(larp::format_args!("{p}: süreç bulunamadı"));
            status = 1;
        }
        for pid in pids {
            if pid == 1 {
                cli::error("init (pid 1) sonlandırılamaz");
                status = 1;
                continue;
            }
            if let Err(e) = process::kill(pid) {
                cli::error(larp::format_args!("{pid}: {e}"));
                status = 1;
            }
        }
    }
    status
}

extern crate alloc;
