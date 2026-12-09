//! FAT dizin girdisi ad işlemleri: 8.3 kısa adlar, uzun ad (LFN) sağlama
//! toplamı, büyük/küçük harf duyarsız karşılaştırma.
//!
//! Yalnızca `alloc` kullanır; ana makinede birim testleriyle de derlenir
//! (tools/hosttest).

use alloc::string::String;
use alloc::vec::Vec;

pub fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

pub fn lfn_checksum(sfn: &[u8; 11]) -> u8 {
    sfn.iter().fold(0u8, |sum, &c| {
        ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(c)
    })
}

pub fn sfn_to_string(e: &[u8]) -> String {
    let lower_base = e[12] & 0x08 != 0;
    let lower_ext = e[12] & 0x10 != 0;
    let conv = |b: &[u8], lower: bool| -> String {
        let mut s = String::new();
        for &c in b.iter() {
            if c == b' ' {
                break;
            }
            let c = if c == 0x05 { 0xE5 } else { c };
            let ch = if c < 0x80 { c as char } else { '_' };
            s.push(if lower { ch.to_ascii_lowercase() } else { ch });
        }
        s
    };
    let base = conv(&e[0..8], lower_base);
    let ext = conv(&e[8..11], lower_ext);
    if ext.is_empty() {
        base
    } else {
        alloc::format!("{base}.{ext}")
    }
}

pub const SFN_INVALID: &[u8] = b"\"*+,/:;<=>?[\\]|";

/// Ad doğrudan 8.3 biçiminde saklanabiliyorsa (kısa ad, küçük harf bayrakları) döner.
pub fn exact_short_name(name: &str) -> Option<([u8; 11], u8)> {
    if name == "." || name == ".." || !name.is_ascii() {
        return None;
    }
    let (base, ext) = match name.rfind('.') {
        Some(0) => return None,
        Some(i) => (&name[..i], &name[i + 1..]),
        None => (name, ""),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 || base.contains('.') {
        return None;
    }
    let ok = |s: &str| s.bytes().all(|c| c > 0x20 && !SFN_INVALID.contains(&c));
    if !ok(base) || !ok(ext) {
        return None;
    }
    // Karışık büyük/küçük harf uzun ad gerektirir.
    let case = |s: &str| -> Option<bool> {
        let up = s.bytes().any(|c| c.is_ascii_uppercase());
        let lo = s.bytes().any(|c| c.is_ascii_lowercase());
        if up && lo { None } else { Some(lo) }
    };
    let lower_base = case(base)?;
    let lower_ext = case(ext)?;
    let mut sfn = [b' '; 11];
    for (i, c) in base.bytes().enumerate() {
        sfn[i] = c.to_ascii_uppercase();
    }
    for (i, c) in ext.bytes().enumerate() {
        sfn[8 + i] = c.to_ascii_uppercase();
    }
    if sfn[0] == 0xE5 {
        sfn[0] = 0x05;
    }
    let flags = if lower_base { 0x08 } else { 0 } | if lower_ext { 0x10 } else { 0 };
    Some((sfn, flags))
}

/// Uzun ad için benzersiz bir "BASE~N.EXT" kısa adı üretir.
pub fn generate_short_name(name: &str, existing: &[[u8; 11]]) -> [u8; 11] {
    let clean = |s: &str, max: usize| -> Vec<u8> {
        s.chars()
            .filter(|&c| c != ' ' && c != '.')
            .map(|c| {
                let c = c.to_ascii_uppercase();
                if c.is_ascii() && c as u8 > 0x20 && !SFN_INVALID.contains(&(c as u8)) {
                    c as u8
                } else {
                    b'_'
                }
            })
            .take(max)
            .collect()
    };
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    };
    let base = clean(base, 8);
    let ext = clean(ext, 3);
    for n in 1..1_000_000u32 {
        let suffix = alloc::format!("~{n}");
        let keep = base.len().min(8 - suffix.len()).max(1.min(base.len()));
        let mut sfn = [b' '; 11];
        let mut i = 0;
        for &c in &base[..keep] {
            sfn[i] = c;
            i += 1;
        }
        if base.is_empty() {
            sfn[0] = b'_';
            i = 1;
        }
        for c in suffix.bytes() {
            if i < 8 {
                sfn[i] = c;
                i += 1;
            }
        }
        for (j, &c) in ext.iter().enumerate() {
            sfn[8 + j] = c;
        }
        if !existing.contains(&sfn) {
            return sfn;
        }
    }
    [b'_'; 11]
}
