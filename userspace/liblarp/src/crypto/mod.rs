//! Kriptografi.
//!
//! Alt modüller yalnızca `core`/`alloc` kullanır; ana makinedeki birim
//! testleri (`tools/hosttest`) onları dosya yoluyla olduğu gibi derler.
//!
//! - `sha2`: SHA-256, SHA-384, SHA-512 ve ortak `Hash` arayüzü
//! - `hmac`, `hkdf`: HMAC ve HKDF (RFC 2104, 5869; TLS 1.3 etiketleri)
//! - `chacha20poly1305`: ChaCha20-Poly1305 AEAD (RFC 8439)
//! - `aes_gcm`: AES-128-GCM (FIPS 197, SP 800-38D)
//! - `x25519`: Curve25519 Diffie-Hellman (RFC 7748)
//! - `bignum`, `rsa`, `ecdsa`: imza doğrulama (PKCS#1 v1.5, PSS; P-256, P-384)

use alloc::string::String;

pub mod aes_gcm;
pub mod bignum;
pub mod chacha20poly1305;
pub mod ecdsa;
pub mod hkdf;
pub mod hmac;
pub mod rsa;
pub mod sha1;
pub mod sha2;
pub mod x25519;

pub use sha2::{Hash, Sha256, Sha384, Sha512, sha256};

pub fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}

pub fn unhex(s: &str) -> Option<alloc::vec::Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Zamanlaması içerikten bağımsız karşılaştırma (parola özetleri için)
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for (x, y) in a.iter().zip(b) {
        d |= x ^ y;
    }
    core::hint::black_box(d) == 0
}

/// /dev/random'dan rastgele baytlar
pub fn random_bytes(out: &mut [u8]) -> bool {
    match crate::fs::File::open("/dev/random") {
        Ok(f) => {
            let mut done = 0;
            while done < out.len() {
                match f.read(&mut out[done..]) {
                    // Üreteç henüz hazır değilken beklemeyi sinyal kesebilir.
                    Err(e) if e.0 == larp_abi::errno::EINTR => {}
                    Ok(0) | Err(_) => return false,
                    Ok(n) => done += n,
                }
            }
            true
        }
        Err(_) => false,
    }
}
