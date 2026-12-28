//! /bin/host — DNS ile ad çözümleme.

#![no_std]
#![no_main]

use larp::dil;
use larp::net;
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() || args.free.is_empty() {
        cli::usage(dil!("host AD...\n  Ana makine adlarını IPv4 ve IPv6 adreslerine çözümler.", "host NAME...\n  Resolves host names to IPv4 and IPv6 addresses."));
        return if args.free.is_empty() { 2 } else { 0 };
    }
    let mut status = 0;
    for name in &args.free {
        match net::lookup(name) {
            Ok(found) => {
                for ip in found {
                    println!("{name} {}: {ip}", if ip.is_v4() { dil!("adresi", "address") } else { dil!("IPv6 adresi", "IPv6 address") });
                }
            }
            Err(e) => {
                cli::error(larp::format!("{name}: {}", net::resolve_error(e)));
                status = 1;
            }
        }
    }
    status
}
