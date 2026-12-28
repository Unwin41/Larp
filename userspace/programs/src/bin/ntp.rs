//! /bin/ntp — saati ağdan eşitler (SNTP, RFC 4330).
//!
//! Sunucuya birkaç sorgu gönderir, gecikmesi en küçük yanıtı seçer ve
//! saat farkını hesaplar:
//!   fark    = ((T2 - T1) + (T3 - T4)) / 2
//!   gecikme = (T4 - T1) - (T3 - T2)
//! (T1: istek gönderildi, T2: sunucu aldı, T3: sunucu gönderdi, T4: yanıt
//! geldi.) Öntanımlı olarak sistem saati ayarlanır; `-q` yalnızca sorgular.
//!
//! Sunucu verilmezse /etc/ntp.conf'taki `sunucu` satırları sırayla denenir.
//! `-a` (açılış kipi) init tarafından kullanılır: ağın gelmesini bekler,
//! `açılışta hayır` yazılıysa hiçbir şey yapmaz, hata iletisi yazmaz.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::net::{self, Addr, UdpSocket};
use larp::time::{self, DateTime};
use larp::{cli, eprintln, fs, println};

larp::main!(main);

/// 1900 ile 1970 arası saniye (NTP çağı 0).
const NTP_UNIX_DELTA: u64 = 2_208_988_800;
const DEFAULT_SERVER: &str = "pool.ntp.org";
const CONF: &str = "/etc/ntp.conf";

struct Conf {
    servers: Vec<String>,
    at_boot: bool,
    rtc: bool,
}

fn read_conf() -> Conf {
    let mut c = Conf { servers: Vec::new(), at_boot: true, rtc: false };
    let Ok(text) = fs::read_to_string(CONF) else {
        c.servers.push(DEFAULT_SERVER.into());
        return c;
    };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut w = line.split_whitespace();
        match (w.next(), w.next()) {
            (Some("sunucu"), Some(s)) => c.servers.push(s.into()),
            (Some("açılışta"), Some(v)) => c.at_boot = v == "evet",
            (Some("donanım-saati"), Some(v)) => c.rtc = v == "evet",
            _ => {}
        }
    }
    if c.servers.is_empty() {
        c.servers.push(DEFAULT_SERVER.into());
    }
    c
}

/// Unix nanosaniye → 64 bit NTP zaman damgası.
fn to_ntp(ns: u64) -> u64 {
    let secs = ns / 1_000_000_000 + NTP_UNIX_DELTA;
    let frac = ((ns % 1_000_000_000) << 32) / 1_000_000_000;
    (secs << 32) | frac
}

/// NTP zaman damgası → Unix nanosaniye (2036 sonrası çağ 1 de doğru:
/// 1968'den küçük saniyeler bir sonraki çağa sayılır).
fn from_ntp(ts: u64) -> i128 {
    let mut secs = (ts >> 32) as i128;
    if secs < 0x8000_0000 {
        secs += 1 << 32;
    }
    let frac = ((ts & 0xFFFF_FFFF) as i128 * 1_000_000_000) >> 32;
    (secs - NTP_UNIX_DELTA as i128) * 1_000_000_000 + frac
}

struct Sample {
    offset: i128,
    delay: i128,
    stratum: u8,
    server: Addr,
}

fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().unwrap())
}

/// Tek sorgu.
fn query(sock: &UdpSocket, ip: Addr, port: u16, timeout_ms: u64) -> Result<Sample, String> {
    let mut req = [0u8; 48];
    req[0] = (4 << 3) | 3; // LI 0, sürüm 4, kip 3 (istemci)
    let t1 = time::unix_time_ns();
    let t1_ntp = to_ntp(t1);
    req[40..48].copy_from_slice(&t1_ntp.to_be_bytes());
    sock.send_to(&req, ip, port).map_err(|e| dil!(alloc::format!("gönderilemedi: {e}" => "could not send: {e}")))?;
    let deadline = time::uptime_ms() + timeout_ms;
    let mut buf = [0u8; 128];
    loop {
        let left = deadline.saturating_sub(time::uptime_ms());
        if left == 0 {
            return Err(dil!("yanıt yok (zaman aşımı)", "no response (timed out)").into());
        }
        let (n, from) = match sock.recv_from(&mut buf, Some(left)) {
            Ok(r) => r,
            Err(_) => return Err(dil!("yanıt yok (zaman aşımı)", "no response (timed out)").into()),
        };
        let t4 = time::unix_time_ns();
        // Başka yerden ya da eski istekten gelen datagramları yok say.
        if n < 48 || from.ip != ip || be64(&buf[24..]) != t1_ntp {
            continue;
        }
        let li = buf[0] >> 6;
        let mode = buf[0] & 7;
        let stratum = buf[1];
        if mode != 4 && mode != 5 {
            continue;
        }
        if stratum == 0 {
            let code = core::str::from_utf8(&buf[12..16]).unwrap_or("?");
            return Err(dil!(alloc::format!("sunucu reddetti (kod {code})" => "the server refused (code {code})")));
        }
        if li == 3 || stratum > 15 {
            return Err(dil!("sunucunun saati eşitlenmemiş", "the server's clock is not synchronized").into());
        }
        let t2 = from_ntp(be64(&buf[32..]));
        let t3 = from_ntp(be64(&buf[40..]));
        if be64(&buf[40..]) == 0 {
            return Err(dil!("geçersiz yanıt", "invalid response").into());
        }
        let (t1, t4) = (t1 as i128, t4 as i128);
        let offset = ((t2 - t1) + (t3 - t4)) / 2;
        let delay = ((t4 - t1) - (t3 - t2)).max(0);
        return Ok(Sample { offset, delay, stratum, server: ip });
    }
}

fn fmt_ms(ns: i128) -> String {
    let us = ns / 1000;
    let sign = if us < 0 { "-" } else { "+" };
    let us = us.abs();
    alloc::format!("{sign}{}.{:03} ms", us / 1000, us % 1000)
}

fn usage() {
    cli::usage(
        dil!("ntp [-q] [-w] [-v] [-p PORT] [-n SAYI] [SUNUCU...]\n\
         \x20 Saati ağdaki bir NTP sunucusuyla eşitler (kök gerekir).\n\
         \x20 -q       yalnızca sorgula, saati değiştirme\n\
         \x20 -w       donanım saatine (RTC) de yaz\n\
         \x20 -v       her yanıtı ayrıntılı yaz\n\
         \x20 -p PORT  sunucu portu (öntanımlı 123)\n\
         \x20 -n SAYI  sorgu sayısı (öntanımlı 4)\n\
         \x20 -a       açılış kipi (init kullanır)\n\
         \x20 Sunucu verilmezse /etc/ntp.conf'taki `sunucu` satırları denenir.", "ntp [-q] [-w] [-v] [-p PORT] [-n COUNT] [SERVER...]\n\
         \x20 Synchronizes the clock with an NTP server (needs root).\n\
         \x20 -q       only query, do not change the clock\n\
         \x20 -w       also write the hardware clock (RTC)\n\
         \x20 -v       print every response in detail\n\
         \x20 -p PORT  server port (default 123)\n\
         \x20 -n COUNT number of queries (default 4)\n\
         \x20 -a       startup mode (used by init)\n\
         \x20 Without a server, the `sunucu` lines in /etc/ntp.conf are tried."),
    );
}

fn main() -> i32 {
    let a = cli::parse("pn");
    if a.help_requested() {
        usage();
        return 0;
    }
    let conf = read_conf();
    let boot = a.has('a');
    if boot && !conf.at_boot {
        return 0;
    }
    let query_only = a.has('q');
    let verbose = a.has('v');
    let rtc = a.has('w') || (boot && conf.rtc);
    let port: u16 = match a.value('p').map(|v| v.parse()) {
        None => 123,
        Some(Ok(p)) if p > 0 => p,
        _ => {
            cli::error(dil!("geçersiz port", "invalid port"));
            return 2;
        }
    };
    let count: usize = match a.value('n').map(|v| v.parse()) {
        None => 4,
        Some(Ok(n)) if (1..=16).contains(&n) => n,
        _ => {
            cli::error(dil!("sorgu sayısı 1 ile 16 arasında olmalı", "the number of queries must be between 1 and 16"));
            return 2;
        }
    };
    let servers: Vec<String> = if a.free.is_empty() { conf.servers.clone() } else { a.free.iter().map(|s| String::from(*s)).collect() };

    // Açılışta ağ (DHCP) gelene kadar en çok 15 sn bekle.
    if boot {
        let start = time::uptime_ms();
        while net::interface(0).map(|i| i.ip == [0; 4] && i.dns6.is_any()).unwrap_or(true) {
            if time::uptime_ms() - start > 15_000 {
                return 1;
            }
            time::sleep_ms(500);
        }
    }

    let Ok(sock) = UdpSocket::bind(0) else {
        if !boot {
            cli::error(dil!("UDP soketi açılamadı", "could not open a UDP socket"));
        }
        return 1;
    };
    let mut best: Option<Sample> = None;
    let mut last_err = String::new();
    for name in &servers {
        let ip = match net::resolve(name) {
            Ok(ip) => ip,
            Err(e) => {
                last_err = alloc::format!("{name}: {}", net::resolve_error(e));
                continue;
            }
        };
        for i in 0..count {
            match query(&sock, ip, port, 1500) {
                Ok(s) => {
                    if verbose {
                        dil!(println!(
                            "{} ({}): fark {}, gecikme {}, katman {}" => "{} ({}): offset {}, delay {}, stratum {}",
                            name,
                            ip,
                            fmt_ms(s.offset),
                            fmt_ms(s.delay),
                            s.stratum
                        ));
                    }
                    if best.as_ref().is_none_or(|b| s.delay < b.delay) {
                        best = Some(s);
                    }
                }
                Err(e) => {
                    last_err = alloc::format!("{name} ({}): {e}", ip);
                    if verbose {
                        eprintln!("{last_err}");
                    }
                    // Hiç yanıt yoksa aynı sunucuyu daha fazla bekleme.
                    if i == 0 && e.starts_with(dil!("yanıt yok", "no response")) {
                        break;
                    }
                }
            }
            if i + 1 < count {
                time::sleep_ms(50);
            }
        }
        if best.is_some() {
            break;
        }
    }
    let Some(s) = best else {
        if !boot {
            cli::error(if last_err.is_empty() { String::from(dil!("sunucu yok", "no server")) } else { last_err });
        }
        return 1;
    };
    let target = (time::unix_time_ns() as i128 + s.offset).max(0) as u64;
    if query_only {
        dil!(println!(
            "sunucu {} (katman {}): fark {}, gecikme {}" => "server {} (stratum {}): offset {}, delay {}",
            s.server,
            s.stratum,
            fmt_ms(s.offset),
            fmt_ms(s.delay)
        ));
        return 0;
    }
    if let Err(e) = time::set_unix_time_ns(target, rtc) {
        if !boot {
            cli::error(if e == larp::Error(larp::abi::errno::EPERM) {
                String::from(dil!("saati yalnızca kök ayarlayabilir (su -c ntp)", "only root can set the clock (su -c ntp)"))
            } else {
                dil!(alloc::format!("saat ayarlanamadı: {e}" => "could not set the clock: {e}"))
            });
        }
        return 1;
    }
    if !boot {
        let d = DateTime::from_unix_local(target / 1_000_000_000);
        dil!(println!(
            "saat eşitlendi: {}.{:02}.{} {:02}:{:02}:{:02} (fark {}, sunucu {}{})" => "clock synchronized: {}.{:02}.{} {:02}:{:02}:{:02} (offset {}, server {}{})",
            d.day,
            d.month,
            d.year,
            d.hour,
            d.minute,
            d.second,
            fmt_ms(s.offset),
            s.server,
            if rtc { dil!(", donanım saatine yazıldı", ", hardware clock updated") } else { "" }
        ));
    }
    0
}
