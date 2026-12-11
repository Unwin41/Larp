//! AES-128/256 (FIPS 197, yalnız şifreleme yönü) ve GCM kipi (SP 800-38D).

use alloc::vec::Vec;

const SBOX: [u8; 256] = {
    // GF(2^8) tersini ve afin dönüşümü derleme anında hesapla
    let mut s = [0u8; 256];
    let mut p: u8 = 1;
    let mut q: u8 = 1;
    loop {
        // p ← p·3
        p = p ^ (p << 1) ^ (if p & 0x80 != 0 { 0x1b } else { 0 });
        // q ← q/3
        q ^= q << 1;
        q ^= q << 2;
        q ^= q << 4;
        if q & 0x80 != 0 {
            q ^= 0x09;
        }
        let x = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4);
        s[p as usize] = x ^ 0x63;
        if p == 1 {
            break;
        }
    }
    s[0] = 0x63;
    s
};

const fn xt(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

/// T0 tablosu: S[x]·(2,1,1,3) sütunu
const T0: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let s = SBOX[i];
        let s2 = xt(s);
        let s3 = s2 ^ s;
        t[i] = ((s2 as u32) << 24) | ((s as u32) << 16) | ((s as u32) << 8) | s3 as u32;
        i += 1;
    }
    t
};

/// Genişletilmiş anahtarla AES şifreleyici
#[derive(Clone)]
pub struct Aes {
    rk: [u32; 60],
    rounds: usize,
}

impl Aes {
    /// 16 ya da 32 baytlık anahtar
    pub fn new(key: &[u8]) -> Aes {
        let nk = key.len() / 4;
        assert!(nk == 4 || nk == 8, "AES anahtarı 16 ya da 32 bayt olmalı");
        let rounds = nk + 6;
        let mut rk = [0u32; 60];
        for i in 0..nk {
            rk[i] = u32::from_be_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
        }
        let mut rcon: u8 = 1;
        for i in nk..4 * (rounds + 1) {
            let mut t = rk[i - 1];
            if i % nk == 0 {
                t = sub_word(t.rotate_left(8)) ^ ((rcon as u32) << 24);
                rcon = xt(rcon);
            } else if nk > 6 && i % nk == 4 {
                t = sub_word(t);
            }
            rk[i] = rk[i - nk] ^ t;
        }
        Aes { rk, rounds }
    }

    pub fn encrypt_block(&self, b: &mut [u8; 16]) {
        let rk = &self.rk;
        let mut s = [0u32; 4];
        for i in 0..4 {
            s[i] = u32::from_be_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]) ^ rk[i];
        }
        let t = |x: u32, r: u32| T0[x as usize & 0xff].rotate_right(r);
        for r in 1..self.rounds {
            let k = &rk[4 * r..4 * r + 4];
            let n0 = t(s[0] >> 24, 0) ^ t(s[1] >> 16, 8) ^ t(s[2] >> 8, 16) ^ t(s[3], 24) ^ k[0];
            let n1 = t(s[1] >> 24, 0) ^ t(s[2] >> 16, 8) ^ t(s[3] >> 8, 16) ^ t(s[0], 24) ^ k[1];
            let n2 = t(s[2] >> 24, 0) ^ t(s[3] >> 16, 8) ^ t(s[0] >> 8, 16) ^ t(s[1], 24) ^ k[2];
            let n3 = t(s[3] >> 24, 0) ^ t(s[0] >> 16, 8) ^ t(s[1] >> 8, 16) ^ t(s[2], 24) ^ k[3];
            s = [n0, n1, n2, n3];
        }
        let k = &rk[4 * self.rounds..];
        let sb = |x: u32| SBOX[x as usize & 0xff] as u32;
        for i in 0..4 {
            let v = (sb(s[i] >> 24) << 24)
                | (sb(s[(i + 1) % 4] >> 16) << 16)
                | (sb(s[(i + 2) % 4] >> 8) << 8)
                | sb(s[(i + 3) % 4]);
            b[4 * i..4 * i + 4].copy_from_slice(&(v ^ k[i]).to_be_bytes());
        }
    }
}

fn sub_word(w: u32) -> u32 {
    let b = w.to_be_bytes();
    u32::from_be_bytes([SBOX[b[0] as usize], SBOX[b[1] as usize], SBOX[b[2] as usize], SBOX[b[3] as usize]])
}

/// GF(2^128) çarpımı (GCM bit sırası)
fn gmul(x: u128, h: u128) -> u128 {
    let mut z = 0u128;
    let mut v = h;
    for i in 0..128 {
        let bit = (x >> (127 - i)) & 1;
        z ^= v & 0u128.wrapping_sub(bit);
        let lsb = v & 1;
        v = (v >> 1) ^ (0xe1u128 << 120) & 0u128.wrapping_sub(lsb);
    }
    z
}

/// AES-GCM (12 baytlık nonce, 16 baytlık etiket)
#[derive(Clone)]
pub struct AesGcm {
    aes: Aes,
    h: u128,
}

impl AesGcm {
    pub fn new(key: &[u8]) -> AesGcm {
        let aes = Aes::new(key);
        let mut z = [0u8; 16];
        aes.encrypt_block(&mut z);
        AesGcm { aes, h: u128::from_be_bytes(z) }
    }

    fn ghash(&self, aad: &[u8], ct: &[u8]) -> u128 {
        let mut y = 0u128;
        for part in [aad, ct] {
            for c in part.chunks(16) {
                let mut b = [0u8; 16];
                b[..c.len()].copy_from_slice(c);
                y = gmul(y ^ u128::from_be_bytes(b), self.h);
            }
        }
        let lens = ((aad.len() as u128 * 8) << 64) | (ct.len() as u128 * 8);
        gmul(y ^ lens, self.h)
    }

    fn ctr(&self, nonce: &[u8; 12], data: &mut [u8]) {
        let mut ctr = [0u8; 16];
        ctr[..12].copy_from_slice(nonce);
        let mut n: u32 = 2;
        for chunk in data.chunks_mut(16) {
            ctr[12..].copy_from_slice(&n.to_be_bytes());
            let mut ks = ctr;
            self.aes.encrypt_block(&mut ks);
            for (b, k) in chunk.iter_mut().zip(ks.iter()) {
                *b ^= k;
            }
            n = n.wrapping_add(1);
        }
    }

    fn tag(&self, nonce: &[u8; 12], aad: &[u8], ct: &[u8]) -> [u8; 16] {
        let mut j0 = [0u8; 16];
        j0[..12].copy_from_slice(nonce);
        j0[15] = 1;
        self.aes.encrypt_block(&mut j0);
        (self.ghash(aad, ct) ^ u128::from_be_bytes(j0)).to_be_bytes()
    }

    pub fn seal(&self, nonce: &[u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut out = plain.to_vec();
        self.ctr(nonce, &mut out);
        let t = self.tag(nonce, aad, &out);
        out.extend_from_slice(&t);
        out
    }

    pub fn open(&self, nonce: &[u8; 12], aad: &[u8], data: &[u8]) -> Option<Vec<u8>> {
        if data.len() < 16 {
            return None;
        }
        let (ct, tag) = data.split_at(data.len() - 16);
        if !crate::util::ct_eq(&self.tag(nonce, aad, ct), tag) {
            return None;
        }
        let mut out = ct.to_vec();
        self.ctr(nonce, &mut out);
        Some(out)
    }
}
