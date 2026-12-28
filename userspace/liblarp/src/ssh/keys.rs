//! SSH anahtarları: açık ve gizli anahtar biçimleri, imzalar, parmak izi.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::wire::{Reader, Writer, base64, trim, unbase64};
use crate::crypto::aes_gcm::Aes;
use crate::crypto::ecdsa::{self, Curve};
use crate::crypto::rsa::{self, HashAlg};
use crate::crypto::{bcrypt, ed25519, sha2::Hash, sha2::Sha256};

/// Kabul edilen imza türleri, tercih sırasıyla
pub const SIGNATURES: [&str; 5] = ["ssh-ed25519", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "rsa-sha2-512", "rsa-sha2-256"];

fn curve(name: &[u8]) -> Option<Curve> {
    match name {
        b"nistp256" | b"ecdsa-sha2-nistp256" => Some(Curve::P256),
        b"nistp384" | b"ecdsa-sha2-nistp384" => Some(Curve::P384),
        _ => None,
    }
}

fn curve_name(c: Curve) -> &'static str {
    if c == Curve::P256 { "nistp256" } else { "nistp384" }
}

fn curve_hash(c: Curve) -> HashAlg {
    if c == Curve::P256 { HashAlg::Sha256 } else { HashAlg::Sha384 }
}

/// Açık anahtarın türü ("ssh-ed25519"…)
pub fn kind(blob: &[u8]) -> String {
    Reader(blob).text().unwrap_or_default()
}

/// `SHA256:…` parmak izi
pub fn fingerprint(blob: &[u8]) -> String {
    let mut s = "SHA256:".to_string();
    s.push_str(base64(&Sha256::digest(blob)).trim_end_matches('='));
    s
}

/// Anahtarın bit uzunluğu
pub fn bits(blob: &[u8]) -> usize {
    let mut r = Reader(blob);
    match r.bytes() {
        Some(b"ssh-ed25519") => 256,
        Some(b"ssh-rsa") => {
            r.mpint();
            r.mpint().map_or(0, |n| n.len() * 8 - n.first().map_or(0, |b| b.leading_zeros() as usize))
        }
        Some(n) => curve(n).map_or(0, |c| c.size() * 8),
        None => 0,
    }
}

/// `blob` açık anahtarıyla imzayı doğrular; imza türü `alg` olmalı.
pub fn verify(blob: &[u8], alg: &str, sig: &[u8], data: &[u8]) -> bool {
    (|| {
        let (mut k, mut s) = (Reader(blob), Reader(sig));
        let (kind, name, body) = (k.bytes()?, s.bytes()?, s.bytes()?);
        if name != alg.as_bytes() {
            return None;
        }
        Some(match name {
            b"ssh-ed25519" if kind == name => ed25519::verify(k.bytes()?.try_into().ok()?, data, body.try_into().ok()?),
            b"rsa-sha2-256" | b"rsa-sha2-512" if kind == b"ssh-rsa" => {
                let (e, n) = (k.mpint()?, k.mpint()?);
                let hash = if name == b"rsa-sha2-256" { HashAlg::Sha256 } else { HashAlg::Sha512 };
                let key = rsa::PublicKey { n, e };
                // Kimi sunucular imzanın baştaki sıfırlarını atar
                let mut full = alloc::vec![0; n.len().checked_sub(body.len())?];
                full.extend_from_slice(body);
                key.bits() >= 1024 && key.verify_pkcs1(hash, data, &full)
            }
            _ if kind == name => {
                let c = curve(name)?;
                let (_, q) = (k.bytes()?, k.bytes()?);
                let mut b = Reader(body);
                ecdsa::verify(c, q, &curve_hash(c).digest(data), b.mpint()?, b.mpint()?)
            }
            _ => false,
        })
    })()
    .unwrap_or(false)
}

#[derive(Clone)]
enum Secret {
    Ed25519([u8; 32]),
    Ecdsa(Curve, Vec<u8>),
    Rsa { n: Vec<u8>, d: Vec<u8> },
}

/// Gizli anahtar
#[derive(Clone)]
pub struct Private {
    secret: Secret,
    pub blob: Vec<u8>,
    pub comment: String,
}

#[derive(Debug, PartialEq)]
pub enum KeyError {
    /// Dosya bir gizli anahtar değil ya da bozuk
    Format,
    /// Parolalı; parola gerekli
    Locked,
    WrongPassphrase,
    /// Desteklenmeyen anahtar türü ya da şifre
    Unsupported,
}

const MAGIC: &[u8] = b"openssh-key-v1\0";
const BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
const END: &str = "-----END OPENSSH PRIVATE KEY-----";

fn ctr(key: &[u8], iv: &[u8], data: &mut [u8]) {
    let aes = Aes::new(key);
    let mut n = u128::from_be_bytes(iv.try_into().unwrap());
    for c in data.chunks_mut(16) {
        let mut b = n.to_be_bytes();
        aes.encrypt_block(&mut b);
        c.iter_mut().zip(b).for_each(|(a, b)| *a ^= b);
        n = n.wrapping_add(1);
    }
}

impl Private {
    pub fn ed25519(seed: [u8; 32], comment: &str) -> Private {
        let mut blob = Vec::new();
        blob.put_bytes(b"ssh-ed25519");
        blob.put_bytes(&ed25519::public_key(&seed));
        Private { secret: Secret::Ed25519(seed), blob, comment: comment.to_string() }
    }

    /// OpenSSH biçimindeki dosyayı okur.
    pub fn parse(text: &str, pass: Option<&str>) -> Result<Private, KeyError> {
        let body = text.split_once(BEGIN).and_then(|t| t.1.split_once(END)).map(|t| t.0);
        let Some(body) = body else {
            return Err(if text.contains("PRIVATE KEY-----") { KeyError::Unsupported } else { KeyError::Format });
        };
        let raw = unbase64(body).ok_or(KeyError::Format)?;
        let mut r = Reader(raw.strip_prefix(MAGIC).ok_or(KeyError::Format)?);
        let mut next = || r.bytes().ok_or(KeyError::Format);
        let (cipher, kdf, options) = (next()?, next()?, next()?);
        if r.u32() != Some(1) {
            return Err(KeyError::Unsupported);
        }
        let (_, sealed) = (r.bytes(), r.bytes().ok_or(KeyError::Format)?);
        let mut inner = sealed.to_vec();
        let locked = cipher != b"none";
        if locked {
            let len = match cipher {
                b"aes256-ctr" => 32,
                b"aes128-ctr" => 16,
                _ => return Err(KeyError::Unsupported),
            };
            if kdf != b"bcrypt" {
                return Err(KeyError::Unsupported);
            }
            let pass = pass.ok_or(KeyError::Locked)?;
            let mut o = Reader(options);
            let (Some(salt), Some(rounds)) = (o.bytes(), o.u32()) else { return Err(KeyError::Format) };
            if rounds == 0 || rounds > 1000 || pass.is_empty() {
                return Err(KeyError::WrongPassphrase);
            }
            let k = bcrypt::pbkdf(pass.as_bytes(), salt, rounds, len + 16);
            ctr(&k[..len], &k[len..], &mut inner);
        }
        let mut r = Reader(&inner);
        let (a, b) = (r.u32(), r.u32());
        if a.is_none() || a != b {
            return Err(if locked { KeyError::WrongPassphrase } else { KeyError::Format });
        }
        Self::fields(&mut r)
    }

    /// Dosyadaki açık anahtar: parolalı olsa da okunabilir.
    pub fn public_of(text: &str) -> Option<Vec<u8>> {
        let raw = unbase64(text.split_once(BEGIN)?.1.split_once(END)?.0)?;
        let mut r = Reader(raw.strip_prefix(MAGIC)?);
        for _ in 0..3 {
            r.bytes()?;
        }
        (r.u32()? == 1).then_some(())?;
        r.bytes().map(|b| b.to_vec())
    }

    fn fields(r: &mut Reader) -> Result<Private, KeyError> {
        let kind = r.bytes().ok_or(KeyError::Format)?;
        let mut blob = Vec::new();
        blob.put_bytes(kind);
        let secret = (|| {
            Some(match kind {
                b"ssh-ed25519" => {
                    let (public, both) = (r.bytes()?, r.bytes()?);
                    let seed: [u8; 32] = both.get(..32)?.try_into().ok()?;
                    if ed25519::public_key(&seed) != public {
                        return None;
                    }
                    blob.put_bytes(public);
                    Some(Secret::Ed25519(seed))
                }
                b"ssh-rsa" => {
                    let (n, e, d) = (r.mpint()?, r.mpint()?, r.mpint()?);
                    let _ = (r.mpint()?, r.mpint()?, r.mpint()?);
                    blob.put_mpint(e);
                    blob.put_mpint(n);
                    Some(Secret::Rsa { n: n.to_vec(), d: d.to_vec() })
                }
                _ => match curve(kind) {
                    Some(c) => {
                        let (name, q, d) = (r.bytes()?, r.bytes()?, r.mpint()?);
                        blob.put_bytes(name);
                        blob.put_bytes(q);
                        Some(Secret::Ecdsa(c, d.to_vec()))
                    }
                    None => None,
                },
            })
        })();
        let secret = secret.ok_or(KeyError::Format)?.ok_or(KeyError::Unsupported)?;
        let comment = r.text().unwrap_or_default();
        Ok(Private { secret, blob, comment })
    }

    /// Dosya metni. `salt`: parola verildiyse tuz; `check`: rastgele denetim sayısı
    pub fn write(&self, pass: Option<(&str, [u8; 16])>, check: u32) -> Option<String> {
        let Secret::Ed25519(seed) = &self.secret else { return None };
        let public = &self.blob[self.blob.len() - 32..];
        let mut inner = Vec::new();
        inner.put_u32(check);
        inner.put_u32(check);
        inner.put_bytes(b"ssh-ed25519");
        inner.put_bytes(public);
        inner.put_bytes(&[seed, public].concat());
        inner.put_bytes(self.comment.as_bytes());
        let block = if pass.is_some() { 16 } else { 8 };
        for i in 1..=(block - inner.len() % block) % block {
            inner.push(i as u8);
        }
        const ROUNDS: u32 = 24;
        let mut options = Vec::new();
        if let Some((pass, salt)) = pass {
            options.put_bytes(&salt);
            options.put_u32(ROUNDS);
            let k = bcrypt::pbkdf(pass.as_bytes(), &salt, ROUNDS, 48);
            ctr(&k[..32], &k[32..], &mut inner);
        }
        let (cipher, kdf) = if pass.is_some() { ("aes256-ctr", "bcrypt") } else { ("none", "none") };
        let mut out = MAGIC.to_vec();
        out.put_bytes(cipher.as_bytes());
        out.put_bytes(kdf.as_bytes());
        out.put_bytes(&options);
        out.put_u32(1);
        out.put_bytes(&self.blob);
        out.put_bytes(&inner);
        let mut s = String::from(BEGIN);
        for l in base64(&out).as_bytes().chunks(70) {
            s.push('\n');
            s.push_str(core::str::from_utf8(l).unwrap());
        }
        s.push('\n');
        s.push_str(END);
        s.push('\n');
        Some(s)
    }

    /// `authorized_keys` satırı
    pub fn public_line(&self) -> String {
        let mut s = kind(&self.blob);
        for p in [&base64(&self.blob), self.comment.as_str()] {
            if !p.is_empty() {
                s.push(' ');
                s.push_str(p);
            }
        }
        s
    }

    /// Anahtarın atabildiği imza türleri
    pub fn algorithms(&self) -> &'static [&'static str] {
        match &self.secret {
            Secret::Ed25519(_) => &SIGNATURES[..1],
            Secret::Ecdsa(Curve::P256, _) => &SIGNATURES[1..2],
            Secret::Ecdsa(..) => &SIGNATURES[2..3],
            Secret::Rsa { .. } => &SIGNATURES[3..],
        }
    }

    /// Türü önünde olan imza
    pub fn sign(&self, alg: &str, data: &[u8]) -> Option<Vec<u8>> {
        let body = match &self.secret {
            Secret::Ed25519(seed) => ed25519::sign(seed, data).to_vec(),
            Secret::Ecdsa(c, d) => {
                let (r, s) = ecdsa::sign(*c, d, &curve_hash(*c).digest(data))?;
                let mut b = Vec::new();
                b.put_mpint(&r);
                b.put_mpint(&s);
                b
            }
            Secret::Rsa { n, d } => rsa::PrivateKey { n, d }.sign_pkcs1(if alg == "rsa-sha2-256" { HashAlg::Sha256 } else { HashAlg::Sha512 }, data)?,
        };
        let mut out = Vec::new();
        out.put_bytes(alg.as_bytes());
        out.put_bytes(&body);
        Some(out)
    }
}

/// `authorized_keys` ya da `.pub` satırındaki anahtar; başındaki seçenekler atlanır.
pub fn parse_public(line: &str) -> Option<(Vec<u8>, String)> {
    let mut rest = line.trim();
    if rest.starts_with('#') {
        return None;
    }
    loop {
        let (word, tail) = rest.split_once(char::is_whitespace)?;
        if word.starts_with("ssh-") || word.starts_with("ecdsa-") || word.starts_with("sk-") {
            let tail = tail.trim_start();
            let (body, comment) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
            let blob = unbase64(body)?;
            return (kind(&blob) == word).then(|| (blob, comment.trim().to_string()));
        }
        // Seçeneklerde tırnak içinde boşluk olabilir
        let mut quoted = false;
        let end = rest.char_indices().find(|(_, c)| {
            quoted ^= *c == '"';
            !quoted && c.is_whitespace()
        })?;
        rest = rest[end.0..].trim_start();
    }
}

/// ECDSA anahtarının eğrisi adıyla uyumlu mu (sunucu anahtarları için)
pub fn matches(blob: &[u8], alg: &str) -> bool {
    match kind(blob).as_str() {
        "ssh-rsa" => alg.starts_with("rsa-sha2-"),
        k if k.starts_with("ecdsa-") => {
            let mut r = Reader(blob);
            r.bytes();
            let named = r.bytes();
            k == alg && curve(k.as_bytes()).is_some_and(|c| named == Some(curve_name(c).as_bytes()))
        }
        k => k == alg,
    }
}

/// Bilinen anahtar biçimi mi
pub fn is_valid(blob: &[u8]) -> bool {
    let mut r = Reader(blob);
    match r.bytes() {
        Some(b"ssh-ed25519") => r.bytes().is_some_and(|k| k.len() == 32),
        Some(b"ssh-rsa") => r.mpint().is_some() && r.mpint().is_some_and(|n| trim(n).len() >= 128),
        Some(k) => curve(k).is_some_and(|c| r.bytes().is_some() && r.bytes().is_some_and(|q| q.len() == 2 * c.size() + 1)),
        None => false,
    }
}
