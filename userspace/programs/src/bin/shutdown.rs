//! /bin/shutdown — sistemi kapatır (`reboot` adıyla çağrılırsa yeniden başlatır).

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, env, fs, println, system};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    let reboot = env::program_name() == "reboot" || a.has('r');
    dil!(println!("\x1b[90mDiskler eşitleniyor...\x1b[0m" => "\x1b[90mSyncing disks...\x1b[0m"));
    fs::sync();
    println!("{}", if reboot { dil!("Yeniden başlatılıyor...", "Restarting...") } else { dil!("Sistem kapatılıyor. Hoşça kalın!", "Shutting down. Goodbye!") });
    let r = if reboot { system::reboot() } else { system::shutdown() };
    if let Err(e) = r {
        cli::fail(e);
    }
    0
}
