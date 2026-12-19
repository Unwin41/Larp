//! /bin/fetch — HTTP/1.0 ile dosya indirir; https:// için TLS 1.3.

#![no_std]
#![no_main]

use larp::fs::File;
use larp::net::TcpStream;
use larp::tls::{self, TlsStream};
use larp::{String, cli, eprint, eprintln, io, println, time};

larp::main!(main);

struct Url<'a> {
    https: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
}

fn parse_url(s: &str) -> Option<Url<'_>> {
    let (https, rest) = match s.strip_prefix("https://") {
        Some(r) => (true, r),
        None => (false, s.strip_prefix("http://").unwrap_or(s)),
    };
    if rest.contains("://") {
        return None;
    }
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rfind(':') {
        Some(i) => (&hostport[..i], hostport[i + 1..].parse().ok()?),
        None => (hostport, if https { 443 } else { 80 }),
    };
    if host.is_empty() {
        return None;
    }
    Some(Url { https, host, port, path })
}

/// Düz TCP ya da TLS bağlantısı
enum Conn {
    Plain(TcpStream),
    Tls(TlsStream),
}

impl Conn {
    fn write_all(&mut self, data: &[u8]) -> Result<(), larp::String> {
        match self {
            Conn::Plain(s) => s.write_all(data).map_err(|e| larp::format!("{e}")),
            Conn::Tls(t) => t.write_all(data).map_err(|e| larp::format!("{e}")),
        }
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, larp::String> {
        match self {
            Conn::Plain(s) => s.read(buf).map_err(|e| larp::format!("{e}")),
            Conn::Tls(t) => t.read(buf).map_err(|e| larp::format!("{e}")),
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn main() -> i32 {
    let args = cli::parse("ocx");
    if args.help_requested() || args.free.is_empty() {
        cli::usage(
            "fetch [-o DOSYA] [-i] [-q] [-c KÖKLER.pem] [-k] URL\n  HTTP ya da HTTPS (TLS 1.3) ile indirir.\n  -o  çıktıyı dosyaya yaz (varsayılan: standart çıktı)\n  -i  yanıt başlıklarını ve TLS bilgisini de göster\n  -q  ilerleme yazma\n  -c  ek güvenilen kök sertifikalar (PEM; sistem kökleri: /etc/ssl/certs.pem)\n  -k  sertifikayı denetleme (güvensiz; yalnızca deneme için)\n  -x  vekil sunucu (http://ad:port); verilmezse https_proxy / http_proxy",
        );
        return if args.free.is_empty() { 2 } else { 0 };
    }
    let url_s = args.free[0];
    let Some(url) = parse_url(url_s) else {
        cli::fail(larp::format!("geçersiz ya da desteklenmeyen URL: {url_s}"));
    };
    let quiet = args.has('q') || args.value('o').is_none();
    if !quiet {
        eprintln!("{}:{} adresine bağlanılıyor...", url.host, url.port);
    }
    // Vekil: -x ya da ortam değişkeni (https_proxy / http_proxy)
    let env_proxy = |names: &[&str]| names.iter().find_map(|n| larp::env::var(n).filter(|v| !v.is_empty()));
    let proxy_s = match args.value('x') {
        Some(p) => Some(String::from(p)),
        None if url.https => env_proxy(&["https_proxy", "HTTPS_PROXY"]),
        None => env_proxy(&["http_proxy", "HTTP_PROXY"]),
    };
    let proxy = match &proxy_s {
        Some(p) => match parse_url(p) {
            Some(u) if !u.https => Some((u.host, u.port)),
            _ => cli::fail(larp::format!("geçersiz vekil: {p} (http://ad:port bekleniyordu)")),
        },
        None => None,
    };
    let (conn_host, conn_port) = proxy.unwrap_or((url.host, url.port));
    if (!quiet || args.has('i')) && proxy.is_some() {
        eprintln!("vekil: {conn_host}:{conn_port}");
    }
    let ip = match larp::net::resolve(conn_host) {
        Ok(ip) => ip,
        Err(e) => cli::fail(larp::format!("{}: {}", conn_host, larp::net::resolve_error(e))),
    };
    let stream = match TcpStream::connect_ip(ip, conn_port) {
        Ok(s) => s,
        Err(e) => cli::fail(larp::format!("{}: {e}", conn_host)),
    };
    // HTTPS vekilde: CONNECT ile tünel aç
    if url.https && proxy.is_some() {
        let req = larp::format!("CONNECT {0}:{1} HTTP/1.1\r\nHost: {0}:{1}\r\n\r\n", url.host, url.port);
        if let Err(e) = stream.write_all(req.as_bytes()) {
            cli::fail(larp::format!("vekil: {e}"));
        }
        let mut resp = larp::Vec::new();
        let mut b = [0u8; 1];
        while !resp.ends_with(b"\r\n\r\n") {
            match stream.read(&mut b) {
                Ok(1) => resp.push(b[0]),
                _ => cli::fail("vekil bağlantıyı kapattı"),
            }
            if resp.len() > 8192 {
                cli::fail("vekil yanıtı çok uzun");
            }
        }
        let first = String::from_utf8_lossy(&resp).lines().next().map(String::from).unwrap_or_default();
        if first.split(' ').nth(1) != Some("200") {
            cli::fail(larp::format!("vekil tüneli reddetti: {first}"));
        }
    }
    // Oturum bileti yalnızca aynı güven ayarıyla (kök kümesiyle) yeniden kullanılır
    let trust = tls::trust_tag(args.value('c'));
    let saved = if url.https && !args.has('k') { tls::load_session(url.host, url.port, &trust) } else { None };
    let mut stream = if url.https {
        let opts = tls::Options { extra_roots: args.value('c'), insecure: args.has('k'), session: saved.as_ref(), ..Default::default() };
        if opts.insecure {
            eprintln!("fetch: uyarı: sertifika denetlenmiyor (-k)");
        }
        match tls::connect(stream, url.host, &opts) {
            Ok(t) => {
                if args.has('i') {
                    let group = if t.group == tls::client::GROUP_P256 { "P-256" } else { "X25519" };
                    let mut extra = String::new();
                    if t.resumed {
                        extra.push_str(", oturum sürdürüldü");
                    }
                    if t.ocsp_good {
                        extra.push_str(", OCSP: geçerli");
                    }
                    eprintln!("TLS 1.3, {}, {group}, sertifika: {}{extra}", t.suite_name(), t.peer_name);
                }
                Conn::Tls(t)
            }
            Err(e) => cli::fail(larp::format!("{}: {e}", url.host)),
        }
    } else {
        Conn::Plain(stream)
    };
    let default_port = if url.https { 443 } else { 80 };
    let host_hdr = if url.port == default_port { String::from(url.host) } else { larp::format!("{}:{}", url.host, url.port) };
    // Düz HTTP vekilde istek satırı tam URL'dir
    let target = if proxy.is_some() && !url.https { larp::format!("http://{}{}", host_hdr, url.path) } else { String::from(url.path) };
    let req = larp::format!(
        "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: larp-fetch/1.0\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        target, host_hdr
    );
    if let Err(e) = stream.write_all(req.as_bytes()) {
        cli::fail(larp::format!("istek gönderilemedi: {e}"));
    }

    let out = match args.value('o') {
        Some(p) => match File::create(p) {
            Ok(f) => Some(f),
            Err(e) => cli::fail(larp::format!("{p}: {e}")),
        },
        None => None,
    };
    let write = |data: &[u8]| -> bool {
        match &out {
            Some(f) => f.write_all(data).is_ok(),
            None => io::write_all(1, data).is_ok(),
        }
    };

    let start = time::monotonic_ns();
    let mut head = larp::Vec::new();
    let mut body_started = false;
    let mut status = 0u32;
    let mut total = 0u64;
    let mut length: Option<u64> = None;
    let mut last_report = time::monotonic_ns();
    let mut reported = false;
    let mut buf = [0u8; 4096];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                eprintln!();
                cli::fail(larp::format!("okuma hatası: {e}"));
            }
        };
        let data = &buf[..n];
        if !body_started {
            head.extend_from_slice(data);
            let Some(end) = find(&head, b"\r\n\r\n") else {
                if head.len() > 32 * 1024 {
                    cli::fail("yanıt başlığı çok uzun");
                }
                continue;
            };
            let text = String::from_utf8_lossy(&head[..end]).into_owned();
            let mut lines = text.split("\r\n");
            let first = lines.next().unwrap_or("");
            status = first.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            for l in lines {
                if let Some((k, v)) = l.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        length = v.trim().parse().ok();
                    }
                }
            }
            if args.has('i') {
                eprintln!("{}", text);
                eprintln!();
            }
            if !(200..300).contains(&status) {
                eprintln!("fetch: sunucu yanıtı: {first}");
            }
            body_started = true;
            let rest = head[end + 4..].to_vec();
            total += rest.len() as u64;
            if !write(&rest) {
                cli::fail("yazma hatası");
            }
            if length.is_some_and(|l| total >= l) {
                break; // gövde tamam: bağlantının kapanmasını beklemeye gerek yok
            }
            continue;
        }
        total += data.len() as u64;
        if !write(data) {
            cli::fail("yazma hatası");
        }
        if length.is_some_and(|l| total >= l) {
            break;
        }
        let now = time::monotonic_ns();
        if !quiet && now - last_report >= 250_000_000 {
            last_report = now;
            match length {
                Some(l) if l > 0 => eprint!("\r{} / {} bayt (%{})   ", total, l, total * 100 / l),
                _ => eprint!("\r{} bayt   ", total),
            }
            reported = true;
        }
    }
    if !body_started {
        cli::fail("sunucu yanıt vermedi");
    }
    // Sonraki bağlantı için oturum biletini sakla
    if let Conn::Tls(t) = &mut stream {
        if let Some(s) = t.sessions.last().filter(|_| !args.has('k')) {
            tls::save_session(s, url.port, &trust);
        }
        t.close();
    }
    if !quiet {
        if reported {
            eprintln!();
        }
        let ms = ((time::monotonic_ns() - start) / 1_000_000).max(1);
        println!("{} bayt indirildi ({} ms, {} KB/s), durum {}", total, ms, total * 1000 / ms / 1024, status);
    }
    if (200..300).contains(&status) { 0 } else { 1 }
}
