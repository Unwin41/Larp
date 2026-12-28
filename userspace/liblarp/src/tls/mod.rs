//! TLS 1.3 (ve eski sunucular için 1.2) istemcisi ve X.509 sertifika doğrulaması.
//!
//! `der`, `x509`, `v12` ve `client` yalnızca `core`/`alloc` ve `crate::crypto`
//! kullanır (ana makine testleri onları dosya yoluyla derler); bu dosya
//! Larp'a özgü yapıştırıcıdır: TCP soketi, kök sertifikalar, saat, rastgelelik.

pub mod client;
pub mod der;
pub mod v12;
pub mod x509;

use crate::dil;
use alloc::vec::Vec;

pub use client::{Client, ClientAuth, Config, Error, Session, TLS_AES_128_GCM_SHA256, TLS_AES_256_GCM_SHA384, TLS_CHACHA20_POLY1305_SHA256};

use crate::net::TcpStream;

/// Güvenilen kök sertifikaların öntanımlı yeri (Mozilla deposu, PEM)
pub const ROOTS_PATH: &str = "/etc/ssl/certs.pem";

/// Kök sertifikaları (DER) okur.
pub fn load_roots(path: &str) -> Vec<Vec<u8>> {
    crate::fs::read_to_string(path).map(|t| x509::parse_pem(&t)).unwrap_or_default()
}

impl client::Transport for TcpStream {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        TcpStream::read(self, buf).map_err(|_| ())
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), ()> {
        TcpStream::write_all(self, data).map_err(|_| ())
    }
}

/// TCP üzerinde TLS bağlantısı
pub type TlsStream = Client<TcpStream>;

/// Öntanımlı şifre takımları: TLS 1.3, ardından yalnızca eski sunucular için TLS 1.2
pub const SUITES: [u16; 9] = [
    TLS_CHACHA20_POLY1305_SHA256,
    TLS_AES_128_GCM_SHA256,
    TLS_AES_256_GCM_SHA384,
    v12::ECDHE_ECDSA_CHACHA20_POLY1305,
    v12::ECDHE_RSA_CHACHA20_POLY1305,
    v12::ECDHE_ECDSA_AES_128_GCM_SHA256,
    v12::ECDHE_RSA_AES_128_GCM_SHA256,
    v12::ECDHE_ECDSA_AES_256_GCM_SHA384,
    v12::ECDHE_RSA_AES_256_GCM_SHA384,
];

/// Bağlantı seçenekleri
pub struct Options<'a> {
    /// Ek güvenilen kökler (PEM dosyası); None: yalnızca sistem kökleri
    pub extra_roots: Option<&'a str>,
    /// Sertifikayı denetleme (güvensiz, yalnızca deneme için)
    pub insecure: bool,
    /// Sunulan şifre takımları
    pub suites: &'a [u16],
    pub alpn: Option<&'a str>,
    /// Sürdürülecek oturum
    pub session: Option<&'a Session>,
    /// İstemci sertifikası (sunucu isterse)
    pub client_auth: Option<&'a ClientAuth>,
    /// 0-RTT verisi (bkz. `Config::early_data`)
    pub early_data: Option<&'a [u8]>,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options {
            extra_roots: None,
            insecure: false,
            suites: &SUITES,
            alpn: None,
            session: None,
            client_auth: None,
            early_data: None,
        }
    }
}

/// Kurulu TCP bağlantısı üzerinde el sıkışır. `host`: SNI ve sertifika adı.
pub fn connect(stream: TcpStream, host: &str, opts: &Options) -> Result<TlsStream, Error> {
    let mut roots = load_roots(ROOTS_PATH);
    if let Some(p) = opts.extra_roots {
        roots.extend(load_roots(p));
    }
    // Rastgelelik kaynağını baştan dene (yoksa el sıkışmaya başlamadan dur)
    let mut probe = [0u8; 8];
    if !crate::crypto::random_bytes(&mut probe) {
        return Err(Error::Protocol(dil!("rastgele sayı üretilemedi", "could not generate random numbers")));
    }
    let mut rng = |buf: &mut [u8]| {
        if !crate::crypto::random_bytes(buf) {
            dil!(panic!("tls: /dev/random okunamadı" => "tls: could not read /dev/random"));
        }
    };
    let cfg = Config {
        server_name: host,
        roots: &roots,
        now: crate::time::unix_time(),
        verify: !opts.insecure,
        suites: opts.suites,
        alpn: opts.alpn,
        session: opts.session,
        client_auth: opts.client_auth,
        early_data: opts.early_data,
    };
    Client::connect(stream, &cfg, &mut rng)
}

/// Güven ayarının etiketi: sürdürülen oturumda sertifika yeniden denetlenmez,
/// bu yüzden bilet yalnızca onu doğrulayan aynı kök kümesiyle kullanılmalı.
/// Sistem kökleri: boş; ek kök dosyası: içeriğinin SHA-256'sının başı.
pub fn trust_tag(extra_roots: Option<&str>) -> alloc::string::String {
    match extra_roots {
        None => alloc::string::String::new(),
        Some(p) => {
            let data = crate::fs::read(p).unwrap_or_default();
            alloc::format!("-{}", &crate::crypto::hex(&crate::crypto::sha256(&data))[..16])
        }
    }
}

/// Kullanıcının oturum bileti deposu: `~/.tls-oturum/AD_PORT[-ETİKET]` (yalnızca sahibi okur)
fn session_path(host: &str, port: u16, tag: &str) -> Option<alloc::string::String> {
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    let home = crate::env::var("HOME")?;
    Some(crate::fs::join(&crate::fs::join(&home, ".tls-oturum"), &alloc::format!("{host}_{port}{tag}")))
}

/// Bu ad, port ve güven ayarı için saklanmış, hâlâ geçerli oturum
pub fn load_session(host: &str, port: u16, tag: &str) -> Option<Session> {
    let data = crate::fs::read(&session_path(host, port, tag)?).ok()?;
    Session::from_bytes(&data).filter(|s| s.usable(host, crate::time::unix_time()))
}

/// Oturumu saklar (dizin 700, dosya 600)
pub fn save_session(s: &Session, port: u16, tag: &str) {
    let Some(path) = session_path(&s.server_name, port, tag) else { return };
    let Some(dir) = crate::env::var("HOME").map(|h| crate::fs::join(&h, ".tls-oturum")) else { return };
    if !crate::fs::is_dir(&dir) && crate::fs::create_dir(&dir).is_ok() {
        let _ = crate::users::chmod(&dir, 0o700);
    }
    if crate::fs::write(&path, &s.to_bytes()).is_ok() {
        let _ = crate::users::chmod(&path, 0o600);
    }
}

impl crate::http::Io for TlsStream {
    fn read(&mut self, buf: &mut [u8]) -> core::result::Result<usize, ()> {
        Client::read(self, buf).map_err(|_| ())
    }
    fn write_all(&mut self, data: &[u8]) -> core::result::Result<(), ()> {
        Client::write_all(self, data).map_err(|_| ())
    }
}

/// Zımbasız iptal denetiminin sonucu
pub enum Revocation {
    /// Yanıtlayıcı "geçerli" dedi (imzası doğrulandı)
    Good,
    /// Sertifika iptal edilmiş
    Revoked,
    /// Denetlenemedi (adres yok, yanıtlayıcıya ulaşılamadı, yanıt bozuk)
    Unknown(alloc::string::String),
}

/// Yaprak sertifikanın OCSP yanıtlayıcısına (AIA uzantısındaki adres)
/// HTTP POST ile sorar ve yanıtı düzenleyiciye göre doğrular.
/// `chain`: sunucunun gönderdiği zincir; `proxy`: HTTP vekili.
pub fn check_revocation(chain: &[Vec<u8>], extra_roots: Option<&str>, proxy: Option<(&str, u16)>) -> Revocation {
    use alloc::string::ToString;
    let unknown = |s: &str| Revocation::Unknown(s.to_string());
    let Some(leaf) = chain.first().and_then(|d| x509::Certificate::parse(d)) else { return unknown(dil!("sertifika yok", "no certificate")) };
    let Some(url) = leaf.ocsp_url else { return unknown(dil!("sertifikada OCSP adresi yok", "the certificate has no OCSP address")) };
    let mut roots = load_roots(ROOTS_PATH);
    if let Some(p) = extra_roots {
        roots.extend(load_roots(p));
    }
    let refs: Vec<&[u8]> = chain.iter().map(|c| c.as_slice()).collect();
    let Some(issuer_der) = x509::find_issuer(&leaf, &refs, &roots) else { return unknown(dil!("düzenleyici bulunamadı", "issuer not found")) };
    let Some(issuer) = x509::Certificate::parse(&issuer_der) else { return unknown(dil!("düzenleyici çözümlenemedi", "could not parse the issuer")) };
    let Some(rest) = url.strip_prefix("http://") else { return unknown(dil!("OCSP adresi http değil", "the OCSP address is not http")) };
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => match p.parse() {
            Ok(p) => (h, p),
            Err(_) => return unknown(dil!("OCSP adresi bozuk", "malformed OCSP address")),
        },
        None => (hostport, 80u16),
    };
    let (ch, cp) = proxy.unwrap_or((host, port));
    let Ok(ips) = crate::net::resolve_all(ch) else { return unknown(dil!("yanıtlayıcının adı çözülemedi", "could not resolve the responder's name")) };
    let Ok(stream) = TcpStream::connect_any(&ips, cp) else { return unknown(dil!("yanıtlayıcıya bağlanılamadı", "could not connect to the responder")) };
    let body = x509::ocsp_request(&leaf, &issuer);
    let target = if proxy.is_some() { alloc::format!("http://{hostport}{path}") } else { path.to_string() };
    let req = alloc::format!(
        "POST {target} HTTP/1.1\r\nHost: {hostport}\r\nUser-Agent: larp-ocsp/1.0\r\nContent-Type: application/ocsp-request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if stream.write_all(req.as_bytes()).is_err() || stream.write_all(&body).is_err() {
        return unknown(dil!("istek gönderilemedi", "could not send the request"));
    }
    let mut r = crate::http::Reader::new(stream);
    let head = match r.head(16 * 1024) {
        Ok(Some(h)) => h,
        _ => return unknown(dil!("yanıtlayıcı yanıt vermedi", "the responder did not answer")),
    };
    if head.status_line().map(|s| s.1) != Some(200) {
        return unknown(dil!("yanıtlayıcı hata döndü", "the responder returned an error"));
    }
    let Ok(kind) = crate::http::response_body(&head, false) else { return unknown(dil!("yanıt bozuk", "malformed response")) };
    let mut resp = Vec::new();
    if r.body(kind, 64 * 1024, &mut |d| {
        resp.extend_from_slice(d);
        true
    })
    .is_err()
    {
        return unknown(dil!("yanıt okunamadı", "could not read the response"));
    }
    match x509::verify_ocsp(&resp, &leaf, &issuer, crate::time::unix_time()) {
        Ok(()) => Revocation::Good,
        Err(x509::ChainError::Revoked(_)) => Revocation::Revoked,
        Err(e) => Revocation::Unknown(e.to_string()),
    }
}

/// PEM dosyalarından istemci kimliği: sertifika zinciri ve gizli anahtar
/// (anahtar sertifika dosyasında da olabilir).
pub fn load_client_auth(cert_path: &str, key_path: Option<&str>) -> Result<ClientAuth, alloc::string::String> {
    use alloc::string::ToString;
    let text = crate::fs::read_to_string(cert_path).map_err(|e| alloc::format!("{cert_path}: {e}"))?;
    let chain = x509::parse_pem(&text);
    if chain.is_empty() {
        return Err(dil!(alloc::format!("{cert_path}: sertifika yok" => "{cert_path}: no certificate")));
    }
    let key_text = match key_path {
        Some(p) => crate::fs::read_to_string(p).map_err(|e| alloc::format!("{p}: {e}"))?,
        None => text,
    };
    let key = x509::parse_private_key(&key_text).ok_or_else(|| dil!("gizli anahtar okunamadı (şifresiz PEM: EC, RSA ya da PKCS#8)", "could not read the private key (unencrypted PEM: EC, RSA or PKCS#8)").to_string())?;
    Ok(ClientAuth { chain, key })
}
