//! /bin/beep — ses kartından bip sesi.

#![no_std]
#![no_main]

use larp::dil;
use larp::sound::{self, Dsp};
use larp::{cli, time};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("flrd");
    if args.help_requested() {
        cli::usage(dil!("beep [-f HZ] [-l MS] [-r SAYI] [-d MS]\n  -f  frekans (varsayılan 880)\n  -l  süre (varsayılan 150 ms)\n  -r  tekrar sayısı (varsayılan 1)\n  -d  tekrarlar arası bekleme (varsayılan 100 ms)", "beep [-f HZ] [-l MS] [-r COUNT] [-d MS]\n  -f  frequency (default 880)\n  -l  length (default 150 ms)\n  -r  repeat count (default 1)\n  -d  pause between repeats (default 100 ms)"));
        return 0;
    }
    let freq = args.num('f', 880).clamp(20, 20_000) as f64;
    let len = args.num('l', 150).clamp(1, 10_000) as u32;
    let reps = args.num('r', 1).clamp(1, 100);
    let gap = args.num('d', 100).clamp(0, 10_000) as u64;
    let dsp = match Dsp::open() {
        Ok(d) => d,
        Err(e) => cli::fail(larp::format!("/dev/dsp: {e}")),
    };
    let samples = sound::tone(freq, len, 0.5);
    for i in 0..reps {
        if dsp.write(&samples).is_err() {
            return 1;
        }
        if i + 1 < reps {
            let _ = dsp.drain();
            time::sleep_ms(gap);
        }
    }
    let _ = dsp.drain();
    0
}
