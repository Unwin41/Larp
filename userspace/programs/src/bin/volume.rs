//! /bin/volume — ses düzeyini gösterir ya da ayarlar.

#![no_std]
#![no_main]

use larp::dil;
use larp::sound::Dsp;
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() {
        cli::usage(dil!("volume [DÜZEY | +N | -N]\n  Ses düzeyini (0-100) gösterir ya da ayarlar.", "volume [LEVEL | +N | -N]\n  Shows or sets the volume (0-100)."));
        return 0;
    }
    let dsp = match Dsp::open() {
        Ok(d) => d,
        Err(e) => cli::fail(dil!(larp::format!("/dev/dsp: {e} (ses kartı yok mu?)" => "/dev/dsp: {e} (no sound card?)"))),
    };
    let cur = dsp.volume() as i64;
    if let Some(a) = args.free.first() {
        let v = if let Some(n) = a.strip_prefix('+') {
            cur + n.parse::<i64>().unwrap_or_else(|_| cli::fail(dil!("geçersiz sayı", "invalid number")))
        } else if a.starts_with('-') && a.len() > 1 {
            cur - a[1..].parse::<i64>().unwrap_or_else(|_| cli::fail(dil!("geçersiz sayı", "invalid number")))
        } else {
            a.parse::<i64>().unwrap_or_else(|_| cli::fail(dil!("geçersiz sayı", "invalid number")))
        };
        let _ = dsp.set_volume(v.clamp(0, 100) as u32);
    }
    let v = dsp.volume() as usize;
    let mut bar = larp::String::new();
    for i in 0..20 {
        bar.push(if i < v / 5 { '█' } else { '░' });
    }
    let icon = if v == 0 { dil!("Sessiz.", "Muted.") } else { "" };
    dil!(println!("Ses düzeyi: \x1b[36m{bar}\x1b[0m %{v} {icon}" => "Volume: \x1b[36m{bar}\x1b[0m {v}% {icon}"));
    0
}
