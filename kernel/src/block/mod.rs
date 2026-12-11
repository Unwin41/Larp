//! Blok aygıt katmanı.
//!
//! Sürücüler (AHCI, NVMe, virtio-blk...) [`BlockDevice`] arayüzünü uygular ve
//! [`register`] ile kaydolur. Her aygıt için bölüm tablosu (MBR/GPT) okunur;
//! aygıtın kendisi ve bölümleri [`Disk`] olarak `/dev` altında görünür. Bütün
//! erişimler 4 KiB'lık bloklarla çalışan ortak önbellekten ([`cache`]) geçer.

pub mod cache;
pub mod partition;

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicUsize, Ordering};

use larp_abi::{FileType, Stat, errno::*};
use log::info;

use crate::fs::{Inode, KResult};
use crate::sync::IrqMutex;
use crate::util::Bytes;

/// Donanım sürücülerinin uyguladığı arayüz. Tamponlar sektör boyutunun katıdır.
pub trait BlockDevice: Send + Sync {
    fn sector_size(&self) -> usize {
        512
    }
    fn sector_count(&self) -> u64;
    fn read_sectors(&self, lba: u64, buf: &mut [u8]) -> KResult<()>;
    fn write_sectors(&self, lba: u64, buf: &[u8]) -> KResult<()>;
    fn flush(&self) -> KResult<()> {
        Ok(())
    }
    /// Aygıt modeli (ör. "QEMU HARDDISK").
    fn model(&self) -> String {
        String::new()
    }
    fn read_only(&self) -> bool {
        false
    }
}

/// Bir fiziksel aygıt ya da onun bir bölümü.
pub struct Disk {
    pub name: String,
    /// Önbellek anahtarı için fiziksel aygıt kimliği (bölümler üst aygıtla paylaşır).
    pub dev_id: usize,
    pub dev: Arc<dyn BlockDevice>,
    /// Aygıt üzerindeki başlangıç (bayt)
    pub start: u64,
    /// Boyut (bayt)
    pub size: u64,
    pub partition: Option<partition::PartInfo>,
    pub ino: u64,
}

impl Disk {
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        if offset >= self.size {
            return Ok(0);
        }
        let n = buf.len().min((self.size - offset) as usize);
        cache::read(self, self.start + offset, &mut buf[..n])?;
        Ok(n)
    }

    pub fn write_at(&self, offset: u64, buf: &[u8]) -> KResult<usize> {
        if self.dev.read_only() {
            return Err(EROFS);
        }
        if offset >= self.size {
            return Err(ENOSPC);
        }
        let n = buf.len().min((self.size - offset) as usize);
        cache::write(self, self.start + offset, &buf[..n])?;
        Ok(n)
    }

    /// Tam okuma (kısa okumada hata).
    pub fn read_exact(&self, offset: u64, buf: &mut [u8]) -> KResult<()> {
        if self.read_at(offset, buf)? != buf.len() {
            Err(EIO)
        } else {
            Ok(())
        }
    }

    pub fn write_all(&self, offset: u64, buf: &[u8]) -> KResult<()> {
        if self.write_at(offset, buf)? != buf.len() {
            Err(ENOSPC)
        } else {
            Ok(())
        }
    }

    pub fn sync(&self) -> KResult<()> {
        cache::flush_device(self.dev_id)?;
        self.dev.flush()
    }
}

static DISKS: IrqMutex<Vec<Arc<Disk>>> = IrqMutex::new(Vec::new());
static NEXT_DEV: AtomicUsize = AtomicUsize::new(1);

pub fn disks() -> Vec<Arc<Disk>> {
    DISKS.lock().clone()
}

pub fn find(name: &str) -> Option<Arc<Disk>> {
    DISKS.lock().iter().find(|d| d.name == name).cloned()
}

/// Yeni bir aygıt kaydeder, bölümlerini bulur ve `/dev` altında yayınlar.
pub fn register(name: &str, dev: Arc<dyn BlockDevice>) -> usize {
    let dev_id = NEXT_DEV.fetch_add(1, Ordering::Relaxed);
    let size = dev.sector_count() * dev.sector_size() as u64;
    let whole = Arc::new(Disk {
        name: name.to_string(),
        dev_id,
        dev: dev.clone(),
        start: 0,
        size,
        partition: None,
        ino: crate::fs::alloc_inode_number(),
    });
    info!("Disk         : {name} {} {}", Bytes(size), dev.model());
    add(whole.clone());
    add_partitions(&whole);
    dev_id
}

/// Diskin bölüm tablosunu okuyup bölümleri ekler.
fn add_partitions(whole: &Arc<Disk>) {
    let (name, dev_id, dev) = (&whole.name, whole.dev_id, &whole.dev);
    let parts = partition::scan(whole);
    let sep = if name.ends_with(|c: char| c.is_ascii_digit()) {
        "p"
    } else {
        ""
    };
    for p in parts {
        let pname = alloc::format!("{name}{sep}{}", p.index);
        info!("  bölüm {pname}: {} {}", Bytes(p.size), p.kind_name());
        add(Arc::new(Disk {
            name: pname,
            dev_id,
            dev: dev.clone(),
            start: p.start,
            size: p.size,
            partition: Some(p),
            ino: crate::fs::alloc_inode_number(),
        }));
    }
}

/// Bölüm tablosu değiştikten sonra (`bolum`) bölümleri yeniden okur.
/// Aygıtın bir bölümü bağlıysa EBUSY.
pub fn rescan(name: &str) -> KResult<usize> {
    let whole = find(name).filter(|d| d.partition.is_none()).ok_or(ENODEV)?;
    let mounted = crate::fs::mounts();
    let parts: Vec<Arc<Disk>> = disks()
        .into_iter()
        .filter(|d| d.dev_id == whole.dev_id && d.partition.is_some())
        .collect();
    if parts.iter().any(|p| mounted.iter().any(|m| m.source == p.name)) || crate::mm::swap::disk_in_use(whole.dev_id) {
        return Err(EBUSY);
    }
    cache::flush_device(whole.dev_id)?;
    let _ = whole.dev.flush();
    // Eski bölümlerin önbellek blokları aynı aygıt kimliğini kullanır;
    // yazıldıkları için tutarlıdır, yeniden okumada sorun çıkarmaz.
    for p in &parts {
        crate::fs::devfs::unregister(&p.name);
    }
    DISKS
        .lock()
        .retain(|d| !(d.dev_id == whole.dev_id && d.partition.is_some()));
    add_partitions(&whole);
    Ok(disks()
        .iter()
        .filter(|d| d.dev_id == whole.dev_id && d.partition.is_some())
        .count())
}

fn add(d: Arc<Disk>) {
    crate::fs::devfs::register(&d.name, Arc::new(DiskNode(d.clone())));
    DISKS.lock().push(d);
}

/// Bütün önbelleği diske yazar.
pub fn sync_all() {
    let _ = cache::flush_all();
    let mut seen = Vec::new();
    for d in disks() {
        if !seen.contains(&d.dev_id) {
            seen.push(d.dev_id);
            let _ = d.dev.flush();
        }
    }
}

pub fn init() {
    crate::fs::register_sync_hook(sync_all);
    // Kirli blokları düzenli olarak yaz.
    crate::task::spawn("bdflush", || {
        loop {
            crate::task::sleep_ms(5000);
            let _ = cache::flush_all();
        }
    });
}

/// `/dev/<disk>` aygıt dosyası.
struct DiskNode(Arc<Disk>);

impl Inode for DiskNode {
    fn stat(&self) -> Stat {
        Stat {
            kind: FileType::BlockDevice as u8,
            size: self.0.size,
            inode: self.0.ino,
            mode: 0o660,
            nlink: 1,
            blocks: self.0.size / 512,
            ..Default::default()
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8], _: bool) -> KResult<usize> {
        self.0.read_at(offset, buf)
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> KResult<usize> {
        self.0.write_at(offset, buf)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// /proc/disks içeriği.
pub fn describe() -> String {
    use core::fmt::Write;
    let mut s = String::new();
    for d in disks() {
        let kind = d
            .partition
            .as_ref()
            .map(|p| p.kind_name())
            .unwrap_or("disk");
        let model = if d.partition.is_none() { d.dev.model() } else { String::new() };
        let _ = writeln!(
            s,
            "{:<12} {:>12} {:<6} {}",
            d.name,
            alloc::format!("{}", Bytes(d.size)),
            kind,
            model.trim()
        );
    }
    s
}
