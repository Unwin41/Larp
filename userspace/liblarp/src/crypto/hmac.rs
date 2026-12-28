//! HMAC (RFC 2104), herhangi bir `Hash` ile.

use alloc::vec::Vec;

use super::sha2::Hash;

/// Artımlı HMAC
#[derive(Clone)]
pub struct Hmac<H: Hash> {
    inner: H,
    outer: H,
}

impl<H: Hash> Hmac<H> {
    pub fn new(key: &[u8]) -> Self {
        let mut k = if key.len() > H::BLOCK { H::digest(key) } else { key.to_vec() };
        k.resize(H::BLOCK, 0);
        let mut inner = H::new();
        let mut outer = H::new();
        let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
        let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
        inner.update(&ipad);
        outer.update(&opad);
        Hmac { inner, outer }
    }

    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    pub fn finish(self) -> Vec<u8> {
        let mut outer = self.outer;
        outer.update(&self.inner.finish());
        outer.finish()
    }
}

/// Tek seferlik HMAC
pub fn hmac<H: Hash>(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = Hmac::<H>::new(key);
    m.update(data);
    m.finish()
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
