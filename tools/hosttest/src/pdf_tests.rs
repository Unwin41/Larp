//! gui::pdf: örnek belgeler (`data/pdf`, `tools/gen-pdf-vectors.py`) poppler'ın
//! çizdiği sayfalarla karşılaştırılır; metin, arama, bağlantılar, içindekiler,
//! şifreleme ve bozuk dosyalar denenir.

use crate::image::{self, Image};
use crate::pdf::{Doc, Fail, Target, text};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/data/pdf/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn open(name: &str) -> Doc {
    Doc::open(data(name), b"").unwrap()
}

fn rgb(p: u32) -> [i32; 3] {
    [16, 8, 0].map(|s| (p >> s & 255) as i32)
}

/// Kanal başına ortalama fark
fn apart(a: &Image, b: &Image) -> f64 {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let sum: i64 = a.px.iter().zip(&b.px).map(|(a, b)| rgb(*a).iter().zip(rgb(*b)).map(|(a, b)| (a - b).abs() as i64).sum::<i64>()).sum();
    sum as f64 / a.px.len() as f64 / 3.0
}

fn cut(img: &Image, x: i32, y: i32, w: i32, h: i32) -> Image {
    let mut out = Image::new(w, h, 0);
    for r in 0..h {
        for c in 0..w {
            out.px[(r * w + c) as usize] = img.px[((y + r) * img.w + x + c) as usize];
        }
    }
    out
}

#[test]
fn pages_match_poppler() {
    // Yumuşak kenarlar ve resimlerin bir piksellik yuvarlaması dışında aynı olmalı
    for (name, most) in [("belge", 2.5), ("resimler", 9.0)] {
        let d = open(&format!("{name}.pdf"));
        for i in 0..d.pages.len() {
            let want = image::decode(&data(&format!("{name}-{}.png", i + 1))).unwrap();
            let got = d.render(i, 1.0, None).unwrap();
            let diff = apart(&got, &want);
            assert!(diff < most, "{name} sayfa {}: fark {diff:.2}", i + 1);
        }
    }
}

#[test]
fn image_filters_agree() {
    // Aynı resim beş ayrı biçimde gömülü; `render` sırasıyla ızgaraya çizilir
    let page = open("resimler.pdf").render(0, 1.0, None).unwrap();
    let at = |i: i32, h: i32| cut(&page, 21 + i % 3 * 130, 300 - 200 + i / 3 * 95 - h + 1, 108, h - 2);
    let (jpeg, j2k, j2k_lossy) = (at(0, 80), at(1, 80), at(2, 80));
    assert!(apart(&jpeg, &j2k) < 5.0, "JPEG ile JPEG 2000: {}", apart(&jpeg, &j2k));
    assert!(apart(&j2k, &j2k_lossy) < 4.0, "kayıplı JPEG 2000: {}", apart(&j2k, &j2k_lossy));
    let (fax, jbig) = (at(3, 85), at(4, 85));
    let turned = fax.px.iter().zip(&jbig.px).map(|(a, b)| rgb(*a).iter().zip(rgb(*b)).map(|(a, b)| (255 - a - b).abs()).max().unwrap()).max().unwrap();
    assert!(turned <= 2, "CCITT ile JBIG2 birbirinin tersi olmalı: {turned}");
    // Maske ortada bütünüyle saydam: zemin görünür
    let ground = rgb(at(5, 80).px[39 * 108 + 54]);
    assert!(ground[0] > 205 && ground[2] > 225, "maske: {ground:?}");
}

#[test]
fn text_links_and_outline() {
    let d = open("belge.pdf");
    assert_eq!(d.info("Title").as_deref(), Some("Larp örnek belgesi"));
    let lines = text::lines(&d.letters(0));
    let t = text::plain(&lines);
    for s in ["Şırıl şırıl İğde ağacı", "Helvetica: The quick brown fox (1234)", "Courier: fn main() {}", "Times: jumps over the lazy dog"] {
        assert!(t.contains(s), "{s:?} yok:\n{t}");
    }
    assert!(text::plain(&text::lines(&d.letters(2))).contains("Bu sayfa yan duruyor: ğüşıöç"));
    assert_eq!(d.size(2), (420.0, 300.0));

    let links = d.links(0);
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].to, Target::Web("https://github.com/Unwin41/Larp".into()));
    assert!(matches!(links[1].to, Target::Page(2, _)));
    // Alanlar sayfanın üstünden ölçülür
    assert!((links[0].area[1] - 216.0).abs() < 1.0, "{:?}", links[0].area);

    let o: Vec<_> = d.outline().into_iter().map(|e| (e.title, e.depth, e.to)).collect();
    assert_eq!(o.iter().map(|e| (e.0.as_str(), e.1)).collect::<Vec<_>>(), [("Giriş", 0), ("Çizimler", 0), ("Yan sayfa", 1)]);
    assert!(matches!(o[1].2, Some(Target::Page(1, _))));
}

#[test]
fn searching() {
    let lines = text::lines(&open("belge.pdf").letters(0));
    let all: Vec<_> = lines.iter().flat_map(|l| &l.glyphs).collect();
    let find = |s: &str| -> Vec<String> { text::search(&lines, &text::fold(s)).into_iter().map(|(a, b)| all[a..b].iter().map(|g| g.text.as_str()).collect()).collect() };
    // Büyük/küçük harf ve ı/i ayrımı gözetilmez
    assert_eq!(find("ŞIRIL"), ["Şırıl", "şırıl"]);
    assert_eq!(find("iğde"), ["İğde"]);
    // Tireyle bölünmüş sözcük ve satır sonu
    assert_eq!(find("bulunabilmelidir"), ["bu-lunabilmelidir"]);
    assert_eq!(find("bir satır ikiye").len(), 1);
    assert!(find("zürafa").is_empty() && find("").is_empty());
}

#[test]
fn passwords() {
    let want = text::plain(&text::lines(&open("belge.pdf").letters(0)));
    for kind in ["rc4", "aes128", "aes256"] {
        let d = data(&format!("parola-{kind}.pdf"));
        assert!(matches!(Doc::open(d.clone(), b""), Err(Fail::Password)), "{kind}");
        assert!(matches!(Doc::open(d.clone(), b"yanlis"), Err(Fail::Password)), "{kind}");
        for p in [&b"larp"[..], b"sahip"] {
            let doc = Doc::open(d.clone(), p).unwrap_or_else(|e| panic!("{kind}: {e:?}"));
            assert_eq!(text::plain(&text::lines(&doc.letters(0))), want, "{kind}");
        }
    }
}

#[test]
fn cancelled_render_stops() {
    assert!(open("belge.pdf").render(1, 1.0, Some(&|| true)).is_none());
}

#[test]
fn damaged_files() {
    // Çapraz başvuru tablosu yok: nesneler taranarak bulunur
    let whole = data("belge.pdf");
    let x = whole.windows(5).rposition(|w| w == b"xref\n").unwrap();
    let mut d = whole[..x].to_vec();
    d.extend(b"trailer\n<< /Root 9 9 R >>\n");
    assert_eq!(Doc::open(d, b"").unwrap().pages.len(), 3);
    for junk in [&b""[..], b"%PDF-", b"%PDF-1.7\ntrailer<</Root 1 0 R>>", b"merhaba"] {
        assert!(Doc::open(junk.to_vec(), b"").is_err());
    }
    // Rastgele bozulmuş dosyalar ne çökmeli ne de takılmalı
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 20) as usize % n
    };
    for name in ["belge.pdf", "resimler.pdf", "parola-aes256.pdf"] {
        let whole = data(name);
        for round in 0..150 {
            let mut d = whole.clone();
            for _ in 0..1 + next(12) {
                let i = next(d.len());
                d[i] = next(256) as u8;
            }
            if round % 5 == 0 {
                d.truncate(next(whole.len()));
            }
            if let Ok(doc) = Doc::open(d, b"larp") {
                for i in 0..doc.pages.len().min(3) {
                    let (w, h) = doc.size(i);
                    let _ = doc.render(i, (200.0 / w.max(h)).min(1.0), None);
                    let _ = text::plain(&text::lines(&doc.letters(i)));
                    let _ = doc.links(i);
                }
                doc.outline();
            }
        }
    }
}
