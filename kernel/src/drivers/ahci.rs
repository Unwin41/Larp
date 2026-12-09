//! AHCI (SATA) disk sürücüsü.
//!
//! Her bağlı SATA disk için tek komut yuvası kullanılır: istek bir sıçrama
//! (bounce) tamponuna DMA ile okunur/yazılır. Tamamlanma MSI kesmesiyle
//! bildirilir; MSI yoksa kısa aralıklarla yoklanır.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};

use larp_abi::errno::*;
use log::{debug, info, warn};

use crate::block::BlockDevice;
use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::sync::{IrqMutex, Mutex, WaitQueue};

// HBA yazmaçları
const CAP: usize = 0x00;
const GHC: usize = 0x04;
const IS: usize = 0x08;
const PI: usize = 0x0C;
const VS: usize = 0x10;
const CAP2: usize = 0x24;
const BOHC: usize = 0x28;

// Port yazmaçları (0x100 + port * 0x80)
const P_CLB: usize = 0x00;
const P_CLBU: usize = 0x04;
const P_FB: usize = 0x08;
const P_FBU: usize = 0x0C;
const P_IS: usize = 0x10;
const P_IE: usize = 0x14;
const P_CMD: usize = 0x18;
const P_TFD: usize = 0x20;
const P_SIG: usize = 0x24;
const P_SSTS: usize = 0x28;
const P_SERR: usize = 0x30;
const P_CI: usize = 0x38;

const CMD_ST: u32 = 1 << 0;
const CMD_SUD: u32 = 1 << 1;
const CMD_POD: u32 = 1 << 2;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;

const TFD_ERR: u32 = 1 << 0;
const TFD_DRQ: u32 = 1 << 3;
const TFD_BSY: u32 = 1 << 7;
const IS_TFES: u32 = 1 << 30;

const SIG_ATA: u32 = 0x0000_0101;
const SIG_ATAPI: u32 = 0xEB14_0101;

const ATA_READ_DMA_EXT: u8 = 0x25;
const ATA_WRITE_DMA_EXT: u8 = 0x35;
const ATA_FLUSH_EXT: u8 = 0xEA;
const ATA_IDENTIFY: u8 = 0xEC;

/// Tek komutta aktarılacak en fazla bayt (sıçrama tamponu boyutu).
const BOUNCE_ORDER: usize = 4; // 64 KiB
const BOUNCE_BYTES: usize = 4096 << BOUNCE_ORDER;

#[derive(Clone, Copy)]
struct Mmio(u64);

impl Mmio {
    fn read(self, off: usize) -> u32 {
        unsafe { read_volatile((self.0 + off as u64) as *const u32) }
    }
    fn write(self, off: usize, v: u32) {
        unsafe { write_volatile((self.0 + off as u64) as *mut u32, v) }
    }
}

/// Kesme işleyicisinin dolaştığı HBA'lar.
static HBAS: IrqMutex<Vec<Mmio>> = IrqMutex::new(Vec::new());
static WQ: WaitQueue = WaitQueue::new();

fn irq_handler(_: &mut crate::arch::interrupts::TrapFrame) {
    for hba in HBAS.lock().iter() {
        let is = hba.read(IS);
        if is == 0 {
            continue;
        }
        for p in 0..32 {
            if is & (1 << p) != 0 {
                let port = Mmio(hba.0 + 0x100 + p as u64 * 0x80);
                let pis = port.read(P_IS);
                port.write(P_IS, pis);
            }
        }
        hba.write(IS, is);
    }
    WQ.wake_all();
}

struct PortMem {
    /// Komut listesi (1 KiB) + alınan FIS alanı (256 B) — tek sayfa
    cl_phys: u64,
    /// Komut tablosu (FIS + PRDT) — tek sayfa
    ct_phys: u64,
    bounce_phys: u64,
}

pub struct AhciDisk {
    port: Mmio,
    mem: Mutex<PortMem>,
    sectors: u64,
    model: String,
}

fn virt<T>(phys: u64) -> *mut T {
    mm::phys_to_virt(phys) as *mut T
}

impl AhciDisk {
    fn stop(port: Mmio) {
        let cmd = port.read(P_CMD);
        port.write(P_CMD, cmd & !CMD_ST);
        wait_clear(port, P_CMD, CMD_CR, 500);
        let cmd = port.read(P_CMD);
        port.write(P_CMD, cmd & !CMD_FRE);
        wait_clear(port, P_CMD, CMD_FR, 500);
    }

    fn start(port: Mmio) {
        wait_clear(port, P_CMD, CMD_CR, 500);
        let cmd = port.read(P_CMD);
        port.write(P_CMD, cmd | CMD_FRE | CMD_SUD | CMD_POD);
        let cmd = port.read(P_CMD);
        port.write(P_CMD, cmd | CMD_ST);
    }

    /// Tek bir ATA komutu çalıştırır. `len` bayt sıçrama tamponundan/tamponuna aktarılır.
    fn command(
        &self,
        mem: &PortMem,
        cmd: u8,
        lba: u64,
        count: u16,
        len: usize,
        write: bool,
    ) -> KResult<()> {
        let port = self.port;
        // Aygıt meşgulse bekle.
        if !wait_clear(port, P_TFD, TFD_BSY | TFD_DRQ, 1000) {
            warn!("AHCI: aygıt meşgul kaldı (TFD {:#x})", port.read(P_TFD));
            return Err(EIO);
        }
        // Komut başlığı 0
        let hdr: *mut u32 = virt(mem.cl_phys);
        let fis_len = 5u32; // 20 bayt / 4
        let prdtl = if len > 0 { 1u32 } else { 0 };
        unsafe {
            write_volatile(
                hdr,
                fis_len | if write { 1 << 6 } else { 0 } | (prdtl << 16),
            );
            write_volatile(hdr.add(1), 0);
            write_volatile(hdr.add(2), mem.ct_phys as u32);
            write_volatile(hdr.add(3), (mem.ct_phys >> 32) as u32);
        }
        // Komut tablosu: H2D kayıt FIS'i
        let ct: *mut u8 = virt(mem.ct_phys);
        unsafe {
            core::ptr::write_bytes(ct, 0, 0x80 + 16);
            let fis = core::slice::from_raw_parts_mut(ct, 20);
            fis[0] = 0x27;
            fis[1] = 0x80;
            fis[2] = cmd;
            fis[4] = lba as u8;
            fis[5] = (lba >> 8) as u8;
            fis[6] = (lba >> 16) as u8;
            fis[7] = 1 << 6; // LBA modu
            fis[8] = (lba >> 24) as u8;
            fis[9] = (lba >> 32) as u8;
            fis[10] = (lba >> 40) as u8;
            fis[12] = count as u8;
            fis[13] = (count >> 8) as u8;
            if len > 0 {
                let prd = ct.add(0x80) as *mut u32;
                write_volatile(prd, mem.bounce_phys as u32);
                write_volatile(prd.add(1), (mem.bounce_phys >> 32) as u32);
                write_volatile(prd.add(3), (len as u32 - 1) | (1 << 31));
            }
        }
        port.write(P_IS, 0xFFFF_FFFF);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        port.write(P_CI, 1);

        let deadline = crate::time::uptime_ns() + 5_000_000_000;
        let mut failed = false;
        loop {
            let done = WQ.wait_until_timeout_uninterruptible(
                || {
                    let is = port.read(P_IS);
                    port.read(P_CI) & 1 == 0 || is & IS_TFES != 0
                },
                10_000_000,
            );
            let _ = done;
            if port.read(P_IS) & IS_TFES != 0 || port.read(P_TFD) & TFD_ERR != 0 {
                failed = true;
                break;
            }
            if port.read(P_CI) & 1 == 0 {
                break;
            }
            if crate::time::uptime_ns() > deadline {
                warn!("AHCI: komut {cmd:#x} zaman aşımı");
                Self::stop(port);
                Self::start(port);
                return Err(EIO);
            }
        }
        if failed {
            warn!(
                "AHCI: komut {cmd:#x} hatası (TFD {:#x}, LBA {lba})",
                port.read(P_TFD)
            );
            port.write(P_SERR, 0xFFFF_FFFF);
            Self::stop(port);
            Self::start(port);
            return Err(EIO);
        }
        Ok(())
    }

    fn probe(port: Mmio) -> Option<AhciDisk> {
        Self::stop(port);
        let cl = frame::alloc_zeroed()?;
        let ct = frame::alloc_zeroed()?;
        let bounce = frame::alloc_order(BOUNCE_ORDER)?;
        port.write(P_CLB, cl as u32);
        port.write(P_CLBU, (cl >> 32) as u32);
        port.write(P_FB, (cl + 1024) as u32);
        port.write(P_FBU, ((cl + 1024) >> 32) as u32);
        port.write(P_SERR, 0xFFFF_FFFF);
        port.write(P_IS, 0xFFFF_FFFF);
        port.write(P_IE, 0x7DC0_00FF);
        Self::start(port);

        let mut disk = AhciDisk {
            port,
            mem: Mutex::new(PortMem {
                cl_phys: cl,
                ct_phys: ct,
                bounce_phys: bounce,
            }),
            sectors: 0,
            model: String::new(),
        };
        {
            let mem = disk.mem.lock();
            if disk.command(&mem, ATA_IDENTIFY, 0, 0, 512, false).is_err() {
                return None;
            }
            let id: &[u16] = unsafe { core::slice::from_raw_parts(virt(mem.bounce_phys), 256) };
            let lba48 = id[83] & (1 << 10) != 0;
            disk.sectors = if lba48 {
                id[100] as u64
                    | (id[101] as u64) << 16
                    | (id[102] as u64) << 32
                    | (id[103] as u64) << 48
            } else {
                id[60] as u64 | (id[61] as u64) << 16
            };
            let mut model = Vec::new();
            for w in &id[27..47] {
                model.push((w >> 8) as u8);
                model.push(*w as u8);
            }
            disk.model = String::from_utf8_lossy(&model).trim().into();
        }
        Some(disk)
    }

    fn transfer(&self, lba: u64, buf: *mut u8, len: usize, write: bool) -> KResult<()> {
        if len % 512 != 0 || lba + (len / 512) as u64 > self.sectors {
            return Err(EINVAL);
        }
        let mem = self.mem.lock();
        let bounce: *mut u8 = virt(mem.bounce_phys);
        let mut done = 0;
        while done < len {
            let chunk = (len - done).min(BOUNCE_BYTES);
            let cur = lba + (done / 512) as u64;
            let count = (chunk / 512) as u16;
            if write {
                unsafe { core::ptr::copy_nonoverlapping(buf.add(done), bounce, chunk) };
                self.command(&mem, ATA_WRITE_DMA_EXT, cur, count, chunk, true)?;
            } else {
                self.command(&mem, ATA_READ_DMA_EXT, cur, count, chunk, false)?;
                unsafe { core::ptr::copy_nonoverlapping(bounce, buf.add(done), chunk) };
            }
            done += chunk;
        }
        Ok(())
    }
}

impl BlockDevice for AhciDisk {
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
        let mem = self.mem.lock();
        self.command(&mem, ATA_FLUSH_EXT, 0, 0, 0, false)
    }

    fn model(&self) -> String {
        self.model.clone()
    }
}

/// Bir yazmaçtaki bitlerin temizlenmesini bekler (ms cinsinden üst sınır).
fn wait_clear(port: Mmio, reg: usize, bits: u32, ms: u64) -> bool {
    let deadline = crate::time::uptime_ns() + ms * 1_000_000;
    while port.read(reg) & bits != 0 {
        if crate::time::uptime_ns() > deadline {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

static DISK_INDEX: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

pub fn init() {
    for dev in crate::drivers::pci::find_class(0x01, 0x06) {
        if dev.prog_if != 0x01 {
            continue;
        }
        dev.enable();
        let Some((base, _)) = dev.map_bar(5) else {
            warn!("AHCI {}: BAR5 yok", dev.addr);
            continue;
        };
        let hba = Mmio(base as u64);
        // BIOS'tan sahipliği al.
        if hba.read(CAP2) & 1 != 0 {
            hba.write(BOHC, hba.read(BOHC) | (1 << 1));
            let t = crate::time::uptime_ms();
            while hba.read(BOHC) & 1 != 0 && crate::time::uptime_ms() - t < 100 {
                core::hint::spin_loop();
            }
        }
        hba.write(GHC, hba.read(GHC) | (1 << 31)); // AHCI modu
        let cap = hba.read(CAP);
        let vs = hba.read(VS);
        let pi = hba.read(PI);
        info!(
            "AHCI         : {} sürüm {}.{}, {} port, {}",
            dev.addr,
            vs >> 16,
            (vs >> 8) & 0xFF,
            (cap & 0x1F) + 1,
            if cap & (1 << 31) != 0 {
                "64-bit DMA"
            } else {
                "32-bit DMA"
            }
        );
        let msi =
            crate::arch::interrupts::alloc_vector(irq_handler).is_some_and(|v| dev.enable_msi(v));
        HBAS.lock().push(hba);
        hba.write(IS, 0xFFFF_FFFF);
        if msi {
            hba.write(GHC, hba.read(GHC) | (1 << 1));
        }

        for p in 0..32 {
            if pi & (1 << p) == 0 {
                continue;
            }
            let port = Mmio(hba.0 + 0x100 + p as u64 * 0x80);
            let ssts = port.read(P_SSTS);
            if ssts & 0xF != 3 {
                continue; // aygıt yok / bağlantı kurulmadı
            }
            match port.read(P_SIG) {
                SIG_ATA => match AhciDisk::probe(port) {
                    Some(d) => {
                        let idx = DISK_INDEX.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
                        let name = alloc::format!("sd{}", (b'a' + idx as u8) as char);
                        debug!("AHCI port {p}: {} ({} sektör)", d.model, d.sectors);
                        crate::block::register(&name, Arc::new(d));
                    }
                    None => warn!("AHCI port {p}: disk tanınamadı"),
                },
                SIG_ATAPI => debug!("AHCI port {p}: ATAPI (CD/DVD) — desteklenmiyor"),
                sig => debug!("AHCI port {p}: bilinmeyen imza {sig:#x}"),
            }
        }
    }
}
