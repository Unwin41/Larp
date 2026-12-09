//! /bin/ps — süreçleri listeler.

#![no_std]
#![no_main]

use larp::process;
use larp::system::Bytes;
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        cli::usage("[-t (çekirdek iş parçacıkları da)]");
        return 0;
    }
    if a.has('t') {
        match larp::fs::read_to_string("/proc/tasks") {
            Ok(s) => larp::print!("{s}"),
            Err(e) => cli::fail(e),
        }
        return 0;
    }
    let list = match process::list() {
        Ok(l) => l,
        Err(e) => cli::fail(e),
    };
    println!("\x1b[1m{:>5} {:>5} {:<10} {:>4} {:>10} {:>9}  AD\x1b[0m", "PID", "PPID", "DURUM", "İŞP", "BELLEK", "CPU(ms)");
    for p in &list {
        println!(
            "{:>5} {:>5} {:<10} {:>4} {:>10} {:>9}  {}",
            p.pid,
            p.ppid,
            process::state_name(p.state),
            p.threads,
            larp::format!("{}", Bytes(p.memory)),
            p.cpu_ticks,
            process::proc_name(p)
        );
    }
    0
}
