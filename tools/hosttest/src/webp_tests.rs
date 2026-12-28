//! gui::webp: libwebp'nin çözdüğü örneklerle bayt bayt karşılaştırma
//! (`data/webp`, `tools/gen-webp-vectors.py`).

use crate::image;
use crate::webp;

fn check(dir: &str) -> usize {
    let mut n = 0;
    for p in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e != "rgba")) {
        let name = p.file_stem().unwrap().to_str().unwrap().to_string();
        let data = std::fs::read(&p).unwrap();
        let want = std::fs::read(p.with_extension("rgba")).unwrap();
        let first = image::decode(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        let frames: Vec<_> = image::frames(&data).unwrap().frames.into_iter().map(|f| f.0).collect();
        assert!(first.px == frames[0].px);
        assert_eq!(frames.iter().map(|f| f.px.len() * 4).sum::<usize>(), want.len(), "{name}");
        let got = frames.iter().flat_map(|f| f.px.iter());
        for (i, (g, w)) in got.zip(want.as_chunks::<4>().0).enumerate() {
            let w = u32::from_be_bytes([w[3], w[0], w[1], w[2]]);
            // Tam saydam pikselin rengi görünmez, animasyonda da belirsizdir
            assert!(*g == w || g >> 24 == 0 && w >> 24 == 0, "{name}: {}. piksel ({}, {}) {g:08x} değil {w:08x}", i, i % first.w as usize, i / first.w as usize);
        }
        n += 1;
    }
    n
}

#[test]
fn webp_matches_libwebp() {
    assert!(check(concat!(env!("CARGO_MANIFEST_DIR"), "/data/webp")) >= 15);
    if let Ok(d) = std::env::var("WEBP_VERI") {
        println!("{} ek örnek", check(&d));
    }
}

#[test]
fn webp_animation() {
    let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/data/webp/oynar-30x24.webp")).unwrap();
    let a = webp::animation(&data, 100).unwrap().unwrap();
    assert_eq!(a.loops, 3);
    assert_eq!(a.frames.iter().map(|f| f.1).collect::<Vec<_>>(), [40, 80, 120, 160]);
    for d in 1..4 {
        let data = std::fs::read(format!("{}/data/webp/gif{d}-30x24.gif", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let g = image::frames(&data).unwrap();
        assert_eq!((g.loops, g.frames.iter().map(|f| f.1).collect::<Vec<_>>()), (3, vec![40, 80, 120, 160]));
    }
    assert_eq!(webp::animation(&data, 2).unwrap().unwrap().frames.len(), 2);
}

/// Bozuk ve kesik veri hata verir ya da çözülür, ama çökmez.
#[test]
fn webp_survives_damage() {
    let mut seed = 7u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for p in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/data/webp")).unwrap().map(|e| e.unwrap().path()) {
        if p.extension().is_none_or(|e| e == "rgba") {
            continue;
        }
        let data = std::fs::read(&p).unwrap();
        for i in 0..data.len() {
            let _ = image::decode(&data[..i]);
        }
        for _ in 0..1500 {
            let mut d = data.clone();
            for _ in 0..1 + rnd() % 4 {
                let at = rnd() % d.len();
                // Boyutu büyüten başlık bozulmaları denemeyi yavaşlatır
                if !(20..32).contains(&at) {
                    d[at] = rnd() as u8;
                }
            }
            let _ = image::decode(&d);
            let _ = image::frames(&d);
        }
    }
}
