//! /bin/mkswap — takas alanı hazırlar.
//!
//! `mkswap vdb2` bir bölümü, `mkswap -s 64M /takas` bir dosyayı takas alanı
//! yapar. Dosya baştan sona yazılarak oluşturulur (delik bırakılmaz: takas
//! G/Ç'si dosyanın bloklarına doğrudan gider). Ardından `swapon` ile açılır.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use larp::system::Bytes;
use larp::{cli, disk, fs, io, print, println};

larp::main!(main);

fn parse_size(s: &str) -> Option<u64> {
    let (num, mul) = match s.as_bytes().last()? {
        b'K' | b'k' => (&s[..s.len() - 1], 1u64 << 10),
        b'M' | b'm' => (&s[..s.len() - 1], 1 << 20),
        b'G' | b'g' => (&s[..s.len() - 1], 1 << 30),
        _ => (s, 1),
    };
    num.parse::<u64>().ok()?.checked_mul(mul)
}

fn main() -> i32 {
    let a = cli::parse("sL");
    if a.free.len() != 1 || a.help_requested() {
        cli::usage(dil!("[-L etiket] [-f] aygıt | -s boyut dosya   ör: mkswap vdb2, mkswap -s 64M /takas", "[-L label] [-f] device | -s size file   e.g. mkswap vdb2, mkswap -s 64M /takas"));
        return 1;
    }
    let label = a.value('L').unwrap_or("");
    let target = a.free[0];
    let is_dev = a.value('s').is_none() && !target.contains('/') || target.starts_with("/dev/");
    let (f, size, path) = if is_dev {
        let name = target.trim_start_matches("/dev/");
        let path = larp::format!("/dev/{name}");
        let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
        if mounts.lines().any(|l| l.split_whitespace().next() == Some(name)) {
            cli::fail(dil!(larp::format!("{name} bağlı; önce umount ile ayırın" => "{name} is mounted; unmount it with umount first")));
        }
        let f = match fs::File::open_with(&path, fs::flags::READ | fs::flags::WRITE) {
            Ok(f) => f,
            Err(e) => cli::fail(larp::format_args!("{path}: {e}")),
        };
        if let Some(old) = disk::detect_fs(&f) {
            if old != "takas" && !a.has('f') {
                dil!(print!("{path} üzerinde {old} dosya sistemi var; silinecek. Devam edilsin mi? (evet/hayır) " => "{path} contains a {old} file system; it will be erased. Continue? (yes/no) "));
                if !io::read_line().is_some_and(|s| cli::is_yes(&s)) {
                    dil!(println!("vazgeçildi" => "canceled"));
                    return 1;
                }
            }
        }
        let size = disk::device_size(&f).unwrap_or(0);
        (f, size, path)
    } else {
        let path = larp::String::from(target);
        let size = match a.value('s') {
            Some(s) => match parse_size(s) {
                Some(n) => n / 4096 * 4096,
                None => cli::fail(dil!(larp::format!("geçersiz boyut: {s}" => "invalid size: {s}"))),
            },
            None => match fs::metadata(&path) {
                Ok(m) => m.size / 4096 * 4096,
                Err(e) => cli::fail(dil!(larp::format!("{path}: {e} (yeni dosya için -s boyut)" => "{path}: {e} (for a new file use -s size)"))),
            },
        };
        let f = match fs::File::open_with(&path, fs::flags::READ | fs::flags::WRITE | fs::flags::CREATE) {
            Ok(f) => f,
            Err(e) => cli::fail(larp::format_args!("{path}: {e}")),
        };
        // Bütün blokları ayır: sıfırlarla doldur.
        let _ = f.set_len(0);
        let chunk = larp::vec![0u8; 256 * 1024];
        let mut left = size;
        while left > 0 {
            let n = left.min(chunk.len() as u64) as usize;
            if let Err(e) = f.write_all(&chunk[..n]) {
                let _ = fs::remove(&path);
                cli::fail(larp::format_args!("{path}: {e}"));
            }
            left -= n as u64;
        }
        let _ = larp::users::chmod(&path, 0o600);
        (f, size, path)
    };
    match disk::mkswap(&f, size, label) {
        Ok(usable) => {
            fs::sync();
            dil!(println!("{path}: {} takas alanı hazır (açmak için: swapon {path})" => "{path}: {} swap space ready (to enable: swapon {path})", Bytes(usable)));
            0
        }
        Err(e) => cli::fail(larp::format_args!("{path}: {e}")),
    }
}
