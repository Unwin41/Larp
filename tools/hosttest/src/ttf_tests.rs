//! gui::ttf: fontTools ile hesaplanan glif kutusu ve alanıyla
//! karşılaştırma (`tools/gen-font-vectors.py`).

use crate::ttf::{Bitmap, Face, rasterize};

fn face(name: &str) -> Face {
    let p = format!("{}/data/fonts/{name}", env!("CARGO_MANIFEST_DIR"));
    Face::parse(std::fs::read(p).unwrap()).expect("yazı tipi çözümlenemedi")
}

/// Gama düzeltmesi olmadan çizer (kaplama = alan)
fn render(f: &Face, gid: u16, px: f32, slant: f32) -> Bitmap {
    let linear: [u8; 256] = std::array::from_fn(|i| i as u8);
    rasterize(f, gid, px, 0.0, slant, &linear).expect("glif çizilemedi")
}

/// Boyalı piksellerin kutusu (genişlik, yükseklik)
fn inked(b: &Bitmap) -> (i64, i64) {
    let on: Vec<(i64, i64)> = (0..b.data.len()).filter(|&i| b.data[i] > 0).map(|i| ((i as i32 % b.w) as i64, (i as i32 / b.w) as i64)).collect();
    let span = |v: Vec<i64>| v.iter().max().unwrap() - v.iter().min().unwrap() + 1;
    (span(on.iter().map(|p| p.0).collect()), span(on.iter().map(|p| p.1).collect()))
}

#[test]
fn glyphs_match_freetype() {
    let mut f = face("DejaVuSans.ttf");
    for line in include_str!("../data/font_vectors.txt").lines() {
        let v: Vec<i64> = line.split(' ').map(|x| x.parse().unwrap()).collect();
        let ch = char::from_u32(v[0] as u32).unwrap();
        let g = f.glyph_id(ch);
        assert_ne!(g, 0, "{ch}: glif yok");
        assert_eq!(f.advance(g) as i64, v[4], "{ch}: ilerleme");
        let b = render(&f, g, 32.0, 0.0);
        let ink: i64 = b.data.iter().map(|&a| a as i64).sum();
        // Kutu: çizici kenarlarda boş pay bırakır; boyalı kısmı ölç
        let (w, h) = inked(&b);
        assert!((w - v[1]).abs() <= 1 && (h - v[2]).abs() <= 1, "{ch}: {w}x{h} / {}x{}", v[1], v[2]);
        let ratio = ink as f64 / v[3] as f64;
        assert!((0.98..1.02).contains(&ratio), "{ch}: mürekkep oranı {ratio:.3}");
    }
}

#[test]
fn turkish_and_kerning() {
    let mut f = face("DejaVuSans.ttf");
    for ch in "ğüşıöçĞÜŞİÖÇâ".chars() {
        assert_ne!(f.glyph_id(ch), 0, "{ch}");
        let g = f.glyph_id(ch);
        assert!(!render(&f, g, 16.0, 0.0).data.is_empty());
    }
    assert_eq!(f.glyph_id('\u{4e00}'), 0);
    let mut b = face("DejaVuSans-Bold.ttf");
    let (gl, bl) = (f.glyph_id('l'), b.glyph_id('l'));
    let (r, bb) = (render(&f, gl, 20.0, 0.0), render(&b, bl, 20.0, 0.0));
    let ink = |x: &Bitmap| x.data.iter().map(|&a| a as u32).sum::<u32>();
    assert!(ink(&bb) > ink(&r) * 5 / 4, "kalın daha koyu olmalı");
    // Eğik: kutu genişler
    let it = render(&f, gl, 20.0, 0.2);
    assert!(it.w > r.w);
}

fn small(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/data/woff/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// WOFF ve WOFF2 (dönüştürülmüş ve düz tablolarla) TTF ile aynı glifleri verir.
#[test]
fn woff_is_the_same_font() {
    let mut a = Face::parse(small("kucuk.ttf")).unwrap();
    for name in ["kucuk.woff", "kucuk.woff2", "hmtx.woff2", "duz.woff2"] {
        let mut b = Face::parse(small(name)).unwrap_or_else(|| panic!("{name}"));
        assert_eq!((a.ascent, a.descent, a.line_gap), (b.ascent, b.descent, b.line_gap), "{name}");
        for ch in "AVTo.fiflçğİşé 0189▲".chars() {
            let g = a.glyph_id(ch);
            assert_ne!(g, 0, "{ch}");
            assert_eq!(g, b.glyph_id(ch), "{name} {ch}");
            assert_eq!(a.advance(g), b.advance(g), "{name} {ch}");
            assert_eq!(a.contours(g), b.contours(g), "{name} {ch}");
        }
        let (x, y) = (a.glyph_id('A'), a.glyph_id('V'));
        assert!(b.kern(x, y) < 0.0 && a.kern(x, y) == b.kern(x, y), "{name}");
        let (f, i) = (a.glyph_id('f'), a.glyph_id('i'));
        let l = b.ligature(f, &[i]);
        assert!(l.is_some_and(|l| l.0 != f && l.1 == 1), "{name} {l:?}");
        assert_eq!(a.ligature(f, &[i]), l);
        assert!(b.joins(f) && !b.joins(x));
    }
}

#[test]
fn broken_fonts_do_not_panic() {
    let mut seed = 99u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for name in ["kucuk.ttf", "kucuk.woff", "kucuk.woff2", "duz.woff2"] {
        let data = small(name);
        for i in 0..1500 {
            let mut d = data.clone();
            if i % 3 == 0 {
                d.truncate(rnd() % data.len());
            }
            for _ in 0..rnd() % 4 {
                // Bozulmaların yarısı başlıklarda
                let at = rnd() % if i & 1 == 0 { 200 } else { d.len().max(1) };
                if let Some(b) = d.get_mut(at) {
                    *b = rnd() as u8;
                }
            }
            let Some(mut f) = Face::parse(d) else { continue };
            for ch in "AVfiğ▲".chars() {
                let g = f.glyph_id(ch);
                f.advance(g);
                f.contours(g);
                f.kern(g, g);
                f.ligature(g, &[g, 5]);
            }
        }
    }
}
