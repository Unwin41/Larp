//! RSA imza doğrulama: PKCS#1 v1.5 ve PSS (RFC 8017).

use alloc::vec::Vec;

use super::bignum::{self, Mont};
use super::sha2::{Hash, Sha256, Sha384, Sha512};

/// Desteklenen özet işlevleri
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HashAlg {
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlg {
    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            HashAlg::Sha256 => Sha256::digest(data),
            HashAlg::Sha384 => Sha384::digest(data),
            HashAlg::Sha512 => Sha512::digest(data),
        }
    }

    pub fn len(self) -> usize {
        match self {
            HashAlg::Sha256 => 32,
            HashAlg::Sha384 => 48,
            HashAlg::Sha512 => 64,
        }
    }

    /// PKCS#1 v1.5 DigestInfo öneki
    fn digest_info(self) -> &'static [u8] {
        match self {
            HashAlg::Sha256 => &[0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20],
            HashAlg::Sha384 => &[0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02, 0x05, 0x00, 0x04, 0x30],
            HashAlg::Sha512 => &[0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03, 0x05, 0x00, 0x04, 0x40],
        }
    }
}

/// RSA açık anahtarı (büyük uçlu modül ve üs)
pub struct PublicKey<'a> {
    pub n: &'a [u8],
    pub e: &'a [u8],
}

impl PublicKey<'_> {
    pub fn bits(&self) -> usize {
        let n = trim(self.n);
        if n.is_empty() { 0 } else { n.len() * 8 - n[0].leading_zeros() as usize }
    }

    /// s^e mod n, `k` (modül bayt uzunluğu) baytlık
    fn public_op(&self, sig: &[u8]) -> Option<Vec<u8>> {
        let n = trim(self.n);
        let k = n.len();
        if k < 128 || sig.len() != k {
            return None; // 1024 bitten kısa anahtar ya da yanlış uzunlukta imza
        }
        let limbs = k.div_ceil(4);
        let nl = bignum::from_be(n, limbs)?;
        if nl[0] & 1 == 0 {
            return None;
        }
        let s = bignum::from_be(sig, limbs)?;
        if bignum::cmp(&s, &nl) != core::cmp::Ordering::Less {
            return None;
        }
        let e = bignum::from_be(self.e, self.e.len().div_ceil(4).max(1))?;
        let m = Mont::new(nl);
        let r = m.from_mont(&m.pow(&m.to_mont(&s), &e));
        Some(bignum::to_be(&r, k))
    }

    /// RSASSA-PKCS1-v1_5 doğrulaması
    pub fn verify_pkcs1(&self, alg: HashAlg, msg: &[u8], sig: &[u8]) -> bool {
        let Some(em) = self.public_op(sig) else { return false };
        let h = alg.digest(msg);
        let di = alg.digest_info();
        let t_len = di.len() + h.len();
        if em.len() < t_len + 11 {
            return false;
        }
        let ps_end = em.len() - t_len - 1;
        em[0] == 0
            && em[1] == 1
            && em[2..ps_end].iter().all(|&b| b == 0xff)
            && em[ps_end] == 0
            && &em[ps_end + 1..ps_end + 1 + di.len()] == di
            && em[em.len() - h.len()..] == h[..]
    }

    /// RSASSA-PSS doğrulaması (MGF1 aynı özetle, tuz uzunluğu = özet uzunluğu)
    pub fn verify_pss(&self, alg: HashAlg, msg: &[u8], sig: &[u8]) -> bool {
        let Some(mut em) = self.public_op(sig) else { return false };
        let mod_bits = self.bits();
        let em_bits = mod_bits - 1;
        let em_len = em_bits.div_ceil(8);
        if em.len() > em_len {
            // Modül bit sayısı 8k+1 ise baştaki bayt sıfır olmalı
            if em[0] != 0 {
                return false;
            }
            em.remove(0);
        }
        let h_len = alg.len();
        let s_len = h_len;
        if em_len < h_len + s_len + 2 || em[em_len - 1] != 0xbc {
            return false;
        }
        let db_len = em_len - h_len - 1;
        let (masked_db, rest) = em.split_at(db_len);
        let hh = &rest[..h_len];
        let top_bits = 8 * em_len - em_bits;
        if top_bits > 0 && masked_db[0] >> (8 - top_bits) != 0 {
            return false;
        }
        let mask = mgf1(alg, hh, db_len);
        let mut db: Vec<u8> = masked_db.iter().zip(mask.iter()).map(|(a, b)| a ^ b).collect();
        if top_bits > 0 {
            db[0] &= 0xff >> top_bits;
        }
        let ps_len = db_len - s_len - 1;
        if db[..ps_len].iter().any(|&b| b != 0) || db[ps_len] != 1 {
            return false;
        }
        let salt = &db[ps_len + 1..];
        let mut m2 = Vec::with_capacity(8 + h_len + s_len);
        m2.extend_from_slice(&[0u8; 8]);
        m2.extend_from_slice(&alg.digest(msg));
        m2.extend_from_slice(salt);
        alg.digest(&m2) == hh
    }
}

/// RSA gizli anahtarı (büyük uçlu modül ve gizli üs)
pub struct PrivateKey<'a> {
    pub n: &'a [u8],
    pub d: &'a [u8],
}

impl PrivateKey<'_> {
    /// RSASSA-PKCS1-v1_5 imzası
    pub fn sign_pkcs1(&self, alg: HashAlg, msg: &[u8]) -> Option<Vec<u8>> {
        let n = trim(self.n);
        let k = n.len();
        let mut t = alg.digest_info().to_vec();
        t.extend_from_slice(&alg.digest(msg));
        if k < 128 || k < t.len() + 11 {
            return None;
        }
        let mut em = alloc::vec![0xff; k - t.len()];
        (em[0], em[1], em[k - t.len() - 1]) = (0, 1, 0);
        em.extend_from_slice(&t);
        self.raw(&em, k)
    }

    /// `em`^d mod n
    fn raw(&self, em: &[u8], k: usize) -> Option<Vec<u8>> {
        let limbs = k.div_ceil(4);
        let d = bignum::from_be(trim(self.d), limbs)?;
        let m = Mont::new(bignum::from_be(trim(self.n), limbs)?);
        let x = bignum::from_be(em, limbs)?;
        let s = m.from_mont(&m.pow_ct(&m.to_mont(&x), &d, limbs * 32));
        Some(bignum::to_be(&s, k))
    }

    /// RSASSA-PSS imzası (MGF1 aynı özetle, tuz uzunluğu = özet uzunluğu).
    /// Gizli üs sabit zamanlı üs almayla, modülün tam bit uzunluğunda uygulanır.
    pub fn sign_pss(&self, alg: HashAlg, msg: &[u8], salt: &[u8]) -> Option<Vec<u8>> {
        let n = trim(self.n);
        let k = n.len();
        let pk = PublicKey { n, e: &[] };
        let mod_bits = pk.bits();
        let em_bits = mod_bits - 1;
        let em_len = em_bits.div_ceil(8);
        let h_len = alg.len();
        if salt.len() != h_len || em_len < 2 * h_len + 2 || k < 128 {
            return None;
        }
        let mut m2 = alloc::vec![0u8; 8];
        m2.extend_from_slice(&alg.digest(msg));
        m2.extend_from_slice(salt);
        let hh = alg.digest(&m2);
        let db_len = em_len - h_len - 1;
        let mut db = alloc::vec![0u8; db_len - h_len - 1];
        db.push(1);
        db.extend_from_slice(salt);
        let mask = mgf1(alg, &hh, db_len);
        for (a, b) in db.iter_mut().zip(mask.iter()) {
            *a ^= b;
        }
        let top_bits = 8 * em_len - em_bits;
        if top_bits > 0 {
            db[0] &= 0xff >> top_bits;
        }
        let mut em = db;
        em.extend_from_slice(&hh);
        em.push(0xbc);
        self.raw(&em, k)
    }
}

fn mgf1(alg: HashAlg, seed: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 64);
    let mut c = 0u32;
    while out.len() < len {
        let mut d = seed.to_vec();
        d.extend_from_slice(&c.to_be_bytes());
        out.extend_from_slice(&alg.digest(&d));
        c += 1;
    }
    out.truncate(len);
    out
}

fn trim(b: &[u8]) -> &[u8] {
    &b[b.iter().position(|&x| x != 0).unwrap_or(b.len())..]
}
