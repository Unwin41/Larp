//! TLS 1.3 istemcisi ve X.509 sertifika doğrulaması.
//!
//! `der`, `x509` ve `client` yalnızca `core`/`alloc` ve `crate::crypto`
//! kullanır (ana makine testleri onları dosya yoluyla derler); bu dosya
//! Larp'a özgü yapıştırıcıdır: TCP soketi, kök sertifikalar, saat, rastgelelik.

pub mod client;
pub mod der;
pub mod x509;

use alloc::vec::Vec;

pub use client::{Client, Config, Error, Session, TLS_AES_128_GCM_SHA256, TLS_AES_256_GCM_SHA384, TLS_CHACHA20_POLY1305_SHA256};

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
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options {
            extra_roots: None,
            insecure: false,
            suites: &[TLS_CHACHA20_POLY1305_SHA256, TLS_AES_128_GCM_SHA256, TLS_AES_256_GCM_SHA384],
            alpn: None,
            session: None,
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
        return Err(Error::Protocol("rastgele sayı üretilemedi"));
    }
    let mut rng = |buf: &mut [u8]| {
        if !crate::crypto::random_bytes(buf) {
            panic!("tls: /dev/random okunamadı");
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
