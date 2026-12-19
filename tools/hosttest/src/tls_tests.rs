//! liblarp::tls: X.509 ayrıştırma ve zincir doğrulama, gerçek kök deposu ve
//! `openssl s_server`'a karşı TLS 1.3 el sıkışması (openssl yoksa atlanır).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::tls::client::{self, Client, Config, Transport};
use crate::tls::x509::{self, Certificate, ChainError};

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn have_openssl() -> bool {
    Command::new("openssl").arg("version").output().is_ok_and(|o| o.status.success())
}

fn sh(dir: &Path, cmd: &str) {
    let st = Command::new("sh").arg("-c").arg(cmd).current_dir(dir).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    assert!(st.success(), "komut başarısız: {cmd}");
}

/// Kök (RSA 3072) → ara (ECDSA P-384) → yapraklar (ECDSA P-256 ve RSA 2048)
fn make_pki(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("larp-tls-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("ca.ext"),
        "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign,cRLSign\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("leaf.ext"),
        "basicConstraints=CA:FALSE\nsubjectAltName=DNS:localhost,DNS:*.larp.test,IP:127.0.0.1\n",
    )
    .unwrap();
    sh(&dir, "openssl req -x509 -newkey rsa:3072 -nodes -keyout root.key -out root.pem -days 30 -subj '/CN=Larp Test Root' -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign");
    sh(&dir, "openssl ecparam -name secp384r1 -genkey -noout -out int.key");
    sh(&dir, "openssl req -new -key int.key -out int.csr -subj '/CN=Larp Test Intermediate'");
    sh(&dir, "openssl x509 -req -in int.csr -CA root.pem -CAkey root.key -CAcreateserial -out int.pem -days 30 -sha384 -extfile ca.ext");
    sh(&dir, "openssl ecparam -name prime256v1 -genkey -noout -out ec.key");
    sh(&dir, "openssl req -new -key ec.key -out ec.csr -subj '/CN=localhost'");
    sh(&dir, "openssl x509 -req -in ec.csr -CA int.pem -CAkey int.key -CAcreateserial -out ec.pem -days 30 -sha256 -extfile leaf.ext");
    sh(&dir, "openssl genrsa -out rsa.key 2048");
    sh(&dir, "openssl req -new -key rsa.key -out rsa.csr -subj '/CN=localhost'");
    sh(&dir, "openssl x509 -req -in rsa.csr -CA root.pem -CAkey root.key -CAcreateserial -out rsa.pem -days 30 -sha256 -extfile leaf.ext");
    sh(&dir, "cat ec.pem int.pem > ec-chain.pem");
    dir
}

fn pem(dir: &Path, name: &str) -> Vec<Vec<u8>> {
    x509::parse_pem(&std::fs::read_to_string(dir.join(name)).unwrap())
}

#[test]
fn system_roots_parse_and_self_verify() {
    let Ok(text) = std::fs::read_to_string("/etc/ssl/certs/ca-certificates.crt") else { return };
    let roots = x509::parse_pem(&text);
    assert!(roots.len() > 50);
    let (mut parsed, mut verified, mut supported) = (0, 0, 0);
    for r in &roots {
        let Some(c) = Certificate::parse(r) else { continue };
        parsed += 1;
        if c.sig_alg.is_some() && c.key.is_some() {
            supported += 1;
            if c.signed_by(&c) {
                verified += 1;
            }
        }
    }
    assert_eq!(parsed, roots.len(), "bazı kökler çözümlenemedi");
    // Kendinden imzalı kökler (desteklenen algoritmalarla) kendi imzalarını doğrulamalı
    assert_eq!(verified, supported, "{verified}/{supported} kök imzası doğrulandı");
    assert!(supported * 10 >= roots.len() * 9, "desteklenen kök oranı düşük: {supported}/{}", roots.len());
}

#[test]
fn chain_verification() {
    if !have_openssl() {
        return;
    }
    let dir = make_pki("chain");
    let roots = pem(&dir, "root.pem");
    let chain_der = pem(&dir, "ec-chain.pem");
    let chain: Vec<&[u8]> = chain_der.iter().map(|c| c.as_slice()).collect();
    let t = now();
    assert_eq!(x509::verify_chain(&chain, &roots, "localhost", t), Ok(()));
    assert_eq!(x509::verify_chain(&chain, &roots, "a.larp.test", t), Ok(()));
    assert_eq!(x509::verify_chain(&chain, &roots, "127.0.0.1", t), Ok(()));
    assert!(matches!(x509::verify_chain(&chain, &roots, "a.b.larp.test", t), Err(ChainError::NameMismatch(_))));
    assert!(matches!(x509::verify_chain(&chain, &roots, "example.com", t), Err(ChainError::NameMismatch(_))));
    assert!(matches!(x509::verify_chain(&chain, &roots, "localhost", t + 90 * 86400), Err(ChainError::Expired(_))));
    assert!(matches!(x509::verify_chain(&chain, &roots, "localhost", t - 86400), Err(ChainError::NotYetValid(_))));
    // Ara sertifika eksik
    assert!(matches!(x509::verify_chain(&chain[..1], &roots, "localhost", t), Err(ChainError::UnknownIssuer(_))));
    // Başka bir kök
    let other = make_pki("other");
    assert!(matches!(x509::verify_chain(&chain, &pem(&other, "root.pem"), "localhost", t), Err(ChainError::UnknownIssuer(_))));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&other);
}

struct Tcp(TcpStream);

impl Transport for Tcp {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        self.0.read(buf).map_err(|_| ())
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), ()> {
        Write::write_all(&mut self.0, data).map_err(|_| ())
    }
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `openssl s_server`'ı tek bağlantı için başlatır (`-www`: durum sayfası döner).
fn s_server(dir: &Path, cert: &str, key: &str, chain: Option<&str>, suites: &str) -> (Server, u16) {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut cmd = Command::new("openssl");
    cmd.args(["s_server", "-accept", &port.to_string(), "-cert", cert, "-key", key, "-tls1_3", "-ciphersuites", suites, "-www", "-naccept", "1"]);
    if let Some(c) = chain {
        cmd.args(["-cert_chain", c]);
    }
    let mut srv = Server(cmd.current_dir(dir).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
    // Sunucu "ACCEPT" yazınca hazırdır (bağlanarak yoklamak tek kabulü tüketirdi)
    let mut line = String::new();
    let mut out = std::io::BufReader::new(srv.0.stdout.take().unwrap());
    while std::io::BufRead::read_line(&mut out, &mut line).unwrap_or(0) > 0 && !line.contains("ACCEPT") {
        line.clear();
    }
    (srv, port)
}

fn https_get(dir: &Path, cert: &str, key: &str, chain: Option<&str>, suites: &str, offer: &[u16], host: &str) -> Result<(String, String), client::Error> {
    let (_srv, port) = s_server(dir, cert, key, chain, suites);
    let roots = pem(dir, "root.pem");
    let cfg = Config { server_name: host, roots: &roots, now: now(), verify: true, suites: offer, alpn: None };
    let mut random = [0u8; 96];
    for (i, b) in random.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(37).wrapping_add(now() as u8);
    }
    let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut c = Client::connect(Tcp(tcp), &cfg, &random)?;
    c.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
    let mut body = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = c.read(&mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    Ok((c.suite_name().to_string(), String::from_utf8_lossy(&body).into_owned()))
}

#[test]
fn handshake_against_openssl() {
    if !have_openssl() {
        return;
    }
    let dir = make_pki("hs");
    let both = [client::TLS_CHACHA20_POLY1305_SHA256, client::TLS_AES_128_GCM_SHA256];
    // ECDSA P-256 yaprak + P-384 ara, ChaCha20-Poly1305
    let (suite, body) = https_get(&dir, "ec.pem", "ec.key", Some("int.pem"), "TLS_CHACHA20_POLY1305_SHA256", &both, "localhost").unwrap();
    assert_eq!(suite, "TLS_CHACHA20_POLY1305_SHA256");
    assert!(body.contains("HTTP/1.0 200 ok"), "yanıt:\n{body}");
    assert!(body.contains("TLSv1.3"), "yanıt:\n{body}");
    // RSA yaprak (CertificateVerify: RSA-PSS), AES-128-GCM
    let (suite, body) = https_get(&dir, "rsa.pem", "rsa.key", None, "TLS_AES_128_GCM_SHA256", &both, "localhost").unwrap();
    assert_eq!(suite, "TLS_AES_128_GCM_SHA256");
    assert!(body.contains("HTTP/1.0 200 ok"));
    // Yanlış ad reddedilir
    let r = https_get(&dir, "ec.pem", "ec.key", Some("int.pem"), "TLS_CHACHA20_POLY1305_SHA256", &both, "example.com");
    assert!(matches!(r, Err(client::Error::Certificate(ChainError::NameMismatch(_)))), "{r:?}");
    // Ara sertifikayı göndermeyen sunucu reddedilir
    let r = https_get(&dir, "ec.pem", "ec.key", None, "TLS_CHACHA20_POLY1305_SHA256", &both, "localhost");
    assert!(matches!(r, Err(client::Error::Certificate(ChainError::UnknownIssuer(_)))), "{r:?}");
    // Ortak şifre takımı yok: sunucu handshake_failure uyarısı gönderir
    let r = https_get(&dir, "ec.pem", "ec.key", Some("int.pem"), "TLS_AES_256_GCM_SHA384", &both, "localhost");
    assert!(matches!(r, Err(client::Error::Alert(40))), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// İsteğe bağlı: HTTPS_PROXY üzerinden (CONNECT) gerçek bir sunucuya bağlanır.
/// `LARP_TLS_HOST=github.com LARP_TLS_ROOTS=/etc/ssl/certs/ca-certificates.crt
///  cargo test --target <ana makine> -- --ignored real_server`
#[test]
#[ignore]
fn real_server_via_proxy() {
    let host = std::env::var("LARP_TLS_HOST").unwrap_or_else(|_| "github.com".into());
    let roots_path = std::env::var("LARP_TLS_ROOTS").unwrap_or_else(|_| "/etc/ssl/certs/ca-certificates.crt".into());
    let roots = x509::parse_pem(&std::fs::read_to_string(&roots_path).unwrap());
    let proxy = std::env::var("HTTPS_PROXY").or_else(|_| std::env::var("https_proxy")).ok();
    let mut tcp = match &proxy {
        Some(p) => {
            let addr = p.trim_start_matches("http://").trim_end_matches('/');
            let mut s = TcpStream::connect(addr).unwrap();
            write!(s, "CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n").unwrap();
            let mut resp = Vec::new();
            let mut b = [0u8; 1];
            while !resp.ends_with(b"\r\n\r\n") {
                s.read_exact(&mut b).unwrap();
                resp.push(b[0]);
            }
            let line = String::from_utf8_lossy(&resp);
            assert!(line.starts_with("HTTP/1.1 200") || line.starts_with("HTTP/1.0 200"), "vekil: {line}");
            s
        }
        None => TcpStream::connect((host.as_str(), 443)).unwrap(),
    };
    tcp.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let cfg = Config {
        server_name: &host,
        roots: &roots,
        now: now(),
        verify: true,
        suites: &[client::TLS_CHACHA20_POLY1305_SHA256, client::TLS_AES_128_GCM_SHA256],
        alpn: Some("http/1.1"),
    };
    let mut random = [0u8; 96];
    std::fs::File::open("/dev/urandom").unwrap().read_exact(&mut random).unwrap();
    let mut c = Client::connect(Tcp(tcp), &cfg, &random).unwrap_or_else(|e| panic!("{host}: {e}"));
    c.write_all(format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut body = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n) = c.read(&mut buf) {
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    let text = String::from_utf8_lossy(&body);
    println!("{host}: {} · sertifika {} · ALPN {:?} · {} bayt\n{}", c.suite_name(), c.peer_name, c.alpn, body.len(), text.lines().next().unwrap_or(""));
    assert!(text.starts_with("HTTP/1.1 "), "{text}");
}
