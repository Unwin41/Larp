//! FAT32 dosya sistemi (okuma + yazma, uzun dosya adları).
//!
//! Disk düzeni: önyükleme sektörü (BPB) → ayrılmış sektörler → FAT kopyaları →
//! veri alanı (kümeler). Dosya ve dizinler küme zincirleriyle tutulur; dizinler
//! 32 baytlık girdilerden oluşur. Uzun adlar (VFAT/LFN) kısa ad girdisinden
//! önce gelen özel girdilerde UTF-16 olarak saklanır.
//!
//! Eşzamanlılık: her dosya sistemi tek bir uyuyan kilitle korunur (bütün disk
//! erişimi zaten blok önbelleğinden geçer).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicUsize, Ordering};

use larp_abi::{Stat, errno::*};
use log::{info, warn};

use super::{DirEntry, FileType, Inode, KResult, alloc_inode_number};
use crate::block::Disk;
use crate::sync::Mutex;

const ATTR_READ_ONLY: u8 = 0x01;
const ATTR_HIDDEN: u8 = 0x02;
const ATTR_SYSTEM: u8 = 0x04;
const ATTR_VOLUME: u8 = 0x08;
const ATTR_DIR: u8 = 0x10;
const ATTR_ARCHIVE: u8 = 0x20;
const ATTR_LFN: u8 = 0x0F;

const EOC: u32 = 0x0FFF_FFF8;
const FAT_MASK: u32 = 0x0FFF_FFFF;

static NEXT_FS_ID: AtomicUsize = AtomicUsize::new(2000);

/// Dosya sisteminin değişmez geometrisi.
pub struct FatFs {
    disk: Arc<Disk>,
    fs_id: usize,
    cluster_size: u32,
    fat_start: u64,
    fat_bytes: u64,
    num_fats: u32,
    data_start: u64,
    total_clusters: u32,
    root_cluster: u32,
    fsinfo: Option<u64>,
    pub label: String,
    state: Mutex<FsState>,
    /// Değiştiren işlemleri sıralar (kilit sırası: op → meta → state).
    op: Mutex<()>,
}

struct FsState {
    free_hint: u32,
    free_count: u32,
    /// Açık inode'lar: dizin girdisinin konumu → inode
    inodes: BTreeMap<u64, Weak<FatInode>>,
}

/// Bir dizindeki ayrıştırılmış girdi.
#[derive(Clone)]
struct RawEntry {
    name: String,
    attr: u8,
    cluster: u32,
    size: u32,
    /// Kısa ad girdisinin dizin içindeki bayt ofseti
    sfn_off: u32,
    /// İlk (LFN dahil) girdinin ofseti
    first_off: u32,
    mtime: u64,
    ctime: u64,
}

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

// ───────────────────────────── Zaman ─────────────────────────────

fn fat_to_unix(date: u16, time: u16) -> u64 {
    if date == 0 {
        return 0;
    }
    let dt = crate::time::rtc::DateTime {
        year: 1980 + (date >> 9),
        month: ((date >> 5) & 0xF).clamp(1, 12) as u8,
        day: (date & 0x1F).max(1) as u8,
        hour: (time >> 11) as u8,
        minute: ((time >> 5) & 0x3F) as u8,
        second: ((time & 0x1F) * 2) as u8,
    };
    dt.to_unix()
}

fn unix_to_fat(t: u64) -> (u16, u16) {
    let dt = crate::time::rtc::DateTime::from_unix(t);
    let year = dt.year.clamp(1980, 2107);
    let date = ((year - 1980) << 9) | ((dt.month as u16) << 5) | dt.day as u16;
    let time = ((dt.hour as u16) << 11) | ((dt.minute as u16) << 5) | (dt.second as u16 / 2);
    (date, time)
}

// ───────────────────────────── Ad işlemleri ─────────────────────────────

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

fn lfn_checksum(sfn: &[u8; 11]) -> u8 {
    sfn.iter().fold(0u8, |sum, &c| {
        ((sum & 1) << 7).wrapping_add(sum >> 1).wrapping_add(c)
    })
}

fn sfn_to_string(e: &[u8]) -> String {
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

const SFN_INVALID: &[u8] = b"\"*+,/:;<=>?[\\]|";

/// Ad doğrudan 8.3 biçiminde saklanabiliyorsa (kısa ad, küçük harf bayrakları) döner.
fn exact_short_name(name: &str) -> Option<([u8; 11], u8)> {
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
fn generate_short_name(name: &str, existing: &[[u8; 11]]) -> [u8; 11] {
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

fn valid_name(name: &str) -> KResult<()> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(EINVAL);
    }
    if name.encode_utf16().count() > 255 {
        return Err(ENAMETOOLONG);
    }
    if name
        .chars()
        .any(|c| (c as u32) < 0x20 || "\"*/:<>?\\|".contains(c))
    {
        return Err(EINVAL);
    }
    Ok(())
}

// ───────────────────────────── Dosya sistemi ─────────────────────────────

impl FatFs {
    fn cluster_offset(&self, cluster: u32) -> u64 {
        self.data_start + (cluster as u64 - 2) * self.cluster_size as u64
    }

    fn valid_cluster(&self, c: u32) -> bool {
        c >= 2 && c < self.total_clusters + 2
    }

    fn fat_get(&self, cluster: u32) -> KResult<u32> {
        let mut b = [0u8; 4];
        self.disk
            .read_exact(self.fat_start + cluster as u64 * 4, &mut b)?;
        Ok(u32::from_le_bytes(b) & FAT_MASK)
    }

    fn fat_set(&self, cluster: u32, value: u32) -> KResult<()> {
        let off = cluster as u64 * 4;
        let mut b = [0u8; 4];
        self.disk.read_exact(self.fat_start + off, &mut b)?;
        let v = (u32::from_le_bytes(b) & !FAT_MASK) | (value & FAT_MASK);
        for i in 0..self.num_fats as u64 {
            self.disk
                .write_all(self.fat_start + i * self.fat_bytes + off, &v.to_le_bytes())?;
        }
        Ok(())
    }

    /// Bir zincirin kümelerini sırayla döner.
    fn chain(&self, start: u32) -> KResult<Vec<u32>> {
        let mut v = Vec::new();
        let mut c = start;
        while self.valid_cluster(c) {
            v.push(c);
            if v.len() > self.total_clusters as usize {
                warn!("FAT: döngüsel küme zinciri");
                return Err(EIO);
            }
            c = self.fat_get(c)?;
        }
        Ok(v)
    }

    /// Boş bir küme ayırır, zincir sonu işaretler, gerekirse `prev`'e bağlar.
    fn alloc_cluster(&self, prev: Option<u32>, zero: bool) -> KResult<u32> {
        let mut st = self.state.lock();
        let total = self.total_clusters;
        let start = st.free_hint.clamp(2, total + 1);
        let mut c = start;
        loop {
            if self.fat_get(c)? == 0 {
                break;
            }
            c += 1;
            if c >= total + 2 {
                c = 2;
            }
            if c == start {
                return Err(ENOSPC);
            }
        }
        self.fat_set(c, FAT_MASK)?;
        if let Some(p) = prev {
            self.fat_set(p, c)?;
        }
        st.free_hint = c + 1;
        st.free_count = st.free_count.saturating_sub(1);
        self.write_fsinfo(&st);
        drop(st);
        if zero {
            let zeros = alloc::vec![0u8; self.cluster_size as usize];
            self.disk.write_all(self.cluster_offset(c), &zeros)?;
        }
        Ok(c)
    }

    /// `first`'ten başlayan zinciri serbest bırakır.
    fn free_chain(&self, first: u32) -> KResult<()> {
        let chain = self.chain(first)?;
        for &c in &chain {
            self.fat_set(c, 0)?;
        }
        let mut st = self.state.lock();
        st.free_count = st.free_count.saturating_add(chain.len() as u32);
        if let Some(&min) = chain.iter().min() {
            st.free_hint = st.free_hint.min(min);
        }
        self.write_fsinfo(&st);
        Ok(())
    }

    fn write_fsinfo(&self, st: &FsState) {
        if let Some(off) = self.fsinfo {
            let _ = self.disk.write_all(off + 488, &st.free_count.to_le_bytes());
            let _ = self.disk.write_all(off + 492, &st.free_hint.to_le_bytes());
        }
    }

    /// Zincir boyunca bir bayt aralığını okur/yazar.
    fn rw_chain(&self, chain: &[u32], offset: u64, buf: RwBuf) -> KResult<()> {
        let cs = self.cluster_size as u64;
        let (len, mut done) = (buf.len(), 0usize);
        let mut buf = buf;
        while done < len {
            let pos = offset + done as u64;
            let idx = (pos / cs) as usize;
            let in_off = pos % cs;
            let cluster = *chain.get(idx).ok_or(EIO)?;
            let n = ((cs - in_off) as usize).min(len - done);
            let disk_off = self.cluster_offset(cluster) + in_off;
            match &mut buf {
                RwBuf::Read(b) => self.disk.read_exact(disk_off, &mut b[done..done + n])?,
                RwBuf::Write(b) => self.disk.write_all(disk_off, &b[done..done + n])?,
            }
            done += n;
        }
        Ok(())
    }

    /// Bir dizinin tüm ham içeriği (kök dahil).
    fn read_dir_raw(&self, first: u32) -> KResult<(Vec<u32>, Vec<u8>)> {
        let chain = self.chain(first)?;
        let mut data = alloc::vec![0u8; chain.len() * self.cluster_size as usize];
        self.rw_chain(&chain, 0, RwBuf::Read(&mut data))?;
        Ok((chain, data))
    }

    fn parse_dir(&self, data: &[u8]) -> Vec<RawEntry> {
        let mut out = Vec::new();
        let mut lfn: Vec<u16> = Vec::new();
        let mut lfn_sum = 0u8;
        let mut lfn_start = None;
        let mut off = 0;
        while off + 32 <= data.len() {
            let e = &data[off..off + 32];
            if e[0] == 0 {
                break;
            }
            if e[0] == 0xE5 {
                lfn.clear();
                lfn_start = None;
                off += 32;
                continue;
            }
            if e[11] & 0x3F == ATTR_LFN {
                let seq = (e[0] & 0x1F) as usize;
                if e[0] & 0x40 != 0 {
                    lfn = alloc::vec![0xFFFF; seq * 13];
                    lfn_sum = e[13];
                    lfn_start = Some(off as u32);
                }
                if seq >= 1 && seq * 13 <= lfn.len() {
                    let base = (seq - 1) * 13;
                    let pos = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
                    for (i, &p) in pos.iter().enumerate() {
                        lfn[base + i] = le16(e, p);
                    }
                }
                off += 32;
                continue;
            }
            if e[11] & ATTR_VOLUME != 0 {
                lfn.clear();
                lfn_start = None;
                off += 32;
                continue;
            }
            let mut sfn = [0u8; 11];
            sfn.copy_from_slice(&e[0..11]);
            let name = if !lfn.is_empty() && lfn_checksum(&sfn) == lfn_sum {
                let end = lfn
                    .iter()
                    .position(|&c| c == 0 || c == 0xFFFF)
                    .unwrap_or(lfn.len());
                String::from_utf16_lossy(&lfn[..end])
            } else {
                sfn_to_string(e)
            };
            let first_off = if lfn.is_empty() {
                off as u32
            } else {
                lfn_start.unwrap_or(off as u32)
            };
            out.push(RawEntry {
                name,
                attr: e[11],
                cluster: ((le16(e, 20) as u32) << 16) | le16(e, 26) as u32,
                size: le32(e, 28),
                sfn_off: off as u32,
                first_off,
                mtime: fat_to_unix(le16(e, 24), le16(e, 22)),
                ctime: fat_to_unix(le16(e, 16), le16(e, 14)),
            });
            lfn.clear();
            lfn_start = None;
            off += 32;
        }
        out
    }

    fn find_entry(&self, dir_cluster: u32, name: &str) -> KResult<Option<RawEntry>> {
        let (_, data) = self.read_dir_raw(dir_cluster)?;
        Ok(self
            .parse_dir(&data)
            .into_iter()
            .find(|e| e.name != "." && e.name != ".." && eq_ignore_case(&e.name, name)))
    }

    /// Dizine yeni bir girdi (LFN + kısa ad) yazar; kısa ad girdisinin ofsetini döner.
    fn add_entry(
        &self,
        dir_cluster: u32,
        name: &str,
        attr: u8,
        cluster: u32,
        size: u32,
    ) -> KResult<u32> {
        let (mut chain, data) = self.read_dir_raw(dir_cluster)?;
        let existing: Vec<[u8; 11]> = data
            .chunks(32)
            .take_while(|e| e[0] != 0)
            .filter(|e| e[0] != 0xE5 && e[11] & 0x3F != ATTR_LFN)
            .map(|e| e[0..11].try_into().unwrap())
            .collect();

        let (sfn, case_flags, lfn): ([u8; 11], u8, Option<Vec<u16>>) = match exact_short_name(name)
        {
            Some((s, f)) if !existing.contains(&s) => (s, f, None),
            _ => (
                generate_short_name(name, &existing),
                0,
                Some(name.encode_utf16().collect()),
            ),
        };
        let lfn_count = lfn.as_ref().map(|l| l.len().div_ceil(13)).unwrap_or(0);
        let need = lfn_count + 1;

        // Ardışık `need` boş yuva bul.
        let slots = data.len() / 32;
        let mut run = 0;
        let mut found = None;
        for i in 0..slots {
            let b = data[i * 32];
            if b == 0 || b == 0xE5 {
                run += 1;
                if run == need {
                    found = Some(i + 1 - need);
                    break;
                }
            } else {
                run = 0;
            }
        }
        let start_slot = match found {
            Some(s) => s,
            None => {
                // Dizini büyüt.
                let per_cluster = self.cluster_size as usize / 32;
                let free_at_end = run;
                let extra = (need - free_at_end).div_ceil(per_cluster);
                for _ in 0..extra {
                    let c = self.alloc_cluster(chain.last().copied(), true)?;
                    chain.push(c);
                }
                slots - free_at_end
            }
        };

        let now = crate::time::now_unix();
        let (date, time) = unix_to_fat(now);
        let mut entries = alloc::vec![0u8; need * 32];
        if let Some(l) = &lfn {
            let sum = lfn_checksum(&sfn);
            let mut padded = l.clone();
            if padded.len() % 13 != 0 {
                padded.push(0);
            }
            while padded.len() % 13 != 0 {
                padded.push(0xFFFF);
            }
            for k in 0..lfn_count {
                let seq = lfn_count - k; // ilk yazılan en yüksek sıra
                let e = &mut entries[k * 32..k * 32 + 32];
                e[0] = seq as u8 | if k == 0 { 0x40 } else { 0 };
                e[11] = ATTR_LFN;
                e[13] = sum;
                let pos = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
                for (i, &p) in pos.iter().enumerate() {
                    let ch = padded[(seq - 1) * 13 + i];
                    e[p..p + 2].copy_from_slice(&ch.to_le_bytes());
                }
            }
        }
        let e = &mut entries[lfn_count * 32..];
        e[0..11].copy_from_slice(&sfn);
        e[11] = attr;
        e[12] = case_flags;
        e[14..16].copy_from_slice(&time.to_le_bytes());
        e[16..18].copy_from_slice(&date.to_le_bytes());
        e[18..20].copy_from_slice(&date.to_le_bytes());
        e[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        e[22..24].copy_from_slice(&time.to_le_bytes());
        e[24..26].copy_from_slice(&date.to_le_bytes());
        e[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        e[28..32].copy_from_slice(&size.to_le_bytes());
        self.rw_chain(&chain, start_slot as u64 * 32, RwBuf::Write(&entries))?;
        Ok(((start_slot + lfn_count) * 32) as u32)
    }

    /// Bir girdinin bütün yuvalarını silinmiş olarak işaretler.
    fn remove_slots(&self, dir_cluster: u32, e: &RawEntry) -> KResult<()> {
        let chain = self.chain(dir_cluster)?;
        let mut off = e.first_off;
        while off <= e.sfn_off {
            self.rw_chain(&chain, off as u64, RwBuf::Write(&[0xE5]))?;
            off += 32;
        }
        Ok(())
    }

    /// Kısa ad girdisindeki küme/boyut/zaman alanlarını günceller.
    fn update_entry(
        &self,
        dir_cluster: u32,
        sfn_off: u32,
        cluster: u32,
        size: u32,
        mtime: u64,
    ) -> KResult<()> {
        let chain = self.chain(dir_cluster)?;
        let mut e = [0u8; 32];
        self.rw_chain(&chain, sfn_off as u64, RwBuf::Read(&mut e))?;
        let (date, time) = unix_to_fat(mtime);
        e[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        e[22..24].copy_from_slice(&time.to_le_bytes());
        e[24..26].copy_from_slice(&date.to_le_bytes());
        e[18..20].copy_from_slice(&date.to_le_bytes());
        e[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        e[28..32].copy_from_slice(&size.to_le_bytes());
        if e[11] & ATTR_DIR == 0 {
            e[11] |= ATTR_ARCHIVE;
        }
        self.rw_chain(&chain, sfn_off as u64, RwBuf::Write(&e))
    }

    fn key(dir_cluster: u32, sfn_off: u32) -> u64 {
        ((dir_cluster as u64) << 32) | sfn_off as u64
    }

    /// Bir girdi için (önbellekteki ya da yeni) inode.
    fn inode_for(self: &Arc<Self>, dir_cluster: u32, e: &RawEntry) -> Arc<FatInode> {
        let key = Self::key(dir_cluster, e.sfn_off);
        let mut st = self.state.lock();
        if let Some(i) = st.inodes.get(&key).and_then(Weak::upgrade) {
            return i;
        }
        let inode = Arc::new(FatInode {
            fs: self.clone(),
            ino: alloc_inode_number(),
            is_dir: e.attr & ATTR_DIR != 0,
            meta: Mutex::new(Meta {
                first_cluster: e.cluster,
                size: e.size,
                loc: Some((dir_cluster, e.sfn_off)),
                chain: None,
                mtime: e.mtime,
                ctime: e.ctime,
                attr: e.attr,
                deleted: false,
            }),
        });
        st.inodes.retain(|_, w| w.strong_count() > 0);
        st.inodes.insert(key, Arc::downgrade(&inode));
        inode
    }

    fn cached_inode(&self, dir_cluster: u32, sfn_off: u32) -> Option<Arc<FatInode>> {
        self.state
            .lock()
            .inodes
            .get(&Self::key(dir_cluster, sfn_off))
            .and_then(Weak::upgrade)
    }

    /// (toplam, boş) bayt
    pub fn usage(&self) -> (u64, u64) {
        let st = self.state.lock();
        let cs = self.cluster_size as u64;
        (self.total_clusters as u64 * cs, st.free_count as u64 * cs)
    }
}

enum RwBuf<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

impl RwBuf<'_> {
    fn len(&self) -> usize {
        match self {
            RwBuf::Read(b) => b.len(),
            RwBuf::Write(b) => b.len(),
        }
    }
}

// ───────────────────────────── Inode ─────────────────────────────

struct Meta {
    first_cluster: u32,
    size: u32,
    /// (üst dizinin ilk kümesi, kısa ad girdisinin ofseti); kök için `None`
    loc: Option<(u32, u32)>,
    /// Küme zinciri önbelleği
    chain: Option<Vec<u32>>,
    mtime: u64,
    ctime: u64,
    attr: u8,
    deleted: bool,
}

pub struct FatInode {
    fs: Arc<FatFs>,
    ino: u64,
    is_dir: bool,
    meta: Mutex<Meta>,
}

impl FatInode {
    fn chain<'a>(&self, m: &'a mut Meta) -> KResult<&'a Vec<u32>> {
        if m.chain.is_none() {
            m.chain = Some(if m.first_cluster == 0 {
                Vec::new()
            } else {
                self.fs.chain(m.first_cluster)?
            });
        }
        Ok(m.chain.as_ref().unwrap())
    }

    /// Dizinin küme numarası (kök için root_cluster).
    fn dir_cluster(&self) -> u32 {
        self.meta.lock().first_cluster
    }

    fn sync_entry(&self, m: &Meta) -> KResult<()> {
        if let Some((dir, off)) = m.loc {
            let size = if self.is_dir { 0 } else { m.size };
            self.fs
                .update_entry(dir, off, m.first_cluster, size, m.mtime)?;
        }
        Ok(())
    }

    /// Zinciri en az `clusters` kümeye uzatır.
    fn grow(&self, m: &mut Meta, clusters: usize) -> KResult<()> {
        self.chain(m)?;
        let chain = m.chain.as_mut().unwrap();
        while chain.len() < clusters {
            let c = self.fs.alloc_cluster(chain.last().copied(), self.is_dir)?;
            if chain.is_empty() {
                m.first_cluster = c;
            }
            chain.push(c);
        }
        Ok(())
    }

    fn is_empty_dir(&self) -> KResult<bool> {
        let (_, data) = self.fs.read_dir_raw(self.dir_cluster())?;
        Ok(self
            .fs
            .parse_dir(&data)
            .iter()
            .all(|e| e.name == "." || e.name == ".."))
    }

    fn as_fat(node: &Arc<dyn Inode>) -> Option<&FatInode> {
        node.as_any().downcast_ref::<FatInode>()
    }
}

impl Inode for FatInode {
    fn stat(&self) -> Stat {
        let m = self.meta.lock();
        let cs = self.fs.cluster_size as u64;
        Stat {
            kind: if self.is_dir {
                FileType::Directory
            } else {
                FileType::File
            } as u8,
            size: if self.is_dir { 0 } else { m.size as u64 },
            inode: self.ino,
            mode: if m.attr & ATTR_READ_ONLY != 0 {
                0o555
            } else {
                0o755
            },
            nlink: 1,
            mtime: m.mtime,
            ctime: m.ctime,
            blocks: (m.size as u64).div_ceil(cs) * cs / 512,
            ..Default::default()
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], _: bool) -> KResult<usize> {
        if self.is_dir {
            return Err(EISDIR);
        }
        let mut m = self.meta.lock();
        if m.deleted || offset >= m.size as u64 {
            return Ok(0);
        }
        let n = buf.len().min((m.size as u64 - offset) as usize);
        let chain = self.chain(&mut m)?.clone();
        self.fs
            .rw_chain(&chain, offset, RwBuf::Read(&mut buf[..n]))?;
        Ok(n)
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> KResult<usize> {
        if self.is_dir {
            return Err(EISDIR);
        }
        if buf.is_empty() {
            return Ok(0);
        }
        let end = offset.checked_add(buf.len() as u64).ok_or(EFBIG)?;
        if end > u32::MAX as u64 {
            return Err(EFBIG);
        }
        let _op = self.fs.op.lock();
        let mut m = self.meta.lock();
        if m.deleted {
            return Err(ENOENT);
        }
        let cs = self.fs.cluster_size as u64;
        self.grow(&mut m, end.div_ceil(cs) as usize)?;
        // Dosya sonunun ötesine yazılıyorsa aradaki boşluğu sıfırla.
        let chain = m.chain.clone().unwrap();
        if offset > m.size as u64 {
            let gap = alloc::vec![0u8; (offset - m.size as u64) as usize];
            self.fs
                .rw_chain(&chain, m.size as u64, RwBuf::Write(&gap))?;
        }
        self.fs.rw_chain(&chain, offset, RwBuf::Write(buf))?;
        if end > m.size as u64 {
            m.size = end as u32;
        }
        m.mtime = crate::time::now_unix();
        self.sync_entry(&m)?;
        Ok(buf.len())
    }

    fn truncate(&self, size: u64) -> KResult<()> {
        if self.is_dir {
            return Err(EISDIR);
        }
        if size > u32::MAX as u64 {
            return Err(EFBIG);
        }
        let old = self.meta.lock().size as u64;
        if size > old {
            let zeros = alloc::vec![0u8; (size - old) as usize];
            return self.write_at(old, &zeros).map(|_| ());
        }
        let _op = self.fs.op.lock();
        let mut m = self.meta.lock();
        let cs = self.fs.cluster_size as u64;
        let keep = size.div_ceil(cs) as usize;
        let chain = self.chain(&mut m)?.clone();
        if chain.len() > keep {
            if keep == 0 {
                self.fs.free_chain(chain[0])?;
                m.first_cluster = 0;
            } else {
                self.fs.free_chain(chain[keep])?;
                self.fs.fat_set(chain[keep - 1], FAT_MASK)?;
            }
            m.chain = Some(chain[..keep].to_vec());
        }
        m.size = size as u32;
        m.mtime = crate::time::now_unix();
        self.sync_entry(&m)
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        if !self.is_dir {
            return Err(ENOTDIR);
        }
        let dir = self.dir_cluster();
        let e = self.fs.find_entry(dir, name)?.ok_or(ENOENT)?;
        Ok(self.fs.inode_for(dir, &e))
    }

    fn create(&self, name: &str, kind: FileType) -> KResult<Arc<dyn Inode>> {
        if !self.is_dir {
            return Err(ENOTDIR);
        }
        valid_name(name)?;
        let _op = self.fs.op.lock();
        let dir = self.dir_cluster();
        if self.fs.find_entry(dir, name)?.is_some() {
            return Err(EEXIST);
        }
        let off = match kind {
            FileType::Directory => {
                let c = self.fs.alloc_cluster(None, true)?;
                // "." ve ".." girdileri
                let parent = if dir == self.fs.root_cluster { 0 } else { dir };
                let (date, time) = unix_to_fat(crate::time::now_unix());
                let mut dots = [0u8; 64];
                for (i, (n, cl)) in [(".", c), ("..", parent)].iter().enumerate() {
                    let e = &mut dots[i * 32..i * 32 + 32];
                    e[0..11].fill(b' ');
                    e[0..n.len()].copy_from_slice(n.as_bytes());
                    e[11] = ATTR_DIR;
                    e[14..16].copy_from_slice(&time.to_le_bytes());
                    e[16..18].copy_from_slice(&date.to_le_bytes());
                    e[20..22].copy_from_slice(&((cl >> 16) as u16).to_le_bytes());
                    e[22..24].copy_from_slice(&time.to_le_bytes());
                    e[24..26].copy_from_slice(&date.to_le_bytes());
                    e[26..28].copy_from_slice(&(*cl as u16).to_le_bytes());
                }
                self.fs.disk.write_all(self.fs.cluster_offset(c), &dots)?;
                match self.fs.add_entry(dir, name, ATTR_DIR, c, 0) {
                    Ok(o) => o,
                    Err(e) => {
                        let _ = self.fs.free_chain(c);
                        return Err(e);
                    }
                }
            }
            FileType::File => self.fs.add_entry(dir, name, ATTR_ARCHIVE, 0, 0)?,
            _ => return Err(EINVAL),
        };
        self.meta.lock().mtime = crate::time::now_unix();
        let e = self.fs.find_entry(dir, name)?.ok_or(EIO)?;
        debug_assert_eq!(e.sfn_off, off);
        Ok(self.fs.inode_for(dir, &e))
    }

    fn unlink(&self, name: &str) -> KResult<()> {
        let _op = self.fs.op.lock();
        self.unlink_locked(name)
    }

    fn rename(&self, old_name: &str, new_dir: &Arc<dyn Inode>, new_name: &str) -> KResult<()> {
        let _op = self.fs.op.lock();
        self.rename_locked(old_name, new_dir, new_name)
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        self.readdir_impl()
    }

    fn fs_id(&self) -> usize {
        self.fs.fs_id
    }

    fn fs_usage(&self) -> Option<(u64, u64)> {
        Some(self.fs.usage())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl FatInode {
    fn unlink_locked(&self, name: &str) -> KResult<()> {
        if !self.is_dir {
            return Err(ENOTDIR);
        }
        let dir = self.dir_cluster();
        let e = self.fs.find_entry(dir, name)?.ok_or(ENOENT)?;
        let cached = self.fs.cached_inode(dir, e.sfn_off);
        if e.attr & ATTR_DIR != 0 {
            let node = self.fs.inode_for(dir, &e);
            if !node.is_empty_dir()? {
                return Err(ENOTEMPTY);
            }
        }
        self.fs.remove_slots(dir, &e)?;
        if e.cluster != 0 {
            self.fs.free_chain(e.cluster)?;
        }
        if let Some(i) = cached {
            let mut m = i.meta.lock();
            m.deleted = true;
            m.loc = None;
            m.chain = Some(Vec::new());
            m.size = 0;
        }
        self.fs
            .state
            .lock()
            .inodes
            .remove(&FatFs::key(dir, e.sfn_off));
        Ok(())
    }

    fn rename_locked(
        &self,
        old_name: &str,
        new_dir: &Arc<dyn Inode>,
        new_name: &str,
    ) -> KResult<()> {
        let target = FatInode::as_fat(new_dir).ok_or(EXDEV)?;
        if !Arc::ptr_eq(&self.fs, &target.fs) {
            return Err(EXDEV);
        }
        valid_name(new_name)?;
        let src_dir = self.dir_cluster();
        let dst_dir = target.dir_cluster();
        let e = self.fs.find_entry(src_dir, old_name)?.ok_or(ENOENT)?;
        // Bir dizini kendi altına taşımayı engelle.
        if e.attr & ATTR_DIR != 0 {
            let mut c = dst_dir;
            for _ in 0..256 {
                if c == e.cluster {
                    return Err(EINVAL);
                }
                if c == self.fs.root_cluster || c == 0 {
                    break;
                }
                let (_, data) = self.fs.read_dir_raw(c)?;
                let parent = self
                    .fs
                    .parse_dir(&data)
                    .into_iter()
                    .find(|x| x.name == "..");
                c = match parent {
                    Some(p) if p.cluster != 0 => p.cluster,
                    _ => self.fs.root_cluster,
                };
            }
        }
        if let Some(existing) = self.fs.find_entry(dst_dir, new_name)? {
            if src_dir == dst_dir && existing.sfn_off == e.sfn_off {
                // Yalnızca büyük/küçük harf değişikliği: eskiyi silip yeniden yaz.
            } else if existing.attr & ATTR_DIR != 0 {
                if e.attr & ATTR_DIR == 0 {
                    return Err(EISDIR);
                }
                target.unlink_locked(new_name)?;
            } else {
                if e.attr & ATTR_DIR != 0 {
                    return Err(ENOTDIR);
                }
                target.unlink_locked(new_name)?;
            }
        }
        // Kaynak girdisini yeniden oku (hedef silme ofsetleri etkilemez ama güvenli olsun).
        let e = self.fs.find_entry(src_dir, old_name)?.ok_or(ENOENT)?;
        let cached = self.fs.cached_inode(src_dir, e.sfn_off);
        self.fs.remove_slots(src_dir, &e)?;
        let new_off = self
            .fs
            .add_entry(dst_dir, new_name, e.attr, e.cluster, e.size)?;
        // Taşınan dizinin ".." girdisini güncelle.
        if e.attr & ATTR_DIR != 0 && src_dir != dst_dir && e.cluster != 0 {
            let parent = if dst_dir == self.fs.root_cluster {
                0
            } else {
                dst_dir
            };
            let chain = self.fs.chain(e.cluster)?;
            let mut dd = [0u8; 32];
            self.fs.rw_chain(&chain, 32, RwBuf::Read(&mut dd))?;
            dd[20..22].copy_from_slice(&((parent >> 16) as u16).to_le_bytes());
            dd[26..28].copy_from_slice(&(parent as u16).to_le_bytes());
            self.fs.rw_chain(&chain, 32, RwBuf::Write(&dd))?;
        }
        if let Some(i) = &cached {
            i.meta.lock().loc = Some((dst_dir, new_off));
        }
        let mut st = self.fs.state.lock();
        st.inodes.remove(&FatFs::key(src_dir, e.sfn_off));
        if let Some(i) = cached {
            st.inodes
                .insert(FatFs::key(dst_dir, new_off), Arc::downgrade(&i));
        }
        Ok(())
    }

    fn readdir_impl(&self) -> KResult<Vec<DirEntry>> {
        if !self.is_dir {
            return Err(ENOTDIR);
        }
        let dir = self.dir_cluster();
        let (_, data) = self.fs.read_dir_raw(dir)?;
        Ok(self
            .fs
            .parse_dir(&data)
            .into_iter()
            .filter(|e| e.name != "." && e.name != "..")
            .filter(|e| e.attr & (ATTR_HIDDEN | ATTR_SYSTEM) != (ATTR_HIDDEN | ATTR_SYSTEM))
            .map(|e| DirEntry {
                kind: if e.attr & ATTR_DIR != 0 {
                    FileType::Directory
                } else {
                    FileType::File
                },
                inode: FatFs::key(dir, e.sfn_off),
                name: e.name,
            })
            .collect())
    }
}

// ───────────────────────────── Bağlama ─────────────────────────────

/// Bir diskteki FAT32 dosya sistemini açar; kök dizini döner.
pub fn mount(disk: Arc<Disk>) -> KResult<Arc<dyn Inode>> {
    let mut bs = [0u8; 512];
    disk.read_exact(0, &mut bs)?;
    if bs[510] != 0x55 || bs[511] != 0xAA {
        return Err(EINVAL);
    }
    let bps = le16(&bs, 11) as u32;
    let spc = bs[13] as u32;
    let reserved = le16(&bs, 14) as u64;
    let num_fats = bs[16] as u32;
    let root_entries = le16(&bs, 17);
    let total16 = le16(&bs, 19) as u64;
    let fat16_size = le16(&bs, 22);
    let total32 = le32(&bs, 32) as u64;
    if !matches!(bps, 512 | 1024 | 2048 | 4096)
        || spc == 0
        || !spc.is_power_of_two()
        || num_fats == 0
    {
        return Err(EINVAL);
    }
    if root_entries != 0 || fat16_size != 0 {
        info!(
            "{}: FAT12/16 biçimi (yalnızca FAT32 destekleniyor)",
            disk.name
        );
        return Err(EINVAL);
    }
    let fat_size = le32(&bs, 36) as u64;
    let root_cluster = le32(&bs, 44);
    let fsinfo_sector = le16(&bs, 48) as u64;
    let total_sectors = if total16 != 0 { total16 } else { total32 };
    let data_sector = reserved + num_fats as u64 * fat_size;
    if total_sectors <= data_sector || fat_size == 0 {
        return Err(EINVAL);
    }
    let total_clusters = ((total_sectors - data_sector) / spc as u64) as u32;
    let total_clusters = total_clusters.min((fat_size * bps as u64 / 4) as u32 - 2);
    let label_raw = &bs[71..82];
    let label = String::from_utf8_lossy(label_raw).trim().into();

    let fsinfo = if fsinfo_sector != 0 && fsinfo_sector != 0xFFFF {
        let mut fi = [0u8; 512];
        disk.read_exact(fsinfo_sector * bps as u64, &mut fi)?;
        (le32(&fi, 0) == 0x4161_5252 && le32(&fi, 484) == 0x6141_7272)
            .then_some(fsinfo_sector * bps as u64)
    } else {
        None
    };

    let fs = Arc::new(FatFs {
        fs_id: NEXT_FS_ID.fetch_add(1, Ordering::Relaxed),
        cluster_size: bps * spc,
        fat_start: reserved * bps as u64,
        fat_bytes: fat_size * bps as u64,
        num_fats,
        data_start: data_sector * bps as u64,
        total_clusters,
        root_cluster,
        fsinfo,
        label,
        state: Mutex::new(FsState {
            free_hint: 2,
            free_count: 0,
            inodes: BTreeMap::new(),
        }),
        op: Mutex::new(()),
        disk: disk.clone(),
    });
    if !fs.valid_cluster(root_cluster) {
        return Err(EINVAL);
    }

    // Boş küme sayısı: FSInfo güvenilir değil, FAT'ı tara.
    let mut free = 0u32;
    let mut first_free = 0u32;
    let mut buf = alloc::vec![0u8; 64 * 1024];
    let mut c = 0u32;
    while c < total_clusters + 2 {
        let n = ((total_clusters + 2 - c) as usize).min(buf.len() / 4);
        disk.read_exact(fs.fat_start + c as u64 * 4, &mut buf[..n * 4])?;
        for i in 0..n {
            let cl = c + i as u32;
            if cl >= 2 && le32(&buf, i * 4) & FAT_MASK == 0 {
                free += 1;
                if first_free == 0 {
                    first_free = cl;
                }
            }
        }
        c += n as u32;
    }
    {
        let mut st = fs.state.lock();
        st.free_count = free;
        st.free_hint = first_free.max(2);
    }
    let cs = fs.cluster_size as u64;
    info!(
        "FAT32        : {} \"{}\" {} küme × {}, {} boş",
        disk.name,
        fs.label,
        total_clusters,
        crate::util::Bytes(cs),
        crate::util::Bytes(free as u64 * cs)
    );

    let root = Arc::new(FatInode {
        fs: fs.clone(),
        ino: alloc_inode_number(),
        is_dir: true,
        meta: Mutex::new(Meta {
            first_cluster: root_cluster,
            size: 0,
            loc: None,
            chain: None,
            mtime: 0,
            ctime: 0,
            attr: ATTR_DIR,
            deleted: false,
        }),
    });
    Ok(root)
}
