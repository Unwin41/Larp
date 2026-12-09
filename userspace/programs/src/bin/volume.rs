//! /bin/volume — ses düzeyini gösterir ya da ayarlar.

#![no_std]
#![no_main]

use larp::sound::Dsp;
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() {
        cli::usage("volume [DÜZEY | +N | -N]\n  Ses düzeyini (0-100) gösterir ya da ayarlar.");
        return 0;
    }
    let dsp = match Dsp::open() {
        Ok(d) => d,
        Err(e) => cli::fail(larp::format!("/dev/dsp: {e} (ses kartı yok mu?)")),
    };
    let cur = dsp.volume() as i64;
    if let Some(a) = args.free.first() {
        let v = if let Some(n) = a.strip_prefix('+') {
            cur + n.parse::<i64>().unwrap_or_else(|_| cli::fail("geçersiz sayı"))
        } else if a.starts_with('-') && a.len() > 1 {
            cur - a[1..].parse::<i64>().unwrap_or_else(|_| cli::fail("geçersiz sayı"))
        } else {
            a.parse::<i64>().unwrap_or_else(|_| cli::fail("geçersiz sayı"))
        };
        let _ = dsp.set_volume(v.clamp(0, 100) as u32);
    }
    let v = dsp.volume() as usize;
    let mut bar = larp::String::new();
    for i in 0..20 {
        bar.push(if i < v / 5 { '█' } else { '░' });
    }
    let icon = if v == 0 { "Sessiz." } else { "" };
    println!("Ses düzeyi: \x1b[36m{bar}\x1b[0m %{v} {icon}");
    0
}
