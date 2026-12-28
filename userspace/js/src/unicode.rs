//! Unicode düzgelemesi (NFC, NFD, NFKC, NFKD).
//!
//! `unicode.bin` değişken uzunluklu sayılardan üç tablodur: kanonik
//! ayrıştırmalar, uyumluluk ayrıştırmaları, birleşim sınıfı aralıkları.

use alloc::vec::Vec;

use crate::str::{JsStr, View};

/// Bir kez açılır (bkz. `Vm::unicode`)
static DATA: &[u8] = include_bytes!("unicode.bin");

pub struct Tables {
    /// (karakter, ilk, ikinci, geri birleşir mi)
    canon: Vec<(u32, u32, u32, bool)>,
    compat: Vec<(u32, Vec<u32>)>,
    class: Vec<(u32, u32, u8)>,
}

pub fn load() -> Tables {
    let mut at = 0;
    let mut num = || {
        let (mut x, mut s) = (0u32, 0);
        loop {
            let b = DATA[at];
            at += 1;
            x |= (b as u32 & 127) << s;
            s += 7;
            if b < 128 {
                return x;
            }
        }
    };
    let mut c = 0;
    let canon = (0..num())
        .map(|_| {
            c += num();
            let k = num();
            (c, num(), if k > 1 { num() } else { 0 }, k & 1 == 1)
        })
        .collect();
    c = 0;
    let compat = (0..num())
        .map(|_| {
            c += num();
            (c, (0..num()).map(|_| num()).collect())
        })
        .collect();
    c = 0;
    let class = (0..num())
        .map(|_| {
            c += num();
            (c, c + num(), num() as u8)
        })
        .collect();
    Tables { canon, compat, class }
}

impl Tables {
    fn ccc(&self, c: u32) -> u8 {
        let i = self.class.partition_point(|r| r.1 < c);
        self.class.get(i).filter(|r| r.0 <= c).map_or(0, |r| r.2)
    }

    fn split(&self, c: u32, compat: bool, out: &mut Vec<u32>) {
        if (0xAC00..0xD7A4).contains(&c) {
            let s = c - 0xAC00;
            out.extend([0x1100 + s / 588, 0x1161 + s % 588 / 28]);
            if s % 28 > 0 {
                out.push(0x11A7 + s % 28);
            }
        } else if let Ok(i) = self.canon.binary_search_by_key(&c, |e| e.0) {
            let (_, a, b, _) = self.canon[i];
            self.split(a, compat, out);
            if b != 0 {
                self.split(b, compat, out);
            }
        } else if compat && let Ok(i) = self.compat.binary_search_by_key(&c, |e| e.0) {
            self.compat[i].1.iter().for_each(|&c| self.split(c, compat, out));
        } else {
            out.push(c);
        }
    }

    fn join(&self, a: u32, b: u32) -> Option<u32> {
        if (0x1100..0x1113).contains(&a) && (0x1161..0x1176).contains(&b) {
            return Some(0xAC00 + ((a - 0x1100) * 21 + b - 0x1161) * 28);
        }
        if (0xAC00..0xD7A4).contains(&a) && (a - 0xAC00).is_multiple_of(28) && (0x11A8..0x11C3).contains(&b) {
            return Some(a + b - 0x11A7);
        }
        self.canon.iter().find(|e| e.3 && e.1 == a && e.2 == b).map(|e| e.0)
    }
}

pub fn normalize(t: &Tables, s: &JsStr, compat: bool, compose: bool) -> JsStr {
    let v = s.view();
    // Hepsi ASCII ise (ya da Latin-1 zaten birleşikse) iş yoktur
    if let View::L(b) = v
        && (b.is_ascii() || compose && !compat)
    {
        return s.clone();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let (c, n) = v.code_point(i);
        i += n;
        t.split(c, compat, &mut out);
    }
    // Birleşen işaretler sınıflarına göre sıralanır
    let mut i = 0;
    while i < out.len() {
        let n = out[i..].iter().take_while(|&&c| t.ccc(c) != 0).count();
        out[i..i + n].sort_by_key(|&c| t.ccc(c));
        i += n.max(1);
    }
    if compose {
        let mut done: Vec<u32> = Vec::with_capacity(out.len());
        let (mut base, mut last) = (None, 0u8);
        for c in out {
            let k = t.ccc(c);
            if let Some(b) = base
                && (last == 0 && done.len() == b + 1 || last != 0 && last < k)
                && let Some(x) = t.join(done[b], c)
            {
                done[b] = x;
                continue;
            }
            if k == 0 {
                base = Some(done.len());
            }
            last = k;
            done.push(c);
        }
        out = done;
    }
    let mut u = Vec::with_capacity(out.len());
    out.into_iter().for_each(|c| crate::lexer::push_cp(&mut u, c));
    JsStr::units(u)
}
