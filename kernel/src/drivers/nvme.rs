//! NVMe (PCIe SSD) sürücüsü.
//!
//! Bir yönetici kuyruğu ve bir G/Ç kuyruğu çifti kullanılır. İstekler sırayla
//! (tek bekleyen komut) işlenir; veri 64 KiB'lık bir sıçrama tamponundan PRP
//! listesiyle aktarılır. Tamamlanma MSI-X/MSI kesmesiyle ya da yoklamayla beklenir.

use alloc::string::String;
use alloc::sync::Arc;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicUsize, Ordering, fence};

use larp_abi::errno::*;
use log::{info, warn};

use crate::block::BlockDevice;
use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::sync::{Mutex, WaitQueue};

const REG_CAP: usize = 0x00;
const REG_VS: usize = 0x08;
const REG_INTMS: usize = 0x0C;
const REG_CC: usize = 0x14;
const REG_CSTS: usize = 0x1C;
const REG_AQA: usize = 0x24;
const REG_ASQ: usize = 0x28;
const REG_ACQ: usize = 0x30;

const ADMIN_CREATE_SQ: u8 = 0x01;
const ADMIN_CREATE_CQ: u8 = 0x05;
const ADMIN_IDENTIFY: u8 = 0x06;
const IO_FLUSH: u8 = 0x00;
const IO_WRITE: u8 = 0x01;
const IO_READ: u8 = 0x02;

const QUEUE_SIZE: u16 = 64;
const BOUNCE_ORDER: usize = 4;
const BOUNCE_BYTES: usize = 4096 << BOUNCE_ORDER;

static WQ: WaitQueue = WaitQueue::new();

fn irq(_: &mut crate::arch::interrupts::TrapFrame) {
    WQ.wake_all();
}

#[derive(Clone, Copy)]
struct Regs(u64);

impl Regs {
    fn r32(self, o: usize) -> u32 {
        unsafe { read_volatile((self.0 + o as u64) as *const u32) }
    }
    fn w32(self, o: usize, v: u32) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u32, v) }
    }
    fn r64(self, o: usize) -> u64 {
        self.r32(o) as u64 | (self.r32(o + 4) as u64) << 32
    }
    fn w64(self, o: usize, v: u64) {
        self.w32(o, v as u32);
        self.w32(o + 4, (v >> 32) as u32);
    }
}

/// Gönderim + tamamlama kuyruğu çifti.
struct QueuePair {
    sq_phys: u64,
    cq_phys: u64,
    sq_tail: u16,
    cq_head: u16,
    phase: bool,
    sq_db: u64,
    cq_db: u64,
    next_cid: u16,
}

impl QueuePair {
    fn new(regs: Regs, qid: u16, stride: usize) -> Option<QueuePair> {
        Some(QueuePair {
            sq_phys: frame::alloc_zeroed()?,
            cq_phys: frame::alloc_zeroed()?,
            sq_tail: 0,
            cq_head: 0,
            phase: true,
            sq_db: regs.0 + 0x1000 + (2 * qid as u64) * stride as u64,
            cq_db: regs.0 + 0x1000 + (2 * qid as u64 + 1) * stride as u64,
            next_cid: 0,
        })
    }

    /// Komutu gönderir ve tamamlanmasını bekler; (durum, sonuç dword'ü) döner.
    fn submit(&mut self, mut cmd: [u32; 16], poll_only: bool) -> KResult<u32> {
        let cid = self.next_cid;
        self.next_cid = self.next_cid.wrapping_add(1);
        cmd[0] |= (cid as u32) << 16;
        let slot = mm::phys_to_virt(self.sq_phys) as *mut [u32; 16];
        unsafe { write_volatile(slot.add(self.sq_tail as usize), cmd) };
        self.sq_tail = (self.sq_tail + 1) % QUEUE_SIZE;
        fence(Ordering::SeqCst);
        unsafe { write_volatile(self.sq_db as *mut u32, self.sq_tail as u32) };

        let cq = mm::phys_to_virt(self.cq_phys) as *mut [u32; 4];
        let deadline = crate::time::uptime_ns() + 10_000_000_000;
        loop {
            let entry = unsafe { read_volatile(cq.add(self.cq_head as usize)) };
            let phase = entry[3] & (1 << 16) != 0;
            if phase == self.phase {
                self.cq_head += 1;
                if self.cq_head == QUEUE_SIZE {
                    self.cq_head = 0;
                    self.phase = !self.phase;
                }
                unsafe { write_volatile(self.cq_db as *mut u32, self.cq_head as u32) };
                let status = (entry[3] >> 17) & 0x7FFF;
                if entry[3] & 0xFFFF != cid as u32 {
                    warn!("NVMe: beklenmeyen komut kimliği");
                }
                if status != 0 {
                    warn!(
                        "NVMe: komut {:#x} hatası (durum {status:#x})",
                        cmd[0] & 0xFF
                    );
                    return Err(EIO);
                }
                return Ok(entry[0]);
            }
            if crate::time::uptime_ns() > deadline {
                warn!("NVMe: komut {:#x} zaman aşımı", cmd[0] & 0xFF);
                return Err(EIO);
            }
            if poll_only {
                core::hint::spin_loop();
            } else {
                let head = self.cq_head as usize;
                let want = self.phase;
                WQ.wait_until_timeout_uninterruptible(
                    || unsafe { (read_volatile(cq.add(head))[3] & (1 << 16) != 0) == want },
                    2_000_000,
                );
            }
        }
    }
}

struct Inner {
    io: QueuePair,
    bounce_phys: u64,
    prp_list_phys: u64,
}

pub struct NvmeDisk {
    nsid: u32,
    sectors: u64,
    sector_size: usize,
    model: String,
    inner: Mutex<Inner>,
}

impl NvmeDisk {
    fn rw(&self, opcode: u8, lba: u64, buf: *mut u8, len: usize) -> KResult<()> {
        let ss = self.sector_size;
        if len % ss != 0 || lba + (len / ss) as u64 > self.sectors {
            return Err(EINVAL);
        }
        let mut inner = self.inner.lock();
        let bounce = mm::phys_to_virt(inner.bounce_phys) as *mut u8;
        let mut done = 0;
        while done < len {
            let chunk = (len - done).min(BOUNCE_BYTES);
            if opcode == IO_WRITE {
                unsafe { core::ptr::copy_nonoverlapping(buf.add(done), bounce, chunk) };
            }
            // PRP: ilk sayfa PRP1'de; ikinci sayfa PRP2'de ya da PRP listesi.
            let pages = chunk.div_ceil(4096);
            let prp2 = match pages {
                1 => 0,
                2 => inner.bounce_phys + 4096,
                _ => {
                    let list = mm::phys_to_virt(inner.prp_list_phys) as *mut u64;
                    for i in 1..pages {
                        unsafe {
                            write_volatile(list.add(i - 1), inner.bounce_phys + (i * 4096) as u64)
                        };
                    }
                    inner.prp_list_phys
                }
            };
            let slba = lba + (done / ss) as u64;
            let mut cmd = [0u32; 16];
            cmd[0] = opcode as u32;
            cmd[1] = self.nsid;
            cmd[6] = inner.bounce_phys as u32;
            cmd[7] = (inner.bounce_phys >> 32) as u32;
            cmd[8] = prp2 as u32;
            cmd[9] = (prp2 >> 32) as u32;
            cmd[10] = slba as u32;
            cmd[11] = (slba >> 32) as u32;
            cmd[12] = (chunk / ss - 1) as u32;
            inner.io.submit(cmd, false)?;
            if opcode == IO_READ {
                unsafe { core::ptr::copy_nonoverlapping(bounce, buf.add(done), chunk) };
            }
            done += chunk;
        }
        Ok(())
    }
}

impl BlockDevice for NvmeDisk {
    fn sector_size(&self) -> usize {
        self.sector_size
    }
    fn sector_count(&self) -> u64 {
        self.sectors
    }
    fn read_sectors(&self, lba: u64, buf: &mut [u8]) -> KResult<()> {
        self.rw(IO_READ, lba, buf.as_mut_ptr(), buf.len())
    }
    fn write_sectors(&self, lba: u64, buf: &[u8]) -> KResult<()> {
        self.rw(IO_WRITE, lba, buf.as_ptr() as *mut u8, buf.len())
    }
    fn flush(&self) -> KResult<()> {
        let mut inner = self.inner.lock();
        let mut cmd = [0u32; 16];
        cmd[0] = IO_FLUSH as u32;
        cmd[1] = self.nsid;
        inner.io.submit(cmd, false).map(|_| ())
    }
    fn model(&self) -> String {
        self.model.clone()
    }
}

fn wait_ready(regs: Regs, ready: bool, timeout_ms: u64) -> bool {
    let t = crate::time::uptime_ms();
    while (regs.r32(REG_CSTS) & 1 != 0) != ready {
        if regs.r32(REG_CSTS) & 2 != 0 || crate::time::uptime_ms() - t > timeout_ms {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

static CTRL_INDEX: AtomicUsize = AtomicUsize::new(0);

fn init_controller(dev: &crate::drivers::pci::Device) -> Option<()> {
    dev.enable();
    let (base, _) = dev.map_bar(0)?;
    let regs = Regs(base as u64);
    let cap = regs.r64(REG_CAP);
    let stride = 4usize << ((cap >> 32) & 0xF);
    let timeout = ((cap >> 24) & 0xFF) * 500 + 500;
    let vs = regs.r32(REG_VS);

    // Denetleyiciyi kapat, yönetici kuyruklarını kur, yeniden aç.
    regs.w32(REG_CC, regs.r32(REG_CC) & !1);
    if !wait_ready(regs, false, timeout) {
        warn!("NVMe {}: kapatılamadı", dev.addr);
        return None;
    }
    let mut admin = QueuePair::new(regs, 0, stride)?;
    regs.w32(
        REG_AQA,
        ((QUEUE_SIZE as u32 - 1) << 16) | (QUEUE_SIZE as u32 - 1),
    );
    regs.w64(REG_ASQ, admin.sq_phys);
    regs.w64(REG_ACQ, admin.cq_phys);
    regs.w32(REG_INTMS, 0xFFFF_FFFF);
    // IOCQES = 4 (16 B), IOSQES = 6 (64 B), MPS = 0 (4 KiB), NVM komut seti
    regs.w32(REG_CC, (4 << 20) | (6 << 16) | 1);
    if !wait_ready(regs, true, timeout) {
        warn!(
            "NVMe {}: hazır olmadı (CSTS {:#x})",
            dev.addr,
            regs.r32(REG_CSTS)
        );
        return None;
    }

    // Kesme: MSI-X varsa vektör 0, yoksa MSI; hiçbiri yoksa yoklama.
    let has_irq = crate::arch::interrupts::alloc_vector(irq)
        .is_some_and(|v| dev.enable_msix(&[v]) || dev.enable_msi(v));

    // Denetleyiciyi tanı.
    let id_phys = frame::alloc_zeroed()?;
    let id = mm::phys_to_virt(id_phys) as *const u8;
    let mut cmd = [0u32; 16];
    cmd[0] = ADMIN_IDENTIFY as u32;
    cmd[6] = id_phys as u32;
    cmd[7] = (id_phys >> 32) as u32;
    cmd[10] = 1;
    admin.submit(cmd, true).ok()?;
    let model_bytes = unsafe { core::slice::from_raw_parts(id.add(24), 40) };
    let model: String = String::from_utf8_lossy(model_bytes).trim().into();
    let nn = unsafe { read_volatile(id.add(516) as *const u32) };

    // G/Ç tamamlama ve gönderim kuyrukları (qid 1)
    let io = QueuePair::new(regs, 1, stride)?;
    let mut cmd = [0u32; 16];
    cmd[0] = ADMIN_CREATE_CQ as u32;
    cmd[6] = io.cq_phys as u32;
    cmd[7] = (io.cq_phys >> 32) as u32;
    cmd[10] = ((QUEUE_SIZE as u32 - 1) << 16) | 1;
    cmd[11] = if has_irq { 0b11 } else { 0b01 }; // fiziksel bitişik (+ kesme etkin, vektör 0)
    admin.submit(cmd, true).ok()?;
    let mut cmd = [0u32; 16];
    cmd[0] = ADMIN_CREATE_SQ as u32;
    cmd[6] = io.sq_phys as u32;
    cmd[7] = (io.sq_phys >> 32) as u32;
    cmd[10] = ((QUEUE_SIZE as u32 - 1) << 16) | 1;
    cmd[11] = (1 << 16) | 1; // CQ 1, fiziksel bitişik
    admin.submit(cmd, true).ok()?;
    regs.w32(0x10, 0xFFFF_FFFF); // INTMC: maskeyi kaldır

    let ctrl = CTRL_INDEX.fetch_add(1, Ordering::Relaxed);
    info!(
        "NVMe         : {} {model}, sürüm {}.{}, {nn} ad alanı{}",
        dev.addr,
        vs >> 16,
        (vs >> 8) & 0xFF,
        if has_irq { "" } else { " (yoklama)" }
    );

    // Yalnızca ilk etkin ad alanı (çoğu SSD'de tek ad alanı vardır).
    let mut io = Some(io);
    for nsid in 1..=nn.min(16) {
        let mut cmd = [0u32; 16];
        cmd[0] = ADMIN_IDENTIFY as u32;
        cmd[1] = nsid;
        cmd[6] = id_phys as u32;
        cmd[7] = (id_phys >> 32) as u32;
        cmd[10] = 0;
        if admin.submit(cmd, true).is_err() {
            continue;
        }
        let nsze = unsafe { read_volatile(id as *const u64) };
        if nsze == 0 {
            continue;
        }
        let flbas = unsafe { read_volatile(id.add(26)) } & 0xF;
        let lbaf = unsafe { read_volatile(id.add(128 + flbas as usize * 4) as *const u32) };
        let sector_size = 1usize << ((lbaf >> 16) & 0xFF);
        let disk = NvmeDisk {
            nsid,
            sectors: nsze,
            sector_size,
            model: model.clone(),
            inner: Mutex::new(Inner {
                io: io.take()?,
                bounce_phys: frame::alloc_order(BOUNCE_ORDER)?,
                prp_list_phys: frame::alloc_zeroed()?,
            }),
        };
        crate::block::register(&alloc::format!("nvme{ctrl}n{nsid}"), Arc::new(disk));
        break;
    }
    unsafe { frame::free(id_phys) };
    Some(())
}

pub fn init() {
    for dev in crate::drivers::pci::find_class(0x01, 0x08) {
        if dev.prog_if == 0x02 && init_controller(dev).is_none() {
            warn!("NVMe {}: başlatılamadı", dev.addr);
        }
    }
}
