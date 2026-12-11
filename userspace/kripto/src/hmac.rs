//! HMAC (RFC 2104) ve HKDF (RFC 5869).

use alloc::vec;
use alloc::vec::Vec;

use crate::sha2::{Digest, HashAlg, Sha256, Sha384, Sha512};

/// Artımlı HMAC
#[derive(Clone)]
pub struct Hmac<D: Digest> {
    inner: D,
    outer: D,
}

impl<D: Digest> Hmac<D> {
    pub fn new(key: &[u8]) -> Self {
        let mut k = if key.len() > D::BLOCK { D::digest(key) } else { key.to_vec() };
        k.resize(D::BLOCK, 0);
        let mut inner = D::new();
        let mut outer = D::new();
        let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
        let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
        inner.update(&ipad);
        outer.update(&opad);
        crate::util::wipe(&mut k);
        Hmac { inner, outer }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    pub fn finish(self) -> Vec<u8> {
        let ih = self.inner.finish();
        let mut o = self.outer;
        o.update(&ih);
        o.finish()
    }

    pub fn mac(key: &[u8], data: &[u8]) -> Vec<u8> {
        let mut h = Self::new(key);
        h.update(data);
        h.finish()
    }
}

/// Çalışma zamanında seçilen özetle HMAC
pub fn hmac(alg: HashAlg, key: &[u8], data: &[u8]) -> Vec<u8> {
    match alg {
        HashAlg::Sha256 => Hmac::<Sha256>::mac(key, data),
        HashAlg::Sha384 => Hmac::<Sha384>::mac(key, data),
        HashAlg::Sha512 => Hmac::<Sha512>::mac(key, data),
    }
}

/// HKDF-Extract
pub fn hkdf_extract(alg: HashAlg, salt: &[u8], ikm: &[u8]) -> Vec<u8> {
    let zero = vec![0u8; alg.len()];
    hmac(alg, if salt.is_empty() { &zero } else { salt }, ikm)
}

/// HKDF-Expand
pub fn hkdf_expand(alg: HashAlg, prk: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut t: Vec<u8> = Vec::new();
    let mut i = 1u8;
    while out.len() < len {
        let mut m = t.clone();
        m.extend_from_slice(info);
        m.push(i);
        t = hmac(alg, prk, &m);
        let n = (len - out.len()).min(t.len());
        out.extend_from_slice(&t[..n]);
        i = i.wrapping_add(1);
    }
    out
}

/// TLS 1.3 HKDF-Expand-Label (RFC 8446 §7.1)
pub fn expand_label(alg: HashAlg, secret: &[u8], label: &str, context: &[u8], len: usize) -> Vec<u8> {
    let full = [b"tls13 ".as_slice(), label.as_bytes()].concat();
    let mut info = Vec::with_capacity(4 + full.len() + context.len());
    info.extend_from_slice(&(len as u16).to_be_bytes());
    info.push(full.len() as u8);
    info.extend_from_slice(&full);
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    hkdf_expand(alg, secret, &info, len)
}
