//! /bin/ifconfig — ağ arayüzlerini gösterir.

#![no_std]
#![no_main]

use larp::net::{self, fmt_ip, fmt_mac};
use larp::system::Bytes;
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() {
        cli::usage("ifconfig\n  Ağ arayüzlerinin adres ve sayaçlarını gösterir.");
        return 0;
    }
    let mut n = 0;
    while let Ok(i) = net::interface(n) {
        let state = if i.ip != [0; 4] {
            "\x1b[32mbağlı\x1b[0m"
        } else if i.up != 0 {
            "\x1b[33madres bekleniyor\x1b[0m"
        } else {
            "\x1b[31mkapalı\x1b[0m"
        };
        println!("\x1b[1meth{n}\x1b[0m  {state}");
        println!("    donanım  {}", fmt_mac(&i.mac));
        println!("    inet     {}  maske {}", fmt_ip(&i.ip), fmt_ip(&i.netmask));
        println!("    ağ geçidi {}  dns {}", fmt_ip(&i.gateway), fmt_ip(&i.dns));
        println!("    RX {} paket ({})  TX {} paket ({})", i.rx_packets, Bytes(i.rx_bytes), i.tx_packets, Bytes(i.tx_bytes));
        n += 1;
    }
    println!("\x1b[1mlo\x1b[0m    \x1b[32mbağlı\x1b[0m");
    println!("    inet     127.0.0.1  maske 255.0.0.0");
    if n == 0 {
        println!("(ağ kartı bulunamadı)");
    }
    0
}
