//! Ed25519 imzaları (RFC 8032). Noktalar genişletilmiş koordinatlarda
//! (X:Y:Z:T), toplama formülü bütün noktalarda geçerlidir. Gizli skalerle
//! çarpım her bitte toplar ve sonucu maskeyle seçer: zamanlaması sabittir.

use alloc::vec::Vec;

use super::bignum::{self, Limbs, Mont};
use super::sha2::{Hash, Sha512};
use super::x25519::{Fe, add, carry, cswap, invert, load, mul, sq, store, sub};

const ONE: Fe = [1, 0, 0, 0, 0];
const ZERO: Fe = [0; 5];
/// d = -121665/121666
const D: Fe = [929955233495203, 466365720129213, 1662059464998953, 2033849074728123, 1442794654840575];
const D2: Fe = [1859910466990425, 932731440258426, 1072319116312658, 1815898335770999, 633789495995903];
/// √-1
const I: Fe = [1718705420411056, 234908883556509, 2233514472574048, 2117202627021982, 765476049583133];
/// Mertebe: 2²⁵² + 27742317777372353535851937790883648493
const L: [u32; 8] = [0x5cf5d3ed, 0x5812631a, 0xa2f79cd6, 0x14def9de, 0, 0, 0, 0x10000000];
/// Taban noktanın kodlanmışı (y = 4/5)
const BASE: [u8; 32] = {
    let mut b = [0x66; 32];
    b[0] = 0x58;
    b
};

#[derive(Clone, Copy)]
struct Point {
    x: Fe,
    y: Fe,
    z: Fe,
    t: Fe,
}

fn sum(a: &Fe, b: &Fe) -> Fe {
    carry(add(a, b))
}

fn neg(a: &Fe) -> Fe {
    sub(&ZERO, a)
}

fn is_zero(a: &Fe) -> bool {
    store(a) == [0; 32]
}

/// a^((p-5)/8)
fn pow_p58(a: &Fe) -> Fe {
    // (p-5)/8 = 2²⁵² - 3
    let sqn = |x: &Fe, n: usize| (0..n).fold(*x, |r, _| sq(&r));
    let mut r = *a;
    // 2^250 - 1 bir, ardından 01: soldan sağa kare-çarp, üs herkese açık
    for _ in 0..249 {
        r = mul(&sq(&r), a);
    }
    mul(&sqn(&r, 2), a)
}

impl Point {
    const ZERO: Point = Point { x: ZERO, y: ONE, z: ONE, t: ZERO };

    fn add(&self, o: &Point) -> Point {
        let a = mul(&sub(&self.y, &self.x), &sub(&o.y, &o.x));
        let b = mul(&sum(&self.y, &self.x), &sum(&o.y, &o.x));
        let c = mul(&mul(&self.t, &D2), &o.t);
        let zz = mul(&self.z, &o.z);
        let d = sum(&zz, &zz);
        let (e, f, g, h) = (sub(&b, &a), sub(&d, &c), sum(&d, &c), sum(&b, &a));
        Point { x: mul(&e, &f), y: mul(&g, &h), z: mul(&f, &g), t: mul(&e, &h) }
    }

    fn double(&self) -> Point {
        let (a, b, zz) = (sq(&self.x), sq(&self.y), sq(&self.z));
        let c = sum(&zz, &zz);
        let h = sum(&a, &b);
        let e = sub(&h, &sq(&sum(&self.x, &self.y)));
        let g = sub(&a, &b);
        let f = sum(&c, &g);
        Point { x: mul(&e, &f), y: mul(&g, &h), z: mul(&f, &g), t: mul(&e, &h) }
    }

    /// `k`: küçük uçlu 256 bitlik skaler
    fn times(&self, k: &[u8; 32]) -> Point {
        let mut r = Point::ZERO;
        for i in (0..256).rev() {
            r = r.double();
            let mut s = r.add(self);
            let bit = (k[i / 8] >> (i % 8) & 1) as u64;
            for (a, b) in [(&mut r.x, &mut s.x), (&mut r.y, &mut s.y), (&mut r.z, &mut s.z), (&mut r.t, &mut s.t)] {
                cswap(bit, a, b);
            }
        }
        r
    }

    fn encode(&self) -> [u8; 32] {
        let z = invert(&self.z);
        let mut out = store(&mul(&self.y, &z));
        out[31] |= (store(&mul(&self.x, &z))[0] & 1) << 7;
        out
    }

    fn decode(b: &[u8; 32]) -> Option<Point> {
        let y = load(b);
        // Kurallı kodlama: y < p
        let mut plain = *b;
        plain[31] &= 0x7f;
        if store(&y) != plain {
            return None;
        }
        let yy = sq(&y);
        let (u, v) = (sub(&yy, &ONE), sum(&mul(&yy, &D), &ONE));
        let v3 = mul(&sq(&v), &v);
        let mut x = mul(&mul(&u, &v3), &pow_p58(&mul(&u, &mul(&sq(&v3), &v))));
        let vxx = mul(&v, &sq(&x));
        if !is_zero(&sub(&vxx, &u)) {
            if !is_zero(&sum(&vxx, &u)) {
                return None;
            }
            x = mul(&x, &I);
        }
        let odd = b[31] >> 7;
        if is_zero(&x) && odd == 1 {
            return None;
        }
        if store(&x)[0] & 1 != odd {
            x = neg(&x);
        }
        Some(Point { x, y, z: ONE, t: mul(&x, &y) })
    }
}

fn limbs(b: &[u8]) -> Limbs {
    b.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
}

/// 512 bitlik özeti mertebeye indirger; sonuç Montgomery biçiminde değildir.
fn wide(m: &Mont, h: &[u8]) -> Limbs {
    let (lo, hi) = (limbs(&h[..32]), limbs(&h[32..]));
    // Montgomery'nin R'si 2²⁵⁶: hi·2²⁵⁶ kendiliğinden Montgomery biçimidir
    m.add(&m.to_mont(&hi), &m.from_mont(&m.to_mont(&lo)))
}

fn bytes(l: &[u32]) -> [u8; 32] {
    let mut out = [0; 32];
    for (o, v) in out.chunks_mut(4).zip(l) {
        o.copy_from_slice(&v.to_le_bytes());
    }
    out
}

fn digest(parts: &[&[u8]]) -> Vec<u8> {
    let mut h = Sha512::new();
    parts.iter().for_each(|p| h.update(p));
    h.finish()
}

/// Tohumdan gizli skaler ve imza öneki
fn expand(seed: &[u8; 32]) -> ([u8; 32], Vec<u8>) {
    let h = digest(&[seed]);
    let mut a: [u8; 32] = h[..32].try_into().unwrap();
    a[0] &= 248;
    a[31] = a[31] & 127 | 64;
    (a, h[32..].to_vec())
}

fn base() -> Point {
    Point::decode(&BASE).expect("taban nokta")
}

/// 32 baytlık gizli tohumun açık anahtarı
pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    base().times(&expand(seed).0).encode()
}

pub fn sign(seed: &[u8; 32], msg: &[u8]) -> [u8; 64] {
    let m = Mont::new(L.to_vec());
    let (a, prefix) = expand(seed);
    let b = base();
    let public = b.times(&a).encode();
    let r = wide(&m, &digest(&[&prefix, msg]));
    let point = b.times(&bytes(&r)).encode();
    let k = wide(&m, &digest(&[&point, &public, msg]));
    // s = r + k·a (mod L)
    let ka = m.from_mont(&m.mul(&m.to_mont(&k), &m.to_mont(&limbs(&a))));
    let mut out = [0; 64];
    out[..32].copy_from_slice(&point);
    out[32..].copy_from_slice(&bytes(&m.add(&r, &ka)));
    out
}

pub fn verify(public: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    let (r, s): ([u8; 32], [u8; 32]) = (sig[..32].try_into().unwrap(), sig[32..].try_into().unwrap());
    let Some(a) = Point::decode(public) else { return false };
    if bignum::cmp(&limbs(&s), &L).is_ge() {
        return false;
    }
    let m = Mont::new(L.to_vec());
    let k = wide(&m, &digest(&[&r, public, msg]));
    // R = s·B - k·A
    let minus = Point { x: neg(&a.x), t: neg(&a.t), ..a };
    base().times(&s).add(&minus.times(&bytes(&k))).encode() == r
}
