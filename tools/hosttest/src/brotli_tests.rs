//! liblarp::brotli: python-brotli ile sıkıştırılmış veriler.

use crate::brotli::decompress_limit;
use crate::deflate::{Error, crc32};

fn dir() -> String {
    format!("{}/data/brotli", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn streams() {
    for l in std::fs::read_to_string(dir() + "/liste.txt").unwrap().lines() {
        let v: Vec<&str> = l.split(' ').collect();
        let d = std::fs::read(format!("{}/{}.br", dir(), v[0])).unwrap();
        let o = decompress_limit(&d, 1 << 20).unwrap_or_else(|e| panic!("{}: {e:?}", v[0]));
        assert_eq!((o.len().to_string(), format!("{:08x}", crc32(&o))), (v[1].into(), v[2].into()), "{}", v[0]);
    }
}

/// Google'ın sınama verileri (isteğe bağlı: BROTLI_VERI=.../tests/testdata)
#[test]
fn google_testdata() {
    let Ok(dir) = std::env::var("BROTLI_VERI") else { return };
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path().to_str().unwrap().to_owned();
        let Some((base, _)) = p.split_once(".compressed") else { continue };
        let o = decompress_limit(&std::fs::read(&p).unwrap(), 1 << 28).unwrap_or_else(|e| panic!("{p}: {e:?}"));
        assert!(o == std::fs::read(base).unwrap(), "{p}");
        n += 1;
    }
    assert!(n > 20);
}

/// Bozuk veri panik yaratmaz, sınır aşılmaz.
#[test]
fn damaged() {
    let d = std::fs::read(dir() + "/tr11.br").unwrap();
    assert_eq!(decompress_limit(&d, 5000), Err(Error::TooLarge));
    for n in 0..d.len() {
        assert!(decompress_limit(&d[..n], 1 << 20).is_err(), "{n} baytta kesik");
    }
    let mut rng = 0x1234_5678_9abc_def1u64;
    for name in ["tr11", "en5", "dar"] {
        let d = std::fs::read(format!("{}/{name}.br", dir())).unwrap();
        for _ in 0..4000 {
            let mut x = d.clone();
            for _ in 0..3 {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                let n = x.len();
                x[(rng >> 8) as usize % n.min(if rng & 1 == 0 { 40 } else { n })] ^= 1 << (rng & 7);
            }
            let _ = decompress_limit(&x, 1 << 20);
        }
    }
}
