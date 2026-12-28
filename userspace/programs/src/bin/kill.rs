//! /bin/kill — süreçlere sinyal gönderir.
//!
//!   kill 42            42'ye SIGTERM
//!   kill -9 42         SIGKILL (ya da -KILL, -SIGKILL, -s KILL)
//!   kill -STOP -- -42  42 numaralı süreç grubuna SIGSTOP
//!   kill sayac         adı "sayac" olan süreçlere SIGTERM
//!   kill -l            sinyalleri listele (-l 15 → TERM)

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::vec::Vec;
use larp::signal::{self, NSIG};
use larp::{cli, env, println, process};

larp::main!(main);

fn list(arg: Option<&str>) -> i32 {
    if let Some(a) = arg {
        // Sayı → ad, ad → sayı; çıkış kodu 128+n de kabul edilir.
        let n = a.parse::<u32>().ok().map(|n| if n > 128 { n - 128 } else { n });
        match n {
            Some(n) if n > 0 && n < NSIG && signal::name(n) != "?" => println!("{}", &signal::name(n)[3..]),
            None if signal::parse(a).is_some() => println!("{}", signal::parse(a).unwrap()),
            _ => {
                cli::error(dil!(larp::format!("{a}: geçersiz sinyal" => "{a}: invalid signal")));
                return 1;
            }
        }
        return 0;
    }
    for n in 1..NSIG {
        let name = signal::name(n);
        if name != "?" {
            println!("{n:>2}) {:<8} {}", &name[3..], signal::describe(n));
        }
    }
    0
}

fn main() -> i32 {
    let args = env::args();
    let mut sig = signal::SIGTERM;
    let mut targets: Vec<&str> = Vec::new();
    let mut i = 1;
    let mut opts_done = false;
    while i < args.len() {
        let a = args[i];
        i += 1;
        if opts_done || !a.starts_with('-') || a == "-" {
            targets.push(a);
            continue;
        }
        match a {
            "--" => opts_done = true,
            "-l" | "-L" => return list(args.get(i).copied()),
            "-h" | "--help" | "--yardım" => {
                dil!(println!("kullanım: kill [-SİNYAL | -s SİNYAL] pid|ad|-pgid...\n         kill -l [sinyal]" => "usage: kill [-SIGNAL | -s SIGNAL] pid|name|-pgid...\n       kill -l [signal]"));
                return 0;
            }
            "-s" | "-n" => match args.get(i).and_then(|s| signal::parse(s)) {
                Some(s) => {
                    sig = s;
                    i += 1;
                }
                None => {
                    cli::error(dil!("-s: geçersiz sinyal", "-s: invalid signal"));
                    return 1;
                }
            },
            _ => match signal::parse(&a[1..]) {
                // İlk hedeften önce gelen "-ad"/"-sayı" sinyal; sonrakiler grup.
                Some(s) if targets.is_empty() && !opts_done => sig = s,
                _ => targets.push(a),
            },
        }
    }
    if targets.is_empty() {
        cli::usage(dil!("[-SİNYAL] pid...   (ya da süreç adı, -pgid; -l: sinyaller)", "[-SIGNAL] pid...   (or a process name, -pgid; -l: signals)"));
        return 1;
    }
    let mut status = 0;
    for t in targets {
        let r = if let Some(g) = t.strip_prefix('-') {
            match g.parse::<u64>() {
                Ok(g) if g > 1 => process::signal_group(g, sig),
                _ => {
                    cli::error(dil!(larp::format!("{t}: geçersiz süreç grubu" => "{t}: invalid process group")));
                    status = 1;
                    continue;
                }
            }
        } else {
            let pids: Vec<u64> = match t.parse::<u64>() {
                Ok(n) => alloc::vec![n],
                Err(_) => process::list()
                    .unwrap_or_default()
                    .iter()
                    .filter(|i| process::proc_name(i) == t)
                    .map(|i| i.pid as u64)
                    .collect(),
            };
            if pids.is_empty() {
                cli::error(dil!(larp::format!("{t}: süreç bulunamadı" => "{t}: process not found")));
                status = 1;
                continue;
            }
            let mut r = Ok(());
            for pid in pids {
                if pid == 1 && sig != 0 {
                    cli::error(dil!("init (pid 1) sinyal almaz", "init (pid 1) does not take signals"));
                    status = 1;
                    continue;
                }
                if let Err(e) = process::signal(pid, sig) {
                    r = Err(e);
                }
            }
            r
        };
        if let Err(e) = r {
            cli::error(larp::format_args!("{t}: {e}"));
            status = 1;
        }
    }
    status
}
