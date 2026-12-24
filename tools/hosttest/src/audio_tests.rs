//! liblarp::audio: ffmpeg ile kodlanmış FLAC örnekleri birebir çözülmeli
//! (`data/audio`, `tools/gen-audio-vectors.py`).

use crate::audio::{self, Resampler};

fn samples() -> Vec<(String, Vec<u8>, Vec<i32>)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/data/audio");
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e != "raw"))
        .map(|p| {
            let raw = std::fs::read(p.with_extension("raw")).unwrap();
            let want = raw.chunks_exact(4).map(|b| i32::from_le_bytes(b.try_into().unwrap())).collect();
            (p.file_name().unwrap().to_str().unwrap().to_string(), std::fs::read(&p).unwrap(), want)
        })
        .collect();
    v.sort();
    v
}

/// Kaynak örneklerinden (kanal kanal, dosyanın bit derinliğinde) beklenen
/// 16 bit stereo çerçeveler: `audio` ilk iki kanalı verir, tek kanalı kopyalar.
fn stereo16(want: &[i32], channels: usize, bits: u32) -> Vec<audio::Frame> {
    let c = |v: i32| if bits >= 16 { (v >> (bits - 16)) as i16 } else { (v << (16 - bits)) as i16 };
    want.chunks_exact(channels).map(|f| [c(f[0]), c(f[1.min(channels - 1)])]).collect()
}

fn read_all(t: &mut audio::Track) -> Result<Vec<audio::Frame>, &'static str> {
    let mut out = Vec::new();
    while t.read(&mut out, 4096)? > 0 {}
    Ok(out)
}

#[test]
fn decoders_are_lossless() {
    let all = samples();
    assert!(all.len() >= 15);
    for (name, data, want) in all {
        let mut t = audio::open(data).unwrap_or_else(|e| panic!("{name}: {e}"));
        let want = stereo16(&want, t.channels as usize, t.bits as u32);
        let got = read_all(&mut t).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(got.len(), want.len(), "{name}: çerçeve sayısı");
        assert_eq!(t.total_frames as usize, want.len(), "{name}: başlıktaki çerçeve sayısı");
        let first = got.iter().zip(&want).position(|(a, b)| a != b);
        assert!(first.is_none(), "{name}: {} numaralı çerçevede fark", first.unwrap());
    }
}

#[test]
fn seek_and_corruption() {
    for (name, data, want) in samples() {
        let mut t = audio::open(data.clone()).unwrap();
        let want = stereo16(&want, t.channels as usize, t.bits as u32);
        let at = t.total_frames / 2;
        t.seek(at).unwrap_or_else(|e| panic!("{name}: atlama: {e}"));
        assert_eq!(t.position(), at, "{name}: atlama konumu");
        let rest = read_all(&mut t).unwrap_or_else(|e| panic!("{name}: atlamadan sonra: {e}"));
        assert!(rest == want[at as usize..], "{name}: atlamadan sonra farklı örnekler");
        // Bozuk veri paniğe yol açmamalı
        let mut seed = 99u64;
        for _ in 0..40 {
            let mut d = data.clone();
            for _ in 0..4 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let i = (seed >> 33) as usize % d.len();
                d[i] ^= (seed >> 20) as u8 | 1;
            }
            let r = std::panic::catch_unwind(|| {
                if let Ok(mut t) = audio::open(d) {
                    let mut out = Vec::new();
                    while out.len() < 1 << 20 && matches!(t.read(&mut out, 4096), Ok(n) if n > 0) {}
                }
            });
            assert!(r.is_ok(), "{name}: bozuk girdide panik");
        }
    }
}

#[test]
fn resampler_keeps_duration() {
    let mut r = Resampler::new(44100, 48000);
    let mut out = Vec::new();
    // Bloklara bölünmüş bir saniyelik yumuşak rampa
    let ramp: Vec<audio::Frame> = (0..44100).map(|i| [(i / 4) as i16; 2]).collect();
    for chunk in ramp.chunks(4096) {
        r.process(chunk, &mut out);
    }
    assert!((out.len() as i64 - 48000).abs() <= 2, "{}", out.len());
    // Blok sınırlarında sıçrama ya da geri gitme yok
    for w in out.windows(2) {
        let d = w[1][0] as i32 - w[0][0] as i32;
        assert!((0..=1).contains(&d), "sıçrama: {} → {}", w[0][0], w[1][0]);
    }
}

#[test]
fn shipped_music_decodes() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../base/home/larp/Müzik");
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let mut t = audio::open(std::fs::read(&p).unwrap()).unwrap();
        let n = read_all(&mut t).unwrap_or_else(|e| panic!("{p:?}: {e}")).len();
        assert_eq!(n as u64, t.total_frames, "{p:?}");
    }
}
