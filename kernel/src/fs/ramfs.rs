//! Bellek içi dosya sistemi (kök dosya sistemi ve /tmp).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use larp_abi::{Stat, errno::*};

use super::paged::PagedBuf;
use super::{DirEntry, FileType, Inode, KResult, alloc_inode_number};
use crate::sync::Mutex;

static NEXT_FS_ID: AtomicUsize = AtomicUsize::new(1000);

enum Data {
    File(PagedBuf),
    Dir(BTreeMap<String, Arc<RamInode>>),
}

pub struct RamInode {
    ino: u64,
    fs_id: usize,
    kind: FileType,
    data: Mutex<Data>,
    mtime: AtomicU64,
    ctime: u64,
    mode: AtomicU32,
    /// Sabit bağ sayısı (dosyalar için)
    links: AtomicU32,
    uid: AtomicU32,
    gid: AtomicU32,
}

pub struct RamFs;

impl RamFs {
    pub fn new_root() -> Arc<RamInode> {
        let id = NEXT_FS_ID.fetch_add(1, Ordering::Relaxed);
        RamInode::new(FileType::Directory, id)
    }
}

impl RamInode {
    fn new(kind: FileType, fs_id: usize) -> Arc<Self> {
        let now = crate::time::now_unix();
        // Sahip: oluşturan sürecin etkin kimliği
        let c = super::current_creds();
        Arc::new(Self {
            ino: alloc_inode_number(),
            fs_id,
            kind,
            data: Mutex::new(match kind {
                FileType::Directory => Data::Dir(BTreeMap::new()),
                _ => Data::File(PagedBuf::new()),
            }),
            mtime: AtomicU64::new(now),
            ctime: now,
            mode: AtomicU32::new(match kind {
                FileType::Directory => 0o755,
                FileType::Symlink => 0o777,
                _ => 0o644,
            }),
            links: AtomicU32::new(1),
            uid: AtomicU32::new(c.euid),
            gid: AtomicU32::new(c.egid),
        })
    }

    fn touch(&self) {
        self.mtime.store(crate::time::now_unix(), Ordering::Relaxed);
    }

    /// Kernel içinden doğrudan içerik yazma.
    pub fn set_contents(&self, bytes: &[u8]) {
        if let Data::File(v) = &mut *self.data.lock() {
            v.clear();
            let _ = v.write_at(0, bytes);
        }
    }

    /// İçeriği kopyalamadan `bytes`'a bağlar (initrd dosyaları).
    pub fn set_static(&self, bytes: &'static [u8]) {
        if let Data::File(v) = &mut *self.data.lock() {
            *v = PagedBuf::from_static(bytes);
        }
    }

    pub fn create_child(self: &Arc<Self>, name: &str, kind: FileType) -> KResult<Arc<RamInode>> {
        let mut d = self.data.lock();
        let Data::Dir(map) = &mut *d else {
            return Err(ENOTDIR);
        };
        if let Some(existing) = map.get(name) {
            return if existing.kind == kind && kind == FileType::Directory {
                Ok(existing.clone())
            } else {
                Err(EEXIST)
            };
        }
        let node = RamInode::new(kind, self.fs_id);
        map.insert(String::from(name), node.clone());
        drop(d);
        self.touch();
        Ok(node)
    }

    /// Hazırlanmış düğümü bu dizine ekler.
    fn create_node(&self, name: &str, node: Arc<RamInode>) -> KResult<Arc<dyn Inode>> {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return Err(EINVAL);
        }
        let mut d = self.data.lock();
        let Data::Dir(map) = &mut *d else {
            return Err(ENOTDIR);
        };
        if map.contains_key(name) {
            return Err(EEXIST);
        }
        map.insert(String::from(name), node.clone());
        drop(d);
        self.touch();
        Ok(node)
    }
}

impl Inode for RamInode {
    fn stat(&self) -> Stat {
        let (size, nlink) = match &*self.data.lock() {
            Data::File(v) => (v.len() as u64, self.links.load(Ordering::Relaxed)),
            Data::Dir(m) => (m.len() as u64, 2),
        };
        let resident = match &*self.data.lock() {
            Data::File(v) => v.resident_pages() as u64 * 8,
            Data::Dir(_) => 0,
        };
        Stat {
            kind: self.kind as u8,
            size,
            inode: self.ino,
            mode: self.mode.load(Ordering::Relaxed),
            uid: self.uid.load(Ordering::Relaxed),
            gid: self.gid.load(Ordering::Relaxed),
            nlink,
            mtime: self.mtime.load(Ordering::Relaxed),
            ctime: self.ctime,
            blocks: if self.kind == FileType::Directory { size.div_ceil(512) } else { resident },
            ..Default::default()
        }
    }

    fn kind(&self) -> FileType {
        self.kind
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], _nb: bool) -> KResult<usize> {
        if self.kind == FileType::Symlink {
            return Err(EINVAL);
        }
        match &*self.data.lock() {
            Data::File(v) => Ok(v.read_at(offset as usize, buf)),
            Data::Dir(_) => Err(EISDIR),
        }
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> KResult<usize> {
        let mut d = self.data.lock();
        let Data::File(v) = &mut *d else {
            return Err(EISDIR);
        };
        let off = offset as usize;
        let end = off.checked_add(buf.len()).ok_or(EFBIG)?;
        if end > 1 << 32 {
            return Err(EFBIG);
        }
        v.write_at(off, buf).map_err(|_| ENOSPC)?;
        drop(d);
        self.touch();
        Ok(buf.len())
    }

    fn truncate(&self, size: u64) -> KResult<()> {
        let mut d = self.data.lock();
        let Data::File(v) = &mut *d else {
            return Err(EISDIR);
        };
        if size > 1 << 32 {
            return Err(EFBIG);
        }
        v.truncate(size as usize);
        drop(d);
        self.touch();
        Ok(())
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        match &*self.data.lock() {
            Data::Dir(m) => m
                .get(name)
                .cloned()
                .map(|n| n as Arc<dyn Inode>)
                .ok_or(ENOENT),
            Data::File(_) => Err(ENOTDIR),
        }
    }

    fn create(&self, name: &str, kind: FileType) -> KResult<Arc<dyn Inode>> {
        self.create_node(name, RamInode::new(kind, self.fs_id))
    }

    fn create_private(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        let node = RamInode::new(FileType::File, self.fs_id);
        node.mode.store(0o600, Ordering::Relaxed);
        self.create_node(name, node)
    }

    fn unlink(&self, name: &str) -> KResult<()> {
        let mut d = self.data.lock();
        let Data::Dir(map) = &mut *d else {
            return Err(ENOTDIR);
        };
        let node = map.get(name).ok_or(ENOENT)?;
        if let Data::Dir(children) = &*node.data.lock() {
            if !children.is_empty() {
                return Err(ENOTEMPTY);
            }
        }
        let node = map.remove(name).unwrap();
        node.links.fetch_sub(1, Ordering::Relaxed);
        drop(d);
        self.touch();
        Ok(())
    }

    fn readlink(&self) -> KResult<String> {
        if self.kind != FileType::Symlink {
            return Err(EINVAL);
        }
        let Data::File(v) = &*self.data.lock() else {
            return Err(EINVAL);
        };
        let mut buf = alloc::vec![0u8; v.len()];
        v.read_at(0, &mut buf);
        String::from_utf8(buf).map_err(|_| EINVAL)
    }

    fn symlink(&self, name: &str, target: &str) -> KResult<()> {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return Err(EINVAL);
        }
        let mut d = self.data.lock();
        let Data::Dir(map) = &mut *d else {
            return Err(ENOTDIR);
        };
        if map.contains_key(name) {
            return Err(EEXIST);
        }
        let node = RamInode::new(FileType::Symlink, self.fs_id);
        node.set_contents(target.as_bytes());
        map.insert(String::from(name), node);
        drop(d);
        self.touch();
        Ok(())
    }

    fn link(&self, name: &str, inode: &Arc<dyn Inode>) -> KResult<()> {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return Err(EINVAL);
        }
        // Arc<dyn Inode> → Arc<RamInode>: aynı dosya sistemi denetlendi.
        if inode.as_any().downcast_ref::<RamInode>().is_none() {
            return Err(EXDEV);
        }
        let raw = Arc::into_raw(inode.clone()) as *const RamInode;
        let node = unsafe { Arc::from_raw(raw) };
        let mut d = self.data.lock();
        let Data::Dir(map) = &mut *d else {
            return Err(ENOTDIR);
        };
        if map.contains_key(name) {
            return Err(EEXIST);
        }
        node.links.fetch_add(1, Ordering::Relaxed);
        map.insert(String::from(name), node);
        drop(d);
        self.touch();
        Ok(())
    }

    fn set_times(&self, _atime: Option<u64>, mtime: Option<u64>) -> KResult<()> {
        if let Some(m) = mtime {
            self.mtime.store(m, Ordering::Relaxed);
        }
        Ok(())
    }

    fn rename(&self, old_name: &str, new_dir: &Arc<dyn Inode>, new_name: &str) -> KResult<()> {
        let target = new_dir.as_any().downcast_ref::<RamInode>().ok_or(EXDEV)?;
        if new_name.is_empty() || new_name.contains('/') {
            return Err(EINVAL);
        }
        // Aynı dizin içinde yeniden adlandırma
        if core::ptr::eq(self, target) {
            let mut d = self.data.lock();
            let Data::Dir(map) = &mut *d else {
                return Err(ENOTDIR);
            };
            let node = map.remove(old_name).ok_or(ENOENT)?;
            map.insert(String::from(new_name), node);
            return Ok(());
        }
        let node = {
            let mut d = self.data.lock();
            let Data::Dir(map) = &mut *d else {
                return Err(ENOTDIR);
            };
            map.remove(old_name).ok_or(ENOENT)?
        };
        let mut d = target.data.lock();
        let Data::Dir(map) = &mut *d else {
            return Err(ENOTDIR);
        };
        map.insert(String::from(new_name), node);
        Ok(())
    }

    fn set_attr(&self, mode: Option<u32>, uid: Option<u32>, gid: Option<u32>) -> KResult<()> {
        if let Some(m) = mode {
            self.mode.store(m & larp_abi::mode::ALL, Ordering::Relaxed);
        }
        if let Some(u) = uid {
            self.uid.store(u, Ordering::Relaxed);
        }
        if let Some(g) = gid {
            self.gid.store(g, Ordering::Relaxed);
        }
        Ok(())
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        match &*self.data.lock() {
            Data::Dir(m) => Ok(m
                .iter()
                .map(|(name, n)| DirEntry {
                    name: name.clone(),
                    kind: n.kind,
                    inode: n.ino,
                })
                .collect()),
            Data::File(_) => Err(ENOTDIR),
        }
    }

    fn fs_id(&self) -> usize {
        self.fs_id
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
