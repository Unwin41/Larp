//! Stil ve yerleşimin gereksindiği küçük sayı işlevleri (`core`'da olmayanlar).

pub fn floor(x: f32) -> f32 {
    if !(-8.0e6..8.0e6).contains(&x) {
        return x;
    }
    let i = x as i32 as f32;
    if i > x { i - 1.0 } else { i }
}

pub fn ceil(x: f32) -> f32 {
    -floor(-x)
}

pub fn round(x: f32) -> f32 {
    floor(x + 0.5)
}

/// NaN'ı `lo` yapan sınırlama
pub fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    if x > lo { if x < hi { x } else { hi } } else { lo }
}

/// Her zaman 0..m arası kalan
pub fn rem(x: f32, m: f32) -> f32 {
    let r = x % m;
    if r < 0.0 { r + m } else { r }
}

pub fn sin(x: f32) -> f32 {
    const PI: f32 = core::f32::consts::PI;
    let mut x = rem(x + PI, 2.0 * PI) - PI;
    if x > PI / 2.0 {
        x = PI - x;
    } else if x < -PI / 2.0 {
        x = -PI - x;
    }
    let q = x * x;
    x * (1.0 - q / 6.0 * (1.0 - q / 20.0 * (1.0 - q / 42.0 * (1.0 - q / 72.0))))
}

pub fn cos(x: f32) -> f32 {
    sin(x + core::f32::consts::FRAC_PI_2)
}

pub fn sqrt(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    for _ in 0..4 {
        y = 0.5 * (y + x / y);
    }
    y
}

/// x > 0 için x^p
pub fn pow(x: f32, p: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    // log2: üs + kesir serisi
    let bits = x.to_bits();
    let mut e = (bits >> 23) as i32 - 127;
    let mut m = f32::from_bits(bits & 0x7f_ffff | 0x3f80_0000);
    if m > core::f32::consts::SQRT_2 {
        m *= 0.5;
        e += 1;
    }
    let t = (m - 1.0) / (m + 1.0);
    let q = t * t;
    let log = e as f32 + t * (2.0 + q * (2.0 / 3.0 + q * (2.0 / 5.0 + q * (2.0 / 7.0 + q * 2.0 / 9.0)))) * core::f32::consts::LOG2_E;
    let y = clamp(log * p, -126.0, 127.0);
    let i = floor(y);
    let f = (y - i) * core::f32::consts::LN_2;
    let ef = 1.0 + f * (1.0 + f / 2.0 * (1.0 + f / 3.0 * (1.0 + f / 4.0 * (1.0 + f / 5.0 * (1.0 + f / 6.0)))));
    ef * f32::from_bits(((i as i32 + 127) as u32) << 23)
}

/// CSS sayısı; sonsuz ve NaN kabul edilmez
pub fn parse(s: &str) -> Option<f32> {
    let s = s.trim();
    if !s.bytes().next().is_some_and(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+')) {
        return None;
    }
    s.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| clamp(v, -1.0e7, 1.0e7))
}
