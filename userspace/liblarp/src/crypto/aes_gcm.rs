//! AES-128 / AES-256 (FIPS 197, yalnızca şifreleme yönü) ve GCM kipi (SP 800-38D).
//!
//! GCM şifre çözmede de blok şifrenin yalnızca şifreleme yönünü kullanır.
//! Sabit zamanlı: S-kutusu tabloyla değil GF(2^8)'de ters alma + afin dönüşümle
//! hesaplanır, GHASH çarpımı da maskelerle yapılır; gizli veriye bağlı tablo
//! okuması ya da dallanma yoktur.

use alloc::vec::Vec;

/// GF(2^8) çarpımı (AES indirgeme polinomu x^8 + x^4 + x^3 + x + 1), dallanmasız
fn gmul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        p ^= a & 0u8.wrapping_sub(b & 1);
        let hi = a >> 7;
        a = (a << 1) ^ (0x1b & 0u8.wrapping_sub(hi));
        b >>= 1;
    }
    p
}

/// S-kutusu: x^254 (0 için 0) ve afin dönüşüm; sabit işlem dizisi
fn sbox(x: u8) -> u8 {
    let sq = |v: u8| gmul(v, v);
    let x2 = sq(x);
    let x3 = gmul(x2, x);
    let x6 = sq(x3);
    let x12 = sq(x6);
    let x15 = gmul(x12, x3);
    let x30 = sq(x15);
    let x60 = sq(x30);
    let x120 = sq(x60);
    let x126 = gmul(x120, x6);
    let x127 = gmul(x126, x);
    let inv = sq(x127);
    inv ^ inv.rotate_left(1) ^ inv.rotate_left(2) ^ inv.rotate_left(3) ^ inv.rotate_left(4) ^ 0x63
}

/// AES, genişletilmiş anahtarıyla (128 ya da 256 bit)
#[derive(Clone)]
pub struct Aes {
    rk: Vec<[u8; 16]>,
}

fn xtime(b: u8) -> u8 {
    (b << 1) ^ (0x1b & 0u8.wrapping_sub(b >> 7))
}

impl Aes {
    /// 16 ya da 32 baytlık anahtar
    pub fn new(key: &[u8]) -> Self {
        assert!(key.len() == 16 || key.len() == 32, "AES anahtarı 16 ya da 32 bayt olmalı");
        let nk = key.len() / 4;
        let rounds = nk + 6;
        let total = 4 * (rounds + 1);
        let mut w = alloc::vec![[0u8; 4]; total];
        for i in 0..nk {
            w[i].copy_from_slice(&key[i * 4..i * 4 + 4]);
        }
        let mut rcon = 1u8;
        for i in nk..total {
            let mut t = w[i - 1];
            if i % nk == 0 {
                t = [sbox(t[1]) ^ rcon, sbox(t[2]), sbox(t[3]), sbox(t[0])];
                rcon = xtime(rcon);
            } else if nk > 6 && i % nk == 4 {
                t = [sbox(t[0]), sbox(t[1]), sbox(t[2]), sbox(t[3])];
            }
            for j in 0..4 {
                w[i][j] = w[i - nk][j] ^ t[j];
            }
        }
        let rk = (0..=rounds)
            .map(|r| {
                let mut k = [0u8; 16];
                for c in 0..4 {
                    k[c * 4..c * 4 + 4].copy_from_slice(&w[r * 4 + c]);
                }
                k
            })
            .collect();
        Aes { rk }
    }

    /// Bir bloğu yerinde şifreler.
    pub fn encrypt_block(&self, b: &mut [u8; 16]) {
        let rounds = self.rk.len() - 1;
        for (x, k) in b.iter_mut().zip(self.rk[0].iter()) {
            *x ^= k;
        }
        for round in 1..=rounds {
            // SubBytes + ShiftRows (durum sütun öncelikli: b[c*4 + r])
            let mut s = [0u8; 16];
            for c in 0..4 {
                for r in 0..4 {
                    s[c * 4 + r] = sbox(b[((c + r) % 4) * 4 + r]);
                }
            }
            // MixColumns (son turda yok)
            if round != rounds {
                for c in 0..4 {
                    let col = [s[c * 4], s[c * 4 + 1], s[c * 4 + 2], s[c * 4 + 3]];
                    let all = col[0] ^ col[1] ^ col[2] ^ col[3];
                    for r in 0..4 {
                        s[c * 4 + r] = col[r] ^ all ^ xtime(col[r] ^ col[(r + 1) % 4]);
                    }
                }
            }
            for (i, x) in b.iter_mut().enumerate() {
                *x = s[i] ^ self.rk[round][i];
            }
        }
    }
}

/// GF(2^128) çarpımı (GCM bit sırası), dallanmasız ve tablosuz
fn gf_mul(x: u128, y: u128) -> u128 {
    const R: u128 = 0xe1 << 120;
    let mut z = 0u128;
    let mut v = y;
    for i in 0..128 {
        let bit = (x >> (127 - i)) & 1;
        z ^= v & 0u128.wrapping_sub(bit);
        let lsb = v & 1;
        v = (v >> 1) ^ (R & 0u128.wrapping_sub(lsb));
    }
    z
}

struct GHash {
    h: u128,
    acc: u128,
}

impl GHash {
    fn update(&mut self, data: &[u8]) {
        for chunk in data.chunks(16) {
            let mut b = [0u8; 16];
            b[..chunk.len()].copy_from_slice(chunk);
            self.acc = gf_mul(self.acc ^ u128::from_be_bytes(b), self.h);
        }
    }
}

/// AES-GCM (128 ya da 256 bitlik anahtar, 96 bitlik nonce, 128 bitlik etiket)
#[derive(Clone)]
pub struct AesGcm {
    aes: Aes,
    h: u128,
}

impl AesGcm {
    /// 16 ya da 32 baytlık anahtar
    pub fn new(key: &[u8]) -> Self {
        let aes = Aes::new(key);
        let mut h = [0u8; 16];
        aes.encrypt_block(&mut h);
        AesGcm { aes, h: u128::from_be_bytes(h) }
    }

    fn ctr(&self, nonce: &[u8; 12], data: &mut [u8]) {
        let mut counter = 2u32;
        for chunk in data.chunks_mut(16) {
            let mut b = [0u8; 16];
            b[..12].copy_from_slice(nonce);
            b[12..].copy_from_slice(&counter.to_be_bytes());
            self.aes.encrypt_block(&mut b);
            for (x, k) in chunk.iter_mut().zip(b.iter()) {
                *x ^= k;
            }
            counter = counter.wrapping_add(1);
        }
    }

    fn tag(&self, nonce: &[u8; 12], aad: &[u8], ct: &[u8]) -> [u8; 16] {
        let mut g = GHash { h: self.h, acc: 0 };
        g.update(aad);
        g.update(ct);
        let lens = ((aad.len() as u128 * 8) << 64) | (ct.len() as u128 * 8);
        g.acc = gf_mul(g.acc ^ lens, g.h);
        let mut j0 = [0u8; 16];
        j0[..12].copy_from_slice(nonce);
        j0[15] = 1;
        self.aes.encrypt_block(&mut j0);
        (g.acc ^ u128::from_be_bytes(j0)).to_be_bytes()
    }

    pub fn seal(&self, nonce: &[u8; 12], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let mut out = plaintext.to_vec();
        self.ctr(nonce, &mut out);
        let t = self.tag(nonce, aad, &out);
        out.extend_from_slice(&t);
        out
    }

    pub fn open(&self, nonce: &[u8; 12], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        if sealed.len() < 16 {
            return None;
        }
        let (ct, t) = sealed.split_at(sealed.len() - 16);
        let expect = self.tag(nonce, aad, ct);
        let mut d = 0u8;
        for (a, b) in expect.iter().zip(t) {
            d |= a ^ b;
        }
        if d != 0 {
            return None;
        }
        let mut out = ct.to_vec();
        self.ctr(nonce, &mut out);
        Some(out)
    }
}
