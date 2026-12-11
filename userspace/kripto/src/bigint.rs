//! Büyük tamsayılar ve Montgomery modüler aritmetiği (RSA ve eliptik eğriler
//! için). Sayılar küçükten büyüğe 64 bitlik parçalar.

use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

pub type Limbs = Vec<u64>;

/// Büyük-uçlu baytlardan (baştaki sıfırlar önemsiz)
pub fn from_be(b: &[u8]) -> Limbs {
    let mut v = vec![0u64; b.len().div_ceil(8).max(1)];
    for (i, byte) in b.iter().rev().enumerate() {
        v[i / 8] |= (*byte as u64) << (8 * (i % 8));
    }
    trim(v)
}

/// `len` baytlık büyük-uçlu gösterim (sığmazsa üst baytlar atılır)
pub fn to_be(a: &[u64], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for i in 0..len {
        let limb = i / 8;
        if limb < a.len() {
            out[len - 1 - i] = (a[limb] >> (8 * (i % 8))) as u8;
        }
    }
    out
}

pub fn trim(mut v: Limbs) -> Limbs {
    while v.len() > 1 && *v.last().unwrap() == 0 {
        v.pop();
    }
    v
}

pub fn is_zero(a: &[u64]) -> bool {
    a.iter().all(|&x| x == 0)
}

pub fn bits(a: &[u64]) -> usize {
    for i in (0..a.len()).rev() {
        if a[i] != 0 {
            return i * 64 + 64 - a[i].leading_zeros() as usize;
        }
    }
    0
}

pub fn bit(a: &[u64], i: usize) -> bool {
    i / 64 < a.len() && (a[i / 64] >> (i % 64)) & 1 == 1
}

pub fn cmp(a: &[u64], b: &[u64]) -> Ordering {
    let n = a.len().max(b.len());
    for i in (0..n).rev() {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return x.cmp(&y);
        }
    }
    Ordering::Equal
}

/// a -= b (a >= b olmalı; uzunluk a'nınki)
fn sub_in(a: &mut [u64], b: &[u64]) -> u64 {
    let mut borrow = 0u64;
    for i in 0..a.len() {
        let y = b.get(i).copied().unwrap_or(0);
        let (d1, o1) = a[i].overflowing_sub(y);
        let (d2, o2) = d1.overflowing_sub(borrow);
        a[i] = d2;
        borrow = (o1 | o2) as u64;
    }
    borrow
}

/// a += b; taşmayı döner
fn add_in(a: &mut [u64], b: &[u64]) -> u64 {
    let mut carry = 0u64;
    for i in 0..a.len() {
        let y = b.get(i).copied().unwrap_or(0);
        let s = a[i] as u128 + y as u128 + carry as u128;
        a[i] = s as u64;
        carry = (s >> 64) as u64;
    }
    carry
}

/// a mod m (yavaş ama basit: kaydırmalı çıkarma; yalnız kurulumda kullanılır)
pub fn rem(a: &[u64], m: &[u64]) -> Limbs {
    let k = m.len();
    let mut r = vec![0u64; k + 1];
    for i in (0..bits(a)).rev() {
        // r = 2r + bit
        let mut carry = bit(a, i) as u64;
        for x in r.iter_mut() {
            let nc = *x >> 63;
            *x = (*x << 1) | carry;
            carry = nc;
        }
        if cmp(&r, m) != Ordering::Less {
            sub_in(&mut r, m);
        }
    }
    r.truncate(k);
    r
}

/// Tek sayı modülü için Montgomery bağlamı
#[derive(Clone)]
pub struct Monty {
    pub m: Limbs,
    k: usize,
    n0: u64,
    r2: Limbs,
    one: Limbs,
}

impl Monty {
    pub fn new(m: &[u64]) -> Monty {
        let m = trim(m.to_vec());
        let k = m.len();
        // n0 = -m^-1 mod 2^64 (Newton)
        let mut inv: u64 = 1;
        for _ in 0..6 {
            inv = inv.wrapping_mul(2u64.wrapping_sub(m[0].wrapping_mul(inv)));
        }
        let n0 = inv.wrapping_neg();
        // R mod m ve R^2 mod m
        let mut r = vec![0u64; 2 * k + 1];
        r[2 * k] = 1;
        let r2 = rem(&r, &m);
        let mut r1 = vec![0u64; k + 1];
        r1[k] = 1;
        let one = rem(&r1, &m);
        Monty { m, k, n0, r2, one }
    }

    pub fn len(&self) -> usize {
        self.k
    }

    /// Montgomery çarpımı: a·b·R⁻¹ mod m (CIOS)
    pub fn mul(&self, a: &[u64], b: &[u64]) -> Limbs {
        let k = self.k;
        let m = &self.m;
        let mut t = vec![0u64; k + 2];
        for i in 0..k {
            let ai = a.get(i).copied().unwrap_or(0) as u128;
            let mut c: u128 = 0;
            for j in 0..k {
                let s = t[j] as u128 + ai * b.get(j).copied().unwrap_or(0) as u128 + c;
                t[j] = s as u64;
                c = s >> 64;
            }
            let s = t[k] as u128 + c;
            t[k] = s as u64;
            t[k + 1] = (s >> 64) as u64;
            let u = t[0].wrapping_mul(self.n0) as u128;
            let s = t[0] as u128 + u * m[0] as u128;
            let mut c = s >> 64;
            for j in 1..k {
                let s = t[j] as u128 + u * m[j] as u128 + c;
                t[j - 1] = s as u64;
                c = s >> 64;
            }
            let s = t[k] as u128 + c;
            t[k - 1] = s as u64;
            let s2 = t[k + 1] as u128 + (s >> 64);
            t[k] = s2 as u64;
            t[k + 1] = 0;
        }
        let mut r: Limbs = t[..k + 1].to_vec();
        if cmp(&r, m) != Ordering::Less {
            sub_in(&mut r, m);
        }
        r.truncate(k);
        r
    }

    pub fn to_mont(&self, a: &[u64]) -> Limbs {
        let a = if cmp(a, &self.m) == Ordering::Less { a.to_vec() } else { rem(a, &self.m) };
        self.mul(&a, &self.r2)
    }

    pub fn from_mont(&self, a: &[u64]) -> Limbs {
        let mut one = vec![0u64; self.k];
        one[0] = 1;
        self.mul(a, &one)
    }

    pub fn one(&self) -> Limbs {
        self.one.clone()
    }

    pub fn add(&self, a: &[u64], b: &[u64]) -> Limbs {
        let mut r = a.to_vec();
        r.resize(self.k + 1, 0);
        add_in(&mut r, b);
        if cmp(&r, &self.m) != Ordering::Less {
            sub_in(&mut r, &self.m);
        }
        r.truncate(self.k);
        r
    }

    pub fn sub(&self, a: &[u64], b: &[u64]) -> Limbs {
        let mut r = a.to_vec();
        r.resize(self.k, 0);
        if sub_in(&mut r, b) != 0 {
            add_in(&mut r, &self.m);
        }
        r
    }

    /// a^e (a Montgomery biçiminde, sonuç da öyle)
    pub fn pow(&self, a: &[u64], e: &[u64]) -> Limbs {
        let mut r = self.one();
        for i in (0..bits(e)).rev() {
            r = self.mul(&r, &r);
            if bit(e, i) {
                r = self.mul(&r, a);
            }
        }
        r
    }

    /// Asal modülde ters (Fermat): a^(m-2)
    pub fn inv(&self, a: &[u64]) -> Limbs {
        let mut e = self.m.clone();
        sub_in(&mut e, &[2]);
        self.pow(a, &e)
    }

    pub fn is_zero(&self, a: &[u64]) -> bool {
        is_zero(a)
    }
}

/// Düz (Montgomery olmayan) modüler üs: b^e mod m
pub fn modpow(b: &[u64], e: &[u64], m: &[u64]) -> Limbs {
    let ctx = Monty::new(m);
    let bm = ctx.to_mont(b);
    ctx.from_mont(&ctx.pow(&bm, e))
}
