//! /bin/resim — resim bilgisi ve PNG'ye dönüştürme (`larp::image`).
//!
//!   resim DOSYA...                      biçim ve boyut
//!   resim -o ÇIKTI.png [-b GxY] GİRDİ   PNG'ye dönüştür (-b: kutuya sığdır)

#![no_std]
#![no_main]

use larp::image;
use larp::{cli, fs};

larp::main!(main);

fn kind(d: &[u8]) -> &'static str {
    if d.starts_with(&image::png::SIGNATURE) {
        "PNG"
    } else if d.starts_with(&[0xff, 0xd8]) {
        "JPEG"
    } else if d.starts_with(b"BM") {
        "BMP"
    } else {
        "?"
    }
}

fn main() -> i32 {
    let a = cli::parse("ob");
    if a.help_requested() || a.free.is_empty() || (a.value('o').is_some() && a.free.len() != 1) {
        cli::usage("resim DOSYA... | resim -o ÇIKTI.png [-b GENxYÜK] GİRDİ\n  PNG, JPEG (temel ve aşamalı) ve BMP okur; -o ile PNG yazar, -b ile oranı koruyarak küçültür.");
        return 2;
    }
    let mut status = 0;
    for f in &a.free {
        let data = fs::read(f).unwrap_or_else(|e| cli::fail(larp::format!("{f}: {}", e.describe())));
        let img = match image::decode(&data) {
            Ok(i) => i,
            Err(e) => {
                larp::eprintln!("resim: {f}: {e}");
                status = 1;
                continue;
            }
        };
        let Some(out) = a.value('o') else {
            larp::println!("{f}: {} {}x{}", kind(&data), img.width, img.height);
            continue;
        };
        let img = match a.value('b') {
            Some(b) => {
                let (w, h) = b
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse::<usize>().ok()?, h.parse::<usize>().ok()?)))
                    .filter(|&(w, h)| w > 0 && h > 0)
                    .unwrap_or_else(|| cli::fail("-b GENxYÜK bekleniyordu (ör. 640x480)"));
                let (fw, fh) = img.fit(w, h);
                if (fw, fh) == (img.width, img.height) { img } else { img.scaled(fw, fh) }
            }
            None => img,
        };
        if let Err(e) = fs::write(out, &image::png::encode(&img)) {
            cli::fail(larp::format!("{out}: {}", e.describe()));
        }
    }
    status
}
