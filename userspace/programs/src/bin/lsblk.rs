//! /bin/lsblk — diskler, bölümler ve bağlama noktaları.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let disks = match fs::read_to_string("/proc/disks") {
        Ok(s) => s,
        Err(e) => cli::fail(e),
    };
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    println!("\x1b[1m{:<12} {:>10}  {:<6} {:<20} {}\x1b[0m", dil!("AD", "NAME"), dil!("BOYUT", "SIZE"), dil!("TÜR", "TYPE"), dil!("BAĞLAMA", "MOUNT"), "MODEL");
    let lines: larp::Vec<&str> = disks.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        let f: larp::Vec<&str> = l.split_whitespace().collect();
        if f.len() < 4 {
            continue;
        }
        // biçim: ad boyut birim tür [model...]
        let name = f[0];
        let size = larp::format!("{} {}", f[1], f[2]);
        let kind = f[3];
        let model = f[4..].join(" ");
        let mp = mounts
            .lines()
            .find(|m| m.split_whitespace().next() == Some(name))
            .and_then(|m| m.split_whitespace().nth(1))
            .unwrap_or("");
        let is_part = kind != "disk";
        let prefix = if is_part {
            let last = lines.get(i + 1).is_none_or(|n| n.split_whitespace().nth(3) == Some("disk"));
            if last { "└─" } else { "├─" }
        } else {
            ""
        };
        println!("{:<12} {:>10}  {:<6} {:<20} {}", larp::format!("{prefix}{name}"), size, kind, mp, model);
    }
    0
}
