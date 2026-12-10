//! /bin/larpfetch — logolu sistem özeti.

#![no_std]
#![no_main]

extern crate alloc;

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
    let field = |k: &str, v: String| format!("\x1b[1;35m{k:<10}\x1b[0m {v}");
    info.push(field("Sistem", format!("Larp {} x86_64", cstr(&si.kernel_version))));
    info.push(field("Çekirdek", String::from("Rust, no_std, SMP")));
    info.push(field("Açık", format!("{}", Duration(si.uptime_ns / 1_000_000_000))));
    info.push(field("Kabuk", String::from("lsh")));
    info.push(field("Ekran", format!("{cols}×{rows} karakter")));
    info.push(field("İşlemci", format!("{} ({} çekirdek)", cstr(&si.cpu_brand), si.cpu_count)));
    info.push(field("Bellek", format!("{} / {}", Bytes(used), Bytes(si.total_memory))));
    info.push(field("Diskler", format!("{disks}")));
    info.push(field("Süreçler", format!("{shell_procs}")));
    if let Ok(n) = larp::net::interface(0) {
        let addr = if n.ip != [0; 4] { larp::net::fmt_ip(&n.ip) } else { String::from("adres yok") };
        info.push(field("Ağ", format!("eth0 {addr}")));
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
        let t = (i * 255 / LOGO.len().max(1)).min(255) as u32;
        // Mavi → mor geçiş
        let (r, g, b) = (122 + (187 - 122) * t / 255, 162 - (162 - 154) * t / 255, 247);
        println!("\x1b[38;2;{r};{g};{b}m{logo}\x1b[0m  {}", info.get(i).map(String::as_str).unwrap_or(""));
    }
    println!();
    0
}
