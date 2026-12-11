//! virtio-blk disk sürücüsü.

use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicUsize, Ordering};

use larp_abi::errno::*;
use log::{info, warn};

use super::{Buf, DEV_BLK, Transport, Virtqueue};
use crate::block::BlockDevice;
use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::sync::{Mutex, WaitQueue};

const T_IN: u32 = 0;
const T_OUT: u32 = 1;
const T_FLUSH: u32 = 4;

const F_RO: u64 = 1 << 5;
const F_BLK_SIZE: u64 = 1 << 6;
const F_FLUSH: u64 = 1 << 9;

const BOUNCE_ORDER: usize = 4;
const BOUNCE_BYTES: usize = 4096 << BOUNCE_ORDER;

static WQ: WaitQueue = WaitQueue::new();

fn irq(_: &mut crate::arch::interrupts::TrapFrame) {
    WQ.wake_all();
}

struct Inner {
    q: Virtqueue,
    /// İstek başlığı (16 B) + durum baytı (ofset 16)
    hdr_phys: u64,
    bounce_phys: u64,
}

pub struct VirtioBlk {
    t: Transport,
    inner: Mutex<Inner>,
    sectors: u64,
    read_only: bool,
    has_flush: bool,
}

impl VirtioBlk {
    fn request(&self, inner: &mut Inner, kind: u32, sector: u64, len: usize) -> KResult<()> {
        let hdr = mm::phys_to_virt(inner.hdr_phys) as *mut u8;
        unsafe {
            (hdr as *mut u32).write_volatile(kind);
            (hdr.add(4) as *mut u32).write_volatile(0);
            (hdr.add(8) as *mut u64).write_volatile(sector);
            hdr.add(16).write_volatile(0xFF);
        }
        let mut bufs = [
            Buf {
                phys: inner.hdr_phys,
                len: 16,
                device_writes: false,
            },
            Buf {
                phys: inner.bounce_phys,
                len: len as u32,
                device_writes: kind == T_IN,
            },
            Buf {
                phys: inner.hdr_phys + 16,
                len: 1,
                device_writes: true,
            },
        ];
        let chain: &[Buf] = if len == 0 {
            bufs[1] = bufs[2];
            &bufs[..2]
        } else {
            &bufs
        };
        let head = inner.q.push(chain).ok_or(EBUSY)?;
        inner.q.notify();
        let deadline = crate::time::uptime_ns() + 5_000_000_000;
        loop {
            WQ.wait_until_timeout_uninterruptible(
                || inner.q.has_used(),
                if self.t.msix { 50_000_000 } else { 1_000_000 },
            );
            if let Some((id, _)) = inner.q.pop_used() {
                if id != head {
                    warn!("virtio-blk: beklenmeyen tamamlama (kimlik {id}, beklenen {head})");
                }
                break;
            }
            if crate::time::uptime_ns() > deadline {
                warn!("virtio-blk: istek zaman aşımı");
                return Err(EIO);
            }
        }
        let status = unsafe { hdr.add(16).read_volatile() };
        if status != 0 {
            warn!(
                "virtio-blk: istek başarısız (durum {status:#x}, tür {kind}, sektör {sector}, {len} bayt)"
            );
            return Err(if status == 2 { ENOSYS } else { EIO });
        }
        Ok(())
    }

    fn transfer(&self, lba: u64, buf: *mut u8, len: usize, write: bool) -> KResult<()> {
        if len % 512 != 0 || lba + (len / 512) as u64 > self.sectors {
            return Err(EINVAL);
        }
        if write && self.read_only {
            return Err(EROFS);
        }
        let mut inner = self.inner.lock();
        let bounce = mm::phys_to_virt(inner.bounce_phys) as *mut u8;
        let mut done = 0;
        while done < len {
            let chunk = (len - done).min(BOUNCE_BYTES);
            let sector = lba + (done / 512) as u64;
            if write {
                unsafe { core::ptr::copy_nonoverlapping(buf.add(done), bounce, chunk) };
                self.request(&mut inner, T_OUT, sector, chunk)?;
            } else {
                self.request(&mut inner, T_IN, sector, chunk)?;
                unsafe { core::ptr::copy_nonoverlapping(bounce, buf.add(done), chunk) };
            }
            done += chunk;
        }
        Ok(())
    }
}

impl BlockDevice for VirtioBlk {
    fn sector_count(&self) -> u64 {
        self.sectors
    }
    fn read_sectors(&self, lba: u64, buf: &mut [u8]) -> KResult<()> {
        self.transfer(lba, buf.as_mut_ptr(), buf.len(), false)
    }
    fn write_sectors(&self, lba: u64, buf: &[u8]) -> KResult<()> {
        self.transfer(lba, buf.as_ptr() as *mut u8, buf.len(), true)
    }
    fn flush(&self) -> KResult<()> {
        if !self.has_flush {
            return Ok(());
        }
        let mut inner = self.inner.lock();
        self.request(&mut inner, T_FLUSH, 0, 0)
    }
    fn model(&self) -> String {
        String::from("virtio disk")
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
}

static INDEX: AtomicUsize = AtomicUsize::new(0);

pub fn init() {
    for dev in crate::drivers::pci::devices() {
        if super::device_type(dev) != Some(DEV_BLK) {
            continue;
        }
        let Some(mut t) = Transport::new(*dev) else {
            continue;
        };
        let Some(features) = t.begin_init(F_RO | F_BLK_SIZE | F_FLUSH) else {
            warn!("virtio-blk {}: özellik anlaşması başarısız", dev.addr);
            continue;
        };
        t.setup_interrupt(irq);
        let Some(q) = t.setup_queue(0, 64) else {
            continue;
        };
        let (Some(hdr), Some(bounce)) = (frame::alloc_zeroed(), frame::alloc_order(BOUNCE_ORDER))
        else {
            continue;
        };
        t.finish_init();
        let sectors = t.config64(0);
        info!(
            "virtio-blk   : {} {} sektör{}{}",
            dev.addr,
            sectors,
            if t.msix { ", MSI-X" } else { ", yoklama" },
            if features & F_RO != 0 {
                ", salt okunur"
            } else {
                ""
            }
        );
        let d = VirtioBlk {
            t,
            inner: Mutex::new(Inner {
                q,
                hdr_phys: hdr,
                bounce_phys: bounce,
            }),
            sectors,
            read_only: features & F_RO != 0,
            has_flush: features & F_FLUSH != 0,
        };
        let idx = INDEX.fetch_add(1, Ordering::Relaxed);
        let name = alloc::format!("vd{}", (b'a' + idx as u8) as char);
        crate::block::register(&name, Arc::new(d));
    }
}
