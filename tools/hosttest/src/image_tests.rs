//! gui::image ve gui::jpeg: Pillow'un çözdüğü örneklerle karşılaştırma
//! (`data/images`, `tools/gen-image-vectors.py`). Kayıpsız biçimler birebir,
//! JPEG küçük bir ortalama hatayla eşleşmeli.

use crate::image::{self, Image};

fn samples() -> Vec<(String, Vec<u8>, usize, usize, Vec<u8>)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/data/images");
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e != "rgba"))
        .map(|p| {
            let stem = p.file_stem().unwrap().to_str().unwrap().to_string();
            let dims = stem.rsplit('-').next().unwrap();
            let (w, h) = dims.split_once('x').unwrap();
            let rgba = std::fs::read(p.with_extension("rgba")).unwrap();
            (stem.clone(), std::fs::read(&p).unwrap(), w.parse().unwrap(), h.parse().unwrap(), rgba)
        })
        .collect();
    v.sort();
    v
}

fn rgba_of(img: &Image) -> Vec<u8> {
    img.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect()
}

#[test]
fn decoders_match_pillow() {
    let all = samples();
    assert!(all.len() >= 30);
    for (name, data, w, h, want) in all {
        let img = image::decode(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((img.w as usize, img.h as usize), (w, h), "{name}");
        let got = rgba_of(&img);
        if name.starts_with("jpg") {
            let diffs: Vec<i32> = got.iter().zip(&want).map(|(a, b)| (*a as i32 - *b as i32).abs()).collect();
            let mean = diffs.iter().sum::<i32>() as f64 / diffs.len() as f64;
            let max = *diffs.iter().max().unwrap();
            println!("{name}: ortalama {mean:.2}, en çok {max}");
            assert!(mean < 0.5 && max <= 4, "{name}: ortalama fark {mean:.2}, en çok {max}");
        } else {
            let first = got.iter().zip(&want).position(|(a, b)| a != b);
            assert!(first.is_none(), "{name}: {} numaralı baytta fark ({} / {})", first.unwrap(), got[first.unwrap()], want[first.unwrap()]);
        }
    }
}

#[test]
fn png_encode_roundtrip() {
    for (name, data, ..) in samples() {
        let img = image::decode(&data).unwrap();
        let back = image::decode(&image::encode_png(&img)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((back.w, back.h), (img.w, img.h), "{name}");
        assert!(back.px == img.px, "{name}: pikseller farklı");
    }
}

#[test]
fn rejects_garbage_and_truncation() {
    assert!(image::decode(b"merhaba").is_err());
    for (name, data, ..) in samples() {
        // Kesik ya da bozuk dosya paniğe yol açmamalı
        for cut in [data.len() / 3, data.len() / 2, data.len() - 1] {
            let _ = image::decode(&data[..cut]);
        }
        let mut bad = data.clone();
        for i in (20..bad.len()).step_by(7) {
            bad[i] ^= 0x5a;
        }
        let _ = image::decode(&bad);
        let _ = name;
    }
}

#[test]
fn scaling() {
    let (k, b) = (0xff000000, 0xffffffff);
    let img = Image { w: 4, h: 2, px: vec![k, b, k, b, k, b, k, b] };
    let half = img.scaled(2, 1);
    assert!(half.px.iter().all(|p| (0x7e..=0x81).contains(&(p & 0xff)) && p >> 24 == 0xff), "{:x?}", half.px);
    assert_eq!(img.fit(2, 2), (2, 1));
    let c = img.cover(2, 2);
    assert_eq!((c.w, c.h, c.px.len()), (2, 2, 4));
    assert_eq!(img.scaled(8, 4).px.len(), 32);
}

#[test]
fn random_corruption_does_not_panic() {
    let fuzz_n: usize = std::env::var("fuzz_n").ok().and_then(|s| s.parse().ok()).unwrap_or(150);
    let mut seed = std::env::var("FUZZ_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0x1234_5678_9abc_def0u64);
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for (name, data, ..) in samples() {
        for _ in 0..fuzz_n {
            let mut d = data.clone();
            for _ in 0..1 + rnd() % 6 {
                let i = (rnd() as usize) % d.len();
                d[i] = rnd() as u8;
            }
            let r = std::panic::catch_unwind(|| image::decode(&d));
            assert!(r.is_ok(), "{name}: bozuk girdide panik");
        }
    }
}
