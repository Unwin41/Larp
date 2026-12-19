//! /bin/ntp — saati ağdan eşitler (SNTP, RFC 4330).
//!
//! Sunucuya tek bir NTP v4 istemci paketi gönderir; yanıttaki alış ve gönderiş
//! zamanlarından saat farkını ve gidiş-dönüş gecikmesini hesaplar, sonra duvar
//! saatini (ve RTC'yi) ayarlar. `--acilis` kipinde init tarafından açılışta
//! çalıştırılır: ağın gelmesini bekler, sessizdir, `/etc/ntp` dosyasına uyar.

#![no_std]
#![no_main]

use larp::net::{self, Ip, UdpSocket, fmt_ip};
use larp::time::{self, DateTime};
use larp::{cli, eprintln, fs, println};

larp::main!(main);

/// 1900-01-01 (NTP çağı) ile 1970-01-01 (Unix çağı) arası saniye
const NTP_UNIX_DELTA: u64 = 2_208_988_800;
const DEFAULT_SERVER: &str = "pool.ntp.org";
const NTP_PORT: u16 = 123;

fn main() -> i32 {
    let args = cli::parse("p");
    if args.help_requested() {
        cli::usage(
            "ntp [-n] [-q] [-p PORT] [SUNUCU]\n  Saati bir NTP sunucusuna göre ayarlar (öntanımlı: pool.ntp.org).\n  -n        yalnızca farkı göster, saati değiştirme\n  -q        sessiz: yalnızca hataları yaz\n  -p PORT   sunucu portu (öntanımlı 123)\n  --acilis  açılış kipi: /etc/ntp'yi okur, ağı bekler, sessiz çalışır\n\n/etc/ntp: ilk satır sunucu adıdır; \"kapali\" yazılırsa açılışta eşitleme yapılmaz.",
        );
        return 0;
    }
    let boot = args.has_long("acilis");
    let quiet = args.has('q') || boot;
    let dry = args.has('n');
    let port = args.num('p', NTP_PORT as i64).clamp(1, 65535) as u16;

    let configured = fs::read_to_string("/etc/ntp").ok().and_then(|s| s.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(larp::String::from));
    if boot && configured.as_deref() == Some("kapali") {
        return 0;
    }
    let server: &str = match args.free.first() {
        Some(s) => s,
        None => configured.as_deref().filter(|s| *s != "kapali").unwrap_or(DEFAULT_SERVER),
    };

    // Açılışta ağ (DHCP) birkaç saniye sonra gelir: 30 sn'ye kadar yeniden dene.
    let attempts = if boot { 10 } else { 3 };
    let mut last_err = "";
    for attempt in 0..attempts {
        if attempt > 0 {
            time::sleep_ms(if boot { 3000 } else { 1000 });
        }
        let ip = match server_ip(server) {
            Ok(ip) => ip,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        match query(ip, port) {
            Ok(s) => return apply(server, ip, s, dry, quiet),
            Err(e) => last_err = e,
        }
    }
    if !boot {
        cli::error(larp::format!("{server}: {last_err}"));
    }
    1
}

fn server_ip(server: &str) -> Result<Ip, &'static str> {
    if let Some(ip) = net::parse_ip(server) {
        return Ok(ip);
    }
    net::resolve(server).map_err(net::resolve_error)
}

/// Bir ölçümün sonucu (nanosaniye)
struct Sample {
    offset: i64,
    delay: i64,
    stratum: u8,
}

fn query(ip: Ip, port: u16) -> Result<Sample, &'static str> {
    let sock = UdpSocket::bind(0).map_err(|_| "soket açılamadı")?;
    let mut req = [0u8; 48];
    req[0] = 0x23; // LI 0, sürüm 4, kip 3 (istemci)
    let t1 = time::unix_time_ns();
    let t1_ntp = to_ntp(t1);
    req[40..48].copy_from_slice(&t1_ntp.to_be_bytes());
    sock.send_to(&req, ip, port).map_err(|_| "gönderilemedi")?;

    let mut buf = [0u8; 128];
    let deadline = time::monotonic_ns() + 2_000_000_000;
    loop {
        let left = deadline.saturating_sub(time::monotonic_ns()) / 1_000_000;
        if left == 0 {
            return Err("yanıt yok (zaman aşımı)");
        }
        let (n, from) = match sock.recv_from(&mut buf, Some(left)) {
            Ok(r) => r,
            Err(_) => return Err("yanıt yok (zaman aşımı)"),
        };
        let t4 = time::unix_time_ns();
        if n < 48 || from.ip != ip || from.port != port {
            continue;
        }
        let r = &buf[..48];
        let mode = r[0] & 7;
        let stratum = r[1];
        let orig = u64::from_be_bytes(r[24..32].try_into().unwrap());
        if mode != 4 || orig != t1_ntp {
            continue; // başka bir isteğin yanıtı ya da sahte paket
        }
        if stratum == 0 || r[0] >> 6 == 3 {
            return Err("sunucu eşitlenmemiş (kiss-o'-death)");
        }
        let t2 = from_ntp(u64::from_be_bytes(r[32..40].try_into().unwrap()));
        let t3 = from_ntp(u64::from_be_bytes(r[40..48].try_into().unwrap()));
        let (t1, t2, t3, t4) = (t1 as i128, t2 as i128, t3 as i128, t4 as i128);
        let offset = ((t2 - t1) + (t3 - t4)) / 2;
        let delay = (t4 - t1) - (t3 - t2);
        return Ok(Sample { offset: offset as i64, delay: delay.max(0) as i64, stratum });
    }
}

fn apply(server: &str, ip: Ip, s: Sample, dry: bool, quiet: bool) -> i32 {
    if !quiet {
        println!(
            "{server} ({}): fark {}, gecikme {} ms, katman {}",
            fmt_ip(&ip),
            fmt_offset(s.offset),
            s.delay / 1_000_000,
            s.stratum
        );
    }
    if dry {
        return 0;
    }
    let target = (time::unix_time_ns() as i128 + s.offset as i128) as u64;
    if let Err(e) = time::set_unix_time_ns(target) {
        if e.code() == larp::abi::errno::EPERM {
            eprintln!("ntp: saati yalnızca kök (root) ayarlayabilir");
        } else {
            eprintln!("ntp: saat ayarlanamadı: {}", e.describe());
        }
        return 1;
    }
    if !quiet {
        println!("saat ayarlandı: {}", DateTime::now());
    }
    0
}

/// Unix nanosaniye → NTP 32.32 sabit noktalı zaman damgası
fn to_ntp(ns: u64) -> u64 {
    let secs = ns / 1_000_000_000 + NTP_UNIX_DELTA;
    let frac = ((ns % 1_000_000_000) << 32) / 1_000_000_000;
    (secs << 32) | frac
}

/// NTP zaman damgası → Unix nanosaniye
fn from_ntp(t: u64) -> u64 {
    let secs = (t >> 32).saturating_sub(NTP_UNIX_DELTA);
    let frac = ((t & 0xFFFF_FFFF) * 1_000_000_000) >> 32;
    secs * 1_000_000_000 + frac
}

fn fmt_offset(ns: i64) -> larp::String {
    let sign = if ns < 0 { '-' } else { '+' };
    let a = ns.unsigned_abs();
    if a >= 1_000_000_000 {
        larp::format!("{sign}{}.{:03} sn", a / 1_000_000_000, a % 1_000_000_000 / 1_000_000)
    } else {
        larp::format!("{sign}{}.{:03} ms", a / 1_000_000, a % 1_000_000 / 1_000)
    }
}
