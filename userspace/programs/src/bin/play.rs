//! /bin/play — WAV ve FLAC dosyalarını çalar.

#![no_std]
#![no_main]

use larp::dil;
use larp::audio::{self, Resampler};
use larp::sound::{Dsp, RATE};
use larp::{Vec, cli, eprintln, fs, print, println, time, tty};

larp::main!(main);

fn mmss(frames: u64, rate: u32) -> larp::String {
    let s = frames / rate as u64;
    larp::format!("{:02}:{:02}", s / 60, s % 60)
}

fn play(dsp: &Dsp, path: &str, gain: i32, quiet: bool) -> Result<(), larp::String> {
    let mut track = audio::load(path).map_err(|e| larp::format!("{path}: {e}"))?;
    let total = track.total_frames;
    let name = fs::file_name(path);
    if !quiet {
        let mut info = larp::format!(
            "\x1b[1m{name}\x1b[0m  {}, {} Hz, {} bit, {}, {}",
            track.format,
            track.rate,
            track.bits,
            match track.channels {
                1 => "mono",
                2 => "stereo",
                _ => dil!("çok kanallı", "multichannel"),
            },
            mmss(total, track.rate)
        );
        if let Some(t) = &track.title {
            info.push_str(&larp::format!("\n  {t}"));
            if let Some(a) = &track.artist {
                info.push_str(&larp::format!(" — {a}"));
            }
        }
        println!("{info}");
    }
    let out_total = (total * RATE as u64 / track.rate.max(1) as u64) as usize;
    let mut rs = Resampler::new(track.rate, RATE);
    let mut src: Vec<[i16; 2]> = Vec::with_capacity(4096);
    let mut buf: Vec<[i16; 2]> = Vec::with_capacity(8192);
    let mut written = 0usize;
    let mut last_draw = 0u64;
    let show = !quiet && tty::is_tty(1);
    loop {
        src.clear();
        let n = track.read(&mut src, 2048).map_err(|e| larp::format!("{path}: {e}"))?;
        if n == 0 {
            break;
        }
        buf.clear();
        rs.process(&src, &mut buf);
        if gain != 256 {
            for f in buf.iter_mut() {
                for s in f.iter_mut() {
                    *s = ((*s as i32 * gain) >> 8).clamp(-32768, 32767) as i16;
                }
            }
        }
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
        dil!(println!("\r  ✓ {} çalındı{:40}" => "\r  ✓ played {}{:40}", mmss(written as u64, RATE), ""));
    }
    Ok(())
}

fn main() -> i32 {
    let args = cli::parse("v");
    if args.help_requested() || args.free.is_empty() {
        cli::usage(dil!("play [-v SES] [-q] DOSYA...\n  WAV (PCM 8/16/24/32 bit, kayan nokta) ve FLAC dosyalarını çalar; her örnekleme hızı.\n  -v  bu çalma için ses düzeyi (0-100, varsayılan 100)\n  -q  sessiz: bilgi yazma", "play [-v VOLUME] [-q] FILE...\n  Plays WAV (PCM 8/16/24/32 bit, floating point) and FLAC files at any sample rate.\n  -v  volume for this playback (0-100, default 100)\n  -q  quiet: print nothing"));
        return if args.free.is_empty() { 2 } else { 0 };
    }
    let dsp = match Dsp::open() {
        Ok(d) => d,
        Err(e) => cli::fail(dil!(larp::format!("/dev/dsp: {e} (ses kartı yok mu?)" => "/dev/dsp: {e} (no sound card?)"))),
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
