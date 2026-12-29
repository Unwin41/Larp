//! Git nesneleri: kimlik, ağaç, işleme (commit), etiket ve kişi satırları.

use crate::crypto::sha1::Sha1;
use crate::crypto::sha2::Hash;
use crate::dil;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

pub type Res<T> = Result<T, String>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Id(pub [u8; 20]);

impl Id {
    pub const ZERO: Id = Id([0; 20]);

    pub fn parse(s: &str) -> Option<Id> {
        let b = s.as_bytes();
        if b.len() != 40 {
            return None;
        }
        let mut out = [0; 20];
        for (o, p) in out.iter_mut().zip(b.chunks(2)) {
            *o = (digit(p[0])? << 4) | digit(p[1])?;
        }
        Some(Id(out))
    }

    pub fn from(b: &[u8]) -> Id {
        Id(b[..20].try_into().unwrap())
    }

    pub fn of(kind: Kind, data: &[u8]) -> Id {
        let mut h = Sha1::new();
        h.update(format!("{} {}\0", kind.name(), data.len()).as_bytes());
        h.update(data);
        Id::from(&h.finish())
    }

    pub fn is_zero(&self) -> bool {
        self.0 == [0; 20]
    }
}

fn digit(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{self}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Kind {
    Commit = 1,
    Tree = 2,
    Blob = 3,
    Tag = 4,
}

impl Kind {
    pub fn name(self) -> &'static str {
        ["commit", "tree", "blob", "tag"][self as usize - 1]
    }

    pub fn parse(s: &str) -> Option<Kind> {
        [Kind::Commit, Kind::Tree, Kind::Blob, Kind::Tag].into_iter().find(|k| k.name() == s)
    }

    pub fn from_num(n: u8) -> Option<Kind> {
        [Kind::Commit, Kind::Tree, Kind::Blob, Kind::Tag].into_iter().find(|k| *k as u8 == n)
    }
}

pub mod mode {
    pub const TREE: u32 = 0o040000;
    pub const FILE: u32 = 0o100644;
    pub const EXEC: u32 = 0o100755;
    pub const LINK: u32 = 0o120000;
    /// Alt modül
    pub const COMMIT: u32 = 0o160000;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub mode: u32,
    pub name: String,
    pub id: Id,
}

impl Entry {
    pub fn is_tree(&self) -> bool {
        self.mode == mode::TREE
    }

    pub fn kind(&self) -> Kind {
        match self.mode {
            mode::TREE => Kind::Tree,
            mode::COMMIT => Kind::Commit,
            _ => Kind::Blob,
        }
    }
}

fn broken(what: &str) -> String {
    dil!(format!("bozuk nesne: {what}" => "corrupt object: {what}"))
}

pub fn parse_tree(mut d: &[u8]) -> Res<Vec<Entry>> {
    let mut out = Vec::new();
    while !d.is_empty() {
        let sp = d.iter().position(|&b| b == b' ').ok_or_else(|| broken("tree"))?;
        let nul = d.iter().position(|&b| b == 0).filter(|&n| n > sp && d.len() > n + 20).ok_or_else(|| broken("tree"))?;
        let mode = core::str::from_utf8(&d[..sp]).ok().and_then(|m| u32::from_str_radix(m, 8).ok()).ok_or_else(|| broken("tree"))?;
        // Eski sürümlerin yazdığı 100664 gibi kipler
        let mode = match mode & 0o170000 {
            0o100000 => {
                if mode & 0o100 != 0 {
                    mode::EXEC
                } else {
                    mode::FILE
                }
            }
            m => m,
        };
        let name = String::from_utf8(d[sp + 1..nul].to_vec())
            .map_err(|_| dil!("adı UTF-8 olmayan dosyalar desteklenmiyor", "file names that are not UTF-8 are not supported").to_string())?;
        out.push(Entry { mode, name, id: Id::from(&d[nul + 1..]) });
        d = &d[nul + 21..];
    }
    Ok(out)
}

/// Ağaçtaki sıra: dizin adları sonlarında `/` varmış gibi karşılaştırılır.
pub fn tree_order(a: (&str, bool), b: (&str, bool)) -> core::cmp::Ordering {
    let key = |(n, d): (&'_ str, bool)| -> Vec<u8> { n.bytes().chain(d.then_some(b'/')).collect() };
    key(a).cmp(&key(b))
}

pub fn write_tree(entries: &mut [Entry]) -> Vec<u8> {
    entries.sort_by(|a, b| tree_order((&a.name, a.is_tree()), (&b.name, b.is_tree())));
    let mut out = Vec::new();
    for e in entries {
        out.extend_from_slice(format!("{:o} {}\0", e.mode, e.name).as_bytes());
        out.extend_from_slice(&e.id.0);
    }
    out
}

/// `Ad Soyad <posta> saniye +0300`
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Person {
    pub name: String,
    pub email: String,
    pub time: i64,
    /// Dakika
    pub zone: i32,
}

impl Person {
    pub fn parse(s: &str) -> Person {
        let (name, rest) = s.split_once('<').unwrap_or((s, ""));
        let (email, when) = rest.rsplit_once('>').unwrap_or((rest, ""));
        let mut w = when.split_whitespace();
        let time = w.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        let zone = w.next().and_then(parse_zone).unwrap_or(0);
        Person { name: name.trim().into(), email: email.into(), time, zone }
    }

    pub fn date(&self) -> String {
        date(self.time, self.zone)
    }
}

impl fmt::Display for Person {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} <{}> {} {}", self.name, self.email, self.time, zone(self.zone))
    }
}

pub fn parse_zone(z: &str) -> Option<i32> {
    let n: i32 = z.parse().ok()?;
    (z.len() == 5 && n.abs() <= 1400 && n % 100 < 60).then(|| n / 100 * 60 + n % 100)
}

pub fn zone(m: i32) -> String {
    format!("{}{:02}{:02}", if m < 0 { '-' } else { '+' }, m.abs() / 60, m.abs() % 60)
}

/// (yıl, ay 1-12, gün, haftanın günü 0=pazar, gündeki saniye)
pub fn civil(t: i64) -> (i64, usize, i64, usize, i64) {
    let (days, secs) = (t.div_euclid(86400), t.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m as usize, doy - (153 * mp + 2) / 5 + 1, (days + 4).rem_euclid(7) as usize, secs)
}

pub fn date(t: i64, z: i32) -> String {
    let (y, m, d, w, s) = civil(t.saturating_add(z as i64 * 60).clamp(-62_000_000_000, 250_000_000_000));
    let day = dil!("PazPztSalÇarPerCumCmt", "SunMonTueWedThuFriSat");
    let month = dil!("OcaŞubMarNisMayHazTemAğuEylEkiKasAra", "JanFebMarAprMayJunJulAugSepOctNovDec");
    let three = |s: &str, i: usize| -> String { s.chars().skip(i * 3).take(3).collect() };
    format!("{} {} {d} {:02}:{:02}:{:02} {y} {}", three(day, w), three(month, m - 1), s / 3600, s / 60 % 60, s % 60, zone(z))
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub tree: Id,
    pub parents: Vec<Id>,
    /// Ham kişi satırları
    pub author: String,
    pub committer: String,
    pub message: String,
}

impl Commit {
    pub fn parse(d: &[u8]) -> Res<Commit> {
        let (head, message) = split_header(d);
        let mut c = Commit { tree: Id::ZERO, parents: Vec::new(), author: String::new(), committer: String::new(), message };
        for l in head.split('\n') {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            match k {
                "tree" => c.tree = Id::parse(v).ok_or_else(|| broken("commit"))?,
                "parent" => c.parents.push(Id::parse(v).ok_or_else(|| broken("commit"))?),
                "author" => c.author = v.into(),
                "committer" => c.committer = v.into(),
                // gpgsig, encoding, mergetag: gösterilmez
                _ => {}
            }
        }
        Ok(c)
    }

    pub fn write(&self) -> Vec<u8> {
        let mut s = format!("tree {}\n", self.tree);
        for p in &self.parents {
            s += &format!("parent {p}\n");
        }
        s += &format!("author {}\ncommitter {}\n\n{}", self.author, self.committer, self.message);
        s.into_bytes()
    }

    pub fn time(&self) -> i64 {
        Person::parse(&self.committer).time
    }

    /// İletinin ilk paragrafı, tek satırda
    pub fn subject(&self) -> String {
        subject(&self.message)
    }
}

pub fn subject(m: &str) -> String {
    let l: Vec<&str> = m.trim_start_matches('\n').lines().take_while(|l| !l.trim().is_empty()).map(str::trim).collect();
    l.join(" ")
}

pub struct Tag {
    pub object: Id,
    pub kind: Kind,
    pub name: String,
    pub tagger: String,
    pub message: String,
}

impl Tag {
    pub fn parse(d: &[u8]) -> Res<Tag> {
        let (head, message) = split_header(d);
        let get = |k: &str| head.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(' ')).unwrap_or("");
        let object = Id::parse(get("object")).ok_or_else(|| broken("tag"))?;
        let kind = Kind::parse(get("type")).ok_or_else(|| broken("tag"))?;
        Ok(Tag { object, kind, name: get("tag").into(), tagger: get("tagger").into(), message })
    }

    pub fn write(&self) -> Vec<u8> {
        format!("object {}\ntype {}\ntag {}\ntagger {}\n\n{}", self.object, self.kind.name(), self.name, self.tagger, self.message).into_bytes()
    }
}

fn split_header(d: &[u8]) -> (String, String) {
    let n = d.windows(2).position(|w| w == b"\n\n").unwrap_or(d.len());
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (text(&d[..n]), text(d.get(n + 2..).unwrap_or(&[])))
}
