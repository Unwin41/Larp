//! ext2 dosya sistemi (okuma/yazma).
//!
//! Desteklenenler: 1/2/4 KiB blok, doğrudan + tek/çift/üç dolaylı bloklar,
//! seyrek dosyalar, sabit ve sembolik bağlar (hızlı ve bloklu), izinler,
//! sahiplik, zaman damgaları, büyük dosyalar (`large_file`), `filetype`
//! dizin girdileri, `sparse_super`, `flex_bg`. `dir_index` (htree) dizinleri
//! doğrusal okunur; değiştirilen dizinin dizin işareti kaldırılır (ext2
//! sürücülerinin geleneksel davranışı, e2fsck bunu kabul eder).
//!
//! Bilinmeyen "incompat" özellikli dosya sistemleri bağlanmaz; bilinmeyen
//! "ro_compat" özellikleri varsa salt okunur bağlanır (ör. `metadata_csum`).
//! Günlük (ext3) yoktur: günlüğü temiz olan ext3 de ext2 gibi kullanılabilir.
//!
//! Kilitler: `op` (ad alanı değişiklikleri: oluştur/sil/taşı/bağla) →
//! inode kilidi (`st`) → `alloc` (bit eşlemleri ve sayaçlar) → `inodes`
//! (önbellek) ve `cached`. Üst veri (bit eşlemleri, inode tablosu, dizinler,
//! dolaylı bloklar) ortak blok önbelleğinden geçer; normal dosyaların
//! içeriği inode'un sayfa önbelleğinde ([`super::pagecache`]) tutulur ve
//! arka planda, `sync`'te ya da ayırırken diske yazılır.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec;
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicUsize, Ordering};

use larp_abi::{Stat, errno::*};
use log::{info, warn};

use super::pagecache::{self, Pages};
use super::{DirEntry, FileType, Inode, KResult};
use crate::block::cache;
use crate::block::Disk;
use crate::sync::Mutex;

const MAGIC: u16 = 0xEF53;
const ROOT_INO: u32 = 2;
const NDIR: u64 = 12;

const COMPAT_DIR_INDEX: u32 = 0x20;
const INCOMPAT_FILETYPE: u32 = 0x2;
const INCOMPAT_RECOVER: u32 = 0x4;
const INCOMPAT_FLEX_BG: u32 = 0x200;
const INCOMPAT_SUPPORTED: u32 = INCOMPAT_FILETYPE | INCOMPAT_FLEX_BG;
const RO_COMPAT_SPARSE_SUPER: u32 = 0x1;
const RO_COMPAT_LARGE_FILE: u32 = 0x2;
const RO_COMPAT_BTREE_DIR: u32 = 0x4;
const RO_COMPAT_SUPPORTED: u32 = RO_COMPAT_SPARSE_SUPER | RO_COMPAT_LARGE_FILE | RO_COMPAT_BTREE_DIR;

const S_IFMT: u16 = 0xF000;
const S_IFSOCK: u16 = 0xC000;
const S_IFLNK: u16 = 0xA000;
const S_IFREG: u16 = 0x8000;
const S_IFBLK: u16 = 0x6000;
const S_IFDIR: u16 = 0x4000;
const S_IFCHR: u16 = 0x2000;
const S_IFIFO: u16 = 0x1000;

const INDEX_FL: u32 = 0x1000;
/// Sabit bağ sınırı (ext2 `EXT2_LINK_MAX`)
const LINK_MAX: u16 = 32000;
/// Bu uzunluktan kısa bağ hedefleri inode içinde saklanır.
const FAST_SYMLINK_MAX: usize = 60;

static NEXT_FS_ID: AtomicUsize = AtomicUsize::new(3000);

/// Sayfa boyutu (bayt)
const PG: u64 = pagecache::PAGE as u64;
/// Ardışık okumada önden okunan sayfa sayısı (128 KiB)
const READAHEAD: u64 = 32;
/// Tek G/Ç isteğinde en çok bu kadar bayt (256 KiB)
const MAX_IO: u64 = 256 * 1024;

/// Bağlı ext2 dosya sistemleri (`sync` ve sayfa önbelleği kancaları için).
static MOUNTED: Mutex<Vec<Weak<Ext2Fs>>> = Mutex::new(Vec::new());

fn r16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn r32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn w16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn w32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn now() -> u32 {
    crate::time::now_unix() as u32
}

/// Dizin girdisinin kapladığı en küçük boyut.
fn entry_len(name_len: usize) -> usize {
    (8 + name_len + 3) & !3
}

fn valid_name(name: &str) -> KResult<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(EINVAL);
    }
    if name.len() > 255 {
        return Err(ENAMETOOLONG);
    }
    Ok(())
}

fn mode_kind(mode: u16) -> FileType {
    match mode & S_IFMT {
        S_IFDIR => FileType::Directory,
        S_IFLNK => FileType::Symlink,
        S_IFCHR => FileType::CharDevice,
        S_IFBLK => FileType::BlockDevice,
        S_IFIFO => FileType::Pipe,
        S_IFSOCK => FileType::Socket,
        _ => FileType::File,
    }
}

/// Dizin girdisindeki tür baytı (`filetype` özelliği).
fn dirent_type(kind: FileType) -> u8 {
    match kind {
        FileType::File => 1,
        FileType::Directory => 2,
        FileType::CharDevice => 3,
        FileType::BlockDevice => 4,
        FileType::Pipe => 5,
        FileType::Socket => 6,
        FileType::Symlink => 7,
    }
}

fn dirent_kind(t: u8) -> Option<FileType> {
    Some(match t {
        1 => FileType::File,
        2 => FileType::Directory,
        3 => FileType::CharDevice,
        4 => FileType::BlockDevice,
        5 => FileType::Pipe,
        6 => FileType::Socket,
        7 => FileType::Symlink,
        _ => return None,
    })
}

/// Blok grubu tanımlayıcısının değişmeyen kısmı.
#[derive(Clone, Copy)]
struct GroupLoc {
    block_bitmap: u32,
    inode_bitmap: u32,
    inode_table: u32,
}

#[derive(Clone, Copy)]
struct GroupCounts {
    free_blocks: u32,
    free_inodes: u32,
    used_dirs: u32,
}

struct Alloc {
    /// Ana süperblok (1024 bayt)
    sb: Vec<u8>,
    counts: Vec<GroupCounts>,
    free_blocks: u32,
    free_inodes: u32,
    /// Süperblok/grup tablosu diske yazılmayı bekliyor
    dirty: bool,
}

pub struct Ext2Fs {
    disk: Arc<Disk>,
    fs_id: usize,
    bs: u32,
    blocks_count: u32,
    first_data_block: u32,
    blocks_per_group: u32,
    inodes_per_group: u32,
    inodes_count: u32,
    inode_size: u32,
    first_ino: u32,
    groups: Vec<GroupLoc>,
    filetype: bool,
    large_file: bool,
    read_only: bool,
    pub label: String,
    alloc: Mutex<Alloc>,
    inodes: Mutex<BTreeMap<u32, Weak<Ext2Inode>>>,
    /// Önbellekte sayfası olan inode'lar (sayfalar bırakılana kadar canlı)
    cached: Mutex<BTreeMap<u32, Arc<Ext2Inode>>>,
    op: Mutex<()>,
}

/// Bir dizin bloğundaki girdi.
#[derive(Clone, Copy)]
struct RawDirent {
    pos: usize,
    ino: u32,
    rec_len: usize,
    name_len: usize,
    ftype: u8,
}

/// Bir dizin bloğunu ayrıştırır; bozuk girdide EIO.
fn parse_block(buf: &[u8]) -> KResult<Vec<RawDirent>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 8 <= buf.len() {
        let ino = r32(buf, pos);
        let rec_len = r16(buf, pos + 4) as usize;
        let name_len = buf[pos + 6] as usize;
        if rec_len < 8 || rec_len % 4 != 0 || pos + rec_len > buf.len() || (ino != 0 && 8 + name_len > rec_len)
        {
            return Err(EIO);
        }
        out.push(RawDirent {
            pos,
            ino,
            rec_len,
            name_len,
            ftype: buf[pos + 7],
        });
        pos += rec_len;
    }
    Ok(out)
}

impl Ext2Fs {
    fn per(&self) -> u64 {
        self.bs as u64 / 4
    }

    fn read_block(&self, b: u32, buf: &mut [u8]) -> KResult<()> {
        self.check_block(b)?;
        self.disk.read_exact(b as u64 * self.bs as u64, buf)
    }

    fn write_block(&self, b: u32, buf: &[u8]) -> KResult<()> {
        self.check_block(b)?;
        self.disk.write_all(b as u64 * self.bs as u64, buf)
    }

    fn check_block(&self, b: u32) -> KResult<()> {
        if b < self.first_data_block || b >= self.blocks_count {
            warn!("ext2 {}: geçersiz blok {b}", self.disk.name);
            return Err(EIO);
        }
        Ok(())
    }

    fn zero_block(&self, b: u32) -> KResult<()> {
        let z = vec![0u8; self.bs as usize];
        self.write_block(b, &z)
    }

    fn inode_offset(&self, ino: u32) -> KResult<u64> {
        if ino == 0 || ino > self.inodes_count {
            return Err(EIO);
        }
        let g = ((ino - 1) / self.inodes_per_group) as usize;
        let idx = ((ino - 1) % self.inodes_per_group) as u64;
        Ok(self.groups[g].inode_table as u64 * self.bs as u64 + idx * self.inode_size as u64)
    }

    fn read_inode(&self, ino: u32) -> KResult<Vec<u8>> {
        let mut raw = vec![0u8; self.inode_size as usize];
        self.disk.read_exact(self.inode_offset(ino)?, &mut raw)?;
        Ok(raw)
    }

    fn write_inode(&self, ino: u32, raw: &[u8]) -> KResult<()> {
        self.disk.write_all(self.inode_offset(ino)?, raw)
    }

    /// Önbellekteki ya da diskten okunan inode.
    fn iget(self: &Arc<Self>, ino: u32) -> KResult<Arc<Ext2Inode>> {
        if let Some(i) = self.inodes.lock().get(&ino).and_then(Weak::upgrade) {
            return Ok(i);
        }
        let raw = self.read_inode(ino)?;
        let mut map = self.inodes.lock();
        // Kilit bırakılmışken başka biri yüklemiş olabilir.
        if let Some(i) = map.get(&ino).and_then(Weak::upgrade) {
            return Ok(i);
        }
        let node = Arc::new(Ext2Inode {
            fs: self.clone(),
            ino,
            st: Mutex::new(IState::new(raw)),
        });
        map.retain(|_, w| w.strong_count() > 0);
        map.insert(ino, Arc::downgrade(&node));
        Ok(node)
    }

    // ───────────────────────── Ayırma ─────────────────────────

    fn blocks_in_group(&self, g: usize) -> u32 {
        let start = self.first_data_block + g as u32 * self.blocks_per_group;
        (self.blocks_count - start).min(self.blocks_per_group)
    }

    /// Bir veri bloğu ayırır; `goal` yakınındaki boş bloğu tercih eder.
    fn alloc_block(&self, goal: u32) -> KResult<u32> {
        if self.read_only {
            return Err(EROFS);
        }
        let mut a = self.alloc.lock();
        // Kökün ayrılmış blokları sıradan kullanıcılara verilmez.
        let reserved = r32(&a.sb, 8);
        if a.free_blocks == 0 || (a.free_blocks <= reserved && !super::current_creds().is_root()) {
            return Err(ENOSPC);
        }
        let ng = self.groups.len();
        let goal = goal.clamp(self.first_data_block, self.blocks_count - 1);
        let goal_group = ((goal - self.first_data_block) / self.blocks_per_group) as usize;
        let mut bitmap = vec![0u8; self.bs as usize];
        for k in 0..ng {
            let g = (goal_group + k) % ng;
            if a.counts[g].free_blocks == 0 {
                continue;
            }
            self.read_block(self.groups[g].block_bitmap, &mut bitmap)?;
            let n = self.blocks_in_group(g) as usize;
            let start = if k == 0 {
                ((goal - self.first_data_block) % self.blocks_per_group) as usize
            } else {
                0
            };
            let found = (start..n).chain(0..start).find(|&i| bitmap[i / 8] & (1 << (i % 8)) == 0);
            let Some(i) = found else {
                // Sayaç yanlış: düzelt ve devam et.
                a.counts[g].free_blocks = 0;
                continue;
            };
            bitmap[i / 8] |= 1 << (i % 8);
            self.write_block(self.groups[g].block_bitmap, &bitmap)?;
            a.counts[g].free_blocks -= 1;
            a.free_blocks -= 1;
            a.dirty = true;
            return Ok(self.first_data_block + g as u32 * self.blocks_per_group + i as u32);
        }
        Err(ENOSPC)
    }

    fn free_block(&self, b: u32) -> KResult<()> {
        self.check_block(b)?;
        let mut a = self.alloc.lock();
        let rel = b - self.first_data_block;
        let g = (rel / self.blocks_per_group) as usize;
        let i = (rel % self.blocks_per_group) as usize;
        let mut bitmap = vec![0u8; self.bs as usize];
        self.read_block(self.groups[g].block_bitmap, &mut bitmap)?;
        if bitmap[i / 8] & (1 << (i % 8)) == 0 {
            warn!("ext2 {}: zaten boş blok serbest bırakıldı: {b}", self.disk.name);
            return Ok(());
        }
        bitmap[i / 8] &= !(1 << (i % 8));
        self.write_block(self.groups[g].block_bitmap, &bitmap)?;
        a.counts[g].free_blocks += 1;
        a.free_blocks += 1;
        a.dirty = true;
        Ok(())
    }

    /// Yeni inode numarası ayırır. Dizinler en boş gruba yayılır, dosyalar
    /// üst dizinin grubunda kalır.
    fn alloc_inode(&self, dir: bool, parent: u32) -> KResult<u32> {
        if self.read_only {
            return Err(EROFS);
        }
        let mut a = self.alloc.lock();
        if a.free_inodes == 0 {
            return Err(ENOSPC);
        }
        let ng = self.groups.len();
        let pg = ((parent.max(1) - 1) / self.inodes_per_group) as usize;
        let order: Vec<usize> = if dir {
            let mut v: Vec<usize> = (0..ng).filter(|&g| a.counts[g].free_inodes > 0).collect();
            v.sort_by_key(|&g| (core::cmp::Reverse(a.counts[g].free_blocks), a.counts[g].used_dirs));
            v
        } else {
            (0..ng).map(|k| (pg + k) % ng).collect()
        };
        let mut bitmap = vec![0u8; self.bs as usize];
        for g in order {
            if a.counts[g].free_inodes == 0 {
                continue;
            }
            self.read_block(self.groups[g].inode_bitmap, &mut bitmap)?;
            let found = (0..self.inodes_per_group as usize).find(|&i| {
                let ino = g as u32 * self.inodes_per_group + i as u32 + 1;
                ino >= self.first_ino && bitmap[i / 8] & (1 << (i % 8)) == 0
            });
            let Some(i) = found else {
                a.counts[g].free_inodes = 0;
                continue;
            };
            bitmap[i / 8] |= 1 << (i % 8);
            self.write_block(self.groups[g].inode_bitmap, &bitmap)?;
            a.counts[g].free_inodes -= 1;
            a.free_inodes -= 1;
            if dir {
                a.counts[g].used_dirs += 1;
            }
            a.dirty = true;
            return Ok(g as u32 * self.inodes_per_group + i as u32 + 1);
        }
        Err(ENOSPC)
    }

    fn free_inode(&self, ino: u32, dir: bool) -> KResult<()> {
        let mut a = self.alloc.lock();
        let g = ((ino - 1) / self.inodes_per_group) as usize;
        let i = ((ino - 1) % self.inodes_per_group) as usize;
        let mut bitmap = vec![0u8; self.bs as usize];
        self.read_block(self.groups[g].inode_bitmap, &mut bitmap)?;
        bitmap[i / 8] &= !(1 << (i % 8));
        self.write_block(self.groups[g].inode_bitmap, &bitmap)?;
        a.counts[g].free_inodes += 1;
        a.free_inodes += 1;
        if dir {
            a.counts[g].used_dirs = a.counts[g].used_dirs.saturating_sub(1);
        }
        a.dirty = true;
        Ok(())
    }

    // ───────────────────────── Süperblok ─────────────────────────

    /// Sayaçları süperbloğa ve grup tablosuna yazar. `clean`: temiz kapanış.
    fn write_super(&self, clean: Option<bool>) -> KResult<()> {
        if self.read_only {
            return Ok(());
        }
        let mut a = self.alloc.lock();
        if !a.dirty && clean.is_none() {
            return Ok(());
        }
        let (fb, fi) = (a.free_blocks, a.free_inodes);
        w32(&mut a.sb, 12, fb);
        w32(&mut a.sb, 16, fi);
        w32(&mut a.sb, 48, now()); // s_wtime
        if let Some(c) = clean {
            let state = r16(&a.sb, 58);
            w16(&mut a.sb, 58, if c { state | 1 } else { state & !1 });
        }
        self.disk.write_all(1024, &a.sb)?;
        // Grup tablosu: yalnızca sayaç alanları değişir; blok blok güncelle.
        let gdt = (self.first_data_block as u64 + 1) * self.bs as u64;
        let mut table = vec![0u8; self.groups.len() * 32];
        self.disk.read_exact(gdt, &mut table)?;
        for (g, c) in a.counts.iter().enumerate() {
            let o = g * 32;
            w16(&mut table, o + 12, c.free_blocks as u16);
            w16(&mut table, o + 14, c.free_inodes as u16);
            w16(&mut table, o + 16, c.used_dirs as u16);
        }
        self.disk.write_all(gdt, &table)?;
        a.dirty = false;
        drop(a);
        crate::block::cache::flush_device(self.disk.dev_id)
    }

    pub fn usage(&self) -> (u64, u64) {
        let a = self.alloc.lock();
        (
            self.blocks_count as u64 * self.bs as u64,
            a.free_blocks as u64 * self.bs as u64,
        )
    }
}

fn mounted() -> Vec<Arc<Ext2Fs>> {
    MOUNTED.lock().iter().filter_map(Weak::upgrade).collect()
}

impl Ext2Fs {
    fn cached_inodes(&self) -> Vec<Arc<Ext2Inode>> {
        self.cached.lock().values().cloned().collect()
    }

    /// Bu dosya sisteminin bütün kirli sayfalarını yazar.
    fn writeback(&self) {
        if self.read_only {
            return;
        }
        for node in self.cached_inodes() {
            let mut st = node.st.lock();
            if let Err(e) = node.writeback_locked(&mut st) {
                warn!("ext2 {}: inode {} yazılamadı ({e})", self.disk.name, node.ino);
            }
        }
    }

    /// Sayfaları yazar ve önbellekten çıkarır (ayırma).
    fn drop_pages(&self) {
        self.writeback();
        let list: Vec<Arc<Ext2Inode>> = core::mem::take(&mut *self.cached.lock()).into_values().collect();
        for node in &list {
            let mut st = node.st.lock();
            st.in_cache = false;
            st.pages.clear();
        }
        drop(list);
    }
}

/// Sayfa önbelleği kancası: kirli sayfaları yazar.
fn writeback_hook() {
    for fs in mounted() {
        fs.writeback();
    }
}

/// Sayfa önbelleği kancası: en uzun süredir kullanılmayan inode'ların
/// sayfalarını bırakır. Meşgul inode'lar atlanır (kilitlenme olmaz).
fn shrink_hook(n: usize) -> usize {
    let mut nodes: Vec<(u64, Arc<Ext2Inode>)> = Vec::new();
    for fs in mounted() {
        for node in fs.cached_inodes() {
            let last = match node.st.try_lock() {
                Some(st) => st.pages.last_use(),
                None => continue,
            };
            nodes.push((last, node));
        }
    }
    nodes.sort_unstable_by_key(|(t, _)| *t);
    let mut freed = 0;
    for (_, node) in nodes {
        if freed >= n {
            break;
        }
        let Some(mut st) = node.st.try_lock() else { continue };
        freed += node.shrink_locked(&mut st, n - freed);
        if st.pages.is_empty() && st.in_cache {
            st.in_cache = false;
            let removed = node.fs.cached.lock().remove(&node.ino);
            drop(st);
            drop(removed);
        }
    }
    freed
}

/// Bütün ext2 dosya sistemlerinin sayfalarını ve süperbloklarını yazar.
fn sync_hook() {
    for fs in mounted() {
        fs.writeback();
        if let Err(e) = fs.write_super(None) {
            warn!("ext2 {}: süperblok yazılamadı ({e})", fs.disk.name);
        }
    }
}

// ───────────────────────── Inode ─────────────────────────

struct IState {
    raw: Vec<u8>,
    /// Bütün bağları silindi; son başvuru bırakılınca alanı serbest kalır.
    orphan: bool,
    /// Dosya içeriği sayfaları (yalnızca normal dosyalar)
    pages: Pages,
    /// `Ext2Fs::cached` içinde mi
    in_cache: bool,
    /// Ardışık okuma beklenen sonraki sayfa
    ra_next: u64,
    /// Etkin takas dosyası: yazılamaz, kesilemez
    swapfile: bool,
}

impl IState {
    fn new(raw: Vec<u8>) -> Self {
        IState {
            raw,
            orphan: false,
            pages: Pages::new(),
            in_cache: false,
            ra_next: 0,
            swapfile: false,
        }
    }
    fn mode(&self) -> u16 {
        r16(&self.raw, 0)
    }
    fn kind(&self) -> FileType {
        mode_kind(self.mode())
    }
    fn uid(&self) -> u32 {
        r16(&self.raw, 2) as u32 | (r16(&self.raw, 120) as u32) << 16
    }
    fn gid(&self) -> u32 {
        r16(&self.raw, 24) as u32 | (r16(&self.raw, 122) as u32) << 16
    }
    fn set_uid(&mut self, v: u32) {
        w16(&mut self.raw, 2, v as u16);
        w16(&mut self.raw, 120, (v >> 16) as u16);
    }
    fn set_gid(&mut self, v: u32) {
        w16(&mut self.raw, 24, v as u16);
        w16(&mut self.raw, 122, (v >> 16) as u16);
    }
    fn size(&self) -> u64 {
        let lo = r32(&self.raw, 4) as u64;
        if self.kind() == FileType::File { lo | (r32(&self.raw, 108) as u64) << 32 } else { lo }
    }
    fn set_size(&mut self, v: u64) {
        w32(&mut self.raw, 4, v as u32);
        if self.kind() == FileType::File {
            w32(&mut self.raw, 108, (v >> 32) as u32);
        }
    }
    fn links(&self) -> u16 {
        r16(&self.raw, 26)
    }
    fn set_links(&mut self, v: u16) {
        w16(&mut self.raw, 26, v);
    }
    fn blocks512(&self) -> u32 {
        r32(&self.raw, 28)
    }
    fn add_blocks512(&mut self, d: i64) {
        let v = (self.blocks512() as i64 + d).max(0) as u32;
        w32(&mut self.raw, 28, v);
    }
    fn flags(&self) -> u32 {
        r32(&self.raw, 32)
    }
    fn ptr(&self, i: usize) -> u32 {
        r32(&self.raw, 40 + i * 4)
    }
    fn set_ptr(&mut self, i: usize, v: u32) {
        w32(&mut self.raw, 40 + i * 4, v);
    }
    fn file_acl(&self) -> u32 {
        r32(&self.raw, 104)
    }
    fn touch_m(&mut self) {
        let t = now();
        w32(&mut self.raw, 16, t);
        w32(&mut self.raw, 12, t);
    }
    fn touch_c(&mut self) {
        w32(&mut self.raw, 12, now());
    }
    /// Hedefi inode içinde saklanan (bloksuz) sembolik bağ mı?
    fn is_fast_symlink(&self, bs: u32) -> bool {
        let acl = if self.file_acl() != 0 { bs / 512 } else { 0 };
        self.kind() == FileType::Symlink && self.blocks512() == acl
    }
}

pub struct Ext2Inode {
    fs: Arc<Ext2Fs>,
    ino: u32,
    st: Mutex<IState>,
}

/// `bmap` sırasında yeni ayrılan blokların sayısı (i_blocks güncellemesi için).
impl Ext2Inode {
    fn save(&self, st: &IState) -> KResult<()> {
        self.fs.write_inode(self.ino, &st.raw)
    }

    fn goal(&self) -> u32 {
        let g = (self.ino - 1) / self.fs.inodes_per_group;
        self.fs.first_data_block + g * self.fs.blocks_per_group
    }

    /// Dosya bloğu → disk bloğu. `create` ile eksik bloklar (ve dolaylı
    /// bloklar) sıfırlanmış olarak ayrılır. Delik için 0.
    fn bmap(&self, st: &mut IState, fblock: u64, create: bool) -> KResult<u32> {
        let fs = &self.fs;
        let per = fs.per();
        let bs512 = (fs.bs / 512) as i64;
        // Kök işaretçinin indisi ve ağaçtaki yol
        let (root_idx, mut path): (usize, Vec<u64>) = if fblock < NDIR {
            (fblock as usize, Vec::new())
        } else if fblock - NDIR < per {
            (12, vec![fblock - NDIR])
        } else if fblock - NDIR - per < per * per {
            let r = fblock - NDIR - per;
            (13, vec![r / per, r % per])
        } else if fblock - NDIR - per - per * per < per * per * per {
            let r = fblock - NDIR - per - per * per;
            (14, vec![r / (per * per), (r / per) % per, r % per])
        } else {
            return Err(EFBIG);
        };
        // Yeni blokları önceki bloğun yanına yerleştirmeye çalış.
        let goal = if fblock > 0 && fblock <= NDIR { st.ptr(fblock as usize - 1) + 1 } else { self.goal() };
        // Normal dosyaların veri blokları sayfa önbelleğinden bütün olarak
        // yazılır; sıfırlanmaları gerekmez (dolaylı bloklar her zaman sıfırlanır).
        let zero_leaf = st.kind() != FileType::File;
        let mut cur = st.ptr(root_idx);
        if cur == 0 {
            if !create {
                return Ok(0);
            }
            cur = fs.alloc_block(goal)?;
            if zero_leaf || !path.is_empty() {
                fs.zero_block(cur)?;
            }
            st.set_ptr(root_idx, cur);
            st.add_blocks512(bs512);
        }
        path.reverse();
        while let Some(idx) = path.pop() {
            let off = cur as u64 * fs.bs as u64 + idx * 4;
            fs.check_block(cur)?;
            let mut b = [0u8; 4];
            fs.disk.read_exact(off, &mut b)?;
            let mut next = u32::from_le_bytes(b);
            if next == 0 {
                if !create {
                    return Ok(0);
                }
                next = fs.alloc_block(cur + 1)?;
                if zero_leaf || !path.is_empty() {
                    fs.zero_block(next)?;
                }
                fs.disk.write_all(off, &next.to_le_bytes())?;
                st.add_blocks512(bs512);
            }
            cur = next;
        }
        Ok(cur)
    }

    /// `from` dosya bloğundan itibaren bütün blokları serbest bırakır.
    fn free_from(&self, st: &mut IState, from: u64) -> KResult<()> {
        let fs = &self.fs;
        let per = fs.per();
        let bs512 = (fs.bs / 512) as i64;
        for i in (from.min(NDIR) as usize)..NDIR as usize {
            let b = st.ptr(i);
            if b != 0 {
                fs.free_block(b)?;
                st.set_ptr(i, 0);
                st.add_blocks512(-bs512);
            }
        }
        // (kök indis, bu ağacın ilk dosya bloğu, derinlik)
        let trees = [(12usize, NDIR, 1u32), (13, NDIR + per, 2), (14, NDIR + per + per * per, 3)];
        for (idx, start, level) in trees {
            let b = st.ptr(idx);
            if b == 0 {
                continue;
            }
            let span = per.pow(level);
            if start + span <= from {
                continue;
            }
            let mut freed = 0;
            if self.trunc_tree(b, level, from.saturating_sub(start), &mut freed)? {
                st.set_ptr(idx, 0);
            }
            st.add_blocks512(-(freed as i64) * bs512);
        }
        Ok(())
    }

    /// Dolaylı blok ağacını budar; blok tamamen boşaldıysa serbest bırakıp true döner.
    fn trunc_tree(&self, blk: u32, level: u32, from: u64, freed: &mut u64) -> KResult<bool> {
        let fs = &self.fs;
        if level == 0 {
            if from == 0 {
                fs.free_block(blk)?;
                *freed += 1;
                return Ok(true);
            }
            return Ok(false);
        }
        let per = fs.per();
        let span = per.pow(level - 1);
        let mut buf = vec![0u8; fs.bs as usize];
        fs.read_block(blk, &mut buf)?;
        let mut changed = false;
        for i in 0..per as usize {
            let child = r32(&buf, i * 4);
            if child == 0 {
                continue;
            }
            let child_start = i as u64 * span;
            if child_start + span <= from {
                continue;
            }
            if self.trunc_tree(child, level - 1, from.saturating_sub(child_start), freed)? {
                w32(&mut buf, i * 4, 0);
                changed = true;
            }
        }
        if from == 0 {
            fs.free_block(blk)?;
            *freed += 1;
            return Ok(true);
        }
        if changed {
            fs.write_block(blk, &buf)?;
        }
        Ok(false)
    }

    // ─────────────── Sayfa önbelleği ───────────────

    /// Bir sayfadaki dosya blokları: (ilk, sayı).
    fn page_blocks(&self, idx: u64) -> (u64, u64) {
        let per = PG / self.fs.bs as u64;
        (idx * per, per)
    }

    /// Inode'u dosya sisteminin önbellek listesine ekler (sayfaları
    /// bırakılana kadar inode bellekte kalır).
    fn track(&self, st: &mut IState) {
        if st.in_cache || st.orphan {
            return;
        }
        let me = self.fs.inodes.lock().get(&self.ino).and_then(Weak::upgrade);
        if let Some(me) = me {
            self.fs.cached.lock().insert(self.ino, me);
            st.in_cache = true;
        }
    }

    /// Önbelleğe boş sayfa ekler; bellek yetmezse önce önbelleği küçültür.
    /// `keep` aralığındaki sayfalar (çağıranın o an doldurduğu sayfalar)
    /// bırakılmaz.
    fn alloc_page(&self, st: &mut IState, idx: u64, keep: (u64, u64)) -> KResult<()> {
        if pagecache::below_reserve() {
            // Yedeğe dokunmadan önce başka dosyaların eski sayfalarını bırak
            // (bu inode kilitli olduğundan onlar atlanır).
            pagecache::shrink(64);
            if !crate::mm::swap::can_alloc_user() {
                // Büyük bir dosya yazılırken önbelleğin çoğu bu dosyanın kirli
                // sayfalarıdır ve kilidi biz tuttuğumuz için başkası yazamaz:
                // kendi sayfalarımızı yazıp eskilerini bırakırız.
                self.shrink_self(st, 64, keep);
            }
            if !crate::mm::swap::can_alloc_user() {
                crate::mm::swap::reclaim_sync(32);
                if !crate::mm::swap::can_alloc_user() {
                    let fs = crate::mm::frame::stats();
                    warn!(
                        "ext2: sayfa için bellek yok: boş {} KiB / {} KiB, önbellek {} sayfa (bu dosya {}), yığın {} KiB",
                        fs.free_bytes / 1024,
                        fs.total_bytes / 1024,
                        pagecache::cached_pages(),
                        st.pages.len(),
                        crate::mm::heap::used_bytes() / 1024
                    );
                    return Err(ENOMEM);
                }
            }
        }
        if st.pages.insert_zeroed(idx).is_none() {
            pagecache::shrink(256);
            if st.pages.insert_zeroed(idx).is_none() {
                self.shrink_self(st, 256, keep);
                if st.pages.insert_zeroed(idx).is_none() {
                    return Err(ENOMEM);
                }
            }
        }
        self.track(st);
        Ok(())
    }

    /// Kilitli inode'un kirli sayfalarını yazar ve `keep` dışındaki en çok
    /// `n` temiz sayfasını bırakır.
    fn shrink_self(&self, st: &mut IState, n: usize, keep: (u64, u64)) -> usize {
        if st.pages.has_dirty() {
            if let Err(e) = self.writeback_locked(st) {
                warn!("ext2 {}: inode {} yazılamadı ({e})", self.fs.disk.name, self.ino);
            }
        }
        st.pages.drop_clean_except(n, keep.0, keep.1)
    }

    /// `[first, last]` aralığındaki eksik sayfaları diskten doldurur. Ardışık
    /// disk blokları tek istekte okunur.
    fn fill_pages(&self, st: &mut IState, first: u64, last: u64) -> KResult<()> {
        let mut missing = Vec::new();
        for idx in first..=last {
            if !st.pages.contains(idx) {
                if let Err(e) = self.alloc_page(st, idx, (first, last)) {
                    if missing.is_empty() || idx <= first {
                        return Err(e);
                    }
                    break; // önden okuma bellek yetmeyince kısalır
                }
                missing.push(idx);
            }
        }
        let r = self.fill_missing(st, &missing);
        if r.is_err() {
            for idx in missing {
                st.pages.remove(idx);
            }
        }
        r
    }

    fn fill_missing(&self, st: &mut IState, missing: &[u64]) -> KResult<()> {
        let bs = self.fs.bs as u64;
        let nblocks = st.size().div_ceil(bs);
        let max_run = MAX_IO / bs;
        // (ilk disk bloğu, ilk dosya bloğu, blok sayısı)
        let mut runs: Vec<(u32, u64, u64)> = Vec::new();
        for &idx in missing {
            let (fb0, per) = self.page_blocks(idx);
            for fb in fb0..(fb0 + per).min(nblocks) {
                let phys = self.bmap(st, fb, false)?;
                if phys == 0 {
                    continue;
                }
                self.fs.check_block(phys)?;
                if let Some(r) = runs.last_mut() {
                    if r.0 as u64 + r.2 == phys as u64 && r.1 + r.2 == fb && r.2 < max_run {
                        r.2 += 1;
                        continue;
                    }
                }
                runs.push((phys, fb, 1));
            }
        }
        let mut buf = Vec::new();
        for (phys, fb, cnt) in runs {
            buf.resize((cnt * bs) as usize, 0);
            cache::read_direct(&self.fs.disk, phys as u64 * bs, &mut buf)?;
            for k in 0..cnt {
                let pos = (fb + k) * bs;
                let off = (pos % PG) as usize;
                let page = st.pages.peek_mut(pos / PG).ok_or(EIO)?;
                page.data_mut()[off..off + bs as usize]
                    .copy_from_slice(&buf[(k * bs) as usize..((k + 1) * bs) as usize]);
            }
        }
        Ok(())
    }

    /// Kirli sayfaları diske yazar. Ardışık sayfaların ardışık blokları tek
    /// istekte yazılır.
    fn writeback_locked(&self, st: &mut IState) -> KResult<()> {
        let dirty = st.pages.dirty_indices();
        if dirty.is_empty() || self.fs.read_only {
            return Ok(());
        }
        let bs = self.fs.bs as u64;
        let nblocks = st.size().div_ceil(bs);
        let max_run = MAX_IO / bs;
        let mut runs: Vec<(u32, u64, u64)> = Vec::new();
        runs.try_reserve(dirty.len()).map_err(|_| ENOMEM)?;
        for &idx in &dirty {
            let (fb0, per) = self.page_blocks(idx);
            for fb in fb0..(fb0 + per).min(nblocks) {
                let phys = self.bmap(st, fb, false)?;
                if phys == 0 {
                    continue;
                }
                self.fs.check_block(phys)?;
                if let Some(r) = runs.last_mut() {
                    if r.0 as u64 + r.2 == phys as u64 && r.1 + r.2 == fb && r.2 < max_run {
                        r.2 += 1;
                        continue;
                    }
                }
                runs.push((phys, fb, 1));
            }
        }
        let mut buf: Vec<u8> = Vec::new();
        for (phys, fb, cnt) in runs {
            // Bellek tükenmişken (küçültme sırasında) panik yerine hata dön.
            let need = (cnt * bs) as usize;
            if need > buf.len() {
                buf.try_reserve_exact(need - buf.len()).map_err(|_| ENOMEM)?;
            }
            buf.resize(need, 0);
            for k in 0..cnt {
                let pos = (fb + k) * bs;
                let off = (pos % PG) as usize;
                let Some(page) = st.pages.peek(pos / PG) else {
                    warn!("ext2: geri yazmada sayfa {} yok (blok {})", pos / PG, fb + k);
                    return Err(EIO);
                };
                buf[(k * bs) as usize..((k + 1) * bs) as usize].copy_from_slice(&page.data()[off..off + bs as usize]);
            }
            cache::write_direct(&self.fs.disk, phys as u64 * bs, &buf)?;
        }
        for idx in dirty {
            if let Some(p) = st.pages.peek_mut(idx) {
                p.dirty = false;
            }
        }
        Ok(())
    }

    /// En eski `n` sayfayı (kirliyse önce yazarak) bırakır.
    fn shrink_locked(&self, st: &mut IState, n: usize) -> usize {
        if st.pages.has_dirty() {
            if let Err(e) = self.writeback_locked(st) {
                warn!("ext2 {}: inode {} yazılamadı ({e})", self.fs.disk.name, self.ino);
            }
        }
        st.pages.drop_clean(n)
    }

    fn read_data(&self, st: &mut IState, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        let size = st.size();
        if offset >= size || buf.is_empty() {
            return Ok(0);
        }
        let n = buf.len().min((size - offset) as usize);
        let first = offset / PG;
        let last = (offset + n as u64 - 1) / PG;
        if (first..=last).any(|i| !st.pages.contains(i)) {
            // Ardışık okumada sonraki sayfalar da tek seferde okunur.
            let mut fill_last = last;
            if first == st.ra_next || first == 0 {
                fill_last = (last + READAHEAD).min((size - 1) / PG);
            }
            self.fill_pages(st, first, fill_last)?;
        }
        st.ra_next = last + 1;
        let mut done = 0;
        while done < n {
            let pos = offset + done as u64;
            let within = (pos % PG) as usize;
            let chunk = (PG as usize - within).min(n - done);
            let page = st.pages.get(pos / PG).ok_or(EIO)?;
            buf[done..done + chunk].copy_from_slice(&page.data()[within..within + chunk]);
            done += chunk;
        }
        Ok(n)
    }

    fn write_data(&self, st: &mut IState, offset: u64, buf: &[u8]) -> KResult<usize> {
        let bs = self.fs.bs as u64;
        let end = offset.checked_add(buf.len() as u64).ok_or(EFBIG)?;
        let limit = if self.fs.large_file { 1u64 << 40 } else { (1u64 << 31) - 1 };
        if end > limit {
            return Err(EFBIG);
        }
        let old_size = st.size();
        let mut done = 0;
        let mut result = Ok(());
        while done < buf.len() {
            let pos = offset + done as u64;
            let idx = pos / PG;
            let within = (pos % PG) as usize;
            let chunk = (PG as usize - within).min(buf.len() - done);
            // Sayfa, bloklar ayrılmadan önce doldurulur: yeni ayrılan (henüz
            // yazılmamış) blokların eski içeriği okunmasın.
            if !st.pages.contains(idx) {
                let whole = within == 0 && chunk == PG as usize;
                let r = if !whole && idx * PG < old_size {
                    self.fill_pages(st, idx, idx)
                } else {
                    self.alloc_page(st, idx, (idx, idx))
                };
                if let Err(e) = r {
                    result = Err(e);
                    break;
                }
            }
            let mut alloc = Ok(());
            for fb in pos / bs..=(pos + chunk as u64 - 1) / bs {
                if let Err(e) = self.bmap(st, fb, true) {
                    alloc = Err(e);
                    break;
                }
            }
            if let Err(e) = alloc {
                result = Err(e);
                break;
            }
            let Some(page) = st.pages.get(idx) else {
                result = Err(EIO);
                break;
            };
            page.data_mut()[within..within + chunk].copy_from_slice(&buf[done..done + chunk]);
            page.mark_dirty();
            done += chunk;
        }
        if offset + done as u64 > st.size() {
            st.set_size(offset + done as u64);
        }
        if done > 0 {
            st.touch_m();
        }
        self.save(st)?;
        match result {
            Err(e) if done == 0 => Err(e),
            _ => Ok(done),
        }
    }

    fn truncate_locked(&self, st: &mut IState, size: u64) -> KResult<()> {
        let bs = self.fs.bs as u64;
        let old = st.size();
        if size < old {
            st.pages.remove_from(size.div_ceil(PG));
            if size % PG != 0 {
                if let Some(p) = st.pages.peek_mut(size / PG) {
                    p.data_mut()[(size % PG) as usize..].fill(0);
                }
            }
            self.free_from(st, size.div_ceil(bs))?;
            // Kalan son bloğun kuyruğunu sıfırla (sonradan büyütülünce eski veri görünmesin).
            if size % bs != 0 {
                let phys = self.bmap(st, size / bs, false)?;
                if phys != 0 {
                    let z = vec![0u8; (bs - size % bs) as usize];
                    self.fs.disk.write_all(phys as u64 * bs + size % bs, &z)?;
                }
            }
        }
        st.set_size(size);
        st.touch_m();
        self.save(st)
    }

    /// Bağ sayısı sıfırlanmış inode'un bütün alanını serbest bırakır.
    fn release(&self, st: &mut IState) -> KResult<()> {
        let dir = st.kind() == FileType::Directory;
        st.pages.clear();
        if !st.is_fast_symlink(self.fs.bs) {
            self.free_from(st, 0)?;
        }
        let acl = st.file_acl();
        if acl != 0 {
            // Genişletilmiş öznitelik bloğu: başvuru sayısını azalt.
            let mut b = vec![0u8; self.fs.bs as usize];
            if self.fs.read_block(acl, &mut b).is_ok() && r32(&b, 0) == 0xEA02_0000 {
                let refs = r32(&b, 4);
                if refs <= 1 {
                    self.fs.free_block(acl)?;
                } else {
                    w32(&mut b, 4, refs - 1);
                    self.fs.write_block(acl, &b)?;
                }
            }
            w32(&mut st.raw, 104, 0);
            st.add_blocks512(-((self.fs.bs / 512) as i64));
        }
        st.set_size(0);
        st.set_links(0);
        w32(&mut st.raw, 20, now().max(1)); // i_dtime
        self.save(st)?;
        self.fs.free_inode(self.ino, dir)
    }

    // ─────────────── Dizinler ───────────────

    /// Dizindeki girdileri (ad, inode, tür baytı) toplar.
    fn dir_entries(&self, st: &mut IState) -> KResult<Vec<(String, u32, u8)>> {
        let bs = self.fs.bs as usize;
        let nblocks = st.size().div_ceil(bs as u64);
        let mut buf = vec![0u8; bs];
        let mut out = Vec::new();
        for fb in 0..nblocks {
            let phys = self.bmap(st, fb, false)?;
            if phys == 0 {
                continue;
            }
            self.fs.read_block(phys, &mut buf)?;
            for e in parse_block(&buf)? {
                if e.ino == 0 {
                    continue;
                }
                let name = &buf[e.pos + 8..e.pos + 8 + e.name_len];
                out.push((String::from_utf8_lossy(name).into_owned(), e.ino, e.ftype));
            }
        }
        Ok(out)
    }

    fn find(&self, st: &mut IState, name: &str) -> KResult<Option<u32>> {
        let bs = self.fs.bs as usize;
        let nblocks = st.size().div_ceil(bs as u64);
        let mut buf = vec![0u8; bs];
        for fb in 0..nblocks {
            let phys = self.bmap(st, fb, false)?;
            if phys == 0 {
                continue;
            }
            self.fs.read_block(phys, &mut buf)?;
            for e in parse_block(&buf)? {
                if e.ino != 0 && &buf[e.pos + 8..e.pos + 8 + e.name_len] == name.as_bytes() {
                    return Ok(Some(e.ino));
                }
            }
        }
        Ok(None)
    }

    fn write_dirent(&self, buf: &mut [u8], pos: usize, ino: u32, rec_len: usize, name: &str, kind: FileType) {
        w32(buf, pos, ino);
        w16(buf, pos + 4, rec_len as u16);
        buf[pos + 6] = name.len() as u8;
        buf[pos + 7] = if self.fs.filetype { dirent_type(kind) } else { 0 };
        buf[pos + 8..pos + 8 + name.len()].copy_from_slice(name.as_bytes());
    }

    /// Dizine girdi ekler (boş yer yoksa yeni blok).
    fn add_entry(&self, st: &mut IState, name: &str, ino: u32, kind: FileType) -> KResult<()> {
        let bs = self.fs.bs as usize;
        let need = entry_len(name.len());
        let nblocks = st.size().div_ceil(bs as u64);
        let mut buf = vec![0u8; bs];
        if st.flags() & INDEX_FL != 0 {
            // htree dizini doğrusal güncelleniyor: dizin işaretini kaldır.
            let f = st.flags() & !INDEX_FL;
            w32(&mut st.raw, 32, f);
        }
        for fb in 0..nblocks {
            let phys = self.bmap(st, fb, false)?;
            if phys == 0 {
                continue;
            }
            self.fs.read_block(phys, &mut buf)?;
            for e in parse_block(&buf)? {
                if e.ino == 0 && e.rec_len >= need {
                    self.write_dirent(&mut buf, e.pos, ino, e.rec_len, name, kind);
                } else {
                    let used = entry_len(e.name_len);
                    if e.ino == 0 || e.rec_len < used + need {
                        continue;
                    }
                    w16(&mut buf, e.pos + 4, used as u16);
                    self.write_dirent(&mut buf, e.pos + used, ino, e.rec_len - used, name, kind);
                }
                self.fs.write_block(phys, &buf)?;
                st.touch_m();
                return self.save(st);
            }
        }
        // Yeni blok
        let phys = self.bmap(st, nblocks, true)?;
        buf.fill(0);
        self.write_dirent(&mut buf, 0, ino, bs, name, kind);
        self.fs.write_block(phys, &buf)?;
        st.set_size((nblocks + 1) * bs as u64);
        st.touch_m();
        self.save(st)
    }

    /// Dizinden girdiyi kaldırır; girdinin inode numarasını döner.
    fn remove_entry(&self, st: &mut IState, name: &str) -> KResult<u32> {
        let bs = self.fs.bs as usize;
        let nblocks = st.size().div_ceil(bs as u64);
        let mut buf = vec![0u8; bs];
        for fb in 0..nblocks {
            let phys = self.bmap(st, fb, false)?;
            if phys == 0 {
                continue;
            }
            self.fs.read_block(phys, &mut buf)?;
            let entries = parse_block(&buf)?;
            for (k, e) in entries.iter().enumerate() {
                if e.ino == 0 || &buf[e.pos + 8..e.pos + 8 + e.name_len] != name.as_bytes() {
                    continue;
                }
                if k == 0 {
                    w32(&mut buf, e.pos, 0);
                } else {
                    let prev = entries[k - 1];
                    w16(&mut buf, prev.pos + 4, (prev.rec_len + e.rec_len) as u16);
                }
                if st.flags() & INDEX_FL != 0 {
                    let f = st.flags() & !INDEX_FL;
                    w32(&mut st.raw, 32, f);
                }
                self.fs.write_block(phys, &buf)?;
                st.touch_m();
                self.save(st)?;
                return Ok(e.ino);
            }
        }
        Err(ENOENT)
    }

    /// ".." girdisini değiştirir (dizin taşınınca).
    fn set_dotdot(&self, st: &mut IState, parent: u32) -> KResult<()> {
        let phys = self.bmap(st, 0, false)?;
        if phys == 0 {
            return Err(EIO);
        }
        let mut buf = vec![0u8; self.fs.bs as usize];
        self.fs.read_block(phys, &mut buf)?;
        for e in parse_block(&buf)? {
            if e.name_len == 2 && &buf[e.pos + 8..e.pos + 10] == b".." {
                w32(&mut buf, e.pos, parent);
                return self.fs.write_block(phys, &buf);
            }
        }
        Err(EIO)
    }

    fn dotdot(&self) -> KResult<u32> {
        let mut st = self.st.lock();
        let entries = self.dir_entries(&mut st)?;
        entries.iter().find(|e| e.0 == "..").map(|e| e.1).ok_or(EIO)
    }

    fn is_empty_dir(&self, st: &mut IState) -> KResult<bool> {
        Ok(self.dir_entries(st)?.iter().all(|e| e.0 == "." || e.0 == ".."))
    }

    fn check_writable(&self) -> KResult<()> {
        if self.fs.read_only { Err(EROFS) } else { Ok(()) }
    }

    /// Yeni inode'u başlatır ve diske yazar.
    fn new_inode(&self, parent_st: &IState, kind: FileType, perm: u16) -> KResult<Arc<Ext2Inode>> {
        let fs = &self.fs;
        let dir = kind == FileType::Directory;
        let ino = fs.alloc_inode(dir, self.ino)?;
        let mut raw = vec![0u8; fs.inode_size as usize];
        let type_bits = match kind {
            FileType::Directory => S_IFDIR,
            FileType::Symlink => S_IFLNK,
            _ => S_IFREG,
        };
        let c = super::current_creds();
        let mut mode = type_bits | perm;
        // setgid dizin: grup üst dizinden, alt dizinler de setgid olur.
        let parent_sgid = parent_st.mode() & 0o2000 != 0;
        let gid = if parent_sgid { parent_st.gid() } else { c.egid };
        if parent_sgid && dir {
            mode |= 0o2000;
        }
        let t = now();
        w16(&mut raw, 0, mode);
        w32(&mut raw, 8, t);
        w32(&mut raw, 12, t);
        w32(&mut raw, 16, t);
        w16(&mut raw, 26, if dir { 2 } else { 1 });
        if fs.inode_size > 128 {
            // i_extra_isize: ek alan kullanılmıyor.
            w16(&mut raw, 128, 0);
        }
        let mut st = IState::new(raw);
        st.set_uid(c.euid);
        st.set_gid(gid);
        // i_generation (NFS için; rastgele)
        w32(&mut st.raw, 100, super::devfs::random_u64() as u32);
        let node = Arc::new(Ext2Inode {
            fs: fs.clone(),
            ino,
            st: Mutex::new(IState::new(st.raw.clone())),
        });
        if let Err(e) = fs.write_inode(ino, &st.raw) {
            let _ = fs.free_inode(ino, dir);
            return Err(e);
        }
        let mut map = fs.inodes.lock();
        map.retain(|_, w| w.strong_count() > 0);
        map.insert(ino, Arc::downgrade(&node));
        Ok(node)
    }

    /// Dizinde `perm` izinleriyle yeni bir dosya ya da dizin oluşturur.
    fn create_with(&self, name: &str, kind: FileType, perm: u16) -> KResult<Arc<dyn Inode>> {
        valid_name(name)?;
        self.check_writable()?;
        if !matches!(kind, FileType::File | FileType::Directory) {
            return Err(EINVAL);
        }
        let _op = self.fs.op.lock();
        let mut st = self.st.lock();
        if st.kind() != FileType::Directory {
            return Err(ENOTDIR);
        }
        if st.links() == 0 {
            return Err(ENOENT);
        }
        if self.find(&mut st, name)?.is_some() {
            return Err(EEXIST);
        }
        let dir = kind == FileType::Directory;
        if dir && st.links() >= LINK_MAX {
            return Err(EMLINK);
        }
        let node = self.new_inode(&st, kind, perm)?;
        if dir {
            // "." ve ".." girdileriyle ilk blok
            let mut cst = node.st.lock();
            let res = (|| {
                let phys = node.bmap(&mut cst, 0, true)?;
                let bs = self.fs.bs as usize;
                let mut buf = vec![0u8; bs];
                node.write_dirent(&mut buf, 0, node.ino, 12, ".", FileType::Directory);
                node.write_dirent(&mut buf, 12, self.ino, bs - 12, "..", FileType::Directory);
                self.fs.write_block(phys, &buf)?;
                cst.set_size(bs as u64);
                node.save(&cst)
            })();
            if let Err(e) = res {
                cst.set_links(0);
                let _ = node.release(&mut cst);
                return Err(e);
            }
        }
        if let Err(e) = self.add_entry(&mut st, name, node.ino, kind) {
            let mut cst = node.st.lock();
            cst.set_links(0);
            let _ = node.release(&mut cst);
            return Err(e);
        }
        if dir {
            let l = st.links();
            st.set_links(l + 1);
            self.save(&st)?;
        }
        Ok(node)
    }

    fn as_ext2(node: &Arc<dyn Inode>) -> Option<&Ext2Inode> {
        node.as_any().downcast_ref::<Ext2Inode>()
    }

    /// Bağ sayısı azalan inode'u gerekirse hemen ya da son kapanışta serbest bırakır.
    fn drop_link(&self, child: &Arc<Ext2Inode>, st: &mut IState) -> KResult<()> {
        if st.links() > 0 {
            st.touch_c();
            return child.save(st);
        }
        // Silinen dosya sayfa önbelleği listesinde tutulmaz (yoksa hiç
        // serbest kalmaz); sayfaları son başvuruyla birlikte bırakılır.
        if st.in_cache {
            st.in_cache = false;
            let removed = self.fs.cached.lock().remove(&child.ino);
            drop(removed);
        }
        // Başka açık başvuru yoksa (bizimki + önbellekteki zayıf olan) hemen.
        if Arc::strong_count(child) <= 1 {
            child.release(st)
        } else {
            st.orphan = true;
            child.save(st)
        }
    }
}

impl Drop for Ext2Inode {
    fn drop(&mut self) {
        let st = self.st.get_mut();
        if st.orphan && !self.fs.read_only {
            st.orphan = false;
            st.pages.clear();
            let mut tmp = IState::new(core::mem::take(&mut st.raw));
            if let Err(e) = self.release(&mut tmp) {
                warn!("ext2 {}: inode {} serbest bırakılamadı ({e})", self.fs.disk.name, self.ino);
            }
        }
    }
}

impl Inode for Ext2Inode {
    fn stat(&self) -> Stat {
        let st = self.st.lock();
        let mtime = r32(&st.raw, 16) as u64;
        Stat {
            kind: st.kind() as u8,
            size: st.size(),
            inode: self.ino as u64,
            mode: (st.mode() & 0o7777) as u32,
            nlink: st.links() as u32,
            mtime,
            ctime: r32(&st.raw, 12) as u64,
            blocks: st.blocks512() as u64,
            uid: st.uid(),
            gid: st.gid(),
            ..Default::default()
        }
    }

    fn kind(&self) -> FileType {
        self.st.lock().kind()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], _nb: bool) -> KResult<usize> {
        let mut st = self.st.lock();
        match st.kind() {
            FileType::Directory => Err(EISDIR),
            FileType::File => self.read_data(&mut st, offset, buf),
            _ => Err(EINVAL),
        }
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> KResult<usize> {
        self.check_writable()?;
        let mut st = self.st.lock();
        match st.kind() {
            FileType::Directory => Err(EISDIR),
            FileType::File if st.swapfile => Err(ETXTBSY),
            FileType::File => self.write_data(&mut st, offset, buf),
            _ => Err(EINVAL),
        }
    }

    fn truncate(&self, size: u64) -> KResult<()> {
        self.check_writable()?;
        let mut st = self.st.lock();
        if st.kind() != FileType::File {
            return Err(EISDIR);
        }
        if st.swapfile {
            return Err(ETXTBSY);
        }
        let limit = if self.fs.large_file { 1u64 << 40 } else { (1u64 << 31) - 1 };
        if size > limit {
            return Err(EFBIG);
        }
        self.truncate_locked(&mut st, size)
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        let ino = {
            let mut st = self.st.lock();
            if st.kind() != FileType::Directory {
                return Err(ENOTDIR);
            }
            self.find(&mut st, name)?.ok_or(ENOENT)?
        };
        Ok(self.fs.iget(ino)?)
    }

    fn create(&self, name: &str, kind: FileType) -> KResult<Arc<dyn Inode>> {
        self.create_with(name, kind, if kind == FileType::Directory { 0o755 } else { 0o644 })
    }

    fn create_private(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        self.create_with(name, FileType::File, 0o600)
    }

    fn sync(&self) -> KResult<()> {
        self.check_writable()?;
        let mut st = self.st.lock();
        self.writeback_locked(&mut st)?;
        self.save(&st)?;
        drop(st);
        self.fs.disk.sync()
    }

    fn unlink(&self, name: &str) -> KResult<()> {
        if name == "." || name == ".." {
            return Err(EINVAL);
        }
        self.check_writable()?;
        let _op = self.fs.op.lock();
        let mut st = self.st.lock();
        let ino = self.find(&mut st, name)?.ok_or(ENOENT)?;
        let child = self.fs.iget(ino)?;
        let mut cst = child.st.lock();
        let dir = cst.kind() == FileType::Directory;
        if dir && !child.is_empty_dir(&mut cst)? {
            return Err(ENOTEMPTY);
        }
        self.remove_entry(&mut st, name)?;
        if dir {
            cst.set_links(0);
            let l = st.links();
            st.set_links(l.saturating_sub(1));
            self.save(&st)?;
        } else {
            let l = cst.links();
            cst.set_links(l.saturating_sub(1));
        }
        drop(st);
        self.drop_link(&child, &mut cst)
    }

    fn rename(&self, old_name: &str, new_dir: &Arc<dyn Inode>, new_name: &str) -> KResult<()> {
        valid_name(new_name)?;
        if old_name == "." || old_name == ".." {
            return Err(EINVAL);
        }
        self.check_writable()?;
        let target = Self::as_ext2(new_dir).ok_or(EXDEV)?;
        if !Arc::ptr_eq(&target.fs, &self.fs) {
            return Err(EXDEV);
        }
        let _op = self.fs.op.lock();
        let same = target.ino == self.ino;
        let src_ino = {
            let mut st = self.st.lock();
            self.find(&mut st, old_name)?.ok_or(ENOENT)?
        };
        let child = self.fs.iget(src_ino)?;
        let is_dir = child.st.lock().kind() == FileType::Directory;
        // Dizin kendi alt ağacına taşınamaz.
        if is_dir && !same {
            let mut cur = target.ino;
            while cur != ROOT_INO {
                if cur == src_ino {
                    return Err(EINVAL);
                }
                let parent = self.fs.iget(cur)?.dotdot()?;
                if parent == cur {
                    break;
                }
                cur = parent;
            }
        }
        // Hedefte aynı ad varsa önce o kaldırılır.
        let existing = {
            let mut tst = target.st.lock();
            target.find(&mut tst, new_name)?
        };
        if let Some(e) = existing {
            if e == src_ino {
                return Ok(());
            }
            let victim = self.fs.iget(e)?;
            let mut vst = victim.st.lock();
            let vdir = vst.kind() == FileType::Directory;
            if vdir != is_dir {
                return Err(if vdir { EISDIR } else { ENOTDIR });
            }
            if vdir && !victim.is_empty_dir(&mut vst)? {
                return Err(ENOTEMPTY);
            }
            let mut tst = target.st.lock();
            target.remove_entry(&mut tst, new_name)?;
            if vdir {
                vst.set_links(0);
                let l = tst.links();
                tst.set_links(l.saturating_sub(1));
                target.save(&tst)?;
            } else {
                let l = vst.links();
                vst.set_links(l.saturating_sub(1));
            }
            drop(tst);
            target.drop_link(&victim, &mut vst)?;
        }
        let kind = child.st.lock().kind();
        {
            let mut tst = target.st.lock();
            if is_dir && !same && tst.links() >= LINK_MAX {
                return Err(EMLINK);
            }
            target.add_entry(&mut tst, new_name, src_ino, kind)?;
            if is_dir && !same {
                let l = tst.links();
                tst.set_links(l + 1);
                target.save(&tst)?;
            }
        }
        {
            let mut st = self.st.lock();
            self.remove_entry(&mut st, old_name)?;
            if is_dir && !same {
                let l = st.links();
                st.set_links(l.saturating_sub(1));
                self.save(&st)?;
            }
        }
        let mut cst = child.st.lock();
        if is_dir && !same {
            child.set_dotdot(&mut cst, target.ino)?;
        }
        cst.touch_c();
        child.save(&cst)
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        let entries = {
            let mut st = self.st.lock();
            if st.kind() != FileType::Directory {
                return Err(ENOTDIR);
            }
            self.dir_entries(&mut st)?
        };
        let mut out = Vec::with_capacity(entries.len());
        for (name, ino, t) in entries {
            if name == "." || name == ".." {
                continue;
            }
            let kind = match dirent_kind(t).filter(|_| self.fs.filetype) {
                Some(k) => k,
                None => self.fs.iget(ino).map(|i| i.kind()).unwrap_or(FileType::File),
            };
            out.push(DirEntry {
                name,
                kind,
                inode: ino as u64,
            });
        }
        Ok(out)
    }

    fn readlink(&self) -> KResult<String> {
        let mut st = self.st.lock();
        if st.kind() != FileType::Symlink {
            return Err(EINVAL);
        }
        let size = st.size() as usize;
        if size > 4096 {
            return Err(EIO);
        }
        let mut buf = vec![0u8; size];
        if st.is_fast_symlink(self.fs.bs) {
            if size > FAST_SYMLINK_MAX {
                return Err(EIO);
            }
            buf.copy_from_slice(&st.raw[40..40 + size]);
        } else {
            let bs = self.fs.bs as u64;
            let phys = self.bmap(&mut st, 0, false)?;
            if phys == 0 {
                return Err(EIO);
            }
            self.fs.disk.read_exact(phys as u64 * bs, &mut buf)?;
        }
        String::from_utf8(buf).map_err(|_| EINVAL)
    }

    fn symlink(&self, name: &str, target: &str) -> KResult<()> {
        valid_name(name)?;
        self.check_writable()?;
        if target.len() >= self.fs.bs as usize {
            return Err(ENAMETOOLONG);
        }
        let _op = self.fs.op.lock();
        let mut st = self.st.lock();
        if st.kind() != FileType::Directory {
            return Err(ENOTDIR);
        }
        if self.find(&mut st, name)?.is_some() {
            return Err(EEXIST);
        }
        let node = self.new_inode(&st, FileType::Symlink, 0o777)?;
        {
            let mut nst = node.st.lock();
            let res = if target.len() < FAST_SYMLINK_MAX {
                nst.raw[40..40 + target.len()].copy_from_slice(target.as_bytes());
                nst.set_size(target.len() as u64);
                node.save(&nst)
            } else {
                (|| {
                    let phys = node.bmap(&mut nst, 0, true)?;
                    let mut buf = vec![0u8; self.fs.bs as usize];
                    buf[..target.len()].copy_from_slice(target.as_bytes());
                    self.fs.write_block(phys, &buf)?;
                    nst.set_size(target.len() as u64);
                    node.save(&nst)
                })()
            };
            if let Err(e) = res {
                nst.set_links(0);
                let _ = node.release(&mut nst);
                return Err(e);
            }
        }
        if let Err(e) = self.add_entry(&mut st, name, node.ino, FileType::Symlink) {
            let mut nst = node.st.lock();
            nst.set_links(0);
            let _ = node.release(&mut nst);
            return Err(e);
        }
        Ok(())
    }

    fn link(&self, name: &str, inode: &Arc<dyn Inode>) -> KResult<()> {
        valid_name(name)?;
        self.check_writable()?;
        let other = Self::as_ext2(inode).ok_or(EXDEV)?;
        if !Arc::ptr_eq(&other.fs, &self.fs) {
            return Err(EXDEV);
        }
        let _op = self.fs.op.lock();
        let node = self.fs.iget(other.ino)?;
        let mut st = self.st.lock();
        if self.find(&mut st, name)?.is_some() {
            return Err(EEXIST);
        }
        let nst = node.st.lock();
        let kind = nst.kind();
        if kind == FileType::Directory {
            return Err(EPERM);
        }
        if nst.links() == 0 {
            return Err(ENOENT);
        }
        if nst.links() >= LINK_MAX {
            return Err(EMLINK);
        }
        drop(nst);
        self.add_entry(&mut st, name, node.ino, kind)?;
        let mut nst = node.st.lock();
        let l = nst.links();
        nst.set_links(l + 1);
        nst.touch_c();
        node.save(&nst)
    }

    fn set_attr(&self, mode: Option<u32>, uid: Option<u32>, gid: Option<u32>) -> KResult<()> {
        self.check_writable()?;
        let mut st = self.st.lock();
        if let Some(m) = mode {
            let v = (st.mode() & S_IFMT) | (m as u16 & 0o7777);
            w16(&mut st.raw, 0, v);
        }
        if let Some(u) = uid {
            st.set_uid(u);
        }
        if let Some(g) = gid {
            st.set_gid(g);
        }
        st.touch_c();
        self.save(&st)
    }

    fn set_times(&self, atime: Option<u64>, mtime: Option<u64>) -> KResult<()> {
        self.check_writable()?;
        let mut st = self.st.lock();
        if let Some(a) = atime {
            w32(&mut st.raw, 8, a as u32);
        }
        if let Some(m) = mtime {
            w32(&mut st.raw, 16, m as u32);
        }
        st.touch_c();
        self.save(&st)
    }

    fn fs_id(&self) -> usize {
        self.fs.fs_id
    }

    fn fs_usage(&self) -> Option<(u64, u64)> {
        Some(self.fs.usage())
    }

    fn swap_map(&self, len: u64) -> KResult<(Arc<Disk>, u32, Vec<u64>)> {
        self.check_writable()?;
        let mut st = self.st.lock();
        if st.kind() != FileType::File || st.swapfile {
            return Err(EINVAL);
        }
        // Takas G/Ç'si önbelleği atlar: önce dosyanın sayfaları yazılıp bırakılır.
        self.writeback_locked(&mut st)?;
        st.pages.clear();
        let bs = self.fs.bs as u64;
        let n = len.min(st.size()) / bs;
        let mut offs = Vec::new();
        offs.try_reserve_exact(n as usize).map_err(|_| ENOMEM)?;
        for fb in 0..n {
            let phys = self.bmap(&mut st, fb, false)?;
            if phys == 0 {
                // Delikli dosya takas olamaz (mkswap dosyayı doldurur).
                return Err(EINVAL);
            }
            self.fs.check_block(phys)?;
            offs.push(phys as u64 * bs);
        }
        st.swapfile = true;
        Ok((self.fs.disk.clone(), self.fs.bs, offs))
    }

    fn swap_release(&self) {
        self.st.lock().swapfile = false;
    }

    fn on_unmount(&self) {
        self.fs.drop_pages();
        if let Err(e) = self.fs.write_super(Some(true)) {
            warn!("ext2 {}: temiz kapanış yazılamadı ({e})", self.fs.disk.name);
        }
        MOUNTED.lock().retain(|w| w.upgrade().is_some_and(|f| !Arc::ptr_eq(&f, &self.fs)));
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

// ───────────────────────── Bağlama ─────────────────────────

/// Aygıtta ext2/3 süperbloğu var mı?
pub fn probe(disk: &Disk) -> bool {
    let mut b = [0u8; 2];
    disk.read_exact(1024 + 56, &mut b).is_ok() && u16::from_le_bytes(b) == MAGIC
}

pub fn mount(disk: Arc<Disk>) -> KResult<Arc<dyn Inode>> {
    let mut sb = vec![0u8; 1024];
    disk.read_exact(1024, &mut sb)?;
    if r16(&sb, 56) != MAGIC {
        return Err(EINVAL);
    }
    let rev = r32(&sb, 76);
    let log_bs = r32(&sb, 24);
    if log_bs > 2 {
        info!("ext2 {}: {} KiB blok desteklenmiyor", disk.name, 1 << log_bs);
        return Err(EINVAL);
    }
    let bs = 1024u32 << log_bs;
    let (inode_size, first_ino, compat, incompat, ro_compat) = if rev >= 1 {
        (r16(&sb, 88) as u32, r32(&sb, 84), r32(&sb, 92), r32(&sb, 96), r32(&sb, 100))
    } else {
        (128, 11, 0, 0, 0)
    };
    if incompat & INCOMPAT_RECOVER != 0 {
        info!("ext2 {}: günlük kurtarma bekliyor (önce e2fsck)", disk.name);
        return Err(EINVAL);
    }
    if incompat & !INCOMPAT_SUPPORTED != 0 {
        info!(
            "ext2 {}: desteklenmeyen özellikler ({:#x}); ext4 olabilir",
            disk.name,
            incompat & !INCOMPAT_SUPPORTED
        );
        return Err(EINVAL);
    }
    let read_only = ro_compat & !RO_COMPAT_SUPPORTED != 0 || disk.dev.read_only();
    let blocks_count = r32(&sb, 4);
    let inodes_count = r32(&sb, 0);
    let first_data_block = r32(&sb, 20);
    let blocks_per_group = r32(&sb, 32);
    let inodes_per_group = r32(&sb, 40);
    if blocks_per_group == 0
        || inodes_per_group == 0
        || inode_size < 128
        || !inode_size.is_power_of_two()
        || inode_size > bs
        || blocks_count as u64 * bs as u64 > disk.size
    {
        return Err(EINVAL);
    }
    let ngroups = (blocks_count - first_data_block).div_ceil(blocks_per_group) as usize;
    let mut table = vec![0u8; ngroups * 32];
    disk.read_exact((first_data_block as u64 + 1) * bs as u64, &mut table)?;
    let mut groups = Vec::with_capacity(ngroups);
    let mut counts = Vec::with_capacity(ngroups);
    for g in 0..ngroups {
        let o = g * 32;
        let loc = GroupLoc {
            block_bitmap: r32(&table, o),
            inode_bitmap: r32(&table, o + 4),
            inode_table: r32(&table, o + 8),
        };
        for b in [loc.block_bitmap, loc.inode_bitmap, loc.inode_table] {
            if b < first_data_block || b >= blocks_count {
                return Err(EINVAL);
            }
        }
        groups.push(loc);
        counts.push(GroupCounts {
            free_blocks: r16(&table, o + 12) as u32,
            free_inodes: r16(&table, o + 14) as u32,
            used_dirs: r16(&table, o + 16) as u32,
        });
    }
    let label = String::from_utf8_lossy(&sb[120..136]).trim_end_matches('\0').into();
    // Gerçek boş sayılar grup tablosundan (süperbloktaki eski olabilir).
    let free_blocks = counts.iter().map(|c| c.free_blocks).sum();
    let free_inodes = counts.iter().map(|c| c.free_inodes).sum();
    let fs = Arc::new(Ext2Fs {
        fs_id: NEXT_FS_ID.fetch_add(1, Ordering::Relaxed),
        bs,
        blocks_count,
        first_data_block,
        blocks_per_group,
        inodes_per_group,
        inodes_count,
        inode_size,
        first_ino,
        groups,
        filetype: incompat & INCOMPAT_FILETYPE != 0,
        large_file: ro_compat & RO_COMPAT_LARGE_FILE != 0,
        read_only,
        label,
        alloc: Mutex::new(Alloc {
            sb,
            counts,
            free_blocks,
            free_inodes,
            dirty: false,
        }),
        inodes: Mutex::new(BTreeMap::new()),
        cached: Mutex::new(BTreeMap::new()),
        op: Mutex::new(()),
        disk: disk.clone(),
    });
    let root = fs.iget(ROOT_INO)?;
    if root.kind() != FileType::Directory {
        return Err(EINVAL);
    }
    if !read_only {
        // Bağlı ve kirli: temiz kapanmazsa e2fsck denetler.
        {
            let mut a = fs.alloc.lock();
            let t = now();
            w32(&mut a.sb, 44, t); // s_mtime
            let mc = r16(&a.sb, 52);
            w16(&mut a.sb, 52, mc.wrapping_add(1));
            let state = r16(&a.sb, 58);
            if state & 1 == 0 {
                warn!("ext2 {}: temiz kapatılmamış (e2fsck önerilir)", disk.name);
            }
            a.dirty = true;
        }
        fs.write_super(Some(false))?;
    }
    static HOOK: spin::Once<()> = spin::Once::new();
    HOOK.call_once(|| {
        super::register_sync_hook(sync_hook);
        pagecache::register(writeback_hook, shrink_hook);
    });
    MOUNTED.lock().push(Arc::downgrade(&fs));
    let _ = compat & COMPAT_DIR_INDEX;
    info!(
        "ext2         : {} \"{}\" {} blok × {}, {} boş{}",
        disk.name,
        fs.label,
        blocks_count,
        crate::util::Bytes(bs as u64),
        crate::util::Bytes(fs.usage().1),
        if read_only { " (salt okunur)" } else { "" }
    );
    Ok(root)
}
