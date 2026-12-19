//! NIST P-256 ve P-384: ECDSA imza doğrulama (FIPS 186-4) ve ECDH anahtar
//! değişimi (TLS'te P-256). Noktalar Jacobian koordinatlarında, alan öğeleri
//! Montgomery biçiminde. Gizli skalerli işlemler sabit zamanlıdır: alan
//! aritmetiği maskeli seçimle çalışır, merdiven koşullu takas kullanır ve
//! skaler bit uzunluğu sabit olacak biçimde k+n ya da k+2n'ye çevrilir;
//! merdiven P ve 2P'den başladığı için sonsuz noktaya hiç uğramaz.

use alloc::vec::Vec;

use super::bignum::{self, Limbs, Mont};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Curve {
    P256,
    P384,
}

struct Params {
    p: &'static str,
    n: &'static str,
    b: &'static str,
    gx: &'static str,
    gy: &'static str,
}

const P256: Params = Params {
    p: "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
    n: "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551",
    b: "5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b",
    gx: "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
    gy: "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
};

const P384: Params = Params {
    p: "fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffeffffffff0000000000000000ffffffff",
    n: "ffffffffffffffffffffffffffffffffffffffffffffffffc7634d81f4372ddf581a0db248b0a77aecec196accc52973",
    b: "b3312fa7e23ee7e4988e056be3f82d19181d9c6efe8141120314088f5013875ac656398d8a2ed19d2a85c8edd3ec2aef",
    gx: "aa87ca22be8b05378eb1c71ef320ad746e1d3b628ba79b9859f741e082542a385502f25dbf55296c3a545e3872760ab7",
    gy: "3617de4a96262c6f5d9e98bf9292dc29f8f41dbd289a147ce9da3113b5f0b8c00a60b1ce1d7e819d7a431d7c90ea0e5f",
};

fn hex_limbs(s: &str, n: usize) -> Limbs {
    let bytes: Vec<u8> = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect();
    bignum::from_be(&bytes, n).unwrap()
}

impl Curve {
    fn params(self) -> &'static Params {
        match self {
            Curve::P256 => &P256,
            Curve::P384 => &P384,
        }
    }

    /// Koordinat bayt uzunluğu
    pub fn size(self) -> usize {
        match self {
            Curve::P256 => 32,
            Curve::P384 => 48,
        }
    }
}

/// Jacobian nokta (Z = 0: sonsuzdaki nokta)
#[derive(Clone)]
struct Pt {
    x: Limbs,
    y: Limbs,
    z: Limbs,
}

struct Ctx {
    f: Mont,
    zero: Limbs,
}

impl Ctx {
    fn is_inf(&self, p: &Pt) -> bool {
        bignum::is_zero(&p.z)
    }

    fn inf(&self) -> Pt {
        Pt { x: self.f.one.clone(), y: self.f.one.clone(), z: self.zero.clone() }
    }

    /// a = -3 için çiftleme (dbl-2001-b)
    fn double(&self, p: &Pt) -> Pt {
        if self.is_inf(p) || bignum::is_zero(&p.y) {
            return self.inf();
        }
        let f = &self.f;
        let delta = f.mul(&p.z, &p.z);
        let gamma = f.mul(&p.y, &p.y);
        let beta = f.mul(&p.x, &gamma);
        let t = f.mul(&f.sub(&p.x, &delta), &f.add(&p.x, &delta));
        let alpha = f.add(&f.add(&t, &t), &t);
        let beta4 = f.add(&f.add(&beta, &beta), &f.add(&beta, &beta));
        let beta8 = f.add(&beta4, &beta4);
        let x3 = f.sub(&f.mul(&alpha, &alpha), &beta8);
        let yz = f.add(&p.y, &p.z);
        let z3 = f.sub(&f.sub(&f.mul(&yz, &yz), &gamma), &delta);
        let g2 = f.mul(&gamma, &gamma);
        let g8 = {
            let g2x2 = f.add(&g2, &g2);
            let g4 = f.add(&g2x2, &g2x2);
            f.add(&g4, &g4)
        };
        let y3 = f.sub(&f.mul(&alpha, &f.sub(&beta4, &x3)), &g8);
        Pt { x: x3, y: y3, z: z3 }
    }

    /// Genel toplama (add-2007-bl)
    fn add(&self, p: &Pt, q: &Pt) -> Pt {
        if self.is_inf(p) {
            return q.clone();
        }
        if self.is_inf(q) {
            return p.clone();
        }
        let f = &self.f;
        let z1z1 = f.mul(&p.z, &p.z);
        let z2z2 = f.mul(&q.z, &q.z);
        let u1 = f.mul(&p.x, &z2z2);
        let u2 = f.mul(&q.x, &z1z1);
        let s1 = f.mul(&f.mul(&p.y, &q.z), &z2z2);
        let s2 = f.mul(&f.mul(&q.y, &p.z), &z1z1);
        let h = f.sub(&u2, &u1);
        let r0 = f.sub(&s2, &s1);
        if bignum::is_zero(&h) {
            return if bignum::is_zero(&r0) { self.double(p) } else { self.inf() };
        }
        let h2 = f.add(&h, &h);
        let i = f.mul(&h2, &h2);
        let j = f.mul(&h, &i);
        let r = f.add(&r0, &r0);
        let v = f.mul(&u1, &i);
        let x3 = f.sub(&f.sub(&f.mul(&r, &r), &j), &f.add(&v, &v));
        let s1j = f.mul(&s1, &j);
        let y3 = f.sub(&f.mul(&r, &f.sub(&v, &x3)), &f.add(&s1j, &s1j));
        let zz = f.add(&p.z, &q.z);
        let z3 = f.mul(&f.sub(&f.sub(&f.mul(&zz, &zz), &z1z1), &z2z2), &h);
        Pt { x: x3, y: y3, z: z3 }
    }

    /// Afin x koordinatı (normal biçimde)
    fn affine_x(&self, p: &Pt) -> Limbs {
        let f = &self.f;
        let zi = f.inv(&p.z);
        f.from_mont(&f.mul(&p.x, &f.mul(&zi, &zi)))
    }

    /// Afin (x, y) (normal biçimde)
    fn affine(&self, p: &Pt) -> (Limbs, Limbs) {
        let f = &self.f;
        let zi = f.inv(&p.z);
        let zi2 = f.mul(&zi, &zi);
        let zi3 = f.mul(&zi2, &zi);
        (f.from_mont(&f.mul(&p.x, &zi2)), f.from_mont(&f.mul(&p.y, &zi3)))
    }

    /// Sıkıştırılmamış noktayı (0x04 || X || Y) okur ve eğri üzerinde olduğunu denetler.
    fn load_point(&self, curve: Curve, bytes: &[u8]) -> Option<Pt> {
        let size = curve.size();
        let k = size / 4;
        if bytes.len() != 1 + 2 * size || bytes[0] != 4 {
            return None;
        }
        let f = &self.f;
        let x = bignum::from_be(&bytes[1..1 + size], k)?;
        let y = bignum::from_be(&bytes[1 + size..], k)?;
        if bignum::cmp(&x, &f.m) != core::cmp::Ordering::Less || bignum::cmp(&y, &f.m) != core::cmp::Ordering::Less {
            return None;
        }
        let (x, y) = (f.to_mont(&x), f.to_mont(&y));
        let b = f.to_mont(&hex_limbs(curve.params().b, k));
        let x3 = f.mul(&f.mul(&x, &x), &x);
        let three_x = f.add(&f.add(&x, &x), &x);
        let rhs = f.add(&f.sub(&x3, &three_x), &b);
        if f.mul(&y, &y) != rhs {
            return None;
        }
        Some(Pt { x, y, z: f.one.clone() })
    }

    /// k·P (k < n), sabit zamanlı Montgomery merdiveni.
    /// k' = k + n ya da k + 2n: her durumda üst biti `nbits` konumunda olan
    /// sayı (k'·P = k·P); merdiven r0 = P, r1 = 2P'den başlar.
    fn ladder(&self, k: &[u32], order: &[u32], nbits: usize, p: &Pt) -> Pt {
        let l = k.len() + 1;
        let mut k1: Limbs = k.to_vec();
        k1.push(0);
        let mut n: Limbs = order.to_vec();
        n.push(0);
        let mut c = 0u64;
        for i in 0..l {
            let t = k1[i] as u64 + n[i] as u64 + c;
            k1[i] = t as u32;
            c = t >> 32;
        }
        let mut k2 = k1.clone();
        c = 0;
        for i in 0..l {
            let t = k2[i] as u64 + n[i] as u64 + c;
            k2[i] = t as u32;
            c = t >> 32;
        }
        // k+n'nin nbits. biti 1 ise k+n, değilse k+2n
        let use1 = (bignum::bit(&k1, nbits) as u32).wrapping_neg();
        let kk: Limbs = k1.iter().zip(k2.iter()).map(|(a, b)| (a & use1) | (b & !use1)).collect();
        let mut r0 = p.clone();
        let mut r1 = self.double(p);
        for i in (0..nbits).rev() {
            let b = bignum::bit(&kk, i) as u32;
            cswap(b, &mut r0, &mut r1);
            r1 = self.add(&r0, &r1);
            r0 = self.double(&r0);
            cswap(b, &mut r0, &mut r1);
        }
        r0
    }
}

fn cswap(bit: u32, a: &mut Pt, b: &mut Pt) {
    let mask = 0u32.wrapping_sub(bit);
    for (x, y) in [(&mut a.x, &mut b.x), (&mut a.y, &mut b.y), (&mut a.z, &mut b.z)] {
        for (u, v) in x.iter_mut().zip(y.iter_mut()) {
            let t = mask & (*u ^ *v);
            *u ^= t;
            *v ^= t;
        }
    }
}

fn ctx_for(curve: Curve) -> Ctx {
    let k = curve.size() / 4;
    Ctx { f: Mont::new(hex_limbs(curve.params().p, k)), zero: alloc::vec![0; k] }
}

/// ECDH gizli skaleri: rastgele baytlardan [1, n-1] aralığına indirilmiş değer.
/// `seed` en az eğri boyu + 8 bayt olmalı (indirgeme sapması ihmal edilebilir).
pub fn ecdh_secret(curve: Curve, seed: &[u8]) -> Option<Vec<u8>> {
    let size = curve.size();
    let k = size / 4;
    let order = Mont::new(hex_limbs(curve.params().n, k));
    let wide = bignum::from_be(seed, seed.len().div_ceil(4))?;
    let mut d = order.reduce(&wide);
    if bignum::is_zero(&d) {
        d[0] = 1;
    }
    Some(bignum::to_be(&d, size))
}

/// Açık anahtar d·G (sıkıştırılmamış: 0x04 || X || Y)
pub fn ecdh_public(curve: Curve, secret: &[u8]) -> Option<Vec<u8>> {
    let size = curve.size();
    let k = size / 4;
    let ctx = ctx_for(curve);
    let f = &ctx.f;
    let prm = curve.params();
    let g = Pt { x: f.to_mont(&hex_limbs(prm.gx, k)), y: f.to_mont(&hex_limbs(prm.gy, k)), z: f.one.clone() };
    let d = bignum::from_be(secret, k)?;
    let n = hex_limbs(prm.n, k);
    let q = ctx.ladder(&d, &n, size * 8, &g);
    if ctx.is_inf(&q) {
        return None;
    }
    let (x, y) = ctx.affine(&q);
    let mut out = alloc::vec![4u8];
    out.extend_from_slice(&bignum::to_be(&x, size));
    out.extend_from_slice(&bignum::to_be(&y, size));
    Some(out)
}

/// Paylaşılan sır: (d·Q).x; karşı taraf noktası eğri üzerinde değilse None
pub fn ecdh_shared(curve: Curve, secret: &[u8], peer: &[u8]) -> Option<Vec<u8>> {
    let size = curve.size();
    let k = size / 4;
    let ctx = ctx_for(curve);
    let q = ctx.load_point(curve, peer)?;
    let d = bignum::from_be(secret, k)?;
    let n = hex_limbs(curve.params().n, k);
    let r = ctx.ladder(&d, &n, size * 8, &q);
    if ctx.is_inf(&r) {
        return None;
    }
    Some(bignum::to_be(&ctx.affine_x(&r), size))
}

/// İmzayı doğrular. `pubkey`: sıkıştırılmamış nokta (0x04 || X || Y),
/// `hash`: mesaj özeti, `r` ve `s`: imza bileşenleri (büyük uçlu).
pub fn verify(curve: Curve, pubkey: &[u8], hash: &[u8], r: &[u8], s: &[u8]) -> bool {
    let size = curve.size();
    let k = size / 4;
    let prm = curve.params();
    if pubkey.len() != 1 + 2 * size || pubkey[0] != 4 {
        return false;
    }
    let ctx = Ctx { f: Mont::new(hex_limbs(prm.p, k)), zero: alloc::vec![0; k] };
    let order = Mont::new(hex_limbs(prm.n, k));
    let (Some(r), Some(s)) = (bignum::from_be(r, k), bignum::from_be(s, k)) else { return false };
    let lt_n = |v: &Limbs| !bignum::is_zero(v) && bignum::cmp(v, &order.m) == core::cmp::Ordering::Less;
    if !lt_n(&r) || !lt_n(&s) {
        return false;
    }
    // Açık anahtar eğri üzerinde mi: y² = x³ - 3x + b
    let f = &ctx.f;
    let (Some(qx), Some(qy)) = (bignum::from_be(&pubkey[1..1 + size], k), bignum::from_be(&pubkey[1 + size..], k)) else {
        return false;
    };
    if bignum::cmp(&qx, &f.m) != core::cmp::Ordering::Less || bignum::cmp(&qy, &f.m) != core::cmp::Ordering::Less {
        return false;
    }
    let (qx, qy) = (f.to_mont(&qx), f.to_mont(&qy));
    let b = f.to_mont(&hex_limbs(prm.b, k));
    let x3 = f.mul(&f.mul(&qx, &qx), &qx);
    let three_x = f.add(&f.add(&qx, &qx), &qx);
    let rhs = f.add(&f.sub(&x3, &three_x), &b);
    if f.mul(&qy, &qy) != rhs {
        return false;
    }
    let n_bits = bignum::bits(&order.m);
    let e = order.reduce(&bits2int(hash, n_bits, k));
    // w = s⁻¹, u1 = e·w, u2 = r·w (mod n)
    let w = order.inv(&order.to_mont(&s));
    let u1 = order.from_mont(&order.mul(&order.to_mont(&e), &w));
    let u2 = order.from_mont(&order.mul(&order.to_mont(&r), &w));
    // R = u1·G + u2·Q (Shamir hilesi)
    let g = Pt { x: f.to_mont(&hex_limbs(prm.gx, k)), y: f.to_mont(&hex_limbs(prm.gy, k)), z: f.one.clone() };
    let q = Pt { x: qx, y: qy, z: f.one.clone() };
    let gq = ctx.add(&g, &q);
    let mut acc = ctx.inf();
    for i in (0..n_bits.max(bignum::bits(&u1)).max(bignum::bits(&u2))).rev() {
        acc = ctx.double(&acc);
        match (bignum::bit(&u1, i), bignum::bit(&u2, i)) {
            (true, true) => acc = ctx.add(&acc, &gq),
            (true, false) => acc = ctx.add(&acc, &g),
            (false, true) => acc = ctx.add(&acc, &q),
            _ => {}
        }
    }
    if ctx.is_inf(&acc) {
        return false;
    }
    let x = ctx.affine_x(&acc);
    order.reduce(&x) == r
}

/// DER kodlu ECDSA imzasını (SEQUENCE { r INTEGER, s INTEGER }) ayırır.
pub fn parse_der_sig(sig: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    fn tlv(b: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
        if b.len() < 2 || b[0] != tag {
            return None;
        }
        let (len, hdr) = if b[1] < 0x80 {
            (b[1] as usize, 2)
        } else if b[1] == 0x81 && b.len() > 2 {
            (b[2] as usize, 3)
        } else {
            return None;
        };
        if b.len() < hdr + len {
            return None;
        }
        Some((&b[hdr..hdr + len], &b[hdr + len..]))
    }
    let (seq, _) = tlv(sig, 0x30)?;
    let (r, rest) = tlv(seq, 0x02)?;
    let (s, _) = tlv(rest, 0x02)?;
    Some((r.to_vec(), s.to_vec()))
}

/// Özetin soldaki en çok `n_bits` biti, tamsayı olarak (FIPS 186-4, RFC 6979 bits2int)
fn bits2int(hash: &[u8], n_bits: usize, k: usize) -> Limbs {
    let mut e_bytes = hash.to_vec();
    if e_bytes.len() * 8 > n_bits {
        e_bytes.truncate(n_bits.div_ceil(8));
        let extra = e_bytes.len() * 8 - n_bits;
        if extra > 0 {
            let mut carry = 0u8;
            for b in e_bytes.iter_mut() {
                let nb = (*b >> extra) | carry;
                carry = *b << (8 - extra);
                *b = nb;
            }
        }
    }
    bignum::from_be(&e_bytes, k + 1).unwrap_or_default()
}

/// RFC 6979 belirlenimci nonce üreteci (HMAC-DRBG): aynı anahtar ve özet
/// her zaman aynı k'yi verir; rastgelelik kaynağına güvenmek gerekmez.
fn rfc6979<'a, H: super::sha2::Hash + 'a>(x: &[u8], h1: &[u8], order: &'a Mont, size: usize) -> alloc::boxed::Box<dyn FnMut() -> Limbs + 'a> {
    use super::hmac::hmac;
    let k = size / 4;
    let n_bits = bignum::bits(&order.m);
    let h = bignum::to_be(&order.reduce(&bits2int(h1, n_bits, k)), size);
    let hlen = H::OUT;
    let mut v = alloc::vec![1u8; hlen];
    let mut key = alloc::vec![0u8; hlen];
    for sep in [0u8, 1] {
        let mut m = v.clone();
        m.push(sep);
        m.extend_from_slice(x);
        m.extend_from_slice(&h);
        key = hmac::<H>(&key, &m);
        v = hmac::<H>(&key, &v);
    }
    let mut first = true;
    alloc::boxed::Box::new(move || loop {
        if !first {
            let mut m = v.clone();
            m.push(0);
            key = hmac::<H>(&key, &m);
            v = hmac::<H>(&key, &v);
        }
        first = false;
        let mut t = Vec::new();
        while t.len() < size {
            v = hmac::<H>(&key, &v);
            t.extend_from_slice(&v);
        }
        let cand = bits2int(&t[..size], n_bits, k);
        if !bignum::is_zero(&cand) && bignum::cmp(&cand[..k], &order.m) == core::cmp::Ordering::Less && cand[k] == 0 {
            return cand[..k].to_vec();
        }
    })
}

/// ECDSA imzası (r, s), büyük uçlu ve eğri boyunda. `secret`: gizli skaler d,
/// `hash`: mesaj özeti. Nonce RFC 6979'a göre belirlenimci; k·G sabit
/// zamanlı merdivenle hesaplanır.
pub fn sign(curve: Curve, secret: &[u8], hash: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let size = curve.size();
    let k = size / 4;
    let order = Mont::new(hex_limbs(curve.params().n, k));
    let d = bignum::from_be(secret, k)?;
    if bignum::is_zero(&d) || bignum::cmp(&d, &order.m) != core::cmp::Ordering::Less {
        return None;
    }
    let x = bignum::to_be(&d, size);
    let mut next = match curve {
        Curve::P256 => rfc6979::<super::sha2::Sha256>(&x, hash, &order, size),
        Curve::P384 => rfc6979::<super::sha2::Sha384>(&x, hash, &order, size),
    };
    let e = order.reduce(&bits2int(hash, bignum::bits(&order.m), k));
    for _ in 0..64 {
        let nonce = next();
        let point = ecdh_public(curve, &bignum::to_be(&nonce, size))?;
        let rx = bignum::from_be(&point[1..1 + size], k)?;
        let r = order.reduce(&rx);
        if bignum::is_zero(&r) {
            continue;
        }
        let kinv = order.inv(&order.to_mont(&nonce));
        let rd = order.mul(&order.to_mont(&r), &order.to_mont(&d));
        let s = order.from_mont(&order.mul(&order.add(&order.to_mont(&e), &rd), &kinv));
        if bignum::is_zero(&s) {
            continue;
        }
        return Some((bignum::to_be(&r, size), bignum::to_be(&s, size)));
    }
    None
}

/// (r, s) imzasının DER kodlaması (TLS CertificateVerify için)
pub fn der_sig(r: &[u8], s: &[u8]) -> Vec<u8> {
    fn int(v: &[u8]) -> Vec<u8> {
        let mut b: Vec<u8> = v.iter().copied().skip_while(|&x| x == 0).collect();
        if b.is_empty() || b[0] & 0x80 != 0 {
            b.insert(0, 0);
        }
        let mut out = alloc::vec![0x02, b.len() as u8];
        out.extend_from_slice(&b);
        out
    }
    let body = [int(r), int(s)].concat();
    let mut out = alloc::vec![0x30u8];
    if body.len() >= 0x80 {
        out.push(0x81);
    }
    out.push(body.len() as u8);
    out.extend_from_slice(&body);
    out
}
