//! Bellek eşleme ve paylaşılan bellek.
//!
//! ```ignore
//! let f = mem::shm_open("pencere-1", true)?;   // adlı paylaşılan bellek
//! f.set_len(4096)?;
//! let mut m = mem::map_file(&f, 0, 4096, PROT_RW, true)?;
//! m.as_mut_slice()[0] = 42;                      // diğer süreçler de görür
//! ```

use larp_abi::{map, prot, shm};

use crate::fs::File;
use crate::{Result, sys};

pub const PROT_READ: usize = prot::READ;
pub const PROT_WRITE: usize = prot::WRITE;
pub const PROT_EXEC: usize = prot::EXEC;
pub const PROT_RW: usize = prot::READ | prot::WRITE;

/// Eşlenmiş bellek bölgesi; düşürülünce eşleme kaldırılır.
pub struct Mapping {
    ptr: *mut u8,
    len: usize,
}

unsafe impl Send for Mapping {}
unsafe impl Sync for Mapping {}

impl Mapping {
    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Eşleme yazılabilir olmalı (yoksa erişim SIGSEGV verir).
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    /// İzinleri değiştirir.
    pub fn protect(&self, prot: usize) -> Result<()> {
        protect(self.ptr as usize, self.len, prot)
    }

    /// Eşlemeyi kaldırmadan bırakır (adres, uzunluk).
    pub fn leak(self) -> (*mut u8, usize) {
        let r = (self.ptr, self.len);
        core::mem::forget(self);
        r
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        let _ = sys::munmap(self.ptr as usize, self.len);
    }
}

/// Sıfırlanmış anonim bellek
pub fn map_anon(len: usize, prot: usize) -> Result<Mapping> {
    let p = sys::mmap(len, prot)?;
    Ok(Mapping { ptr: p as *mut u8, len })
}

/// Dosyayı eşler. `shared`: paylaşılan bellek dosyaları (memfd/shm) için
/// ortak eşleme; değilse içerik sürece özel bir kopyaya okunur.
pub fn map_file(f: &File, offset: u64, len: usize, prot: usize, shared: bool) -> Result<Mapping> {
    let flags = if shared { map::SHARED } else { map::PRIVATE };
    let p = sys::call(sys::nr::MMAP_FILE, &[f.fd(), offset as usize, len, prot, flags])?;
    Ok(Mapping { ptr: p as *mut u8, len })
}

/// Sayfa izinlerini değiştirir (adres sayfa hizalı olmalı).
pub fn protect(addr: usize, len: usize, prot: usize) -> Result<()> {
    sys::call(sys::nr::MPROTECT, &[addr, len, prot]).map(|_| ())
}

/// Adsız paylaşılan bellek dosyası (alt süreçlere fd ile aktarılır).
pub fn memfd(name: &str) -> Result<File> {
    let fd = sys::call(sys::nr::MEMFD_CREATE, &[name.as_ptr() as usize, name.len()])?;
    Ok(File::from_fd(fd))
}

/// Adlı paylaşılan bellek; `create` ile yoksa oluşturulur.
pub fn shm_open(name: &str, create: bool) -> Result<File> {
    let flags = if create { shm::CREATE } else { 0 };
    let fd = sys::call(sys::nr::SHM_OPEN, &[name.as_ptr() as usize, name.len(), flags])?;
    Ok(File::from_fd(fd))
}

/// Yalnızca yoksa oluşturur (varsa `EEXIST`).
pub fn shm_create_new(name: &str) -> Result<File> {
    let fd = sys::call(sys::nr::SHM_OPEN, &[name.as_ptr() as usize, name.len(), shm::CREATE | shm::EXCL])?;
    Ok(File::from_fd(fd))
}

/// Adı kaldırır; açık olanlar kullanmaya devam eder.
pub fn shm_unlink(name: &str) -> Result<()> {
    sys::call(sys::nr::SHM_UNLINK, &[name.as_ptr() as usize, name.len()]).map(|_| ())
}
