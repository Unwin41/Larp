//! /bin/shutdown — sistemi kapatır (`reboot` adıyla çağrılırsa yeniden başlatır).

#![no_std]
#![no_main]

use larp::{cli, env, fs, println, system};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    let reboot = env::program_name() == "reboot" || a.has('r');
    println!("\x1b[90mDiskler eşitleniyor...\x1b[0m");
    fs::sync();
    println!("{}", if reboot { "Yeniden başlatılıyor..." } else { "Sistem kapatılıyor. Hoşça kalın!" });
    let r = if reboot { system::reboot() } else { system::shutdown() };
    if let Err(e) = r {
        cli::fail(e);
    }
    0
}
