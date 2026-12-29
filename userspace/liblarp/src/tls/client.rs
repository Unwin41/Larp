//! TLS 1.3 istemcisi (RFC 8446); sunucu bilmiyorsa TLS 1.2 ([`super::v12`]).
//!
//! - Şifre takımları: TLS_CHACHA20_POLY1305_SHA256, TLS_AES_128_GCM_SHA256,
//!   TLS_AES_256_GCM_SHA384
//! - Anahtar değişimi: X25519; sunucu isterse (HelloRetryRequest) P-256
//! - Oturum sürdürme: NewSessionTicket → PSK (psk_dhe_ke, bağlayıcılarla)
//! - OCSP zımbalama: status_request; gelen yanıt doğrulanır, iptal reddedilir
//! - Sunucu imzaları: ECDSA P-256/P-384, RSA-PSS (CertificateVerify);
//!   sertifika zincirinde ayrıca RSA PKCS#1 v1.5
//! - 0-RTT (yalnızca istenirse) ve istemci sertifikası; sunucu sertifika ister
//!   ama elimizde yoksa boş liste gönderilir.
//!
//! Taşıma katmanı `Transport` arayüzüyle soyutlanır; böylece aynı kod hem
//! Larp'ta (TCP soketi) hem ana makinedeki testlerde çalışır.

use crate::dil;
use alloc::string::String;
use alloc::vec::Vec;

use super::v12;
use super::x509::{self, Certificate, ChainError, SigAlg};
use crate::crypto::aes_gcm::AesGcm;
use crate::crypto::chacha20poly1305;
use crate::crypto::ecdsa::{self, Curve};
use crate::crypto::hkdf;
use crate::crypto::hmac::hmac;
use crate::crypto::rsa::HashAlg;
use crate::crypto::sha2::{Hash, Sha256, Sha384};
use crate::crypto::x25519;

pub const TLS_AES_128_GCM_SHA256: u16 = 0x1301;
pub const TLS_AES_256_GCM_SHA384: u16 = 0x1302;
pub const TLS_CHACHA20_POLY1305_SHA256: u16 = 0x1303;

/// Şifre takımının özet işlevi (anahtar türetme ve döküm için)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HashKind {
    Sha256,
    Sha384,
}

impl HashKind {
    pub fn of(suite: u16) -> HashKind {
        if matches!(suite, TLS_AES_256_GCM_SHA384 | v12::ECDHE_ECDSA_AES_256_GCM_SHA384 | v12::ECDHE_RSA_AES_256_GCM_SHA384) { HashKind::Sha384 } else { HashKind::Sha256 }
    }
    pub fn len(self) -> usize {
        match self {
            HashKind::Sha256 => 32,
            HashKind::Sha384 => 48,
        }
    }
    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            HashKind::Sha256 => Sha256::digest(data),
            HashKind::Sha384 => Sha384::digest(data),
        }
    }
    pub fn extract(self, salt: &[u8], ikm: &[u8]) -> Vec<u8> {
        match self {
            HashKind::Sha256 => hkdf::extract::<Sha256>(salt, ikm),
            HashKind::Sha384 => hkdf::extract::<Sha384>(salt, ikm),
        }
    }
    pub fn expand_label(self, secret: &[u8], label: &str, ctx: &[u8], len: usize) -> Vec<u8> {
        match self {
            HashKind::Sha256 => hkdf::expand_label::<Sha256>(secret, label, ctx, len),
            HashKind::Sha384 => hkdf::expand_label::<Sha384>(secret, label, ctx, len),
        }
    }
    pub fn derive_secret(self, secret: &[u8], label: &str, th: &[u8]) -> Vec<u8> {
        self.expand_label(secret, label, th, self.len())
    }
    pub fn hmac(self, key: &[u8], data: &[u8]) -> Vec<u8> {
        match self {
            HashKind::Sha256 => hmac::<Sha256>(key, data),
            HashKind::Sha384 => hmac::<Sha384>(key, data),
        }
    }
    /// Finished doğrulama verisi
    pub fn finished(self, base_secret: &[u8], transcript_hash: &[u8]) -> Vec<u8> {
        let fk = self.expand_label(base_secret, "finished", &[], self.len());
        self.hmac(&fk, transcript_hash)
    }
}

pub(super) const CT_CCS: u8 = 20;
pub(super) const CT_ALERT: u8 = 21;
pub(super) const CT_HANDSHAKE: u8 = 22;
const CT_APPDATA: u8 = 23;

const HS_CLIENT_HELLO: u8 = 1;
const HS_SERVER_HELLO: u8 = 2;
const HS_NEW_SESSION_TICKET: u8 = 4;
const HS_ENCRYPTED_EXTENSIONS: u8 = 8;
pub(super) const HS_CERTIFICATE: u8 = 11;
pub(super) const HS_CERTIFICATE_REQUEST: u8 = 13;
pub(super) const HS_CERTIFICATE_VERIFY: u8 = 15;
pub(super) const HS_FINISHED: u8 = 20;
const HS_KEY_UPDATE: u8 = 24;

/// HelloRetryRequest'in özel "random" değeri
const HRR_RANDOM: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91, 0xc2, 0xa2, 0x11,
    0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

/// Bağlantının altındaki bayt akışı
pub trait Transport {
    /// En az bir bayt okur; bağlantı kapandıysa 0
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()>;
    fn write_all(&mut self, data: &[u8]) -> Result<(), ()>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Taşıma katmanı hatası
    Io,
    /// Sunucu bağlantıyı beklenmedik anda kapattı
    Eof,
    /// Sunucudan uyarı (alert) geldi
    Alert(u8),
    /// Protokol ihlali ya da desteklenmeyen özellik
    Protocol(&'static str),
    /// Sertifika doğrulanamadı
    Certificate(ChainError),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Io => dil!(write!(f, "bağlantı hatası" => "connection error")),
            Error::Eof => dil!(write!(f, "sunucu bağlantıyı kapattı" => "the server closed the connection")),
            Error::Alert(a) => dil!(write!(f, "sunucu uyarısı: {}" => "server alert: {}", alert_name(*a))),
            Error::Protocol(m) => write!(f, "TLS: {m}"),
            Error::Certificate(e) => dil!(write!(f, "sertifika: {e}" => "certificate: {e}")),
        }
    }
}

fn alert_name(a: u8) -> &'static str {
    match a {
        0 => "close_notify",
        10 => dil!("beklenmeyen ileti", "unexpected message"),
        20 => dil!("kayıt doğrulanamadı", "record authentication failed"),
        40 => dil!("el sıkışma başarısız (ortak şifre takımı/grup yok)", "handshake failed (no common cipher suite or group)"),
        42 | 43 | 44 | 45 | 46 => dil!("sertifika sorunu", "certificate problem"),
        47 => dil!("geçersiz parametre", "illegal parameter"),
        48 => dil!("bilinmeyen CA", "unknown CA"),
        50 => dil!("çözümleme hatası", "decode error"),
        51 => dil!("şifre çözme hatası", "decrypt error"),
        70 => dil!("protokol sürümü desteklenmiyor", "protocol version not supported"),
        80 => dil!("iç hata", "internal error"),
        109 => dil!("zorunlu uzantı eksik", "missing extension"),
        112 => dil!("bilinmeyen sunucu adı (SNI)", "unrecognized server name (SNI)"),
        116 => dil!("sertifika gerekli", "certificate required"),
        120 => dil!("uygulama protokolü yok (ALPN)", "no application protocol (ALPN)"),
        _ => dil!("bilinmeyen uyarı", "unknown alert"),
    }
}

/// Sürdürülebilir oturum (NewSessionTicket ile gelir; diskte saklanabilir)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub suite: u16,
    pub server_name: String,
    pub peer_name: String,
    pub ticket: Vec<u8>,
    pub psk: Vec<u8>,
    pub age_add: u32,
    /// Biletin alındığı Unix zamanı ve geçerlilik süresi (saniye)
    pub issued: u64,
    pub lifetime: u32,
    /// Bu biletle gönderilebilecek en çok 0-RTT verisi (0: izin yok)
    pub max_early_data: u32,
}

impl Session {
    /// Yalın ikili biçim: alanlar sırayla, değişken uzunluklular 2 baytlık uzunlukla
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = alloc::vec![2u8];
        v.extend_from_slice(&self.suite.to_be_bytes());
        for f in [self.server_name.as_bytes(), self.peer_name.as_bytes(), &self.ticket, &self.psk] {
            v.extend_from_slice(&(f.len() as u16).to_be_bytes());
            v.extend_from_slice(f);
        }
        v.extend_from_slice(&self.age_add.to_be_bytes());
        v.extend_from_slice(&self.issued.to_be_bytes());
        v.extend_from_slice(&self.lifetime.to_be_bytes());
        v.extend_from_slice(&self.max_early_data.to_be_bytes());
        v
    }

    pub fn from_bytes(b: &[u8]) -> Option<Session> {
        let version = *b.first()?;
        if version != 1 && version != 2 {
            return None;
        }
        let mut i = 1;
        let mut take = |n: usize| -> Option<&[u8]> {
            let s = b.get(i..i + n)?;
            i += n;
            Some(s)
        };
        let suite = u16::from_be_bytes(take(2)?.try_into().ok()?);
        let mut fields: Vec<Vec<u8>> = Vec::new();
        for _ in 0..4 {
            let n = u16::from_be_bytes(take(2)?.try_into().ok()?) as usize;
            fields.push(take(n)?.to_vec());
        }
        let age_add = u32::from_be_bytes(take(4)?.try_into().ok()?);
        let issued = u64::from_be_bytes(take(8)?.try_into().ok()?);
        let lifetime = u32::from_be_bytes(take(4)?.try_into().ok()?);
        let max_early_data = if version >= 2 { u32::from_be_bytes(take(4)?.try_into().ok()?) } else { 0 };
        let psk = fields.pop()?;
        let ticket = fields.pop()?;
        let peer_name = String::from_utf8(fields.pop()?).ok()?;
        let server_name = String::from_utf8(fields.pop()?).ok()?;
        Some(Session { suite, server_name, peer_name, ticket, psk, age_add, issued, lifetime, max_early_data })
    }

    /// Bu ad için şu an kullanılabilir mi
    pub fn usable(&self, server_name: &str, now: u64) -> bool {
        self.server_name == server_name && now >= self.issued && now - self.issued < self.lifetime.min(7 * 86400) as u64
    }
}

/// Bağlantı ayarları
pub struct Config<'a> {
    pub server_name: &'a str,
    /// Güvenilen kök sertifikalar (DER)
    pub roots: &'a [Vec<u8>],
    /// Şimdiki Unix zamanı (sertifika geçerliliği için)
    pub now: u64,
    /// false: sertifika denetlenmez (yalnızca hata ayıklama için)
    pub verify: bool,
    /// Sunulan şifre takımları (öncelik sırasıyla)
    pub suites: &'a [u16],
    /// İsteğe bağlı ALPN (ör. "http/1.1")
    pub alpn: Option<&'a str>,
    /// Sürdürülecek oturum (varsa ve uygunsa PSK olarak sunulur)
    pub session: Option<&'a Session>,
    /// Sunucu isterse gönderilecek istemci sertifikası ve anahtarı
    pub client_auth: Option<&'a ClientAuth>,
    /// 0-RTT: oturum izin veriyorsa ClientHello'nun hemen ardından gönderilecek
    /// veri. Yeniden oynatılabilir: yalnızca yan etkisiz istekler için.
    pub early_data: Option<&'a [u8]>,
}

/// İstemci kimliği: sertifika zinciri (DER, yaprak önce) ve gizli anahtar
pub struct ClientAuth {
    pub chain: Vec<Vec<u8>>,
    pub key: x509::PrivateKey,
}

impl ClientAuth {
    /// Anahtarın kullanabileceği imza şeması (TLS 1.3 SignatureScheme)
    pub(super) fn scheme(&self) -> u16 {
        match &self.key {
            x509::PrivateKey::Ec { curve: Curve::P256, .. } => 0x0403,
            x509::PrivateKey::Ec { curve: Curve::P384, .. } => 0x0503,
            x509::PrivateKey::Rsa { .. } => 0x0804,
        }
    }

    /// CertificateVerify imzası
    fn sign(&self, transcript_hash: &[u8], rng: &mut dyn FnMut(&mut [u8])) -> Option<Vec<u8>> {
        let mut msg = alloc::vec![0x20u8; 64];
        msg.extend_from_slice(b"TLS 1.3, client CertificateVerify\0");
        msg.extend_from_slice(transcript_hash);
        self.sign_msg(&msg, rng)
    }

    /// İletiyi anahtarın şemasıyla imzalar.
    pub(super) fn sign_msg(&self, msg: &[u8], rng: &mut dyn FnMut(&mut [u8])) -> Option<Vec<u8>> {
        match &self.key {
            x509::PrivateKey::Ec { curve, d } => {
                let h = match curve {
                    Curve::P256 => Sha256::digest(msg),
                    Curve::P384 => Sha384::digest(msg),
                };
                let (r, s) = ecdsa::sign(*curve, d, &h)?;
                Some(ecdsa::der_sig(&r, &s))
            }
            x509::PrivateKey::Rsa { n, d } => {
                let mut salt = [0u8; 32];
                rng(&mut salt);
                crate::crypto::rsa::PrivateKey { n, d }.sign_pss(HashAlg::Sha256, msg, &salt)
            }
        }
    }
}

/// CertificateRequest: bağlam ve sunucunun kabul ettiği imza şemaları
fn parse_cert_request(body: &[u8]) -> Option<(Vec<u8>, Vec<u16>)> {
    let cl = *body.first()? as usize;
    let ctx = body.get(1..1 + cl)?.to_vec();
    let mut i = 1 + cl;
    let end = i + 2 + u16be(body, i)?;
    i += 2;
    let mut schemes = Vec::new();
    while i + 4 <= end.min(body.len()) {
        let ty = u16be(body, i)?;
        let l = u16be(body, i + 2)?;
        if ty == 13 {
            let d = body.get(i + 4..i + 4 + l)?;
            let n = u16be(d, 0)?;
            schemes = (0..n / 2).filter_map(|j| u16be(d, 2 + 2 * j).map(|v| v as u16)).collect();
        }
        i += 4 + l;
    }
    Some((ctx, schemes))
}

/// Bir yöndeki trafik anahtarları
enum Cipher {
    Chacha([u8; 32]),
    Aes(AesGcm),
}

pub(super) struct Keys {
    cipher: Cipher,
    iv: [u8; 12],
    seq: u64,
    secret: Vec<u8>,
    kind: Kind,
}

/// Kayıt koruma biçimi
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    V13,
    /// TLS 1.2 AES-GCM: IV'nin ilk 4 baytı gizli, kalan 8'i kayıtla açık gider
    V12Gcm,
    /// TLS 1.2 ChaCha20-Poly1305: nonce 1.3'teki gibi
    V12Chacha,
}

impl Keys {
    pub(crate) fn new(suite: u16, secret: &[u8]) -> Keys {
        let hk = HashKind::of(suite);
        let iv: [u8; 12] = hk.expand_label(secret, "iv", &[], 12).try_into().unwrap();
        let cipher = match suite {
            TLS_AES_128_GCM_SHA256 => Cipher::Aes(AesGcm::new(&hk.expand_label(secret, "key", &[], 16))),
            TLS_AES_256_GCM_SHA384 => Cipher::Aes(AesGcm::new(&hk.expand_label(secret, "key", &[], 32))),
            _ => Cipher::Chacha(hk.expand_label(secret, "key", &[], 32).try_into().unwrap()),
        };
        Keys { cipher, iv, seq: 0, secret: secret.to_vec(), kind: Kind::V13 }
    }

    /// TLS 1.2 takımının anahtar ve sabit IV boyu
    pub(super) fn sizes_v12(suite: u16) -> (usize, usize) {
        match suite {
            v12::ECDHE_ECDSA_AES_128_GCM_SHA256 | v12::ECDHE_RSA_AES_128_GCM_SHA256 => (16, 4),
            v12::ECDHE_ECDSA_AES_256_GCM_SHA384 | v12::ECDHE_RSA_AES_256_GCM_SHA384 => (32, 4),
            _ => (32, 12),
        }
    }

    pub(super) fn new_v12(suite: u16, key: &[u8], fixed_iv: &[u8]) -> Keys {
        let mut iv = [0u8; 12];
        iv[..fixed_iv.len()].copy_from_slice(fixed_iv);
        let (cipher, kind) = match Self::sizes_v12(suite).1 {
            4 => (Cipher::Aes(AesGcm::new(key)), Kind::V12Gcm),
            _ => (Cipher::Chacha(key.try_into().unwrap()), Kind::V12Chacha),
        };
        Keys { cipher, iv, seq: 0, secret: Vec::new(), kind }
    }

    /// TLS 1.2 ek verisi: sıra no, tür, sürüm, açık metin boyu
    fn aad_v12(&self, ty: u8, len: usize) -> [u8; 13] {
        let mut a = [0u8; 13];
        a[..8].copy_from_slice(&self.seq.to_be_bytes());
        a[8..].copy_from_slice(&[ty, 3, 3, (len >> 8) as u8, len as u8]);
        a
    }

    fn nonce(&self) -> [u8; 12] {
        let mut n = self.iv;
        for (i, b) in self.seq.to_be_bytes().iter().enumerate() {
            n[4 + i] ^= b;
        }
        n
    }

    fn seal(&mut self, aad: &[u8], pt: &[u8]) -> Vec<u8> {
        let n = self.nonce();
        self.seq += 1;
        match &self.cipher {
            Cipher::Chacha(k) => chacha20poly1305::seal(k, &n, aad, pt),
            Cipher::Aes(g) => g.seal(&n, aad, pt),
        }
    }

    fn open(&mut self, aad: &[u8], ct: &[u8]) -> Option<Vec<u8>> {
        let n = self.nonce();
        self.seq += 1;
        match &self.cipher {
            Cipher::Chacha(k) => chacha20poly1305::open(k, &n, aad, ct),
            Cipher::Aes(g) => g.open(&n, aad, ct),
        }
    }
}

/// El sıkışma sırasında kayıt okuma durumu
pub(super) struct Reader<'a, T: Transport> {
    pub(super) t: &'a mut T,
    pub(super) buf: Vec<u8>,
}

impl<T: Transport> Reader<'_, T> {
    /// Sıradaki kaydı (tür, gövde) okur.
    pub(super) fn record(&mut self) -> Result<(u8, Vec<u8>), Error> {
        loop {
            if self.buf.len() >= 5 {
                let len = u16::from_be_bytes([self.buf[3], self.buf[4]]) as usize;
                if len > 16384 + 256 {
                    return Err(Error::Protocol(dil!("kayıt çok büyük", "record too large")));
                }
                if self.buf.len() >= 5 + len {
                    let ty = self.buf[0];
                    let body = self.buf[5..5 + len].to_vec();
                    self.buf.drain(..5 + len);
                    return Ok((ty, body));
                }
            }
            let mut tmp = [0u8; 4096];
            match self.t.read(&mut tmp) {
                Ok(0) => return Err(Error::Eof),
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                Err(()) => return Err(Error::Io),
            }
        }
    }
}

/// Şifreli kaydı açar: (tür, veri). `ty`: kaydın dış türü (1.3'te hep uygulama verisi)
pub(super) fn decrypt(keys: &mut Keys, ty: u8, body: &[u8]) -> Result<(u8, Vec<u8>), Error> {
    let bad = Error::Protocol(dil!("kayıt doğrulanamadı (bad_record_mac)", "record authentication failed (bad_record_mac)"));
    if keys.kind != Kind::V13 {
        let mut ct = body;
        if keys.kind == Kind::V12Gcm {
            let (explicit, rest) = body.split_at_checked(8).ok_or(bad.clone())?;
            // Nonce = gizli kısım || açık kısım; seal/open sıra numarasını XOR'lar
            for (i, b) in explicit.iter().enumerate() {
                keys.iv[4 + i] = b ^ keys.seq.to_be_bytes()[i];
            }
            ct = rest;
        }
        let len = ct.len().checked_sub(16).ok_or(bad.clone())?;
        if len > 16384 {
            return Err(Error::Protocol(dil!("kayıt çok büyük", "record too large")));
        }
        let aad = keys.aad_v12(ty, len);
        return Ok((ty, keys.open(&aad, ct).ok_or(bad)?));
    }
    let mut aad = [CT_APPDATA, 3, 3, 0, 0];
    aad[3..].copy_from_slice(&(body.len() as u16).to_be_bytes());
    let mut pt = keys.open(&aad, body).ok_or(bad)?;
    // Sondaki sıfır dolguyu at, son bayt iç içerik türü
    while pt.last() == Some(&0) {
        pt.pop();
    }
    let ty = pt.pop().ok_or(Error::Protocol(dil!("boş iç kayıt", "empty inner record")))?;
    Ok((ty, pt))
}

pub(super) fn encrypt_record(keys: &mut Keys, ty: u8, data: &[u8]) -> Vec<u8> {
    if keys.kind != Kind::V13 {
        let aad = keys.aad_v12(ty, data.len());
        // Açık nonce kısmı: sıra numarası (gönderirken IV'nin o baytları sıfır)
        let explicit = keys.seq.to_be_bytes();
        let explicit = if keys.kind == Kind::V12Gcm { &explicit[..] } else { &[] };
        let ct = keys.seal(&aad, data);
        let mut out = alloc::vec![ty, 3, 3];
        push_u16(&mut out, explicit.len() + ct.len());
        out.extend_from_slice(explicit);
        out.extend_from_slice(&ct);
        return out;
    }
    let mut inner = data.to_vec();
    inner.push(ty);
    let len = inner.len() + 16;
    let hdr = [CT_APPDATA, 3, 3, (len >> 8) as u8, len as u8];
    let ct = keys.seal(&hdr, &inner);
    let mut out = hdr.to_vec();
    out.extend_from_slice(&ct);
    out
}

pub(super) fn u16be(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as usize)
}

pub(super) fn u24be(b: &[u8], i: usize) -> Option<usize> {
    Some(((*b.get(i)? as usize) << 16) | ((*b.get(i + 1)? as usize) << 8) | *b.get(i + 2)? as usize)
}

pub(super) fn push_u16(v: &mut Vec<u8>, x: usize) {
    v.extend_from_slice(&(x as u16).to_be_bytes());
}

fn ext(v: &mut Vec<u8>, ty: u16, body: &[u8]) {
    push_u16(v, ty as usize);
    push_u16(v, body.len());
    v.extend_from_slice(body);
}

pub(super) fn handshake_msg(ty: u8, body: &[u8]) -> Vec<u8> {
    let mut m = alloc::vec![ty, (body.len() >> 16) as u8, (body.len() >> 8) as u8, body.len() as u8];
    m.extend_from_slice(body);
    m
}

/// CertificateVerify imza şeması → (algoritma)
fn cv_alg(scheme: u16) -> Option<(SigAlg, bool)> {
    // ikinci değer: RSA-PSS mi
    Some(match scheme {
        0x0403 => (SigAlg::Ecdsa(HashAlg::Sha256), false),
        0x0503 => (SigAlg::Ecdsa(HashAlg::Sha384), false),
        0x0804 => (SigAlg::RsaPkcs1(HashAlg::Sha256), true),
        0x0805 => (SigAlg::RsaPkcs1(HashAlg::Sha384), true),
        0x0806 => (SigAlg::RsaPkcs1(HashAlg::Sha512), true),
        _ => return None,
    })
}

fn verify_cv(cert: &Certificate, scheme: u16, transcript_hash: &[u8], sig: &[u8]) -> bool {
    let Some((alg, pss)) = cv_alg(scheme) else { return false };
    let mut msg = alloc::vec![0x20u8; 64];
    msg.extend_from_slice(b"TLS 1.3, server CertificateVerify\0");
    msg.extend_from_slice(transcript_hash);
    let Some(key) = &cert.key else { return false };
    match (key, alg, pss) {
        (x509::PublicKey::Rsa { n, e }, SigAlg::RsaPkcs1(h), true) => {
            crate::crypto::rsa::PublicKey { n, e }.verify_pss(h, &msg, sig)
        }
        (x509::PublicKey::Ec { curve, .. }, SigAlg::Ecdsa(h), false) => {
            // TLS 1.3'te ECDSA şeması eğriyi de belirler
            let curve_ok = matches!(
                (curve, h),
                (crate::crypto::ecdsa::Curve::P256, HashAlg::Sha256) | (crate::crypto::ecdsa::Curve::P384, HashAlg::Sha384)
            );
            curve_ok && x509::verify_sig(key, alg, &msg, sig)
        }
        _ => false,
    }
}

/// Sunucunun zincirini ve varsa zımbalanmış OCSP yanıtını denetler:
/// (yaprağın adı, OCSP "iyi" dedi mi)
pub(super) fn check_certs(certs: &[Vec<u8>], ocsp: Option<&[u8]>, cfg: &Config) -> Result<(String, bool), Error> {
    let chain: Vec<&[u8]> = certs.iter().map(|c| c.as_slice()).collect();
    let leaf = chain.first().and_then(|c| Certificate::parse(c)).ok_or(Error::Certificate(ChainError::Empty))?;
    let mut ocsp_good = false;
    if cfg.verify {
        x509::verify_chain(&chain, cfg.roots, cfg.server_name, cfg.now).map_err(Error::Certificate)?;
        if let Some(resp) = ocsp {
            let issuer_der = x509::find_issuer(&leaf, &chain, cfg.roots)
                .ok_or(Error::Certificate(ChainError::BadOcsp(dil!("düzenleyici bulunamadı", "issuer not found"))))?;
            let issuer = Certificate::parse(&issuer_der).ok_or(Error::Certificate(ChainError::Parse))?;
            x509::verify_ocsp(resp, &leaf, &issuer, cfg.now).map_err(Error::Certificate)?;
            ocsp_good = true;
        }
    }
    Ok((leaf.subject_name(), ocsp_good))
}

/// Kurulmuş TLS bağlantısı
pub struct Client<T: Transport> {
    t: T,
    suite: u16,
    hk: HashKind,
    read: Keys,
    write: Keys,
    /// Okunmuş ama henüz verilmemiş uygulama verisi
    pending: Vec<u8>,
    pos: usize,
    closed: bool,
    /// Taşımadan okunmuş, henüz kayda dönüşmemiş baytlar
    inbuf: Vec<u8>,
    /// Oturum biletleri için sır
    res_master: Vec<u8>,
    server_name: String,
    now: u64,
    /// Sunucunun seçtiği ALPN
    pub alpn: Option<String>,
    /// Yaprak sertifikanın konu adı
    pub peer_name: String,
    /// Oturum bir biletle sürdürüldü mü (sertifika yeniden gönderilmedi)
    pub resumed: bool,
    /// Zımbalanmış OCSP yanıtı geldi ve "iyi" dedi mi
    pub ocsp_good: bool,
    /// 0-RTT verisi sunucuca kabul edildi mi (edilmediyse yeniden gönderilmeli)
    pub early_accepted: bool,
    /// Bu bağlantıda alınan oturum biletleri
    pub sessions: Vec<Session>,
    /// Anahtar değişimi grubu (0x001d X25519, 0x0017 P-256)
    pub group: u16,
    /// Sunucunun gönderdiği sertifika zinciri (DER; sürdürülen oturumda boş)
    pub chain: Vec<Vec<u8>>,
}

/// Sunucu CertificateVerify / sertifika imzaları için desteklenen şemalar
const SIG_SCHEMES: [u16; 8] = [0x0403, 0x0503, 0x0804, 0x0805, 0x0806, 0x0401, 0x0501, 0x0601];

pub const GROUP_X25519: u16 = 0x001d;
pub const GROUP_P256: u16 = 0x0017;

/// ClientHello'nun PSK kısmı
struct PskOffer<'a> {
    session: &'a Session,
    age: u32,
}

/// ClientHello iletisi (el sıkışma başlığıyla). PSK varsa bağlayıcı sıfırlarla
/// yer tutar; döndürülen ikinci değer bağlayıcı listesinin başladığı konumdur.
fn client_hello(
    cfg: &Config,
    random: &[u8; 32],
    session_id: &[u8; 32],
    share: (u16, &[u8]),
    cookie: Option<&[u8]>,
    psk: Option<&PskOffer>,
    early: bool,
) -> (Vec<u8>, Option<usize>) {
    let mut b = Vec::with_capacity(512);
    b.extend_from_slice(&[3, 3]);
    b.extend_from_slice(random);
    b.push(32);
    b.extend_from_slice(session_id);
    push_u16(&mut b, cfg.suites.len() * 2);
    for s in cfg.suites {
        push_u16(&mut b, *s as usize);
    }
    b.extend_from_slice(&[1, 0]); // sıkıştırma: yok
    let mut e = Vec::new();
    // server_name
    if !cfg.server_name.is_empty() && crate::web::url::ip_literal(&cfg.server_name).is_none() {
        let name = cfg.server_name.as_bytes();
        let mut sn = Vec::new();
        push_u16(&mut sn, name.len() + 3);
        sn.push(0);
        push_u16(&mut sn, name.len());
        sn.extend_from_slice(name);
        ext(&mut e, 0, &sn);
    }
    // status_request (OCSP zımbalama)
    if cfg.verify {
        ext(&mut e, 5, &[1, 0, 0, 0, 0]);
    }
    // supported_groups: X25519, P-256
    ext(&mut e, 10, &[0, 4, 0, 0x1d, 0, 0x17]);
    // signature_algorithms
    let mut sa = Vec::new();
    push_u16(&mut sa, SIG_SCHEMES.len() * 2);
    for s in SIG_SCHEMES {
        push_u16(&mut sa, s as usize);
    }
    ext(&mut e, 13, &sa);
    // application_layer_protocol_negotiation
    if let Some(p) = cfg.alpn {
        let mut a = Vec::new();
        push_u16(&mut a, p.len() + 1);
        a.push(p.len() as u8);
        a.extend_from_slice(p.as_bytes());
        ext(&mut e, 16, &a);
    }
    // supported_versions; TLS 1.2 takımı sunuluyorsa 1.2 de
    if cfg.suites.iter().any(|&s| v12::is_v12(s)) {
        ext(&mut e, 43, &[4, 3, 4, 3, 3]);
        ext(&mut e, 11, &[1, 0]); // ec_point_formats: sıkıştırılmamış
        ext(&mut e, 23, &[]); // extended_master_secret
        ext(&mut e, 0xff01, &[0]); // renegotiation_info: ilk el sıkışma
    } else {
        ext(&mut e, 43, &[2, 3, 4]);
    }
    // cookie (HelloRetryRequest'ten)
    if let Some(c) = cookie {
        let mut cb = Vec::new();
        push_u16(&mut cb, c.len());
        cb.extend_from_slice(c);
        ext(&mut e, 44, &cb);
    }
    // key_share
    let mut ks = Vec::new();
    push_u16(&mut ks, share.1.len() + 4);
    push_u16(&mut ks, share.0 as usize);
    push_u16(&mut ks, share.1.len());
    ks.extend_from_slice(share.1);
    ext(&mut e, 51, &ks);
    // psk_key_exchange_modes: her zaman (yoksa sunucu bilet göndermemeli, RFC 8446 §4.6.1)
    ext(&mut e, 45, &[1, 1]); // psk_dhe_ke
    // early_data (0-RTT; yalnızca PSK ile)
    if early && psk.is_some() {
        ext(&mut e, 42, &[]);
    }
    // pre_shared_key (son uzantı olmalı)
    let mut binder_at = None;
    if let Some(p) = psk {
        let hl = HashKind::of(p.session.suite).len();
        let t = &p.session.ticket;
        let mut body = Vec::new();
        push_u16(&mut body, 2 + t.len() + 4);
        push_u16(&mut body, t.len());
        body.extend_from_slice(t);
        body.extend_from_slice(&p.age.to_be_bytes());
        let binders_off = body.len();
        push_u16(&mut body, 1 + hl);
        body.push(hl as u8);
        body.resize(body.len() + hl, 0);
        push_u16(&mut e, 41);
        push_u16(&mut e, body.len());
        // Bağlayıcı listesinin, gövde içindeki konumu (sonradan ileti konumuna çevrilir)
        binder_at = Some(e.len() + binders_off);
        e.extend_from_slice(&body);
    }
    push_u16(&mut b, e.len());
    let ext_start = b.len();
    b.extend_from_slice(&e);
    let msg = handshake_msg(HS_CLIENT_HELLO, &b);
    (msg, binder_at.map(|o| 4 + ext_start + o))
}

/// ServerHello / HelloRetryRequest içeriği
struct ServerHello {
    hrr: bool,
    suite: u16,
    /// (grup, anahtar); HRR'de yalnızca grup
    share: Option<(u16, Vec<u8>)>,
    cookie: Option<Vec<u8>>,
    /// Kabul edilen PSK kimliği
    psk: Option<u16>,
}

fn parse_server_hello(body: &[u8], session_id: &[u8; 32], suites: &[u16]) -> Result<ServerHello, Error> {
    let bad = Error::Protocol(dil!("ServerHello çözümlenemedi", "could not parse ServerHello"));
    if body.len() < 38 {
        return Err(bad);
    }
    let hrr = body[2..34] == HRR_RANDOM;
    let sid_len = body[34] as usize;
    if body.get(35..35 + sid_len) != Some(&session_id[..]) {
        return Err(Error::Protocol(dil!("oturum kimliği yankılanmadı", "the session id was not echoed")));
    }
    let mut i = 35 + sid_len;
    let suite = u16be(body, i).ok_or(bad.clone())? as u16;
    if v12::is_v12(suite) || !suites.contains(&suite) {
        return Err(Error::Protocol(dil!("sunucu sunulmayan bir şifre takımı seçti", "the server chose a cipher suite that was not offered")));
    }
    i += 3; // takım + sıkıştırma
    let ext_len = u16be(body, i).ok_or(bad.clone())?;
    i += 2;
    let end = i + ext_len;
    let mut sh = ServerHello { hrr, suite, share: None, cookie: None, psk: None };
    let mut version_ok = false;
    while i + 4 <= end.min(body.len()) {
        let ty = u16be(body, i).unwrap();
        let len = u16be(body, i + 2).unwrap();
        let data = body.get(i + 4..i + 4 + len).ok_or(bad.clone())?;
        match ty {
            43 => version_ok = data == [3, 4],
            51 if hrr => sh.share = Some((u16be(data, 0).ok_or(bad.clone())? as u16, Vec::new())),
            51 => {
                let g = u16be(data, 0).ok_or(bad.clone())? as u16;
                let l = u16be(data, 2).ok_or(bad.clone())?;
                sh.share = Some((g, data.get(4..4 + l).ok_or(bad.clone())?.to_vec()));
            }
            44 => sh.cookie = Some(data.get(2..).ok_or(bad.clone())?.to_vec()),
            41 => sh.psk = Some(u16be(data, 0).ok_or(bad.clone())? as u16),
            _ => {}
        }
        i += 4 + len;
    }
    if !version_ok {
        return Err(Error::Protocol(dil!("sunucu TLS 1.3 desteklemiyor", "the server does not support TLS 1.3")));
    }
    Ok(sh)
}

/// Gizli anahtar değişimi durumu
pub(super) enum KeyExchange {
    X25519([u8; 32]),
    P256(Vec<u8>),
}

impl KeyExchange {
    fn group(&self) -> u16 {
        match self {
            KeyExchange::X25519(_) => GROUP_X25519,
            KeyExchange::P256(_) => GROUP_P256,
        }
    }

    pub(super) fn public(&self) -> Vec<u8> {
        match self {
            KeyExchange::X25519(s) => x25519::public_key(s).to_vec(),
            KeyExchange::P256(s) => ecdsa::ecdh_public(Curve::P256, s).unwrap_or_default(),
        }
    }

    pub(super) fn shared(&self, peer: &[u8]) -> Option<Vec<u8>> {
        match self {
            KeyExchange::X25519(s) => {
                let p: [u8; 32] = peer.try_into().ok()?;
                let z = x25519::x25519(s, &p);
                (!z.iter().all(|&b| b == 0)).then(|| z.to_vec())
            }
            KeyExchange::P256(s) => ecdsa::ecdh_shared(Curve::P256, s, peer),
        }
    }
}

/// Düz (şifresiz) el sıkışma iletisi okur: ServerHello / HelloRetryRequest
fn read_plain_handshake<T: Transport>(rd: &mut Reader<T>, hs: &mut Vec<u8>) -> Result<Vec<u8>, Error> {
    loop {
        if hs.len() >= 4 {
            let len = u24be(hs, 1).unwrap();
            if hs.len() >= 4 + len {
                return Ok(hs.drain(..4 + len).collect());
            }
        }
        let (ty, body) = rd.record()?;
        match ty {
            CT_HANDSHAKE => hs.extend_from_slice(&body),
            CT_CCS => continue,
            CT_ALERT => return Err(Error::Alert(*body.get(1).unwrap_or(&0))),
            _ => return Err(Error::Protocol(dil!("ServerHello bekleniyordu", "ServerHello expected"))),
        }
    }
}

fn send_handshake_record<T: Transport>(t: &mut T, msg: &[u8]) -> Result<(), Error> {
    let mut rec = alloc::vec![CT_HANDSHAKE, 3, 1];
    push_u16(&mut rec, msg.len());
    rec.extend_from_slice(msg);
    t.write_all(&rec).map_err(|_| Error::Io)
}

impl<T: Transport> Client<T> {
    /// El sıkışmayı yapar. `rng`: rastgele bayt kaynağı.
    pub fn connect(mut t: T, cfg: &Config, rng: &mut dyn FnMut(&mut [u8])) -> Result<Client<T>, Error> {
        let mut client_random = [0u8; 32];
        let mut session_id = [0u8; 32];
        let mut xsecret = [0u8; 32];
        rng(&mut client_random);
        rng(&mut session_id);
        rng(&mut xsecret);
        let mut kx = KeyExchange::X25519(xsecret);

        // Sürdürme: uygun oturum varsa PSK sun
        let session = cfg.session.filter(|s| s.usable(cfg.server_name, cfg.now) && cfg.suites.contains(&s.suite));
        let psk_offer = session.map(|s| PskOffer {
            session: s,
            age: (((cfg.now - s.issued) * 1000) as u32).wrapping_add(s.age_add),
        });

        // ClientHello'yu oluştur, PSK bağlayıcısını (binder) önceki dökümle doldur
        // 0-RTT: oturum izin veriyor ve veri sınırı aşmıyorsa
        let early_data = cfg.early_data.filter(|d| session.is_some_and(|s| !d.is_empty() && d.len() <= s.max_early_data as usize));
        let build = |kx: &KeyExchange, cookie: Option<&[u8]>, prefix: &[u8], early: bool| -> Vec<u8> {
            let pubkey = kx.public();
            let (mut ch, binder_at) = client_hello(cfg, &client_random, &session_id, (kx.group(), &pubkey), cookie, psk_offer.as_ref(), early);
            if let (Some(at), Some(p)) = (binder_at, &psk_offer) {
                let hk = HashKind::of(p.session.suite);
                let early = hk.extract(&[], &p.session.psk);
                let binder_key = hk.derive_secret(&early, "res binder", &hk.digest(&[]));
                let mut partial = prefix.to_vec();
                partial.extend_from_slice(&ch[..at]);
                let binder = hk.finished(&binder_key, &hk.digest(&partial));
                let off = at + 3; // liste uzunluğu (2) + bağlayıcı uzunluğu (1)
                ch[off..off + binder.len()].copy_from_slice(&binder);
            }
            ch
        };

        let ch = build(&kx, None, &[], early_data.is_some());
        send_handshake_record(&mut t, &ch)?;
        // 0-RTT verisi: PSK'den türetilen "c e traffic" anahtarıyla, hemen
        let mut early_keys = None;
        let mut ccs_sent = false;
        if let (Some(d), Some(p)) = (early_data, &psk_offer) {
            let ehk = HashKind::of(p.session.suite);
            let ets = ehk.derive_secret(&ehk.extract(&[], &p.session.psk), "c e traffic", &ehk.digest(&ch));
            let mut keys = Keys::new(p.session.suite, &ets);
            let mut out = alloc::vec![CT_CCS, 3, 3, 0, 1, 1];
            for part in d.chunks(16384) {
                out.extend_from_slice(&encrypt_record(&mut keys, CT_APPDATA, part));
            }
            t.write_all(&out).map_err(|_| Error::Io)?;
            ccs_sent = true;
            early_keys = Some(keys);
        }
        let mut transcript: Vec<u8> = ch;

        let mut rd = Reader { t: &mut t, buf: Vec::new() };
        let mut hs: Vec<u8> = Vec::new();
        let mut msg = read_plain_handshake(&mut rd, &mut hs)?;
        if msg[0] != HS_SERVER_HELLO {
            return Err(Error::Protocol(dil!("ServerHello bekleniyordu", "ServerHello expected")));
        }
        if v12::chosen(&msg[4..]) && cfg.suites.iter().any(|&s| v12::is_v12(s)) {
            // 0-RTT biletini veren sunucu 1.3 biliyordu
            if early_keys.is_some() {
                return Err(Error::Protocol(dil!("sunucu 0-RTT'den sonra TLS 1.2'ye düştü", "the server fell back to TLS 1.2 after 0-RTT")));
            }
            transcript.extend_from_slice(&msg);
            let d = v12::handshake(&mut rd, hs, transcript, &msg[4..], &client_random, &session_id, xsecret, cfg, rng)?;
            return Ok(Client {
                t,
                suite: d.suite,
                hk: HashKind::of(d.suite),
                read: d.read,
                write: d.write,
                pending: Vec::new(),
                pos: 0,
                closed: false,
                inbuf: d.leftover,
                res_master: Vec::new(),
                server_name: String::from(cfg.server_name),
                now: cfg.now,
                alpn: d.alpn,
                peer_name: d.peer_name,
                resumed: false,
                ocsp_good: d.ocsp_good,
                early_accepted: false,
                sessions: Vec::new(),
                group: d.group,
                chain: d.chain,
            });
        }
        let mut sh = parse_server_hello(&msg[4..], &session_id, cfg.suites)?;

        // HelloRetryRequest: sunucu başka bir grup (P-256) ya da çerez istiyor
        if sh.hrr {
            let hk = HashKind::of(sh.suite);
            let group = sh.share.as_ref().map(|s| s.0);
            match group {
                Some(GROUP_P256) => {
                    let mut seed = [0u8; 40];
                    rng(&mut seed);
                    kx = KeyExchange::P256(ecdsa::ecdh_secret(Curve::P256, &seed).ok_or(Error::Protocol(dil!("P-256 anahtarı üretilemedi", "could not generate a P-256 key")))?);
                }
                Some(GROUP_X25519) | None if sh.cookie.is_some() => {}
                _ => return Err(Error::Protocol(dil!("sunucu desteklenmeyen bir anahtar grubu istedi", "the server asked for an unsupported key group"))),
            }
            // Döküm: ilk ClientHello yerine özeti (message_hash), ardından HRR
            let first_hash = hk.digest(&transcript);
            transcript = alloc::vec![254, 0, 0, hk.len() as u8];
            transcript.extend_from_slice(&first_hash);
            transcript.extend_from_slice(&msg);
            // HRR'den sonra 0-RTT verisi geçersizdir (sunucu onu atar)
            early_keys = None;
            let ch2 = build(&kx, sh.cookie.as_deref(), &transcript, false);
            send_handshake_record(rd.t, &ch2)?;
            transcript.extend_from_slice(&ch2);
            let hrr_suite = sh.suite;
            msg = read_plain_handshake(&mut rd, &mut hs)?;
            sh = parse_server_hello(&msg[4..], &session_id, cfg.suites)?;
            if sh.hrr {
                return Err(Error::Protocol(dil!("ikinci HelloRetryRequest", "second HelloRetryRequest")));
            }
            if sh.suite != hrr_suite {
                return Err(Error::Protocol(dil!("sunucu şifre takımını HRR'den sonra değiştirdi", "the server changed the cipher suite after HRR")));
            }
        }
        transcript.extend_from_slice(&msg);
        let suite = sh.suite;
        let hk = HashKind::of(suite);

        // PSK kabul edildi mi
        let resumed = match (sh.psk, &psk_offer) {
            (Some(0), Some(p)) if HashKind::of(p.session.suite) == hk => true,
            (Some(_), _) => return Err(Error::Protocol(dil!("sunucu geçersiz bir PSK seçti", "the server chose an invalid PSK"))),
            _ => false,
        };

        // Anahtar paylaşımı
        let (group, server_pub) = sh.share.ok_or(Error::Protocol(dil!("sunucu anahtar paylaşımı göndermedi", "the server sent no key share")))?;
        if group != kx.group() {
            return Err(Error::Protocol(dil!("sunucu sunulmayan bir anahtar grubu kullandı", "the server used a key group that was not offered")));
        }
        let shared = kx.shared(&server_pub).ok_or(Error::Protocol(dil!("geçersiz anahtar paylaşımı", "invalid key share")))?;

        // El sıkışma anahtarları
        let empty = hk.digest(&[]);
        let zeros = alloc::vec![0u8; hk.len()];
        let early = match (&psk_offer, resumed) {
            (Some(p), true) => hk.extract(&[], &p.session.psk),
            _ => hk.extract(&[], &zeros),
        };
        let derived = hk.derive_secret(&early, "derived", &empty);
        let hs_secret = hk.extract(&derived, &shared);
        let th = hk.digest(&transcript);
        let c_hs = hk.derive_secret(&hs_secret, "c hs traffic", &th);
        let s_hs = hk.derive_secret(&hs_secret, "s hs traffic", &th);
        let mut s_keys = Keys::new(suite, &s_hs);
        let mut c_keys = Keys::new(suite, &c_hs);

        // Şifreli el sıkışma iletileri
        let mut certs: Vec<Vec<u8>> = Vec::new();
        let mut ocsp: Option<Vec<u8>> = None;
        let mut cert_request: Option<(Vec<u8>, Vec<u16>)> = None;
        let mut alpn = None;
        let mut verified_cv = false;
        let mut peer_name = psk_offer.as_ref().filter(|_| resumed).map(|p| p.session.peer_name.clone()).unwrap_or_default();
        let mut ocsp_good = false;
        let mut early_accepted = false;
        if !hs.is_empty() {
            return Err(Error::Protocol(dil!("ServerHello'dan sonra şifresiz veri", "unencrypted data after ServerHello")));
        }
        let server_finished_th: Vec<u8>;
        'outer: loop {
            while hs.len() >= 4 {
                let len = u24be(&hs, 1).unwrap();
                if hs.len() < 4 + len {
                    break;
                }
                let msg: Vec<u8> = hs.drain(..4 + len).collect();
                let body = &msg[4..];
                let perr = |m: &'static str| Error::Protocol(m);
                match msg[0] {
                    HS_ENCRYPTED_EXTENSIONS => {
                        let mut i = 2;
                        let end = 2 + u16be(body, 0).unwrap_or(0);
                        while i + 4 <= end.min(body.len()) {
                            let ty = u16be(body, i).unwrap();
                            let l = u16be(body, i + 2).unwrap();
                            if ty == 16 && let Some(d) = body.get(i + 4..i + 4 + l) && d.len() > 3 {
                                alpn = core::str::from_utf8(&d[3..]).ok().map(String::from);
                            }
                            if ty == 42 {
                                if early_keys.is_none() || !resumed {
                                    return Err(perr(dil!("sunucu sunulmayan 0-RTT verisini kabul etti", "the server accepted 0-RTT data that was not offered")));
                                }
                                early_accepted = true;
                            }
                            i += 4 + l;
                        }
                    }
                    HS_CERTIFICATE_REQUEST => {
                        cert_request = Some(parse_cert_request(body).ok_or(perr(dil!("CertificateRequest çözümlenemedi", "could not parse CertificateRequest")))?)
                    }
                    HS_CERTIFICATE if resumed => return Err(perr(dil!("sürdürülen oturumda sertifika gönderildi", "certificate sent in a resumed session"))),
                    HS_CERTIFICATE => {
                        let ctx_len = *body.first().ok_or(perr(dil!("Certificate boş", "empty Certificate")))? as usize;
                        let mut i = 1 + ctx_len;
                        let list_end = i + 3 + u24be(body, i).ok_or(perr(dil!("Certificate çözümlenemedi", "could not parse Certificate")))?;
                        i += 3;
                        while i < list_end.min(body.len()) {
                            let l = u24be(body, i).ok_or(perr(dil!("Certificate çözümlenemedi", "could not parse Certificate")))?;
                            certs.push(body.get(i + 3..i + 3 + l).ok_or(perr(dil!("Certificate çözümlenemedi", "could not parse Certificate")))?.to_vec());
                            i += 3 + l;
                            // Girdi uzantıları: yaprağın status_request'i (OCSP yanıtı)
                            let el = u16be(body, i).ok_or(perr(dil!("Certificate çözümlenemedi", "could not parse Certificate")))?;
                            let exts = body.get(i + 2..i + 2 + el).ok_or(perr(dil!("Certificate çözümlenemedi", "could not parse Certificate")))?;
                            if certs.len() == 1 {
                                let mut j = 0;
                                while j + 4 <= exts.len() {
                                    let ty = u16be(exts, j).unwrap();
                                    let xl = u16be(exts, j + 2).unwrap();
                                    let d = exts.get(j + 4..j + 4 + xl).ok_or(perr(dil!("Certificate çözümlenemedi", "could not parse Certificate")))?;
                                    if ty == 5 && d.first() == Some(&1) {
                                        let rl = u24be(d, 1).ok_or(perr(dil!("OCSP çözümlenemedi", "could not parse OCSP")))?;
                                        ocsp = Some(d.get(4..4 + rl).ok_or(perr(dil!("OCSP çözümlenemedi", "could not parse OCSP")))?.to_vec());
                                    }
                                    j += 4 + xl;
                                }
                            }
                            i += 2 + el;
                        }
                        (peer_name, ocsp_good) = check_certs(&certs, ocsp.as_deref(), cfg)?;
                    }
                    HS_CERTIFICATE_VERIFY => {
                        let scheme = u16be(body, 0).ok_or(perr(dil!("CertificateVerify çözümlenemedi", "could not parse CertificateVerify")))? as u16;
                        let l = u16be(body, 2).ok_or(perr(dil!("CertificateVerify çözümlenemedi", "could not parse CertificateVerify")))?;
                        let sig = body.get(4..4 + l).ok_or(perr(dil!("CertificateVerify çözümlenemedi", "could not parse CertificateVerify")))?;
                        let th = hk.digest(&transcript);
                        let leaf = certs.first().and_then(|c| Certificate::parse(c)).ok_or(perr(dil!("sertifika yok", "no certificate")))?;
                        if cfg.verify && !verify_cv(&leaf, scheme, &th, sig) {
                            return Err(perr(dil!("sunucunun CertificateVerify imzası geçersiz", "the server's CertificateVerify signature is invalid")));
                        }
                        verified_cv = true;
                    }
                    HS_FINISHED => {
                        let expect = hk.finished(&s_hs, &hk.digest(&transcript));
                        if body != expect.as_slice() {
                            return Err(perr(dil!("sunucu Finished doğrulanamadı", "could not verify the server's Finished")));
                        }
                        if cfg.verify && !verified_cv && !resumed {
                            return Err(perr(dil!("sunucu kimliğini kanıtlamadı", "the server did not prove its identity")));
                        }
                        transcript.extend_from_slice(&msg);
                        server_finished_th = hk.digest(&transcript);
                        break 'outer;
                    }
                    _ => return Err(perr(dil!("beklenmeyen el sıkışma iletisi", "unexpected handshake message"))),
                }
                transcript.extend_from_slice(&msg);
            }
            let (ty, body) = rd.record()?;
            match ty {
                CT_CCS => continue,
                CT_ALERT => return Err(Error::Alert(*body.get(1).unwrap_or(&0))),
                CT_APPDATA => {
                    let (inner, data) = decrypt(&mut s_keys, ty, &body)?;
                    match inner {
                        CT_HANDSHAKE => hs.extend_from_slice(&data),
                        CT_ALERT => return Err(Error::Alert(*data.get(1).unwrap_or(&0))),
                        _ => return Err(Error::Protocol(dil!("el sıkışma sırasında beklenmeyen kayıt", "unexpected record during the handshake"))),
                    }
                }
                _ => return Err(Error::Protocol(dil!("beklenmeyen kayıt türü", "unexpected record type"))),
            }
        }
        let leftover = core::mem::take(&mut rd.buf);

        // Uygulama trafik anahtarları
        let derived2 = hk.derive_secret(&hs_secret, "derived", &empty);
        let master = hk.extract(&derived2, &zeros);
        let c_ap = hk.derive_secret(&master, "c ap traffic", &server_finished_th);
        let s_ap = hk.derive_secret(&master, "s ap traffic", &server_finished_th);

        // İstemci: ChangeCipherSpec (uyumluluk), [boş Certificate], Finished
        let mut out = if ccs_sent { Vec::new() } else { alloc::vec![CT_CCS, 3, 3, 0, 1, 1] };
        // 0-RTT kabul edildiyse erken verinin sonu, erken anahtarla
        if early_accepted && let Some(keys) = early_keys.as_mut() {
            let eoed = handshake_msg(5, &[]);
            transcript.extend_from_slice(&eoed);
            out.extend_from_slice(&encrypt_record(keys, CT_HANDSHAKE, &eoed));
        }
        if let Some((ctx, schemes)) = &cert_request {
            // Anahtarımızın şemasını sunucu kabul ediyorsa sertifikayı gönder, yoksa boş liste
            let auth = cfg.client_auth.filter(|a| schemes.contains(&a.scheme()));
            let mut body = alloc::vec![ctx.len() as u8];
            body.extend_from_slice(ctx);
            let mut list = Vec::new();
            for c in auth.map(|a| a.chain.as_slice()).unwrap_or(&[]) {
                list.extend_from_slice(&(c.len() as u32).to_be_bytes()[1..]);
                list.extend_from_slice(c);
                list.extend_from_slice(&[0, 0]);
            }
            body.extend_from_slice(&(list.len() as u32).to_be_bytes()[1..]);
            body.extend_from_slice(&list);
            let cert_msg = handshake_msg(HS_CERTIFICATE, &body);
            transcript.extend_from_slice(&cert_msg);
            out.extend_from_slice(&encrypt_record(&mut c_keys, CT_HANDSHAKE, &cert_msg));
            if let Some(a) = auth {
                let sig = a.sign(&hk.digest(&transcript), rng).ok_or(Error::Protocol(dil!("istemci imzası üretilemedi", "could not create the client signature")))?;
                let mut cv = Vec::new();
                cv.extend_from_slice(&a.scheme().to_be_bytes());
                push_u16(&mut cv, sig.len());
                cv.extend_from_slice(&sig);
                let cv_msg = handshake_msg(HS_CERTIFICATE_VERIFY, &cv);
                transcript.extend_from_slice(&cv_msg);
                out.extend_from_slice(&encrypt_record(&mut c_keys, CT_HANDSHAKE, &cv_msg));
            }
        }
        let fin = handshake_msg(HS_FINISHED, &hk.finished(&c_hs, &hk.digest(&transcript)));
        transcript.extend_from_slice(&fin);
        out.extend_from_slice(&encrypt_record(&mut c_keys, CT_HANDSHAKE, &fin));
        t.write_all(&out).map_err(|_| Error::Io)?;
        let res_master = hk.derive_secret(&master, "res master", &hk.digest(&transcript));

        Ok(Client {
            t,
            suite,
            hk,
            read: Keys::new(suite, &s_ap),
            write: Keys::new(suite, &c_ap),
            pending: Vec::new(),
            pos: 0,
            closed: false,
            inbuf: leftover,
            res_master,
            server_name: String::from(cfg.server_name),
            now: cfg.now,
            alpn,
            peer_name,
            resumed,
            ocsp_good,
            early_accepted,
            sessions: Vec::new(),
            group: kx.group(),
            chain: certs,
        })
    }

    /// Seçilen şifre takımının adı
    pub fn suite_name(&self) -> &'static str {
        match self.suite {
            TLS_AES_128_GCM_SHA256 => "TLS_AES_128_GCM_SHA256",
            TLS_AES_256_GCM_SHA384 => "TLS_AES_256_GCM_SHA384",
            TLS_CHACHA20_POLY1305_SHA256 => "TLS_CHACHA20_POLY1305_SHA256",
            s => v12::suite_name(s),
        }
    }

    /// Anlaşılan protokol sürümü
    pub fn version(&self) -> &'static str {
        if v12::is_v12(self.suite) { "TLS 1.2" } else { "TLS 1.3" }
    }

    pub fn write_all(&mut self, data: &[u8]) -> Result<(), Error> {
        for chunk in data.chunks(16384) {
            let rec = encrypt_record(&mut self.write, CT_APPDATA, chunk);
            self.t.write_all(&rec).map_err(|_| Error::Io)?;
        }
        Ok(())
    }

    /// Uygulama verisi okur; sunucu close_notify gönderdiyse 0.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        loop {
            if let Some(n) = self.read_record(buf)? {
                return Ok(n);
            }
        }
    }

    /// Taşımadan okumadan verilebilecek veri var mı
    pub fn ready(&self) -> bool {
        let whole = |b: &[u8]| b.len() >= 5 && b.len() - 5 >= u16::from_be_bytes([b[3], b[4]]) as usize;
        self.pos < self.pending.len() || self.closed || whole(&self.inbuf)
    }

    /// En çok bir kayıt okur; uygulama verisi taşımıyorsa (bilet, anahtar
    /// yenileme) None. Aynı bağlantıdan yazan da varsa bekleyip kalmaz.
    pub fn read_record(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Error> {
        if self.pos < self.pending.len() {
            let n = buf.len().min(self.pending.len() - self.pos);
            buf[..n].copy_from_slice(&self.pending[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(Some(n));
        }
        if self.closed {
            return Ok(Some(0));
        }
        let mut rd = Reader { t: &mut self.t, buf: core::mem::take(&mut self.inbuf) };
        let r = rd.record();
        self.inbuf = rd.buf;
        let (ty, body) = match r {
            Ok(x) => x,
            // close_notify'sız kapanış: HTTP/1.0 için yaygın
            Err(Error::Eof) => {
                self.closed = true;
                return Ok(Some(0));
            }
            Err(e) => return Err(e),
        };
        let v12 = v12::is_v12(self.suite);
        match ty {
            CT_CCS if !v12 => return Ok(None),
            CT_APPDATA => {}
            CT_ALERT | CT_HANDSHAKE if v12 => {}
            CT_ALERT => return Err(Error::Alert(*body.get(1).unwrap_or(&0))),
            _ => return Err(Error::Protocol(dil!("beklenmeyen kayıt türü", "unexpected record type"))),
        }
        let (inner, data) = decrypt(&mut self.read, ty, &body)?;
        match inner {
            CT_APPDATA => {
                self.pending = data;
                self.pos = 0;
            }
            CT_ALERT => {
                if data.get(1) == Some(&0) {
                    self.closed = true;
                    return Ok(Some(0));
                }
                return Err(Error::Alert(*data.get(1).unwrap_or(&0)));
            }
            // TLS 1.2'de tek olasılık HelloRequest: no_renegotiation uyarısıyla geri çevrilir
            CT_HANDSHAKE if v12 => {
                if data != [0, 0, 0, 0] {
                    return Err(Error::Protocol(dil!("beklenmeyen el sıkışma sonrası ileti", "unexpected post-handshake message")));
                }
                let rec = encrypt_record(&mut self.write, CT_ALERT, &[1, 100]);
                self.t.write_all(&rec).map_err(|_| Error::Io)?;
            }
            CT_HANDSHAKE => self.post_handshake(&data)?,
            _ => return Err(Error::Protocol(dil!("beklenmeyen iç kayıt türü", "unexpected inner record type"))),
        }
        Ok(None)
    }

    /// El sıkışma sonrası iletiler: oturum biletleri, KeyUpdate.
    fn post_handshake(&mut self, data: &[u8]) -> Result<(), Error> {
        let hk = self.hk;
        let mut i = 0;
        while i + 4 <= data.len() {
            let len = u24be(data, i + 1).unwrap();
            let body = data.get(i + 4..i + 4 + len).ok_or(Error::Protocol(dil!("bölünmüş el sıkışma iletisi", "fragmented handshake message")))?;
            match data[i] {
                HS_NEW_SESSION_TICKET => {
                    let bad = Error::Protocol(dil!("NewSessionTicket çözümlenemedi", "could not parse NewSessionTicket"));
                    let lifetime = u32::from_be_bytes(body.get(0..4).ok_or(bad.clone())?.try_into().unwrap());
                    let age_add = u32::from_be_bytes(body.get(4..8).ok_or(bad.clone())?.try_into().unwrap());
                    let nl = *body.get(8).ok_or(bad.clone())? as usize;
                    let nonce = body.get(9..9 + nl).ok_or(bad.clone())?;
                    let tl = u16be(body, 9 + nl).ok_or(bad.clone())?;
                    let ticket = body.get(11 + nl..11 + nl + tl).ok_or(bad)?;
                    // Bilet uzantıları: early_data (en çok 0-RTT boyu)
                    let mut max_early_data = 0;
                    let xs = 11 + nl + tl;
                    if let Some(xl) = u16be(body, xs) {
                        let mut j = xs + 2;
                        while j + 4 <= (xs + 2 + xl).min(body.len()) {
                            let ty = u16be(body, j).unwrap();
                            let l = u16be(body, j + 2).unwrap();
                            if ty == 42 && let Some(v) = body.get(j + 4..j + 8) {
                                max_early_data = u32::from_be_bytes(v.try_into().unwrap());
                            }
                            j += 4 + l;
                        }
                    }
                    if lifetime > 0 {
                        self.sessions.push(Session {
                            suite: self.suite,
                            server_name: self.server_name.clone(),
                            peer_name: self.peer_name.clone(),
                            ticket: ticket.to_vec(),
                            psk: hk.expand_label(&self.res_master, "resumption", nonce, hk.len()),
                            age_add,
                            issued: self.now,
                            lifetime,
                            max_early_data,
                        });
                    }
                }
                HS_KEY_UPDATE => {
                    let next = hk.expand_label(&self.read.secret, "traffic upd", &[], hk.len());
                    self.read = Keys::new(self.suite, &next);
                    if body.first() == Some(&1) {
                        let msg = handshake_msg(HS_KEY_UPDATE, &[0]);
                        let rec = encrypt_record(&mut self.write, CT_HANDSHAKE, &msg);
                        self.t.write_all(&rec).map_err(|_| Error::Io)?;
                        let next = hk.expand_label(&self.write.secret, "traffic upd", &[], hk.len());
                        self.write = Keys::new(self.suite, &next);
                    }
                }
                _ => return Err(Error::Protocol(dil!("beklenmeyen el sıkışma sonrası ileti", "unexpected post-handshake message"))),
            }
            i += 4 + len;
        }
        Ok(())
    }

    /// close_notify gönderir.
    pub fn close(&mut self) {
        let rec = encrypt_record(&mut self.write, CT_ALERT, &[1, 0]);
        let _ = self.t.write_all(&rec);
    }

    pub fn transport_ref(&self) -> &T {
        &self.t
    }

    /// Altındaki taşımaya erişim
    pub fn transport(&mut self) -> &mut T {
        &mut self.t
    }
}
