//! liblarp::gui::ttf: fontTools ile hesaplanan glif kutusu ve alanıyla
//! karşılaştırma (`tools/gen-font-vectors.py`).

use crate::ttf::Face;

fn face(name: &str) -> Face {
    let p = format!("{}/../../base/usr/share/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
    Face::parse(std::fs::read(p).unwrap()).expect("yazı tipi çözümlenemedi")
}

#[test]
fn glyphs_match_freetype() {
    let f = face("DejaVuSans.ttf");
    for line in include_str!("../data/font_vectors.txt").lines() {
        let v: Vec<i64> = line.split(' ').map(|x| x.parse().unwrap()).collect();
        let ch = char::from_u32(v[0] as u32).unwrap();
        let g = f.glyph_index(ch);
        assert_ne!(g, 0, "{ch}: glif yok");
        assert_eq!(f.advance(g) as i64, v[4], "{ch}: ilerleme");
        let b = f.render(g, 32.0, 0.0, 0.0);
        let ink: i64 = b.alpha.iter().map(|&a| a as i64).sum();
        // Kutu: bizimki bir piksel pay bırakır
        assert!((b.w as i64 - v[1]).abs() <= 2 && (b.h as i64 - v[2]).abs() <= 2, "{ch}: {}x{} / {}x{}", b.w, b.h, v[1], v[2]);
        let ratio = ink as f64 / v[3] as f64;
        assert!((0.98..1.02).contains(&ratio), "{ch}: mürekkep oranı {ratio:.3}");
    }
}

#[test]
fn turkish_and_kerning() {
    let f = face("DejaVuSans.ttf");
    for ch in "ğüşıöçĞÜŞİÖÇâ".chars() {
        assert_ne!(f.glyph_index(ch), 0, "{ch}");
        assert!(!f.render(f.glyph_index(ch), 16.0, 0.0, 0.0).alpha.is_empty());
    }
    assert_eq!(f.glyph_index('\u{4e00}'), 0);
    let b = face("DejaVuSans-Bold.ttf");
    let (r, bb) = (f.render(f.glyph_index('l'), 20.0, 0.0, 0.0), b.render(b.glyph_index('l'), 20.0, 0.0, 0.0));
    let ink = |x: &crate::ttf::Bitmap| x.alpha.iter().map(|&a| a as u32).sum::<u32>();
    assert!(ink(&bb) > ink(&r) * 5 / 4, "kalın daha koyu olmalı");
    // Eğik: kutu genişler
    let it = f.render(f.glyph_index('l'), 20.0, 0.2, 0.0);
    assert!(it.w > r.w);
}
