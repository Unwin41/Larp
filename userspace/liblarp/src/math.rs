//! Kayan nokta yardımcıları (no_std'de `f64::sin` vb. yok).

use core::f64::consts::{LN_2, PI};

pub fn floor(v: f64) -> f64 {
    let t = v as i64 as f64;
    if t > v { t - 1.0 } else { t }
}

#[allow(unreachable_code)]
pub fn sqrt(v: f64) -> f64 {
    if v <= 0.0 {
        return 0.0;
    }
    // SSE2 varsa tek komut (sqrtsd), tam doğru yuvarlanmış sonuç
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    {
        use core::arch::x86_64::{_mm_cvtsd_f64, _mm_set_sd, _mm_sqrt_pd};
        // SAFETY: SSE2 derleme yapılandırmasında etkin.
        return unsafe { _mm_cvtsd_f64(_mm_sqrt_pd(_mm_set_sd(v))) };
    }
    // İyi bir başlangıç tahmini: üssü yarıya indir.
    let mut x = f64::from_bits((v.to_bits() >> 1) + (1023u64 << 51));
    for _ in 0..6 {
        x = 0.5 * (x + v / x);
    }
    x
}

/// Sinüs (radyan); [-π, π] aralığına indirgeyip Taylor serisi.
pub fn sin(x: f64) -> f64 {
    let mut x = x - 2.0 * PI * floor((x + PI) / (2.0 * PI));
    // [-π/2, π/2] aralığına katla
    if x > PI / 2.0 {
        x = PI - x;
    } else if x < -PI / 2.0 {
        x = -PI - x;
    }
    let x2 = x * x;
    let mut term = x;
    let mut sum = x;
    for n in 1..10 {
        term *= -x2 / ((2 * n) * (2 * n + 1)) as f64;
        sum += term;
    }
    sum
}

pub fn cos(x: f64) -> f64 {
    sin(x + PI / 2.0)
}

pub fn ln(x: f64) -> f64 {
    if x <= 0.0 {
        return f64::NAN;
    }
    let (mut m, mut k) = (x, 0i32);
    while m > 2.0 {
        m /= 2.0;
        k += 1;
    }
    while m < 1.0 {
        m *= 2.0;
        k -= 1;
    }
    let y = (m - 1.0) / (m + 1.0);
    let (mut s, mut t) = (0.0, y);
    for n in 0..40 {
        s += t / (2 * n + 1) as f64;
        t *= y * y;
    }
    2.0 * s + k as f64 * LN_2
}

pub fn exp(x: f64) -> f64 {
    // e^x = 2^k · e^r, |r| ≤ ln2/2
    let k = floor(x / LN_2 + 0.5);
    let r = x - k * LN_2;
    let (mut s, mut t) = (1.0, 1.0);
    for n in 1..20 {
        t *= r / n as f64;
        s += t;
    }
    let k = k as i64;
    if k > 1023 {
        return f64::INFINITY;
    }
    if k < -1022 {
        return 0.0;
    }
    s * f64::from_bits(((k + 1023) as u64) << 52)
}

pub fn powf(b: f64, e: f64) -> f64 {
    if e == floor(e) && e.abs() < 1e6 {
        let (mut r, mut base, mut n) = (1.0, b, e.abs() as u64);
        while n > 0 {
            if n & 1 == 1 {
                r *= base;
            }
            base *= base;
            n >>= 1;
        }
        return if e < 0.0 { 1.0 / r } else { r };
    }
    exp(e * ln(b))
}
