//! Blok önbelleği: 4 KiB'lık bloklar, geri yazmalı (write-back), LRU tahliye.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use larp_abi::errno::*;

use super::Disk;
use crate::fs::KResult;
use crate::sync::Mutex;

pub const BLOCK: usize = 4096;
/// Önbellekte tutulacak en fazla blok: belleğin 1/32'si, 256 ile 4096
/// (1–16 MiB) arası. Küçük bellekli makinede üst veri önbelleği dosya
/// sayfalarına ve süreçlere yer bırakır.
fn capacity() -> usize {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static CAP: AtomicUsize = AtomicUsize::new(0);
    let c = CAP.load(Ordering::Relaxed);
    if c != 0 {
        return c;
    }
    let total = crate::mm::frame::stats().total_bytes as usize;
    let c = (total / 32 / BLOCK).clamp(256, 4096);
    CAP.store(c, Ordering::Relaxed);
    c
}

struct Entry {
    data: Box<[u8; BLOCK]>,
    /// Bu bloğun geçerli bayt sayısı (aygıt sonu bloğun ortasına denk gelebilir)
    valid: usize,
    dirty: bool,
    last_use: u64,
}

struct Cache {
    blocks: BTreeMap<(usize, u64), Entry>,
    devices: BTreeMap<usize, alloc::sync::Arc<dyn super::BlockDevice>>,
    clock: u64,
    hits: u64,
    misses: u64,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache {
    blocks: BTreeMap::new(),
    devices: BTreeMap::new(),
    clock: 0,
    hits: 0,
    misses: 0,
});

fn write_back(dev: &dyn super::BlockDevice, block: u64, e: &Entry) -> KResult<()> {
    let ss = dev.sector_size();
    let len = e.valid.next_multiple_of(ss);
    dev.write_sectors(block * (BLOCK / ss) as u64, &e.data[..len])
}

impl Cache {
    /// Bloğu önbelleğe getirir (gerekirse okur) ve girdiyi döner.
    fn get(&mut self, disk: &Disk, block: u64) -> KResult<&mut Entry> {
        self.clock += 1;
        let key = (disk.dev_id, block);
        if self.blocks.contains_key(&key) {
            self.hits += 1;
        } else {
            self.misses += 1;
            if self.blocks.len() >= capacity() {
                self.evict()?;
            }
            let dev = &disk.dev;
            let ss = dev.sector_size();
            let dev_bytes = dev.sector_count() * ss as u64;
            let start = block * BLOCK as u64;
            if start >= dev_bytes {
                return Err(EIO);
            }
            let valid = ((dev_bytes - start) as usize).min(BLOCK);
            let mut data = Box::new([0u8; BLOCK]);
            dev.read_sectors(start / ss as u64, &mut data[..valid.next_multiple_of(ss)])?;
            self.devices
                .entry(disk.dev_id)
                .or_insert_with(|| dev.clone());
            self.blocks.insert(
                key,
                Entry {
                    data,
                    valid,
                    dirty: false,
                    last_use: 0,
                },
            );
        }
        let clock = self.clock;
        let e = self.blocks.get_mut(&key).unwrap();
        e.last_use = clock;
        Ok(e)
    }

    /// En az kullanılan blokların sekizde birini çıkarır (kirliler önce yazılır).
    fn evict(&mut self) -> KResult<()> {
        let mut by_age: Vec<(u64, (usize, u64))> =
            self.blocks.iter().map(|(k, e)| (e.last_use, *k)).collect();
        by_age.sort_unstable();
        for (_, key) in by_age.into_iter().take(capacity() / 8) {
            let e = self.blocks.remove(&key).unwrap();
            if e.dirty {
                if let Some(dev) = self.devices.get(&key.0) {
                    write_back(dev.as_ref(), key.1, &e)?;
                }
            }
        }
        Ok(())
    }

    fn flush_where(&mut self, pred: impl Fn(usize) -> bool) -> KResult<()> {
        let mut result = Ok(());
        let devices = &self.devices;
        for (key, e) in self.blocks.iter_mut() {
            if e.dirty && pred(key.0) {
                if let Some(dev) = devices.get(&key.0) {
                    match write_back(dev.as_ref(), key.1, e) {
                        Ok(()) => e.dirty = false,
                        Err(err) => result = Err(err),
                    }
                }
            }
        }
        result
    }
}

/// Aygıtın mutlak `offset` baytından okur.
pub fn read(disk: &Disk, mut offset: u64, mut buf: &mut [u8]) -> KResult<()> {
    let mut c = CACHE.lock();
    while !buf.is_empty() {
        let block = offset / BLOCK as u64;
        let in_off = (offset % BLOCK as u64) as usize;
        let e = c.get(disk, block)?;
        let n = buf.len().min(e.valid.saturating_sub(in_off));
        if n == 0 {
            return Err(EIO);
        }
        buf[..n].copy_from_slice(&e.data[in_off..in_off + n]);
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

/// Aygıtın mutlak `offset` baytına yazar (önbellekte kirli olarak işaretlenir).
pub fn write(disk: &Disk, mut offset: u64, mut buf: &[u8]) -> KResult<()> {
    let mut c = CACHE.lock();
    while !buf.is_empty() {
        let block = offset / BLOCK as u64;
        let in_off = (offset % BLOCK as u64) as usize;
        let e = c.get(disk, block)?;
        let n = buf.len().min(e.valid.saturating_sub(in_off));
        if n == 0 {
            return Err(ENOSPC);
        }
        e.data[in_off..in_off + n].copy_from_slice(&buf[..n]);
        e.dirty = true;
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

pub fn flush_device(dev_id: usize) -> KResult<()> {
    CACHE.lock().flush_where(|d| d == dev_id)
}

pub fn flush_all() -> KResult<()> {
    CACHE.lock().flush_where(|_| true)
}

/// (blok sayısı, kirli blok sayısı, isabet, ıska)
pub fn stats() -> (usize, usize, u64, u64) {
    let c = CACHE.lock();
    let dirty = c.blocks.values().filter(|e| e.dirty).count();
    (c.blocks.len(), dirty, c.hits, c.misses)
}

/// Önbelleği atlayarak (dosya sayfa önbelleği için) aygıttan okur. `offset`
/// ve uzunluk sektör hizalı olmalı. Önbellekte bulunan (ör. ham aygıt
/// üzerinden yazılmış) bloklar okunan verinin üzerine bindirilir.
pub fn read_direct(disk: &Disk, offset: u64, buf: &mut [u8]) -> KResult<()> {
    let ss = disk.dev.sector_size() as u64;
    if offset % ss != 0 || buf.len() as u64 % ss != 0 || offset + buf.len() as u64 > disk.size {
        return Err(EINVAL);
    }
    let abs = disk.start + offset;
    const CHUNK: usize = 64 * 1024;
    for (i, part) in buf.chunks_mut(CHUNK).enumerate() {
        disk.dev.read_sectors((abs + (i * CHUNK) as u64) / ss, part)?;
    }
    let c = CACHE.lock();
    let first = abs / BLOCK as u64;
    let last = (abs + buf.len() as u64 - 1) / BLOCK as u64;
    for ((_, block), e) in c.blocks.range((disk.dev_id, first)..=(disk.dev_id, last)) {
        let bstart = block * BLOCK as u64;
        let s = bstart.max(abs);
        let end = (bstart + e.valid as u64).min(abs + buf.len() as u64);
        if s < end {
            buf[(s - abs) as usize..(end - abs) as usize]
                .copy_from_slice(&e.data[(s - bstart) as usize..(end - bstart) as usize]);
        }
    }
    Ok(())
}

/// Önbelleği atlayarak aygıta yazar; önbellekteki kopyalar güncellenir.
pub fn write_direct(disk: &Disk, offset: u64, buf: &[u8]) -> KResult<()> {
    if disk.dev.read_only() {
        return Err(EROFS);
    }
    let ss = disk.dev.sector_size() as u64;
    if offset % ss != 0 || buf.len() as u64 % ss != 0 || offset + buf.len() as u64 > disk.size {
        return Err(EINVAL);
    }
    let abs = disk.start + offset;
    // Önbellekteki kopyalar önce güncellenir: aynı blok (ör. serbest bırakılmış
    // eski bir dolaylı blok) kirli bekliyorsa sonraki boşaltma bu veriyi yazar,
    // eski içerik diske dönmez.
    {
        let mut c = CACHE.lock();
    let first = abs / BLOCK as u64;
    let last = (abs + buf.len() as u64 - 1) / BLOCK as u64;
    for ((_, block), e) in c.blocks.range_mut((disk.dev_id, first)..=(disk.dev_id, last)) {
        let bstart = *block * BLOCK as u64;
        let s = bstart.max(abs);
        let end = (bstart + e.valid as u64).min(abs + buf.len() as u64);
        if s < end {
            e.data[(s - bstart) as usize..(end - bstart) as usize]
                .copy_from_slice(&buf[(s - abs) as usize..(end - abs) as usize]);
        }
    }
    }
    const CHUNK: usize = 64 * 1024;
    for (i, part) in buf.chunks(CHUNK).enumerate() {
        disk.dev.write_sectors((abs + (i * CHUNK) as u64) / ss, part)?;
    }
    Ok(())
}
