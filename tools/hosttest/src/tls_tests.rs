//! liblarp::tls: X.509 ayrıştırma ve zincir doğrulama, gerçek kök deposu ve
//! `openssl s_server`'a karşı TLS 1.3 el sıkışması (openssl yoksa atlanır).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::tls::client::{self, Client, Config, Transport};
use crate::tls::v12;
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
    s_server_ex(dir, cert, key, chain, suites, &[], 1)
}

fn s_server_ex(dir: &Path, cert: &str, key: &str, chain: Option<&str>, suites: &str, extra: &[&str], naccept: u32) -> (Server, u16) {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut cmd = Command::new("openssl");
    cmd.args(["s_server", "-accept", &port.to_string(), "-cert", cert, "-key", key, "-tls1_3", "-ciphersuites", suites, "-www", "-naccept", &naccept.to_string()]);
    cmd.args(extra);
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
    // Çıkışı okumayı sürdür: boru kapanırsa sunucu sonraki satırda SIGPIPE ile ölür
    std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    (srv, port)
}

fn rng() -> impl FnMut(&mut [u8]) {
    let mut f = std::fs::File::open("/dev/urandom").unwrap();
    move |b: &mut [u8]| f.read_exact(b).unwrap()
}

/// Bir bağlantı: GET / gönderir, yanıtı okur. (istemci bilgisi, gövde)
fn get_once(port: u16, roots: &[Vec<u8>], host: &str, offer: &[u16], session: Option<&client::Session>) -> Result<(Client<Tcp>, String), client::Error> {
    let cfg = Config { server_name: host, roots, now: now(), verify: true, suites: offer, alpn: None, session, client_auth: None, early_data: None };
    let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut c = Client::connect(Tcp(tcp), &cfg, &mut rng())?;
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
    Ok((c, String::from_utf8_lossy(&body).into_owned()))
}

fn https_get(dir: &Path, cert: &str, key: &str, chain: Option<&str>, suites: &str, offer: &[u16], host: &str) -> Result<(String, String), client::Error> {
    let (_srv, port) = s_server(dir, cert, key, chain, suites);
    let roots = pem(dir, "root.pem");
    let (c, body) = get_once(port, &roots, host, offer, None)?;
    Ok((c.suite_name().to_string(), body))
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
    let tcp = match &proxy {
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
        suites: &[client::TLS_CHACHA20_POLY1305_SHA256, client::TLS_AES_128_GCM_SHA256, client::TLS_AES_256_GCM_SHA384],
        alpn: Some("http/1.1"),
        session: None,
        client_auth: None,
        early_data: None,
    };
    let mut c = Client::connect(Tcp(tcp), &cfg, &mut rng()).unwrap_or_else(|e| panic!("{host}: {e}"));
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
    println!(
        "{host}: {} · sertifika {} · ALPN {:?} · OCSP {} · {} bilet · {} bayt\n{}",
        c.suite_name(),
        c.peer_name,
        c.alpn,
        c.ocsp_good,
        c.sessions.len(),
        body.len(),
        text.lines().next().unwrap_or("")
    );
    assert!(text.starts_with("HTTP/1.1 "), "{text}");
}

const ALL: [u16; 3] = [client::TLS_CHACHA20_POLY1305_SHA256, client::TLS_AES_128_GCM_SHA256, client::TLS_AES_256_GCM_SHA384];

#[test]
fn aes256_hrr_p256_and_resumption() {
    if !have_openssl() {
        return;
    }
    let dir = make_pki("adv");
    let roots = pem(&dir, "root.pem");
    // AES-256-GCM-SHA384 (SHA-384 anahtar çizelgesi)
    let (_s, port) = s_server(&dir, "ec.pem", "ec.key", Some("int.pem"), "TLS_AES_256_GCM_SHA384");
    let (c, body) = get_once(port, &roots, "localhost", &ALL, None).unwrap();
    assert_eq!(c.suite_name(), "TLS_AES_256_GCM_SHA384");
    assert!(body.contains("TLS_AES_256_GCM_SHA384"), "{body}");
    // Sunucu yalnızca P-256 kabul ediyor: HelloRetryRequest → P-256 anahtar paylaşımı
    for suites in ["TLS_CHACHA20_POLY1305_SHA256", "TLS_AES_256_GCM_SHA384"] {
        let (_s, port) = s_server_ex(&dir, "rsa.pem", "rsa.key", None, suites, &["-groups", "P-256"], 1);
        let (c, body) = get_once(port, &roots, "localhost", &ALL, None).unwrap();
        assert_eq!(c.group, client::GROUP_P256, "{suites}");
        assert!(body.contains("HTTP/1.0 200 ok"), "{body}");
    }
    // Oturum sürdürme: ilk bağlantıda bilet, ikincide PSK (sertifika gönderilmez)
    for suites in ["TLS_CHACHA20_POLY1305_SHA256", "TLS_AES_256_GCM_SHA384"] {
        let (_s, port) = s_server_ex(&dir, "ec.pem", "ec.key", Some("int.pem"), suites, &[], 2);
        let (c1, _) = get_once(port, &roots, "localhost", &ALL, None).unwrap();
        assert!(!c1.resumed);
        let session = c1.sessions.first().cloned().expect("sunucu bilet göndermedi");
        drop(c1); // s_server tek iş parçacıklı: ilk bağlantı kapanmadan ikinciyi kabul etmez
        let restored = client::Session::from_bytes(&session.to_bytes()).unwrap();
        assert_eq!(restored, session);
        let (c2, body) = get_once(port, &roots, "localhost", &ALL, Some(&restored)).unwrap();
        assert!(c2.resumed, "{suites}: oturum sürdürülmedi");
        assert_eq!(c2.peer_name, "localhost");
        assert!(body.contains("Reused") || body.contains("reused") || body.contains("Resumption"), "{body}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// openssl ocsp ile yaprak için (iyi ya da iptal) yanıt üretir.
fn ocsp_response(dir: &Path, leaf: &str, issuer: &str, issuer_key: &str, revoked: bool, out: &str) {
    let serial = String::from_utf8(Command::new("openssl").args(["x509", "-serial", "-noout", "-in", leaf]).current_dir(dir).output().unwrap().stdout)
        .unwrap()
        .trim()
        .trim_start_matches("serial=")
        .to_string();
    let line = if revoked {
        format!("R\t301231235959Z\t240101000000Z\t{serial}\tunknown\t/CN=localhost\n")
    } else {
        format!("V\t301231235959Z\t\t{serial}\tunknown\t/CN=localhost\n")
    };
    std::fs::write(dir.join("index.txt"), line).unwrap();
    sh(dir, &format!("openssl ocsp -issuer {issuer} -cert {leaf} -reqout req.der -no_nonce"));
    sh(dir, &format!("openssl ocsp -index index.txt -rsigner {issuer} -rkey {issuer_key} -CA {issuer} -reqin req.der -respout {out} -ndays 1"));
}

#[test]
fn ocsp_stapling() {
    if !have_openssl() {
        return;
    }
    let dir = make_pki("ocsp");
    let roots = pem(&dir, "root.pem");
    ocsp_response(&dir, "ec.pem", "int.pem", "int.key", false, "good.der");
    ocsp_response(&dir, "ec.pem", "int.pem", "int.key", true, "revoked.der");
    ocsp_response(&dir, "rsa.pem", "root.pem", "root.key", false, "rsa-good.der");
    let run = |cert: &str, key: &str, chain: Option<&str>, staple: Option<&str>| {
        let extra: Vec<&str> = staple.map(|f| vec!["-status_file", f]).unwrap_or_default();
        let (_s, port) = s_server_ex(&dir, cert, key, chain, "TLS_CHACHA20_POLY1305_SHA256", &extra, 1);
        get_once(port, &roots, "localhost", &ALL, None).map(|(c, _)| c.ocsp_good)
    };
    assert_eq!(run("ec.pem", "ec.key", Some("int.pem"), Some("good.der")), Ok(true));
    assert_eq!(run("rsa.pem", "rsa.key", None, Some("rsa-good.der")), Ok(true));
    let r = run("ec.pem", "ec.key", Some("int.pem"), Some("revoked.der"));
    assert!(matches!(r, Err(client::Error::Certificate(ChainError::Revoked(_)))), "{r:?}");
    // Başka sertifikanın yanıtı: bu yaprak için yanıt yok
    let r = run("ec.pem", "ec.key", Some("int.pem"), Some("rsa-good.der"));
    assert!(matches!(r, Err(client::Error::Certificate(ChainError::BadOcsp(_)))), "{r:?}");
    // Zımba yoksa bağlantı kabul edilir (tarayıcılardaki gibi yumuşak denetim)
    assert_eq!(run("ec.pem", "ec.key", Some("int.pem"), None), Ok(false));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn client_key_signatures_verified_by_openssl() {
    if !have_openssl() {
        return;
    }
    use crate::crypto::{ecdsa, rsa};
    let dir = std::env::temp_dir().join(format!("larp-sign-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    sh(&dir, "openssl genrsa -out rsa.key 2048");
    sh(&dir, "openssl rsa -in rsa.key -traditional -out rsa1.key");
    sh(&dir, "openssl ecparam -name secp384r1 -genkey -noout -out ec384.key");
    sh(&dir, "openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out ec256.key");
    let msg = b"Larp istemci sertifikasi imza denemesi";
    std::fs::write(dir.join("msg"), msg).unwrap();
    for (name, hash) in [("rsa.key", "sha256"), ("rsa1.key", "sha384"), ("ec384.key", "sha384"), ("ec256.key", "sha256")] {
        sh(&dir, &format!("openssl pkey -in {name} -pubout -out pub.pem"));
        let key = x509::parse_private_key(&std::fs::read_to_string(dir.join(name)).unwrap()).expect(name);
        let (alg, digest) = match hash {
            "sha256" => (rsa::HashAlg::Sha256, crate::crypto::sha2::sha256(msg).to_vec()),
            _ => (rsa::HashAlg::Sha384, rsa::HashAlg::Sha384.digest(msg)),
        };
        let (sig, opts) = match &key {
            x509::PrivateKey::Ec { curve, d } => {
                let (r, s) = ecdsa::sign(*curve, d, &digest).unwrap();
                (ecdsa::der_sig(&r, &s), String::new())
            }
            x509::PrivateKey::Rsa { n, d } => {
                let salt = vec![0x5a; alg.len()];
                let sig = rsa::PrivateKey { n, d }.sign_pss(alg, msg, &salt).unwrap();
                (sig, format!("-sigopt rsa_padding_mode:pss -sigopt rsa_pss_saltlen:{}", alg.len()))
            }
        };
        std::fs::write(dir.join("sig"), &sig).unwrap();
        sh(&dir, &format!("openssl dgst -{hash} {opts} -verify pub.pem -signature sig msg"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn client_certificate_against_openssl() {
    if !have_openssl() {
        return;
    }
    let dir = make_pki("cc");
    std::fs::write(dir.join("client.ext"), "basicConstraints=CA:FALSE\nextendedKeyUsage=clientAuth\n").unwrap();
    for (name, keygen) in [
        ("cc-ec", "openssl ecparam -name prime256v1 -genkey -noout -out cc-ec.key"),
        ("cc-p384", "openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-384 -out cc-p384.key"),
        ("cc-rsa", "openssl genrsa -out cc-rsa.key 2048"),
    ] {
        sh(&dir, keygen);
        sh(&dir, &format!("openssl req -new -key {name}.key -out {name}.csr -subj '/CN=istemci-{name}'"));
        sh(&dir, &format!("openssl x509 -req -in {name}.csr -CA root.pem -CAkey root.key -CAcreateserial -out {name}.pem -days 30 -extfile client.ext"));
    }
    let roots = pem(&dir, "root.pem");
    let offer = [client::TLS_AES_128_GCM_SHA256];
    let connect = |auth: Option<&client::ClientAuth>| -> Result<String, client::Error> {
        let (_srv, port) = s_server_ex(&dir, "ec.pem", "ec.key", Some("int.pem"), "TLS_AES_128_GCM_SHA256", &["-Verify", "1", "-CAfile", "root.pem"], 1);
        let cfg = Config { server_name: "localhost", roots: &roots, now: now(), verify: true, suites: &offer, alpn: None, session: None, client_auth: auth, early_data: None };
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut c = Client::connect(Tcp(tcp), &cfg, &mut rng())?;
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
        Ok(String::from_utf8_lossy(&body).into_owned())
    };
    for name in ["cc-ec", "cc-p384", "cc-rsa"] {
        let auth = client::ClientAuth {
            chain: pem(&dir, &format!("{name}.pem")),
            key: x509::parse_private_key(&std::fs::read_to_string(dir.join(format!("{name}.key"))).unwrap()).unwrap(),
        };
        let body = connect(Some(&auth)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(body.contains(&format!("istemci-{name}")), "{name}: sunucu istemci sertifikasını görmedi:\n{body}");
    }
    // Sertifikasız: sunucu certificate_required (116) ile reddeder
    let r = connect(None);
    assert!(matches!(r, Err(client::Error::Alert(116))), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn early_data_against_openssl() {
    if !have_openssl() {
        return;
    }
    use std::sync::{Arc, Mutex};
    let dir = make_pki("0rtt");
    let roots = pem(&dir, "root.pem");
    let offer = [client::TLS_AES_128_GCM_SHA256];
    // -early_data -www ile birlikte kullanılamaz: sunucu aldığını stdout'a yazar
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut srv = Server(
        Command::new("openssl")
            .args(["s_server", "-accept", &port.to_string(), "-cert", "ec.pem", "-key", "ec.key", "-cert_chain", "int.pem", "-tls1_3"])
            .args(["-ciphersuites", "TLS_AES_128_GCM_SHA256", "-early_data", "-naccept", "2"])
            .current_dir(&dir)
            .stdout(Stdio::piped())
            .stdin(Stdio::piped()) // stdin kapanırsa s_server bağlantıyı bitirir
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let log = Arc::new(Mutex::new(String::new()));
    let mut out = std::io::BufReader::new(srv.0.stdout.take().unwrap());
    let mut line = String::new();
    while std::io::BufRead::read_line(&mut out, &mut line).unwrap_or(0) > 0 && !line.contains("ACCEPT") {
        line.clear();
    }
    let l2 = log.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        while std::io::BufRead::read_line(&mut out, &mut line).unwrap_or(0) > 0 {
            l2.lock().unwrap().push_str(&line);
            line.clear();
        }
    });
    let connect = |session: Option<&client::Session>, early: Option<&[u8]>| {
        let cfg = Config { server_name: "localhost", roots: &roots, now: now(), verify: true, suites: &offer, alpn: None, session, client_auth: None, early_data: early };
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_millis(1500))).unwrap();
        let mut c = Client::connect(Tcp(tcp), &cfg, &mut rng()).unwrap();
        if c.write_all(b"handshake sonrasi\n").is_err() {
            std::thread::sleep(Duration::from_millis(300));
            panic!("yazılamadı (erken kabul: {}); sunucu:\n{}", c.early_accepted, log.lock().unwrap());
        }
        // Bileti (NewSessionTicket) işlemek için oku; sunucu yanıt vermez, zaman aşımı beklenir
        let mut buf = [0u8; 256];
        let _ = c.read(&mut buf);
        c
    };
    let first = connect(None, None);
    let session = first.sessions.last().cloned().expect("bilet yok");
    assert!(session.max_early_data > 0, "sunucu 0-RTT'ye izin vermedi");
    assert_eq!(client::Session::from_bytes(&session.to_bytes()).as_ref(), Some(&session));
    let mut first = first;
    first.close();
    let c = connect(Some(&session), Some(b"GET /erken HTTP/1.0\r\n\r\n"));
    assert!(c.resumed && c.early_accepted, "0-RTT kabul edilmedi (sürdürüldü: {})", c.resumed);
    drop(c);
    std::thread::sleep(Duration::from_millis(300));
    let text = log.lock().unwrap().clone();
    assert!(text.contains("Early data received") && text.contains("GET /erken"), "sunucu çıktısı:\n{text}");
    // Bileti tanımayan sunucu: PSK ve 0-RTT reddedilir, sunucu erken kaydı atlar, el sıkışma sürer
    let (_srv2, port2) = s_server(&dir, "ec.pem", "ec.key", Some("int.pem"), "TLS_AES_128_GCM_SHA256");
    let cfg = Config { server_name: "localhost", roots: &roots, now: now(), verify: true, suites: &offer, alpn: None, session: Some(&session), client_auth: None, early_data: Some(b"GET / HTTP/1.0\r\n\r\n") };
    let tcp = TcpStream::connect(("127.0.0.1", port2)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut c = Client::connect(Tcp(tcp), &cfg, &mut rng()).unwrap();
    assert!(!c.resumed && !c.early_accepted);
    c.write_all(b"GET / HTTP/1.0\r\n\r\n").unwrap();
    let mut body = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n) = c.read(&mut buf) {
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    assert!(String::from_utf8_lossy(&body).contains("200 ok"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Yalnızca TLS 1.2 konuşan `openssl s_server`
fn s_server12(dir: &Path, cert: &str, cipher: &str, extra: &[&str]) -> (Server, u16) {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut cmd = Command::new("openssl");
    cmd.args(["s_server", "-accept", &port.to_string(), "-cert", &format!("{cert}.pem"), "-key", &format!("{cert}.key")]);
    cmd.args(["-tls1_2", "-cipher", cipher, "-www", "-naccept", "1"]).args(extra);
    if cert == "ec" {
        cmd.args(["-cert_chain", "int.pem"]);
    }
    // Genişletilmiş ana sırsız sunucu: OpenSSL 3.0'da yalnızca ayar dosyasıyla
    let conf = dir.join("openssl.cnf");
    if conf.exists() {
        cmd.env("OPENSSL_CONF", conf);
    }
    let mut srv = Server(cmd.current_dir(dir).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
    let mut line = String::new();
    let mut out = std::io::BufReader::new(srv.0.stdout.take().unwrap());
    while std::io::BufRead::read_line(&mut out, &mut line).unwrap_or(0) > 0 && !line.contains("ACCEPT") {
        line.clear();
    }
    std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    (srv, port)
}

const WITH12: [u16; 9] = [
    client::TLS_CHACHA20_POLY1305_SHA256,
    client::TLS_AES_128_GCM_SHA256,
    client::TLS_AES_256_GCM_SHA384,
    v12::ECDHE_ECDSA_CHACHA20_POLY1305,
    v12::ECDHE_RSA_CHACHA20_POLY1305,
    v12::ECDHE_ECDSA_AES_128_GCM_SHA256,
    v12::ECDHE_RSA_AES_128_GCM_SHA256,
    v12::ECDHE_ECDSA_AES_256_GCM_SHA384,
    v12::ECDHE_RSA_AES_256_GCM_SHA384,
];

#[test]
fn tls12_against_openssl() {
    if !have_openssl() {
        return;
    }
    let dir = make_pki("v12");
    let roots = pem(&dir, "root.pem");
    let run = |cert: &str, cipher: &str, extra: &[&str], offer: &[u16], host: &str| {
        let (_s, port) = s_server12(&dir, cert, cipher, extra);
        get_once(port, &roots, host, offer, None)
    };
    // Bütün takımlar, iki anahtar türü ve iki grupla
    for (cert, kind) in [("ec", "ECDSA"), ("rsa", "RSA")] {
        for (cipher, name) in [
            ("CHACHA20-POLY1305", "CHACHA20_POLY1305_SHA256"),
            ("AES128-GCM-SHA256", "AES_128_GCM_SHA256"),
            ("AES256-GCM-SHA384", "AES_256_GCM_SHA384"),
        ] {
            for (group, id) in [("X25519", client::GROUP_X25519), ("P-256", client::GROUP_P256)] {
                let (c, body) = run(cert, &format!("ECDHE-{kind}-{cipher}"), &["-groups", group], &WITH12, "localhost")
                    .unwrap_or_else(|e| panic!("{kind} {cipher} {group}: {e}"));
                assert_eq!(c.suite_name(), format!("TLS_ECDHE_{kind}_WITH_{name}"));
                assert_eq!((c.version(), c.group), ("TLS 1.2", id));
                assert!(body.contains("HTTP/1.0 200 ok") && body.contains("TLSv1.2"), "{body}");
                assert!(body.contains("Extended master secret: yes"), "{body}");
            }
        }
    }
    // Sunucunun imza şeması: PKCS#1 ve PSS; genişletilmiş ana sırsız sunucu
    for sigalg in ["RSA+SHA256", "RSA+SHA512", "RSA-PSS+SHA384"] {
        run("rsa", "ECDHE-RSA-AES128-GCM-SHA256", &["-sigalgs", sigalg], &WITH12, "localhost").unwrap_or_else(|e| panic!("{sigalg}: {e}"));
    }
    let conf = "openssl_conf=c\n[c]\nssl_conf=s\n[s]\nsystem_default=d\n[d]\nOptions=-ExtendedMasterSecret\n";
    std::fs::write(dir.join("openssl.cnf"), conf).unwrap();
    let (_, body) = run("rsa", "ECDHE-RSA-AES128-GCM-SHA256", &[], &WITH12, "localhost").unwrap();
    std::fs::remove_file(dir.join("openssl.cnf")).unwrap();
    assert!(body.contains("Extended master secret: no"), "{body}");
    // Kimlik denetimi 1.3'teki gibi
    let r = run("ec", "ECDHE-ECDSA-AES128-GCM-SHA256", &[], &WITH12, "example.com").map(|_| ());
    assert!(matches!(r, Err(client::Error::Certificate(ChainError::NameMismatch(_)))), "{r:?}");
    ocsp_response(&dir, "ec.pem", "int.pem", "int.key", false, "good.der");
    ocsp_response(&dir, "ec.pem", "int.pem", "int.key", true, "revoked.der");
    let (c, _) = run("ec", "ECDHE-ECDSA-AES128-GCM-SHA256", &["-status_file", "good.der"], &WITH12, "localhost").unwrap();
    assert!(c.ocsp_good);
    let r = run("ec", "ECDHE-ECDSA-AES128-GCM-SHA256", &["-status_file", "revoked.der"], &WITH12, "localhost").map(|_| ());
    assert!(matches!(r, Err(client::Error::Certificate(ChainError::Revoked(_)))), "{r:?}");
    // Zayıf takımlar (CBC, RSA anahtar değişimi) ve 1.2 sunulmamışken 1.2 kabul edilmez
    for cipher in ["ECDHE-RSA-AES128-SHA256", "AES128-GCM-SHA256"] {
        let r = run("rsa", cipher, &[], &WITH12, "localhost").map(|_| ());
        assert_eq!(r, Err(client::Error::Alert(40)), "{cipher}");
    }
    let r = run("rsa", "ECDHE-RSA-AES128-GCM-SHA256", &[], &ALL, "localhost").map(|_| ());
    assert_eq!(r, Err(client::Error::Alert(70)));
    // 1.3 bilen sunucuyla hâlâ 1.3
    let (_s, port) = s_server(&dir, "ec.pem", "ec.key", Some("int.pem"), "TLS_AES_128_GCM_SHA256");
    assert_eq!(get_once(port, &roots, "localhost", &WITH12, None).unwrap().0.version(), "TLS 1.3");
    // İstemci sertifikası
    let auth = client::ClientAuth { chain: pem(&dir, "rsa.pem"), key: x509::parse_private_key(&std::fs::read_to_string(dir.join("rsa.key")).unwrap()).unwrap() };
    for (a, ok) in [(Some(&auth), true), (None, false)] {
        let (_s, port) = s_server12(&dir, "ec", "ECDHE-ECDSA-AES256-GCM-SHA384", &["-Verify", "1", "-CAfile", "root.pem"]);
        let cfg = Config { server_name: "localhost", roots: &roots, now: now(), verify: true, suites: &WITH12, alpn: None, session: None, client_auth: a, early_data: None };
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        assert_eq!(Client::connect(Tcp(tcp), &cfg, &mut rng()).is_ok(), ok);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Sunucudan gelen kayıtları değiştiren araya girme
struct Mitm<F: FnMut(usize, Vec<u8>) -> Vec<u8>> {
    s: TcpStream,
    n: usize,
    out: Vec<u8>,
    edit: F,
}

impl<F: FnMut(usize, Vec<u8>) -> Vec<u8>> Transport for Mitm<F> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        if self.out.is_empty() {
            let mut h = [0u8; 5];
            if self.s.read_exact(&mut h).is_err() {
                return Ok(0);
            }
            let mut rec = h.to_vec();
            rec.resize(5 + u16::from_be_bytes([h[3], h[4]]) as usize, 0);
            self.s.read_exact(&mut rec[5..]).map_err(|_| ())?;
            self.out = (self.edit)(self.n, rec);
            self.n += 1;
        }
        let n = buf.len().min(self.out.len());
        buf[..n].copy_from_slice(&self.out[..n]);
        self.out.drain(..n);
        Ok(n)
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), ()> {
        self.s.write_all(data).map_err(|_| ())
    }
}

#[test]
fn tls12_tampering_is_detected() {
    if !have_openssl() {
        return;
    }
    let dir = make_pki("v12mitm");
    let roots = pem(&dir, "root.pem");
    // OpenSSL her el sıkışma iletisini kendi kaydında gönderir:
    // 0 ServerHello, 1 Certificate, 2 ServerKeyExchange, 3 ServerHelloDone, 4 CCS, 5 Finished
    let run = |edit: &mut dyn FnMut(usize, Vec<u8>) -> Vec<u8>| {
        let (_s, port) = s_server12(&dir, "ec", "ECDHE-ECDSA-AES128-GCM-SHA256", &[]);
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(1000))).unwrap();
        let cfg = Config { server_name: "localhost", roots: &roots, now: now(), verify: true, suites: &WITH12, alpn: None, session: None, client_auth: None, early_data: None };
        Client::connect(Mitm { s, n: 0, out: Vec::new(), edit }, &cfg, &mut rng()).map(|_| ())
    };
    let flip = |rec: usize, at: usize| move |n: usize, mut r: Vec<u8>| {
        if n == rec {
            let at = at.min(r.len() - 1);
            r[at] ^= 1;
        }
        r
    };
    assert_eq!(run(&mut |_, r| r), Ok(()));
    let err = |r: Result<(), client::Error>, want: &str| {
        let e = r.expect_err(want).to_string();
        assert!(e.contains(want), "{want}: {e}");
    };
    err(run(&mut flip(0, 5 + 4 + 2 + 5)), "ServerKeyExchange imzası"); // sunucu random'ı imzaya girer
    err(run(&mut flip(2, 5 + 4 + 4 + 10)), "ServerKeyExchange imzası"); // anahtar noktası
    err(run(&mut flip(2, usize::MAX)), "ServerKeyExchange imzası");
    err(run(&mut flip(5, 20)), "bad_record_mac");
    // Sürüm düşürme işareti
    err(run(&mut |n, mut r| { if n == 0 { r[35..43].copy_from_slice(b"DOWNGRD\x01"); } r }), "sürüm düşürme");
    // Erken CCS, atlanan ServerKeyExchange
    err(run(&mut |n, r| if n == 1 { [&[20, 3, 3, 0, 1, 1][..], &r].concat() } else { r }), "beklenmeyen kayıt");
    err(run(&mut |n, r| if n == 2 { Vec::from([22, 3, 3, 0, 4, 14, 0, 0, 0]) } else { r }), "ServerKeyExchange bekleniyordu");
    // Rastgele bozulmalar: hata verir, çökmez
    let mut seed = 0x2545_f491u32;
    for _ in 0..40 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let (rec, at) = ((seed % 6) as usize, 5 + (seed >> 8) as usize % 700);
        let mut f = flip(rec, at);
        assert!(run(&mut f).is_err(), "kayıt {rec}, bayt {at}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
