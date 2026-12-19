//! TLS 1.3 istemcisi (RFC 8446).
//!
//! - Şifre takımları: TLS_CHACHA20_POLY1305_SHA256, TLS_AES_128_GCM_SHA256
//! - Anahtar değişimi: X25519
//! - Sunucu imzaları: ECDSA P-256/P-384, RSA-PSS (CertificateVerify);
//!   sertifika zincirinde ayrıca RSA PKCS#1 v1.5
//! - Oturum sürdürme (PSK), 0-RTT ve istemci sertifikası yok; sunucu istemci
//!   sertifikası isterse boş sertifika gönderilir.
//!
//! Taşıma katmanı `Transport` arayüzüyle soyutlanır; böylece aynı kod hem
//! Larp'ta (TCP soketi) hem ana makinedeki testlerde çalışır.

use alloc::string::String;
use alloc::vec::Vec;

use super::x509::{self, Certificate, ChainError, SigAlg};
use crate::crypto::aes_gcm::Aes128Gcm;
use crate::crypto::chacha20poly1305;
use crate::crypto::hkdf;
use crate::crypto::hmac::hmac;
use crate::crypto::rsa::HashAlg;
use crate::crypto::sha2::{Hash, Sha256};
use crate::crypto::x25519;

pub const TLS_AES_128_GCM_SHA256: u16 = 0x1301;
pub const TLS_CHACHA20_POLY1305_SHA256: u16 = 0x1303;

const CT_CCS: u8 = 20;
const CT_ALERT: u8 = 21;
const CT_HANDSHAKE: u8 = 22;
const CT_APPDATA: u8 = 23;

const HS_CLIENT_HELLO: u8 = 1;
const HS_SERVER_HELLO: u8 = 2;
const HS_NEW_SESSION_TICKET: u8 = 4;
const HS_ENCRYPTED_EXTENSIONS: u8 = 8;
const HS_CERTIFICATE: u8 = 11;
const HS_CERTIFICATE_REQUEST: u8 = 13;
const HS_CERTIFICATE_VERIFY: u8 = 15;
const HS_FINISHED: u8 = 20;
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
            Error::Io => write!(f, "bağlantı hatası"),
            Error::Eof => write!(f, "sunucu bağlantıyı kapattı"),
            Error::Alert(a) => write!(f, "sunucu uyarısı: {}", alert_name(*a)),
            Error::Protocol(m) => write!(f, "TLS: {m}"),
            Error::Certificate(e) => write!(f, "sertifika: {e}"),
        }
    }
}

fn alert_name(a: u8) -> &'static str {
    match a {
        0 => "close_notify",
        10 => "beklenmeyen ileti",
        20 => "kayıt doğrulanamadı",
        40 => "el sıkışma başarısız (ortak şifre takımı/grup yok)",
        42 | 43 | 44 | 45 | 46 => "sertifika sorunu",
        47 => "geçersiz parametre",
        48 => "bilinmeyen CA",
        50 => "çözümleme hatası",
        51 => "şifre çözme hatası",
        70 => "protokol sürümü desteklenmiyor",
        80 => "iç hata",
        109 => "zorunlu uzantı eksik",
        112 => "bilinmeyen sunucu adı (SNI)",
        116 => "sertifika gerekli",
        120 => "uygulama protokolü yok (ALPN)",
        _ => "bilinmeyen uyarı",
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
}

/// Bir yöndeki trafik anahtarları
enum Cipher {
    Chacha([u8; 32]),
    Aes(Aes128Gcm),
}

struct Keys {
    cipher: Cipher,
    iv: [u8; 12],
    seq: u64,
    secret: Vec<u8>,
}

impl Keys {
    fn new(suite: u16, secret: &[u8]) -> Keys {
        let iv: [u8; 12] = hkdf::expand_label::<Sha256>(secret, "iv", &[], 12).try_into().unwrap();
        let cipher = if suite == TLS_AES_128_GCM_SHA256 {
            let k: [u8; 16] = hkdf::expand_label::<Sha256>(secret, "key", &[], 16).try_into().unwrap();
            Cipher::Aes(Aes128Gcm::new(&k))
        } else {
            Cipher::Chacha(hkdf::expand_label::<Sha256>(secret, "key", &[], 32).try_into().unwrap())
        };
        Keys { cipher, iv, seq: 0, secret: secret.to_vec() }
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

/// Kurulmuş TLS bağlantısı
pub struct Client<T: Transport> {
    t: T,
    suite: u16,
    read: Keys,
    write: Keys,
    /// Okunmuş ama henüz verilmemiş uygulama verisi
    pending: Vec<u8>,
    pos: usize,
    closed: bool,
    /// Taşımadan okunmuş, henüz kayda dönüşmemiş baytlar
    inbuf: Vec<u8>,
    /// Sunucunun seçtiği ALPN
    pub alpn: Option<String>,
    /// Yaprak sertifikanın konu adı
    pub peer_name: String,
}

/// El sıkışma sırasında kayıt okuma durumu
struct Reader<'a, T: Transport> {
    t: &'a mut T,
    buf: Vec<u8>,
}

impl<T: Transport> Reader<'_, T> {
    /// Sıradaki kaydı (tür, gövde) okur.
    fn record(&mut self) -> Result<(u8, Vec<u8>), Error> {
        loop {
            if self.buf.len() >= 5 {
                let len = u16::from_be_bytes([self.buf[3], self.buf[4]]) as usize;
                if len > 16384 + 256 {
                    return Err(Error::Protocol("kayıt çok büyük"));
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

/// Şifreli kaydın içini açar: (iç tür, veri)
fn decrypt(keys: &mut Keys, body: &[u8]) -> Result<(u8, Vec<u8>), Error> {
    let mut aad = [CT_APPDATA, 3, 3, 0, 0];
    aad[3..].copy_from_slice(&(body.len() as u16).to_be_bytes());
    let mut pt = keys.open(&aad, body).ok_or(Error::Protocol("kayıt doğrulanamadı (bad_record_mac)"))?;
    // Sondaki sıfır dolguyu at, son bayt iç içerik türü
    while pt.last() == Some(&0) {
        pt.pop();
    }
    let ty = pt.pop().ok_or(Error::Protocol("boş iç kayıt"))?;
    Ok((ty, pt))
}

fn encrypt_record(keys: &mut Keys, ty: u8, data: &[u8]) -> Vec<u8> {
    let mut inner = data.to_vec();
    inner.push(ty);
    let len = inner.len() + 16;
    let hdr = [CT_APPDATA, 3, 3, (len >> 8) as u8, len as u8];
    let ct = keys.seal(&hdr, &inner);
    let mut out = hdr.to_vec();
    out.extend_from_slice(&ct);
    out
}

fn u16be(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as usize)
}

fn u24be(b: &[u8], i: usize) -> Option<usize> {
    Some(((*b.get(i)? as usize) << 16) | ((*b.get(i + 1)? as usize) << 8) | *b.get(i + 2)? as usize)
}

fn push_u16(v: &mut Vec<u8>, x: usize) {
    v.extend_from_slice(&(x as u16).to_be_bytes());
}

fn ext(v: &mut Vec<u8>, ty: u16, body: &[u8]) {
    push_u16(v, ty as usize);
    push_u16(v, body.len());
    v.extend_from_slice(body);
}

fn handshake_msg(ty: u8, body: &[u8]) -> Vec<u8> {
    let mut m = alloc::vec![ty, (body.len() >> 16) as u8, (body.len() >> 8) as u8, body.len() as u8];
    m.extend_from_slice(body);
    m
}

/// Sunucu CertificateVerify / sertifika imzaları için desteklenen şemalar
const SIG_SCHEMES: [u16; 8] = [0x0403, 0x0503, 0x0804, 0x0805, 0x0806, 0x0401, 0x0501, 0x0601];

fn client_hello(cfg: &Config, random: &[u8; 32], session_id: &[u8; 32], pubkey: &[u8; 32]) -> Vec<u8> {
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
    if !cfg.server_name.is_empty() && cfg.server_name.parse::<core::net::Ipv4Addr>().is_err() {
        let name = cfg.server_name.as_bytes();
        let mut sn = Vec::new();
        push_u16(&mut sn, name.len() + 3);
        sn.push(0);
        push_u16(&mut sn, name.len());
        sn.extend_from_slice(name);
        ext(&mut e, 0, &sn);
    }
    // supported_groups: x25519
    ext(&mut e, 10, &[0, 2, 0, 0x1d]);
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
    // supported_versions: TLS 1.3
    ext(&mut e, 43, &[2, 3, 4]);
    // key_share: x25519
    let mut ks = Vec::new();
    push_u16(&mut ks, 36);
    push_u16(&mut ks, 0x1d);
    push_u16(&mut ks, 32);
    ks.extend_from_slice(pubkey);
    ext(&mut e, 51, &ks);
    push_u16(&mut b, e.len());
    b.extend_from_slice(&e);
    handshake_msg(HS_CLIENT_HELLO, &b)
}

/// ServerHello'dan (şifre takımı, sunucunun x25519 açık anahtarı)
fn parse_server_hello(body: &[u8], session_id: &[u8; 32], suites: &[u16]) -> Result<(u16, [u8; 32]), Error> {
    let bad = Error::Protocol("ServerHello çözümlenemedi");
    if body.len() < 38 {
        return Err(bad);
    }
    if body[2..34] == HRR_RANDOM {
        return Err(Error::Protocol("sunucu X25519 dışında bir anahtar grubu istedi (HelloRetryRequest)"));
    }
    let sid_len = body[34] as usize;
    if body.get(35..35 + sid_len) != Some(&session_id[..]) {
        return Err(Error::Protocol("oturum kimliği yankılanmadı"));
    }
    let mut i = 35 + sid_len;
    let suite = u16be(body, i).ok_or(bad.clone())? as u16;
    if !suites.contains(&suite) {
        return Err(Error::Protocol("sunucu sunulmayan bir şifre takımı seçti"));
    }
    i += 3; // takım + sıkıştırma
    let ext_len = u16be(body, i).ok_or(bad.clone())?;
    i += 2;
    let end = i + ext_len;
    let mut version_ok = false;
    let mut key: Option<[u8; 32]> = None;
    while i + 4 <= end.min(body.len()) {
        let ty = u16be(body, i).unwrap();
        let len = u16be(body, i + 2).unwrap();
        let data = body.get(i + 4..i + 4 + len).ok_or(bad.clone())?;
        match ty {
            43 => version_ok = data == [3, 4],
            51 => {
                if u16be(data, 0) != Some(0x1d) || u16be(data, 2) != Some(32) {
                    return Err(Error::Protocol("sunucu X25519 dışında bir anahtar gönderdi"));
                }
                key = data.get(4..36).and_then(|k| k.try_into().ok());
            }
            _ => {}
        }
        i += 4 + len;
    }
    if !version_ok {
        return Err(Error::Protocol("sunucu TLS 1.3 desteklemiyor"));
    }
    Ok((suite, key.ok_or(Error::Protocol("sunucu anahtar paylaşımı göndermedi"))?))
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

impl<T: Transport> Client<T> {
    /// El sıkışmayı yapar. `random`: 96 rastgele bayt (istemci rastgelesi,
    /// oturum kimliği ve X25519 gizli anahtarı için).
    pub fn connect(mut t: T, cfg: &Config, random: &[u8; 96]) -> Result<Client<T>, Error> {
        let client_random: [u8; 32] = random[..32].try_into().unwrap();
        let session_id: [u8; 32] = random[32..64].try_into().unwrap();
        let secret: [u8; 32] = random[64..].try_into().unwrap();
        let pubkey = x25519::public_key(&secret);

        let ch = client_hello(cfg, &client_random, &session_id, &pubkey);
        let mut rec = alloc::vec![CT_HANDSHAKE, 3, 1];
        push_u16(&mut rec, ch.len());
        rec.extend_from_slice(&ch);
        t.write_all(&rec).map_err(|_| Error::Io)?;
        let mut transcript = Sha256::new();
        transcript.update(&ch);

        // ServerHello (şifresiz)
        let mut rd = Reader { t: &mut t, buf: Vec::new() };
        let mut hs: Vec<u8> = Vec::new();
        let sh = loop {
            if hs.len() >= 4 {
                let len = u24be(&hs, 1).unwrap();
                if hs.len() >= 4 + len {
                    let m: Vec<u8> = hs.drain(..4 + len).collect();
                    break m;
                }
            }
            let (ty, body) = rd.record()?;
            match ty {
                CT_HANDSHAKE => hs.extend_from_slice(&body),
                CT_ALERT => return Err(Error::Alert(*body.get(1).unwrap_or(&0))),
                _ => return Err(Error::Protocol("ServerHello bekleniyordu")),
            }
        };
        if sh[0] != HS_SERVER_HELLO {
            return Err(Error::Protocol("ServerHello bekleniyordu"));
        }
        let (suite, server_pub) = parse_server_hello(&sh[4..], &session_id, cfg.suites)?;
        transcript.update(&sh);

        // El sıkışma anahtarları
        let shared = x25519::x25519(&secret, &server_pub);
        if shared.iter().all(|&b| b == 0) {
            return Err(Error::Protocol("geçersiz X25519 anahtarı"));
        }
        let empty = Sha256::digest(&[]);
        let early = hkdf::extract::<Sha256>(&[], &[0u8; 32]);
        let derived = hkdf::derive_secret::<Sha256>(&early, "derived", &empty);
        let hs_secret = hkdf::extract::<Sha256>(&derived, &shared);
        let th = transcript.clone().finish();
        let c_hs = hkdf::derive_secret::<Sha256>(&hs_secret, "c hs traffic", &th);
        let s_hs = hkdf::derive_secret::<Sha256>(&hs_secret, "s hs traffic", &th);
        let mut s_keys = Keys::new(suite, &s_hs);
        let mut c_keys = Keys::new(suite, &c_hs);

        // Şifreli el sıkışma iletileri
        let mut certs: Vec<Vec<u8>> = Vec::new();
        let mut cert_requested = false;
        let mut alpn = None;
        let mut verified_cv = false;
        let mut peer_name = String::new();
        if !hs.is_empty() {
            return Err(Error::Protocol("ServerHello'dan sonra şifresiz veri"));
        }
        let server_finished_th: Vec<u8>;
        'outer: loop {
            // Tamponda tam ileti varsa işle
            while hs.len() >= 4 {
                let len = u24be(&hs, 1).unwrap();
                if hs.len() < 4 + len {
                    break;
                }
                let msg: Vec<u8> = hs.drain(..4 + len).collect();
                let body = &msg[4..];
                match msg[0] {
                    HS_ENCRYPTED_EXTENSIONS => {
                        // ALPN (16)
                        let mut i = 2;
                        let end = 2 + u16be(body, 0).unwrap_or(0);
                        while i + 4 <= end.min(body.len()) {
                            let ty = u16be(body, i).unwrap();
                            let l = u16be(body, i + 2).unwrap();
                            if ty == 16 && let Some(d) = body.get(i + 4..i + 4 + l) && d.len() > 3 {
                                alpn = core::str::from_utf8(&d[3..]).ok().map(String::from);
                            }
                            i += 4 + l;
                        }
                    }
                    HS_CERTIFICATE_REQUEST => cert_requested = true,
                    HS_CERTIFICATE => {
                        let ctx_len = *body.first().ok_or(Error::Protocol("Certificate boş"))? as usize;
                        let mut i = 1 + ctx_len;
                        let list_end = i + 3 + u24be(body, i).ok_or(Error::Protocol("Certificate çözümlenemedi"))?;
                        i += 3;
                        while i < list_end.min(body.len()) {
                            let l = u24be(body, i).ok_or(Error::Protocol("Certificate çözümlenemedi"))?;
                            certs.push(body.get(i + 3..i + 3 + l).ok_or(Error::Protocol("Certificate çözümlenemedi"))?.to_vec());
                            i += 3 + l;
                            i += 2 + u16be(body, i).ok_or(Error::Protocol("Certificate çözümlenemedi"))?;
                        }
                        let chain: Vec<&[u8]> = certs.iter().map(|c| c.as_slice()).collect();
                        if cfg.verify {
                            x509::verify_chain(&chain, cfg.roots, cfg.server_name, cfg.now).map_err(Error::Certificate)?;
                        }
                        if let Some(c) = chain.first().and_then(|c| Certificate::parse(c)) {
                            peer_name = c.subject_name();
                        }
                    }
                    HS_CERTIFICATE_VERIFY => {
                        let scheme = u16be(body, 0).ok_or(Error::Protocol("CertificateVerify çözümlenemedi"))? as u16;
                        let l = u16be(body, 2).ok_or(Error::Protocol("CertificateVerify çözümlenemedi"))?;
                        let sig = body.get(4..4 + l).ok_or(Error::Protocol("CertificateVerify çözümlenemedi"))?;
                        let th = transcript.clone().finish();
                        let leaf = certs.first().and_then(|c| Certificate::parse(c)).ok_or(Error::Protocol("sertifika yok"))?;
                        if cfg.verify && !verify_cv(&leaf, scheme, &th, sig) {
                            return Err(Error::Protocol("sunucunun CertificateVerify imzası geçersiz"));
                        }
                        verified_cv = true;
                    }
                    HS_FINISHED => {
                        let fk = hkdf::expand_label::<Sha256>(&s_hs, "finished", &[], 32);
                        let expect = hmac::<Sha256>(&fk, &transcript.clone().finish());
                        if body != expect.as_slice() {
                            return Err(Error::Protocol("sunucu Finished doğrulanamadı"));
                        }
                        if cfg.verify && !verified_cv {
                            return Err(Error::Protocol("sunucu kimliğini kanıtlamadı"));
                        }
                        transcript.update(&msg);
                        server_finished_th = transcript.clone().finish();
                        break 'outer;
                    }
                    _ => return Err(Error::Protocol("beklenmeyen el sıkışma iletisi")),
                }
                transcript.update(&msg);
            }
            let (ty, body) = rd.record()?;
            match ty {
                CT_CCS => continue, // uyumluluk için gönderilen ChangeCipherSpec
                CT_ALERT => return Err(Error::Alert(*body.get(1).unwrap_or(&0))),
                CT_APPDATA => {
                    let (inner, data) = decrypt(&mut s_keys, &body)?;
                    match inner {
                        CT_HANDSHAKE => hs.extend_from_slice(&data),
                        CT_ALERT => return Err(Error::Alert(*data.get(1).unwrap_or(&0))),
                        _ => return Err(Error::Protocol("el sıkışma sırasında beklenmeyen kayıt")),
                    }
                }
                _ => return Err(Error::Protocol("beklenmeyen kayıt türü")),
            }
        }
        let leftover = core::mem::take(&mut rd.buf);

        // Uygulama trafik anahtarları
        let derived2 = hkdf::derive_secret::<Sha256>(&hs_secret, "derived", &empty);
        let master = hkdf::extract::<Sha256>(&derived2, &[0u8; 32]);
        let c_ap = hkdf::derive_secret::<Sha256>(&master, "c ap traffic", &server_finished_th);
        let s_ap = hkdf::derive_secret::<Sha256>(&master, "s ap traffic", &server_finished_th);

        // İstemci: ChangeCipherSpec (uyumluluk), [boş Certificate], Finished
        let mut out = alloc::vec![CT_CCS, 3, 3, 0, 1, 1];
        if cert_requested {
            let empty_cert = handshake_msg(HS_CERTIFICATE, &[0, 0, 0, 0]);
            transcript.update(&empty_cert);
            out.extend_from_slice(&encrypt_record(&mut c_keys, CT_HANDSHAKE, &empty_cert));
        }
        let fk = hkdf::expand_label::<Sha256>(&c_hs, "finished", &[], 32);
        let fin = handshake_msg(HS_FINISHED, &hmac::<Sha256>(&fk, &transcript.clone().finish()));
        out.extend_from_slice(&encrypt_record(&mut c_keys, CT_HANDSHAKE, &fin));
        t.write_all(&out).map_err(|_| Error::Io)?;

        Ok(Client {
            t,
            suite,
            read: Keys::new(suite, &s_ap),
            write: Keys::new(suite, &c_ap),
            pending: Vec::new(),
            pos: 0,
            closed: false,
            inbuf: leftover,
            alpn,
            peer_name,
        })
    }

    /// Seçilen şifre takımının adı
    pub fn suite_name(&self) -> &'static str {
        match self.suite {
            TLS_AES_128_GCM_SHA256 => "TLS_AES_128_GCM_SHA256",
            _ => "TLS_CHACHA20_POLY1305_SHA256",
        }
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
            if self.pos < self.pending.len() {
                let n = buf.len().min(self.pending.len() - self.pos);
                buf[..n].copy_from_slice(&self.pending[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if self.closed {
                return Ok(0);
            }
            let mut rd = Reader { t: &mut self.t, buf: core::mem::take(&mut self.inbuf) };
            let r = rd.record();
            self.inbuf = rd.buf;
            let (ty, body) = match r {
                Ok(x) => x,
                // close_notify'sız kapanış: kesilmiş olabilir ama HTTP/1.0 için yaygın
                Err(Error::Eof) => {
                    self.closed = true;
                    return Ok(0);
                }
                Err(e) => return Err(e),
            };
            match ty {
                CT_CCS => continue,
                CT_APPDATA => {}
                CT_ALERT => return Err(Error::Alert(*body.get(1).unwrap_or(&0))),
                _ => return Err(Error::Protocol("beklenmeyen kayıt türü")),
            }
            let (inner, data) = decrypt(&mut self.read, &body)?;
            match inner {
                CT_APPDATA => {
                    self.pending = data;
                    self.pos = 0;
                }
                CT_ALERT => {
                    if data.get(1) == Some(&0) {
                        self.closed = true;
                        return Ok(0);
                    }
                    return Err(Error::Alert(*data.get(1).unwrap_or(&0)));
                }
                CT_HANDSHAKE => self.post_handshake(&data)?,
                _ => return Err(Error::Protocol("beklenmeyen iç kayıt türü")),
            }
        }
    }

    /// El sıkışma sonrası iletiler: oturum biletleri (yok sayılır), KeyUpdate.
    fn post_handshake(&mut self, data: &[u8]) -> Result<(), Error> {
        let mut i = 0;
        while i + 4 <= data.len() {
            let len = u24be(data, i + 1).unwrap();
            let body = data.get(i + 4..i + 4 + len).ok_or(Error::Protocol("bölünmüş el sıkışma iletisi"))?;
            match data[i] {
                HS_NEW_SESSION_TICKET => {}
                HS_KEY_UPDATE => {
                    let next = hkdf::expand_label::<Sha256>(&self.read.secret, "traffic upd", &[], 32);
                    self.read = Keys::new(self.suite, &next);
                    if body.first() == Some(&1) {
                        // Karşılık olarak kendi anahtarımızı yenile
                        let msg = handshake_msg(HS_KEY_UPDATE, &[0]);
                        let rec = encrypt_record(&mut self.write, CT_HANDSHAKE, &msg);
                        self.t.write_all(&rec).map_err(|_| Error::Io)?;
                        let next = hkdf::expand_label::<Sha256>(&self.write.secret, "traffic upd", &[], 32);
                        self.write = Keys::new(self.suite, &next);
                    }
                }
                _ => return Err(Error::Protocol("beklenmeyen el sıkışma sonrası ileti")),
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

    /// Altındaki taşımaya erişim
    pub fn transport(&mut self) -> &mut T {
        &mut self.t
    }
}
