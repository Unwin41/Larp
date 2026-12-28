//! /bin/time — bir komutun ne kadar sürdüğünü ölçer.
//!
//!   time KOMUT [ARG...]
//! Gerçek (duvar saati) süreyi ve komutun kullandığı işlemci süresini yazar.

#![no_std]
#![no_main]

use larp::dil;
use larp::process::{self, Command};
use larp::{cli, eprintln, time};

larp::main!(main);

fn main() -> i32 {
    let args = larp::env::args();
    if args.len() < 2 || args[1] == "-h" || args[1] == "--help" {
        cli::usage(dil!("time KOMUT [ARG...]", "time COMMAND [ARG...]"));
        return 2;
    }
    let prog = if args[1].contains('/') { larp::String::from(args[1]) } else { larp::format!("/bin/{}", args[1]) };
    let t0 = time::monotonic_ns();
    let child = match Command::new(&prog).args(args[2..].iter().copied()).inherit_stdio().spawn() {
        Ok(c) => c,
        Err(e) => cli::fail(larp::format!("{}: {e}", args[1])),
    };
    // Bitmeden hemen önce işlemci süresini süreç listesinden izle
    let mut cpu_ms = 0u64;
    let code = loop {
        if let Ok(list) = process::list()
            && let Some(p) = list.iter().find(|p| p.pid as u64 == child.pid)
        {
            cpu_ms = p.cpu_ticks;
        }
        match child.try_wait() {
            Ok(Some(c)) => break c,
            Ok(None) => {
                time::sleep_ms(5);
            }
            Err(e) => cli::fail(e),
        }
    };
    let dt = time::monotonic_ns() - t0;
    dil!(eprintln!(
        "\ngerçek   {}.{:03} s\nişlemci  {}.{:03} s" => "\nreal  {}.{:03} s\ncpu   {}.{:03} s",
        dt / 1_000_000_000,
        dt / 1_000_000 % 1000,
        cpu_ms / 1000,
        cpu_ms % 1000
    ));
    code
}
