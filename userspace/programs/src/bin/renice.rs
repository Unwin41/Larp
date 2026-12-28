//! /bin/renice — çalışan bir sürecin ya da iş parçacığının önceliğini değiştirir.
//!
//! `renice N PID...` ya da `renice N -t TID...`

#![no_std]
#![no_main]

use larp::dil;
use larp::{env, eprintln, println, process, thread};

larp::main!(main);

fn main() -> i32 {
    let args = env::args();
    if args.len() < 3 || args[1] == "-h" || args[1] == "--help" {
        dil!(eprintln!("kullanım: renice N PID...  |  renice N -t TID...\n  N: -20 (en yüksek) .. 19 (en düşük)" => "usage: renice N PID...  |  renice N -t TID...\n  N: -20 (highest) .. 19 (lowest)"));
        return if args.len() >= 2 && (args[1] == "-h" || args[1] == "--help") { 0 } else { 2 };
    }
    let Ok(nice) = args[1].parse::<i32>() else {
        dil!(eprintln!("renice: geçersiz öncelik: {}" => "renice: invalid priority: {}", args[1]));
        return 2;
    };
    let mut threads = false;
    let mut status = 0;
    for a in &args[2..] {
        if *a == "-t" {
            threads = true;
            continue;
        }
        if *a == "-p" {
            threads = false;
            continue;
        }
        let Ok(id) = a.parse::<u64>() else {
            dil!(eprintln!("renice: geçersiz kimlik: {a}" => "renice: invalid id: {a}"));
            status = 1;
            continue;
        };
        let r = if threads { thread::set_priority(id, nice) } else { process::set_priority(id, nice) };
        match r {
            Ok(()) => dil!(println!("{} {id}: öncelik {}" => "{} {id}: priority {}", if threads { dil!("iş parçacığı", "thread") } else { dil!("süreç", "process") }, nice.clamp(-20, 19))),
            Err(e) => {
                eprintln!("renice: {id}: {e}");
                status = 1;
            }
        }
    }
    status
}
