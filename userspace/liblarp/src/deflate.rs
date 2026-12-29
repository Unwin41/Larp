//! DEFLATE (RFC 1951) sıkıştırma/açma, gzip (RFC 1952) ve zlib (RFC 1950)
//! sarmalayıcıları.
//!
//! Açıcı: saklanan, sabit ve dinamik Huffman blokları; tablolu hızlı çözme.
//! Sıkıştırıcı: hash zincirli LZ77 (seviye 1–9, 4 ve üstünde tembel eşleme),
//! her blok için en ucuz kodlamayı (saklanan / sabit / dinamik) seçer;
//! Huffman kod uzunlukları 15 bitle (kod uzunluğu kodları 7 bitle) sınırlıdır.

use crate::dil;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Veri beklenenden önce bitti
    Truncated,
    /// Geçersiz blok türü, kod ya da uzaklık
    Corrupt(&'static str),
    /// gzip/zlib başlığı tanınmadı
    BadHeader,
    /// CRC32/Adler32 ya da boyut tutmuyor
    Checksum,
    /// Açılan veri verilen sınırı aştı
    TooLarge,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Truncated => f.write_str(dil!("veri yarıda kesilmiş", "the data is truncated")),
            Error::Corrupt(w) => dil!(write!(f, "bozuk sıkıştırılmış veri ({w})" => "corrupt compressed data ({w})")),
            Error::BadHeader => f.write_str(dil!("tanınmayan başlık (gzip değil)", "unrecognized header (not gzip)")),
            Error::TooLarge => f.write_str(dil!("açılan veri çok büyük", "the decompressed data is too large")),
            Error::Checksum => f.write_str(dil!("sağlama toplamı tutmuyor", "checksum mismatch")),
        }
    }
}

pub type Result<T> = core::result::Result<T, Error>;

const LEN_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

fn reverse(mut code: u32, len: u32) -> u32 {
    let mut r = 0;
    for _ in 0..len {
        r = (r << 1) | (code & 1);
        code >>= 1;
    }
    r
}

/// Kod uzunluklarından kanonik kodlar (RFC 1951 3.2.2)
fn canonical(lens: &[u8]) -> Vec<u32> {
    let mut count = [0u32; 16];
    for &l in lens {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let mut next = [0u32; 16];
    let mut code = 0;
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

// ───────────────────────────── Açma ─────────────────────────────

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    cnt: u32,
    /// Verinin sonundan sonra eklenen sıfır bit sayısı
    over: u32,
}

impl Bits<'_> {
    fn refill(&mut self) {
        while self.cnt <= 56 {
            let b = if self.pos < self.data.len() {
                self.data[self.pos]
            } else {
                self.over += 8;
                0
            };
            self.pos += 1;
            self.buf |= (b as u64) << self.cnt;
            self.cnt += 8;
        }
    }

    #[inline]
    fn peek(&mut self, n: u32) -> u32 {
        if self.cnt < n {
            self.refill();
        }
        (self.buf & ((1u64 << n) - 1)) as u32
    }

    #[inline]
    fn consume(&mut self, n: u32) -> Result<()> {
        self.buf >>= n;
        self.cnt -= n;
        // Sona eklenen sıfırlardan okunmuşsa veri kesik
        if self.over > self.cnt {
            return Err(Error::Truncated);
        }
        Ok(())
    }

    fn bits(&mut self, n: u32) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        let v = self.peek(n);
        self.consume(n)?;
        Ok(v)
    }

    fn align(&mut self) {
        let r = self.cnt % 8;
        self.buf >>= r;
        self.cnt -= r;
    }

    /// Hizalı durumda tüketilmiş bayt konumu
    fn byte_pos(&self) -> usize {
        self.pos - (self.cnt / 8) as usize
    }

    fn set_byte_pos(&mut self, p: usize) {
        self.pos = p;
        self.buf = 0;
        self.cnt = 0;
        self.over = 0;
    }
}

/// Tablolu Huffman çözücü: `bits` bitlik ters çevrilmiş kodla indekslenir.
struct Table {
    /// (sembol << 4) | uzunluk; 0 = geçersiz
    t: Vec<u32>,
    bits: u32,
}

impl Table {
    fn new(lens: &[u8]) -> Result<Table> {
        let max = lens.iter().copied().max().unwrap_or(0) as u32;
        if max == 0 {
            return Ok(Table { t: vec![0; 2], bits: 1 });
        }
        // Fazla dolu kod geçersiz; eksik kod (tek kod vb.) kabul edilir.
        let mut left: i64 = 1;
        let mut count = [0u32; 16];
        for &l in lens {
            count[l as usize] += 1;
        }
        for c in count.iter().skip(1) {
            left = left * 2 - *c as i64;
            if left < 0 {
                return Err(Error::Corrupt(dil!("fazla dolu Huffman kodu", "oversubscribed Huffman code")));
            }
        }
        let codes = canonical(lens);
        let mut t = vec![0u32; 1 << max];
        for (sym, (&l, &c)) in lens.iter().zip(codes.iter()).enumerate() {
            if l == 0 {
                continue;
            }
            let r = reverse(c, l as u32) as usize;
            let step = 1usize << l;
            let mut i = r;
            while i < t.len() {
                t[i] = ((sym as u32) << 4) | l as u32;
                i += step;
            }
        }
        Ok(Table { t, bits: max })
    }

    #[inline]
    fn decode(&self, b: &mut Bits) -> Result<u32> {
        let e = self.t[b.peek(self.bits) as usize];
        if e == 0 {
            return Err(Error::Corrupt(dil!("geçersiz Huffman kodu", "invalid Huffman code")));
        }
        b.consume(e & 15)?;
        Ok(e >> 4)
    }
}

fn fixed_tables() -> (Table, Table) {
    let mut l = [0u8; 288];
    l[..144].fill(8);
    l[144..256].fill(9);
    l[256..280].fill(7);
    l[280..].fill(8);
    (Table::new(&l).unwrap(), Table::new(&[5u8; 30]).unwrap())
}

fn inflate_block(b: &mut Bits, out: &mut Vec<u8>, lit: &Table, dist: &Table, limit: usize) -> Result<()> {
    loop {
        if out.len() > limit {
            return Err(Error::TooLarge);
        }
        let sym = lit.decode(b)?;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let i = (sym - 257) as usize;
            if i >= 29 {
                return Err(Error::Corrupt(dil!("geçersiz uzunluk kodu", "invalid length code")));
            }
            let len = LEN_BASE[i] as usize + b.bits(LEN_EXTRA[i] as u32)? as usize;
            let d = dist.decode(b)? as usize;
            if d >= 30 {
                return Err(Error::Corrupt(dil!("geçersiz uzaklık kodu", "invalid distance code")));
            }
            let dist = DIST_BASE[d] as usize + b.bits(DIST_EXTRA[d] as u32)? as usize;
            if dist > out.len() {
                return Err(Error::Corrupt(dil!("uzaklık verinin başını aşıyor", "distance reaches before the start of the data")));
            }
            let start = out.len() - dist;
            if dist >= len {
                out.extend_from_within(start..start + len);
            } else {
                for k in 0..len {
                    let c = out[start + k];
                    out.push(c);
                }
            }
        }
    }
}

/// Ham DEFLATE akışını açar; açılan veriyi ve tüketilen bayt sayısını döndürür.
pub fn inflate(data: &[u8]) -> Result<(Vec<u8>, usize)> {
    inflate_limit(data, usize::MAX)
}

/// [`inflate`] gibi, ama açılan veri `limit` baytı aşarsa hata döndürür.
pub fn inflate_limit(data: &[u8], limit: usize) -> Result<(Vec<u8>, usize)> {
    let mut out = Vec::with_capacity(data.len().saturating_mul(3).min(limit));
    let used = inflate_into(data, limit, &mut out)?;
    Ok((out, used))
}

/// Veriyi `out`un sonuna açar; hatada o ana dek açılan orada kalır.
pub fn inflate_into(data: &[u8], limit: usize, out: &mut Vec<u8>) -> Result<usize> {
    let mut b = Bits { data, pos: 0, buf: 0, cnt: 0, over: 0 };
    let mut fixed: Option<(Table, Table)> = None;
    loop {
        let last = b.bits(1)?;
        match b.bits(2)? {
            0 => {
                b.align();
                let p = b.byte_pos();
                if p + 4 > data.len() {
                    return Err(Error::Truncated);
                }
                let len = u16::from_le_bytes([data[p], data[p + 1]]) as usize;
                let nlen = u16::from_le_bytes([data[p + 2], data[p + 3]]) as usize;
                if len != !nlen & 0xFFFF {
                    return Err(Error::Corrupt(dil!("saklanan blok uzunluğu", "stored block length")));
                }
                if p + 4 + len > data.len() {
                    return Err(Error::Truncated);
                }
                out.extend_from_slice(&data[p + 4..p + 4 + len]);
                b.set_byte_pos(p + 4 + len);
            }
            1 => {
                let (l, d) = fixed.get_or_insert_with(fixed_tables);
                inflate_block(&mut b, out, l, d, limit)?;
            }
            2 => {
                let hlit = b.bits(5)? as usize + 257;
                let hdist = b.bits(5)? as usize + 1;
                let hclen = b.bits(4)? as usize + 4;
                if hlit > 286 || hdist > 30 {
                    return Err(Error::Corrupt(dil!("kod sayısı", "code count")));
                }
                let mut cl = [0u8; 19];
                for &i in CL_ORDER.iter().take(hclen) {
                    cl[i] = b.bits(3)? as u8;
                }
                let clt = Table::new(&cl)?;
                let mut lens = vec![0u8; hlit + hdist];
                let mut i = 0;
                while i < lens.len() {
                    let s = clt.decode(&mut b)?;
                    let (val, rep) = match s {
                        0..=15 => (s as u8, 1),
                        16 => {
                            if i == 0 {
                                return Err(Error::Corrupt(dil!("önceki uzunluk yok", "no previous length")));
                            }
                            (lens[i - 1], 3 + b.bits(2)? as usize)
                        }
                        17 => (0, 3 + b.bits(3)? as usize),
                        _ => (0, 11 + b.bits(7)? as usize),
                    };
                    if i + rep > lens.len() {
                        return Err(Error::Corrupt(dil!("kod uzunlukları taşıyor", "code lengths overflow")));
                    }
                    lens[i..i + rep].fill(val);
                    i += rep;
                }
                if lens[256] == 0 {
                    return Err(Error::Corrupt(dil!("blok sonu kodu yok", "end-of-block code missing")));
                }
                let lt = Table::new(&lens[..hlit])?;
                let dt = Table::new(&lens[hlit..])?;
                inflate_block(&mut b, out, &lt, &dt, limit)?;
            }
            _ => return Err(Error::Corrupt(dil!("geçersiz blok türü", "invalid block type"))),
        }
        if last == 1 {
            break;
        }
    }
    if out.len() > limit {
        return Err(Error::TooLarge);
    }
    b.align();
    Ok(b.byte_pos().min(data.len()))
}

// ─────────────────────────── Sıkıştırma ───────────────────────────

struct BitWriter {
    out: Vec<u8>,
    buf: u64,
    cnt: u32,
}

impl BitWriter {
    #[inline]
    fn put(&mut self, v: u32, n: u32) {
        self.buf |= (v as u64) << self.cnt;
        self.cnt += n;
        while self.cnt >= 8 {
            self.out.push(self.buf as u8);
            self.buf >>= 8;
            self.cnt -= 8;
        }
    }

    fn align(&mut self) {
        if self.cnt > 0 {
            self.out.push(self.buf as u8);
        }
        self.buf = 0;
        self.cnt = 0;
    }
}

/// Frekanslardan en çok `limit` bitlik Huffman kod uzunlukları.
fn huffman_lengths(freq: &[u32], limit: u32) -> Vec<u8> {
    let n = freq.len();
    let mut lens = vec![0u8; n];
    let mut syms: Vec<usize> = (0..n).filter(|&i| freq[i] > 0).collect();
    if syms.is_empty() {
        return lens;
    }
    if syms.len() == 1 {
        lens[syms[0]] = 1;
        return lens;
    }
    // Ağaç: düğüm frekansı ve ebeveyn; iki sıralı kuyruk yöntemi
    syms.sort_by_key(|&i| (freq[i], i));
    let m = syms.len();
    let mut weight: Vec<u64> = syms.iter().map(|&i| freq[i] as u64).collect();
    let mut parent = vec![0usize; 2 * m];
    let (mut leaf, mut node) = (0usize, m);
    let pick = |weight: &Vec<u64>, leaf: &mut usize, node: &mut usize, end: usize| -> usize {
        if *leaf < m && (*node >= end || weight[*leaf] <= weight[*node]) {
            *leaf += 1;
            *leaf - 1
        } else {
            *node += 1;
            *node - 1
        }
    };
    for _ in 0..m - 1 {
        let end = weight.len();
        let a = pick(&weight, &mut leaf, &mut node, end);
        let b = pick(&weight, &mut leaf, &mut node, end);
        let w = weight[a] + weight[b];
        weight.push(w);
        let id = weight.len() - 1;
        parent[a] = id;
        parent[b] = id;
    }
    // Derinlikler (kök: son düğüm)
    let root = weight.len() - 1;
    let mut depth = vec![0u32; weight.len()];
    for i in (0..root).rev() {
        depth[i] = depth[parent[i]] + 1;
    }
    // Uzunluk başına sayılar; sınırı aşanları sınıra çek ve Kraft eşitliğini düzelt
    let mut count = [0u32; 32];
    for d in depth.iter().take(m) {
        count[(*d).min(limit) as usize] += 1;
    }
    let mut total: u64 = (1..=limit).map(|l| (count[l as usize] as u64) << (limit - l)).sum();
    while total > 1u64 << limit {
        count[limit as usize] -= 1;
        for l in (1..limit).rev() {
            if count[l as usize] != 0 {
                count[l as usize] -= 1;
                count[l as usize + 1] += 2;
                break;
            }
        }
        total -= 1;
    }
    // En sık semboller en kısa kodları alır (syms artan frekansta)
    let mut it = syms.iter().rev();
    for l in 1..=limit {
        for _ in 0..count[l as usize] {
            if let Some(&s) = it.next() {
                lens[s] = l as u8;
            }
        }
    }
    lens
}

#[derive(Clone, Copy)]
enum Sym {
    Lit(u8),
    /// (uzunluk, uzaklık)
    Match(u16, u16),
}

fn len_code(len: usize) -> usize {
    let mut i = 28;
    while LEN_BASE[i] as usize > len {
        i -= 1;
    }
    i
}

fn dist_code(d: usize) -> usize {
    let mut i = 29;
    while DIST_BASE[i] as usize > d {
        i -= 1;
    }
    i
}

/// Kod uzunluklarını 16/17/18 ile kısaltılmış biçimde dizer.
fn rle_lengths(lens: &[u8]) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lens.len() {
        let v = lens[i];
        let mut run = 1;
        while i + run < lens.len() && lens[i + run] == v {
            run += 1;
        }
        let mut r = run;
        if v == 0 {
            while r >= 11 {
                let k = r.min(138);
                out.push((18, (k - 11) as u8));
                r -= k;
            }
            if r >= 3 {
                out.push((17, (r - 3) as u8));
                r = 0;
            }
        } else {
            out.push((v, 0));
            r -= 1;
            while r >= 3 {
                let k = r.min(6);
                out.push((16, (k - 3) as u8));
                r -= k;
            }
        }
        for _ in 0..r {
            out.push((v, 0));
        }
        i += run;
    }
    out
}

fn write_symbols(w: &mut BitWriter, syms: &[Sym], ll: &[u8], lc: &[u32], dl: &[u8], dc: &[u32]) {
    for s in syms {
        match *s {
            Sym::Lit(b) => w.put(lc[b as usize], ll[b as usize] as u32),
            Sym::Match(len, dist) => {
                let i = len_code(len as usize);
                w.put(lc[257 + i], ll[257 + i] as u32);
                w.put(len as u32 - LEN_BASE[i] as u32, LEN_EXTRA[i] as u32);
                let d = dist_code(dist as usize);
                w.put(dc[d], dl[d] as u32);
                w.put(dist as u32 - DIST_BASE[d] as u32, DIST_EXTRA[d] as u32);
            }
        }
    }
    w.put(lc[256], ll[256] as u32);
}

fn rev_codes(lens: &[u8]) -> Vec<u32> {
    canonical(lens).iter().zip(lens).map(|(&c, &l)| reverse(c, l as u32)).collect()
}

/// Bir bloğu en ucuz biçimde yazar.
fn write_block(w: &mut BitWriter, syms: &[Sym], raw: &[u8], last: bool, stored_only: bool) {
    let mut lf = [0u32; 286];
    let mut df = [0u32; 30];
    let mut extra_bits: u64 = 0;
    for s in syms {
        match *s {
            Sym::Lit(b) => lf[b as usize] += 1,
            Sym::Match(len, dist) => {
                let i = len_code(len as usize);
                lf[257 + i] += 1;
                let d = dist_code(dist as usize);
                df[d] += 1;
                extra_bits += LEN_EXTRA[i] as u64 + DIST_EXTRA[d] as u64;
            }
        }
    }
    lf[256] = 1;
    // Tek sembollü ağaçlardan kaçın: her çözücü kabul etsin diye en az iki kod
    if df.iter().filter(|&&f| f > 0).count() < 2 {
        if df[0] == 0 {
            df[0] = 1;
        } else {
            df[1] = 1;
        }
    }
    if lf.iter().filter(|&&f| f > 0).count() < 2 {
        lf[0] += 1;
    }
    let ll = huffman_lengths(&lf, 15);
    let dl = huffman_lengths(&df, 15);
    let hlit = (257..=286).rev().find(|&n| ll[n - 1] != 0).unwrap_or(257).max(257);
    let hdist = (1..=30).rev().find(|&n| dl[n - 1] != 0).unwrap_or(1);
    let mut all = Vec::with_capacity(hlit + hdist);
    all.extend_from_slice(&ll[..hlit]);
    all.extend_from_slice(&dl[..hdist]);
    let rle = rle_lengths(&all);
    let mut cf = [0u32; 19];
    for &(c, _) in &rle {
        cf[c as usize] += 1;
    }
    let cl = huffman_lengths(&cf, 7);
    let hclen = (4..=19).rev().find(|&n| cl[CL_ORDER[n - 1]] != 0).unwrap_or(4);

    // Maliyetler (bit)
    let sym_cost = |l: &[u8], d: &[u8]| -> u64 {
        let mut c = extra_bits;
        for (i, &f) in lf.iter().enumerate() {
            c += f as u64 * l[i] as u64;
        }
        for (i, &f) in df.iter().enumerate() {
            c += f as u64 * d[i] as u64;
        }
        c
    };
    let mut dyn_cost = 3 + 14 + 3 * hclen as u64 + sym_cost(&ll, &dl);
    for &(c, _) in &rle {
        dyn_cost += cl[c as usize] as u64 + [2, 3, 7][(c as usize).saturating_sub(16).min(2)] * (c >= 16) as u64;
    }
    let mut fl = [8u8; 286];
    fl[144..256].fill(9);
    fl[256..280].fill(7);
    let fdl = [5u8; 30];
    let fixed_cost = 3 + sym_cost(&fl, &fdl);
    let stored_cost = (raw.len() as u64).div_ceil(65535) * 40 + raw.len() as u64 * 8 + 8;

    if stored_only || (stored_cost <= dyn_cost && stored_cost <= fixed_cost) {
        let chunks: Vec<&[u8]> = if raw.is_empty() { vec![&[][..]] } else { raw.chunks(65535).collect() };
        let n = chunks.len();
        for (k, chunk) in chunks.into_iter().enumerate() {
            w.put((last && k + 1 == n) as u32, 1);
            w.put(0, 2);
            w.align();
            let len = chunk.len() as u16;
            w.out.extend_from_slice(&len.to_le_bytes());
            w.out.extend_from_slice(&(!len).to_le_bytes());
            w.out.extend_from_slice(chunk);
        }
    } else if fixed_cost <= dyn_cost {
        w.put(last as u32, 1);
        w.put(1, 2);
        let mut fl288 = [0u8; 288];
        fl288[..286].copy_from_slice(&fl);
        fl288[286..].fill(8);
        let lc = rev_codes(&fl288);
        let dc = rev_codes(&fdl);
        write_symbols(w, syms, &fl288, &lc, &fdl, &dc);
    } else {
        w.put(last as u32, 1);
        w.put(2, 2);
        w.put((hlit - 257) as u32, 5);
        w.put((hdist - 1) as u32, 5);
        w.put((hclen - 4) as u32, 4);
        for &i in CL_ORDER.iter().take(hclen) {
            w.put(cl[i] as u32, 3);
        }
        let cc = rev_codes(&cl);
        for &(c, e) in &rle {
            w.put(cc[c as usize], cl[c as usize] as u32);
            match c {
                16 => w.put(e as u32, 2),
                17 => w.put(e as u32, 3),
                18 => w.put(e as u32, 7),
                _ => {}
            }
        }
        let lc = rev_codes(&ll);
        let dc = rev_codes(&dl);
        write_symbols(w, syms, &ll, &lc, &dl, &dc);
    }
}

const WIN: usize = 32768;
const HASH_BITS: u32 = 15;

/// Ham DEFLATE sıkıştırma. `level`: 0 (yalnızca saklama) … 9 (en iyi).
pub fn deflate(data: &[u8], level: u32) -> Vec<u8> {
    let mut w = BitWriter { out: Vec::with_capacity(data.len() / 2 + 64), buf: 0, cnt: 0 };
    if level == 0 || data.is_empty() {
        write_block(&mut w, &[], data, true, true);
        w.align();
        return w.out;
    }
    let (chain, nice, lazy) = match level {
        1 => (4, 16, false),
        2 => (8, 32, false),
        3 => (16, 64, false),
        4 => (16, 64, true),
        5 => (32, 128, true),
        6 => (128, 128, true),
        7 => (256, 192, true),
        8 => (1024, 258, true),
        _ => (4096, 258, true),
    };
    let mut head = vec![0u32; 1 << HASH_BITS];
    let mut prev = vec![0u32; WIN];
    let hash = |p: usize| -> usize {
        let v = (data[p] as u32) | (data[p + 1] as u32) << 8 | (data[p + 2] as u32) << 16;
        (v.wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize
    };
    let insert = |p: usize, head: &mut Vec<u32>, prev: &mut Vec<u32>| {
        if p + 2 < data.len() {
            let h = hash(p);
            prev[p % WIN] = head[h];
            head[h] = p as u32 + 1;
        }
    };
    let find = |p: usize, head: &Vec<u32>, prev: &Vec<u32>, min_len: usize| -> (usize, usize) {
        if p + 2 >= data.len() {
            return (0, 0);
        }
        let max = (data.len() - p).min(258);
        let (mut best, mut bd) = (min_len, 0);
        let mut cand = head[hash(p)] as usize;
        let mut n = chain;
        while cand != 0 && n > 0 {
            let c = cand - 1;
            if c >= p || p - c > WIN {
                break;
            }
            if data[c + best.min(max - 1)] == data[p + best.min(max - 1)] {
                let mut l = 0;
                while l < max && data[c + l] == data[p + l] {
                    l += 1;
                }
                if l > best {
                    best = l;
                    bd = p - c;
                    if l >= nice || l == max {
                        break;
                    }
                }
            }
            let nx = prev[c % WIN] as usize;
            if nx == 0 || nx - 1 >= c {
                break;
            }
            cand = nx;
            n -= 1;
        }
        if bd == 0 { (0, 0) } else { (best, bd) }
    };

    let mut syms: Vec<Sym> = Vec::with_capacity(16384);
    let mut block_start = 0;
    let mut p = 0;
    while p < data.len() {
        let (mut len, mut dist) = find(p, &head, &prev, 2);
        if len >= 3 {
            if lazy && len < nice {
                // Tembel eşleme: bir sonraki konumda daha uzun eşleşme var mı?
                insert(p, &mut head, &mut prev);
                let (l2, d2) = find(p + 1, &head, &prev, len);
                if l2 > len {
                    syms.push(Sym::Lit(data[p]));
                    p += 1;
                    len = l2;
                    dist = d2;
                    for k in 0..len {
                        insert(p + k, &mut head, &mut prev);
                    }
                } else {
                    for k in 1..len {
                        insert(p + k, &mut head, &mut prev);
                    }
                }
            } else {
                for k in 0..len {
                    insert(p + k, &mut head, &mut prev);
                }
            }
            syms.push(Sym::Match(len as u16, dist as u16));
            p += len;
        } else {
            insert(p, &mut head, &mut prev);
            syms.push(Sym::Lit(data[p]));
            p += 1;
        }
        if syms.len() >= 16384 {
            write_block(&mut w, &syms, &data[block_start..p], false, false);
            syms.clear();
            block_start = p;
        }
    }
    write_block(&mut w, &syms, &data[block_start..], true, false);
    w.align();
    w.out
}

// ─────────────────────────── Sarmalayıcılar ───────────────────────────

pub use crate::disk::{crc32, crc32_update};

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

/// gzip üyesi üretir; `name` verilirse başlığa özgün ad yazılır.
pub fn gzip(data: &[u8], level: u32, name: Option<&str>, mtime: u32) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, if name.is_some() { 8 } else { 0 }];
    out.extend_from_slice(&mtime.to_le_bytes());
    out.push(match level {
        9 => 2,
        1 => 4,
        _ => 0,
    });
    out.push(3); // Unix benzeri
    if let Some(n) = name {
        out.extend_from_slice(n.as_bytes());
        out.push(0);
    }
    out.extend_from_slice(&deflate(data, level));
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

pub fn is_gzip(data: &[u8]) -> bool {
    data.len() >= 3 && data[0] == 0x1f && data[1] == 0x8b && data[2] == 8
}

/// gzip başlığındaki özgün dosya adı
pub fn gzip_name(data: &[u8]) -> Option<alloc::string::String> {
    if !is_gzip(data) || data.len() < 10 || data[3] & 8 == 0 {
        return None;
    }
    let mut p = 10;
    if data[3] & 4 != 0 {
        let x = u16::from_le_bytes([*data.get(10)?, *data.get(11)?]) as usize;
        p += 2 + x;
    }
    let end = data.get(p..)?.iter().position(|&b| b == 0)? + p;
    Some(alloc::string::String::from_utf8_lossy(&data[p..end]).into_owned())
}

/// gzip verisini açar (art arda eklenmiş üyeler desteklenir).
pub fn gunzip(data: &[u8]) -> Result<Vec<u8>> {
    gunzip_limit(data, usize::MAX)
}

/// [`gunzip`] gibi, ama açılan veri `limit` baytı aşarsa hata döndürür.
pub fn gunzip_limit(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut p = 0;
    loop {
        let d = &data[p..];
        if !is_gzip(d) || d.len() < 18 {
            return Err(if p == 0 || d.len() >= 3 { Error::BadHeader } else { Error::Truncated });
        }
        let flags = d[3];
        let mut h = 10;
        if flags & 4 != 0 {
            let x = u16::from_le_bytes([d[10], d[11]]) as usize;
            h += 2 + x;
        }
        for bit in [8u8, 16] {
            if flags & bit != 0 {
                h += d.get(h..).ok_or(Error::Truncated)?.iter().position(|&b| b == 0).ok_or(Error::Truncated)? + 1;
            }
        }
        if flags & 2 != 0 {
            h += 2;
        }
        let (body, used) = inflate_limit(d.get(h..).ok_or(Error::Truncated)?, limit - out.len())?;
        let t = h + used;
        if t + 8 > d.len() {
            return Err(Error::Truncated);
        }
        let crc = u32::from_le_bytes([d[t], d[t + 1], d[t + 2], d[t + 3]]);
        let size = u32::from_le_bytes([d[t + 4], d[t + 5], d[t + 6], d[t + 7]]);
        if crc != crc32(&body) || size != body.len() as u32 {
            return Err(Error::Checksum);
        }
        out.extend_from_slice(&body);
        p += t + 8;
        // Sondaki sıfır dolgusu yok sayılır
        if p >= data.len() || data[p..].iter().all(|&b| b == 0) {
            return Ok(out);
        }
    }
}

pub fn zlib_compress(data: &[u8], level: u32) -> Vec<u8> {
    let mut out = vec![0x78, 0x9c];
    out.extend_from_slice(&deflate(data, level));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

pub fn zlib_decompress(data: &[u8]) -> Result<Vec<u8>> {
    zlib_decompress_limit(data, usize::MAX)
}

/// [`zlib_decompress`] gibi, ama açılan veri `limit` baytı aşarsa hata döndürür.
pub fn zlib_decompress_limit(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    if data.len() < 6 || data[0] & 0x0f != 8 || (((data[0] as u16) << 8) | data[1] as u16) % 31 != 0 || data[1] & 0x20 != 0 {
        return Err(Error::BadHeader);
    }
    let (body, used) = inflate_limit(&data[2..], limit)?;
    let t = 2 + used;
    if t + 4 > data.len() {
        return Err(Error::Truncated);
    }
    if u32::from_be_bytes([data[t], data[t + 1], data[t + 2], data[t + 3]]) != adler32(&body) {
        return Err(Error::Checksum);
    }
    Ok(body)
}
