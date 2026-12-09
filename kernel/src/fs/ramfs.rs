//! Bellek içi dosya sistemi (kök dosya sistemi ve /tmp).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use larp_abi::{Stat, errno::*};

use super::{DirEntry, FileType, Inode, KResult, alloc_inode_number};
use crate::sync::Mutex;

static NEXT_FS_ID: AtomicUsize = AtomicUsize::new(1000);

enum Data {
    File(Vec<u8>),
    Dir(BTreeMap<String, Arc<RamInode>>),
}

pub struct RamInode {
    ino: u64,
    fs_id: usize,
    kind: FileType,
    data: Mutex<Data>,
    mtime: AtomicU64,
    ctime: u64,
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
        Arc::new(Self {
            ino: alloc_inode_number(),
            fs_id,
            kind,
            data: Mutex::new(match kind {
                FileType::Directory => Data::Dir(BTreeMap::new()),
                _ => Data::File(Vec::new()),
            }),
            mtime: AtomicU64::new(now),
            ctime: now,
        })
    }

    fn touch(&self) {
        self.mtime.store(crate::time::now_unix(), Ordering::Relaxed);
    }

    /// Kernel içinden doğrudan içerik yazma (initramfs açma).
    pub fn set_contents(&self, bytes: &[u8]) {
        if let Data::File(v) = &mut *self.data.lock() {
            v.clear();
            v.extend_from_slice(bytes);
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
}

impl Inode for RamInode {
    fn stat(&self) -> Stat {
        let (size, nlink) = match &*self.data.lock() {
            Data::File(v) => (v.len() as u64, 1),
            Data::Dir(m) => (m.len() as u64, 2),
        };
        Stat {
            kind: self.kind as u8,
            size,
            inode: self.ino,
            mode: if self.kind == FileType::Directory {
                0o755
            } else {
                0o644
            },
            nlink,
            mtime: self.mtime.load(Ordering::Relaxed),
            ctime: self.ctime,
            blocks: size.div_ceil(512),
            ..Default::default()
        }
    }

    fn kind(&self) -> FileType {
        self.kind
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], _nb: bool) -> KResult<usize> {
        match &*self.data.lock() {
            Data::File(v) => {
                let off = offset as usize;
                if off >= v.len() {
                    return Ok(0);
                }
                let n = buf.len().min(v.len() - off);
                buf[..n].copy_from_slice(&v[off..off + n]);
                Ok(n)
            }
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
        if v.len() < end {
            v.try_reserve(end - v.len()).map_err(|_| ENOSPC)?;
            v.resize(end, 0);
        }
        v[off..end].copy_from_slice(buf);
        drop(d);
        self.touch();
        Ok(buf.len())
    }

    fn truncate(&self, size: u64) -> KResult<()> {
        let mut d = self.data.lock();
        let Data::File(v) = &mut *d else {
            return Err(EISDIR);
        };
        v.resize(size as usize, 0);
        v.shrink_to_fit();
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
        let node = RamInode::new(kind, self.fs_id);
        map.insert(String::from(name), node.clone());
        drop(d);
        self.touch();
        Ok(node)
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
        map.remove(name);
        drop(d);
        self.touch();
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
