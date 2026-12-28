//! X25519 Diffie-Hellman (RFC 7748). Alan öğeleri 51 bitlik beş limb.
//! Montgomery merdiveni koşullu takaslarla sabit zamanlıdır.

pub(super) type Fe = [u64; 5];

const MASK: u64 = (1 << 51) - 1;

pub(super) fn load(b: &[u8; 32]) -> Fe {
    let le = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    [
        le(0) & MASK,
        (le(6) >> 3) & MASK,
        (le(12) >> 6) & MASK,
        (le(19) >> 1) & MASK,
        (le(24) >> 12) & MASK, // en üst bit (255) yok sayılır
    ]
}

pub(super) fn carry(mut a: Fe) -> Fe {
    for _ in 0..2 {
        let mut c;
        for i in 0..4 {
            c = a[i] >> 51;
            a[i] &= MASK;
            a[i + 1] += c;
        }
        c = a[4] >> 51;
        a[4] &= MASK;
        a[0] += c * 19;
    }
    a
}

pub(super) fn add(a: &Fe, b: &Fe) -> Fe {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3], a[4] + b[4]]
}

/// a - b (2p eklenerek negatif olmaz)
pub(super) fn sub(a: &Fe, b: &Fe) -> Fe {
    carry([
        a[0] + 0xfffffffffffda - b[0],
        a[1] + 0xffffffffffffe - b[1],
        a[2] + 0xffffffffffffe - b[2],
        a[3] + 0xffffffffffffe - b[3],
        a[4] + 0xffffffffffffe - b[4],
    ])
}

pub(super) fn mul(a: &Fe, b: &Fe) -> Fe {
    let m = |x: u64, y: u64| x as u128 * y as u128;
    let b19 = [b[1] * 19, b[2] * 19, b[3] * 19, b[4] * 19];
    let t0 = m(a[0], b[0]) + m(a[1], b19[3]) + m(a[2], b19[2]) + m(a[3], b19[1]) + m(a[4], b19[0]);
    let t1 = m(a[0], b[1]) + m(a[1], b[0]) + m(a[2], b19[3]) + m(a[3], b19[2]) + m(a[4], b19[1]);
    let t2 = m(a[0], b[2]) + m(a[1], b[1]) + m(a[2], b[0]) + m(a[3], b19[3]) + m(a[4], b19[2]);
    let t3 = m(a[0], b[3]) + m(a[1], b[2]) + m(a[2], b[1]) + m(a[3], b[0]) + m(a[4], b19[3]);
    let t4 = m(a[0], b[4]) + m(a[1], b[3]) + m(a[2], b[2]) + m(a[3], b[1]) + m(a[4], b[0]);
    let mut r = [0u64; 5];
    let mut c: u128;
    c = t0 >> 51;
    r[0] = t0 as u64 & MASK;
    let t1 = t1 + c;
    c = t1 >> 51;
    r[1] = t1 as u64 & MASK;
    let t2 = t2 + c;
    c = t2 >> 51;
    r[2] = t2 as u64 & MASK;
    let t3 = t3 + c;
    c = t3 >> 51;
    r[3] = t3 as u64 & MASK;
    let t4 = t4 + c;
    c = t4 >> 51;
    r[4] = t4 as u64 & MASK;
    r[0] += c as u64 * 19;
    let c2 = r[0] >> 51;
    r[0] &= MASK;
    r[1] += c2;
    r
}

pub(super) fn sq(a: &Fe) -> Fe {
    mul(a, a)
}

fn mul_small(a: &Fe, k: u64) -> Fe {
    let mut r = [0u64; 5];
    let mut c: u128 = 0;
    for i in 0..5 {
        let t = a[i] as u128 * k as u128 + c;
        r[i] = t as u64 & MASK;
        c = t >> 51;
    }
    r[0] += c as u64 * 19;
    carry(r)
}

/// a^(p-2) = a^-1
pub(super) fn invert(a: &Fe) -> Fe {
    // p - 2 = 2^255 - 21: kare-çarp zinciri
    let sqn = |x: &Fe, n: usize| {
        let mut r = *x;
        for _ in 0..n {
            r = sq(&r);
        }
        r
    };
    let z2 = sq(a);
    let z9 = mul(&sqn(&z2, 2), a);
    let z11 = mul(&z9, &z2);
    let z2_5_0 = mul(&sq(&z11), &z9);
    let z2_10_0 = mul(&sqn(&z2_5_0, 5), &z2_5_0);
    let z2_20_0 = mul(&sqn(&z2_10_0, 10), &z2_10_0);
    let z2_40_0 = mul(&sqn(&z2_20_0, 20), &z2_20_0);
    let z2_50_0 = mul(&sqn(&z2_40_0, 10), &z2_10_0);
    let z2_100_0 = mul(&sqn(&z2_50_0, 50), &z2_50_0);
    let z2_200_0 = mul(&sqn(&z2_100_0, 100), &z2_100_0);
    let z2_250_0 = mul(&sqn(&z2_200_0, 50), &z2_50_0);
    mul(&sqn(&z2_250_0, 5), &z11)
}

pub(super) fn store(a: &Fe) -> [u8; 32] {
    let mut t = carry(*a);
    // Tam indirgeme: t >= p ise p'yi çıkar
    let mut q = (t[0] + 19) >> 51;
    q = (t[1] + q) >> 51;
    q = (t[2] + q) >> 51;
    q = (t[3] + q) >> 51;
    q = (t[4] + q) >> 51;
    t[0] += 19 * q;
    for i in 0..4 {
        t[i + 1] += t[i] >> 51;
        t[i] &= MASK;
    }
    t[4] &= MASK;
    let mut out = [0u8; 32];
    let v = [
        t[0] | (t[1] << 51),
        (t[1] >> 13) | (t[2] << 38),
        (t[2] >> 26) | (t[3] << 25),
        (t[3] >> 39) | (t[4] << 12),
    ];
    for i in 0..4 {
        out[i * 8..i * 8 + 8].copy_from_slice(&v[i].to_le_bytes());
    }
    out
}

pub(super) fn cswap(swap: u64, a: &mut Fe, b: &mut Fe) {
    let mask = 0u64.wrapping_sub(swap);
    for i in 0..5 {
        let t = mask & (a[i] ^ b[i]);
        a[i] ^= t;
        b[i] ^= t;
    }
}

/// Skaler çarpım: `scalar` · `u` (u-koordinatı)
pub fn x25519(scalar: &[u8; 32], u: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let x1 = load(u);
    let mut x2: Fe = [1, 0, 0, 0, 0];
    let mut z2: Fe = [0; 5];
    let mut x3 = x1;
    let mut z3: Fe = [1, 0, 0, 0, 0];
    let mut swap = 0u64;
    for t in (0..255).rev() {
        let bit = ((k[t / 8] >> (t % 8)) & 1) as u64;
        swap ^= bit;
        cswap(swap, &mut x2, &mut x3);
        cswap(swap, &mut z2, &mut z3);
        swap = bit;
        let a = carry(add(&x2, &z2));
        let aa = sq(&a);
        let b = sub(&x2, &z2);
        let bb = sq(&b);
        let e = sub(&aa, &bb);
        let c = carry(add(&x3, &z3));
        let d = sub(&x3, &z3);
        let da = mul(&d, &a);
        let cb = mul(&c, &b);
        x3 = sq(&carry(add(&da, &cb)));
        z3 = mul(&x1, &sq(&sub(&da, &cb)));
        x2 = mul(&aa, &bb);
        z2 = mul(&e, &carry(add(&aa, &mul_small(&e, 121665))));
    }
    cswap(swap, &mut x2, &mut x3);
    cswap(swap, &mut z2, &mut z3);
    store(&mul(&x2, &invert(&z2)))
}

/// Taban nokta (u = 9) ile çarpım: açık anahtar
pub fn public_key(secret: &[u8; 32]) -> [u8; 32] {
    let mut nine = [0u8; 32];
    nine[0] = 9;
    x25519(secret, &nine)
}
