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

#[test]
fn decoders_are_lossless() {
    let all = samples();
    assert!(all.len() >= 15);
    for (name, data, want) in all {
        let mut src = audio::open(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        let info = src.info();
        let mut got = Vec::new();
        while let Some(b) = src.next_block() {
            got.extend(b.unwrap_or_else(|e| panic!("{name}: {e}")));
        }
        assert_eq!(got.len(), want.len(), "{name}: örnek sayısı");
        assert_eq!(info.frames as usize * info.channels, want.len(), "{name}: STREAMINFO çerçeve sayısı");
        let first = got.iter().zip(&want).position(|(a, b)| a != b);
        assert!(first.is_none(), "{name}: {} numaralı örnekte fark", first.unwrap());
    }
}

#[test]
fn seek_and_corruption() {
    for (name, data, _) in samples() {
        let mut src = audio::open(&data).unwrap();
        let total = src.info().frames;
        let at = src.seek(0.5);
        assert!(at > total / 4 && at <= total, "{name}: atlama {at}/{total}");
        let nb = src.next_block();
        assert!(nb.as_ref().is_some_and(|b| b.is_ok()), "{name}: atlamadan sonra çözülemedi ({at}/{total}): {:?}", nb.map(|b| b.map(|v| v.len())));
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
                if let Ok(mut s) = audio::open(&d) {
                    let mut n = 0;
                    while let Some(b) = s.next_block() {
                        if b.is_err() || n > 10_000 {
                            break;
                        }
                        n += 1;
                    }
                }
            });
            assert!(r.is_ok(), "{name}: bozuk girdide panik");
        }
    }
}

#[test]
fn resampler_keeps_duration() {
    let info = audio::Info { rate: 44100, channels: 1, bits: 16, frames: 44100 };
    let mut r = Resampler::new(44100, 48000);
    let mut out = Vec::new();
    // Bloklara bölünmüş bir saniyelik yumuşak rampa
    let ramp: Vec<i32> = (0..44100).map(|i| i / 4).collect();
    for chunk in ramp.chunks(4096) {
        r.process(chunk, &info, 256, &mut out);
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
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../base/usr/share/muzik");
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let data = std::fs::read(&p).unwrap();
        let mut src = audio::open(&data).unwrap();
        let info = src.info();
        let mut n = 0;
        while let Some(b) = src.next_block() {
            n += b.unwrap_or_else(|e| panic!("{p:?}: {e}")).len();
        }
        assert_eq!(n as u64, info.frames * info.channels as u64, "{p:?}");
    }
}

