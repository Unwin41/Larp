//! X.509 sertifikaları (RFC 5280): ayrıştırma, imza ve zincir doğrulama,
//! ana makine adı denetimi.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::der::{self, Der};
use crate::ec::Curve;
use crate::rsa;
use crate::sha2::HashAlg;

const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_RSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const OID_RSA_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0c];
const OID_RSA_SHA512: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0d];
const OID_RSA_PSS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0a];
const OID_EC_PUBKEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_P384: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const OID_ECDSA_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03];
const OID_ECDSA_SHA512: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x04];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_SHA384: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02];
const OID_SHA512: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03];
const OID_CN: &[u8] = &[0x55, 0x04, 0x03];
const OID_O: &[u8] = &[0x55, 0x04, 0x0a];
const OID_SAN: &[u8] = &[0x55, 0x1d, 0x11];
const OID_BASIC: &[u8] = &[0x55, 0x1d, 0x13];
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1d, 0x0f];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SigAlg {
    RsaPkcs1(HashAlg),
    RsaPss(HashAlg),
    Ecdsa(HashAlg),
}

#[derive(Clone, Debug)]
pub enum PubKey {
    Rsa(rsa::PublicKey),
    Ec(Curve, Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct Certificate {
    pub raw: Vec<u8>,
    pub tbs: Vec<u8>,
    pub sig_alg: Option<SigAlg>,
    pub signature: Vec<u8>,
    pub issuer: Vec<u8>,
    pub subject: Vec<u8>,
    pub subject_cn: String,
    pub subject_org: String,
    pub issuer_cn: String,
    pub not_before: i64,
    pub not_after: i64,
    pub key: Option<PubKey>,
    pub is_ca: bool,
    pub path_len: Option<u32>,
    pub key_usage: Option<u16>,
    pub dns_names: Vec<String>,
    pub ip_addrs: Vec<Vec<u8>>,
}

fn hash_from_oid(oid: &[u8]) -> Option<HashAlg> {
    match oid {
        OID_SHA256 => Some(HashAlg::Sha256),
        OID_SHA384 => Some(HashAlg::Sha384),
        OID_SHA512 => Some(HashAlg::Sha512),
        _ => None,
    }
}

/// AlgorithmIdentifier → imza algoritması
fn parse_sig_alg(mut a: Der) -> Option<SigAlg> {
    let oid = a.read_oid()?;
    Some(match oid {
        OID_RSA_SHA256 => SigAlg::RsaPkcs1(HashAlg::Sha256),
        OID_RSA_SHA384 => SigAlg::RsaPkcs1(HashAlg::Sha384),
        OID_RSA_SHA512 => SigAlg::RsaPkcs1(HashAlg::Sha512),
        OID_ECDSA_SHA256 => SigAlg::Ecdsa(HashAlg::Sha256),
        OID_ECDSA_SHA384 => SigAlg::Ecdsa(HashAlg::Sha384),
        OID_ECDSA_SHA512 => SigAlg::Ecdsa(HashAlg::Sha512),
        OID_RSA_PSS => {
            // RSASSA-PSS-params { [0] hashAlgorithm, ... } (varsayılan SHA-1 desteklenmez)
            let mut p = a.read(der::SEQUENCE)?;
            let mut h = p.read(der::ctx(0))?;
            let mut alg = h.read(der::SEQUENCE)?;
            SigAlg::RsaPss(hash_from_oid(alg.read_oid()?)?)
        }
        _ => return None,
    })
}

fn parse_spki(mut s: Der) -> Option<PubKey> {
    let mut alg = s.read(der::SEQUENCE)?;
    let oid = alg.read_oid()?;
    let key = s.read_bits()?;
    match oid {
        OID_RSA => {
            let mut k = Der::new(key).read(der::SEQUENCE)?;
            let n = k.read_uint()?.to_vec();
            let e = k.read_uint()?.to_vec();
            Some(PubKey::Rsa(rsa::PublicKey { n, e }))
        }
        OID_EC_PUBKEY => {
            let curve = match alg.read_oid()? {
                OID_P256 => Curve::P256,
                OID_P384 => Curve::P384,
                _ => return None,
            };
            Some(PubKey::Ec(curve, key.to_vec()))
        }
        _ => None,
    }
}

/// Name içinden verilen özniteliğin ilk değeri
fn name_attr(name: &[u8], want: &[u8]) -> String {
    let mut d = Der::new(name);
    let Some(mut seq) = d.read(der::SEQUENCE) else { return String::new() };
    while let Some(mut set) = seq.read(der::SET) {
        while let Some(mut atv) = set.read(der::SEQUENCE) {
            let Some(oid) = atv.read_oid() else { continue };
            if oid == want
                && let Some((_, v, _)) = atv.read_tlv()
            {
                return String::from_utf8_lossy(v).into_owned();
            }
        }
    }
    String::new()
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// UTCTime / GeneralizedTime → Unix zamanı
fn parse_time(tag: u8, v: &[u8]) -> Option<i64> {
    let s = core::str::from_utf8(v).ok()?;
    let s = s.strip_suffix('Z')?;
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, rest) = match tag {
        der::UTC_TIME => {
            let yy = num(0, 2)?;
            (if yy < 50 { 2000 + yy } else { 1900 + yy }, 2)
        }
        der::GENERALIZED_TIME => (num(0, 4)?, 4),
        _ => return None,
    };
    let mo = num(rest, rest + 2)?;
    let d = num(rest + 2, rest + 4)?;
    let h = num(rest + 4, rest + 6)?;
    let mi = num(rest + 6, rest + 8)?;
    let se = num(rest + 8, rest + 10).unwrap_or(0);
    Some(days_from_civil(y, mo, d) * 86400 + h * 3600 + mi * 60 + se)
}

impl Certificate {
    pub fn from_der(raw: &[u8]) -> Option<Certificate> {
        let mut top = Der::new(raw);
        let mut cert = top.read(der::SEQUENCE)?;
        let tbs_raw = cert.read_raw(der::SEQUENCE)?;
        let sig_alg = parse_sig_alg(cert.read(der::SEQUENCE)?);
        let signature = cert.read_bits()?.to_vec();

        let mut tbs = Der::new(tbs_raw).read(der::SEQUENCE)?;
        if let Some(mut v) = tbs.optional(der::ctx(0)) {
            v.read_small_uint()?;
        }
        tbs.read_bytes(der::INTEGER)?; // seri numarası
        tbs.read(der::SEQUENCE)?; // imza algoritması (dıştakiyle aynı)
        let issuer = tbs.read_raw(der::SEQUENCE)?.to_vec();
        let mut validity = tbs.read(der::SEQUENCE)?;
        let (t1, v1, _) = validity.read_tlv()?;
        let (t2, v2, _) = validity.read_tlv()?;
        let not_before = parse_time(t1, v1)?;
        let not_after = parse_time(t2, v2)?;
        let subject = tbs.read_raw(der::SEQUENCE)?.to_vec();
        let key = parse_spki(tbs.read(der::SEQUENCE)?);

        let mut c = Certificate {
            raw: raw[..raw.len() - top.bytes().len()].to_vec(),
            tbs: tbs_raw.to_vec(),
            sig_alg,
            signature,
            subject_cn: name_attr(&subject, OID_CN),
            subject_org: name_attr(&subject, OID_O),
            issuer_cn: name_attr(&issuer, OID_CN),
            issuer,
            subject,
            not_before,
            not_after,
            key,
            is_ca: false,
            path_len: None,
            key_usage: None,
            dns_names: Vec::new(),
            ip_addrs: Vec::new(),
        };
        // issuerUniqueID [1], subjectUniqueID [2] atlanır
        while let Some(t) = tbs.peek_tag() {
            if t == der::ctx(3) {
                let mut wrap = tbs.read(der::ctx(3))?;
                let mut exts = wrap.read(der::SEQUENCE)?;
                while let Some(mut ext) = exts.read(der::SEQUENCE) {
                    let oid = ext.read_oid()?;
                    if ext.peek_tag() == Some(der::BOOLEAN) {
                        ext.read_bool()?;
                    }
                    let val = ext.read_bytes(der::OCTET_STRING)?;
                    c.parse_ext(oid, val);
                }
            } else {
                tbs.skip()?;
            }
        }
        Some(c)
    }

    fn parse_ext(&mut self, oid: &[u8], val: &[u8]) {
        let mut d = Der::new(val);
        match oid {
            OID_SAN => {
                if let Some(mut names) = d.read(der::SEQUENCE) {
                    while let Some((tag, v, _)) = names.read_tlv() {
                        match tag {
                            0x82 => self.dns_names.push(String::from_utf8_lossy(v).to_lowercase()),
                            0x87 => self.ip_addrs.push(v.to_vec()),
                            _ => {}
                        }
                    }
                }
            }
            OID_BASIC => {
                if let Some(mut bc) = d.read(der::SEQUENCE) {
                    if bc.peek_tag() == Some(der::BOOLEAN) {
                        self.is_ca = bc.read_bool().unwrap_or(false);
                    }
                    if bc.peek_tag() == Some(der::INTEGER) {
                        self.path_len = bc.read_small_uint().map(|v| v as u32);
                    }
                }
            }
            OID_KEY_USAGE => {
                if let Some(c) = d.read_bytes(der::BIT_STRING)
                    && c.len() >= 2
                {
                    // Bit 0 en anlamlı bit: digitalSignature; keyCertSign bit 5
                    let b1 = c[1] as u16;
                    let b2 = c.get(2).copied().unwrap_or(0) as u16;
                    self.key_usage = Some((b1 << 8) | b2);
                }
            }
            _ => {}
        }
    }

    pub fn from_pem_all(text: &str) -> Vec<Certificate> {
        crate::pem::decode_all(text, "CERTIFICATE").iter().filter_map(|d| Certificate::from_der(d)).collect()
    }

    /// keyCertSign izni (uzantı yoksa izinli sayılır)
    fn can_sign_certs(&self) -> bool {
        self.key_usage.is_none_or(|k| k & 0x0400 != 0)
    }

    /// Bu sertifikanın imzasını `issuer` anahtarıyla doğrular
    pub fn signed_by(&self, issuer: &PubKey) -> bool {
        verify_signature(issuer, self.sig_alg, &self.tbs, &self.signature)
    }

    /// Ana makine adı eşleşmesi (SAN; yoksa CN). `*.ornek.com` tek etiket kapsar.
    pub fn matches_host(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_lowercase();
        if let Some(ip) = parse_ipv4(&host) {
            return self.ip_addrs.iter().any(|a| a.as_slice() == ip);
        }
        let names: Vec<String> =
            if self.dns_names.is_empty() { alloc::vec![self.subject_cn.to_lowercase()] } else { self.dns_names.clone() };
        names.iter().any(|n| name_match(n, &host))
    }
}

fn parse_ipv4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut it = s.split('.');
    for o in out.iter_mut() {
        *o = it.next()?.parse().ok()?;
    }
    it.next().is_none().then_some(out)
}

fn name_match(pattern: &str, host: &str) -> bool {
    if let Some(rest) = pattern.strip_prefix("*.") {
        // Joker yalnız en soldaki etiket için ve en az iki etiketli alan adında
        match host.split_once('.') {
            Some((first, tail)) => !first.is_empty() && tail == rest && rest.contains('.'),
            None => false,
        }
    } else {
        pattern == host
    }
}

/// İmza doğrulama (sertifikalar ve TLS CertificateVerify için)
pub fn verify_signature(key: &PubKey, alg: Option<SigAlg>, msg: &[u8], sig: &[u8]) -> bool {
    match (alg, key) {
        (Some(SigAlg::RsaPkcs1(h)), PubKey::Rsa(k)) => k.verify_pkcs1(h, &h.digest(msg), sig),
        (Some(SigAlg::RsaPss(h)), PubKey::Rsa(k)) => k.verify_pss(h, &h.digest(msg), sig),
        (Some(SigAlg::Ecdsa(h)), PubKey::Ec(curve, point)) => curve.verify_der(point, &h.digest(msg), sig),
        _ => false,
    }
}

/// Güvenilen kök sertifikalar
#[derive(Default)]
pub struct RootStore {
    pub roots: Vec<Certificate>,
}

impl RootStore {
    pub fn from_pem(text: &str) -> RootStore {
        RootStore { roots: Certificate::from_pem_all(text) }
    }

    pub fn add(&mut self, c: Certificate) {
        self.roots.push(c);
    }
}

/// Zincir doğrulama: `chain[0]` sunucu sertifikası, ardından ara sertifikalar.
pub fn verify_chain(chain: &[Certificate], roots: &RootStore, host: &str, now: i64) -> Result<(), String> {
    let leaf = chain.first().ok_or("sertifika gönderilmedi")?;
    if !leaf.matches_host(host) {
        let names = if leaf.dns_names.is_empty() { leaf.subject_cn.clone() } else { leaf.dns_names.join(", ") };
        return Err(alloc::format!("sertifika bu ad için değil ({host}; sertifikadaki: {names})"));
    }
    let mut cur = leaf;
    let mut depth = 0u32;
    loop {
        if now < cur.not_before {
            return Err(alloc::format!("sertifika henüz geçerli değil: {}", cur.subject_cn));
        }
        if now > cur.not_after {
            return Err(alloc::format!("sertifikanın süresi dolmuş: {}", cur.subject_cn));
        }
        // Kök deposunda doğrudan bulunuyorsa ya da bir kök imzalamışsa tamam
        if roots.roots.iter().any(|r| r.raw == cur.raw) {
            return Ok(());
        }
        if let Some(_root) = roots.roots.iter().find(|r| {
            r.subject == cur.issuer && r.key.as_ref().is_some_and(|k| cur.signed_by(k)) && now <= r.not_after
        }) {
            return Ok(());
        }
        if depth >= 8 {
            return Err("sertifika zinciri çok uzun".to_string());
        }
        let next = chain[1..].iter().find(|c| {
            c.subject == cur.issuer
                && c.is_ca
                && c.can_sign_certs()
                && c.path_len.is_none_or(|p| p >= depth)
                && c.key.as_ref().is_some_and(|k| cur.signed_by(k))
        });
        match next {
            Some(n) => {
                cur = n;
                depth += 1;
            }
            None => {
                let issuer = if cur.issuer_cn.is_empty() { "?" } else { &cur.issuer_cn };
                return Err(if cur.sig_alg.is_none() {
                    alloc::format!("desteklenmeyen imza algoritması ({})", cur.subject_cn)
                } else {
                    alloc::format!("güvenilmeyen sertifika: \"{issuer}\" tanınan bir kök değil")
                });
            }
        }
    }
}
