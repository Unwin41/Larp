//! Parolalı SSH anahtarlarının anahtar türetmesi: OpenBSD'nin bcrypt_pbkdf'i
//! (Blowfish'in pahalı kurulumu ve SHA-512). Blowfish'in başlangıç tabloları
//! π'nin kesir bölümüdür; tablo taşımak yerine Machin formülüyle hesaplanır.

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::sha2::{Hash, Sha512};

/// P dizisi ve dört S kutusu: 18 + 4·256 sözcük
const WORDS: usize = 18 + 1024;

/// π'nin kesir bölümünün ilk `WORDS` sözcüğü (büyük uçlu)
fn pi() -> Vec<u32> {
    // Sabit noktalı sayılar: [tam, kesir…]; iki koruma sözcüğü
    let n = WORDS + 3;
    let div = |a: &mut [u32], d: u32| {
        let mut r = 0u64;
        for x in a.iter_mut() {
            let t = r << 32 | *x as u64;
            (*x, r) = ((t / d as u64) as u32, t % d as u64);
        }
    };
    let add = |a: &mut [u32], b: &[u32], minus: bool| {
        let mut c = 0i64;
        for (x, y) in a.iter_mut().zip(b).rev() {
            let t = *x as i64 + if minus { -(*y as i64) } else { *y as i64 } + c;
            (*x, c) = (t as u32, t >> 32);
        }
    };
    // π = 16·arctan(1/5) - 4·arctan(1/239)
    let mut sum = alloc::vec![0u32; n];
    for (k, d) in [(16u32, 5u32), (4, 239)] {
        let mut term = alloc::vec![0u32; n];
        term[0] = k;
        div(&mut term, d);
        let mut i = 0u32;
        while term.iter().any(|w| *w != 0) {
            let mut t = term.clone();
            div(&mut t, 2 * i + 1);
            add(&mut sum, &t, (i % 2 == 1) != (d == 239));
            div(&mut term, d * d);
            i += 1;
        }
    }
    sum[1..=WORDS].to_vec()
}

#[derive(Clone)]
struct Blowfish {
    p: [u32; 18],
    s: Box<[[u32; 256]; 4]>,
}

/// Anahtarı sözcük sözcük, başa sararak okur
fn word(d: &[u8], at: &mut usize) -> u32 {
    let mut w = 0;
    for _ in 0..4 {
        w = w << 8 | d[*at] as u32;
        *at = (*at + 1) % d.len();
    }
    w
}

impl Blowfish {
    fn new(pi: &[u32]) -> Blowfish {
        let mut b = Blowfish { p: pi[..18].try_into().unwrap(), s: Box::new([[0; 256]; 4]) };
        for (i, s) in b.s.iter_mut().enumerate() {
            s.copy_from_slice(&pi[18 + i * 256..][..256]);
        }
        b
    }

    fn encrypt(&self, mut l: u32, mut r: u32) -> (u32, u32) {
        for i in (0..16).step_by(2) {
            let f = |x: u32| (self.s[0][(x >> 24) as usize].wrapping_add(self.s[1][(x >> 16 & 255) as usize]) ^ self.s[2][(x >> 8 & 255) as usize]).wrapping_add(self.s[3][(x & 255) as usize]);
            l ^= self.p[i];
            r ^= f(l);
            r ^= self.p[i + 1];
            l ^= f(r);
        }
        (r ^ self.p[17], l ^ self.p[16])
    }

    /// Anahtar kurulumu; `salt` boşsa tuzsuz
    fn expand(&mut self, salt: &[u8], key: &[u8]) {
        let mut at = 0;
        for p in &mut self.p {
            *p ^= word(key, &mut at);
        }
        let (mut l, mut r, mut at) = (0, 0, 0);
        for i in 0..WORDS / 2 {
            if !salt.is_empty() {
                l ^= word(salt, &mut at);
                r ^= word(salt, &mut at);
            }
            (l, r) = self.encrypt(l, r);
            if i < 9 {
                (self.p[2 * i], self.p[2 * i + 1]) = (l, r);
            } else {
                let k = 2 * (i - 9);
                (self.s[k / 256][k % 256], self.s[k / 256][k % 256 + 1]) = (l, r);
            }
        }
    }
}

fn hash(start: &Blowfish, pass: &[u8], salt: &[u8]) -> [u8; 32] {
    let mut b = start.clone();
    b.expand(salt, pass);
    for _ in 0..64 {
        b.expand(&[], salt);
        b.expand(&[], pass);
    }
    let text = b"OxychromaticBlowfishSwatDynamite";
    let mut at = 0;
    let mut w: Vec<u32> = (0..8).map(|_| word(text, &mut at)).collect();
    for _ in 0..64 {
        for c in w.chunks_mut(2) {
            (c[0], c[1]) = b.encrypt(c[0], c[1]);
        }
    }
    let mut out = [0; 32];
    for (o, v) in out.chunks_mut(4).zip(&w) {
        o.copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// `len` baytlık anahtar türetir.
pub fn pbkdf(pass: &[u8], salt: &[u8], rounds: u32, len: usize) -> Vec<u8> {
    let start = Blowfish::new(&pi());
    let pass = Sha512::digest(pass);
    let stride = len.div_ceil(32).max(1);
    let amount = len.div_ceil(stride);
    let mut out = alloc::vec![0u8; len];
    for count in 1..=stride {
        let mut s = salt.to_vec();
        s.extend_from_slice(&(count as u32).to_be_bytes());
        let mut t = hash(&start, &pass, &Sha512::digest(&s));
        let mut sum = t;
        for _ in 1..rounds {
            t = hash(&start, &pass, &Sha512::digest(&t));
            sum.iter_mut().zip(&t).for_each(|(a, b)| *a ^= b);
        }
        // Blokların baytları çıktıya serpiştirilir
        for (i, b) in sum.iter().take(amount).enumerate() {
            if let Some(o) = out.get_mut(i * stride + count - 1) {
                *o = *b;
            }
        }
    }
    out
}
