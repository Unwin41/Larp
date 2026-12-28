//! /bin/fetch — HTTP/1.1 ile indirir; https:// için TLS 1.3 (gerekirse 1.2).
//!
//! Kalıcı bağlantı: aynı sunucuya giden URL'ler (-O ile birden çok URL ya da
//! yönlendirmeler) tek bağlantıyı kullanır. Chunked yanıtlar çözülür,
//! yönlendirmeler (301/302/303/307/308) en çok 5 kez izlenir.

#![no_std]
#![no_main]

use larp::dil;
use larp::fs::File;
use larp::http::{self, Body, Head, Io, Reader};
use larp::net::TcpStream;
use larp::tls::{self, TlsStream};
use larp::{String, Vec, cli, eprint, eprintln, io, println, time};

larp::main!(main);

struct Url {
    https: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse_url(s: &str) -> Option<Url> {
    let (https, rest) = match s.strip_prefix("https://") {
        Some(r) => (true, r),
        None => (false, s.strip_prefix("http://").unwrap_or(s)),
    };
    if rest.contains("://") {
        return None;
    }
    let (hostport, path) = match rest.find(['/', '?']) {
        Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], String::from(&rest[i..])),
        Some(i) => (&rest[..i], larp::format!("/{}", &rest[i..])),
        None => (rest, String::from("/")),
    };
    let (host, port) = match hostport.rfind(':') {
        // "[::1]": ayraç içindeki iki noktalar adresin parçasıdır
        Some(i) if !hostport.ends_with(']') => (&hostport[..i], hostport[i + 1..].parse().ok()?),
        _ => (hostport, if https { 443 } else { 80 }),
    };
    if host.is_empty() {
        return None;
    }
    Some(Url { https, host: String::from(host), port, path })
}

/// Düz TCP ya da TLS bağlantısı
enum Conn {
    Plain(TcpStream),
    Tls(TlsStream),
}

impl Io for Conn {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        match self {
            Conn::Plain(s) => Io::read(s, buf),
            Conn::Tls(t) => Io::read(t, buf),
        }
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), ()> {
        match self {
            Conn::Plain(s) => Io::write_all(s, data),
            Conn::Tls(t) => Io::write_all(t, data),
        }
    }
}

struct Opts<'a> {
    info: bool,
    quiet: bool,
    insecure: bool,
    extra_roots: Option<&'a str>,
    proxy: Option<(String, u16)>,
    trust: String,
    /// OCSP sorgusu için HTTP vekili
    ocsp_proxy: Option<(String, u16)>,
    /// İptal durumu bilinemezse bağlantıyı reddet (-R)
    strict_revocation: bool,
    /// İstemci sertifikası (-E, -K)
    client_auth: Option<&'a tls::ClientAuth>,
    /// GET isteğini sürdürülen oturumda 0-RTT verisi olarak gönder (-0)
    early: bool,
}

/// Bağlantı kurar (vekil, TLS, oturum bileti)
/// `early`: 0-RTT ile gönderilecek istek; ikinci değer sunucunun onu kabul edip etmediği.
fn connect(url: &Url, o: &Opts, early: Option<&[u8]>) -> Result<(Conn, bool), String> {
    let (ch, cp) = o.proxy.clone().unwrap_or((url.host.clone(), url.port));
    if (o.info || !o.quiet) && o.proxy.is_some() {
        dil!(eprintln!("vekil: {ch}:{cp}" => "proxy: {ch}:{cp}"));
    }
    let ips = larp::net::resolve_all(&ch).map_err(|e| larp::format!("{ch}: {}", larp::net::resolve_error(e)))?;
    let stream = TcpStream::connect_any(&ips, cp).map_err(|e| larp::format!("{ch}: {e}"))?;
    if url.https && o.proxy.is_some() {
        let req = larp::format!("CONNECT {0}:{1} HTTP/1.1\r\nHost: {0}:{1}\r\n\r\n", url.host, url.port);
        stream.write_all(req.as_bytes()).map_err(|e| dil!(larp::format!("vekil: {e}" => "proxy: {e}")))?;
        let mut resp = Vec::new();
        let mut b = [0u8; 1];
        while !resp.ends_with(b"\r\n\r\n") {
            match stream.read(&mut b) {
                Ok(1) => resp.push(b[0]),
                _ => return Err(String::from(dil!("vekil bağlantıyı kapattı", "the proxy closed the connection"))),
            }
            if resp.len() > 8192 {
                return Err(String::from(dil!("vekil yanıtı çok uzun", "the proxy's response is too long")));
            }
        }
        let first = String::from_utf8_lossy(&resp).lines().next().map(String::from).unwrap_or_default();
        if first.split(' ').nth(1) != Some("200") {
            return Err(dil!(larp::format!("vekil tüneli reddetti: {first}" => "the proxy refused the tunnel: {first}")));
        }
    }
    if !url.https {
        return Ok((Conn::Plain(stream), false));
    }
    let saved = if o.insecure { None } else { tls::load_session(&url.host, url.port, &o.trust) };
    let opts = tls::Options { extra_roots: o.extra_roots, insecure: o.insecure, session: saved.as_ref(), alpn: Some("http/1.1"), client_auth: o.client_auth, early_data: early, ..Default::default() };
    if o.insecure {
        dil!(eprintln!("fetch: uyarı: sertifika denetlenmiyor (-k)" => "fetch: warning: the certificate is not verified (-k)"));
    }
    let t = tls::connect(stream, &url.host, &opts).map_err(|e| larp::format!("{}: {e}", url.host))?;
    let mut ocsp_note = "";
    if !o.insecure && !t.resumed && !t.ocsp_good {
        match tls::check_revocation(&t.chain, o.extra_roots, o.ocsp_proxy.as_ref().map(|(h, p)| (h.as_str(), *p))) {
            tls::Revocation::Good => ocsp_note = dil!(", OCSP: geçerli (sorgulandı)", ", OCSP: valid (queried)"),
            tls::Revocation::Revoked => return Err(dil!(larp::format!("{}: sertifika iptal edilmiş (OCSP)" => "{}: the certificate has been revoked (OCSP)", url.host))),
            tls::Revocation::Unknown(why) => {
                if o.strict_revocation {
                    return Err(dil!(larp::format!("{}: iptal durumu denetlenemedi: {why} (-R)" => "{}: could not check the revocation status: {why} (-R)", url.host)));
                }
                if o.info {
                    dil!(eprintln!("OCSP: denetlenemedi ({why})" => "OCSP: could not be checked ({why})"));
                }
            }
        }
    }
    if o.info {
        let group = if t.group == tls::client::GROUP_P256 { "P-256" } else { "X25519" };
        let mut extra = String::new();
        if t.resumed {
            extra.push_str(dil!(", oturum sürdürüldü", ", session resumed"));
        }
        if t.ocsp_good {
            extra.push_str(dil!(", OCSP: geçerli", ", OCSP: valid"));
        }
        if t.early_accepted {
            extra.push_str(dil!(", 0-RTT kabul edildi", ", 0-RTT accepted"));
        } else if early.is_some() && t.resumed {
            extra.push_str(dil!(", 0-RTT reddedildi", ", 0-RTT rejected"));
        }
        extra.push_str(ocsp_note);
        dil!(eprintln!("{}, {}, {group}, sertifika: {}{extra}" => "{}, {}, {group}, certificate: {}{extra}", t.version(), t.suite_name(), t.peer_name));
    }
    let accepted = t.early_accepted;
    Ok((Conn::Tls(t), accepted))
}

/// Açık bağlantı (yeniden kullanım için) ve anahtarı
struct Pool {
    key: String,
    reader: Option<Reader<Conn>>,
    port: u16,
}

impl Pool {
    fn close(&mut self, trust: &str) {
        if let Some(mut r) = self.reader.take()
            && let Conn::Tls(t) = &mut r.io
        {
            if let Some(s) = t.sessions.last() {
                tls::save_session(s, self.port, trust);
            }
            t.close();
        }
    }
}

struct Outcome {
    status: u16,
    bytes: u64,
    /// Yönlendirme hedefi
    location: Option<String>,
}

/// Bir istek gönderir, yanıt gövdesini `out`a yazar.
fn request(pool: &mut Pool, url: &Url, method: &str, data: Option<&[u8]>, o: &Opts, out: &mut dyn FnMut(&[u8]) -> bool, follow: bool) -> Result<Outcome, String> {
    let key = larp::format!("{}://{}:{}", if url.https { "https" } else { "http" }, url.host, url.port);
    let default_port = if url.https { 443 } else { 80 };
    let host_hdr = if url.port == default_port { url.host.clone() } else { larp::format!("{}:{}", url.host, url.port) };
    let target = if o.proxy.is_some() && !url.https { larp::format!("http://{}{}", host_hdr, url.path) } else { url.path.clone() };
    let mut req = larp::format!("{method} {target} HTTP/1.1\r\nHost: {host_hdr}\r\nUser-Agent: larp-fetch/1.1\r\nAccept: */*\r\n");
    if let Some(d) = data {
        req.push_str(&larp::format!("Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n", d.len()));
    }
    req.push_str("\r\n");
    let mut reused = false;
    let mut early_sent = false;
    if pool.key != key || pool.reader.is_none() {
        pool.close(&o.trust);
        // 0-RTT yalnızca gövdesiz GET için (yeniden oynatılabilir)
        let early = (o.early && url.https && method == "GET" && data.is_none()).then_some(req.as_bytes());
        let (conn, accepted) = connect(url, o, early)?;
        early_sent = accepted;
        pool.reader = Some(Reader::new(conn));
        pool.key = key;
        pool.port = url.port;
    } else {
        reused = true;
        if o.info {
            dil!(eprintln!("(bağlantı yeniden kullanılıyor)" => "(reusing the connection)"));
        }
    }
    let r = pool.reader.as_mut().unwrap();
    let mut send = || -> Result<(), ()> {
        if early_sent {
            return Ok(());
        }
        r.io.write_all(req.as_bytes())?;
        if let Some(d) = data {
            r.io.write_all(d)?;
        }
        Ok(())
    };
    if send().is_err() {
        if reused {
            // Sunucu boşta bağlantıyı kapatmış olabilir: yeniden bağlan
            pool.reader = None;
            return request(pool, url, method, data, o, out, follow);
        }
        return Err(String::from(dil!("istek gönderilemedi", "could not send the request")));
    }
    let r = pool.reader.as_mut().unwrap();
    let head: Head = match r.head(64 * 1024) {
        Ok(Some(h)) => h,
        Ok(None) if reused => {
            pool.reader = None;
            return request(pool, url, method, data, o, out, follow);
        }
        Ok(None) => return Err(String::from(dil!("sunucu yanıt vermeden kapattı", "the server closed the connection without responding"))),
        Err(e) => return Err(larp::format!("{e}")),
    };
    let (version, status, _) = head.status_line().ok_or(dil!("geçersiz durum satırı", "invalid status line"))?;
    let version = String::from(version);
    if o.info {
        eprintln!("{}", head.first);
        for (k, v) in &head.headers {
            eprintln!("{k}: {v}");
        }
        eprintln!();
    }
    let kind = http::response_body(&head, method == "HEAD").map_err(|e| larp::format!("{e}"))?;
    let redirect = follow && matches!(status, 301 | 302 | 303 | 307 | 308);
    let location = head.get("location").map(String::from);
    let mut total = 0u64;
    let length = match kind {
        Body::Length(n) => Some(n),
        _ => None,
    };
    let start = time::monotonic_ns();
    let mut last_report = start;
    let mut reported = false;
    let quiet = o.quiet;
    let r2 = pool.reader.as_mut().unwrap();
    let res = r2.body(kind, u64::MAX, &mut |d| {
        if redirect {
            return true; // yönlendirme gövdesi atılır
        }
        total += d.len() as u64;
        let ok = out(d);
        let now = time::monotonic_ns();
        if !quiet && now - last_report >= 250_000_000 {
            last_report = now;
            match length {
                Some(l) if l > 0 => dil!(eprint!("\r{} / {} bayt (%{})   " => "\r{} / {} bytes ({}%)   ", total, l, total * 100 / l)),
                _ => dil!(eprint!("\r{} bayt   " => "\r{} bytes   ", total)),
            }
            reported = true;
        }
        ok
    });
    if reported {
        eprintln!();
    }
    res.map_err(|e| dil!(larp::format!("okuma: {e}" => "read: {e}")))?;
    if kind == Body::UntilClose || !http::keep_alive(&head, &version) {
        pool.close(&o.trust);
    }
    if !quiet && !redirect {
        let ms = ((time::monotonic_ns() - start) / 1_000_000).max(1);
        dil!(eprintln!("{} bayt indirildi ({} ms, {} KB/s), durum {}" => "{} bytes downloaded ({} ms, {} KB/s), status {}", total, ms, total * 1000 / ms / 1024, status));
    }
    if !(200..400).contains(&status) {
        dil!(eprintln!("fetch: sunucu yanıtı: {}" => "fetch: server response: {}", head.first));
    }
    Ok(Outcome { status, bytes: total, location: if redirect { location } else { None } })
}

fn main() -> i32 {
    let args = cli::parse("ocxdEK");
    if args.help_requested() || args.free.is_empty() {
        cli::usage(
            dil!("fetch [-o DOSYA | -O] [-i] [-q] [-c KÖKLER.pem] [-k] [-R] [-0] [-E SERTİFİKA [-K ANAHTAR]] [-x VEKİL] [-d VERİ] URL...\n  HTTP/1.1 ya da HTTPS (TLS 1.3 ya da 1.2) ile indirir; yönlendirmeleri izler.\n  -o  çıktıyı dosyaya yaz (tek URL)\n  -O  her URL'yi kendi adıyla kaydet (aynı sunucuya tek bağlantı)\n  -i  yanıt başlıklarını ve TLS bilgisini de göster\n  -q  ilerleme yazma\n  -c  ek güvenilen kök sertifikalar (PEM; sistem kökleri: /etc/ssl/certs.pem)\n  -k  sertifikayı denetleme (güvensiz; yalnızca deneme için)\n  -R  iptal durumu (OCSP) denetlenemezse reddet\n  -E  sunucu isterse gönderilecek istemci sertifikası (PEM)\n  -K  istemci sertifikasının gizli anahtarı (PEM; verilmezse -E dosyasında aranır)\n  -0  saklı oturumla GET isteğini 0-RTT (erken veri) olarak gönder\n  -x  vekil sunucu (http://ad:port); verilmezse https_proxy / http_proxy\n  -d  VERİ'yi POST ile gönder\n  -L  yönlendirmeleri izleme", "fetch [-o FILE | -O] [-i] [-q] [-c ROOTS.pem] [-k] [-R] [-0] [-E CERTIFICATE [-K KEY]] [-x PROXY] [-d DATA] URL...\n  Downloads over HTTP/1.1 or HTTPS (TLS 1.3 or 1.2); follows redirects.\n  -o  write the output to a file (single URL)\n  -O  save each URL under its own name (one connection per server)\n  -i  also show the response headers and TLS information\n  -q  do not show progress\n  -c  extra trusted root certificates (PEM; system roots: /etc/ssl/certs.pem)\n  -k  do not verify the certificate (insecure; for testing only)\n  -R  refuse if the revocation status (OCSP) cannot be checked\n  -E  client certificate to send if the server asks for one (PEM)\n  -K  private key of the client certificate (PEM; looked up in the -E file if not given)\n  -0  send the GET request as 0-RTT (early data) with a saved session\n  -x  proxy server (http://name:port); https_proxy / http_proxy if not given\n  -d  send DATA with POST\n  -L  do not follow redirects"),
        );
        return if args.free.is_empty() { 2 } else { 0 };
    }
    if args.value('o').is_some() && args.free.len() > 1 {
        cli::fail(dil!("-o tek URL ile kullanılır; birden çok URL için -O", "-o takes a single URL; use -O for several"));
    }
    let env_proxy = |names: &[&str]| names.iter().find_map(|n| larp::env::var(n).filter(|v| !v.is_empty()));
    let save_each = args.has('O');
    let to_file = args.value('o').is_some() || save_each;
    let mut trust = tls::trust_tag(args.value('c'));
    let client_auth = match args.value('E') {
        Some(cert) => match tls::load_client_auth(cert, args.value('K')) {
            Ok(a) => {
                // İstemci kimliğiyle kurulan oturum yalnızca aynı kimlikle sürdürülsün
                trust.push_str(&larp::format!("-e{}", &larp::crypto::hex(&larp::crypto::sha256(&a.chain[0]))[..12]));
                Some(a)
            }
            Err(e) => cli::fail(e),
        },
        None if args.value('K').is_some() => cli::fail(dil!("-K yalnızca -E ile kullanılır", "-K can only be used with -E")),
        None => None,
    };
    let data = args.value('d').map(|d| d.as_bytes().to_vec());
    let method = if data.is_some() { "POST" } else { "GET" };
    let mut pool = Pool { key: String::new(), reader: None, port: 0 };
    let mut status_all = 0;
    for url_s in &args.free {
        let mut url_s = String::from(*url_s);
        let mut redirects = 0;
        let mut method = method;
        let mut body = data.as_deref();
        loop {
            let Some(url) = parse_url(&url_s) else {
                cli::fail(dil!(larp::format!("geçersiz ya da desteklenmeyen URL: {url_s}" => "invalid or unsupported URL: {url_s}")));
            };
            let proxy = match args.value('x').map(String::from).or_else(|| if url.https { env_proxy(&["https_proxy", "HTTPS_PROXY"]) } else { env_proxy(&["http_proxy", "HTTP_PROXY"]) }) {
                Some(p) => match parse_url(&p) {
                    Some(u) if !u.https => Some((u.host, u.port)),
                    _ => cli::fail(dil!(larp::format!("geçersiz vekil: {p} (http://ad:port bekleniyordu)" => "invalid proxy: {p} (expected http://name:port)"))),
                },
                None => None,
            };
            let o = Opts {
                info: args.has('i'),
                quiet: args.has('q') || !to_file,
                insecure: args.has('k'),
                extra_roots: args.value('c'),
                proxy,
                trust: trust.clone(),
                ocsp_proxy: env_proxy(&["http_proxy", "HTTP_PROXY"]).and_then(|p| parse_url(&p)).filter(|u| !u.https).map(|u| (u.host, u.port)),
                strict_revocation: args.has('R'),
                client_auth: client_auth.as_ref(),
                early: args.has('0'),
            };
            if !o.quiet {
                dil!(eprintln!("{}:{} adresine bağlanılıyor..." => "connecting to {}:{}...", url.host, url.port));
            }
            let name = match args.value('o') {
                Some(p) => Some(String::from(p)),
                None if save_each => {
                    let base = url.path.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
                    Some(String::from(if base.is_empty() { "index.html" } else { base }))
                }
                None => None,
            };
            let file = match &name {
                Some(p) => match File::create(p) {
                    Ok(f) => Some(f),
                    Err(e) => cli::fail(larp::format!("{p}: {e}")),
                },
                None => None,
            };
            let mut write = |d: &[u8]| -> bool {
                match &file {
                    Some(f) => f.write_all(d).is_ok(),
                    None => io::write_all(1, d).is_ok(),
                }
            };
            let outcome = match request(&mut pool, &url, method, body, &o, &mut write, !args.has('L')) {
                Ok(x) => x,
                Err(e) => cli::fail(e),
            };
            if let Some(loc) = outcome.location {
                redirects += 1;
                if redirects > 5 {
                    cli::fail(dil!("çok fazla yönlendirme", "too many redirects"));
                }
                let next = http::resolve_location(&url_s, &loc);
                if !o.quiet || o.info {
                    dil!(eprintln!("yönlendirme ({}): {next}" => "redirect ({}): {next}", outcome.status));
                }
                // 303 ve (geleneksel olarak) 301/302 POST'u GET'e çevirir
                if matches!(outcome.status, 301 | 302 | 303) {
                    method = "GET";
                    body = None;
                }
                url_s = next;
                continue;
            }
            if save_each && !o.quiet {
                println!("{} → {}", url_s, name.unwrap_or_default());
            }
            let _ = outcome.bytes;
            if !(200..300).contains(&outcome.status) {
                status_all = 1;
            }
            break;
        }
    }
    pool.close(&trust);
    status_all
}
