//! Sayı ↔ metin dönüşümleri: strtod/strtof ve printf için kayan nokta
//! biçimlendirme. Ondalık işlemler Rust çekirdeğinin tam (doğru yuvarlanan)
//! algoritmalarını kullanır.

use alloc::format;
use alloc::string::String;
use core::ffi::{c_char, c_int};

use larp_abi::errno::ERANGE;

use crate::util::set_errno;

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn starts_ci(s: &[u8], word: &[u8]) -> bool {
    s.len() >= word.len() && s[..word.len()].eq_ignore_ascii_case(word)
}

/// Onaltılık kayan nokta: `[0-9a-f]*[.[0-9a-f]*][p[+-]d+]` (önek atlanmış).
fn parse_hex(s: &[u8]) -> Option<(f64, usize, bool)> {
    let mut i = 0;
    let mut m: u64 = 0;
    let mut exp: i64 = 0;
    let mut sticky = false;
    let mut any = false;
    let mut nonzero = false;
    let mut seen_dot = false;
    while i < s.len() {
        let c = s[i];
        if c == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
            continue;
        }
        let Some(d) = (c as char).to_digit(16) else { break };
        any = true;
        nonzero |= d != 0;
        if m >> 60 == 0 {
            m = m << 4 | d as u64;
            if seen_dot {
                exp -= 4;
            }
        } else {
            sticky |= d != 0;
            if !seen_dot {
                exp += 4;
            }
        }
        i += 1;
    }
    if !any {
        return None;
    }
    if i < s.len() && (s[i] == b'p' || s[i] == b'P') {
        let mut j = i + 1;
        let neg = j < s.len() && s[j] == b'-';
        if j < s.len() && (s[j] == b'+' || s[j] == b'-') {
            j += 1;
        }
        let start = j;
        let mut e: i64 = 0;
        while j < s.len() && s[j].is_ascii_digit() {
            e = (e * 10 + (s[j] - b'0') as i64).min(1 << 40);
            j += 1;
        }
        if j > start {
            exp += if neg { -e } else { e };
            i = j;
        }
    }
    if m == 0 {
        return Some((0.0, i, false));
    }
    let lz = m.leading_zeros() as i64;
    let m = m << lz;
    let exp = exp - lz;
    // Değer = m · 2^exp, m ∈ [2^63, 2^64). Baştaki bitin üssü:
    let top = exp + 63;
    if top > 1023 {
        return Some((f64::INFINITY, i, true));
    }
    let keep = 53 - (-1022 - top).max(0);
    if keep < 0 {
        return Some((0.0, i, nonzero));
    }
    let drop = (64 - keep) as u32;
    let wide = m as u128;
    let mut q = (wide >> drop) as u64;
    let rem = wide & ((1u128 << drop) - 1);
    let half = 1u128 << (drop - 1);
    if rem > half || (rem == half && (sticky || q & 1 == 1)) {
        q += 1;
    }
    let v = libm::ldexp(q as f64, (exp + drop as i64) as i32);
    Some((v, i, v == 0.0 || v.is_infinite()))
}

/// C `strtod` kuralları: (değer, tüketilen bayt, aralık hatası)
pub fn parse_double(s: &[u8]) -> (f64, usize, bool) {
    let mut i = 0;
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        neg = s[i] == b'-';
        i += 1;
    }
    let sign = |v: f64| if neg { -v } else { v };
    let rest = &s[i..];
    if starts_ci(rest, b"infinity") {
        return (sign(f64::INFINITY), i + 8, false);
    }
    if starts_ci(rest, b"inf") {
        return (sign(f64::INFINITY), i + 3, false);
    }
    if starts_ci(rest, b"nan") {
        let mut j = 3;
        if rest.get(3) == Some(&b'(') {
            let mut k = 4;
            while k < rest.len() && (rest[k].is_ascii_alphanumeric() || rest[k] == b'_') {
                k += 1;
            }
            if rest.get(k) == Some(&b')') {
                j = k + 1;
            }
        }
        return (sign(f64::NAN), i + j, false);
    }
    if rest.len() >= 2 && rest[0] == b'0' && (rest[1] == b'x' || rest[1] == b'X') {
        if let Some((v, n, range)) = parse_hex(&rest[2..]) {
            return (sign(v), i + 2 + n, range);
        }
        // "0x" ardından geçerli rakam yoksa yalnızca "0" okunur.
        return (sign(0.0), i + 1, false);
    }
    // Ondalık: rakamlar [. rakamlar] [e [+-] rakamlar]
    let start = i;
    let mut j = i;
    let mut digits = 0;
    let mut nonzero = false;
    while j < s.len() && s[j].is_ascii_digit() {
        nonzero |= s[j] != b'0';
        j += 1;
        digits += 1;
    }
    if j < s.len() && s[j] == b'.' {
        j += 1;
        while j < s.len() && s[j].is_ascii_digit() {
            nonzero |= s[j] != b'0';
            j += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return (0.0, 0, false);
    }
    let mant_end = j;
    if j < s.len() && (s[j] == b'e' || s[j] == b'E') {
        let mut k = j + 1;
        if k < s.len() && (s[k] == b'+' || s[k] == b'-') {
            k += 1;
        }
        let es = k;
        while k < s.len() && s[k].is_ascii_digit() {
            k += 1;
        }
        if k > es {
            j = k;
        }
    }
    let text = &s[start..j];
    // Rust ".5" ve "5." biçimlerini kabul eder; yalnızca "e"den sonra çok
    // uzun üsleri sınırlamak gerekmez.
    let v = core::str::from_utf8(text)
        .ok()
        .and_then(|t| t.parse::<f64>().ok())
        .unwrap_or_else(|| {
            // Rust'ın kabul etmediği tek biçim: mantis "5." + üs ("5.e3")
            let mut t = String::from_utf8_lossy(&s[start..mant_end]).into_owned();
            t.push('0');
            t.push_str(core::str::from_utf8(&s[mant_end..j]).unwrap_or(""));
            t.parse::<f64>().unwrap_or(0.0)
        });
    let range = v.is_infinite() || (v == 0.0 && nonzero);
    (sign(v), j, range)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strtod(s: *const c_char, end: *mut *mut c_char) -> f64 {
    let b = unsafe { crate::util::bytes(s) };
    let (v, n, range) = parse_double(b);
    if !end.is_null() {
        unsafe { *end = s.add(n) as *mut c_char };
    }
    if range {
        set_errno(ERANGE);
    }
    v
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn strtof(s: *const c_char, end: *mut *mut c_char) -> f32 {
    let b = unsafe { crate::util::bytes(s) };
    let (v, n, range) = parse_double(b);
    if !end.is_null() {
        unsafe { *end = s.add(n) as *mut c_char };
    }
    // Ondalıktan doğrudan f32'ye (çift yuvarlamayı önlemek için yeniden ayrıştır)
    let f = core::str::from_utf8(&b[..n])
        .ok()
        .map(|t| t.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']))
        .filter(|t| !t.contains(['x', 'X', 'n', 'N', 'i', 'I']))
        .and_then(|t| t.parse::<f32>().ok())
        .unwrap_or(v as f32);
    if range || (f.is_infinite() && v.is_finite()) || (f == 0.0 && v != 0.0) {
        set_errno(ERANGE);
    }
    f
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn atof(s: *const c_char) -> f64 {
    unsafe { strtod(s, core::ptr::null_mut()) }
}

/// Rust `{:e}` çıktısını C biçimine çevirir: "1.5e3" → "1.5e+03"
fn c_exponent(s: &str) -> String {
    let (m, e) = s.split_once('e').unwrap_or((s, "0"));
    let (sign, digits) = match e.strip_prefix('-') {
        Some(d) => ('-', d),
        None => ('+', e),
    };
    if digits.len() < 2 {
        format!("{m}e{sign}0{digits}")
    } else {
        format!("{m}e{sign}{digits}")
    }
}

fn strip_zeros(s: &mut String) {
    let (m, e) = match s.find('e') {
        Some(i) => (String::from(&s[..i]), String::from(&s[i..])),
        None => (s.clone(), String::new()),
    };
    if !m.contains('.') {
        return;
    }
    let t = m.trim_end_matches('0').trim_end_matches('.');
    *s = format!("{t}{e}");
}

fn fmt_hex(v: f64, prec: i32, alt: bool) -> String {
    if v == 0.0 {
        let mut s = String::from("0x0");
        if prec > 0 {
            s.push('.');
            for _ in 0..prec {
                s.push('0');
            }
        } else if alt {
            s.push('.');
        }
        s.push_str("p+0");
        return s;
    }
    let bits = v.to_bits();
    let mut e = ((bits >> 52) & 0x7ff) as i32;
    let mut m = bits & ((1u64 << 52) - 1);
    if e == 0 {
        // Alt normal: baştaki 1 bitini 52. konuma getir.
        e = -1022;
        while m & (1 << 52) == 0 {
            m <<= 1;
            e -= 1;
        }
    } else {
        m |= 1 << 52;
        e -= 1023;
    }
    let mut digits = 13;
    if prec >= 0 && prec < 13 {
        let drop = 4 * (13 - prec) as u32;
        let rem = m & ((1u64 << drop) - 1);
        let half = 1u64 << (drop - 1);
        m >>= drop;
        if rem > half || (rem == half && m & 1 == 1) {
            m += 1;
        }
        if m >> (4 * prec as u32) >= 2 {
            m >>= 1;
            e += 1;
        }
        m <<= drop;
        digits = prec as usize;
    }
    let mut frac = format!("{:013x}", m & ((1u64 << 52) - 1));
    frac.truncate(digits);
    if prec < 0 {
        while frac.ends_with('0') {
            frac.pop();
        }
    }
    if prec > 13 {
        for _ in 13..prec {
            frac.push('0');
        }
    }
    let mut s = String::from("0x1");
    if !frac.is_empty() || alt {
        s.push('.');
    }
    s.push_str(&frac);
    s.push_str(&format!("p{}{}", if e < 0 { '-' } else { '+' }, e.unsigned_abs()));
    s
}

/// printf için |v|'yi biçimlendirir (işaret ve dolgu C tarafında).
/// `conv`: e, f, g, a (küçük harf). Gereken uzunluğu döner; `cap` yetmezse
/// yazılmaz, çağıran daha büyük arabellekle yeniden çağırır.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __larp_fmt_fp(v: f64, conv: c_int, prec: c_int, alt: c_int, out: *mut u8, cap: usize) -> usize {
    let x = v.abs();
    let alt = alt != 0;
    let s: String = if x.is_nan() {
        String::from("nan")
    } else if x.is_infinite() {
        String::from("inf")
    } else {
        match conv as u8 {
            b'f' => {
                let p = if prec < 0 { 6 } else { prec as usize };
                let mut s = format!("{:.*}", p, x);
                if alt && p == 0 {
                    s.push('.');
                }
                s
            }
            b'e' => {
                let p = if prec < 0 { 6 } else { prec as usize };
                let mut s = c_exponent(&format!("{:.*e}", p, x));
                if alt && p == 0 {
                    s.insert(1, '.');
                }
                s
            }
            b'a' => fmt_hex(x, prec, alt),
            _ => {
                // %g
                let p = if prec < 0 {
                    6
                } else if prec == 0 {
                    1
                } else {
                    prec as usize
                };
                let e_form = format!("{:.*e}", p - 1, x);
                let xexp: i64 = e_form.split_once('e').and_then(|(_, e)| e.parse().ok()).unwrap_or(0);
                let mut s = if (xexp as i128) < p as i128 && xexp >= -4 {
                    format!("{:.*}", (p as i64 - 1 - xexp) as usize, x)
                } else {
                    c_exponent(&e_form)
                };
                if !alt {
                    strip_zeros(&mut s);
                } else if !s.contains('.') {
                    match s.find('e') {
                        Some(i) => s.insert(i, '.'),
                        None => s.push('.'),
                    }
                }
                s
            }
        }
    };
    if s.len() <= cap {
        unsafe { core::ptr::copy_nonoverlapping(s.as_ptr(), out, s.len()) };
    }
    s.len()
}
