//! /bin/sistemayar — sistem genelindeki küçük ayarları değiştirir.
//!
//! Saat dilimi (/etc/timezone), makine adı (/etc/hostname) ve elle ağ
//! ayarı (/etc/ag) kök kullanıcıya ait dosyalardır. Bu setuid kök yardımcı,
//! kök ya da `wheel` grubundaki kullanıcıların (Ayarlar uygulaması dahil) bu
//! ayarları değiştirmesine izin verir; değerler yazılmadan önce sıkıca doğrulanır.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, eprintln, format, fs, net, println, time, users, String};

larp::main!(main);

const TZ_FILE: &str = "/etc/timezone";
const HOST_FILE: &str = "/etc/hostname";
const NET_FILE: &str = "/etc/ag";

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

/// Dosyayı geçici ad üzerinden yazar: yarım dosya kalmasın.
fn replace_file(file: &str, data: &str) -> larp::Result<()> {
    let tmp = format!("{file}.yeni");
    let r = fs::write(&tmp, data.as_bytes()).and_then(|_| fs::rename(&tmp, file));
    if r.is_err() {
        let _ = fs::remove(&tmp);
    } else {
        let _ = users::chmod(file, 0o644);
    }
    r
}

/// Ağ ayarını uygular ve açılışta da geçerli olsun diye /etc/ag'ye yazar.
/// Dosyadaki yorumlar ve öteki arayüzlerin satırları korunur; DHCP
/// öntanımlı olduğundan DHCP'ye dönünce arayüzün satırı silinir.
fn set_network(words: &[&str]) -> i32 {
    let conf = match net::IfaceConf::parse(words) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("sistemayar: {e}");
            return 1;
        }
    };
    if let Err(e) = conf.apply() {
        cli::fail(format!("eth{}: {e}", conf.index));
    }
    let name = format!("eth{}", conf.index);
    let mut text = String::new();
    for l in fs::read_to_string(NET_FILE).unwrap_or_default().lines() {
        if l.split_whitespace().next() != Some(name.as_str()) {
            text.push_str(l);
            text.push('\n');
        }
    }
    if conf.fixed.is_some() {
        text.push_str(&format!("{conf}\n"));
    }
    if let Err(e) = replace_file(NET_FILE, &text) {
        cli::fail(format!("{NET_FILE}: {e}"));
    }
    println!("{conf}");
    0
}

/// Setuid kökle ve yetkili bir kullanıcı tarafından mı çalıştırılıyor
fn authorize() -> Result<(), i32> {
    if users::euid() != 0 {
        dil!(eprintln!("sistemayar: setuid kök değil (kurulum hatası: chmod 4755 /bin/sistemayar)" => "sistemayar: not setuid root (installation error: chmod 4755 /bin/sistemayar)"));
        return Err(2);
    }
    if !allowed() {
        dil!(eprintln!("sistemayar: izin yok (yalnızca kök ve wheel grubu)" => "sistemayar: permission denied (root and the wheel group only)"));
        return Err(1);
    }
    Ok(())
}

fn main() -> i32 {
    let a = cli::parse("");
    let usage = dil!("saatdilimi [UTC±S[:DD]] | makineadi [AD] | dil [tr|en] | ag ethN dhcp | ag ethN ADRES/ÖNEK [gw ADRES] [dns ADRES]", "saatdilimi [UTC±H[:MM]] | makineadi [NAME] | dil [tr|en] | ag ethN dhcp | ag ethN ADDRESS/PREFIX [gw ADDRESS] [dns ADDRESS]");
    match (a.free.first().copied(), a.free.get(1).copied()) {
        (Some("dil"), None) => {
            println!("{}", dil!("tr", "en"));
            0
        }
        (Some("saatdilimi"), None) => {
            println!("{}", time::tz_name(time::tz_offset()));
            0
        }
        (Some("makineadi"), None) => {
            let h = fs::read_to_string(HOST_FILE).unwrap_or_else(|_| String::from("larp"));
            println!("{}", h.trim());
            0
        }
        (Some("ag"), Some(_)) => match authorize() {
            Ok(()) => set_network(&a.free[1..]),
            Err(code) => code,
        },
        (Some(what), Some(value)) if matches!(what, "saatdilimi" | "makineadi" | "dil") => {
            if let Err(code) = authorize() {
                return code;
            }
            let (file, text) = if what == "dil" {
                if !matches!(value, "tr" | "en") {
                    dil!(eprintln!("sistemayar: bilinmeyen dil: {value} (tr ya da en)" => "sistemayar: unknown language: {value} (tr or en)"));
                    return 1;
                }
                (larp::system::LANGUAGE_FILE, String::from(value))
            } else if what == "saatdilimi" {
                match time::parse_tz(value) {
                    Some(off) => (TZ_FILE, time::tz_name(off)),
                    None => {
                        dil!(eprintln!("sistemayar: geçersiz saat dilimi: {value} (örnek: UTC+3, UTC-5, UTC+5:30)" => "sistemayar: invalid time zone: {value} (examples: UTC+3, UTC-5, UTC+5:30)"));
                        return 1;
                    }
                }
            } else if valid_host(value) {
                (HOST_FILE, String::from(value))
            } else {
                dil!(eprintln!("sistemayar: geçersiz makine adı (küçük harf, rakam ve '-', en çok 63 karakter)" => "sistemayar: invalid computer name (lowercase letters, digits and '-', at most 63 characters)"));
                return 1;
            };
            match replace_file(file, &format!("{text}\n")) {
                Ok(()) => {
                    println!("{text}");
                    0
                }
                Err(e) => cli::fail(e),
            }
        }
        _ => {
            cli::usage(usage);
            1
        }
    }
}
