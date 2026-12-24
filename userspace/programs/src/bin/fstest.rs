//! /bin/fstest — bir dizinde dosya sistemi işlemlerini sınar (ör. FAT32 diski).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;

use larp::fs::{self, File};
use larp::{env, println};

larp::main!(main);

static mut FAILED: u32 = 0;

fn check(name: &str, ok: bool) {
    if ok {
        println!("  \x1b[32m[ OK ]\x1b[0m {name}");
    } else {
        println!("  \x1b[31m[HATA]\x1b[0m {name}");
        unsafe { FAILED += 1 };
    }
}

/// `path`'in bulunduğu dosya sisteminin türü (/proc/mounts'tan, en uzun önek).
fn fs_type(path: &str) -> alloc::string::String {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut best = (0, alloc::string::String::new());
    for l in mounts.lines() {
        let f: Vec<&str> = l.split(' ').collect();
        if f.len() < 3 {
            continue;
        }
        let m = f[1];
        let under = path == m || m == "/" || path.starts_with(&alloc::format!("{m}/"));
        if under && m.len() >= best.0 {
            best = (m.len(), alloc::string::String::from(f[2]));
        }
    }
    best.1
}

fn main() -> i32 {
    let dir = env::args().get(1).copied().unwrap_or("/tmp");
    println!("\x1b[1mDosya sistemi testi:\x1b[0m {dir}");
    let p = |n: &str| fs::join(dir, n);

    let base = p("larp-test");
    let _ = cleanup(&base);
    check("mkdir", fs::create_dir(&base).is_ok());
    let long = fs::join(&base, "Çok Uzun Bir Dosya Adı — Türkçe ğüşıöç.txt");
    let text = "Larp FAT32 testi: ğüşıöç ĞÜŞİÖÇ\n".repeat(50);
    check(
        "uzun adlı dosya yaz",
        fs::write(&long, text.as_bytes()).is_ok(),
    );
    check(
        "uzun adlı dosya oku",
        fs::read_to_string(&long)
            .map(|t| t == text)
            .unwrap_or(false),
    );
    // Yalnızca FAT büyük/küçük harf duyarsızdır.
    if fs_type(dir) == "fat32" {
        check(
            "büyük/küçük harf duyarsız arama",
            fs::exists(&fs::join(
                &base,
                "çok uzun bir dosya adı — türkçe ğüşıöç.TXT",
            )),
        );
    }
    let short = fs::join(&base, "kisa.txt");
    check(
        "kısa ad",
        fs::write(&short, b"abc").is_ok() && fs::read(&short).ok().as_deref() == Some(b"abc"),
    );

    // 1 MiB'lık desenli dosya (birçok küme)
    let big: Vec<u8> = (0..1024 * 1024u32)
        .map(|i| (i * 7 + i / 4096) as u8)
        .collect();
    let bigp = fs::join(&base, "buyuk.bin");
    check("1 MiB yaz", fs::write(&bigp, &big).is_ok());
    check(
        "1 MiB oku ve doğrula",
        fs::read(&bigp).map(|d| d == big).unwrap_or(false),
    );
    check(
        "boyut",
        fs::metadata(&bigp)
            .map(|s| s.size == big.len() as u64)
            .unwrap_or(false),
    );
    let f = File::open_with(&bigp, fs::flags::READ | fs::flags::WRITE).unwrap();
    check(
        "küçültme (truncate)",
        f.set_len(5000).is_ok() && f.stat().map(|s| s.size == 5000).unwrap_or(false),
    );
    let _ = f.seek(10_000, larp::abi::seek::SET);
    check("delikli yazma", f.write(b"son").is_ok());
    drop(f);
    let d = fs::read(&bigp).unwrap_or_default();
    check(
        "delik sıfırla dolu",
        d.len() == 10_003 && d[5000..10_000].iter().all(|&b| b == 0) && d[..5000] == big[..5000],
    );

    // Rastgele konumlara yazma, okuma ve kesme: bellekteki kopyayla karşılaştır
    // (sayfa sınırlarını aşan ve kısmi sayfa yazmaları, delikler, büyütme).
    check("rastgele yazma/okuma/kesme", random_ops(&fs::join(&base, "rastgele.bin")));

    // Çok sayıda dosya (dizin büyümesi)
    let many = fs::join(&base, "çok");
    let _ = fs::create_dir(&many);
    let mut ok = true;
    for i in 0..150 {
        ok &= fs::write(
            &fs::join(&many, &alloc::format!("dosya numarası {i}.txt")),
            alloc::format!("{i}").as_bytes(),
        )
        .is_ok();
    }
    check("150 dosya oluştur", ok);
    let list = fs::read_dir(&many).unwrap_or_default();
    check("150 dosya listele", list.len() == 150);
    check(
        "içerik doğru",
        fs::read_to_string(&fs::join(&many, "dosya numarası 77.txt"))
            .ok()
            .as_deref()
            == Some("77"),
    );

    // Yeniden adlandırma ve taşıma
    let sub = fs::join(&base, "alt dizin");
    let _ = fs::create_dir(&sub);
    let moved = fs::join(&sub, "taşındı.txt");
    check(
        "dizinler arası taşı",
        fs::rename(&short, &moved).is_ok() && !fs::exists(&short) && fs::exists(&moved),
    );
    let sub2 = fs::join(&base, "yeni ad");
    check(
        "dizin yeniden adlandır",
        fs::rename(&sub, &sub2).is_ok() && fs::exists(&fs::join(&sub2, "taşındı.txt")),
    );
    check(
        "boş olmayan dizini silme engeli",
        fs::remove(&sub2).is_err(),
    );

    // Temizlik
    check("temizlik", cleanup(&base).is_ok() && !fs::exists(&base));
    // Kalıcı bir dosya bırak (ana makineden doğrulamak için)
    let _ = fs::write(
        &p("larp'tan merhaba.txt"),
        "Bu dosyayı Larp yazdı.\n".as_bytes(),
    );
    fs::sync();

    let failed = unsafe { FAILED };
    if failed == 0 {
        println!("\x1b[1;32mTüm dosya sistemi testleri başarılı.\x1b[0m");
    } else {
        println!("\x1b[1;31m{failed} test başarısız.\x1b[0m");
    }
    failed as i32
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn read_all_at(f: &File, off: u64, buf: &mut [u8]) -> bool {
    if f.seek(off as i64, larp::abi::seek::SET).is_err() {
        return false;
    }
    let mut done = 0;
    while done < buf.len() {
        match f.read(&mut buf[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(_) => return false,
        }
    }
    done == buf.len()
}

fn random_ops(path: &str) -> bool {
    const MAX: u64 = 3 * 1024 * 1024;
    let Ok(f) = File::open_with(
        path,
        fs::flags::READ | fs::flags::WRITE | fs::flags::CREATE | fs::flags::TRUNCATE,
    ) else {
        return false;
    };
    let mut shadow: Vec<u8> = Vec::new();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for op in 0..400 {
        match rng.below(10) {
            0..=5 => {
                let off = rng.below(MAX);
                let big = rng.below(4) == 0;
                let len = 1 + rng.below(if big { 40_000 } else { 3000 });
                let data: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
                if f.seek(off as i64, larp::abi::seek::SET).is_err() || f.write_all(&data).is_err() {
                    println!("    yazma hatası (işlem {op})");
                    return false;
                }
                let end = (off + len) as usize;
                if shadow.len() < end {
                    shadow.resize(end, 0);
                }
                shadow[off as usize..end].copy_from_slice(&data);
            }
            6 => {
                let len = rng.below(shadow.len() as u64 + 8192);
                if f.set_len(len).is_err() {
                    println!("    kesme hatası (işlem {op})");
                    return false;
                }
                shadow.resize(len as usize, 0);
            }
            _ => {
                if shadow.is_empty() {
                    continue;
                }
                let off = rng.below(shadow.len() as u64);
                let len = (1 + rng.below(20_000)).min(shadow.len() as u64 - off) as usize;
                let mut buf = alloc::vec![0u8; len];
                if !read_all_at(&f, off, &mut buf) || buf[..] != shadow[off as usize..off as usize + len] {
                    println!("    okuma uyuşmazlığı (işlem {op}, konum {off}, uzunluk {len})");
                    return false;
                }
            }
        }
    }
    let ok = f.stat().map(|s| s.size == shadow.len() as u64).unwrap_or(false);
    drop(f);
    fs::sync();
    ok && fs::read(path).map(|d| d == shadow).unwrap_or(false)
}

fn cleanup(path: &str) -> larp::Result<()> {
    if fs::is_dir(path) {
        for e in fs::read_dir(path)? {
            cleanup(&fs::join(path, &e.name))?;
        }
    }
    fs::remove(path)
}
