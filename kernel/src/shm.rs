//! Paylaşılan bellek: sayfa çerçeveleriyle tutulan bellek dosyaları.
//!
//! `MEMFD_CREATE` adsız, `SHM_OPEN` adlı (sistem genelinde) bir bellek
//! dosyası açar. İçerik fiziksel çerçevelerde durduğu için `MMAP_FILE` ile
//! `MAP_SHARED` eşlenebilir: aynı nesneyi eşleyen tüm süreçler aynı
//! çerçeveleri görür. Çerçeveler nesne son referansıyla (açık dosyalar ve
//! eşlemeler) birlikte bırakılır; dosya küçültülse bile eşlenmiş sayfalar
//! geçersizleşmesin diye çerçeve listesi yalnızca büyür.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicU64, Ordering};

use larp_abi::errno::*;
use larp_abi::{FileType, Stat};

use crate::fs::{Inode, KResult};
use crate::mm::{self, frame};
use crate::sync::{IrqMutex, Mutex};

const PAGE: u64 = 4096;
/// Tek bir bellek dosyasının en büyük boyutu (1 GiB)
const MAX_SIZE: u64 = 1 << 30;

static NEXT_INO: AtomicU64 = AtomicU64::new(1);

pub struct ShmObject {
    pub name: String,
    ino: u64,
    inner: IrqMutex<Inner>,
}

struct Inner {
    size: u64,
    frames: Vec<u64>,
}

impl ShmObject {
    pub fn new(name: &str) -> Arc<ShmObject> {
        Arc::new(ShmObject {
            name: String::from(name),
            ino: NEXT_INO.fetch_add(1, Ordering::Relaxed),
            inner: IrqMutex::new(Inner { size: 0, frames: Vec::new() }),
        })
    }

    pub fn size(&self) -> u64 {
        self.inner.lock().size
    }

    /// `pages` sayfaya kadar çerçeve ayırır (sıfırlanmış).
    fn ensure_pages(inner: &mut Inner, pages: usize) -> KResult<()> {
        while inner.frames.len() < pages {
            let f = frame::alloc_zeroed().ok_or(ENOMEM)?;
            inner.frames.push(f);
        }
        Ok(())
    }

    /// `idx`. sayfanın çerçevesi (gerekirse ayrılır). Eşleme için.
    pub fn frame_at(&self, idx: u64) -> KResult<u64> {
        let mut i = self.inner.lock();
        if (idx + 1) * PAGE > MAX_SIZE {
            return Err(EFBIG);
        }
        Self::ensure_pages(&mut i, idx as usize + 1)?;
        Ok(i.frames[idx as usize])
    }

    pub fn resident_pages(&self) -> usize {
        self.inner.lock().frames.len()
    }
}

impl Drop for ShmObject {
    fn drop(&mut self) {
        for f in core::mem::take(&mut self.inner.lock().frames) {
            unsafe { frame::free(f) };
        }
    }
}

/// Bellek dosyası inode'u (açık dosyalar bunu tutar)
pub struct ShmInode(pub Arc<ShmObject>);

impl Inode for ShmInode {
    fn stat(&self) -> Stat {
        let i = self.0.inner.lock();
        Stat {
            kind: FileType::File as u8,
            size: i.size,
            inode: self.0.ino,
            mode: 0o600,
            nlink: 1,
            blocks: i.frames.len() as u64 * 8,
            ..Default::default()
        }
    }

    fn read_at(&self, off: u64, buf: &mut [u8], _nonblock: bool) -> KResult<usize> {
        let i = self.0.inner.lock();
        if off >= i.size {
            return Ok(0);
        }
        let n = buf.len().min((i.size - off) as usize);
        let mut done = 0;
        while done < n {
            let pos = off + done as u64;
            let page = (pos / PAGE) as usize;
            let in_page = (pos % PAGE) as usize;
            let chunk = (n - done).min(PAGE as usize - in_page);
            match i.frames.get(page) {
                Some(&f) => unsafe {
                    core::ptr::copy_nonoverlapping(
                        (mm::phys_to_virt(f) as *const u8).add(in_page),
                        buf[done..].as_mut_ptr(),
                        chunk,
                    );
                },
                None => buf[done..done + chunk].fill(0),
            }
            done += chunk;
        }
        Ok(n)
    }

    fn write_at(&self, off: u64, data: &[u8]) -> KResult<usize> {
        let end = off.checked_add(data.len() as u64).ok_or(EFBIG)?;
        if end > MAX_SIZE {
            return Err(EFBIG);
        }
        let mut i = self.0.inner.lock();
        ShmObject::ensure_pages(&mut i, end.div_ceil(PAGE) as usize)?;
        let mut done = 0;
        while done < data.len() {
            let pos = off + done as u64;
            let page = (pos / PAGE) as usize;
            let in_page = (pos % PAGE) as usize;
            let chunk = (data.len() - done).min(PAGE as usize - in_page);
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data[done..].as_ptr(),
                    (mm::phys_to_virt(i.frames[page]) as *mut u8).add(in_page),
                    chunk,
                );
            }
            done += chunk;
        }
        i.size = i.size.max(end);
        Ok(data.len())
    }

    fn truncate(&self, size: u64) -> KResult<()> {
        if size > MAX_SIZE {
            return Err(EFBIG);
        }
        let mut i = self.0.inner.lock();
        ShmObject::ensure_pages(&mut i, size.div_ceil(PAGE) as usize)?;
        // Küçültmede kesilen kısım sıfırlanır (çerçeveler eşlenmiş olabilir,
        // bırakılmaz); yeniden büyütülünce sıfır okunur.
        if size < i.size {
            let from = size;
            let to = (i.size).min(i.frames.len() as u64 * PAGE);
            let mut pos = from;
            while pos < to {
                let page = (pos / PAGE) as usize;
                let in_page = (pos % PAGE) as usize;
                let chunk = ((to - pos) as usize).min(PAGE as usize - in_page);
                unsafe {
                    core::ptr::write_bytes((mm::phys_to_virt(i.frames[page]) as *mut u8).add(in_page), 0, chunk);
                }
                pos += chunk as u64;
            }
        }
        i.size = size;
        Ok(())
    }

    fn is_seekable(&self) -> bool {
        true
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Adlı nesneler (`SHM_OPEN`)
static NAMES: Mutex<BTreeMap<String, Arc<ShmObject>>> = Mutex::new(BTreeMap::new());

fn check_name(name: &str) -> KResult<()> {
    if name.is_empty() || name.len() > 64 || name.contains('/') || name.contains('\0') {
        return Err(EINVAL);
    }
    Ok(())
}

/// Adlı nesneyi açar; `create` ile yoksa oluşturur, `excl` ile varsa hata.
pub fn open(name: &str, create: bool, excl: bool) -> KResult<Arc<ShmObject>> {
    check_name(name)?;
    let mut names = NAMES.lock();
    if let Some(o) = names.get(name) {
        if create && excl {
            return Err(EEXIST);
        }
        return Ok(o.clone());
    }
    if !create {
        return Err(ENOENT);
    }
    let o = ShmObject::new(name);
    names.insert(String::from(name), o.clone());
    Ok(o)
}

/// Adı kaldırır; açık dosyalar ve eşlemeler nesneyi kullanmaya devam eder.
pub fn unlink(name: &str) -> KResult<()> {
    check_name(name)?;
    NAMES.lock().remove(name).map(|_| ()).ok_or(ENOENT)
}

/// /proc/shm için: ad, boyut, bellekteki sayfa, referans sayısı
pub fn report() -> String {
    use core::fmt::Write;
    let mut s = String::from("AD                 BOYUT    SAYFA  REF\n");
    for (n, o) in NAMES.lock().iter() {
        let _ = writeln!(s, "{n:<16} {:>8} {:>7} {:>4}", o.size(), o.resident_pages(), Arc::strong_count(o) - 1);
    }
    s
}
