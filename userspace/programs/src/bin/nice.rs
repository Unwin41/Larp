//! /bin/nice — bir komutu değiştirilmiş öncelikle çalıştırır.
//!
//! `nice [-n N] komut [arg...]`: N varsayılan 10; -20 en yüksek, 19 en düşük
//! öncelik. Argümansız çağrılırsa geçerli önceliği yazar.

#![no_std]
#![no_main]

use larp::dil;
use larp::process::{self, Command};
use larp::{env, eprintln, fs, println};

larp::main!(main);

fn usage() -> i32 {
    dil!(eprintln!("kullanım: nice [-n N] komut [arg...]\n  N: -20 (en yüksek) .. 19 (en düşük), varsayılan 10" => "usage: nice [-n N] command [arg...]\n  N: -20 (highest) .. 19 (lowest), default 10"));
    2
}

fn main() -> i32 {
    let args = env::args();
    let mut i = 1;
    let mut adj = 10;
    if args.get(1).is_some_and(|a| *a == "-h" || *a == "--help" || *a == "--yardim") {
        usage();
        return 0;
    }
    if args.get(1).is_some_and(|a| *a == "-n") {
        match args.get(2).and_then(|v| v.parse::<i32>().ok()) {
            Some(v) => adj = v,
            None => return usage(),
        }
        i = 3;
    } else if let Some(v) = args.get(1).and_then(|a| a.strip_prefix('-')).and_then(|v| v.parse::<i32>().ok()) {
        adj = v;
        i = 2;
    }
    let cur = process::priority(0).unwrap_or(0);
    if i >= args.len() {
        println!("{cur}");
        return 0;
    }
    let name = args[i];
    let path = if name.contains('/') { larp::String::from(name) } else { fs::join("/bin", name) };
    if !fs::exists(&path) {
        dil!(eprintln!("nice: {name}: komut bulunamadı" => "nice: {name}: command not found"));
        return 127;
    }
    // Önce kendi önceliğimizi değiştir: alt süreç onu devralır.
    if let Err(e) = process::set_priority(0, (cur + adj).clamp(-20, 19)) {
        dil!(eprintln!("nice: öncelik ayarlanamadı: {e}" => "nice: could not set the priority: {e}"));
    }
    match Command::new(&path).args(args[i + 1..].iter().copied()).spawn() {
        Ok(c) => c.wait().unwrap_or(1),
        Err(e) => {
            eprintln!("nice: {name}: {e}");
            126
        }
    }
}
