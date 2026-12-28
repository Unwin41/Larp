//! /bin/free — bellek kullanımı.

#![no_std]
#![no_main]

use larp::dil;
use larp::system::{self, Bytes};
use larp::{cli, println};

larp::main!(main);

fn bar(frac: f64, width: usize) -> larp::String {
    let filled = ((frac * width as f64) as usize).min(width);
    let mut s = larp::String::new();
    for i in 0..width {
        s.push(if i < filled { '█' } else { '░' });
    }
    s
}

fn main() -> i32 {
    let si = match system::info() {
        Ok(s) => s,
        Err(e) => cli::fail(e),
    };
    let used = si.total_memory - si.free_memory - si.cache_memory.min(si.total_memory - si.free_memory);
    let frac = used as f64 / si.total_memory.max(1) as f64;
    println!(
        "\x1b[1m{:<12} {:>12} {:>12} {:>12} {:>12} {:>14}\x1b[0m",
        "", dil!("toplam", "total"), dil!("kullanılan", "used"), dil!("önbellek", "cache"), dil!("boş", "free"), dil!("kullanılabilir", "available")
    );
    println!(
        "{:<12} {:>12} {:>12} {:>12} {:>12} {:>14}",
        dil!("Bellek:", "Memory:"),
        larp::format!("{}", Bytes(si.total_memory)),
        larp::format!("{}", Bytes(used)),
        larp::format!("{}", Bytes(si.cache_memory)),
        larp::format!("{}", Bytes(si.free_memory)),
        larp::format!("{}", Bytes(si.free_memory + si.cache_memory))
    );
    if si.swap_total > 0 {
        println!(
            "{:<12} {:>12} {:>12} {:>12} {:>12}",
            dil!("Takas:", "Swap:"),
            larp::format!("{}", Bytes(si.swap_total)),
            larp::format!("{}", Bytes(si.swap_total - si.swap_free)),
            "",
            larp::format!("{}", Bytes(si.swap_free))
        );
    }
    println!("{:<12} {:>12}", dil!("Çekirdek yığın:", "Kernel heap:"), larp::format!("{}", Bytes(si.heap_used)));
    let color = if frac > 0.85 { "31" } else if frac > 0.6 { "33" } else { "32" };
    dil!(println!("\x1b[{color}m{}\x1b[0m %{:.0}" => "\x1b[{color}m{}\x1b[0m {:.0}%", bar(frac, 40), frac * 100.0));
    0
}
