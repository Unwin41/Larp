//! Paket dosyaları: okuma, dizinleme (idx v2), yazma ve delta sıkıştırma.

use super::object::{Id, Kind, Res};
use super::os;
use crate::crypto::sha1::Sha1;
use crate::crypto::sha2::Hash;
use crate::deflate;
use crate::dil;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};

const OFS_DELTA: u8 = 6;
const REF_DELTA: u8 = 7;
/// Tek nesnenin açılmış boyu
pub const MAX_OBJECT: usize = 1 << 30;
/// Açılmış delta tabanları için bellek
const CACHE: usize = 24 << 20;
const MAX_CHAIN: usize = 4096;

fn bad() -> String {
    dil!("paket dosyası bozuk", "the pack file is corrupt").to_string()
}

fn be32(d: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(d[at..at + 4].try_into().unwrap())
}

/// zlib akışını açar; (veri, tüketilen bayt)
pub fn unzlib(d: &[u8], limit: usize) -> Res<(Vec<u8>, usize)> {
    let err = || dil!("sıkıştırılmış veri bozuk", "the compressed data is corrupt").to_string();
    if d.len() < 6 || d[0] & 0x0f != 8 || d[1] & 0x20 != 0 {
        return Err(err());
    }
    let (body, used) = deflate::inflate_limit(&d[2..], limit).map_err(|_| err())?;
    let t = 2 + used;
    if t + 4 > d.len() || be32(d, t) != deflate::adler32(&body) {
        return Err(err());
    }
    Ok((body, t + 4))
}

/// Paketteki girdinin başlığı
struct Header {
    kind: u8,
    size: usize,
    base: Base,
    /// Sıkıştırılmış verinin başı (girdinin başına göre)
    data: usize,
}

enum Base {
    None,
    /// Geriye doğru uzaklık
    Back(u64),
    Id(Id),
}

fn header(d: &[u8]) -> Option<Header> {
    let mut i = 0;
    let mut b = *d.first()?;
    let kind = (b >> 4) & 7;
    let mut size = (b & 15) as u64;
    let mut shift = 4;
    while b & 0x80 != 0 {
        i += 1;
        b = *d.get(i)?;
        size |= ((b & 0x7f) as u64).checked_shl(shift).filter(|_| shift < 57)?;
        shift += 7;
    }
    i += 1;
    let base = match kind {
        OFS_DELTA => {
            let mut b = *d.get(i)?;
            let mut v = (b & 0x7f) as u64;
            while b & 0x80 != 0 {
                i += 1;
                b = *d.get(i)?;
                v = v.checked_add(1)?.checked_mul(128)? | (b & 0x7f) as u64;
            }
            i += 1;
            Base::Back(v)
        }
        REF_DELTA => {
            i += 20;
            Base::Id(Id::from(d.get(i - 20..i)?))
        }
        _ => Base::None,
    };
    Some(Header { kind, size: usize::try_from(size).ok().filter(|&s| s <= MAX_OBJECT)?, base, data: i })
}

/// Delta komutlarını tabana uygular.
pub fn apply(base: &[u8], delta: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0;
    let mut varint = || -> Option<usize> {
        let (mut v, mut s) = (0usize, 0);
        loop {
            let b = *delta.get(i)?;
            i += 1;
            v |= ((b & 0x7f) as usize).checked_shl(s).filter(|_| s < 57)?;
            s += 7;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
    };
    if varint()? != base.len() {
        return None;
    }
    let size = varint().filter(|&s| s <= MAX_OBJECT)?;
    let mut out = Vec::with_capacity(size);
    while i < delta.len() {
        let op = delta[i];
        i += 1;
        if op & 0x80 != 0 {
            let mut take = |bits: core::ops::Range<u32>| -> Option<usize> {
                let mut v = 0;
                for (k, b) in bits.enumerate() {
                    if op & (1 << b) != 0 {
                        v |= (*delta.get(i)? as usize) << (8 * k);
                        i += 1;
                    }
                }
                Some(v)
            };
            let off = take(0..4)?;
            let len = take(4..7).map(|n| if n == 0 { 0x10000 } else { n })?;
            out.extend_from_slice(base.get(off..off + len)?);
        } else if op == 0 {
            return None;
        } else {
            out.extend_from_slice(delta.get(i..i + op as usize)?);
            i += op as usize;
        }
        if out.len() > size {
            return None;
        }
    }
    (out.len() == size).then_some(out)
}

type Data = Rc<Vec<u8>>;

/// Diskteki bir paket ve dizini
pub struct Pack {
    pub path: String,
    file: os::File,
    size: u64,
    idx: Vec<u8>,
    pub count: usize,
    /// Sıralı girdi başları (sıkıştırılmış uzunluğu bulmak için)
    starts: OnceCell<Vec<u64>>,
    cache: RefCell<(VecDeque<(u64, Kind, Data)>, usize)>,
}

impl Pack {
    /// `path`: uzantısız yol
    pub fn open(path: &str) -> Res<Pack> {
        let idx = os::read(&format!("{path}.idx"))?;
        let file = os::File::open(&format!("{path}.pack"))?;
        let size = file.len()?;
        if idx.len() < 8 + 1024 + 40 || idx[..8] != *b"\xfftOc\0\0\0\x02" || size < 32 {
            return Err(format!("{path}: {}", bad()));
        }
        let count = be32(&idx, 8 + 255 * 4) as usize;
        if idx.len() < 8 + 1024 + count * 28 + 40 {
            return Err(format!("{path}: {}", bad()));
        }
        Ok(Pack { path: path.into(), file, size, idx, count, starts: OnceCell::new(), cache: RefCell::default() })
    }

    pub fn id(&self, i: usize) -> Id {
        Id::from(&self.idx[8 + 1024 + i * 20..])
    }

    fn offset(&self, i: usize) -> Res<u64> {
        let t = 8 + 1024 + self.count * 24;
        let v = be32(&self.idx, t + i * 4);
        if v & 0x8000_0000 == 0 {
            return Ok(v as u64);
        }
        let at = t + self.count * 4 + (v & 0x7fff_ffff) as usize * 8;
        self.idx.get(at..at + 8).map(|b| u64::from_be_bytes(b.try_into().unwrap())).ok_or_else(bad)
    }

    /// `id`den küçük olmayan ilk girdi
    pub fn lower(&self, id: &Id) -> usize {
        let fan = |b: usize| be32(&self.idx, 8 + b * 4) as usize;
        let b = id.0[0] as usize;
        let (mut lo, mut hi) = (if b == 0 { 0 } else { fan(b - 1) }, fan(b).min(self.count));
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.id(mid) < *id {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    pub fn find(&self, id: &Id) -> Option<usize> {
        let i = self.lower(id);
        (i < self.count && self.id(i) == *id).then_some(i)
    }

    /// Girdinin ham baytları
    fn raw(&self, off: u64) -> Res<Vec<u8>> {
        let starts = self.starts.get_or_init(|| {
            let mut v: Vec<u64> = (0..self.count).filter_map(|i| self.offset(i).ok()).collect();
            v.push(self.size - 20);
            v.sort_unstable();
            v
        });
        let end = starts.partition_point(|&s| s <= off);
        let end = *starts.get(end).ok_or_else(bad)?;
        let mut buf = alloc::vec![0; usize::try_from(end - off).ok().filter(|&n| n <= MAX_OBJECT).ok_or_else(bad)?];
        self.file.read_at(off, &mut buf)?;
        Ok(buf)
    }

    pub fn read(&self, i: usize) -> Res<(Kind, Data)> {
        self.read_at(self.offset(i)?)
    }

    fn read_at(&self, off: u64) -> Res<(Kind, Data)> {
        let mut chain: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut at = off;
        let (kind, mut data) = loop {
            if let Some(c) = self.cached(at) {
                break c;
            }
            let raw = self.raw(at)?;
            let h = header(&raw).ok_or_else(bad)?;
            let (body, _) = unzlib(&raw[h.data..], h.size)?;
            if body.len() != h.size || chain.len() > MAX_CHAIN {
                return Err(bad());
            }
            let base = match h.base {
                Base::None => {
                    let d = (Kind::from_num(h.kind).ok_or_else(bad)?, Rc::new(body));
                    self.keep(at, d.0, &d.1);
                    break d;
                }
                Base::Back(n) => at.checked_sub(n).filter(|_| n > 0).ok_or_else(bad)?,
                Base::Id(id) => self.offset(self.find(&id).ok_or_else(bad)?)?,
            };
            chain.push((at, body));
            at = base;
        };
        while let Some((at, delta)) = chain.pop() {
            data = Rc::new(apply(&data, &delta).ok_or_else(bad)?);
            self.keep(at, kind, &data);
        }
        Ok((kind, data))
    }

    fn cached(&self, off: u64) -> Option<(Kind, Data)> {
        self.cache.borrow().0.iter().rev().find(|c| c.0 == off).map(|c| (c.1, c.2.clone()))
    }

    fn keep(&self, off: u64, kind: Kind, d: &Data) {
        let mut c = self.cache.borrow_mut();
        if d.len() > CACHE / 4 {
            return;
        }
        c.1 += d.len() + 64;
        c.0.push_back((off, kind, d.clone()));
        while c.1 > CACHE || c.0.len() > 512 {
            let Some(old) = c.0.pop_front() else { break };
            c.1 -= old.2.len() + 64;
        }
    }
}

/// Paketteki bir girdi (dizin yazmak için)
pub struct Item {
    pub id: Id,
    pub crc: u32,
    pub off: u64,
}

/// Gelen paketi baştan sona okuyup doğrular. `tell(biten, toplam, delta mı)`
pub fn index(d: &[u8], tell: &mut dyn FnMut(usize, usize, bool)) -> Res<Vec<Item>> {
    if d.len() < 32 || d[..4] != *b"PACK" || !matches!(be32(d, 4), 2 | 3) {
        return Err(bad());
    }
    let end = d.len() - 20;
    let mut h = Sha1::new();
    h.update(&d[..end]);
    if h.finish() != d[end..] {
        return Err(bad());
    }
    let n = be32(d, 8) as usize;
    // Girdi en az birkaç bayttır: uydurma sayıya bellek ayırma
    if n > end / 6 {
        return Err(bad());
    }
    struct Raw {
        off: usize,
        data: usize,
        end: usize,
        size: usize,
        id: Id,
    }
    let mut raws: Vec<Raw> = Vec::with_capacity(n);
    let mut whole: Vec<(usize, Kind)> = Vec::new();
    // Tabanına göre deltalar: girdi sırası ya da kimlik
    let mut by_off: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut by_id: BTreeMap<Id, Vec<usize>> = BTreeMap::new();
    let mut at = 12;
    for i in 0..n {
        let e = header(&d[at..end]).ok_or_else(bad)?;
        let (body, used) = unzlib(&d[at + e.data..end], e.size)?;
        if body.len() != e.size {
            return Err(bad());
        }
        let mut id = Id::ZERO;
        match e.base {
            Base::None => {
                let k = Kind::from_num(e.kind).ok_or_else(bad)?;
                id = Id::of(k, &body);
                whole.push((i, k));
            }
            Base::Back(b) => {
                let base = at.checked_sub(b as usize).ok_or_else(bad)?;
                let j = raws.binary_search_by_key(&base, |r: &Raw| r.off).map_err(|_| bad())?;
                by_off.entry(j).or_default().push(i);
            }
            Base::Id(b) => by_id.entry(b).or_default().push(i),
        }
        let stop = at + e.data + used;
        raws.push(Raw { off: at, data: at + e.data, end: stop, size: e.size, id });
        at = stop;
        tell(i + 1, n, false);
    }
    if at != end {
        return Err(bad());
    }
    // Her tam nesneden başlayıp üzerine kurulan deltaları derinlemesine çöz
    let (total, mut done) = (n - whole.len(), 0);
    for (i, kind) in whole {
        let kids = |i: usize, id: &Id, o: &mut BTreeMap<usize, Vec<usize>>, r: &mut BTreeMap<Id, Vec<usize>>| -> Vec<usize> {
            let mut v = o.remove(&i).unwrap_or_default();
            v.extend(r.remove(id).unwrap_or_default());
            v
        };
        let k = kids(i, &raws[i].id, &mut by_off, &mut by_id);
        if k.is_empty() {
            continue;
        }
        let open = |r: &Raw| unzlib(&d[r.data..end], r.size).map(|x| x.0);
        let mut stack = alloc::vec![(Rc::new(open(&raws[i])?), k)];
        while let Some((base, list)) = stack.last_mut() {
            let Some(j) = list.pop() else {
                stack.pop();
                continue;
            };
            let base = base.clone();
            let data = apply(&base, &open(&raws[j])?).ok_or_else(bad)?;
            raws[j].id = Id::of(kind, &data);
            done += 1;
            tell(done, total, true);
            let k = kids(j, &raws[j].id, &mut by_off, &mut by_id);
            if !k.is_empty() {
                stack.push((Rc::new(data), k));
            }
        }
    }
    if done != total {
        return Err(bad());
    }
    Ok(raws.iter().map(|r| Item { id: r.id, crc: deflate::crc32(&d[r.off..r.end]), off: r.off as u64 }).collect())
}

/// idx v2 dosyasının içeriği
pub fn make_index(items: &mut [Item], pack_sum: &[u8]) -> Vec<u8> {
    items.sort_by_key(|i| i.id);
    let mut out = b"\xfftOc\0\0\0\x02".to_vec();
    let mut n = 0;
    for b in 0..256 {
        n += items[n..].iter().take_while(|i| i.id.0[0] as usize == b).count();
        out.extend_from_slice(&(n as u32).to_be_bytes());
    }
    for i in items.iter() {
        out.extend_from_slice(&i.id.0);
    }
    for i in items.iter() {
        out.extend_from_slice(&i.crc.to_be_bytes());
    }
    let mut big = Vec::new();
    for i in items.iter() {
        let v = if i.off < 0x8000_0000 {
            i.off as u32
        } else {
            big.extend_from_slice(&i.off.to_be_bytes());
            0x8000_0000 | (big.len() / 8 - 1) as u32
        };
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(&big);
    out.extend_from_slice(pack_sum);
    let sum = Sha1::digest(&out);
    out.extend_from_slice(&sum);
    out
}

// ───────────────────────────── Yazma ─────────────────────────────

const BLOCK: usize = 16;

/// Tabanın 16 baytlık bloklarının özetinden konumlarına
struct Blocks {
    table: Vec<u32>,
    mask: usize,
}

fn hash(b: &[u8]) -> usize {
    let a = u64::from_le_bytes(b[..8].try_into().unwrap());
    let c = u64::from_le_bytes(b[8..16].try_into().unwrap());
    let h = (a ^ c.rotate_left(29)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (h >> 32) as usize
}

impl Blocks {
    fn new(base: &[u8]) -> Blocks {
        let n = (base.len() / BLOCK * 2).next_power_of_two().max(16);
        let mut table = alloc::vec![u32::MAX; n];
        // Sondan başa: aynı bloklardan ilki kalır
        for (i, b) in base.chunks_exact(BLOCK).enumerate().rev() {
            table[hash(b) & (n - 1)] = (i * BLOCK) as u32;
        }
        Blocks { table, mask: n - 1 }
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: usize) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// `base`den `data`ya giden delta; `limit`i aşarsa None
fn delta(base: &[u8], blocks: &Blocks, data: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    put_varint(&mut out, base.len());
    put_varint(&mut out, data.len());
    fn literal(out: &mut Vec<u8>, d: &[u8]) {
        for c in d.chunks(127) {
            out.push(c.len() as u8);
            out.extend_from_slice(c);
        }
    }
    let (mut i, mut start) = (0, 0);
    while i + BLOCK <= data.len() {
        let p = blocks.table[hash(&data[i..i + BLOCK]) & blocks.mask] as usize;
        if p >= base.len() || base[p..p + BLOCK] != data[i..i + BLOCK] {
            i += 1;
            if out.len() + (i - start) > limit {
                return None;
            }
            continue;
        }
        let mut back = 0;
        while i - back > start && p > back && base[p - back - 1] == data[i - back - 1] {
            back += 1;
        }
        let mut len = BLOCK;
        while p + len < base.len() && i + len < data.len() && base[p + len] == data[i + len] {
            len += 1;
        }
        literal(&mut out, &data[start..i - back]);
        let (mut from, mut left) = (p - back, len + back);
        i += len;
        start = i;
        while left > 0 {
            let n = left.min(0xffff);
            let op = out.len();
            out.push(0x80);
            for (k, b) in (from as u32).to_le_bytes().into_iter().enumerate().chain((n as u32).to_le_bytes().into_iter().take(2).enumerate().map(|(k, b)| (k + 4, b))) {
                if b != 0 {
                    out[op] |= 1 << k;
                    out.push(b);
                }
            }
            from += n;
            left -= n;
        }
        if out.len() > limit {
            return None;
        }
    }
    literal(&mut out, &data[start..]);
    (out.len() <= limit).then_some(out)
}

fn put_header(out: &mut Vec<u8>, kind: u8, mut size: usize) {
    let mut b = (kind << 4) | (size & 15) as u8;
    size >>= 4;
    while size > 0 {
        out.push(b | 0x80);
        b = size as u8 & 0x7f;
        size >>= 7;
    }
    out.push(b);
}

/// Gönderilecek nesne; `hint` benzerleri yan yana getirir (dosya yolu).
pub struct Wanted {
    pub id: Id,
    pub kind: Kind,
    pub hint: String,
}

/// Nesneleri tek pakette toplar. Girdiler konumlarıyla döner; son 20 bayt
/// paketin özetidir.
pub fn build(list: &mut [Wanted], read: &dyn Fn(&Id) -> Res<Data>, tell: &mut dyn FnMut(usize, usize)) -> Res<(Vec<u8>, Vec<Item>)> {
    struct Recent {
        kind: Kind,
        off: u64,
        depth: u32,
        data: Data,
        blocks: Blocks,
    }
    // Benzer dosyalar yan yana: önce tür, sonra adın sonu
    list.sort_by(|a, b| (a.kind, a.hint.rsplit('/').next(), &a.hint).cmp(&(b.kind, b.hint.rsplit('/').next(), &b.hint)));
    let mut out = b"PACK\0\0\0\x02".to_vec();
    out.extend_from_slice(&(list.len() as u32).to_be_bytes());
    let mut items = Vec::with_capacity(list.len());
    let mut recent: VecDeque<Recent> = VecDeque::new();
    let total = list.len();
    for (n, w) in list.iter().enumerate() {
        let data = read(&w.id)?;
        let off = out.len() as u64;
        let mut best: Option<(Vec<u8>, u64, u32)> = None;
        let usable = data.len() >= 64 && data.len() < 32 << 20;
        if usable {
            for r in recent.iter().rev().filter(|r| r.kind == w.kind && r.depth < 40 && r.data.len() / 32 <= data.len()) {
                let limit = best.as_ref().map_or(data.len() / 2, |b| b.0.len().saturating_sub(1));
                if let Some(d) = delta(&r.data, &r.blocks, &data, limit) {
                    best = Some((d, r.off, r.depth + 1));
                }
            }
        }
        let depth = best.as_ref().map_or(0, |b| b.2);
        match best {
            Some((d, base, _)) => {
                put_header(&mut out, OFS_DELTA, d.len());
                let mut v = off - base;
                let mut b = [0u8; 10];
                let mut i = 9;
                b[i] = v as u8 & 0x7f;
                while v >= 0x80 {
                    v = (v >> 7) - 1;
                    i -= 1;
                    b[i] = v as u8 | 0x80;
                }
                out.extend_from_slice(&b[i..]);
                out.extend_from_slice(&deflate::zlib_compress(&d, 6));
            }
            None => {
                put_header(&mut out, w.kind as u8, data.len());
                out.extend_from_slice(&deflate::zlib_compress(&data, 6));
            }
        }
        items.push(Item { id: w.id, crc: deflate::crc32(&out[off as usize..]), off });
        if usable {
            let blocks = Blocks::new(&data);
            recent.push_back(Recent { kind: w.kind, off, depth, data, blocks });
            if recent.len() > 8 {
                recent.pop_front();
            }
        }
        tell(n + 1, total);
    }
    let sum = Sha1::digest(&out);
    out.extend_from_slice(&sum);
    Ok((out, items))
}
