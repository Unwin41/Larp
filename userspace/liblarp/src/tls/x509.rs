//! X.509 sertifikaları: ayrıştırma, imza zinciri, geçerlilik ve ad denetimi.

use crate::dil;
use alloc::string::String;
use alloc::vec::Vec;

use super::der::{self, Reader, Tlv};
use crate::crypto::ecdsa::{self, Curve};
use crate::crypto::rsa::{self, HashAlg};

// OID'ler (DER içeriği)
const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_SHA256_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const OID_SHA384_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c];
const OID_SHA512_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d];
const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_P384: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const OID_ECDSA_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03];
const OID_ECDSA_SHA512: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x04];
const OID_SAN: &[u8] = &[0x55, 0x1d, 0x11];
const OID_BASIC: &[u8] = &[0x55, 0x1d, 0x13];
const OID_CN: &[u8] = &[0x55, 0x04, 0x03];
const OID_EKU: &[u8] = &[0x55, 0x1d, 0x25];
const OID_AIA: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x01, 0x01];
const OID_AD_OCSP: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x30, 0x01];
const OID_SHA1: &[u8] = &[0x2b, 0x0e, 0x03, 0x02, 0x1a];
const OID_KP_OCSP_SIGNING: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x09];

/// Sertifikanın açık anahtarı
#[derive(Clone, Debug)]
pub enum PublicKey<'a> {
    Rsa { n: &'a [u8], e: &'a [u8] },
    Ec { curve: Curve, point: &'a [u8] },
}

/// Sertifika imza algoritması
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SigAlg {
    RsaPkcs1(HashAlg),
    Ecdsa(HashAlg),
}

#[derive(Clone, Debug)]
pub struct Certificate<'a> {
    /// İmzalanan kısım (TBSCertificate, başlık dahil)
    pub tbs: &'a [u8],
    pub sig_alg: Option<SigAlg>,
    pub signature: &'a [u8],
    /// Ham DER adları (zincir eşleştirme için)
    pub issuer: &'a [u8],
    pub subject: &'a [u8],
    pub not_before: u64,
    pub not_after: u64,
    pub key: Option<PublicKey<'a>>,
    pub is_ca: bool,
    /// subjectAltName dNSName girdileri
    pub dns_names: Vec<&'a str>,
    /// subjectAltName iPAddress girdileri
    pub ip_addrs: Vec<&'a [u8]>,
    /// Seri numarası (INTEGER içeriği)
    pub serial: &'a [u8],
    /// Genişletilmiş anahtar kullanımında OCSPSigning var mı
    pub ocsp_signing: bool,
    /// Yetkili bilgisi erişimi (AIA) uzantısındaki OCSP adresi
    pub ocsp_url: Option<&'a str>,
    /// Açık anahtarın BIT STRING içeriği (OCSP CertID anahtar özeti için)
    pub spki_key: &'a [u8],
}

fn sig_alg(oid: &[u8]) -> Option<SigAlg> {
    Some(match oid {
        OID_SHA256_RSA => SigAlg::RsaPkcs1(HashAlg::Sha256),
        OID_SHA384_RSA => SigAlg::RsaPkcs1(HashAlg::Sha384),
        OID_SHA512_RSA => SigAlg::RsaPkcs1(HashAlg::Sha512),
        OID_ECDSA_SHA256 => SigAlg::Ecdsa(HashAlg::Sha256),
        OID_ECDSA_SHA384 => SigAlg::Ecdsa(HashAlg::Sha384),
        OID_ECDSA_SHA512 => SigAlg::Ecdsa(HashAlg::Sha512),
        _ => return None,
    })
}

fn parse_spki(spki: Tlv<'_>) -> Option<PublicKey<'_>> {
    let mut r = spki.reader();
    let mut alg = r.expect(der::SEQUENCE)?.reader();
    let oid = alg.expect(der::OID)?;
    let bits = r.expect(der::BIT_STRING)?.bit_string()?;
    match oid.value {
        OID_RSA => {
            let mut k = Reader::new(bits).expect(der::SEQUENCE)?.reader();
            let n = k.expect(der::INTEGER)?.unsigned()?;
            let e = k.expect(der::INTEGER)?.unsigned()?;
            Some(PublicKey::Rsa { n, e })
        }
        OID_EC => {
            let curve = match alg.expect(der::OID)?.value {
                OID_P256 => Curve::P256,
                OID_P384 => Curve::P384,
                _ => return None,
            };
            Some(PublicKey::Ec { curve, point: bits })
        }
        _ => None,
    }
}

impl<'a> Certificate<'a> {
    /// DER kodlu sertifikayı ayrıştırır.
    pub fn parse(data: &'a [u8]) -> Option<Certificate<'a>> {
        let mut top = Reader::new(data).expect(der::SEQUENCE)?.reader();
        let tbs = top.expect(der::SEQUENCE)?;
        let alg = top.expect(der::SEQUENCE)?;
        let signature = top.expect(der::BIT_STRING)?.bit_string()?;
        let sig_oid = alg.reader().expect(der::OID)?;

        let mut t = tbs.reader();
        t.optional(0xa0); // sürüm
        let serial = t.expect(der::INTEGER)?.value;
        t.expect(der::SEQUENCE)?; // imza algoritması (dıştakiyle aynı)
        let issuer = t.expect(der::SEQUENCE)?;
        let mut validity = t.expect(der::SEQUENCE)?.reader();
        let not_before = der::time(&validity.next()?)?;
        let not_after = der::time(&validity.next()?)?;
        let subject = t.expect(der::SEQUENCE)?;
        let spki = t.expect(der::SEQUENCE)?;
        let key = parse_spki(spki);
        let spki_key = {
            let mut r = spki.reader();
            r.next();
            r.expect(der::BIT_STRING).and_then(|b| b.bit_string()).unwrap_or(&[])
        };
        let mut cert = Certificate {
            tbs: tbs.raw,
            sig_alg: sig_alg(sig_oid.value),
            signature,
            issuer: issuer.raw,
            subject: subject.raw,
            not_before,
            not_after,
            key,
            is_ca: false,
            dns_names: Vec::new(),
            ip_addrs: Vec::new(),
            serial,
            ocsp_signing: false,
            ocsp_url: None,
            spki_key,
        };
        t.optional(0x81);
        t.optional(0x82);
        if let Some(ext) = t.optional(0xa3) {
            let mut list = ext.reader().expect(der::SEQUENCE)?.reader();
            while let Some(e) = list.next() {
                let mut e = e.reader();
                let oid = e.expect(der::OID)?;
                e.optional(der::BOOLEAN);
                let val = e.expect(der::OCTET_STRING)?;
                match oid.value {
                    OID_SAN => {
                        let mut names = Reader::new(val.value).expect(der::SEQUENCE)?.reader();
                        while let Some(n) = names.next() {
                            match n.tag {
                                0x82 => {
                                    if let Ok(s) = core::str::from_utf8(n.value) {
                                        cert.dns_names.push(s);
                                    }
                                }
                                0x87 => cert.ip_addrs.push(n.value),
                                _ => {}
                            }
                        }
                    }
                    OID_AIA => {
                        let mut list = Reader::new(val.value).expect(der::SEQUENCE)?.reader();
                        while let Some(ad) = list.next() {
                            let mut a = ad.reader();
                            if a.expect(der::OID).is_some_and(|o| o.value == OID_AD_OCSP)
                                && let Some(loc) = a.next()
                                && loc.tag == 0x86
                            {
                                cert.ocsp_url = core::str::from_utf8(loc.value).ok();
                            }
                        }
                    }
                    OID_EKU => {
                        let mut list = Reader::new(val.value).expect(der::SEQUENCE)?.reader();
                        while let Some(o) = list.next() {
                            if o.value == OID_KP_OCSP_SIGNING {
                                cert.ocsp_signing = true;
                            }
                        }
                    }
                    OID_BASIC => {
                        let mut bc = Reader::new(val.value).expect(der::SEQUENCE)?.reader();
                        if let Some(b) = bc.optional(der::BOOLEAN) {
                            cert.is_ca = b.value.first().is_some_and(|&v| v != 0);
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(cert)
    }

    /// Bu sertifika `issuer`'ın anahtarıyla imzalanmış mı?
    pub fn signed_by(&self, issuer: &Certificate) -> bool {
        let (Some(alg), Some(key)) = (self.sig_alg, &issuer.key) else { return false };
        verify_sig(key, alg, self.tbs, self.signature)
    }

    /// Okunabilir konu adı (ortak ad varsa o)
    pub fn subject_name(&self) -> String {
        common_name(self.subject).unwrap_or_else(|| String::from("?"))
    }

    /// Ana makine adı sertifikaya uyuyor mu (SAN; joker yalnızca en soldaki etiket)
    pub fn matches_host(&self, host: &str) -> bool {
        match crate::web::url::ip_literal(host) {
            Some(core::net::IpAddr::V4(ip)) => return self.ip_addrs.iter().any(|a| *a == ip.octets()),
            Some(core::net::IpAddr::V6(ip)) => return self.ip_addrs.iter().any(|a| *a == ip.octets()),
            None => {}
        }
        let host = host.trim_end_matches('.');
        self.dns_names.iter().any(|pat| {
            let pat = pat.trim_end_matches('.');
            if let Some(suffix) = pat.strip_prefix("*.") {
                match host.split_once('.') {
                    Some((label, rest)) => !label.is_empty() && rest.eq_ignore_ascii_case(suffix) && suffix.contains('.'),
                    None => false,
                }
            } else {
                pat.eq_ignore_ascii_case(host)
            }
        })
    }
}

/// Adın ortak adı (CN) bileşeni
fn common_name(name: &[u8]) -> Option<String> {
    let mut rdns = Reader::new(name).expect(der::SEQUENCE)?.reader();
    while let Some(set) = rdns.next() {
        let mut set = set.reader();
        while let Some(atv) = set.next() {
            let mut a = atv.reader();
            if a.expect(der::OID)?.value == OID_CN {
                let v = a.next()?;
                return core::str::from_utf8(v.value).ok().map(String::from);
            }
        }
    }
    None
}

/// Genel imza doğrulama: sertifika imzaları ve TLS CertificateVerify
pub fn verify_sig(key: &PublicKey, alg: SigAlg, msg: &[u8], sig: &[u8]) -> bool {
    match (key, alg) {
        (PublicKey::Rsa { n, e }, SigAlg::RsaPkcs1(h)) => rsa::PublicKey { n, e }.verify_pkcs1(h, msg, sig),
        (PublicKey::Ec { curve, point }, SigAlg::Ecdsa(h)) => {
            let Some((r, s)) = ecdsa::parse_der_sig(sig) else { return false };
            ecdsa::verify(*curve, point, &h.digest(msg), &r, &s)
        }
        _ => false,
    }
}

/// Zincir doğrulama hatası
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChainError {
    Empty,
    Parse,
    Expired(String),
    NotYetValid(String),
    NameMismatch(String),
    UnknownIssuer(String),
    BadSignature(String),
    TooLong,
    /// OCSP yanıtı sertifikanın iptal edildiğini söylüyor
    Revoked(String),
    /// Zımbalanmış OCSP yanıtı doğrulanamadı
    BadOcsp(&'static str),
}

impl core::fmt::Display for ChainError {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            ChainError::Empty => dil!(write!(f, "sunucu sertifika göndermedi" => "the server sent no certificate")),
            ChainError::Parse => dil!(write!(f, "sertifika çözümlenemedi" => "could not parse the certificate")),
            ChainError::Expired(n) => dil!(write!(f, "sertifikanın süresi dolmuş: {n}" => "the certificate has expired: {n}")),
            ChainError::NotYetValid(n) => dil!(write!(f, "sertifika henüz geçerli değil: {n} (saat doğru mu?)" => "the certificate is not valid yet: {n} (is the clock right?)")),
            ChainError::NameMismatch(n) => dil!(write!(f, "sertifika bu ad için değil: {n}" => "the certificate is not for this name: {n}")),
            ChainError::UnknownIssuer(n) => dil!(write!(f, "güvenilmeyen düzenleyici: {n}" => "untrusted issuer: {n}")),
            ChainError::BadSignature(n) => dil!(write!(f, "sertifika imzası geçersiz: {n}" => "invalid certificate signature: {n}")),
            ChainError::TooLong => dil!(write!(f, "sertifika zinciri çok uzun" => "the certificate chain is too long")),
            ChainError::Revoked(n) => dil!(write!(f, "sertifika iptal edilmiş (OCSP): {n}" => "the certificate has been revoked (OCSP): {n}")),
            ChainError::BadOcsp(m) => dil!(write!(f, "OCSP yanıtı geçersiz: {m}" => "invalid OCSP response: {m}")),
        }
    }
}

/// Sunucunun gönderdiği zinciri (ilk öğe yaprak) güvenilen köklere bağlar,
/// geçerlilik tarihlerini ve ana makine adını denetler.
pub fn verify_chain(chain: &[&[u8]], roots: &[Vec<u8>], host: &str, now: u64) -> Result<(), ChainError> {
    let certs: Vec<Certificate> = chain.iter().map(|c| Certificate::parse(c).ok_or(ChainError::Parse)).collect::<Result<_, _>>()?;
    let leaf = certs.first().ok_or(ChainError::Empty)?;
    if !leaf.matches_host(host) {
        return Err(ChainError::NameMismatch(host.into()));
    }
    let check_time = |c: &Certificate| {
        if now < c.not_before {
            Err(ChainError::NotYetValid(c.subject_name()))
        } else if now > c.not_after {
            Err(ChainError::Expired(c.subject_name()))
        } else {
            Ok(())
        }
    };
    let mut cur = leaf.clone();
    for _ in 0..8 {
        check_time(&cur)?;
        // Güvenilen bir kök bunu imzalamış mı?
        for r in roots {
            if let Some(root) = Certificate::parse(r)
                && root.subject == cur.issuer
                && cur.signed_by(&root)
            {
                return check_time(&root);
            }
        }
        // Gönderilen ara sertifikalardan biri?
        let next = certs[1..].iter().find(|c| c.subject == cur.issuer && c.is_ca);
        match next {
            Some(n) if cur.signed_by(n) => cur = n.clone(),
            Some(_) => return Err(ChainError::BadSignature(cur.subject_name())),
            None => return Err(ChainError::UnknownIssuer(common_name(cur.issuer).unwrap_or_else(|| String::from("?")))),
        }
    }
    Err(ChainError::TooLong)
}

/// PEM metnindeki "CERTIFICATE" bloklarını DER olarak döner.
pub fn parse_pem(text: &str) -> Vec<Vec<u8>> {
    pem_blocks(text, "CERTIFICATE")
}

/// PEM metnindeki `-----BEGIN ETİKET-----` bloklarının DER içerikleri
pub fn pem_blocks(text: &str, label: &str) -> Vec<Vec<u8>> {
    let begin = alloc::format!("-----BEGIN {label}-----");
    let end = alloc::format!("-----END {label}-----");
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        let l = line.trim();
        if l == begin {
            cur = Some(String::new());
        } else if l == end {
            if let Some(b64) = cur.take()
                && let Some(d) = base64(&b64)
            {
                out.push(d);
            }
        } else if let Some(c) = cur.as_mut() {
            c.push_str(l);
        }
    }
    out
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = s.bytes().filter(|&c| c != b'=' && !c.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut acc = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            acc |= val(c)? << (18 - 6 * i);
        }
        let n = chunk.len() * 6 / 8;
        for i in 0..n {
            out.push((acc >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

/// Yaprağı imzalayan sertifika (gönderilen zincirde ya da köklerde)
pub fn find_issuer(leaf: &Certificate, chain: &[&[u8]], roots: &[Vec<u8>]) -> Option<Vec<u8>> {
    chain
        .iter()
        .skip(1)
        .map(|c| c.to_vec())
        .chain(roots.iter().cloned())
        .find(|der| Certificate::parse(der).is_some_and(|c| c.subject == leaf.issuer && leaf.signed_by(&c)))
}

/// Zımbalanmış OCSP yanıtını (RFC 6960, BasicOCSPResponse) doğrular:
/// imza düzenleyiciye ya da onun yetkilendirdiği (OCSPSigning) yanıtlayıcıya
/// ait olmalı, seri numarası yaprağınkiyle eşleşmeli, tarihler geçerli
/// olmalı. İptal edilmişse `Revoked`. (CertID'deki düzenleyici özetleri
/// denetlenmez: imzayı düzenleyici attığı için seri numarası yeterlidir.)
pub fn verify_ocsp(resp: &[u8], leaf: &Certificate, issuer: &Certificate, now: u64) -> Result<(), ChainError> {
    let bad = ChainError::BadOcsp;
    let mut top = Reader::new(resp).expect(der::SEQUENCE).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?.reader();
    let status = top.expect(0x0a).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
    if status.value != [0] {
        return Err(bad(dil!("yanıtlayıcı başarısız durum döndü", "the responder returned a failure status")));
    }
    let rb = top.expect(0xa0).ok_or(bad(dil!("yanıt gövdesi yok", "no response body")))?;
    let mut rb = rb.reader().expect(der::SEQUENCE).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?.reader();
    rb.expect(der::OID).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
    let basic = rb.expect(der::OCTET_STRING).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
    let mut b = Reader::new(basic.value).expect(der::SEQUENCE).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?.reader();
    let tbs = b.expect(der::SEQUENCE).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
    let alg_oid = b.expect(der::SEQUENCE).and_then(|a| a.reader().expect(der::OID)).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
    let sig = b.expect(der::BIT_STRING).and_then(|s| s.bit_string()).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
    let alg = sig_alg(alg_oid.value).ok_or(bad(dil!("desteklenmeyen imza algoritması", "unsupported signature algorithm")))?;
    // İmzalayan: düzenleyicinin kendisi ya da yanıttaki yetkili yanıtlayıcı sertifikası
    let mut signed = issuer.key.as_ref().is_some_and(|k| verify_sig(k, alg, tbs.raw, sig));
    if !signed && let Some(certs) = b.optional(0xa0) {
        let mut list = certs.reader().expect(der::SEQUENCE).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?.reader();
        while let Some(c) = list.next() {
            if let Some(rc) = Certificate::parse(c.raw)
                && rc.ocsp_signing
                && rc.issuer == leaf.issuer
                && rc.signed_by(issuer)
                && now >= rc.not_before
                && now <= rc.not_after
                && rc.key.as_ref().is_some_and(|k| verify_sig(k, alg, tbs.raw, sig))
            {
                signed = true;
                break;
            }
        }
    }
    if !signed {
        return Err(bad(dil!("imza doğrulanamadı", "could not verify the signature")));
    }
    let mut t = tbs.reader();
    t.optional(0xa0); // sürüm
    t.next().ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?; // responderID
    t.expect(der::GEN_TIME).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?; // producedAt
    let mut responses = t.expect(der::SEQUENCE).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?.reader();
    while let Some(single) = responses.next() {
        let mut sr = single.reader();
        let mut cert_id = sr.expect(der::SEQUENCE).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?.reader();
        cert_id.next();
        cert_id.next();
        cert_id.next();
        let serial = cert_id.expect(der::INTEGER).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
        if serial.value != leaf.serial {
            continue;
        }
        let status = sr.next().ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
        let this_update = sr.expect(der::GEN_TIME).and_then(|t| der::time(&t)).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
        // Saat kaymasına 5 dakika pay
        if this_update > now + 300 {
            return Err(bad(dil!("yanıt gelecekten", "the response is from the future")));
        }
        if let Some(next) = sr.optional(0xa0) {
            let nu = next.reader().expect(der::GEN_TIME).and_then(|t| der::time(&t)).ok_or(bad(dil!("çözümlenemedi", "could not be parsed")))?;
            if nu + 300 < now {
                return Err(bad(dil!("yanıtın süresi dolmuş", "the response has expired")));
            }
        }
        return match status.tag {
            0x80 => Ok(()),
            0xa1 => Err(ChainError::Revoked(leaf.subject_name())),
            _ => Err(bad(dil!("durum bilinmiyor", "unknown status"))),
        };
    }
    Err(bad(dil!("yanıtta bu sertifika yok", "the response does not cover this certificate")))
}

/// DER öğesi: etiket, uzunluk, içerik
fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut v = alloc::vec![tag];
    let n = content.len();
    if n < 0x80 {
        v.push(n as u8);
    } else if n < 0x100 {
        v.extend_from_slice(&[0x81, n as u8]);
    } else {
        v.extend_from_slice(&[0x82, (n >> 8) as u8, n as u8]);
    }
    v.extend_from_slice(content);
    v
}

/// OCSP isteği (RFC 6960): tek sertifika için, SHA-1 CertID ile
/// (yanıtlayıcıların çoğu yalnızca SHA-1 CertID kabul eder).
pub fn ocsp_request(leaf: &Certificate, issuer: &Certificate) -> Vec<u8> {
    use crate::crypto::sha1::Sha1;
    use crate::crypto::sha2::Hash;
    let alg = tlv(der::SEQUENCE, &[tlv(der::OID, OID_SHA1), alloc::vec![0x05, 0x00]].concat());
    let cert_id = tlv(
        der::SEQUENCE,
        &[
            alg,
            tlv(der::OCTET_STRING, &Sha1::digest(issuer.subject)),
            tlv(der::OCTET_STRING, &Sha1::digest(issuer.spki_key)),
            tlv(der::INTEGER, leaf.serial),
        ]
        .concat(),
    );
    let request = tlv(der::SEQUENCE, &cert_id);
    let list = tlv(der::SEQUENCE, &request);
    let tbs = tlv(der::SEQUENCE, &list);
    tlv(der::SEQUENCE, &tbs)
}

/// İstemci sertifikası için gizli anahtar
pub enum PrivateKey {
    Ec { curve: Curve, d: Vec<u8> },
    Rsa { n: Vec<u8>, d: Vec<u8> },
}


fn curve_of(oid: &[u8]) -> Option<Curve> {
    match oid {
        OID_P256 => Some(Curve::P256),
        OID_P384 => Some(Curve::P384),
        _ => None,
    }
}

/// SEC1 ECPrivateKey: SEQUENCE { 1, OCTET STRING d, [0] eğri OID'si, [1] açık anahtar }
fn parse_sec1(der_: &[u8], curve: Option<Curve>) -> Option<PrivateKey> {
    let mut r = Reader::new(der_).expect(der::SEQUENCE)?.reader();
    r.expect(der::INTEGER)?;
    let d = r.expect(der::OCTET_STRING)?.value.to_vec();
    let curve = match r.optional(0xa0) {
        Some(p) => curve_of(p.reader().expect(der::OID)?.value)?,
        None => curve?,
    };
    Some(PrivateKey::Ec { curve, d })
}

/// PKCS#1 RSAPrivateKey: SEQUENCE { 0, n, e, d, ... }
fn parse_pkcs1(der_: &[u8]) -> Option<PrivateKey> {
    let mut r = Reader::new(der_).expect(der::SEQUENCE)?.reader();
    r.expect(der::INTEGER)?;
    let n = r.expect(der::INTEGER)?.unsigned()?.to_vec();
    r.expect(der::INTEGER)?;
    let d = r.expect(der::INTEGER)?.unsigned()?.to_vec();
    Some(PrivateKey::Rsa { n, d })
}

/// PEM gizli anahtarı: "EC PRIVATE KEY" (SEC1), "RSA PRIVATE KEY" (PKCS#1)
/// ya da şifresiz "PRIVATE KEY" (PKCS#8).
pub fn parse_private_key(text: &str) -> Option<PrivateKey> {
    if let Some(d) = pem_blocks(text, "EC PRIVATE KEY").first() {
        return parse_sec1(d, None);
    }
    if let Some(d) = pem_blocks(text, "RSA PRIVATE KEY").first() {
        return parse_pkcs1(d);
    }
    let d = pem_blocks(text, "PRIVATE KEY").into_iter().next()?;
    let mut r = Reader::new(&d).expect(der::SEQUENCE)?.reader();
    r.expect(der::INTEGER)?;
    let mut alg = r.expect(der::SEQUENCE)?.reader();
    let oid = alg.expect(der::OID)?.value;
    let inner = r.expect(der::OCTET_STRING)?.value;
    match oid {
        OID_RSA => parse_pkcs1(inner),
        OID_EC => parse_sec1(inner, curve_of(alg.expect(der::OID)?.value)),
        _ => None,
    }
}
