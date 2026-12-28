//! /bin/larpfetch — logolu sistem özeti.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::system::{self, Bytes, cstr};
use larp::time::Duration;
use larp::{format, fs, println, tty};

larp::main!(main);

const LOGO: &[&str] = &[
    "                   ",
    "   ███             ",
    "   ███             ",
    "   ███             ",
    "   ███             ",
    "   ███             ",
    "   ███             ",
    "   ██████████████  ",
    "   ██████████████  ",
];

fn main() -> i32 {
    let si = system::info().unwrap_or_default();
    let host = fs::read_to_string("/etc/hostname").map(|s| String::from(s.trim())).unwrap_or_else(|_| String::from("larp"));
    let (cols, rows) = tty::size();
    let disks = fs::read_to_string("/proc/disks").map(|s| s.lines().filter(|l| l.contains(" disk")).count()).unwrap_or(0);
    let shell_procs = larp::process::list().map(|l| l.len()).unwrap_or(0);
    let used = si.total_memory.saturating_sub(si.free_memory + si.cache_memory);
    let mut info: Vec<String> = Vec::new();
    info.push(format!("\x1b[1;34mlarp\x1b[0m@\x1b[1;34m{host}\x1b[0m"));
    info.push(String::from("\x1b[90m─────────────────\x1b[0m"));
    let field = |k: &str, v: String| format!("\x1b[34m{k:<10}\x1b[0m {v}");
    info.push(field(dil!("Sistem", "System"), format!("Larp {} x86_64", cstr(&si.kernel_version))));
    info.push(field(dil!("Çekirdek", "Kernel"), String::from("Rust, no_std, SMP")));
    info.push(field(dil!("Açık", "Uptime"), format!("{}", Duration(si.uptime_ns / 1_000_000_000))));
    info.push(field(dil!("Kabuk", "Shell"), String::from("lsh")));
    info.push(field(dil!("Ekran", "Display"), dil!(format!("{cols}×{rows} karakter" => "{cols}×{rows} characters"))));
    info.push(field(dil!("İşlemci", "Processor"), dil!(format!("{} ({} çekirdek)" => "{} ({} cores)", cstr(&si.cpu_brand), si.cpu_count))));
    info.push(field(dil!("Bellek", "Memory"), format!("{} / {}", Bytes(used), Bytes(si.total_memory))));
    info.push(field(dil!("Diskler", "Disks"), format!("{disks}")));
    info.push(field(dil!("Süreçler", "Processes"), format!("{shell_procs}")));
    if let Ok(n) = larp::net::interface(0) {
        let addr = if n.ip != [0; 4] { larp::net::fmt_ip(&n.ip) } else { String::from(dil!("adres yok", "no address")) };
        info.push(field(dil!("Ağ", "Network"), format!("eth0 {addr}")));
    }
    let mut palette = String::new();
    for c in 0..8 {
        palette.push_str(&format!("\x1b[4{c}m   "));
    }
    palette.push_str("\x1b[0m");
    info.push(String::new());
    info.push(palette);
    println!();
    for i in 0..info.len().max(LOGO.len()) {
        let logo = LOGO.get(i).copied().unwrap_or("                   ");
        // Logo masaüstündeki gibi tek düz renk (vurgu mavisi)
        println!("\x1b[38;2;122;162;247m{logo}\x1b[0m  {}", info.get(i).map(String::as_str).unwrap_or(""));
    }
    println!();
    0
}
