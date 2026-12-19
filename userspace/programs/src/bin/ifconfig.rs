//! /bin/ifconfig — ağ arayüzlerini gösterir ve yapılandırır.
//!
//!   ifconfig                                    arayüzleri göster
//!   ifconfig eth0 dhcp                          DHCP ile adres al (kök)
//!   ifconfig eth0 ADRES/ÖNEK [gw AĞ_GEÇİDİ] [dns DNS]   sabit adres (kök)
//!   ifconfig --acilis                           /etc/ag'deki ayarları uygula (init)
//!
//! /etc/ag: her satır yukarıdaki biçimde "eth0 dhcp" ya da
//! "eth0 192.168.1.20/24 gw 192.168.1.1 dns 192.168.1.1"; # yorum.

#![no_std]
#![no_main]

use larp::net::{self, fmt_ip, fmt_mac};
use larp::system::Bytes;
use larp::{cli, fs, println};

larp::main!(main);

/// "eth0 ..." yapılandırma sözcüklerini uygular.
fn apply(words: &[&str]) -> Result<(), larp::String> {
    let (Some(name), Some(what)) = (words.first(), words.get(1)) else {
        return Err(larp::String::from("arayüz ve ayar gerekli"));
    };
    let n: usize = name.strip_prefix("eth").and_then(|x| x.parse().ok()).ok_or_else(|| larp::format!("{name}: bilinmeyen arayüz"))?;
    let perm = |e: larp::Error| {
        if e.code() == larp::abi::errno::EPERM { larp::String::from("ağ ayarını yalnızca kök değiştirebilir (su -c ...)") } else { larp::format!("{name}: {e}") }
    };
    if *what == "dhcp" {
        return net::dhcp(n).map_err(perm);
    }
    let (addr, prefix) = what.split_once('/').unwrap_or((what, "24"));
    let ip = net::parse_ip(addr).ok_or_else(|| larp::format!("{addr}: geçersiz adres"))?;
    let bits: u32 = prefix.parse().ok().filter(|b| (1..=32).contains(b)).ok_or_else(|| larp::format!("/{prefix}: geçersiz önek"))?;
    let (mut gw, mut dns) = ([0u8; 4], [0u8; 4]);
    let mut i = 2;
    while i < words.len() {
        let v = words.get(i + 1).and_then(|v| net::parse_ip(v)).ok_or_else(|| larp::format!("{}: adres bekleniyordu", words[i]))?;
        match words[i] {
            "gw" | "ag-gecidi" => gw = v,
            "dns" => dns = v,
            o => return Err(larp::format!("bilinmeyen seçenek: {o}")),
        }
        i += 2;
    }
    net::configure(n, ip, net::prefix_mask(bits), gw, dns).map_err(perm)
}

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() {
        cli::usage("ifconfig | ifconfig ethN dhcp | ifconfig ethN ADRES/ÖNEK [gw AĞ_GEÇİDİ] [dns DNS] | ifconfig --acilis\n  Ağ arayüzlerini gösterir ya da yapılandırır (yapılandırma kök ister).\n  /etc/ag açılışta uygulanır.");
        return 0;
    }
    if args.has_long("acilis") {
        let Ok(text) = fs::read_to_string("/etc/ag") else { return 0 };
        let mut status = 0;
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let words: larp::Vec<&str> = line.split_whitespace().collect();
            if let Err(e) = apply(&words) {
                cli::error(larp::format!("/etc/ag: {line}: {e}"));
                status = 1;
            }
        }
        return status;
    }
    if !args.free.is_empty() {
        return match apply(&args.free) {
            Ok(()) => 0,
            Err(e) => cli::fail(e),
        };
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
