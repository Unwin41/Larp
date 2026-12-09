//! virtio: sanal makinelerdeki paravirtual aygıtlar (virtio 1.x, PCI taşıması).
//!
//! [`Transport`] PCI yetenekleriyle bulunan ortak/bildirim/aygıt yapılandırma
//! alanlarını yönetir; [`Virtqueue`] bölünmüş (split) halka kuyruğunu uygular.

pub mod blk;
pub mod net;

use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use log::warn;

use crate::drivers::pci::{self, Device};
use crate::mm::{self, frame};

pub const STATUS_ACK: u8 = 1;
pub const STATUS_DRIVER: u8 = 2;
pub const STATUS_DRIVER_OK: u8 = 4;
pub const STATUS_FEATURES_OK: u8 = 8;
pub const STATUS_FAILED: u8 = 128;

pub const F_VERSION_1: u64 = 1 << 32;

pub const DEV_NET: u16 = 1;
pub const DEV_BLK: u16 = 2;

// Ortak yapılandırma alanı ofsetleri
const C_DFSELECT: usize = 0x00;
const C_DF: usize = 0x04;
const C_GFSELECT: usize = 0x08;
const C_GF: usize = 0x0C;
const C_MSIX_CONFIG: usize = 0x10;
const C_STATUS: usize = 0x14;
const C_Q_SELECT: usize = 0x16;
const C_Q_SIZE: usize = 0x18;
const C_Q_MSIX: usize = 0x1A;
const C_Q_ENABLE: usize = 0x1C;
const C_Q_NOTIFY_OFF: usize = 0x1E;
const C_Q_DESC: usize = 0x20;
const C_Q_DRIVER: usize = 0x28;
const C_Q_DEVICE: usize = 0x30;

/// virtio aygıt türü (PCI kimliğinden).
pub fn device_type(d: &Device) -> Option<u16> {
    if d.vendor != 0x1AF4 {
        return None;
    }
    match d.device {
        0x1040..=0x107F => Some(d.device - 0x1040),
        0x1000..=0x103F => Some(d.subsystem),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Region(u64);

impl Region {
    fn r8(self, o: usize) -> u8 {
        unsafe { read_volatile((self.0 + o as u64) as *const u8) }
    }
    fn r16(self, o: usize) -> u16 {
        unsafe { read_volatile((self.0 + o as u64) as *const u16) }
    }
    fn r32(self, o: usize) -> u32 {
        unsafe { read_volatile((self.0 + o as u64) as *const u32) }
    }
    fn w8(self, o: usize, v: u8) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u8, v) }
    }
    fn w16(self, o: usize, v: u16) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u16, v) }
    }
    fn w32(self, o: usize, v: u32) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u32, v) }
    }
    fn w64(self, o: usize, v: u64) {
        self.w32(o, v as u32);
        self.w32(o + 4, (v >> 32) as u32);
    }
}

pub struct Transport {
    pub pci: Device,
    common: Region,
    notify: Region,
    notify_mul: u32,
    device: Region,
    pub msix: bool,
}

impl Transport {
    /// PCI yeteneklerinden yapılandırma alanlarını bulur ve eşler.
    pub fn new(pci: Device) -> Option<Transport> {
        pci.enable();
        let mut bars: [Option<u64>; 6] = [None; 6];
        let mut map = |bar: u8, off: u32| -> Option<Region> {
            let base = match bars[bar as usize] {
                Some(b) => b,
                None => {
                    let (b, _) = pci.map_bar(bar)?;
                    bars[bar as usize] = Some(b as u64);
                    b as u64
                }
            };
            Some(Region(base + off as u64))
        };
        let (mut common, mut notify, mut device) = (None, None, None);
        let mut notify_mul = 0;
        for (id, cap) in pci.capabilities() {
            if id != pci::CAP_VENDOR {
                continue;
            }
            let cfg_type = pci::read8(pci.addr, cap + 3);
            let bar = pci::read8(pci.addr, cap + 4);
            let offset = pci::read32(pci.addr, cap + 8);
            match cfg_type {
                1 if common.is_none() => common = map(bar, offset),
                2 if notify.is_none() => {
                    notify = map(bar, offset);
                    notify_mul = pci::read32(pci.addr, cap + 16);
                }
                4 if device.is_none() => device = map(bar, offset),
                _ => {}
            }
        }
        let (Some(common), Some(notify), Some(device)) = (common, notify, device) else {
            warn!(
                "virtio {}: modern (1.0) yapılandırma alanları bulunamadı",
                pci.addr
            );
            return None;
        };
        Some(Transport {
            pci,
            common,
            notify,
            notify_mul,
            device,
            msix: false,
        })
    }

    /// Sıfırla, tanı ve özellikleri anlaş. Kabul edilen özellikleri döner.
    pub fn begin_init(&mut self, wanted: u64) -> Option<u64> {
        let c = self.common;
        c.w8(C_STATUS, 0);
        let t = crate::time::uptime_ms();
        while c.r8(C_STATUS) != 0 && crate::time::uptime_ms() - t < 100 {
            core::hint::spin_loop();
        }
        c.w8(C_STATUS, STATUS_ACK);
        c.w8(C_STATUS, STATUS_ACK | STATUS_DRIVER);
        c.w32(C_DFSELECT, 0);
        let lo = c.r32(C_DF) as u64;
        c.w32(C_DFSELECT, 1);
        let hi = c.r32(C_DF) as u64;
        let offered = lo | (hi << 32);
        let accepted = offered & (wanted | F_VERSION_1);
        if accepted & F_VERSION_1 == 0 {
            c.w8(C_STATUS, STATUS_FAILED);
            return None;
        }
        c.w32(C_GFSELECT, 0);
        c.w32(C_GF, accepted as u32);
        c.w32(C_GFSELECT, 1);
        c.w32(C_GF, (accepted >> 32) as u32);
        c.w8(C_STATUS, STATUS_ACK | STATUS_DRIVER | STATUS_FEATURES_OK);
        if c.r8(C_STATUS) & STATUS_FEATURES_OK == 0 {
            c.w8(C_STATUS, STATUS_FAILED);
            return None;
        }
        c.w16(C_MSIX_CONFIG, 0xFFFF);
        Some(accepted)
    }

    /// MSI-X'i tek vektörle (bütün kuyruklar için) açmayı dener.
    pub fn setup_interrupt(&mut self, handler: crate::arch::interrupts::Handler) {
        if let Some(v) = crate::arch::interrupts::alloc_vector(handler) {
            self.msix = self.pci.enable_msix(&[v]);
        }
    }

    /// `index` numaralı kuyruğu kurar.
    pub fn setup_queue(&mut self, index: u16, max_size: u16) -> Option<Virtqueue> {
        let c = self.common;
        c.w16(C_Q_SELECT, index);
        let dev_size = c.r16(C_Q_SIZE);
        if dev_size == 0 {
            return None;
        }
        let size = dev_size.min(max_size).min(256);
        c.w16(C_Q_SIZE, size);
        let q = Virtqueue::new(size)?;
        c.w64(C_Q_DESC, q.desc_phys);
        c.w64(C_Q_DRIVER, q.avail_phys);
        c.w64(C_Q_DEVICE, q.used_phys);
        if self.msix {
            c.w16(C_Q_MSIX, 0);
        }
        let off = c.r16(C_Q_NOTIFY_OFF) as u64 * self.notify_mul as u64;
        c.w16(C_Q_ENABLE, 1);
        Some(Virtqueue {
            notify_addr: self.notify.0 + off,
            index,
            ..q
        })
    }

    pub fn finish_init(&self) {
        let c = self.common;
        c.w8(C_STATUS, c.r8(C_STATUS) | STATUS_DRIVER_OK);
    }

    pub fn config8(&self, o: usize) -> u8 {
        self.device.r8(o)
    }
    pub fn config16(&self, o: usize) -> u16 {
        self.device.r16(o)
    }
    pub fn config32(&self, o: usize) -> u32 {
        self.device.r32(o)
    }
    pub fn config64(&self, o: usize) -> u64 {
        // Yapılandırma değişirken tutarlı okuma için iki kez oku.
        loop {
            let lo = self.device.r32(o) as u64;
            let hi = self.device.r32(o + 4) as u64;
            if self.device.r32(o) as u64 == lo {
                return lo | (hi << 32);
            }
        }
    }
}

// ───────────────────────────── Virtqueue ─────────────────────────────

const DESC_NEXT: u16 = 1;
const DESC_WRITE: u16 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
struct Desc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

/// Bir arabellek parçası: (fiziksel adres, uzunluk, aygıt yazar mı).
#[derive(Clone, Copy)]
pub struct Buf {
    pub phys: u64,
    pub len: u32,
    pub device_writes: bool,
}

pub struct Virtqueue {
    pub index: u16,
    size: u16,
    desc_phys: u64,
    avail_phys: u64,
    used_phys: u64,
    notify_addr: u64,
    free: Vec<u16>,
    last_used: u16,
}

// Virtqueue belleğine yalnızca sahibi (bir kilit arkasında) erişir.
unsafe impl Send for Virtqueue {}

impl Virtqueue {
    fn new(size: u16) -> Option<Virtqueue> {
        let desc = frame::alloc_zeroed()?;
        let avail = frame::alloc_zeroed()?;
        let used = frame::alloc_zeroed()?;
        Some(Virtqueue {
            index: 0,
            size,
            desc_phys: desc,
            avail_phys: avail,
            used_phys: used,
            notify_addr: 0,
            free: (0..size).rev().collect(),
            last_used: 0,
        })
    }

    pub fn size(&self) -> u16 {
        self.size
    }

    pub fn free_count(&self) -> usize {
        self.free.len()
    }

    fn desc(&self, i: u16) -> *mut Desc {
        (mm::phys_to_virt(self.desc_phys) as *mut Desc).wrapping_add(i as usize)
    }

    /// Zincir olarak kuyruğa ekler; baş tanımlayıcının indeksini döner.
    pub fn push(&mut self, bufs: &[Buf]) -> Option<u16> {
        if bufs.is_empty() || self.free.len() < bufs.len() {
            return None;
        }
        let ids: Vec<u16> = (0..bufs.len()).map(|_| self.free.pop().unwrap()).collect();
        for (i, b) in bufs.iter().enumerate() {
            let mut flags = if b.device_writes { DESC_WRITE } else { 0 };
            let next = if i + 1 < ids.len() {
                flags |= DESC_NEXT;
                ids[i + 1]
            } else {
                0
            };
            unsafe {
                write_volatile(
                    self.desc(ids[i]),
                    Desc {
                        addr: b.phys,
                        len: b.len,
                        flags,
                        next,
                    },
                )
            };
        }
        let avail = mm::phys_to_virt(self.avail_phys) as *mut u16;
        unsafe {
            let idx = read_volatile(avail.add(1));
            write_volatile(avail.add(2 + (idx % self.size) as usize), ids[0]);
            fence(Ordering::SeqCst);
            write_volatile(avail.add(1), idx.wrapping_add(1));
        }
        Some(ids[0])
    }

    /// Aygıta yeni arabellekler olduğunu bildirir.
    pub fn notify(&self) {
        fence(Ordering::SeqCst);
        unsafe { write_volatile(self.notify_addr as *mut u16, self.index) };
    }

    /// Tamamlanmış bir zincir varsa (baş indeksi, yazılan uzunluk) döner ve tanımlayıcıları serbest bırakır.
    pub fn pop_used(&mut self) -> Option<(u16, u32)> {
        let used = mm::phys_to_virt(self.used_phys) as *mut u16;
        let idx = unsafe { read_volatile(used.add(1)) };
        if idx == self.last_used {
            return None;
        }
        fence(Ordering::SeqCst);
        let slot = (self.last_used % self.size) as usize;
        let elem = unsafe { (used.add(2) as *mut u32).add(slot * 2) };
        let (id, len) = unsafe { (read_volatile(elem) as u16, read_volatile(elem.add(1))) };
        self.last_used = self.last_used.wrapping_add(1);
        // Zinciri serbest bırak.
        let mut cur = id;
        loop {
            let d = unsafe { read_volatile(self.desc(cur)) };
            self.free.push(cur);
            if d.flags & DESC_NEXT == 0 {
                break;
            }
            cur = d.next;
        }
        Some((id, len))
    }

    pub fn has_used(&self) -> bool {
        let used = mm::phys_to_virt(self.used_phys) as *mut u16;
        unsafe { read_volatile(used.add(1)) != self.last_used }
    }
}
