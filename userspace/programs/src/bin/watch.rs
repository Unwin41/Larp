//! /bin/watch — bir komutu belirli aralıklarla çalıştırıp ekranı tazeler.
//!
//! `watch -n 2 df`, `watch -t free` (başlıksız), `-d` (değişen satırları vurgula),
//! `-g` (çıktı değişince çık). Çıkmak için Ctrl+C.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::process::Command;
use larp::{cli, env, fs, io, print, time};

larp::main!(main);

fn main() -> i32 {
    let all = env::args();
    let mut i = 1;
    let mut interval_ms: u64 = 2000;
    let mut title = true;
    let mut diff = false;
    let mut until_change = false;
    while i < all.len() && all[i].starts_with('-') {
        match all[i] {
            "-n" => {
                i += 1;
                let v = all.get(i).copied().unwrap_or("2");
                // Ondalıklı saniye: 0.5
                let (s, f) = v.split_once('.').unwrap_or((v, ""));
                let s: u64 = s.parse().unwrap_or_else(|_| cli::fail(dil!("-n: geçersiz süre", "-n: invalid interval")));
                let mut frac: String = f.chars().take(3).collect();
                while frac.len() < 3 {
                    frac.push('0');
                }
                interval_ms = (s * 1000 + frac.parse::<u64>().unwrap_or(0)).max(100);
            }
            "-t" => title = false,
            "-d" => diff = true,
            "-g" => until_change = true,
            "--" => {
                i += 1;
                break;
            }
            "-h" | "--help" => {
                cli::usage(dil!("[-n saniye] [-t] [-d] [-g] komut...", "[-n seconds] [-t] [-d] [-g] command..."));
                return 0;
            }
            o => cli::fail(dil!(larp::format!("{o}: bilinmeyen seçenek" => "{o}: unknown option"))),
        }
        i += 1;
    }
    if i >= all.len() {
        cli::fail(dil!("çalıştırılacak komut gerekli", "a command is required"));
    }
    let cmd = all[i..].join(" ");
    let mut prev: Option<Vec<String>> = None;
    loop {
        // Komut kabukla çalışır; çıktısı geçici dosyaya alınır.
        let tmp = larp::format!("/tmp/.watch-{}", larp::process::getpid());
        let out = match fs::File::open_with(&tmp, larp::abi::open::WRITE | larp::abi::open::CREATE | larp::abi::open::TRUNCATE) {
            Ok(f) => f,
            Err(e) => cli::fail(e),
        };
        let mut c = Command::new("/bin/lsh");
        c.arg("-c").arg(&cmd);
        c.fd(0, io::STDIN).fd(1, out.fd()).fd(2, out.fd());
        let _ = c.status();
        drop(out);
        let text = String::from_utf8_lossy(&fs::read(&tmp).unwrap_or_default()).into_owned();
        let _ = fs::remove(&tmp);
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let (cols, rows) = larp::tty::size();
        let mut screen = String::from("\x1b[H\x1b[2J");
        let mut avail = rows.max(3);
        if title {
            let left = dil!(larp::format!("Her {}.{}s: {cmd}" => "Every {}.{}s: {cmd}", interval_ms / 1000, (interval_ms % 1000) / 100));
            let right = larp::format!("{}", time::DateTime::now());
            let pad = cols.saturating_sub(left.chars().count() + right.chars().count()).max(1);
            screen.push_str(&larp::format!("\x1b[1m{left}\x1b[0m{}{right}\n\n", " ".repeat(pad)));
            avail -= 2;
        }
        for (k, l) in lines.iter().take(avail.saturating_sub(1)).enumerate() {
            let changed = diff && prev.as_ref().is_some_and(|p| p.get(k) != Some(l));
            let shown: String = l.chars().take(cols).collect();
            if changed {
                screen.push_str(&larp::format!("\x1b[7m{shown}\x1b[0m\n"));
            } else {
                screen.push_str(&shown);
                screen.push('\n');
            }
        }
        print!("{screen}");
        io::flush();
        if until_change && prev.as_ref().is_some_and(|p| *p != lines) {
            return 0;
        }
        prev = Some(lines);
        if !time::sleep_ms(interval_ms) {
            // Sinyalle kesildi
            print!("\n");
            return 0;
        }
    }
}
