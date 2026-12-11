//! X25519 Diffie-Hellman (RFC 7748). Alan öğeleri 51 bitlik 5 parça.

type Fe = [u64; 5];
const MASK: u64 = (1 << 51) - 1;

fn load(b: &[u8; 32]) -> Fe {
    let r = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    [
        r(0) & MASK,
        (r(6) >> 3) & MASK,
        (r(12) >> 6) & MASK,
        (r(19) >> 1) & MASK,
        (r(24) >> 12) & MASK,
    ]
}

fn carry(mut f: Fe) -> Fe {
    for _ in 0..2 {
        let c0 = f[0] >> 51;
        f[0] &= MASK;
        f[1] += c0;
        let c1 = f[1] >> 51;
        f[1] &= MASK;
        f[2] += c1;
        let c2 = f[2] >> 51;
        f[2] &= MASK;
        f[3] += c2;
        let c3 = f[3] >> 51;
        f[3] &= MASK;
        f[4] += c3;
        let c4 = f[4] >> 51;
        f[4] &= MASK;
        f[0] += c4 * 19;
    }
    f
}

fn store(f: Fe) -> [u8; 32] {
    let mut f = carry(f);
    // Tam indirgeme: f - p >= 0 ise çıkar
    let mut q = (f[0] + 19) >> 51;
    q = (f[1] + q) >> 51;
    q = (f[2] + q) >> 51;
    q = (f[3] + q) >> 51;
    q = (f[4] + q) >> 51;
    f[0] += 19 * q;
    let c = f[0] >> 51;
    f[0] &= MASK;
    f[1] += c;
    let c = f[1] >> 51;
    f[1] &= MASK;
    f[2] += c;
    let c = f[2] >> 51;
    f[2] &= MASK;
    f[3] += c;
    let c = f[3] >> 51;
    f[3] &= MASK;
    f[4] += c;
    f[4] &= MASK;
    let mut out = [0u8; 32];
    let mut acc: u128 = 0;
    let mut bits = 0;
    let mut idx = 0;
    for limb in f {
        acc |= (limb as u128) << bits;
        bits += 51;
        while bits >= 8 && idx < 32 {
            out[idx] = acc as u8;
            acc >>= 8;
            bits -= 8;
            idx += 1;
        }
    }
    if idx < 32 {
        out[idx] = acc as u8;
    }
    out
}

fn add(a: Fe, b: Fe) -> Fe {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3], a[4] + b[4]]
}

fn sub(a: Fe, b: Fe) -> Fe {
    // 2p ekleyerek negatif olmayı önle
    carry([
        a[0] + 0xfffffffffffda - b[0],
        a[1] + 0xffffffffffffe - b[1],
        a[2] + 0xffffffffffffe - b[2],
        a[3] + 0xffffffffffffe - b[3],
        a[4] + 0xffffffffffffe - b[4],
    ])
}

fn mul(a: Fe, b: Fe) -> Fe {
    let m = |x: u64, y: u64| x as u128 * y as u128;
    let b1 = b[1] * 19;
    let b2 = b[2] * 19;
    let b3 = b[3] * 19;
    let b4 = b[4] * 19;
    let r0 = m(a[0], b[0]) + m(a[1], b4) + m(a[2], b3) + m(a[3], b2) + m(a[4], b1);
    let r1 = m(a[0], b[1]) + m(a[1], b[0]) + m(a[2], b4) + m(a[3], b3) + m(a[4], b2);
    let r2 = m(a[0], b[2]) + m(a[1], b[1]) + m(a[2], b[0]) + m(a[3], b4) + m(a[4], b3);
    let r3 = m(a[0], b[3]) + m(a[1], b[2]) + m(a[2], b[1]) + m(a[3], b[0]) + m(a[4], b4);
    let r4 = m(a[0], b[4]) + m(a[1], b[3]) + m(a[2], b[2]) + m(a[3], b[1]) + m(a[4], b[0]);
    reduce_wide([r0, r1, r2, r3, r4])
}

fn reduce_wide(r: [u128; 5]) -> Fe {
    let mask = MASK as u128;
    let mut c;
    let mut o = [0u64; 5];
    let r1 = r[1] + (r[0] >> 51);
    o[0] = (r[0] & mask) as u64;
    let r2 = r[2] + (r1 >> 51);
    o[1] = (r1 & mask) as u64;
    let r3 = r[3] + (r2 >> 51);
    o[2] = (r2 & mask) as u64;
    let r4 = r[4] + (r3 >> 51);
    o[3] = (r3 & mask) as u64;
    c = (r4 >> 51) as u64;
    o[4] = (r4 & mask) as u64;
    o[0] += c * 19;
    c = o[0] >> 51;
    o[0] &= MASK;
    o[1] += c;
    o
}

fn sq(a: Fe) -> Fe {
    mul(a, a)
}

fn mul_small(a: Fe, k: u64) -> Fe {
    let m = |x: u64| x as u128 * k as u128;
    reduce_wide([m(a[0]), m(a[1]), m(a[2]), m(a[3]), m(a[4])])
}

fn invert(z: Fe) -> Fe {
    // z^(p-2), p = 2^255 - 19
    let sqn = |mut x: Fe, n: usize| {
        for _ in 0..n {
            x = sq(x);
        }
        x
    };
    let z2 = sq(z);
    let z8 = sqn(z2, 2);
    let z9 = mul(z8, z);
    let z11 = mul(z9, z2);
    let z22 = sq(z11);
    let z_5_0 = mul(z22, z9);
    let z_10_0 = mul(sqn(z_5_0, 5), z_5_0);
    let z_20_0 = mul(sqn(z_10_0, 10), z_10_0);
    let z_40_0 = mul(sqn(z_20_0, 20), z_20_0);
    let z_50_0 = mul(sqn(z_40_0, 10), z_10_0);
    let z_100_0 = mul(sqn(z_50_0, 50), z_50_0);
    let z_200_0 = mul(sqn(z_100_0, 100), z_100_0);
    let z_250_0 = mul(sqn(z_200_0, 50), z_50_0);
    mul(sqn(z_250_0, 5), z11)
}

fn cswap(a: &mut Fe, b: &mut Fe, swap: u64) {
    let m = 0u64.wrapping_sub(swap);
    for i in 0..5 {
        let t = m & (a[i] ^ b[i]);
        a[i] ^= t;
        b[i] ^= t;
    }
}

/// Skaler çarpım: `scalar · u`
pub fn x25519(scalar: &[u8; 32], u: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
    let mut ub = *u;
    ub[31] &= 127;
    let x1 = load(&ub);
    let mut x2: Fe = [1, 0, 0, 0, 0];
    let mut z2: Fe = [0; 5];
    let mut x3 = x1;
    let mut z3: Fe = [1, 0, 0, 0, 0];
    let mut swap = 0u64;
    for t in (0..255).rev() {
        let kt = ((k[t / 8] >> (t % 8)) & 1) as u64;
        swap ^= kt;
        cswap(&mut x2, &mut x3, swap);
        cswap(&mut z2, &mut z3, swap);
        swap = kt;
        let a = carry(add(x2, z2));
        let aa = sq(a);
        let b = sub(x2, z2);
        let bb = sq(b);
        let e = sub(aa, bb);
        let c = carry(add(x3, z3));
        let d = sub(x3, z3);
        let da = mul(d, a);
        let cb = mul(c, b);
        x3 = sq(carry(add(da, cb)));
        z3 = mul(x1, sq(sub(da, cb)));
        x2 = mul(aa, bb);
        z2 = mul(e, carry(add(aa, mul_small(e, 121665))));
    }
    cswap(&mut x2, &mut x3, swap);
    cswap(&mut z2, &mut z3, swap);
    store(mul(x2, invert(z2)))
}

/// Gizli anahtardan açık anahtar (taban noktası 9)
pub fn public_key(secret: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519(secret, &base)
}
