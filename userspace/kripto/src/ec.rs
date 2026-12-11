//! Eliptik eğriler: NIST P-256 ve P-384 üzerinde ECDSA doğrulama ve ECDH.
//! Koordinatlar Jacobian, alan öğeleri Montgomery biçiminde (a = -3).

use alloc::vec::Vec;

use crate::bigint::{self, Limbs, Monty};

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

fn h(s: &str) -> Limbs {
    bigint::from_be(&crate::util::unhex(s).unwrap())
}

/// Jacobian nokta (Z = 0 ise sonsuz)
#[derive(Clone)]
struct Pt {
    x: Limbs,
    y: Limbs,
    z: Limbs,
}

struct Ctx {
    f: Monty,
    b: Limbs,
    len: usize,
}

impl Ctx {
    fn inf(&self) -> Pt {
        Pt { x: self.f.one(), y: self.f.one(), z: alloc::vec![0; self.f.len()] }
    }

    fn is_inf(&self, p: &Pt) -> bool {
        bigint::is_zero(&p.z)
    }

    /// dbl-2001-b (a = -3)
    fn dbl(&self, p: &Pt) -> Pt {
        if self.is_inf(p) || bigint::is_zero(&p.y) {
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
            let g2x4 = f.add(&g2x2, &g2x2);
            f.add(&g2x4, &g2x4)
        };
        let y3 = f.sub(&f.mul(&alpha, &f.sub(&beta4, &x3)), &g8);
        Pt { x: x3, y: y3, z: z3 }
    }

    /// add-2007-bl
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
        let hh = f.sub(&u2, &u1);
        let rr0 = f.sub(&s2, &s1);
        if bigint::is_zero(&hh) {
            return if bigint::is_zero(&rr0) { self.dbl(p) } else { self.inf() };
        }
        let h2 = f.add(&hh, &hh);
        let i = f.mul(&h2, &h2);
        let j = f.mul(&hh, &i);
        let r = f.add(&rr0, &rr0);
        let v = f.mul(&u1, &i);
        let x3 = f.sub(&f.sub(&f.mul(&r, &r), &j), &f.add(&v, &v));
        let s1j = f.mul(&s1, &j);
        let y3 = f.sub(&f.mul(&r, &f.sub(&v, &x3)), &f.add(&s1j, &s1j));
        let zz = f.add(&p.z, &q.z);
        let z3 = f.mul(&f.sub(&f.sub(&f.mul(&zz, &zz), &z1z1), &z2z2), &hh);
        Pt { x: x3, y: y3, z: z3 }
    }

    /// Afin x, y (Montgomery'den çıkarılmış)
    fn affine(&self, p: &Pt) -> Option<(Limbs, Limbs)> {
        if self.is_inf(p) {
            return None;
        }
        let f = &self.f;
        let zi = f.inv(&p.z);
        let zi2 = f.mul(&zi, &zi);
        let zi3 = f.mul(&zi2, &zi);
        Some((f.from_mont(&f.mul(&p.x, &zi2)), f.from_mont(&f.mul(&p.y, &zi3))))
    }

    /// y² = x³ - 3x + b
    fn on_curve(&self, x: &[u64], y: &[u64]) -> bool {
        let f = &self.f;
        let xm = f.to_mont(x);
        let ym = f.to_mont(y);
        let x3 = f.mul(&f.mul(&xm, &xm), &xm);
        let three_x = f.add(&f.add(&xm, &xm), &xm);
        let rhs = f.add(&f.sub(&x3, &three_x), &self.b);
        bigint::cmp(&f.mul(&ym, &ym), &rhs) == core::cmp::Ordering::Equal
    }
}

impl Curve {
    fn params(self) -> &'static Params {
        match self {
            Curve::P256 => &P256,
            Curve::P384 => &P384,
        }
    }

    /// Alan öğesi uzunluğu (bayt)
    pub fn size(self) -> usize {
        match self {
            Curve::P256 => 32,
            Curve::P384 => 48,
        }
    }

    fn ctx(self) -> Ctx {
        let p = self.params();
        let f = Monty::new(&h(p.p));
        let b = f.to_mont(&h(p.b));
        Ctx { f, b, len: self.size() }
    }

    /// Sıkıştırılmamış noktayı (04 || X || Y) ayrıştırır ve eğride olduğunu denetler
    fn point(self, ctx: &Ctx, pubkey: &[u8]) -> Option<Pt> {
        let n = ctx.len;
        if pubkey.len() != 1 + 2 * n || pubkey[0] != 4 {
            return None;
        }
        let x = bigint::from_be(&pubkey[1..1 + n]);
        let y = bigint::from_be(&pubkey[1 + n..]);
        let p = h(self.params().p);
        if bigint::cmp(&x, &p) != core::cmp::Ordering::Less || bigint::cmp(&y, &p) != core::cmp::Ordering::Less {
            return None;
        }
        if !ctx.on_curve(&x, &y) {
            return None;
        }
        Some(Pt { x: ctx.f.to_mont(&x), y: ctx.f.to_mont(&y), z: ctx.f.one() })
    }

    fn generator(self, ctx: &Ctx) -> Pt {
        let p = self.params();
        Pt { x: ctx.f.to_mont(&h(p.gx)), y: ctx.f.to_mont(&h(p.gy)), z: ctx.f.one() }
    }

    /// ECDSA doğrulama: `hash` mesaj özeti, imza (r, s) ham büyük-uçlu tamsayılar
    pub fn verify(self, pubkey: &[u8], hash: &[u8], r: &[u8], s: &[u8]) -> bool {
        let ctx = self.ctx();
        let Some(q) = self.point(&ctx, pubkey) else { return false };
        let n = h(self.params().n);
        let r = bigint::from_be(r);
        let s = bigint::from_be(s);
        let lt_n = |v: &[u64]| !bigint::is_zero(v) && bigint::cmp(v, &n) == core::cmp::Ordering::Less;
        if !lt_n(&r) || !lt_n(&s) {
            return false;
        }
        // Özetin soldaki bitlen(n) biti
        let nbits = bigint::bits(&n);
        let mut e = bigint::from_be(hash);
        if hash.len() * 8 > nbits {
            e = shr(&e, hash.len() * 8 - nbits);
        }
        let fnm = Monty::new(&n);
        let e = bigint::rem(&e, &n);
        let sm = fnm.to_mont(&s);
        let w = fnm.inv(&sm);
        let u1 = fnm.from_mont(&fnm.mul(&fnm.to_mont(&e), &w));
        let u2 = fnm.from_mont(&fnm.mul(&fnm.to_mont(&r), &w));
        // Shamir: u1·G + u2·Q
        let g = self.generator(&ctx);
        let gq = ctx.add(&g, &q);
        let mut acc = ctx.inf();
        for i in (0..nbits.max(bigint::bits(&u1)).max(bigint::bits(&u2))).rev() {
            acc = ctx.dbl(&acc);
            match (bigint::bit(&u1, i), bigint::bit(&u2, i)) {
                (true, true) => acc = ctx.add(&acc, &gq),
                (true, false) => acc = ctx.add(&acc, &g),
                (false, true) => acc = ctx.add(&acc, &q),
                _ => {}
            }
        }
        let Some((x, _)) = ctx.affine(&acc) else { return false };
        let v = bigint::rem(&x, &n);
        bigint::cmp(&bigint::trim(v), &bigint::trim(r)) == core::cmp::Ordering::Equal
    }

    /// DER kodlu ECDSA imzası (SEQUENCE { r, s })
    pub fn verify_der(self, pubkey: &[u8], hash: &[u8], sig: &[u8]) -> bool {
        let Some((r, s)) = parse_sig(sig) else { return false };
        self.verify(pubkey, hash, &r, &s)
    }

    /// ECDH: skaler · nokta → paylaşılan x koordinatı
    pub fn ecdh(self, secret: &[u8], peer: &[u8]) -> Option<Vec<u8>> {
        let ctx = self.ctx();
        let q = self.point(&ctx, peer)?;
        let k = bigint::from_be(secret);
        let r = scalar_mul(&ctx, &q, &k);
        let (x, _) = ctx.affine(&r)?;
        Some(bigint::to_be(&x, ctx.len))
    }

    /// Gizli skalerden sıkıştırılmamış açık anahtar
    pub fn public_key(self, secret: &[u8]) -> Option<Vec<u8>> {
        let ctx = self.ctx();
        let g = self.generator(&ctx);
        let r = scalar_mul(&ctx, &g, &bigint::from_be(secret));
        let (x, y) = ctx.affine(&r)?;
        let mut out = alloc::vec![4u8];
        out.extend_from_slice(&bigint::to_be(&x, ctx.len));
        out.extend_from_slice(&bigint::to_be(&y, ctx.len));
        Some(out)
    }
}

/// Sabit sıralı merdiven (her bitte topla ve ikile)
fn scalar_mul(ctx: &Ctx, p: &Pt, k: &[u64]) -> Pt {
    let mut r0 = ctx.inf();
    let mut r1 = p.clone();
    for i in (0..ctx.len * 8).rev() {
        if bigint::bit(k, i) {
            r0 = ctx.add(&r0, &r1);
            r1 = ctx.dbl(&r1);
        } else {
            r1 = ctx.add(&r0, &r1);
            r0 = ctx.dbl(&r0);
        }
    }
    r0
}

fn shr(a: &[u64], n: usize) -> Limbs {
    let (w, b) = (n / 64, n % 64);
    let mut out = alloc::vec![0u64; a.len().saturating_sub(w).max(1)];
    for i in 0..out.len() {
        let lo = a.get(i + w).copied().unwrap_or(0);
        let hi = a.get(i + w + 1).copied().unwrap_or(0);
        out[i] = if b == 0 { lo } else { (lo >> b) | (hi << (64 - b)) };
    }
    out
}

/// DER ECDSA imzasından (r, s)
pub fn parse_sig(sig: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut d = crate::der::Der::new(sig);
    let mut seq = d.read(crate::der::SEQUENCE)?;
    let r = seq.read_uint()?;
    let s = seq.read_uint()?;
    if !seq.is_empty() || !d.is_empty() {
        return None;
    }
    Some((r.to_vec(), s.to_vec()))
}
