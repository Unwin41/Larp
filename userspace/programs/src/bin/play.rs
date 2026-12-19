//! /bin/play — WAV ve FLAC dosyası çalar (`larp::audio`).

#![no_std]
#![no_main]

use larp::audio::{self, Resampler};
use larp::sound::{Dsp, RATE};
use larp::{Vec, cli, eprintln, fs, print, println, time, tty};

larp::main!(main);

fn mmss(frames: u64, rate: u32) -> larp::String {
    let s = frames / rate.max(1) as u64;
    larp::format!("{:02}:{:02}", s / 60, s % 60)
}

fn play(dsp: &Dsp, path: &str, gain: i32, quiet: bool) -> Result<(), larp::String> {
    let bytes = fs::read(path).map_err(|e| larp::format!("{path}: {e}"))?;
    let mut src = audio::open(&bytes).map_err(|e| larp::format!("{path}: {e}"))?;
    let info = src.info();
    let name = fs::file_name(path);
    let kind = if bytes.starts_with(b"fLaC") { "FLAC" } else { "WAV" };
    if !quiet {
        println!(
            "\x1b[1m{name}\x1b[0m  {kind}, {} Hz, {} bit, {}, {}",
            info.rate,
            info.bits,
            match info.channels {
                1 => larp::String::from("mono"),
                2 => larp::String::from("stereo"),
                n => larp::format!("{n} kanal"),
            },
            mmss(info.frames, info.rate)
        );
    }
    let out_total = (info.frames * RATE as u64 / info.rate as u64) as usize;
    let mut rs = Resampler::new(info.rate, RATE);
    let mut buf: Vec<[i16; 2]> = Vec::with_capacity(8192);
    let mut written = 0usize;
    let mut last_draw = 0u64;
    let show = !quiet && tty::is_tty(1);
    while let Some(block) = src.next_block() {
        let block = block.map_err(|e| larp::format!("{path}: {e}"))?;
        buf.clear();
        rs.process(&block, &info, gain, &mut buf);
        dsp.write(&buf).map_err(|e| larp::format!("/dev/dsp: {e}"))?;
        written += buf.len();
        let now = time::monotonic_ns();
        if show && now - last_draw > 200_000_000 {
            last_draw = now;
            let heard = written.saturating_sub(dsp.pending_frames());
            let width = 30;
            let filled = heard * width / out_total.max(1);
            let mut bar = larp::String::new();
            for k in 0..width {
                bar.push(if k < filled { '━' } else { '─' });
            }
            print!("\r  ▶ {} \x1b[36m{bar}\x1b[0m {}  ", mmss(heard as u64, RATE), mmss(out_total as u64, RATE));
            larp::io::flush();
        }
    }
    let _ = dsp.drain();
    if show {
        println!("\r  ✓ {} çalındı{:40}", mmss(written as u64, RATE), "");
    }
    Ok(())
}

fn main() -> i32 {
    let args = cli::parse("v");
    if args.help_requested() || args.free.is_empty() {
        cli::usage("play [-v SES] [-q] DOSYA...\n  WAV (PCM 8/16/24/32 bit, kayan nokta) ve FLAC dosyalarını çalar; her örnekleme hızı.\n  -v  bu çalma için ses düzeyi (0-100, varsayılan 100)\n  -q  sessiz: bilgi yazma");
        return if args.free.is_empty() { 2 } else { 0 };
    }
    let dsp = match Dsp::open() {
        Ok(d) => d,
        Err(e) => cli::fail(larp::format!("/dev/dsp: {e} (ses kartı yok mu?)")),
    };
    let gain = (args.num('v', 100).clamp(0, 200) * 256 / 100) as i32;
    let mut status = 0;
    for path in &args.free {
        if let Err(e) = play(&dsp, path, gain, args.has('q')) {
            eprintln!("play: {e}");
            status = 1;
        }
    }
    status
}
