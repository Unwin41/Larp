//! /dev: aygıt dosyaları.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;

use larp_abi::{Stat, errno::*};

use super::{DirEntry, FileType, Inode, KResult, alloc_inode_number};
use crate::sync::WaitQueue;

pub struct DevDir {
    ino: u64,
    entries: spin::RwLock<BTreeMap<String, Arc<dyn Inode>>>,
}

static DEV: spin::Once<Arc<DevDir>> = spin::Once::new();

/// Bir aygıtı /dev altına kaydeder.
pub fn register(name: &str, node: Arc<dyn Inode>) {
    if let Some(d) = DEV.get() {
        d.entries.write().insert(String::from(name), node);
    }
}

/// Bir aygıtı /dev'den kaldırır.
pub fn unregister(name: &str) {
    if let Some(d) = DEV.get() {
        d.entries.write().remove(name);
    }
}

pub fn get(name: &str) -> Option<Arc<dyn Inode>> {
    DEV.get()?.entries.read().get(name).cloned()
}

pub fn init() -> Arc<DevDir> {
    let d = DEV.call_once(|| {
        Arc::new(DevDir {
            ino: alloc_inode_number(),
            entries: spin::RwLock::new(BTreeMap::new()),
        })
    });
    register("null", Arc::new(Null(alloc_inode_number())));
    register("zero", Arc::new(Zero(alloc_inode_number())));
    register("random", Arc::new(Random(alloc_inode_number())));
    d.clone()
}

impl Inode for DevDir {
    fn stat(&self) -> Stat {
        Stat {
            kind: FileType::Directory as u8,
            inode: self.ino,
            mode: 0o755,
            nlink: 2,
            ..Default::default()
        }
    }
    fn kind(&self) -> FileType {
        FileType::Directory
    }
    fn lookup(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        self.entries.read().get(name).cloned().ok_or(ENOENT)
    }
    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        Ok(self
            .entries
            .read()
            .iter()
            .map(|(n, i)| DirEntry {
                name: n.clone(),
                kind: i.kind(),
                inode: i.stat().inode,
            })
            .collect())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Karakter aygıtları için ortak `stat`.
pub fn char_stat(ino: u64) -> Stat {
    Stat {
        kind: FileType::CharDevice as u8,
        inode: ino,
        mode: 0o666,
        nlink: 1,
        ..Default::default()
    }
}

struct Null(u64);
impl Inode for Null {
    fn stat(&self) -> Stat {
        char_stat(self.0)
    }
    fn read_at(&self, _: u64, _: &mut [u8], _: bool) -> KResult<usize> {
        Ok(0)
    }
    fn write_at(&self, _: u64, b: &[u8]) -> KResult<usize> {
        Ok(b.len())
    }
    fn is_seekable(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Zero(u64);
impl Inode for Zero {
    fn stat(&self) -> Stat {
        char_stat(self.0)
    }
    fn read_at(&self, _: u64, b: &mut [u8], _: bool) -> KResult<usize> {
        b.fill(0);
        Ok(b.len())
    }
    fn write_at(&self, _: u64, b: &[u8]) -> KResult<usize> {
        Ok(b.len())
    }
    fn is_seekable(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Eski adı kullanan kod için; üreteç `crate::rng` içinde.
pub use crate::rng::random_u64;

struct Random(u64);
impl Inode for Random {
    fn stat(&self) -> Stat {
        char_stat(self.0)
    }
    fn read_at(&self, _: u64, b: &mut [u8], nonblock: bool) -> KResult<usize> {
        crate::rng::wait_ready(nonblock)?;
        crate::rng::fill_bytes(b);
        Ok(b.len())
    }
    fn write_at(&self, _: u64, b: &[u8]) -> KResult<usize> {
        crate::rng::add_user_data(b);
        Ok(b.len())
    }
    fn poll(&self) -> u16 {
        larp_abi::POLL_OUT | if crate::rng::ready() { larp_abi::POLL_IN } else { 0 }
    }
    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(crate::rng::ready_queue())
    }
    fn is_seekable(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}
