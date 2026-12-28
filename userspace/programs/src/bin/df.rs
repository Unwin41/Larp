//! /bin/df — dosya sistemlerinin doluluğu.

#![no_std]
#![no_main]

use larp::dil;
use larp::system::Bytes;
use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let text = match fs::read_to_string("/proc/mounts") {
        Ok(s) => s,
        Err(e) => cli::fail(e),
    };
    dil!(println!("\x1b[1m{:<12} {:<8} {:>10} {:>10} {:>10} {:>5}  BAĞLAMA NOKTASI\x1b[0m" => "\x1b[1m{:<12} {:<8} {:>10} {:>10} {:>10} {:>5}  MOUNT POINT\x1b[0m", dil!("KAYNAK", "SOURCE"), dil!("TÜR", "TYPE"), dil!("BOYUT", "SIZE"), dil!("KULLANILAN", "USED"), dil!("BOŞ", "FREE"), dil!("KUL%", "USE%")));
    for line in text.lines() {
        let f: larp::Vec<&str> = line.split_whitespace().collect();
        if f.len() < 5 {
            continue;
        }
        let (src, path, kind) = (f[0], f[1], f[2]);
        let total: u64 = f[3].parse().unwrap_or(0);
        let free: u64 = f[4].parse().unwrap_or(0);
        if total == 0 {
            println!("{src:<12} {kind:<8} {:>10} {:>10} {:>10} {:>5}  {path}", "-", "-", "-", "-");
            continue;
        }
        let used = total - free;
        let pct = used * 100 / total;
        let color = if pct >= 90 { "31" } else if pct >= 70 { "33" } else { "0" };
        println!(
            "{src:<12} {kind:<8} {:>10} {:>10} {:>10} \x1b[{color}m{:>4}%\x1b[0m  {path}",
            larp::format!("{}", Bytes(total)),
            larp::format!("{}", Bytes(used)),
            larp::format!("{}", Bytes(free)),
            pct
        );
    }
    0
}
