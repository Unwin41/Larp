//! HKDF (RFC 5869) ve TLS 1.3 etiketli türetme (RFC 8446 §7.1).

use alloc::vec::Vec;

use super::hmac::{Hmac, hmac};
use super::sha2::Hash;

/// HKDF-Extract: tuz ve girdi anahtar malzemesinden sözde rastgele anahtar
pub fn extract<H: Hash>(salt: &[u8], ikm: &[u8]) -> Vec<u8> {
    let zero = alloc::vec![0u8; H::OUT];
    hmac::<H>(if salt.is_empty() { &zero } else { salt }, ikm)
}

/// HKDF-Expand: `len` bayt çıktı
pub fn expand<H: Hash>(prk: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut t: Vec<u8> = Vec::new();
    let mut i = 1u8;
    while out.len() < len {
        let mut m = Hmac::<H>::new(prk);
        m.update(&t);
        m.update(info);
        m.update(&[i]);
        t = m.finish();
        out.extend_from_slice(&t);
        i = i.wrapping_add(1);
    }
    out.truncate(len);
    out
}

/// TLS 1.3 HKDF-Expand-Label: `"tls13 " + label` ve bağlam özetiyle
pub fn expand_label<H: Hash>(secret: &[u8], label: &str, context: &[u8], len: usize) -> Vec<u8> {
    let full = 6 + label.len();
    let mut info = Vec::with_capacity(4 + full + context.len());
    info.extend_from_slice(&(len as u16).to_be_bytes());
    info.push(full as u8);
    info.extend_from_slice(b"tls13 ");
    info.extend_from_slice(label.as_bytes());
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    expand::<H>(secret, &info, len)
}

/// Derive-Secret(secret, label, messages) = Expand-Label(secret, label, Hash(messages), Hash.length)
pub fn derive_secret<H: Hash>(secret: &[u8], label: &str, transcript_hash: &[u8]) -> Vec<u8> {
    expand_label::<H>(secret, label, transcript_hash, H::OUT)
}
