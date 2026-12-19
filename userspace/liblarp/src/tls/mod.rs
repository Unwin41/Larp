//! TLS 1.3 istemcisi ve X.509 sertifika doğrulaması.
//!
//! `der`, `x509` ve `client` yalnızca `core`/`alloc` ve `crate::crypto`
//! kullanır (ana makine testleri onları dosya yoluyla derler); bu dosya
//! Larp'a özgü yapıştırıcıdır: TCP soketi, kök sertifikalar, saat, rastgelelik.

pub mod client;
pub mod der;
pub mod x509;

use alloc::vec::Vec;

pub use client::{Client, Config, Error, TLS_AES_128_GCM_SHA256, TLS_CHACHA20_POLY1305_SHA256};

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
}

impl Default for Options<'_> {
    fn default() -> Self {
        Options {
            extra_roots: None,
            insecure: false,
            suites: &[TLS_CHACHA20_POLY1305_SHA256, TLS_AES_128_GCM_SHA256],
            alpn: None,
        }
    }
}

/// Kurulu TCP bağlantısı üzerinde el sıkışır. `host`: SNI ve sertifika adı.
pub fn connect(stream: TcpStream, host: &str, opts: &Options) -> Result<TlsStream, Error> {
    let mut roots = load_roots(ROOTS_PATH);
    if let Some(p) = opts.extra_roots {
        roots.extend(load_roots(p));
    }
    let mut random = [0u8; 96];
    if !crate::crypto::random_bytes(&mut random) {
        return Err(Error::Protocol("rastgele sayı üretilemedi"));
    }
    let cfg = Config {
        server_name: host,
        roots: &roots,
        now: crate::time::unix_time(),
        verify: !opts.insecure,
        suites: opts.suites,
        alpn: opts.alpn,
    };
    Client::connect(stream, &cfg, &random)
}
