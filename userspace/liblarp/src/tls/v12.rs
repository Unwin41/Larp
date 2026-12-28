//! TLS 1.2 el sıkışması (RFC 5246), yalnızca TLS 1.3 konuşmayan sunucular için.
//!
//! Bilerek dar tutulmuştur (RFC 9325):
//! - yalnızca ECDHE + AEAD takımları (RFC 5289, RFC 7905); RSA anahtar
//!   değişimi, CBC, SHA-1 imzası ve sıkıştırma yok
//! - genişletilmiş ana sır (RFC 7627) sunulur; istemci sertifikası yalnızca o
//!   varken gönderilir (üçlü el sıkışma saldırısı)
//! - sunucu 1.3'ü bildiği hâlde 1.2 seçerse (sürüm düşürme) bağlantı kesilir
//! - yeniden el sıkışma ve oturum sürdürme yok

use crate::dil;
use alloc::string::String;
use alloc::vec::Vec;

use super::client::*;
use super::x509::{self, Certificate, SigAlg};
use crate::crypto::ecdsa::{self, Curve};
use crate::crypto::rsa::{self, HashAlg};

pub const ECDHE_ECDSA_AES_128_GCM_SHA256: u16 = 0xc02b;
pub const ECDHE_ECDSA_AES_256_GCM_SHA384: u16 = 0xc02c;
pub const ECDHE_RSA_AES_128_GCM_SHA256: u16 = 0xc02f;
pub const ECDHE_RSA_AES_256_GCM_SHA384: u16 = 0xc030;
pub const ECDHE_RSA_CHACHA20_POLY1305: u16 = 0xcca8;
pub const ECDHE_ECDSA_CHACHA20_POLY1305: u16 = 0xcca9;

const HS_HELLO_REQUEST: u8 = 0;
const HS_SERVER_KEY_EXCHANGE: u8 = 12;
const HS_SERVER_HELLO_DONE: u8 = 14;
const HS_CLIENT_KEY_EXCHANGE: u8 = 16;
const HS_CERTIFICATE_STATUS: u8 = 22;

/// Bu takım bir TLS 1.2 takımı mı (değilse TLS 1.3)
pub fn is_v12(suite: u16) -> bool {
    suite >> 8 != 0x13
}

pub fn suite_name(suite: u16) -> &'static str {
    match suite {
        ECDHE_ECDSA_AES_128_GCM_SHA256 => "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256",
        ECDHE_ECDSA_AES_256_GCM_SHA384 => "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384",
        ECDHE_RSA_AES_128_GCM_SHA256 => "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256",
        ECDHE_RSA_AES_256_GCM_SHA384 => "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384",
        ECDHE_RSA_CHACHA20_POLY1305 => "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256",
        _ => "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256",
    }
}

fn is_ecdsa(suite: u16) -> bool {
    matches!(suite, ECDHE_ECDSA_AES_128_GCM_SHA256 | ECDHE_ECDSA_AES_256_GCM_SHA384 | ECDHE_ECDSA_CHACHA20_POLY1305)
}

/// TLS 1.2 sözde rastgele işlevi (RFC 5246 §5): P_hash(sır, etiket + tohum)
pub fn prf(hk: HashKind, secret: &[u8], label: &str, seed: &[u8], len: usize) -> Vec<u8> {
    let mut s = label.as_bytes().to_vec();
    s.extend_from_slice(seed);
    let mut a = hk.hmac(secret, &s);
    let mut out = Vec::with_capacity(len + hk.len());
    while out.len() < len {
        let mut m = a.clone();
        m.extend_from_slice(&s);
        out.extend_from_slice(&hk.hmac(secret, &m));
        a = hk.hmac(secret, &a);
    }
    out.truncate(len);
    out
}

/// ServerHello gövdesi TLS 1.2 mi: sürüm 3.3 ve supported_versions uzantısı yok
pub(super) fn chosen(body: &[u8]) -> bool {
    body.get(..2) == Some(&[3, 3]) && hello_exts(body).is_some_and(|e| e.iter().all(|x| x.0 != 43))
}

/// ServerHello uzantıları: (tür, veri). Uzantı bloğu hiç olmayabilir.
fn hello_exts(body: &[u8]) -> Option<Vec<(usize, &[u8])>> {
    let mut i = 35 + *body.get(34)? as usize + 3;
    let mut v = Vec::new();
    if body.len() == i {
        return Some(v);
    }
    if u16be(body, i)? != body.len().checked_sub(i + 2)? {
        return None;
    }
    i += 2;
    while i < body.len() {
        let l = u16be(body, i + 2)?;
        v.push((u16be(body, i)?, body.get(i + 4..i + 4 + l)?));
        i += 4 + l;
    }
    Some(v)
}

struct Hello {
    suite: u16,
    random: [u8; 32],
    ems: bool,
    alpn: Option<String>,
}

fn parse_hello(body: &[u8], session_id: &[u8; 32], cfg: &Config) -> Result<Hello, Error> {
    let bad = Error::Protocol(dil!("ServerHello çözümlenemedi", "could not parse ServerHello"));
    let random: [u8; 32] = body.get(2..34).ok_or(bad.clone())?.try_into().unwrap();
    // TLS 1.3 bilen sunucu daha eskiye düştüyse araya giren biri var (RFC 8446 §4.1.3)
    let offered_13 = cfg.suites.iter().any(|&s| !is_v12(s));
    if offered_13 && matches!(&random[24..], b"DOWNGRD\x01" | b"DOWNGRD\x00") {
        return Err(Error::Protocol(dil!("sürüm düşürme saldırısı algılandı", "downgrade attack detected")));
    }
    let sl = body[34] as usize;
    let sid = body.get(35..35 + sl).ok_or(bad.clone())?;
    if sid == session_id {
        return Err(Error::Protocol(dil!("sunucu sunulmayan bir oturumu sürdürdü", "the server resumed a session that was not offered")));
    }
    let suite = u16be(body, 35 + sl).ok_or(bad.clone())? as u16;
    if !is_v12(suite) || !cfg.suites.contains(&suite) {
        return Err(Error::Protocol(dil!("sunucu sunulmayan bir şifre takımı seçti", "the server chose a cipher suite that was not offered")));
    }
    if body.get(37 + sl) != Some(&0) {
        return Err(Error::Protocol(dil!("sunucu sıkıştırma istedi", "the server asked for compression")));
    }
    let mut h = Hello { suite, random, ems: false, alpn: None };
    for (ty, d) in hello_exts(body).ok_or(bad)? {
        match ty {
            23 => h.ems = true,
            16 if d.len() > 3 => h.alpn = core::str::from_utf8(&d[3..]).ok().map(String::from),
            0xff01 if d != [0] => return Err(Error::Protocol(dil!("renegotiation_info geçersiz", "invalid renegotiation_info"))),
            _ => {}
        }
    }
    Ok(h)
}

/// ServerKeyExchange imzası. TLS 1.2'de ECDSA şeması eğriyi belirlemez.
fn verify_params(cert: &Certificate, suite: u16, scheme: u16, msg: &[u8], sig: &[u8]) -> bool {
    let Some(key) = &cert.key else { return false };
    if is_ecdsa(suite) != matches!(key, x509::PublicKey::Ec { .. }) {
        return false;
    }
    let pss = |h| match key {
        x509::PublicKey::Rsa { n, e } => rsa::PublicKey { n, e }.verify_pss(h, msg, sig),
        _ => false,
    };
    match scheme {
        0x0403 => x509::verify_sig(key, SigAlg::Ecdsa(HashAlg::Sha256), msg, sig),
        0x0503 => x509::verify_sig(key, SigAlg::Ecdsa(HashAlg::Sha384), msg, sig),
        0x0401 => x509::verify_sig(key, SigAlg::RsaPkcs1(HashAlg::Sha256), msg, sig),
        0x0501 => x509::verify_sig(key, SigAlg::RsaPkcs1(HashAlg::Sha384), msg, sig),
        0x0601 => x509::verify_sig(key, SigAlg::RsaPkcs1(HashAlg::Sha512), msg, sig),
        0x0804 => pss(HashAlg::Sha256),
        0x0805 => pss(HashAlg::Sha384),
        0x0806 => pss(HashAlg::Sha512),
        _ => false,
    }
}

/// Certificate gövdesi: 1.3'ten farklı olarak bağlam ve girdi uzantıları yok
fn parse_certs(body: &[u8]) -> Option<Vec<Vec<u8>>> {
    if 3 + u24be(body, 0)? != body.len() {
        return None;
    }
    let mut i = 3;
    let mut v = Vec::new();
    while i < body.len() {
        let l = u24be(body, i)?;
        v.push(body.get(i + 3..i + 3 + l)?.to_vec());
        i += 3 + l;
    }
    Some(v)
}

/// CertificateRequest: sunucunun kabul ettiği imza şemaları
fn parse_request(body: &[u8]) -> Option<Vec<u16>> {
    let i = 1 + *body.first()? as usize;
    let n = u16be(body, i)?;
    let d = body.get(i + 2..i + 2 + n)?;
    Some(d.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect())
}

/// El sıkışmanın sonucu; `Client::connect` bağlantıyı bundan kurar.
pub(super) struct Done {
    pub suite: u16,
    pub read: Keys,
    pub write: Keys,
    pub leftover: Vec<u8>,
    pub alpn: Option<String>,
    pub peer_name: String,
    pub ocsp_good: bool,
    pub group: u16,
    pub chain: Vec<Vec<u8>>,
}

/// ServerHello'dan sonrasını yürütür. `transcript`: ClientHello + ServerHello;
/// `hs`: ServerHello ile aynı kayıtta gelmiş sonraki iletiler.
#[allow(clippy::too_many_arguments)]
pub(super) fn handshake<T: Transport>(
    rd: &mut Reader<T>,
    mut hs: Vec<u8>,
    mut transcript: Vec<u8>,
    hello: &[u8],
    client_random: &[u8; 32],
    session_id: &[u8; 32],
    xsecret: [u8; 32],
    cfg: &Config,
    rng: &mut dyn FnMut(&mut [u8]),
) -> Result<Done, Error> {
    let perr = Error::Protocol;
    let h = parse_hello(hello, session_id, cfg)?;
    let hk = HashKind::of(h.suite);

    // Sunucunun iletileri belirli bir sırayla gelir: Certificate,
    // [CertificateStatus], ServerKeyExchange, [CertificateRequest], ServerHelloDone
    let mut next = |transcript: &mut Vec<u8>, rd: &mut Reader<T>| -> Result<Vec<u8>, Error> {
        let m = read_message(rd, &mut hs)?;
        transcript.extend_from_slice(&m);
        Ok(m)
    };
    let mut msg = next(&mut transcript, rd)?;
    if msg[0] != HS_CERTIFICATE {
        return Err(perr(dil!("sunucu sertifikası bekleniyordu", "server certificate expected")));
    }
    let certs = parse_certs(&msg[4..]).ok_or(perr(dil!("Certificate çözümlenemedi", "could not parse Certificate")))?;
    msg = next(&mut transcript, rd)?;
    let mut ocsp = None;
    if msg[0] == HS_CERTIFICATE_STATUS {
        let b = &msg[4..];
        if b.first() != Some(&1) || u24be(b, 1) != Some(b.len().saturating_sub(4)) {
            return Err(perr(dil!("OCSP çözümlenemedi", "could not parse OCSP")));
        }
        ocsp = Some(b[4..].to_vec());
        msg = next(&mut transcript, rd)?;
    }
    let (peer_name, ocsp_good) = check_certs(&certs, ocsp.as_deref(), cfg)?;

    // ServerKeyExchange: eğri türü (3: adlandırılmış), grup, nokta, imza
    if msg[0] != HS_SERVER_KEY_EXCHANGE {
        return Err(perr(dil!("ServerKeyExchange bekleniyordu", "ServerKeyExchange expected")));
    }
    let bad = perr(dil!("ServerKeyExchange çözümlenemedi", "could not parse ServerKeyExchange"));
    let b = &msg[4..];
    if b.first() != Some(&3) {
        return Err(bad);
    }
    let group = u16be(b, 1).ok_or(bad.clone())? as u16;
    let pl = *b.get(3).ok_or(bad.clone())? as usize;
    let point = b.get(4..4 + pl).ok_or(bad.clone())?;
    let scheme = u16be(b, 4 + pl).ok_or(bad.clone())? as u16;
    let sl = u16be(b, 6 + pl).ok_or(bad.clone())?;
    let sig = b.get(8 + pl..).filter(|s| s.len() == sl).ok_or(bad)?;
    if cfg.verify {
        let mut signed = client_random.to_vec();
        signed.extend_from_slice(&h.random);
        signed.extend_from_slice(&b[..4 + pl]);
        let leaf = Certificate::parse(&certs[0]).ok_or(perr(dil!("sertifika yok", "no certificate")))?;
        if !verify_params(&leaf, h.suite, scheme, &signed, sig) {
            return Err(perr(dil!("sunucunun ServerKeyExchange imzası geçersiz", "the server's ServerKeyExchange signature is invalid")));
        }
    }
    let kx = match group {
        GROUP_X25519 => KeyExchange::X25519(xsecret),
        GROUP_P256 => {
            let mut seed = [0u8; 40];
            rng(&mut seed);
            KeyExchange::P256(ecdsa::ecdh_secret(Curve::P256, &seed).ok_or(perr(dil!("P-256 anahtarı üretilemedi", "could not generate a P-256 key")))?)
        }
        _ => return Err(perr(dil!("sunucu desteklenmeyen bir anahtar grubu istedi", "the server asked for an unsupported key group"))),
    };
    let premaster = kx.shared(point).ok_or(perr(dil!("geçersiz anahtar paylaşımı", "invalid key share")))?;

    msg = next(&mut transcript, rd)?;
    let mut request = None;
    if msg[0] == HS_CERTIFICATE_REQUEST {
        request = Some(parse_request(&msg[4..]).ok_or(perr(dil!("CertificateRequest çözümlenemedi", "could not parse CertificateRequest")))?);
        msg = next(&mut transcript, rd)?;
    }
    if msg[0] != HS_SERVER_HELLO_DONE || msg.len() != 4 {
        return Err(perr(dil!("ServerHelloDone bekleniyordu", "ServerHelloDone expected")));
    }
    if !hs.is_empty() {
        return Err(perr(dil!("ServerHelloDone'dan sonra beklenmeyen veri", "unexpected data after ServerHelloDone")));
    }

    // İstemci: [Certificate], ClientKeyExchange, [CertificateVerify], CCS, Finished
    let mut out = Vec::new();
    let mut send = |transcript: &mut Vec<u8>, ty: u8, body: &[u8]| {
        let m = handshake_msg(ty, body);
        for part in m.chunks(16384) {
            out.extend_from_slice(&[CT_HANDSHAKE, 3, 3]);
            push_u16(&mut out, part.len());
            out.extend_from_slice(part);
        }
        transcript.extend_from_slice(&m);
    };
    let auth = request.as_ref().and_then(|s| cfg.client_auth.filter(|a| h.ems && s.contains(&a.scheme())));
    if request.is_some() {
        let mut list = Vec::new();
        for c in auth.map(|a| a.chain.as_slice()).unwrap_or(&[]) {
            list.extend_from_slice(&(c.len() as u32).to_be_bytes()[1..]);
            list.extend_from_slice(c);
        }
        let mut body = (list.len() as u32).to_be_bytes()[1..].to_vec();
        body.extend_from_slice(&list);
        send(&mut transcript, HS_CERTIFICATE, &body);
    }
    let public = kx.public();
    let mut body = alloc::vec![public.len() as u8];
    body.extend_from_slice(&public);
    send(&mut transcript, HS_CLIENT_KEY_EXCHANGE, &body);

    let mut randoms = client_random.to_vec();
    randoms.extend_from_slice(&h.random);
    let master = if h.ems {
        prf(hk, &premaster, "extended master secret", &hk.digest(&transcript), 48)
    } else {
        prf(hk, &premaster, "master secret", &randoms, 48)
    };
    if let Some(a) = auth {
        let sig = a.sign_msg(&transcript, rng).ok_or(perr(dil!("istemci imzası üretilemedi", "could not create the client signature")))?;
        let mut cv = a.scheme().to_be_bytes().to_vec();
        push_u16(&mut cv, sig.len());
        cv.extend_from_slice(&sig);
        send(&mut transcript, HS_CERTIFICATE_VERIFY, &cv);
    }

    // Anahtar bloğu: istemci anahtarı, sunucu anahtarı, istemci IV, sunucu IV
    let mut seed = h.random.to_vec();
    seed.extend_from_slice(client_random);
    let (kl, il) = Keys::sizes_v12(h.suite);
    let block = prf(hk, &master, "key expansion", &seed, 2 * (kl + il));
    let ivs = &block[2 * kl..];
    let mut write = Keys::new_v12(h.suite, &block[..kl], &ivs[..il]);
    let mut read = Keys::new_v12(h.suite, &block[kl..2 * kl], &ivs[il..]);

    let fin = handshake_msg(HS_FINISHED, &prf(hk, &master, "client finished", &hk.digest(&transcript), 12));
    transcript.extend_from_slice(&fin);
    out.extend_from_slice(&[CT_CCS, 3, 3, 0, 1, 1]);
    out.extend_from_slice(&encrypt_record(&mut write, CT_HANDSHAKE, &fin));
    rd.t.write_all(&out).map_err(|_| Error::Io)?;

    // Sunucu: CCS, Finished. CCS yalnızca burada, bir kez kabul edilir.
    match rd.record()? {
        (CT_CCS, b) if b == [1] => {}
        (CT_ALERT, b) => return Err(Error::Alert(*b.get(1).unwrap_or(&0))),
        _ => return Err(perr(dil!("ChangeCipherSpec bekleniyordu", "ChangeCipherSpec expected"))),
    }
    let mut got = Vec::new();
    while got.len() < 16 {
        let (ty, b) = rd.record()?;
        match decrypt(&mut read, ty, &b)? {
            (CT_HANDSHAKE, d) if !d.is_empty() => got.extend_from_slice(&d),
            (CT_ALERT, d) => return Err(Error::Alert(*d.get(1).unwrap_or(&0))),
            _ => return Err(perr(dil!("sunucu Finished bekleniyordu", "server Finished expected"))),
        }
    }
    if got != handshake_msg(HS_FINISHED, &prf(hk, &master, "server finished", &hk.digest(&transcript), 12)) {
        return Err(perr(dil!("sunucu Finished doğrulanamadı", "could not verify the server's Finished")));
    }
    Ok(Done {
        suite: h.suite,
        read,
        write,
        leftover: core::mem::take(&mut rd.buf),
        alpn: h.alpn,
        peer_name,
        ocsp_good,
        group,
        chain: certs,
    })
}

/// Şifresiz el sıkışma iletisi; 1.3'tekinden farklı olarak CCS'ye izin vermez
/// (erken CCS saldırısı, CVE-2014-0224).
fn read_message<T: Transport>(rd: &mut Reader<T>, hs: &mut Vec<u8>) -> Result<Vec<u8>, Error> {
    loop {
        if hs.len() >= 4 {
            let len = u24be(hs, 1).unwrap();
            if len > 1 << 18 {
                return Err(Error::Protocol(dil!("el sıkışma iletisi çok büyük", "handshake message too large")));
            }
            if hs.len() >= 4 + len {
                let m: Vec<u8> = hs.drain(..4 + len).collect();
                // HelloRequest el sıkışma sürerken yok sayılır ve döküme girmez
                if m[0] == HS_HELLO_REQUEST {
                    continue;
                }
                return Ok(m);
            }
        }
        match rd.record()? {
            (CT_HANDSHAKE, b) if !b.is_empty() => hs.extend_from_slice(&b),
            (CT_ALERT, b) => return Err(Error::Alert(*b.get(1).unwrap_or(&0))),
            _ => return Err(Error::Protocol(dil!("el sıkışma sırasında beklenmeyen kayıt", "unexpected record during the handshake"))),
        }
    }
}
