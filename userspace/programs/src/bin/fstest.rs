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

fn cleanup(path: &str) -> larp::Result<()> {
    if fs::is_dir(path) {
        for e in fs::read_dir(path)? {
            cleanup(&fs::join(path, &e.name))?;
        }
    }
    fs::remove(path)
}
