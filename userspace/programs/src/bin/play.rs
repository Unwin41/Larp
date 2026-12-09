//! /bin/play — WAV dosyası çalar.

#![no_std]
#![no_main]

use larp::sound::{Dsp, RATE};
use larp::{Vec, cli, eprintln, fs, print, println, time, tty};

larp::main!(main);

struct Wav<'a> {
    format: u16,
    channels: usize,
    rate: u32,
    bits: u16,
    data: &'a [u8],
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn parse(b: &[u8]) -> Result<Wav<'_>, &'static str> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("WAV dosyası değil");
    }
    let mut i = 12;
    let mut fmt: Option<(u16, usize, u32, u16)> = None;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = le32(&b[i + 4..]) as usize;
        let body = &b[i + 8..(i + 8 + len).min(b.len())];
        if id == b"fmt " && body.len() >= 16 {
            let mut f = le16(body);
            if f == 0xFFFE && body.len() >= 26 {
                f = le16(&body[24..]); // WAVE_FORMAT_EXTENSIBLE: alt biçim
            }
            fmt = Some((f, le16(&body[2..]) as usize, le32(&body[4..]), le16(&body[14..])));
        } else if id == b"data" {
            let (format, channels, rate, bits) = fmt.ok_or("biçim bilgisi yok")?;
            if channels == 0 || rate == 0 {
                return Err("geçersiz biçim");
            }
            match (format, bits) {
                (1, 8 | 16 | 24 | 32) | (3, 32) => {}
                _ => return Err("desteklenmeyen kodlama (PCM 8/16/24/32 bit ya da 32 bit kayan nokta)"),
            }
            return Ok(Wav { format, channels, rate, bits, data: body });
        }
        i += 8 + len + (len & 1);
    }
    Err("veri bölümü bulunamadı")
}

impl Wav<'_> {
    fn frames(&self) -> usize {
        self.data.len() / (self.channels * (self.bits as usize / 8))
    }

    /// `i`. çerçevenin `ch`. kanalı, 16 bit ölçeğinde.
    fn sample(&self, i: usize, ch: usize) -> i32 {
        let bps = self.bits as usize / 8;
        let o = (i * self.channels + ch.min(self.channels - 1)) * bps;
        let b = &self.data[o..o + bps];
        match (self.format, self.bits) {
            (1, 8) => (b[0] as i32 - 128) << 8,
            (1, 16) => i16::from_le_bytes([b[0], b[1]]) as i32,
            (1, 24) => (i32::from_le_bytes([0, b[0], b[1], b[2]])) >> 16,
            (1, 32) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) >> 16,
            (3, 32) => {
                let f = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                (f.clamp(-1.0, 1.0) * 32767.0) as i32
            }
            _ => 0,
        }
    }
}

fn mmss(frames: u64, rate: u32) -> larp::String {
    let s = frames / rate as u64;
    larp::format!("{:02}:{:02}", s / 60, s % 60)
}

fn play(dsp: &Dsp, path: &str, gain: i32, quiet: bool) -> Result<(), larp::String> {
    let bytes = fs::read(path).map_err(|e| larp::format!("{path}: {e}"))?;
    let wav = parse(&bytes).map_err(|e| larp::format!("{path}: {e}"))?;
    let total = wav.frames();
    if total == 0 {
        return Ok(());
    }
    let name = fs::file_name(path);
    if !quiet {
        println!(
            "\x1b[1m{name}\x1b[0m  {} Hz, {} bit, {}, {}",
            wav.rate,
            wav.bits,
            if wav.channels == 1 { "mono" } else { "stereo" },
            mmss(total as u64, wav.rate)
        );
    }
    // Doğrusal aradeğerlemeyle 48 kHz'e dönüştür (32.32 sabit nokta).
    let step = ((wav.rate as u64) << 32) / RATE as u64;
    let out_total = (total as u64 * RATE as u64 / wav.rate as u64) as usize;
    let mut pos: u64 = 0;
    let mut written = 0usize;
    let mut buf: Vec<[i16; 2]> = Vec::with_capacity(2048);
    let mut last_draw = 0u64;
    let show = !quiet && tty::is_tty(1);
    while written < out_total {
        buf.clear();
        while buf.len() < 2048 && written + buf.len() < out_total {
            let i = (pos >> 32) as usize;
            if i >= total {
                break;
            }
            let frac = ((pos >> 16) & 0xFFFF) as i32;
            let j = (i + 1).min(total - 1);
            let mut fr = [0i16; 2];
            for (ch, o) in fr.iter_mut().enumerate() {
                let a = wav.sample(i, ch);
                let b = wav.sample(j, ch);
                let v = a + (((b - a) * frac) >> 16);
                *o = ((v * gain) >> 8).clamp(-32768, 32767) as i16;
            }
            buf.push(fr);
            pos += step;
        }
        if buf.is_empty() {
            break;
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
        println!("\r  ✓ {} çalındı{:40}", mmss(out_total as u64, RATE), "");
    }
    Ok(())
}

fn main() -> i32 {
    let args = cli::parse("v");
    if args.help_requested() || args.free.is_empty() {
        cli::usage("play [-v SES] [-q] DOSYA.wav...\n  WAV dosyalarını çalar (PCM 8/16/24/32 bit, kayan nokta; her örnekleme hızı).\n  -v  bu çalma için ses düzeyi (0-100, varsayılan 100)\n  -q  sessiz: bilgi yazma");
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
