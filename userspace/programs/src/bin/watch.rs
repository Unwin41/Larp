//! /bin/watch — bir komutu belirli aralıklarla yeniden çalıştırıp çıktısını gösterir.
//!
//!   watch [-n SANİYE] [-t] KOMUT...
//! Komut kabukla (lsh -c) çalışır. Ctrl+C ile çıkılır.

#![no_std]
#![no_main]

use larp::process::Command;
use larp::{cli, print, time};

larp::main!(main);

fn main() -> i32 {
    let args = larp::env::args();
    let mut i = 1;
    let mut interval_ms: u64 = 2000;
    let mut title = true;
    while i < args.len() && args[i].starts_with('-') {
        match args[i] {
            "-n" if i + 1 < args.len() => {
                let v: f64 = args[i + 1].parse().unwrap_or_else(|_| cli::fail("geçersiz -n"));
                interval_ms = ((v * 1000.0) as u64).max(100);
                i += 1;
            }
            "-t" => title = false,
            "-h" | "--help" => {
                cli::usage("watch [-n SANİYE] [-t] KOMUT...");
                return 0;
            }
            o => cli::fail(larp::format!("bilinmeyen seçenek: {o}")),
        }
        i += 1;
    }
    if i >= args.len() {
        cli::usage("watch [-n SANİYE] [-t] KOMUT...");
        return 2;
    }
    let cmd = args[i..].join(" ");
    loop {
        print!("\x1b[H\x1b[2J");
        if title {
            print!("Her {}.{}s: {cmd}    {}\n\n", interval_ms / 1000, interval_ms % 1000 / 100, time::DateTime::now());
        }
        larp::io::flush();
        let _ = Command::new("/bin/lsh").arg("-c").arg(&cmd).inherit_stdio().status();
        if !time::sleep_ms(interval_ms) {
            return 0; // Ctrl+C
        }
    }
}
