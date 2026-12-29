//! PDF'in standart şifrelemesi: RC4 ve AES (sürüm 2–6). Anahtar, boş ya da
//! verilen parola ile türetilir; kullanıcı ve sahip parolaları denenir.

use alloc::rc::Rc;
use alloc::vec::Vec;

use larp::crypto::sha2::{Hash, Sha256, Sha384, Sha512};

use super::object::{Dict, Fail, File, Obj, Stream};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    Plain,
    Rc4,
    Aes128,
    Aes256,
}

pub struct Crypt {
    key: Vec<u8>,
    strings: Way,
    streams: Way,
    /// Şifre sözlüğünün nesne numarası (kendisi şifreli değildir)
    pub own: u32,
    plain_meta: bool,
}

const PAD: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08, 0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64,
    0x53, 0x69, 0x7A,
];

impl Crypt {
    pub fn new(f: &File, d: &Dict, id: &[u8], password: &[u8], own: u32) -> Result<Crypt, Fail> {
        if !f.of(d, "Filter").is_name("Standard") {
            return Err(Fail::Locked);
        }
        let int = |k: &str| f.of(d, k).int();
        let v = int("V").unwrap_or(0);
        let r = int("R").unwrap_or(0);
        let (o, u) = (f.of(d, "O"), f.of(d, "U"));
        let (o, u) = (o.str().unwrap_or(&[]), u.str().unwrap_or(&[]));
        let p = int("P").unwrap_or(0) as u32;
        let meta = f.of(d, "EncryptMetadata").bool().unwrap_or(true);
        let mut bits = int("Length").unwrap_or(40);
        if bits < 40 {
            bits *= 8;
        }
        let (mut strings, mut streams) = (Way::Rc4, Way::Rc4);
        match v {
            1 => bits = 40,
            2 | 3 => {}
            4 | 5 => {
                let cf = f.of(d, "CF");
                let way = |k: &str| {
                    let n = f.of(d, k);
                    let c = cf.dict().map(|c| f.of(c, n.name().unwrap_or("Identity")));
                    match c.as_ref().and_then(|c| c.dict()).map(|c| f.of(c, "CFM")) {
                        Some(m) if m.is_name("V2") => Way::Rc4,
                        Some(m) if m.is_name("AESV2") => Way::Aes128,
                        Some(m) if m.is_name("AESV3") => Way::Aes256,
                        _ => Way::Plain,
                    }
                };
                (strings, streams) = (way("StrF"), way("StmF"));
                if v == 4 {
                    // Anahtar boyu süzgecin kendisindedir; kimi bayt kimi bit yazar
                    let c = cf.dict().map(|c| f.of(c, f.of(d, "StmF").name().unwrap_or("")));
                    let own = c.as_ref().and_then(|c| c.dict()).filter(|_| streams == Way::Rc4).and_then(|c| f.of(c, "Length").int());
                    bits = own.map_or(128, |n| if n < 40 { n * 8 } else { n });
                }
            }
            _ => return Err(Fail::Locked),
        }
        let key = if v >= 4 && (strings, streams) == (Way::Plain, Way::Plain) {
            // Yalnızca ekler şifreli: sayfalar parolasız okunur
            Vec::new()
        } else if v == 5 {
            new_key(f, d, o, u, r, password).ok_or(Fail::Password)?
        } else {
            let n = if r == 2 { 5 } else { (bits / 8).clamp(5, 16) as usize };
            old_key(password, o, u, p, id, r, n, meta).ok_or(Fail::Password)?
        };
        Ok(Crypt { key, strings, streams, own, plain_meta: !meta })
    }

    fn open(&self, way: Way, id: (u32, u16), d: &[u8]) -> Vec<u8> {
        if way == Way::Plain {
            return d.to_vec();
        }
        if way == Way::Aes256 {
            return aes_cbc(&self.key, d);
        }
        let mut k = self.key.clone();
        k.extend_from_slice(&id.0.to_le_bytes()[..3]);
        k.extend_from_slice(&id.1.to_le_bytes());
        if way == Way::Aes128 {
            k.extend_from_slice(b"sAlT");
        }
        let h = md5(&k);
        let h = &h[..(self.key.len() + 5).min(16)];
        if way == Way::Aes128 { aes_cbc(h, d) } else { rc4(h, d) }
    }

    /// Nesnenin içindeki yazıları çözer.
    pub fn object(&self, o: &Obj, id: (u32, u16)) -> Obj {
        match o {
            Obj::Str(s) => Obj::Str(self.open(self.strings, id, s).into()),
            Obj::Arr(a) => Obj::Arr(Rc::new(a.iter().map(|v| self.object(v, id)).collect())),
            Obj::Dict(d) => Obj::Dict(Rc::new(Dict(d.0.iter().map(|(k, v)| (k.clone(), self.object(v, id))).collect()))),
            o => o.clone(),
        }
    }

    pub fn stream(&self, f: &File, s: &Stream, d: &[u8]) -> Vec<u8> {
        if self.plain_meta && s.dict.get("Type").is_name("Metadata") {
            return d.to_vec();
        }
        // `Crypt` süzgeci bu akış için başka bir yol seçebilir (çoğu kez Identity)
        let filter = f.of(&s.dict, "Filter");
        let first = filter.arr().first().map(|o| f.get(o)).unwrap_or(filter);
        if first.is_name("Crypt") {
            let p = f.of(&s.dict, "DecodeParms");
            let p = p.arr().first().map(|o| f.get(o)).unwrap_or(p);
            if p.dict().is_none_or(|p| p.get("Name").name().unwrap_or("Identity") == "Identity") {
                return d.to_vec();
            }
        }
        self.open(self.streams, s.id, d)
    }
}

#[allow(clippy::too_many_arguments)]
fn old_key(password: &[u8], o: &[u8], u: &[u8], p: u32, id: &[u8], r: i64, n: usize, meta: bool) -> Option<Vec<u8>> {
    let padded = |w: &[u8]| -> Vec<u8> { w.iter().chain(PAD.iter()).take(32).copied().collect() };
    let o = o.get(..32)?;
    let user = |w: &[u8]| -> Option<Vec<u8>> {
        let mut m = padded(w);
        m.extend_from_slice(o);
        m.extend_from_slice(&p.to_le_bytes());
        m.extend_from_slice(id);
        if r >= 4 && !meta {
            m.extend_from_slice(&[0xff; 4]);
        }
        let mut h = md5(&m);
        if r >= 3 {
            for _ in 0..50 {
                h = md5(&h[..n]);
            }
        }
        let key = h[..n].to_vec();
        // Doğrulama
        let ok = if r == 2 {
            u.starts_with(&rc4(&key, &PAD))
        } else {
            let mut m = PAD.to_vec();
            m.extend_from_slice(id);
            let mut x = md5(&m).to_vec();
            for i in 0..20u8 {
                let k: Vec<u8> = key.iter().map(|b| b ^ i).collect();
                x = rc4(&k, &x);
            }
            u.starts_with(&x)
        };
        ok.then_some(key)
    };
    if let Some(k) = user(password) {
        return Some(k);
    }
    // Sahip parolası kullanıcınınkini verir
    let mut h = md5(&padded(password));
    if r >= 3 {
        for _ in 0..50 {
            h = md5(&h);
        }
    }
    let mut w = o.to_vec();
    for i in (0..if r >= 3 { 20u8 } else { 1 }).rev() {
        let k: Vec<u8> = h[..n].iter().map(|b| b ^ i).collect();
        w = rc4(&k, &w);
    }
    user(&w)
}

fn new_key(f: &File, d: &Dict, o: &[u8], u: &[u8], r: i64, password: &[u8]) -> Option<Vec<u8>> {
    let w = &password[..password.len().min(127)];
    let (o, u) = (o.get(..48)?, u.get(..48)?);
    let hash = |salt: &[u8], extra: &[u8]| if r >= 6 { hard(w, salt, extra) } else { larp::crypto::sha2::sha256(&[w, salt, extra].concat()).to_vec() };
    let (seed, wrapped) = if hash(&u[32..40], &[]) == u[..32] {
        (hash(&u[40..48], &[]), f.of(d, "UE"))
    } else if hash(&o[32..40], u) == o[..32] {
        (hash(&o[40..48], u), f.of(d, "OE"))
    } else {
        return None;
    };
    let wrapped = wrapped.str()?.get(..32)?.to_vec();
    let mut out = Vec::new();
    let aes = Aes::new(&seed);
    let mut prev = [0u8; 16];
    for b in wrapped.chunks(16) {
        let c: [u8; 16] = b.try_into().ok()?;
        let mut x = c;
        aes.open(&mut x);
        out.extend(x.iter().zip(prev).map(|(a, b)| a ^ b));
        prev = c;
    }
    Some(out)
}

/// Sürüm 6'nın yavaşlatılmış özeti (ISO 32000-2, 2.B)
fn hard(password: &[u8], salt: &[u8], extra: &[u8]) -> Vec<u8> {
    let mut k = Sha256::digest(&[password, salt, extra].concat());
    let mut i = 0;
    loop {
        let one = [password, &k, extra].concat();
        let mut e = one.repeat(64);
        let aes = Aes::new(&k[..16]);
        let mut prev: [u8; 16] = k[16..32].try_into().unwrap();
        for b in e.chunks_exact_mut(16) {
            for (x, p) in b.iter_mut().zip(prev) {
                *x ^= p;
            }
            prev = (&*b).try_into().unwrap();
            aes.seal(&mut prev);
            b.copy_from_slice(&prev);
        }
        k = match e[..16].iter().map(|b| *b as u32).sum::<u32>() % 3 {
            0 => Sha256::digest(&e),
            1 => Sha384::digest(&e),
            _ => Sha512::digest(&e),
        };
        i += 1;
        if i >= 64 && *e.last().unwrap() as u32 <= i - 32 {
            break;
        }
    }
    k.truncate(32);
    k
}

// ─────────────────────────────── İlkeller ───────────────────────────────

pub fn md5(d: &[u8]) -> [u8; 16] {
    const S: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut m = d.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 {
        m.push(0);
    }
    m.extend_from_slice(&((d.len() as u64) * 8).to_le_bytes());
    let mut h = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let k: Vec<u32> = (0..64).map(|i| (libm::fabs(libm::sin((i + 1) as f64)) * 4294967296.0) as u32).collect();
    for b in m.chunks_exact(64) {
        let w: Vec<u32> = b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => (b & c | !b & d, i),
                1 => (d & b | !d & c, (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), 7 * i % 16),
            };
            let t = a.wrapping_add(f).wrapping_add(k[i]).wrapping_add(w[g]).rotate_left(S[i / 16][i % 4]);
            (a, d, c, b) = (d, c, b, b.wrapping_add(t));
        }
        h = [h[0].wrapping_add(a), h[1].wrapping_add(b), h[2].wrapping_add(c), h[3].wrapping_add(d)];
    }
    let mut out = [0; 16];
    for (o, v) in out.chunks_exact_mut(4).zip(h) {
        o.copy_from_slice(&v.to_le_bytes());
    }
    out
}

fn rc4(key: &[u8], d: &[u8]) -> Vec<u8> {
    let mut s: Vec<u8> = (0..=255).collect();
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, j as usize);
    }
    let (mut i, mut j) = (0u8, 0u8);
    d.iter()
        .map(|b| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(s[i as usize]);
            s.swap(i as usize, j as usize);
            b ^ s[s[i as usize].wrapping_add(s[j as usize]) as usize]
        })
        .collect()
}

/// Tablolu AES. Dosyanın kendi anahtarıyla çalışır; saklanacak bir sırrı
/// olmadığından hız, sabit zamana yeğlenir.
struct Aes {
    keys: Vec<[u8; 16]>,
    sbox: [u8; 256],
    back: [u8; 256],
}

fn mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0;
    while b != 0 {
        if b & 1 != 0 {
            p ^= a;
        }
        a = a << 1 ^ if a & 0x80 != 0 { 0x1b } else { 0 };
        b >>= 1;
    }
    p
}

impl Aes {
    fn new(key: &[u8]) -> Aes {
        let (mut sbox, mut back) = ([0u8; 256], [0u8; 256]);
        let (mut p, mut q) = (1u8, 1u8);
        loop {
            p ^= p << 1 ^ if p & 0x80 != 0 { 0x1b } else { 0 };
            q ^= q << 1;
            q ^= q << 2;
            q ^= q << 4;
            if q & 0x80 != 0 {
                q ^= 9;
            }
            let v = q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4) ^ 0x63;
            sbox[p as usize] = v;
            if p == 1 {
                break;
            }
        }
        sbox[0] = 0x63;
        for (i, v) in sbox.iter().enumerate() {
            back[*v as usize] = i as u8;
        }
        let nk = key.len() / 4;
        let mut w: Vec<[u8; 4]> = key.chunks_exact(4).map(|c| c.try_into().unwrap()).collect();
        let mut rcon = 1;
        for i in nk..4 * (nk + 7) {
            let mut t = w[i - 1];
            if i % nk == 0 {
                t = [sbox[t[1] as usize] ^ rcon, sbox[t[2] as usize], sbox[t[3] as usize], sbox[t[0] as usize]];
                rcon = mul(rcon, 2);
            } else if nk > 6 && i % nk == 4 {
                t = t.map(|b| sbox[b as usize]);
            }
            for (x, y) in t.iter_mut().zip(w[i - nk]) {
                *x ^= y;
            }
            w.push(t);
        }
        let keys = w.chunks_exact(4).map(|c| c.concat().try_into().unwrap()).collect();
        Aes { keys, sbox, back }
    }

    fn seal(&self, b: &mut [u8; 16]) {
        let last = self.keys.len() - 1;
        for (r, k) in self.keys.iter().enumerate() {
            if r > 0 {
                let mut t = [0; 16];
                for (i, x) in t.iter_mut().enumerate() {
                    *x = self.sbox[b[(i + (i % 4) * 4) % 16] as usize];
                }
                if r < last {
                    for c in t.chunks_exact_mut(4) {
                        let a: [u8; 4] = (&*c).try_into().unwrap();
                        let all = a[0] ^ a[1] ^ a[2] ^ a[3];
                        for i in 0..4 {
                            c[i] = a[i] ^ all ^ mul(a[i] ^ a[(i + 1) % 4], 2);
                        }
                    }
                }
                *b = t;
            }
            for (x, y) in b.iter_mut().zip(k) {
                *x ^= y;
            }
        }
    }

    fn open(&self, b: &mut [u8; 16]) {
        let last = self.keys.len() - 1;
        for (r, k) in self.keys.iter().enumerate().rev() {
            if r < last {
                let mut t = [0; 16];
                for (i, x) in b.iter().enumerate() {
                    t[(i + (i % 4) * 4) % 16] = self.back[*x as usize];
                }
                *b = t;
            }
            for (x, y) in b.iter_mut().zip(k) {
                *x ^= y;
            }
            if r < last && r > 0 {
                for c in b.chunks_exact_mut(4) {
                    let a: [u8; 4] = (&*c).try_into().unwrap();
                    // Ters karıştırma = ön düzeltme + ileri karıştırma
                    let (u, v) = (mul(a[0] ^ a[2], 4), mul(a[1] ^ a[3], 4));
                    let a = [a[0] ^ u, a[1] ^ v, a[2] ^ u, a[3] ^ v];
                    let all = a[0] ^ a[1] ^ a[2] ^ a[3];
                    for i in 0..4 {
                        c[i] = a[i] ^ all ^ mul(a[i] ^ a[(i + 1) % 4], 2);
                    }
                }
            }
        }
    }
}

/// Başında IV olan CBC; dolgu atılır.
fn aes_cbc(key: &[u8], d: &[u8]) -> Vec<u8> {
    if d.len() < 32 {
        return Vec::new();
    }
    let aes = Aes::new(key);
    let mut out = Vec::with_capacity(d.len());
    for i in 1..d.len() / 16 {
        let mut b: [u8; 16] = d[i * 16..i * 16 + 16].try_into().unwrap();
        aes.open(&mut b);
        out.extend(b.iter().zip(&d[i * 16 - 16..]).map(|(a, b)| a ^ b));
    }
    if let Some(&n @ 1..=16) = out.last() {
        out.truncate(out.len() - n as usize);
    }
    out
}
