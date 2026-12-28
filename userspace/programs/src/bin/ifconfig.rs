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

use larp::dil;
use larp::net::{self, fmt_ip, fmt_mac};
use larp::system::Bytes;
use larp::{cli, fs, println};

larp::main!(main);

/// "eth0 ..." yapılandırma sözcüklerini uygular.
fn apply(words: &[&str]) -> Result<(), larp::String> {
    net::IfaceConf::parse(words)?.apply().map_err(|e| {
        if e.code() == larp::abi::errno::EPERM {
            larp::String::from(dil!("ağ ayarını yalnızca kök değiştirebilir (su -c ...)", "only root can change the network settings (su -c ...)"))
        } else {
            larp::format!("{}: {e}", words[0])
        }
    })
}

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() {
        cli::usage(dil!("ifconfig | ifconfig ethN dhcp | ifconfig ethN ADRES/ÖNEK [gw AĞ_GEÇİDİ] [dns DNS] | ifconfig --acilis\n  Ağ arayüzlerini gösterir ya da yapılandırır (yapılandırma kök ister).\n  /etc/ag açılışta uygulanır.", "ifconfig | ifconfig ethN dhcp | ifconfig ethN ADDRESS/PREFIX [gw GATEWAY] [dns DNS] | ifconfig --acilis\n  Shows or configures network interfaces (configuring needs root).\n  /etc/ag is applied at startup."));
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
            dil!("\x1b[32mbağlı\x1b[0m", "\x1b[32mconnected\x1b[0m")
        } else if i.up != 0 {
            dil!("\x1b[33madres bekleniyor\x1b[0m", "\x1b[33mwaiting for an address\x1b[0m")
        } else {
            dil!("\x1b[31mkapalı\x1b[0m", "\x1b[31mdown\x1b[0m")
        };
        println!("\x1b[1meth{n}\x1b[0m  {state}");
        dil!(println!("    donanım  {}" => "    hardware {}", fmt_mac(&i.mac)));
        dil!(println!("    inet     {}  maske {}" => "    inet     {}  netmask {}", fmt_ip(&i.ip), fmt_ip(&i.netmask)));
        dil!(println!("    ağ geçidi {}  dns {}" => "    gateway   {}  dns {}", fmt_ip(&i.gateway), fmt_ip(&i.dns)));
        for a in i.addr6.iter().filter(|a| a.state != 0) {
            let note = match a.state {
                1 => dil!("  (denetleniyor)", "  (being checked)"),
                3 => dil!("  (başka aygıtta da var, kullanılmıyor)", "  (also used by another device, disabled)"),
                _ if a.addr.is_link_local() => dil!("  (yalnızca bu ağda)", "  (this network only)"),
                _ => "",
            };
            println!("    inet6    {}/{}{note}", a.addr, a.prefix);
        }
        if !i.gateway6.is_any() {
            dil!(println!("    ağ geçidi {}  dns {}" => "    gateway   {}  dns {}", i.gateway6, if i.dns6.is_any() { larp::String::from("—") } else { larp::format!("{}", i.dns6) }));
        }
        dil!(println!("    RX {} paket ({})  TX {} paket ({})" => "    RX {} packets ({})  TX {} packets ({})", i.rx_packets, Bytes(i.rx_bytes), i.tx_packets, Bytes(i.tx_bytes)));
        n += 1;
    }
    dil!(println!("\x1b[1mlo\x1b[0m    \x1b[32mbağlı\x1b[0m" => "\x1b[1mlo\x1b[0m    \x1b[32mconnected\x1b[0m"));
    dil!(println!("    inet     127.0.0.1  maske 255.0.0.0" => "    inet     127.0.0.1  netmask 255.0.0.0"));
    println!("    inet6    ::1/128");
    if n == 0 {
        dil!(println!("(ağ kartı bulunamadı)" => "(no network card found)"));
    }
    0
}
