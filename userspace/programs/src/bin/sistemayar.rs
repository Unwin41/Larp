//! /bin/sistemayar — sistem genelindeki küçük ayarları değiştirir.
//!
//! Saat dilimi (/etc/timezone) ve makine adı (/etc/hostname) kök
//! kullanıcıya ait dosyalardır. Bu setuid kök yardımcı, kök ya da `wheel`
//! grubundaki kullanıcıların (Ayarlar uygulaması dahil) bu iki ayarı
//! değiştirmesine izin verir; değerler yazılmadan önce sıkıca doğrulanır.

#![no_std]
#![no_main]

use larp::{cli, eprintln, format, fs, println, time, users, String};

larp::main!(main);

const TZ_FILE: &str = "/etc/timezone";
const HOST_FILE: &str = "/etc/hostname";

fn allowed() -> bool {
    let c = users::creds();
    if c.uid == 0 {
        return true;
    }
    let Some(u) = users::user_by_uid(c.uid) else { return false };
    users::group_by_name("wheel").is_some_and(|g| g.members.iter().any(|m| *m == u.name))
}

fn valid_host(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn main() -> i32 {
    let a = cli::parse("");
    let usage = "saatdilimi [UTC±S[:DD]] | makineadi [AD]";
    match (a.free.first().copied(), a.free.get(1).copied()) {
        (Some("saatdilimi"), None) => {
            println!("{}", time::tz_name(time::tz_offset()));
            0
        }
        (Some("makineadi"), None) => {
            let h = fs::read_to_string(HOST_FILE).unwrap_or_else(|_| String::from("larp"));
            println!("{}", h.trim());
            0
        }
        (Some(what), Some(value)) if what == "saatdilimi" || what == "makineadi" => {
            if users::euid() != 0 {
                eprintln!("sistemayar: setuid kök değil (kurulum hatası: chmod 4755 /bin/sistemayar)");
                return 2;
            }
            if !allowed() {
                eprintln!("sistemayar: izin yok (yalnızca kök ve wheel grubu)");
                return 1;
            }
            let (file, text) = if what == "saatdilimi" {
                match time::parse_tz(value) {
                    Some(off) => (TZ_FILE, time::tz_name(off)),
                    None => {
                        eprintln!("sistemayar: geçersiz saat dilimi: {value} (örnek: UTC+3, UTC-5, UTC+5:30)");
                        return 1;
                    }
                }
            } else if valid_host(value) {
                (HOST_FILE, String::from(value))
            } else {
                eprintln!("sistemayar: geçersiz makine adı (küçük harf, rakam ve '-', en çok 63 karakter)");
                return 1;
            };
            let data = format!("{text}\n");
            // Önce geçici dosyaya yaz, sonra yerine taşı: yarım dosya kalmasın
            let tmp = format!("{file}.yeni");
            match fs::write(&tmp, data.as_bytes()).and_then(|_| fs::rename(&tmp, file)) {
                Ok(()) => {
                    let _ = users::chmod(file, 0o644);
                    println!("{text}");
                    0
                }
                Err(e) => {
                    let _ = fs::remove(&tmp);
                    cli::fail(e)
                }
            }
        }
        _ => {
            cli::usage(usage);
            1
        }
    }
}
