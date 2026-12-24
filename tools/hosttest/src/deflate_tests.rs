//! liblarp::deflate: zlib/gzip (python3 ile üretilmiş) açma, gidiş-dönüş ve
//! python3 zlib ile çapraz denetim.

use crate::deflate::*;

fn h(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn vectors(kind: &str) -> Vec<std::collections::HashMap<String, String>> {
    include_str!("../data/crypto_vectors.txt")
        .lines()
        .filter(|l| l.starts_with(&format!("{kind} ")))
        .map(|l| l.split_whitespace().skip(1).map(|kv| {
            let (k, v) = kv.split_once('=').unwrap();
            (k.to_string(), v.to_string())
        }).collect())
        .collect()
}

#[test]
fn checksums() {
    assert_eq!(crc32(b"123456789"), 0xcbf43926);
    assert_eq!(adler32(b"Wikipedia"), 0x11e60398);
}

#[test]
fn inflate_python_streams() {
    let mut n = 0;
    for v in vectors("zlib") {
        assert_eq!(zlib_decompress(&h(&v["z"])).unwrap(), h(&v["data"]), "zlib seviye {}", v["level"]);
        n += 1;
    }
    for v in vectors("gzip") {
        assert_eq!(gunzip(&h(&v["z"])).unwrap(), h(&v["data"]));
        n += 1;
    }
    assert_eq!(n, 30);
}

fn samples() -> Vec<Vec<u8>> {
    let mut s: Vec<Vec<u8>> = vec![vec![], b"x".to_vec(), b"abcabcabcabc".to_vec()];
    s.push((0..70000u32).map(|i| (i * 7 + i / 13) as u8).collect());
    s.push(std::fs::read("/etc/ssl/certs/ca-certificates.crt").unwrap_or_else(|_| b"yedek".repeat(9000)));
    let mut x = 12345u32;
    s.push((0..20000).map(|_| { x = x.wrapping_mul(1103515245).wrapping_add(12345); (x >> 16) as u8 }).collect());
    s.push(vec![0u8; 200000]);
    s
}

#[test]
fn round_trip_all_levels() {
    for d in samples() {
        for lvl in [0, 1, 6, 9] {
            let z = zlib_compress(&d, lvl);
            assert_eq!(zlib_decompress(&z).unwrap(), d, "seviye {lvl}, {} bayt", d.len());
            let g = gzip(&d, lvl, Some("a.txt"), 0);
            assert_eq!(gunzip(&g).unwrap(), d);
            assert_eq!(gzip_name(&g).as_deref(), Some("a.txt"));
        }
    }
    // Sıkıştırma gerçekten küçültüyor
    let text = b"Larp isletim sistemi ".repeat(1000);
    assert!(zlib_compress(&text, 6).len() < text.len() / 20);
}

#[test]
fn python_reads_our_output() {
    let Ok(_) = std::process::Command::new("python3").arg("--version").output() else { return };
    for (i, d) in samples().iter().enumerate() {
        let path = std::env::temp_dir().join(format!("larp-deflate-{}-{i}.gz", std::process::id()));
        std::fs::write(&path, gzip(d, 9, None, 0)).unwrap();
        let out = std::process::Command::new("python3")
            .args(["-c", "import gzip,sys;sys.stdout.buffer.write(gzip.open(sys.argv[1]).read())"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(out.status.success(), "python gzip okuyamadı: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(&out.stdout, d);
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn corrupt_input_is_rejected() {
    let d = b"hello hello hello hello".repeat(50);
    let mut z = zlib_compress(&d, 6);
    let n = z.len();
    z[n - 1] ^= 1;
    assert_eq!(zlib_decompress(&z), Err(Error::Checksum));
    let g = gzip(&d, 6, None, 0);
    assert!(gunzip(&g[..g.len() / 2]).is_err());
    assert_eq!(gunzip(b"not gzip at all...."), Err(Error::BadHeader));
    // Bomba sınırı
    let big = zlib_compress(&vec![0u8; 1 << 20], 9);
    assert_eq!(zlib_decompress_limit(&big, 1000), Err(Error::TooLarge));
    assert_eq!(zlib_decompress_limit(&big, 1 << 20).unwrap().len(), 1 << 20);
    // gzip: sınır, art arda eklenmiş üyelerin toplamına uygulanır
    let mut two = gzip(&[7; 1000], 6, None, 0);
    two.extend(gzip(&[8; 1000], 6, None, 0));
    assert_eq!(gunzip_limit(&two, 2000).unwrap().len(), 2000);
    assert_eq!(gunzip_limit(&two, 1999), Err(Error::TooLarge));
}
