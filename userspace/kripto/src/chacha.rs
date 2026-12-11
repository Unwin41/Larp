//! ChaCha20, Poly1305 ve ChaCha20-Poly1305 AEAD (RFC 8439).

use alloc::vec::Vec;

#[inline(always)]
fn qr(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

/// Tek ChaCha20 bloğu
pub fn block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut st = [0u32; 16];
    st[0] = 0x61707865;
    st[1] = 0x3320646e;
    st[2] = 0x79622d32;
    st[3] = 0x6b206574;
    for i in 0..8 {
        st[4 + i] = u32::from_le_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
    }
    st[12] = counter;
    for i in 0..3 {
        st[13 + i] = u32::from_le_bytes([nonce[4 * i], nonce[4 * i + 1], nonce[4 * i + 2], nonce[4 * i + 3]]);
    }
    let mut w = st;
    for _ in 0..10 {
        qr(&mut w, 0, 4, 8, 12);
        qr(&mut w, 1, 5, 9, 13);
        qr(&mut w, 2, 6, 10, 14);
        qr(&mut w, 3, 7, 11, 15);
        qr(&mut w, 0, 5, 10, 15);
        qr(&mut w, 1, 6, 11, 12);
        qr(&mut w, 2, 7, 8, 13);
        qr(&mut w, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        out[4 * i..4 * i + 4].copy_from_slice(&w[i].wrapping_add(st[i]).to_le_bytes());
    }
    out
}

/// Veriyi yerinde şifreler/çözer
pub fn xor(key: &[u8; 32], mut counter: u32, nonce: &[u8; 12], data: &mut [u8]) {
    for chunk in data.chunks_mut(64) {
        let ks = block(key, counter, nonce);
        for (b, k) in chunk.iter_mut().zip(ks.iter()) {
            *b ^= k;
        }
        counter = counter.wrapping_add(1);
    }
}

/// Poly1305 tek seferlik MAC (26 bitlik 5 parça)
pub struct Poly1305 {
    r: [u32; 5],
    h: [u32; 5],
    pad: [u32; 4],
    buf: [u8; 16],
    buf_len: usize,
}

impl Poly1305 {
    pub fn new(key: &[u8; 32]) -> Self {
        let le = |i: usize| u32::from_le_bytes([key[i], key[i + 1], key[i + 2], key[i + 3]]);
        let r = [
            le(0) & 0x3ffffff,
            (le(3) >> 2) & 0x3ffff03,
            (le(6) >> 4) & 0x3ffc0ff,
            (le(9) >> 6) & 0x3f03fff,
            (le(12) >> 8) & 0x00fffff,
        ];
        Poly1305 { r, h: [0; 5], pad: [le(16), le(20), le(24), le(28)], buf: [0; 16], buf_len: 0 }
    }

    fn blocks(&mut self, m: &[u8], hibit: u32) {
        let [r0, r1, r2, r3, r4] = self.r.map(|x| x as u64);
        let (s1, s2, s3, s4) = (r1 * 5, r2 * 5, r3 * 5, r4 * 5);
        let mut h = self.h.map(|x| x as u64);
        for c in m.chunks_exact(16) {
            let le = |i: usize| u32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]) as u64;
            h[0] += le(0) & 0x3ffffff;
            h[1] += (le(3) >> 2) & 0x3ffffff;
            h[2] += (le(6) >> 4) & 0x3ffffff;
            h[3] += (le(9) >> 6) & 0x3ffffff;
            h[4] += (le(12) >> 8) | ((hibit as u64) << 24);
            let d0 = h[0] * r0 + h[1] * s4 + h[2] * s3 + h[3] * s2 + h[4] * s1;
            let mut d1 = h[0] * r1 + h[1] * r0 + h[2] * s4 + h[3] * s3 + h[4] * s2;
            let mut d2 = h[0] * r2 + h[1] * r1 + h[2] * r0 + h[3] * s4 + h[4] * s3;
            let mut d3 = h[0] * r3 + h[1] * r2 + h[2] * r1 + h[3] * r0 + h[4] * s4;
            let mut d4 = h[0] * r4 + h[1] * r3 + h[2] * r2 + h[3] * r1 + h[4] * r0;
            let mut c = d0 >> 26;
            h[0] = d0 & 0x3ffffff;
            d1 += c;
            c = d1 >> 26;
            h[1] = d1 & 0x3ffffff;
            d2 += c;
            c = d2 >> 26;
            h[2] = d2 & 0x3ffffff;
            d3 += c;
            c = d3 >> 26;
            h[3] = d3 & 0x3ffffff;
            d4 += c;
            c = d4 >> 26;
            h[4] = d4 & 0x3ffffff;
            h[0] += c * 5;
            c = h[0] >> 26;
            h[0] &= 0x3ffffff;
            h[1] += c;
        }
        self.h = h.map(|x| x as u32);
    }

    pub fn update(&mut self, mut data: &[u8]) {
        if self.buf_len > 0 {
            let n = (16 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + n].copy_from_slice(&data[..n]);
            self.buf_len += n;
            data = &data[n..];
            if self.buf_len == 16 {
                let b = self.buf;
                self.blocks(&b, 1);
                self.buf_len = 0;
            }
        }
        let full = data.len() / 16 * 16;
        if full > 0 {
            self.blocks(&data[..full], 1);
        }
        let rest = &data[full..];
        self.buf[..rest.len()].copy_from_slice(rest);
        self.buf_len += rest.len();
    }

    pub fn finish(mut self) -> [u8; 16] {
        if self.buf_len > 0 {
            let mut b = [0u8; 16];
            b[..self.buf_len].copy_from_slice(&self.buf[..self.buf_len]);
            b[self.buf_len] = 1;
            self.blocks(&b, 0);
        }
        let mut h = self.h;
        // Tam indirgeme
        let mut c = h[1] >> 26;
        h[1] &= 0x3ffffff;
        for i in 2..5 {
            h[i] += c;
            c = h[i] >> 26;
            h[i] &= 0x3ffffff;
        }
        h[0] += c * 5;
        c = h[0] >> 26;
        h[0] &= 0x3ffffff;
        h[1] += c;
        // g = h - p
        let mut g = [0u32; 5];
        g[0] = h[0].wrapping_add(5);
        c = g[0] >> 26;
        g[0] &= 0x3ffffff;
        for i in 1..5 {
            g[i] = h[i].wrapping_add(c);
            c = g[i] >> 26;
            g[i] &= 0x3ffffff;
        }
        g[4] = g[4].wrapping_sub(1 << 26);
        let mask = (g[4] >> 31).wrapping_sub(1); // g >= 0 ise tümü 1
        for i in 0..5 {
            h[i] = (h[i] & !mask) | (g[i] & mask);
        }
        let h0 = h[0] | (h[1] << 26);
        let h1 = (h[1] >> 6) | (h[2] << 20);
        let h2 = (h[2] >> 12) | (h[3] << 14);
        let h3 = (h[3] >> 18) | (h[4] << 8);
        let mut f: u64 = h0 as u64 + self.pad[0] as u64;
        let o0 = f as u32;
        f = h1 as u64 + self.pad[1] as u64 + (f >> 32);
        let o1 = f as u32;
        f = h2 as u64 + self.pad[2] as u64 + (f >> 32);
        let o2 = f as u32;
        f = h3 as u64 + self.pad[3] as u64 + (f >> 32);
        let o3 = f as u32;
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&o0.to_le_bytes());
        out[4..8].copy_from_slice(&o1.to_le_bytes());
        out[8..12].copy_from_slice(&o2.to_le_bytes());
        out[12..16].copy_from_slice(&o3.to_le_bytes());
        out
    }
}

fn aead_tag(otk: &[u8; 32], aad: &[u8], ct: &[u8]) -> [u8; 16] {
    let mut p = Poly1305::new(otk);
    let zeros = [0u8; 16];
    p.update(aad);
    p.update(&zeros[..(16 - aad.len() % 16) % 16]);
    p.update(ct);
    p.update(&zeros[..(16 - ct.len() % 16) % 16]);
    p.update(&(aad.len() as u64).to_le_bytes());
    p.update(&(ct.len() as u64).to_le_bytes());
    p.finish()
}

/// ChaCha20-Poly1305: şifreli metin + 16 baytlık etiket döner
pub fn seal(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let b0 = block(key, 0, nonce);
    let otk: [u8; 32] = b0[..32].try_into().unwrap();
    let mut out = plain.to_vec();
    xor(key, 1, nonce, &mut out);
    let tag = aead_tag(&otk, aad, &out);
    out.extend_from_slice(&tag);
    out
}

/// Etiketi doğrular ve çözer
pub fn open(key: &[u8; 32], nonce: &[u8; 12], aad: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 16 {
        return None;
    }
    let (ct, tag) = data.split_at(data.len() - 16);
    let b0 = block(key, 0, nonce);
    let otk: [u8; 32] = b0[..32].try_into().unwrap();
    if !crate::util::ct_eq(&aead_tag(&otk, aad, ct), tag) {
        return None;
    }
    let mut out = ct.to_vec();
    xor(key, 1, nonce, &mut out);
    Some(out)
}
