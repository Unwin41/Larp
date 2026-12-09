//! /bin/host — DNS ile ad çözümleme.

#![no_std]
#![no_main]

use larp::net::{self, fmt_ip};
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() || args.free.is_empty() {
        cli::usage("host AD...\n  Ana makine adlarını IPv4 adresine çözümler.");
        return if args.free.is_empty() { 2 } else { 0 };
    }
    let mut status = 0;
    for name in &args.free {
        match net::resolve(name) {
            Ok(ip) => println!("{name} adresi: {}", fmt_ip(&ip)),
            Err(e) => {
                cli::error(larp::format!("{name}: {}", net::resolve_error(e)));
                status = 1;
            }
        }
    }
    status
}
