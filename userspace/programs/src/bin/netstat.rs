//! /bin/netstat — TCP bağlantılarını ve UDP portlarını listeler.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() {
        cli::usage(dil!("netstat [-a]\n  Açık TCP bağlantılarını ve UDP portlarını gösterir.\n  -a  kapanmakta olanları da göster", "netstat [-a]\n  Shows open TCP connections and UDP ports.\n  -a  also show closing connections"));
        return 0;
    }
    let text = match fs::read_to_string("/proc/net") {
        Ok(t) => t,
        Err(e) => cli::fail(larp::format!("/proc/net: {e}")),
    };
    // IPv6 adresleri uzundur: sütun en uzun adrese göre
    let w = text.lines().flat_map(|l| l.split(' ').skip(1).take(2)).map(str::len).max().unwrap_or(0).max(22) + 2;
    println!("\x1b[1m{:<6}{:<w$}{:<w$}{}\x1b[0m", "Proto", dil!("Yerel adres", "Local address"), dil!("Uzak adres", "Remote address"), dil!("Durum", "Status"));
    for line in text.lines() {
        let f: larp::Vec<&str> = line.split(' ').collect();
        if f.len() < 4 || (f[0] != "tcp" && f[0] != "udp") {
            continue;
        }
        let state = f[3];
        if !args.has('a') && matches!(state, "CLOSED" | "TIME_WAIT") {
            continue;
        }
        let color = match state {
            "LISTEN" => "\x1b[36m",
            "ESTABLISHED" => "\x1b[32m",
            _ => "",
        };
        println!("{:<6}{:<w$}{:<w$}{color}{}\x1b[0m", f[0], f[1], f[2], state);
    }
    0
}
