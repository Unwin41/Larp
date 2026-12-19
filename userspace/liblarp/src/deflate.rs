//! DEFLATE (RFC 1951) sıkıştırma ve açma; gzip (RFC 1952) ve zlib (RFC 1950)
//! sarmalayıcıları, CRC-32 ve Adler-32.
//!
//! Açıcı üç blok türünü de destekler. Sıkıştırıcı LZ77 (karma zincirleri,
//! tembel eşleştirme) ve her blok için dinamik Huffman kodları kullanır;
//! kod uzunlukları 15 bitle sınırlanır. Yalnızca `core`/`alloc`.

use alloc::vec;
use alloc::vec::Vec;

// ───────────────────────────── Sağlama toplamları ─────────────────────────────

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb88320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC_TABLE: [u32; 256] = crc_table();

/// Artımlı CRC-32 (başlangıç 0)
pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in data {
        c = CRC_TABLE[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

pub fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

// ───────────────────────────── Ortak tablolar ─────────────────────────────

const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
/// Kod uzunluğu kodlarının sırası
const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Veri beklenenden önce bitti
    Truncated,
    /// Geçersiz blok türü, Huffman kodu ya da uzaklık
    Corrupt,
    /// Sağlama toplamı ya da uzunluk tutmuyor
    Checksum,
    /// Tanınmayan biçim (sihirli sayı)
    Format,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str(match self {
            Error::Truncated => "veri eksik (kesilmiş)",
            Error::Corrupt => "bozuk sıkıştırılmış veri",
            Error::Checksum => "sağlama toplamı tutmuyor",
            Error::Format => "tanınmayan biçim",
        })
    }
}

// ───────────────────────────── Açma (inflate) ─────────────────────────────

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u64,
    nbits: u32,
}

impl<'a> BitReader<'a> {
    fn need(&mut self, n: u32) -> Result<(), Error> {
        while self.nbits < n {
            let b = *self.data.get(self.pos).ok_or(Error::Truncated)?;
            self.pos += 1;
            self.bit |= (b as u64) << self.nbits;
            self.nbits += 8;
        }
        Ok(())
    }

    fn bits(&mut self, n: u32) -> Result<u32, Error> {
        if n == 0 {
            return Ok(0);
        }
        self.need(n)?;
        let v = (self.bit & ((1u64 << n) - 1)) as u32;
        self.bit >>= n;
        self.nbits -= n;
        Ok(v)
    }

    fn align(&mut self) {
        let drop = self.nbits % 8;
        self.bit >>= drop;
        self.nbits -= drop;
    }
}

/// Kanonik Huffman çözücü: uzunluk başına sayı ve sıralı simgeler
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, Error> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        // Fazla dolu kod geçersiz
        let mut left: i32 = 1;
        for len in 1..16 {
            left <<= 1;
            left -= counts[len] as i32;
            if left < 0 {
                return Err(Error::Corrupt);
            }
        }
        let mut offs = [0u16; 16];
        for len in 1..15 {
            offs[len + 1] = offs[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offs[l as usize] as usize] = sym as u16;
                offs[l as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader) -> Result<u16, Error> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= br.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return self.symbols.get((index + (code - first)) as usize).copied().ok_or(Error::Corrupt);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(Error::Corrupt)
    }
}

fn fixed_tables() -> (Huffman, Huffman) {
    let mut l = [0u8; 288];
    l[..144].fill(8);
    l[144..256].fill(9);
    l[256..280].fill(7);
    l[280..].fill(8);
    (Huffman::new(&l).unwrap(), Huffman::new(&[5u8; 30]).unwrap())
}

/// Ham DEFLATE akışını açar; (çıktı, tüketilen bayt sayısı).
pub fn inflate_raw(data: &[u8], limit: usize) -> Result<(Vec<u8>, usize), Error> {
    let mut br = BitReader { data, pos: 0, bit: 0, nbits: 0 };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = br.bits(1)?;
        match br.bits(2)? {
            0 => {
                br.align();
                let len = br.bits(16)? as usize;
                let nlen = br.bits(16)? as usize;
                if len != !nlen & 0xffff {
                    return Err(Error::Corrupt);
                }
                // Kalan bitler bayt sınırında; bayt bayt oku
                for _ in 0..len {
                    out.push(br.bits(8)? as u8);
                }
            }
            t @ (1 | 2) => {
                let (lit, dist) = if t == 1 {
                    fixed_tables()
                } else {
                    let hlit = br.bits(5)? as usize + 257;
                    let hdist = br.bits(5)? as usize + 1;
                    let hclen = br.bits(4)? as usize + 4;
                    let mut cl = [0u8; 19];
                    for &i in &CL_ORDER[..hclen] {
                        cl[i] = br.bits(3)? as u8;
                    }
                    let clh = Huffman::new(&cl)?;
                    let mut lens = vec![0u8; hlit + hdist];
                    let mut i = 0;
                    while i < hlit + hdist {
                        let sym = clh.decode(&mut br)?;
                        let (val, rep) = match sym {
                            0..=15 => (sym as u8, 1),
                            16 => (*lens.get(i.wrapping_sub(1)).ok_or(Error::Corrupt)?, 3 + br.bits(2)? as usize),
                            17 => (0, 3 + br.bits(3)? as usize),
                            _ => (0, 11 + br.bits(7)? as usize),
                        };
                        if i + rep > lens.len() {
                            return Err(Error::Corrupt);
                        }
                        lens[i..i + rep].fill(val);
                        i += rep;
                    }
                    if lens[256] == 0 {
                        return Err(Error::Corrupt);
                    }
                    (Huffman::new(&lens[..hlit])?, Huffman::new(&lens[hlit..])?)
                };
                loop {
                    let sym = lit.decode(&mut br)? as usize;
                    if sym < 256 {
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let li = sym - 257;
                        if li >= 29 {
                            return Err(Error::Corrupt);
                        }
                        let len = LEN_BASE[li] as usize + br.bits(LEN_EXTRA[li] as u32)? as usize;
                        let di = dist.decode(&mut br)? as usize;
                        if di >= 30 {
                            return Err(Error::Corrupt);
                        }
                        let d = DIST_BASE[di] as usize + br.bits(DIST_EXTRA[di] as u32)? as usize;
                        if d > out.len() {
                            return Err(Error::Corrupt);
                        }
                        let start = out.len() - d;
                        for k in 0..len {
                            let b = out[start + k];
                            out.push(b);
                        }
                    }
                    if out.len() > limit {
                        return Err(Error::Corrupt);
                    }
                }
            }
            _ => return Err(Error::Corrupt),
        }
        if out.len() > limit {
            return Err(Error::Corrupt);
        }
        if last == 1 {
            break;
        }
    }
    // Kullanılmayan tam baytları geri ver
    let consumed = br.pos - (br.nbits / 8) as usize;
    Ok((out, consumed))
}

// ───────────────────────────── Sıkıştırma (deflate) ─────────────────────────────

struct BitWriter {
    out: Vec<u8>,
    bit: u64,
    nbits: u32,
}

impl BitWriter {
    fn put(&mut self, v: u32, n: u32) {
        self.bit |= (v as u64) << self.nbits;
        self.nbits += n;
        while self.nbits >= 8 {
            self.out.push(self.bit as u8);
            self.bit >>= 8;
            self.nbits -= 8;
        }
    }

    /// Huffman kodu (MSB önce yazılır)
    fn put_code(&mut self, code: u16, len: u8) {
        let mut rev = 0u32;
        for i in 0..len {
            rev |= (((code >> i) & 1) as u32) << (len - 1 - i);
        }
        self.put(rev, len as u32);
    }

    fn flush(&mut self) {
        if self.nbits > 0 {
            self.out.push(self.bit as u8);
        }
        self.bit = 0;
        self.nbits = 0;
    }
}

/// Sıklıklardan en çok `max` bitlik Huffman kod uzunlukları.
fn code_lengths(freq: &[u32], max: u8) -> Vec<u8> {
    let n = freq.len();
    let mut lens = vec![0u8; n];
    let used: Vec<usize> = (0..n).filter(|&i| freq[i] > 0).collect();
    match used.len() {
        0 => return lens,
        1 => {
            lens[used[0]] = 1;
            return lens;
        }
        _ => {}
    }
    let mut f: Vec<u64> = freq.iter().map(|&x| x as u64).collect();
    loop {
        // Basit Huffman ağacı: düğümler (ağırlık, çocuklar)
        let mut nodes: Vec<(u64, i32, i32)> = used.iter().map(|&i| (f[i], -1 - i as i32, 0)).collect();
        let mut active: Vec<usize> = (0..nodes.len()).collect();
        while active.len() > 1 {
            active.sort_by(|&a, &b| nodes[b].0.cmp(&nodes[a].0));
            let a = active.pop().unwrap();
            let b = active.pop().unwrap();
            nodes.push((nodes[a].0 + nodes[b].0, a as i32, b as i32));
            active.push(nodes.len() - 1);
        }
        // Derinlikler
        let mut depth = vec![0u8; nodes.len()];
        let mut ok = true;
        for i in (0..nodes.len()).rev() {
            let (_, a, b) = nodes[i];
            if i >= used.len() {
                for c in [a, b] {
                    depth[c as usize] = depth[i] + 1;
                }
            } else {
                let sym = (-1 - nodes[i].1) as usize;
                lens[sym] = depth[i];
                if depth[i] > max {
                    ok = false;
                }
            }
        }
        if ok {
            return lens;
        }
        // Çok uzun: düşük sıklıkları yükselterek dengele ve yeniden dene
        for &i in &used {
            f[i] = (f[i] >> 1) | 1;
        }
    }
}

/// Uzunluklardan kanonik kodlar
fn canonical(lens: &[u8]) -> Vec<u16> {
    let mut count = [0u16; 16];
    for &l in lens {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let mut next = [0u16; 16];
    let mut code = 0u16;
    for b in 1..16 {
        code = (code + count[b - 1]) << 1;
        next[b] = code;
    }
    lens.iter()
        .map(|&l| {
            if l == 0 {
                0
            } else {
                let c = next[l as usize];
                next[l as usize] += 1;
                c
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Token {
    Lit(u8),
    Match(u16, u16),
}

fn len_code(len: u16) -> (usize, u16, u8) {
    let i = LEN_BASE.iter().rposition(|&b| b <= len).unwrap();
    (257 + i, len - LEN_BASE[i], LEN_EXTRA[i])
}

fn dist_code(d: u16) -> (usize, u16, u8) {
    let i = DIST_BASE.iter().rposition(|&b| b <= d).unwrap();
    (i, d - DIST_BASE[i], DIST_EXTRA[i])
}

const WINDOW: usize = 32768;
const HASH_BITS: u32 = 15;

/// LZ77: karma zincirleriyle eşleşme arama, bir adımlık tembel eşleştirme
fn lz77(data: &[u8], level: u32) -> Vec<Token> {
    let max_chain = match level {
        0..=3 => 8,
        4..=6 => 64,
        _ => 512,
    };
    let mut head = vec![u32::MAX; 1 << HASH_BITS];
    let mut prev = vec![u32::MAX; data.len()];
    let hash = |i: usize| -> usize {
        let v = (data[i] as u32) << 16 | (data[i + 1] as u32) << 8 | data[i + 2] as u32;
        (v.wrapping_mul(2654435761) >> (32 - HASH_BITS)) as usize
    };
    let insert = |i: usize, head: &mut Vec<u32>, prev: &mut Vec<u32>| {
        if i + 2 < data.len() {
            let h = hash(i);
            prev[i] = head[h];
            head[h] = i as u32;
        }
    };
    let find = |i: usize, head: &Vec<u32>, prev: &Vec<u32>| -> (usize, usize) {
        if i + 2 >= data.len() {
            return (0, 0);
        }
        let mut best = (0usize, 0usize);
        let mut cand = head[hash(i)];
        let mut chain = max_chain;
        let max_len = (data.len() - i).min(258);
        while cand != u32::MAX && chain > 0 {
            let c = cand as usize;
            if i - c > WINDOW {
                break;
            }
            if data[c + best.0.min(max_len - 1)] == data[i + best.0.min(max_len - 1)] {
                let mut l = 0;
                while l < max_len && data[c + l] == data[i + l] {
                    l += 1;
                }
                if l > best.0 {
                    best = (l, i - c);
                    if l == max_len {
                        break;
                    }
                }
            }
            cand = prev[c];
            chain -= 1;
        }
        best
    };
    let mut out = Vec::with_capacity(data.len() / 2);
    let mut i = 0;
    while i < data.len() {
        let (len, dist) = find(i, &head, &prev);
        if len >= 3 {
            // Tembel: bir sonraki konumda daha uzun eşleşme var mı
            insert(i, &mut head, &mut prev);
            let (len2, _) = if level > 3 && i + 1 < data.len() { find(i + 1, &head, &prev) } else { (0, 0) };
            if len2 > len {
                out.push(Token::Lit(data[i]));
                i += 1;
                continue;
            }
            out.push(Token::Match(len as u16, dist as u16));
            for k in 1..len {
                insert(i + k, &mut head, &mut prev);
            }
            i += len;
        } else {
            insert(i, &mut head, &mut prev);
            out.push(Token::Lit(data[i]));
            i += 1;
        }
    }
    out
}

/// Bir bloğu dinamik Huffman kodlarıyla yazar.
fn write_block(w: &mut BitWriter, tokens: &[Token], last: bool) {
    let mut lf = vec![0u32; 286];
    let mut df = vec![0u32; 30];
    for t in tokens {
        match *t {
            Token::Lit(b) => lf[b as usize] += 1,
            Token::Match(l, d) => {
                lf[len_code(l).0] += 1;
                df[dist_code(d).0] += 1;
            }
        }
    }
    lf[256] = 1;
    if df.iter().all(|&x| x == 0) {
        df[0] = 1;
    }
    let ll = code_lengths(&lf, 15);
    let dl = code_lengths(&df, 15);
    let hlit = 257.max(ll.iter().rposition(|&x| x != 0).unwrap() + 1);
    let hdist = 1.max(dl.iter().rposition(|&x| x != 0).map_or(1, |p| p + 1));
    // Kod uzunluklarını çalıştırma uzunluğuyla kodla
    let all: Vec<u8> = ll[..hlit].iter().chain(dl[..hdist].iter()).copied().collect();
    let mut cl_syms: Vec<(u8, u8, u8)> = Vec::new(); // (simge, ek bit değeri, ek bit sayısı)
    let mut i = 0;
    while i < all.len() {
        let v = all[i];
        let mut run = 1;
        while i + run < all.len() && all[i + run] == v {
            run += 1;
        }
        let mut r = run;
        if v == 0 {
            while r >= 11 {
                let n = r.min(138);
                cl_syms.push((18, (n - 11) as u8, 7));
                r -= n;
            }
            if r >= 3 {
                cl_syms.push((17, (r - 3) as u8, 3));
                r = 0;
            }
        } else {
            cl_syms.push((v, 0, 0));
            r -= 1;
            while r >= 3 {
                let n = r.min(6);
                cl_syms.push((16, (n - 3) as u8, 2));
                r -= n;
            }
        }
        for _ in 0..r {
            cl_syms.push((v, 0, 0));
        }
        i += run;
    }
    let mut cf = vec![0u32; 19];
    for &(s, _, _) in &cl_syms {
        cf[s as usize] += 1;
    }
    let cl = code_lengths(&cf, 7);
    let hclen = 4.max(CL_ORDER.iter().rposition(|&o| cl[o] != 0).unwrap() + 1);
    w.put(last as u32, 1);
    w.put(2, 2);
    w.put((hlit - 257) as u32, 5);
    w.put((hdist - 1) as u32, 5);
    w.put((hclen - 4) as u32, 4);
    for &o in &CL_ORDER[..hclen] {
        w.put(cl[o] as u32, 3);
    }
    let cc = canonical(&cl);
    for &(s, extra, n) in &cl_syms {
        w.put_code(cc[s as usize], cl[s as usize]);
        if n > 0 {
            w.put(extra as u32, n as u32);
        }
    }
    let lc = canonical(&ll);
    let dc = canonical(&dl);
    for t in tokens {
        match *t {
            Token::Lit(b) => w.put_code(lc[b as usize], ll[b as usize]),
            Token::Match(l, d) => {
                let (s, e, n) = len_code(l);
                w.put_code(lc[s], ll[s]);
                w.put(e as u32, n as u32);
                let (s, e, n) = dist_code(d);
                w.put_code(dc[s], dl[s]);
                w.put(e as u32, n as u32);
            }
        }
    }
    w.put_code(lc[256], ll[256]);
}

/// Ham DEFLATE sıkıştırma. `level`: 0 (saklı) .. 9 (en iyi).
pub fn deflate_raw(data: &[u8], level: u32) -> Vec<u8> {
    let mut w = BitWriter { out: Vec::with_capacity(data.len() / 2 + 64), bit: 0, nbits: 0 };
    if level == 0 || data.is_empty() {
        // Saklı bloklar
        let chunks: Vec<&[u8]> = if data.is_empty() { vec![&data[..0]] } else { data.chunks(65535).collect() };
        for (k, c) in chunks.iter().enumerate() {
            w.put((k + 1 == chunks.len()) as u32, 1);
            w.put(0, 2);
            w.flush();
            w.out.extend_from_slice(&(c.len() as u16).to_le_bytes());
            w.out.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
            w.out.extend_from_slice(c);
        }
        return w.out;
    }
    let tokens = lz77(data, level);
    let blocks: Vec<&[Token]> = tokens.chunks(16384).collect();
    for (k, b) in blocks.iter().enumerate() {
        write_block(&mut w, b, k + 1 == blocks.len());
    }
    w.flush();
    w.out
}

// ───────────────────────────── gzip ve zlib ─────────────────────────────

/// gzip dosyası (tek üye); `name` başlığa yazılır.
pub fn gzip(data: &[u8], level: u32, name: Option<&str>, mtime: u32) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, if name.is_some() { 8 } else { 0 }];
    out.extend_from_slice(&mtime.to_le_bytes());
    out.extend_from_slice(&[if level >= 9 { 2 } else { 0 }, 3]); // XFL, işletim sistemi: Unix
    if let Some(n) = name {
        out.extend_from_slice(n.as_bytes());
        out.push(0);
    }
    out.extend_from_slice(&deflate_raw(data, level));
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

/// gzip açma (birleştirilmiş üyeler desteklenir); (veri, ilk üyedeki dosya adı)
pub fn gunzip(data: &[u8], limit: usize) -> Result<(Vec<u8>, Option<Vec<u8>>), Error> {
    let mut out = Vec::new();
    let mut name = None;
    let mut p = 0;
    while p < data.len() {
        let d = &data[p..];
        if d.len() < 18 || d[0] != 0x1f || d[1] != 0x8b || d[2] != 8 {
            if p == 0 {
                return Err(Error::Format);
            }
            break; // sondaki çöp/dolgu
        }
        let flags = d[3];
        let mut i = 10;
        if flags & 4 != 0 {
            let xlen = u16::from_le_bytes([*d.get(i).ok_or(Error::Truncated)?, *d.get(i + 1).ok_or(Error::Truncated)?]) as usize;
            i += 2 + xlen;
        }
        if flags & 8 != 0 {
            let start = i;
            while *d.get(i).ok_or(Error::Truncated)? != 0 {
                i += 1;
            }
            if name.is_none() {
                name = Some(d[start..i].to_vec());
            }
            i += 1;
        }
        if flags & 16 != 0 {
            while *d.get(i).ok_or(Error::Truncated)? != 0 {
                i += 1;
            }
            i += 1;
        }
        if flags & 2 != 0 {
            i += 2;
        }
        let (member, used) = inflate_raw(d.get(i..).ok_or(Error::Truncated)?, limit - out.len())?;
        let tail = d.get(i + used..i + used + 8).ok_or(Error::Truncated)?;
        let crc = u32::from_le_bytes(tail[..4].try_into().unwrap());
        let size = u32::from_le_bytes(tail[4..].try_into().unwrap());
        if crc != crc32(&member) || size != member.len() as u32 {
            return Err(Error::Checksum);
        }
        out.extend_from_slice(&member);
        p += i + used + 8;
    }
    Ok((out, name))
}

/// zlib akışı (PNG için)
pub fn zlib_compress(data: &[u8], level: u32) -> Vec<u8> {
    let mut out = vec![0x78, 0x9c];
    out.extend_from_slice(&deflate_raw(data, level));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

pub fn zlib_decompress(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    if data.len() < 6 || data[0] & 0x0f != 8 || ((data[0] as u16) << 8 | data[1] as u16) % 31 != 0 || data[1] & 0x20 != 0 {
        return Err(Error::Format);
    }
    let (out, used) = inflate_raw(&data[2..], limit)?;
    let a = data.get(2 + used..2 + used + 4).ok_or(Error::Truncated)?;
    if u32::from_be_bytes(a.try_into().unwrap()) != adler32(&out) {
        return Err(Error::Checksum);
    }
    Ok(out)
}
