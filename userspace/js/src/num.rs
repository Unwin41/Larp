//! Sayı ↔ metin dönüşümleri.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::str::{JsStr, View};

/// En kısa onluk basamaklar ve üs: değer = 0.d1d2… × 10^e
fn digits(x: f64) -> (Vec<u8>, i32) {
    let s = format!("{x:e}");
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    (m.bytes().filter(u8::is_ascii_digit).collect(), e.parse::<i32>().unwrap_or(0) + 1)
}

pub fn to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_string();
    }
    if x == 0.0 {
        return "0".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if x == x as i64 as f64 && x.abs() < 1e15 {
        return format!("{}", x as i64);
    }
    let mut out = String::new();
    if x < 0.0 {
        out.push('-');
    }
    let (d, n) = digits(x.abs());
    let k = d.len() as i32;
    let ds = core::str::from_utf8(&d).unwrap_or_default();
    if k <= n && n <= 21 {
        out.push_str(ds);
        (k..n).for_each(|_| out.push('0'));
    } else if 0 < n && n <= 21 {
        out.push_str(&ds[..n as usize]);
        out.push('.');
        out.push_str(&ds[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        (n..0).for_each(|_| out.push('0'));
        out.push_str(ds);
    } else {
        out.push_str(&exp_form(ds, n - 1));
    }
    out
}

fn exp_form(ds: &str, e: i32) -> String {
    let frac = if ds.len() > 1 { format!(".{}", &ds[1..]) } else { String::new() };
    format!("{}{frac}e{}{}", &ds[..1], if e < 0 { '-' } else { '+' }, e.abs())
}

pub fn to_js(x: f64) -> JsStr {
    to_string(x).into()
}

/// `x`in (≥ 0) virgülden sonra `f` basamağa yuvarlanmış yazımı; tam ortadaysa yukarı
fn fixed(x: f64, f: usize) -> String {
    // Çift duyarlıklı bir sayının tam onluk açılımı sonludur; tam ortada
    // olup olmadığı fazladan basamaklarla kesin anlaşılır.
    let long = format!("{:.1$}", x, f + 1080);
    let dot = long.find('.').unwrap_or(long.len());
    let cut = dot + 1 + f;
    let up = long.as_bytes().get(cut).is_some_and(|&c| c >= b'5');
    let mut b: Vec<u8> = long.as_bytes()[..cut].to_vec();
    if f == 0 {
        b.pop();
    }
    if up {
        let mut i = b.len();
        loop {
            if i == 0 {
                b.insert(0, b'1');
                break;
            }
            i -= 1;
            match b[i] {
                b'.' => {}
                b'9' => b[i] = b'0',
                _ => {
                    b[i] += 1;
                    break;
                }
            }
        }
    }
    String::from_utf8(b).unwrap_or_default()
}

pub fn to_fixed(x: f64, f: usize) -> String {
    if !x.is_finite() || x.abs() >= 1e21 {
        return to_string(x);
    }
    let s = fixed(x.abs(), f);
    if x < 0.0 { format!("-{s}") } else { s }
}

/// `p` anlamlı basamak ve üs (d.ddd × 10^e), ortada yukarı
fn precise(x: f64, p: usize) -> (String, i32) {
    let long = format!("{x:.1100e}");
    let (m, e) = long.split_once('e').unwrap_or((&long, "0"));
    let mut e: i32 = e.parse().unwrap_or(0);
    let all: Vec<u8> = m.bytes().filter(u8::is_ascii_digit).collect();
    let mut d = all[..p].to_vec();
    if all[p] >= b'5' {
        let mut i = p;
        loop {
            if i == 0 {
                d.insert(0, b'1');
                d.pop();
                e += 1;
                break;
            }
            i -= 1;
            if d[i] == b'9' {
                d[i] = b'0';
            } else {
                d[i] += 1;
                break;
            }
        }
    }
    (String::from_utf8(d).unwrap_or_default(), e)
}

pub fn to_exponential(x: f64, f: Option<usize>) -> String {
    if !x.is_finite() {
        return to_string(x);
    }
    let neg = if x < 0.0 { "-" } else { "" };
    let (d, e) = match f {
        _ if x == 0.0 => ("0".repeat(f.unwrap_or(0) + 1), 0),
        Some(f) => precise(x.abs(), f + 1),
        None => {
            let (d, n) = digits(x.abs());
            (String::from_utf8(d).unwrap_or_default(), n - 1)
        }
    };
    format!("{neg}{}", exp_form(&d, e))
}

pub fn to_precision(x: f64, p: usize) -> String {
    if !x.is_finite() {
        return to_string(x);
    }
    let neg = if x < 0.0 { "-" } else { "" };
    let (d, e) = if x == 0.0 { ("0".repeat(p), 0) } else { precise(x.abs(), p) };
    if e < -6 || e >= p as i32 {
        return format!("{neg}{}", exp_form(&d, e));
    }
    if e == p as i32 - 1 {
        return format!("{neg}{d}");
    }
    if e >= 0 {
        return format!("{neg}{}.{}", &d[..e as usize + 1], &d[e as usize + 1..]);
    }
    format!("{neg}0.{}{d}", "0".repeat((-e - 1) as usize))
}

pub fn to_radix(x: f64, r: u32) -> String {
    if !x.is_finite() || r == 10 {
        return to_string(x);
    }
    let digit = |d: u32| char::from_digit(d, r).unwrap_or('0');
    let neg = x < 0.0;
    let x = x.abs();
    let mut ip = libm::floor(x);
    let mut fp = x - ip;
    let mut a: Vec<char> = Vec::new();
    if ip == 0.0 {
        a.push('0');
    }
    while ip > 0.0 {
        let q = libm::floor(ip / r as f64);
        a.push(digit((ip - q * r as f64) as u32));
        ip = q;
    }
    if neg {
        a.push('-');
    }
    let mut s: String = a.into_iter().rev().collect();
    if fp > 0.0 {
        s.push('.');
        // En yakın çift sayıyı ayırt etmeye yetecek kadar basamak
        let mut delta = (0.5 * (f64::from_bits(x.to_bits() + 1) - x)).max(f64::from_bits(1));
        loop {
            fp *= r as f64;
            delta *= r as f64;
            let d = fp as u32;
            fp -= d as f64;
            if fp > 0.5 || (fp == 0.5 && d & 1 == 1) {
                if fp + delta > 1.0 {
                    // Yukarı yuvarla ve eldeyi taşı
                    let mut b: Vec<char> = s.chars().collect();
                    let mut up = d + 1;
                    loop {
                        if up < r {
                            b.push(digit(up));
                            break;
                        }
                        match b.pop() {
                            Some('.') | None => break,
                            Some(c) => up = c.to_digit(r).unwrap_or(0) + 1,
                        }
                    }
                    return b.into_iter().collect();
                }
            }
            s.push(digit(d));
            if fp < delta {
                break;
            }
        }
    }
    s
}

pub fn is_space(c: u16) -> bool {
    matches!(c, 9..=13 | 32 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF)
}

/// Baştaki ve sondaki boşluklar atılmış aralık
pub fn trim(v: View) -> (usize, usize) {
    let mut a = 0;
    let mut b = v.len();
    while a < b && is_space(v.at(a)) {
        a += 1;
    }
    while b > a && is_space(v.at(b - 1)) {
        b -= 1;
    }
    (a, b)
}

/// Taban `r` basamaklarını (alt çizgisiz) çift duyarlıklı sayıya çevirir
pub fn from_digits(d: impl Iterator<Item = u32>, r: u32) -> f64 {
    let d: Vec<u32> = d.collect();
    if r == 10 {
        let s: String = d.iter().filter_map(|&d| char::from_digit(d, 10)).collect();
        return s.parse().unwrap_or(f64::NAN);
    }
    if r.is_power_of_two() {
        // Doğru yuvarlama: ilk 53 bitten sonrası yapışkan bitle
        let bits = r.trailing_zeros();
        let mut m = 0u64;
        let mut e = 0i32;
        let mut sticky = false;
        for d in d {
            for b in (0..bits).rev() {
                let bit = d >> b & 1;
                if m < 1 << 62 {
                    m = m << 1 | bit as u64;
                } else {
                    e += 1;
                    sticky |= bit == 1;
                }
            }
        }
        return libm::ldexp((m | sticky as u64) as f64, e);
    }
    d.iter().fold(0.0, |a, &d| a * r as f64 + d as f64)
}

/// `Number(metin)`
pub fn parse(s: &JsStr) -> f64 {
    let v = s.view();
    let (a, b) = trim(v);
    if a == b {
        return 0.0;
    }
    let t: Vec<u8> = (a..b).map(|i| u8::try_from(v.at(i)).unwrap_or(b'?')).collect();
    if t[0] == b'0' && t.len() > 2 {
        let r = match t[1] | 32 {
            b'x' => 16,
            b'o' => 8,
            b'b' => 2,
            _ => 0,
        };
        if r != 0 {
            if !t[2..].iter().all(|&c| (c as char).is_digit(r)) {
                return f64::NAN;
            }
            return from_digits(t[2..].iter().filter_map(|&c| (c as char).to_digit(r)), r);
        }
    }
    match prefix(&t) {
        Some((x, n)) if n == t.len() => x,
        _ => f64::NAN,
    }
}

/// Metnin başındaki onluk sayı ve uzunluğu (`parseFloat`)
pub fn prefix(t: &[u8]) -> Option<(f64, usize)> {
    let mut i = 0;
    let neg = t.first() == Some(&b'-');
    if matches!(t.first(), Some(b'+' | b'-')) {
        i = 1;
    }
    if t[i..].starts_with(b"Infinity") {
        return Some((if neg { f64::NEG_INFINITY } else { f64::INFINITY }, i + 8));
    }
    let start = i;
    let run = |i: &mut usize| {
        let s = *i;
        while t.get(*i).is_some_and(u8::is_ascii_digit) {
            *i += 1;
        }
        *i - s
    };
    let mut n = run(&mut i);
    if t.get(i) == Some(&b'.') {
        let mut j = i + 1;
        let f = run(&mut j);
        if n + f == 0 {
            return None;
        }
        n += f;
        i = j;
    }
    if n == 0 {
        return None;
    }
    if t.get(i).is_some_and(|c| c | 32 == b'e') {
        let mut j = i + 1;
        if matches!(t.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if run(&mut j) > 0 {
            i = j;
        }
    }
    let x: f64 = core::str::from_utf8(&t[start..i]).ok()?.parse().ok()?;
    Some((if neg { -x } else { x }, i))
}

pub fn to_int32(x: f64) -> i32 {
    let i = x as i32;
    if i as f64 == x {
        return i;
    }
    if !x.is_finite() {
        return 0;
    }
    let m = libm::fmod(libm::trunc(x), 4294967296.0);
    (if m < 0.0 { m + 4294967296.0 } else { m }) as u32 as i32
}
