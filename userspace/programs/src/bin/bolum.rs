//! /bin/bolum — bölüm tablosu aracı (GPT).
//!
//!   bolum                         diskleri listeler
//!   bolum vda                     bölüm tablosunu gösterir
//!   bolum vda gpt                 yeni, boş GPT oluşturur (her şeyi siler)
//!   bolum vda ekle 512M efi [ad]  ilk boş alana bölüm ekler (boyut: 64M, 2G, kalan)
//!   bolum vda sil 2               bölümü siler
//!
//! Değişiklikten sonra çekirdeğe tablo yeniden okutulur.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use larp::disk::{self, Gpt, SECTOR};
use larp::system::Bytes;
use larp::{cli, env, fs, io, print, println};

larp::main!(main);

fn usage() -> i32 {
    cli::usage(
        "[disk [gpt | ekle <boyut|kalan> <tür> [ad] | sil <n>]]\n  türler: efi, linux, veri, takas, bios\n  ör: bolum vda ekle 64M efi && bolum vda ekle kalan linux",
    );
    1
}

fn parse_size(s: &str) -> Option<Option<u64>> {
    if s == "kalan" || s == "hepsi" {
        return Some(None);
    }
    let (num, mul) = match s.as_bytes().last()? {
        b'K' | b'k' => (&s[..s.len() - 1], 1u64 << 10),
        b'M' | b'm' => (&s[..s.len() - 1], 1 << 20),
        b'G' | b'g' => (&s[..s.len() - 1], 1 << 30),
        b'T' | b't' => (&s[..s.len() - 1], 1 << 40),
        _ => (s, 1),
    };
    let n: u64 = num.parse().ok()?;
    Some(Some(n.checked_mul(mul)?))
}

fn confirm(msg: &str) -> bool {
    print!("{msg} Devam edilsin mi? (evet/hayır) ");
    io::read_line().is_some_and(|a| a.trim() == "evet")
}

fn list_disks() -> i32 {
    let disks = fs::read_to_string("/proc/disks").unwrap_or_default();
    println!("\x1b[1m{:<10} {:>10}  {}\x1b[0m", "DİSK", "BOYUT", "TABLO");
    for l in disks.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 4 || f[3] != "disk" {
            continue;
        }
        let table = match fs::File::open(&larp::format!("/dev/{}", f[0])) {
            Ok(dev) => match Gpt::read(&dev) {
                Ok(Some(g)) => larp::format!("GPT, {} bölüm", g.parts.len()),
                _ => {
                    let mut mbr = [0u8; 512];
                    if disk::pread(&dev, 0, &mut mbr).is_ok() && mbr[510] == 0x55 && mbr[511] == 0xAA {
                        String::from("MBR (yalnızca okunur)")
                    } else {
                        String::from("yok")
                    }
                }
            },
            Err(e) if e.0 == larp::abi::errno::EACCES => String::from("? (kök yetkisi gerekir)"),
            Err(_) => String::from("?"),
        };
        println!("{:<10} {:>10}  {table}", f[0], larp::format!("{} {}", f[1], f[2]));
    }
    0
}

fn show(name: &str, g: &Gpt) {
    println!(
        "\x1b[1m{name}\x1b[0m: GPT, {} ({} sektör), disk GUID {}",
        Bytes(g.sectors * SECTOR),
        g.sectors,
        disk::guid_to_string(&g.disk_guid)
    );
    if g.parts.is_empty() {
        println!("  (bölüm yok)");
    } else {
        println!(
            "\x1b[1m  {:<12} {:>10} {:>10}  {:<20} {:<12} {}\x1b[0m",
            "AYGIT", "BAŞLANGIÇ", "BOYUT", "TÜR", "AD", "PARTUUID"
        );
    }
    for p in &g.parts {
        println!(
            "  {:<12} {:>10} {:>10}  {:<20} {:<12} {}",
            disk::part_name(name, p.index),
            p.first,
            larp::format!("{}", Bytes(p.size())),
            disk::type_name(&p.type_guid),
            p.name,
            disk::guid_to_string(&p.uuid)
        );
    }
    let free: u64 = g.free_ranges().iter().map(|(f, l)| (l - f + 1) * SECTOR).sum();
    println!("  boş alan: {}", Bytes(free));
}

fn commit(name: &str, dev: &fs::File, g: &Gpt) -> i32 {
    if let Err(e) = g.write(dev) {
        cli::fail(larp::format_args!("{name}: tablo yazılamadı: {e}"));
    }
    fs::sync();
    match fs::rescan_partitions(name) {
        Ok(n) => println!("{name}: tablo yazıldı, {n} bölüm"),
        Err(e) if e.0 == larp::abi::errno::EBUSY => {
            println!("{name}: tablo yazıldı; bölümleri bağlı olduğundan yeniden başlatınca etkinleşecek")
        }
        Err(e) => println!("{name}: tablo yazıldı, yeniden okunamadı ({e})"),
    }
    0
}

fn main() -> i32 {
    let args: Vec<&str> = env::args()[1..].to_vec();
    if args.first().is_some_and(|a| *a == "-h" || *a == "--help") {
        return usage();
    }
    let Some(&name) = args.first() else {
        return list_disks();
    };
    let name = name.trim_start_matches("/dev/");
    let path = larp::format!("/dev/{name}");
    let writing = args.len() > 1;
    let flags = if writing { fs::flags::READ | fs::flags::WRITE } else { fs::flags::READ };
    let dev = match fs::File::open_with(&path, flags) {
        Ok(f) => f,
        Err(e) => cli::fail(larp::format_args!("{path}: {e}")),
    };
    let sectors = disk::device_size(&dev).unwrap_or(0) / SECTOR;
    if sectors < 2048 * 4 {
        cli::fail(larp::format_args!("{name}: disk çok küçük"));
    }
    let current = Gpt::read(&dev).ok().flatten();
    match args.get(1).copied() {
        None => {
            match current {
                Some(g) => show(name, &g),
                None => println!("{name}: GPT yok (oluşturmak için: bolum {name} gpt)"),
            }
            0
        }
        Some("gpt") => {
            if !args.contains(&"-f")
                && !confirm(&larp::format!("{name} üzerindeki BÜTÜN bölümler ve veriler silinecek."))
            {
                println!("vazgeçildi");
                return 1;
            }
            let g = Gpt::new(sectors);
            // Eski imzaları ve tabloları temizle.
            let _ = disk::zero_range(&dev, 0, 1024 * 1024);
            let _ = disk::zero_range(&dev, (sectors - 2048) * SECTOR, 2048 * SECTOR);
            commit(name, &dev, &g)
        }
        Some("ekle") => {
            let (Some(size), Some(kind)) = (args.get(2), args.get(3)) else {
                return usage();
            };
            let Some(size) = parse_size(size) else {
                cli::fail(larp::format_args!("geçersiz boyut: {size}"));
            };
            let Some(t) = disk::PART_TYPES.iter().find(|t| t.0 == *kind) else {
                cli::fail(larp::format_args!("bilinmeyen tür: {kind} (efi, linux, veri, takas, bios)"));
            };
            let Some(mut g) = current else {
                cli::fail(larp::format_args!("{name}: GPT yok (önce: bolum {name} gpt)"));
            };
            let label = args.get(4).copied().unwrap_or(match t.0 {
                "efi" => "EFI",
                "linux" => "Larp",
                _ => "",
            });
            match g.add(size, t.1, label) {
                Ok(i) => {
                    let p = g.parts.iter().find(|p| p.index == i).unwrap();
                    println!("{}: {} {}", disk::part_name(name, i), Bytes(p.size()), t.2);
                }
                Err(_) => cli::fail("yeterli boş alan yok"),
            }
            commit(name, &dev, &g)
        }
        Some("sil") => {
            let Some(n) = args.get(2).and_then(|n| n.parse::<usize>().ok()) else {
                return usage();
            };
            let Some(mut g) = current else {
                cli::fail(larp::format_args!("{name}: GPT yok"));
            };
            let pname = disk::part_name(name, n);
            if !g.parts.iter().any(|p| p.index == n) {
                cli::fail(larp::format_args!("{pname}: böyle bir bölüm yok"));
            }
            if !args.contains(&"-f") && !confirm(&larp::format!("{pname} silinecek.")) {
                println!("vazgeçildi");
                return 1;
            }
            g.remove(n);
            commit(name, &dev, &g)
        }
        Some(_) => usage(),
    }
}
