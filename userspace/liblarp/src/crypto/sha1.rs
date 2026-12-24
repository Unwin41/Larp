//! SHA-1 (FIPS 180-4). Yalnızca uyumluluk için (OCSP CertID özetleri);
//! imza doğrulamada kullanılmaz.

use alloc::vec::Vec;

use super::sha2::Hash;

#[derive(Clone)]
pub struct Sha1 {
    h: [u32; 5],
    buf: Vec<u8>,
    total: u64,
}

impl Sha1 {
    fn block(&mut self, b: &[u8]) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b_, mut c, mut d, mut e] = self.h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b_ & c) | (!b_ & d), 0x5a827999),
                20..=39 => (b_ ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b_ & c) | (b_ & d) | (c & d), 0x8f1bbcdc),
                _ => (b_ ^ c ^ d, 0xca62c1d6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b_.rotate_left(30);
            b_ = a;
            a = t;
        }
        for (x, y) in self.h.iter_mut().zip([a, b_, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
}

impl Hash for Sha1 {
    const OUT: usize = 20;
    const BLOCK: usize = 64;
    fn new() -> Self {
        Sha1 { h: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0], buf: Vec::new(), total: 0 }
    }
    fn update(&mut self, data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        self.buf.extend_from_slice(data);
        let full = self.buf.len() / 64 * 64;
        let blocks: Vec<u8> = self.buf.drain(..full).collect();
        for b in blocks.chunks(64) {
            self.block(b);
        }
    }
    fn finish(mut self) -> Vec<u8> {
        let bits = self.total.wrapping_mul(8);
        let mut pad = alloc::vec![0x80u8];
        while (self.buf.len() + pad.len()) % 64 != 56 {
            pad.push(0);
        }
        pad.extend_from_slice(&bits.to_be_bytes());
        let tail = core::mem::take(&mut self.buf);
        let mut all = tail;
        all.extend_from_slice(&pad);
        for b in all.chunks(64) {
            self.block(b);
        }
        self.h.iter().flat_map(|v| v.to_be_bytes()).collect()
    }
}
