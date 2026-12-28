//! /bin/ps — süreçleri listeler.

#![no_std]
#![no_main]

use larp::dil;
use larp::process;
use larp::system::Bytes;
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        cli::usage(dil!("[-t (çekirdek iş parçacıkları da)]", "[-t (kernel threads too)]"));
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
    let users = larp::users::users();
    let uname = |u: u32| users.iter().find(|x| x.uid == u).map(|x| x.name.clone()).unwrap_or_else(|| larp::format!("{u}"));
    dil!(println!("\x1b[1m{:>5} {:>5} {:>5} {:<8} {:<10} {:>4} {:>10} {:>9}  AD\x1b[0m" => "\x1b[1m{:>5} {:>5} {:>5} {:<8} {:<10} {:>4} {:>10} {:>9}  NAME\x1b[0m", "PID", "PPID", dil!("GRUP", "PGRP"), dil!("KULLANICI", "USER"), dil!("DURUM", "STATE"), dil!("İŞP", "THR"), dil!("BELLEK", "MEMORY"), "CPU(ms)"));
    for p in &list {
        println!(
            "{:>5} {:>5} {:>5} {:<8} {:<10} {:>4} {:>10} {:>9}  {}",
            p.pid,
            p.ppid,
            p.pgid,
            uname(p.uid),
            process::state_name(p.state),
            p.threads,
            larp::format!("{}", Bytes(p.memory)),
            p.cpu_ticks,
            process::proc_name(p)
        );
    }
    0
}
