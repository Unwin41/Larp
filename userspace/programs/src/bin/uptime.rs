//! /bin/uptime — açık kalma süresi ve yük.

#![no_std]
#![no_main]

use larp::dil;
use larp::system;
use larp::time::{DateTime, Duration};
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let si = match system::info() {
        Ok(s) => s,
        Err(e) => cli::fail(e),
    };
    let now = DateTime::now();
    let load = si.cpu_busy_ticks as f64 * 100.0 / si.cpu_total_ticks.max(1) as f64;
    dil!(println!(
        "{:02}:{:02}:{:02}  açık: {}  süreç: {}  iş parçacığı: {}  işlemci yükü: %{:.1}" => "{:02}:{:02}:{:02}  up: {}  processes: {}  threads: {}  CPU load: {:.1}%",
        now.hour,
        now.minute,
        now.second,
        Duration(si.uptime_ns / 1_000_000_000),
        si.process_count,
        si.thread_count,
        load
    ));
    0
}
