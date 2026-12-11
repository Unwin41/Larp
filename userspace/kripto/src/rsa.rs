//! RSA imza doğrulama: PKCS#1 v1.5 ve PSS (RFC 8017).

use alloc::vec::Vec;

use crate::bigint;
use crate::sha2::HashAlg;

#[derive(Clone, Debug)]
pub struct PublicKey {
    pub n: Vec<u8>,
    pub e: Vec<u8>,
}

impl PublicKey {
    /// Modül uzunluğu (bayt)
    pub fn size(&self) -> usize {
        bigint::bits(&bigint::from_be(&self.n)).div_ceil(8)
    }

    /// s^e mod n (imza açma)
    fn open(&self, sig: &[u8]) -> Option<Vec<u8>> {
        let k = self.size();
        if sig.len() != k || k < 128 {
            return None;
        }
        let n = bigint::from_be(&self.n);
        let s = bigint::from_be(sig);
        if bigint::cmp(&s, &n) != core::cmp::Ordering::Less || n[0] & 1 == 0 {
            return None;
        }
        let m = bigint::modpow(&s, &bigint::from_be(&self.e), &n);
        Some(bigint::to_be(&m, k))
    }

    /// RSASSA-PKCS1-v1_5 doğrulama; `hash` mesajın özeti
    pub fn verify_pkcs1(&self, alg: HashAlg, hash: &[u8], sig: &[u8]) -> bool {
        let Some(em) = self.open(sig) else { return false };
        let prefix: &[u8] = match alg {
            HashAlg::Sha256 => &[0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20],
            HashAlg::Sha384 => &[0x30, 0x41, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02, 0x05, 0x00, 0x04, 0x30],
            HashAlg::Sha512 => &[0x30, 0x51, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03, 0x05, 0x00, 0x04, 0x40],
        };
        let t_len = prefix.len() + hash.len();
        let k = em.len();
        if k < t_len + 11 {
            return false;
        }
        let mut expect = Vec::with_capacity(k);
        expect.push(0);
        expect.push(1);
        expect.resize(k - t_len - 1, 0xff);
        expect.push(0);
        expect.extend_from_slice(prefix);
        expect.extend_from_slice(hash);
        crate::util::ct_eq(&em, &expect)
    }

    /// RSASSA-PSS doğrulama (MGF1, tuz uzunluğu = özet uzunluğu)
    pub fn verify_pss(&self, alg: HashAlg, hash: &[u8], sig: &[u8]) -> bool {
        let Some(em_full) = self.open(sig) else { return false };
        let mod_bits = bigint::bits(&bigint::from_be(&self.n));
        let em_bits = mod_bits - 1;
        let em_len = em_bits.div_ceil(8);
        let em = &em_full[em_full.len() - em_len..];
        if em_full.len() > em_len && em_full[0] != 0 {
            return false;
        }
        let h_len = alg.len();
        let s_len = h_len;
        if em_len < h_len + s_len + 2 || em[em_len - 1] != 0xbc {
            return false;
        }
        let (masked_db, rest) = em.split_at(em_len - h_len - 1);
        let h = &rest[..h_len];
        let zero_bits = 8 * em_len - em_bits;
        if zero_bits > 0 && masked_db[0] >> (8 - zero_bits) != 0 {
            return false;
        }
        let mask = mgf1(alg, h, masked_db.len());
        let mut db: Vec<u8> = masked_db.iter().zip(&mask).map(|(a, b)| a ^ b).collect();
        if zero_bits > 0 {
            db[0] &= 0xff >> zero_bits;
        }
        let ps_len = em_len - h_len - s_len - 2;
        if db[..ps_len].iter().any(|&b| b != 0) || db[ps_len] != 1 {
            return false;
        }
        let salt = &db[ps_len + 1..];
        let mut m = Vec::with_capacity(8 + h_len + s_len);
        m.extend_from_slice(&[0u8; 8]);
        m.extend_from_slice(hash);
        m.extend_from_slice(salt);
        crate::util::ct_eq(&alg.digest(&m), h)
    }
}

fn mgf1(alg: HashAlg, seed: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 64);
    let mut c: u32 = 0;
    while out.len() < len {
        let mut m = seed.to_vec();
        m.extend_from_slice(&c.to_be_bytes());
        out.extend_from_slice(&alg.digest(&m));
        c += 1;
    }
    out.truncate(len);
    out
}
