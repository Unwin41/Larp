//! Larp'ın PDF okuyucusu ana makinede; çizimi poppler'la karşılaştırmak için.
//! pdflarp çiz DOSYA SAYFA ÖLÇEK ÇIKTI.ppm | metin DOSYA [SAYFA] | bilgi DOSYA [PAROLA]
use larp_hosttest::pdf::{Doc, text};
use std::io::Write;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let data = std::fs::read(&a[1]).expect("dosya");
    let pass = std::env::var("PAROLA").unwrap_or_default();
    let doc = match Doc::open(data, pass.as_bytes()) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("açılamadı: {e:?}");
            std::process::exit(3);
        }
    };
    match a[0].as_str() {
        "çiz" => {
            for p in a[2].split(',') {
                let p: usize = p.parse().unwrap();
                if p > doc.pages.len() {
                    continue;
                }
                let t = std::time::Instant::now();
                let img = doc.render(p - 1, a[3].parse().unwrap(), None).unwrap();
                let mut out = format!("P6\n{} {}\n255\n", img.w, img.h).into_bytes();
                out.extend(img.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
                std::fs::File::create(a[4].replace('#', &p.to_string())).unwrap().write_all(&out).unwrap();
                println!("{p} {}", t.elapsed().as_millis());
            }
        }
        "metin" => {
            let only: Option<usize> = a.get(2).map(|s| s.parse().unwrap());
            for i in 0..doc.pages.len() {
                if only.is_none_or(|p| p == i + 1) {
                    println!("{}\x0c", text::plain(&text::lines(&doc.letters(i))));
                }
            }
        }
        _ => {
            println!("sayfa {}", doc.pages.len());
            for k in ["Title", "Author"] {
                println!("{k} {:?}", doc.info(k));
            }
            println!("boy {:?}", doc.size(0));
            for e in doc.outline() {
                println!("{}{} → {:?}", "  ".repeat(e.depth), e.title, e.to);
            }
            for l in doc.links(0) {
                println!("{l:?}");
            }
        }
    }
}
