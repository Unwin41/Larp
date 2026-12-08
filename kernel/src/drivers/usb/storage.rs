//! USB yığın depolama (Mass Storage) — Bulk-Only Transport + SCSI komutları.
//!
//! Her komut üç aşamadan oluşur: 31 baytlık CBW (komut bloğu) bulk OUT'a,
//! isteğe bağlı veri aşaması, ardından 13 baytlık CSW (durum) bulk IN'den.

use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use larp_abi::errno::*;
use log::{debug, info, warn};

use super::{InterfaceInfo, SetupPacket, UsbDevice};
use crate::block::BlockDevice;
use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::sync::Mutex;

const CBW_SIG: u32 = 0x4342_5355;
const CSW_SIG: u32 = 0x5342_5355;
/// Veri arabelleği: 64 KiB (tek TRB, 64 KiB sınırını aşmaz)
const DATA_ORDER: usize = 4;
const DATA_SIZE: usize = 4096 << DATA_ORDER;

static NEXT_INDEX: AtomicUsize = AtomicUsize::new(0);

struct Io {
    /// CBW (ilk 64 bayt) ve CSW (64. bayttan itibaren) için sayfa
    cmd_phys: u64,
    data_phys: u64,
}

pub struct UsbStorage {
    dev: Arc<UsbDevice>,
    dci_in: u8,
    dci_out: u8,
    lun: u8,
    tag: AtomicU32,
    io: Mutex<Io>,
    block_size: usize,
    blocks: u64,
    model: String,
    read_only: bool,
}

enum Dir {
    None,
    In,
    Out,
}

impl UsbStorage {
    /// Bir SCSI komutu yürütür; veri `io.data_phys` üzerinden aktarılır.
    fn command(&self, io: &Io, cb: &[u8], dir: Dir, len: usize) -> KResult<usize> {
        let tag = self.tag.fetch_add(1, Ordering::Relaxed);
        let mut cbw = [0u8; 31];
        cbw[0..4].copy_from_slice(&CBW_SIG.to_le_bytes());
        cbw[4..8].copy_from_slice(&tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&(len as u32).to_le_bytes());
        cbw[12] = if matches!(dir, Dir::In) { 0x80 } else { 0 };
        cbw[13] = self.lun;
        cbw[14] = cb.len() as u8;
        cbw[15..15 + cb.len()].copy_from_slice(cb);
        let cmd = mm::phys_to_virt(io.cmd_phys) as *mut u8;
        unsafe { core::ptr::copy_nonoverlapping(cbw.as_ptr(), cmd, 31) };
        self.dev.transfer(self.dci_out, io.cmd_phys, 31, false, 5000)?;

        let mut done = 0;
        if len > 0 {
            let r = match dir {
                Dir::In => self.dev.transfer(self.dci_in, io.data_phys, len, true, 10_000),
                Dir::Out => self.dev.transfer(self.dci_out, io.data_phys, len, false, 10_000),
                Dir::None => Ok(0),
            };
            match r {
                Ok(n) => done = n,
                // Durma (stall) sonrası durum yine de okunur.
                Err(EPIPE) => {}
                Err(e) => return Err(e),
            }
        }

        let csw_phys = io.cmd_phys + 64;
        self.dev.transfer(self.dci_in, csw_phys, 13, true, 5000)?;
        let csw = unsafe { core::slice::from_raw_parts(mm::phys_to_virt(csw_phys) as *const u8, 13) };
        let sig = u32::from_le_bytes(csw[0..4].try_into().unwrap());
        let ctag = u32::from_le_bytes(csw[4..8].try_into().unwrap());
        if sig != CSW_SIG || ctag != tag {
            warn!("USB depolama: geçersiz CSW");
            return Err(EIO);
        }
        match csw[12] {
            0 => Ok(done),
            _ => Err(EIO),
        }
    }

    fn data(&self, io: &Io, n: usize) -> &[u8] {
        unsafe { core::slice::from_raw_parts(mm::phys_to_virt(io.data_phys) as *const u8, n) }
    }

    fn rw(&self, lba: u64, buf: *mut u8, len: usize, write: bool) -> KResult<()> {
        if len % self.block_size != 0 || lba + (len / self.block_size) as u64 > self.blocks {
            return Err(EINVAL);
        }
        if lba > u32::MAX as u64 {
            return Err(EINVAL);
        }
        let io = self.io.lock();
        let max_blocks = DATA_SIZE / self.block_size;
        let mut done = 0;
        while done < len {
            let blocks = ((len - done) / self.block_size).min(max_blocks);
            let bytes = blocks * self.block_size;
            let cur = lba + (done / self.block_size) as u64;
            let mut cb = [0u8; 10];
            cb[0] = if write { 0x2A } else { 0x28 };
            cb[2..6].copy_from_slice(&(cur as u32).to_be_bytes());
            cb[7..9].copy_from_slice(&(blocks as u16).to_be_bytes());
            let dma = mm::phys_to_virt(io.data_phys) as *mut u8;
            if write {
                unsafe { core::ptr::copy_nonoverlapping(buf.add(done), dma, bytes) };
            }
            let mut tries = 0;
            loop {
                match self.command(&io, &cb, if write { Dir::Out } else { Dir::In }, bytes) {
                    Ok(n) if n == bytes => break,
                    Ok(_) | Err(_) if tries < 2 => {
                        tries += 1;
                        self.request_sense(&io);
                    }
                    Ok(_) => return Err(EIO),
                    Err(e) => return Err(e),
                }
            }
            if !write {
                unsafe { core::ptr::copy_nonoverlapping(dma, buf.add(done), bytes) };
            }
            done += bytes;
        }
        Ok(())
    }

    fn request_sense(&self, io: &Io) -> Option<(u8, u8)> {
        let cb = [0x03, 0, 0, 0, 18, 0];
        let n = self.command(io, &cb, Dir::In, 18).ok()?;
        let d = self.data(io, n);
        (n >= 14).then(|| (d[2] & 0x0F, d[12]))
    }
}

impl BlockDevice for UsbStorage {
    fn sector_size(&self) -> usize {
        self.block_size
    }
    fn sector_count(&self) -> u64 {
        self.blocks
    }
    fn read_sectors(&self, lba: u64, buf: &mut [u8]) -> KResult<()> {
        self.rw(lba, buf.as_mut_ptr(), buf.len(), false)
    }
    fn write_sectors(&self, lba: u64, buf: &[u8]) -> KResult<()> {
        if self.read_only {
            return Err(EROFS);
        }
        self.rw(lba, buf.as_ptr() as *mut u8, buf.len(), true)
    }
    fn flush(&self) -> KResult<()> {
        // SYNCHRONIZE CACHE(10); desteklemeyen aygıtlarda hata önemsizdir.
        let io = self.io.lock();
        let _ = self.command(&io, &[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], Dir::None, 0);
        Ok(())
    }
    fn model(&self) -> String {
        self.model.clone()
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
}

fn ascii(b: &[u8]) -> String {
    let s: String = b.iter().map(|&c| if (0x20..0x7F).contains(&c) { c as char } else { ' ' }).collect();
    s.trim().into()
}

pub fn attach(dev: Arc<UsbDevice>, iface: &InterfaceInfo, product: &str) {
    let ep_in = iface.endpoints.iter().find(|e| e.is_in() && e.kind() == 2).copied();
    let ep_out = iface.endpoints.iter().find(|e| !e.is_in() && e.kind() == 2).copied();
    let (Some(ep_in), Some(ep_out)) = (ep_in, ep_out) else {
        debug!("USB depolama: bulk uç noktaları yok");
        return;
    };
    let (dci_in, dci_out) = match (dev.configure_endpoint(&ep_in), dev.configure_endpoint(&ep_out)) {
        (Ok(a), Ok(b)) => (a, b),
        _ => {
            debug!("USB depolama: uç noktalar yapılandırılamadı");
            return;
        }
    };
    // Get Max LUN (desteklenmezse 0)
    let _ = dev.control_in(SetupPacket {
        request_type: 0xA1,
        request: 0xFE,
        value: 0,
        index: iface.number as u16,
        length: 1,
    });
    let (Some(cmd_phys), Some(data_phys)) = (frame::alloc_zeroed(), frame::alloc_order(DATA_ORDER)) else {
        return;
    };
    let mut s = UsbStorage {
        dev: dev.clone(),
        dci_in,
        dci_out,
        lun: 0,
        tag: AtomicU32::new(1),
        io: Mutex::new(Io { cmd_phys, data_phys }),
        block_size: 512,
        blocks: 0,
        model: String::from(product),
        read_only: false,
    };
    {
        let io = s.io.lock();
        // INQUIRY
        if let Ok(n) = s.command(&io, &[0x12, 0, 0, 0, 36, 0], Dir::In, 36)
            && n >= 36
        {
            let d = s.data(&io, 36);
            let vendor = ascii(&d[8..16]);
            let prod = ascii(&d[16..32]);
            s.model = alloc::format!("{vendor} {prod}").trim().into();
        }
        // TEST UNIT READY (ortam hazır olana dek birkaç kez)
        let mut ready = false;
        for _ in 0..20 {
            if s.command(&io, &[0; 6], Dir::None, 0).is_ok() {
                ready = true;
                break;
            }
            s.request_sense(&io);
            crate::task::sleep_ms(100);
        }
        if !ready {
            info!("USB depolama : port {} ortam yok", dev.port);
            return;
        }
        // READ CAPACITY(10)
        match s.command(&io, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], Dir::In, 8) {
            Ok(8) => {
                let d = s.data(&io, 8);
                let last = u32::from_be_bytes(d[0..4].try_into().unwrap()) as u64;
                let bs = u32::from_be_bytes(d[4..8].try_into().unwrap()) as usize;
                s.blocks = last + 1;
                s.block_size = bs;
            }
            _ => {
                warn!("USB depolama: kapasite okunamadı");
                return;
            }
        }
        // MODE SENSE(6): yazma koruması (aygıt parametresinin 7. biti)
        if let Ok(n) = s.command(&io, &[0x1A, 0, 0x3F, 0, 192, 0], Dir::In, 192)
            && n >= 4
        {
            s.read_only = s.data(&io, 4)[2] & 0x80 != 0;
        }
    }
    if !(512..=4096).contains(&s.block_size) || !s.block_size.is_power_of_two() || s.blocks == 0 {
        warn!("USB depolama: desteklenmeyen blok boyutu {}", s.block_size);
        return;
    }
    let name = alloc::format!("usb{}", NEXT_INDEX.fetch_add(1, Ordering::Relaxed));
    let dev_id = crate::block::register(&name, Arc::new(s));
    crate::fs::automount_device(dev_id);
}
