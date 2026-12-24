//! Büyük tamsayılar: sabit uzunlukta 32 bitlik limb dizileri (küçük uçlu)
//! ve Montgomery çarpımı. RSA ve eliptik eğri imza doğrulaması için.
//!
//! Yalnızca doğrulama (açık veriler) için yazıldı: işlemler sabit zamanlı değildir.

use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// Sabit uzunluklu sayı (limb sayısı modülüne göre)
pub type Limbs = Vec<u32>;

/// Büyük uçlu baytlardan `n` limb (fazla baştaki sıfırlar atılır; sığmazsa None)
pub fn from_be(bytes: &[u8], n: usize) -> Option<Limbs> {
    let bytes = &bytes[bytes.iter().position(|&b| b != 0).unwrap_or(bytes.len())..];
    if bytes.len() > n * 4 {
        return None;
    }
    let mut l = vec![0u32; n];
    for (i, b) in bytes.iter().rev().enumerate() {
        l[i / 4] |= (*b as u32) << ((i % 4) * 8);
    }
    Some(l)
}

/// `len` baytlık büyük uçlu gösterim
pub fn to_be(l: &[u32], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for i in 0..len {
        let limb = i / 4;
        if limb < l.len() {
            out[len - 1 - i] = (l[limb] >> ((i % 4) * 8)) as u8;
        }
    }
    out
}

pub fn is_zero(a: &[u32]) -> bool {
    a.iter().all(|&x| x == 0)
}

pub fn cmp(a: &[u32], b: &[u32]) -> Ordering {
    for i in (0..a.len().max(b.len())).rev() {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x.cmp(&y);
        }
    }
    Ordering::Equal
}

/// Anlamlı bit sayısı
pub fn bits(a: &[u32]) -> usize {
    for i in (0..a.len()).rev() {
        if a[i] != 0 {
            return i * 32 + 32 - a[i].leading_zeros() as usize;
        }
    }
    0
}

pub fn bit(a: &[u32], i: usize) -> bool {
    a.get(i / 32).is_some_and(|w| (w >> (i % 32)) & 1 == 1)
}

/// a += b; taşmayı döner
fn add_in(a: &mut [u32], b: &[u32]) -> u32 {
    let mut c = 0u64;
    for i in 0..a.len() {
        let t = a[i] as u64 + b.get(i).copied().unwrap_or(0) as u64 + c;
        a[i] = t as u32;
        c = t >> 32;
    }
    c as u32
}

/// Maskeyle seçim: mask tüm bitler 1 ise `b`, 0 ise `a` (dallanmasız)
fn select(mask: u32, a: &[u32], b: &[u32]) -> Limbs {
    a.iter().zip(b.iter()).map(|(x, y)| (x & !mask) | (y & mask)).collect()
}

/// a -= b; ödünç almayı döner
fn sub_in(a: &mut [u32], b: &[u32]) -> u32 {
    let mut br = 0i64;
    for i in 0..a.len() {
        let t = a[i] as i64 - b.get(i).copied().unwrap_or(0) as i64 - br;
        if t < 0 {
            a[i] = (t + (1i64 << 32)) as u32;
            br = 1;
        } else {
            a[i] = t as u32;
            br = 0;
        }
    }
    br as u32
}

/// Bir modüle göre aritmetik (Montgomery biçimi; modül tek olmalı)
#[derive(Clone)]
pub struct Mont {
    pub m: Limbs,
    /// -m⁻¹ mod 2³²
    m0inv: u32,
    /// R² mod m (R = 2^(32·k))
    r2: Limbs,
    /// R mod m (Montgomery biçiminde 1)
    pub one: Limbs,
}

impl Mont {
    pub fn new(m: Limbs) -> Mont {
        let k = m.len();
        // Newton yöntemiyle m⁻¹ mod 2³²
        let mut inv: u32 = 1;
        for _ in 0..5 {
            inv = inv.wrapping_mul(2u32.wrapping_sub(m[0].wrapping_mul(inv)));
        }
        let m0inv = inv.wrapping_neg();
        // R mod m ve R² mod m: 1'i kaydırarak ve çıkararak
        let mut r = vec![0u32; k];
        r[0] = 1;
        let mut one = Limbs::new();
        for i in 0..2 * 32 * k {
            let carry = r[k - 1] >> 31;
            for j in (1..k).rev() {
                r[j] = (r[j] << 1) | (r[j - 1] >> 31);
            }
            r[0] <<= 1;
            if carry == 1 || cmp(&r, &m) != Ordering::Less {
                sub_in(&mut r, &m);
            }
            if i + 1 == 32 * k {
                one = r.clone();
            }
        }
        Mont { m, m0inv, r2: r, one }
    }

    pub fn len(&self) -> usize {
        self.m.len()
    }

    /// a·b·R⁻¹ mod m (CIOS)
    pub fn mul(&self, a: &[u32], b: &[u32]) -> Limbs {
        let k = self.m.len();
        let mut t = vec![0u32; k + 2];
        for i in 0..k {
            let mut c = 0u64;
            for j in 0..k {
                let s = t[j] as u64 + a[j] as u64 * b[i] as u64 + c;
                t[j] = s as u32;
                c = s >> 32;
            }
            let s = t[k] as u64 + c;
            t[k] = s as u32;
            t[k + 1] = (s >> 32) as u32;
            let u = t[0].wrapping_mul(self.m0inv);
            let s = t[0] as u64 + u as u64 * self.m[0] as u64;
            let mut c = s >> 32;
            for j in 1..k {
                let s = t[j] as u64 + u as u64 * self.m[j] as u64 + c;
                t[j - 1] = s as u32;
                c = s >> 32;
            }
            let s = t[k] as u64 + c;
            t[k - 1] = s as u32;
            t[k] = t[k + 1] + (s >> 32) as u32;
        }
        // Son çıkarma dallanmasız: r - m'yi her zaman hesapla, maskeyle seç
        let r: Limbs = t[..k].to_vec();
        let mut d = r.clone();
        let borrow = sub_in(&mut d, &self.m);
        // t[k] != 0 ya da ödünç yoksa (r >= m) farkı al
        let take = (((t[k] != 0) as u32) | (borrow ^ 1)).wrapping_neg();
        select(take, &r, &d)
    }

    pub fn to_mont(&self, a: &[u32]) -> Limbs {
        self.mul(a, &self.r2)
    }

    pub fn from_mont(&self, a: &[u32]) -> Limbs {
        let mut one = vec![0u32; self.len()];
        one[0] = 1;
        self.mul(a, &one)
    }

    /// (a + b) mod m, dallanmasız
    pub fn add(&self, a: &[u32], b: &[u32]) -> Limbs {
        let mut r = a.to_vec();
        let c = add_in(&mut r, b);
        let mut d = r.clone();
        let borrow = sub_in(&mut d, &self.m);
        let take = ((c != 0) as u32 | (borrow ^ 1)).wrapping_neg();
        select(take, &r, &d)
    }

    /// (a - b) mod m, dallanmasız
    pub fn sub(&self, a: &[u32], b: &[u32]) -> Limbs {
        let mut r = a.to_vec();
        let borrow = sub_in(&mut r, b);
        let mask = borrow.wrapping_neg();
        let m: Limbs = self.m.iter().map(|x| x & mask).collect();
        add_in(&mut r, &m);
        r
    }

    /// Gizli üs için sabit zamanlı üs alma: her bitte çarp, sonucu maskeyle seç.
    /// `bits`: üssün sabit bit uzunluğu (üssün kendi uzunluğu sızmasın diye).
    pub fn pow_ct(&self, base: &[u32], exp: &[u32], bits: usize) -> Limbs {
        let mut r = self.one.clone();
        for i in (0..bits).rev() {
            r = self.mul(&r, &r);
            let t = self.mul(&r, base);
            let mask = (bit(exp, i) as u32).wrapping_neg();
            r = select(mask, &r, &t);
        }
        r
    }

    /// Montgomery biçimindeki `base`'in `exp` üssü (sonuç Montgomery biçiminde)
    pub fn pow(&self, base: &[u32], exp: &[u32]) -> Limbs {
        let mut r = self.one.clone();
        for i in (0..bits(exp)).rev() {
            r = self.mul(&r, &r);
            if bit(exp, i) {
                r = self.mul(&r, base);
            }
        }
        r
    }

    /// Asal modülde ters (Fermat): Montgomery biçiminde girdi ve çıktı
    pub fn inv(&self, a: &[u32]) -> Limbs {
        let mut e = self.m.clone();
        let two = [2u32];
        sub_in(&mut e, &two);
        self.pow(a, &e)
    }

    /// a mod m (a herhangi uzunlukta): ikili uzun bölme, bit sayısıyla doğrusal
    pub fn reduce(&self, a: &[u32]) -> Limbs {
        let k = self.len();
        // r < m her adımda; 2r + bit < 2m, tek çıkarma yeter (k+1 limb taşmayı tutar)
        let mut r = vec![0u32; k + 1];
        let mut m = self.m.clone();
        m.push(0);
        for i in (0..bits(a)).rev() {
            for j in (1..=k).rev() {
                r[j] = (r[j] << 1) | (r[j - 1] >> 31);
            }
            r[0] = (r[0] << 1) | bit(a, i) as u32;
            if cmp(&r, &m) != Ordering::Less {
                sub_in(&mut r, &m);
            }
        }
        r.truncate(k);
        r
    }
}
