//! Hazırlık alanı (`.git/index`, sürüm 2-4).

use super::object::{Entry as TreeEntry, Id, Kind, Res, mode, write_tree};
use super::os::{self, Meta};
use super::repo::Repo;
use crate::crypto::sha1::Sha1;
use crate::crypto::sha2::Hash;
use crate::dil;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Clone, Debug)]
pub struct Entry {
    pub ctime: u32,
    pub mtime: u32,
    pub ino: u32,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u32,
    pub id: Id,
    /// `git add -N`: içeriği henüz eklenmedi
    pub intent: bool,
}

impl Entry {
    /// Dosya bilgisi bilinmeyen girdi (sonraki karşılaştırma içeriğe bakar)
    pub fn bare(mode: u32, id: Id) -> Entry {
        Entry { ctime: 0, mtime: 0, ino: 0, mode, uid: 0, gid: 0, size: 0, id, intent: false }
    }

    pub fn with(mode: u32, id: Id, m: &Meta) -> Entry {
        Entry { ctime: m.ctime, mtime: m.mtime, ino: m.ino, mode, uid: m.uid, gid: m.gid, size: m.size as u32, id, intent: false }
    }

    pub fn same_file(&self, m: &Meta) -> bool {
        (self.ctime, self.mtime, self.ino, self.uid, self.gid, self.size) == (m.ctime, m.mtime, m.ino, m.uid, m.gid, m.size as u32)
    }
}

#[derive(Default, Clone)]
pub struct Index {
    /// (yol, aşama): 0 olağan; birleştirme çakışmasında 1 ata, 2 bizimki, 3 onlarınki
    pub entries: BTreeMap<(String, u16), Entry>,
    /// Dosyanın yazıldığı zaman: o saniyede değişen dosyalara güvenilmez
    pub written: u32,
}

impl Index {
    pub fn load(repo: &Repo) -> Res<Index> {
        let p = repo.path("index");
        let Some(m) = os::stat(&p) else { return Ok(Index::default()) };
        let mut i = Index::parse(&os::read(&p)?).ok_or_else(|| dil!("dizin dosyası (index) bozuk", "the index file is corrupt").to_string())?;
        i.written = m.mtime;
        Ok(i)
    }

    pub fn parse(d: &[u8]) -> Option<Index> {
        let end = d.len().checked_sub(20)?;
        let n32 = |at: usize| d.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
        if end < 12 || d[..4] != *b"DIRC" || (d[end..] != [0; 20] && Sha1::digest(&d[..end]) != d[end..]) {
            return None;
        }
        let version = n32(4).filter(|v| (2..=4).contains(v))?;
        let mut out = Index::default();
        let mut at = 12;
        let mut last = Vec::new();
        for _ in 0..n32(8)? {
            let start = at;
            let flags = u16::from_be_bytes(d.get(at + 60..at + 62)?.try_into().ok()?);
            let e = Entry {
                ctime: n32(at)?,
                mtime: n32(at + 8)?,
                ino: n32(at + 20)?,
                mode: n32(at + 24)?,
                uid: n32(at + 28)?,
                gid: n32(at + 32)?,
                size: n32(at + 36)?,
                id: Id::from(&d[at + 40..at + 60]),
                intent: flags & 0x4000 != 0 && d.get(at + 62)? & 0x20 != 0,
            };
            at += if flags & 0x4000 != 0 { 64 } else { 62 };
            if version == 4 {
                let (mut strip, mut b) = (0usize, *d.get(at)?);
                strip |= (b & 0x7f) as usize;
                while b & 0x80 != 0 {
                    at += 1;
                    b = *d.get(at)?;
                    strip = (strip.checked_add(1)?.checked_mul(128)?) | (b & 0x7f) as usize;
                }
                at += 1;
                last.truncate(last.len().checked_sub(strip)?);
            } else {
                last.clear();
            }
            let len = d.get(at..end)?.iter().position(|b| *b == 0)?;
            last.extend_from_slice(&d[at..at + len]);
            at += len + 1;
            if version != 4 {
                at = start + (at - 1 - start + 8) / 8 * 8;
            }
            out.entries.insert((String::from_utf8(last.clone()).ok()?, (flags >> 12) & 3), e);
        }
        // Küçük harfle başlayan uzantılar anlaşılmadan geçilemez
        while at + 8 <= end {
            if !d[at].is_ascii_uppercase() {
                return None;
            }
            at += 8 + n32(at + 4)? as usize;
        }
        Some(out)
    }

    pub fn bytes(&self) -> Vec<u8> {
        let ext = self.entries.values().any(|e| e.intent);
        let mut d = b"DIRC\0\0\0".to_vec();
        d.push(if ext { 3 } else { 2 });
        d.extend_from_slice(&(self.entries.len() as u32).to_be_bytes());
        for ((path, stage), e) in &self.entries {
            let start = d.len();
            for v in [e.ctime, 0, e.mtime, 0, 0, e.ino, e.mode, e.uid, e.gid, e.size] {
                d.extend_from_slice(&v.to_be_bytes());
            }
            d.extend_from_slice(&e.id.0);
            let flags = (stage << 12) | path.len().min(0xfff) as u16 | if e.intent { 0x4000 } else { 0 };
            d.extend_from_slice(&flags.to_be_bytes());
            if e.intent {
                d.extend_from_slice(&[0x20, 0]);
            }
            d.extend_from_slice(path.as_bytes());
            d.resize(start + (d.len() - start + 8) / 8 * 8, 0);
        }
        let sum = Sha1::digest(&d);
        d.extend_from_slice(&sum);
        d
    }

    pub fn save(&self, repo: &Repo) -> Res<()> {
        let (p, lock) = (repo.path("index"), repo.path("index.lock"));
        if !os::create_new(&lock, &self.bytes())? {
            return Err(dil!(format!("{lock} var: başka bir git çalışıyor olabilir" => "{lock} exists: another git process may be running")));
        }
        os::rename(&lock, &p)
    }

    pub fn get(&self, path: &str, stage: u16) -> Option<&Entry> {
        self.entries.get(&(path.to_string(), stage))
    }

    /// Yolun bütün aşamalarını siler.
    pub fn remove(&mut self, path: &str) -> bool {
        (0..4).fold(false, |r, s| self.entries.remove(&(path.to_string(), s)).is_some() | r)
    }

    /// Dizinin altındaki yollar
    pub fn under(&self, dir: &str) -> Vec<String> {
        let p = format!("{dir}/");
        self.entries.range((p.clone(), 0)..).take_while(|(k, _)| k.0.starts_with(&p)).map(|(k, _)| k.0.clone()).collect()
    }

    /// Ekler; dosyayla aynı addaki dizin ya da tersi varsa onlar gider.
    pub fn insert(&mut self, path: &str, e: Entry) {
        self.remove(path);
        for p in self.under(path) {
            self.remove(&p);
        }
        for (i, _) in path.match_indices('/') {
            self.remove(&path[..i]);
        }
        self.entries.insert((path.into(), 0), e);
    }

    pub fn conflicts(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.entries.keys().filter(|k| k.1 != 0).map(|k| k.0.as_str()).collect();
        v.dedup();
        v
    }

    /// Çakışmasız girdiler
    pub fn files(&self) -> BTreeMap<String, (u32, Id)> {
        self.entries.iter().filter(|(k, e)| k.1 == 0 && !e.intent).map(|(k, e)| (k.0.clone(), (e.mode, e.id))).collect()
    }

    /// Ağaç nesnelerini yazar.
    pub fn write_tree(&self, repo: &Repo) -> Res<Id> {
        if let Some(c) = self.conflicts().first() {
            return Err(dil!(format!("{c} çakışması çözülmemiş" => "{c} is unmerged")));
        }
        write_files(repo, &self.files())
    }
}

/// Dosya listesinden ağaç nesneleri
pub fn write_files(repo: &Repo, files: &BTreeMap<String, (u32, Id)>) -> Res<Id> {
    // Açık dizinler: (ad, girdiler)
    let mut stack: Vec<(String, Vec<TreeEntry>)> = alloc::vec![(String::new(), Vec::new())];
    fn close(repo: &Repo, stack: &mut Vec<(String, Vec<TreeEntry>)>) -> Res<Id> {
        let (name, mut l) = stack.pop().unwrap();
        let id = repo.write(Kind::Tree, &write_tree(&mut l))?;
        if let Some(up) = stack.last_mut() {
            up.1.push(TreeEntry { mode: mode::TREE, name, id });
        }
        Ok(id)
    }
    // `a.txt` ile `a/b` sırası karışmasın diye bileşenlere göre
    let mut list: Vec<(Vec<&str>, &(u32, Id))> = files.iter().map(|(p, e)| (p.split('/').collect(), e)).collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    for (parts, e) in list {
        let (name, dirs) = parts.split_last().unwrap();
        let same = stack[1..].iter().zip(dirs).take_while(|(s, d)| s.0 == **d).count();
        while stack.len() > same + 1 {
            close(repo, &mut stack)?;
        }
        stack.extend(dirs[same..].iter().map(|d| (d.to_string(), Vec::new())));
        stack.last_mut().unwrap().1.push(TreeEntry { mode: e.0, name: name.to_string(), id: e.1 });
    }
    loop {
        let id = close(repo, &mut stack)?;
        if stack.is_empty() {
            return Ok(id);
        }
    }
}
