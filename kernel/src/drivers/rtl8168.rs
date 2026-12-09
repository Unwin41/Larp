//! Realtek RTL8111/8168 (ve RTL8101/8169) Ethernet sürücüsü.
//!
//! Masaüstü anakartların büyük çoğunluğundaki kablolu ağ kartı. "C+" kipinde
//! 16 baytlık tanımlayıcılarla çalışır: her tanımlayıcıda sahiplik (OWN),
//! halka sonu (EOR), ilk/son parça (FS/LS) bitleri ve uzunluk bulunur.
//!
//! Bu sürücü yonga sürümlerine özel PHY ayarlarını yapmaz; açılış yazılımının
//! (BIOS/UEFI) bıraktığı PHY yapılandırmasıyla çalışır. Yonga sürümü (XID)
//! günlüğe yazılır; sorun bildirirken `larp-rapor` çıktısında görünür.
//! QEMU bu kartı taklit etmez: sürücü yalnızca gerçek donanımda sınanabilir.

use alloc::sync::Arc;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use larp_abi::errno::*;
use log::{info, warn};

use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::net::{Interface, Mac, NetDevice};
use crate::sync::{IrqMutex, WaitQueue};

// Yazmaçlar
const IDR0: usize = 0x00;
const MAR0: usize = 0x08;
const TX_DESC_LO: usize = 0x20;
const TX_DESC_HI: usize = 0x24;
const CHIP_CMD: usize = 0x37;
const TX_POLL: usize = 0x38;
const INTR_MASK: usize = 0x3C;
const INTR_STATUS: usize = 0x3E;
const TX_CONFIG: usize = 0x40;
const RX_CONFIG: usize = 0x44;
const CFG9346: usize = 0x50;
const PHY_STATUS: usize = 0x6C;
const RX_MAX_SIZE: usize = 0xDA;
const CPLUS_CMD: usize = 0xE0;
const RX_DESC_LO: usize = 0xE4;
const RX_DESC_HI: usize = 0xE8;
const MAX_TX_SIZE: usize = 0xEC;

const CMD_RESET: u8 = 1 << 4;
const CMD_RX_EN: u8 = 1 << 3;
const CMD_TX_EN: u8 = 1 << 2;

const OWN: u32 = 1 << 31;
const EOR: u32 = 1 << 30;
const FS: u32 = 1 << 29;
const LS: u32 = 1 << 28;
/// Alma tanımlayıcısında hata özeti biti
const RX_RES: u32 = 1 << 21;

// Kesmeler: ROK, RER, TOK, TER, RDU, LinkChg, FOVW, TDU
const INTR_ALL: u16 = 0x00FF;

const N_RX: usize = 64;
const N_TX: usize = 64;
const BUF: usize = 2048;

static WQ: WaitQueue = WaitQueue::new();
static DEVS: IrqMutex<alloc::vec::Vec<u64>> = IrqMutex::new(alloc::vec::Vec::new());

fn irq(_: &mut crate::arch::interrupts::TrapFrame) {
    for &base in DEVS.lock().iter() {
        let st = unsafe { read_volatile((base + INTR_STATUS as u64) as *const u16) };
        unsafe { write_volatile((base + INTR_STATUS as u64) as *mut u16, st) };
    }
    WQ.wake_all();
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Desc {
    opts1: u32,
    opts2: u32,
    addr: u64,
}

struct Ring {
    desc_phys: u64,
    bufs: [u64; 64],
    next: usize,
}

pub struct Rtl8168 {
    base: u64,
    mac: Mac,
    msi: bool,
    rx: IrqMutex<Ring>,
    tx: IrqMutex<Ring>,
}

impl Rtl8168 {
    fn r8(&self, o: usize) -> u8 {
        unsafe { read_volatile((self.base + o as u64) as *const u8) }
    }
    fn w8(&self, o: usize, v: u8) {
        unsafe { write_volatile((self.base + o as u64) as *mut u8, v) }
    }
    fn r16(&self, o: usize) -> u16 {
        unsafe { read_volatile((self.base + o as u64) as *const u16) }
    }
    fn w16(&self, o: usize, v: u16) {
        unsafe { write_volatile((self.base + o as u64) as *mut u16, v) }
    }
    fn r32(&self, o: usize) -> u32 {
        unsafe { read_volatile((self.base + o as u64) as *const u32) }
    }
    fn w32(&self, o: usize, v: u32) {
        unsafe { write_volatile((self.base + o as u64) as *mut u32, v) }
    }

    fn desc(ring: &Ring, i: usize) -> *mut Desc {
        (mm::phys_to_virt(ring.desc_phys) as *mut Desc).wrapping_add(i)
    }
}

impl NetDevice for Rtl8168 {
    fn mac(&self) -> Mac {
        self.mac
    }

    fn transmit(&self, data: &[u8]) -> KResult<()> {
        if data.len() > 1514 {
            return Err(EINVAL);
        }
        let mut tx = self.tx.lock();
        let i = tx.next;
        let d = Self::desc(&tx, i);
        if unsafe { read_volatile(d) }.opts1 & OWN != 0 {
            return Err(EAGAIN); // halka dolu
        }
        let len = data.len().max(60);
        unsafe {
            let dst = mm::phys_to_virt(tx.bufs[i]) as *mut u8;
            core::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            if data.len() < 60 {
                core::ptr::write_bytes(dst.add(data.len()), 0, 60 - data.len());
            }
            let eor = if i == N_TX - 1 { EOR } else { 0 };
            write_volatile(d, Desc { opts1: OWN | eor | FS | LS | len as u32, opts2: 0, addr: tx.bufs[i] });
        }
        tx.next = (i + 1) % N_TX;
        fence(Ordering::SeqCst);
        self.w8(TX_POLL, 1 << 6); // normal öncelikli kuyruğu tara
        Ok(())
    }

    fn link_up(&self) -> bool {
        self.r8(PHY_STATUS) & 0x02 != 0
    }

    fn driver(&self) -> &'static str {
        "rtl8168"
    }
}

fn rx_task(dev: Arc<Rtl8168>, iface: Arc<Interface>) {
    let mut buf = alloc::vec![0u8; BUF];
    loop {
        let ready = || {
            let rx = dev.rx.lock();
            unsafe { read_volatile(Rtl8168::desc(&rx, rx.next)) }.opts1 & OWN == 0
        };
        WQ.wait_until_timeout(ready, if dev.msi { 1_000_000_000 } else { 4_000_000 });
        loop {
            let got = {
                let mut rx = dev.rx.lock();
                let i = rx.next;
                let d = Rtl8168::desc(&rx, i);
                let desc = unsafe { read_volatile(d) };
                if desc.opts1 & OWN != 0 {
                    None
                } else {
                    // Uzunluk CRC'yi (4 bayt) içerir.
                    let n = ((desc.opts1 & 0x3FFF) as usize).saturating_sub(4).min(BUF);
                    let ok = desc.opts1 & RX_RES == 0 && desc.opts1 & (FS | LS) == (FS | LS);
                    if ok {
                        unsafe { core::ptr::copy_nonoverlapping(mm::phys_to_virt(rx.bufs[i]) as *const u8, buf.as_mut_ptr(), n) };
                    }
                    let eor = if i == N_RX - 1 { EOR } else { 0 };
                    unsafe { write_volatile(d, Desc { opts1: OWN | eor | BUF as u32, opts2: 0, addr: rx.bufs[i] }) };
                    rx.next = (i + 1) % N_RX;
                    Some(if ok { n } else { 0 })
                }
            };
            match got {
                Some(0) => {}
                Some(n) => iface.receive(&buf[..n]),
                None => break,
            }
        }
    }
}

fn supported(vendor: u16, device: u16) -> bool {
    matches!((vendor, device), (0x10EC, 0x8168 | 0x8161 | 0x8169 | 0x8136 | 0x8167) | (0x1186, 0x4300 | 0x4302) | (0x16EC, 0x0116))
}

/// TxConfig'teki XID: yonga sürümü (sorun bildirimi için)
fn chip_version(txcfg: u32) -> u32 {
    (txcfg >> 20) & 0x7CF
}

pub fn init() {
    for dev in crate::drivers::pci::devices() {
        if dev.class != 0x02 || !supported(dev.vendor, dev.device) {
            continue;
        }
        dev.enable();
        // MMIO: genellikle BAR2 (BAR0 G/Ç alanıdır); eski 8169'da BAR1.
        let Some((base, _)) = dev.map_bar(2).or_else(|| dev.map_bar(1)) else {
            warn!("rtl8168 {}: MMIO alanı bulunamadı", dev.addr);
            continue;
        };
        let base = base as u64;
        let (Some(rx_d), Some(tx_d)) = (frame::alloc_zeroed(), frame::alloc_zeroed()) else { continue };
        let alloc_bufs = || -> Option<[u64; 64]> {
            let mut b = [0u64; 64];
            for pair in b.chunks_mut(2) {
                let p = frame::alloc()?;
                pair[0] = p;
                pair[1] = p + BUF as u64;
            }
            Some(b)
        };
        let (Some(rxb), Some(txb)) = (alloc_bufs(), alloc_bufs()) else { continue };
        let mut nic = Rtl8168 {
            base,
            mac: [0; 6],
            msi: false,
            rx: IrqMutex::new(Ring { desc_phys: rx_d, bufs: rxb, next: 0 }),
            tx: IrqMutex::new(Ring { desc_phys: tx_d, bufs: txb, next: 0 }),
        };
        let version = chip_version(nic.r32(TX_CONFIG));

        // Kesmeleri kapat, sıfırla.
        nic.w16(INTR_MASK, 0);
        nic.w8(CHIP_CMD, CMD_RESET);
        let t = crate::time::uptime_ms();
        while nic.r8(CHIP_CMD) & CMD_RESET != 0 {
            if crate::time::uptime_ms() - t > 100 {
                break;
            }
            core::hint::spin_loop();
        }
        if nic.r8(CHIP_CMD) & CMD_RESET != 0 {
            warn!("rtl8168 {}: sıfırlama tamamlanmadı", dev.addr);
            continue;
        }
        for i in 0..6 {
            nic.mac[i] = nic.r8(IDR0 + i);
        }
        if nic.mac == [0; 6] || nic.mac == [0xFF; 6] {
            warn!("rtl8168 {}: geçerli MAC adresi yok", dev.addr);
            continue;
        }

        // Halkalar: alma tanımlayıcıları kartın, gönderme tanımlayıcıları bizim.
        {
            let rx = nic.rx.lock();
            for i in 0..N_RX {
                let eor = if i == N_RX - 1 { EOR } else { 0 };
                unsafe { write_volatile(Rtl8168::desc(&rx, i), Desc { opts1: OWN | eor | BUF as u32, opts2: 0, addr: rx.bufs[i] }) };
            }
            let tx = nic.tx.lock();
            for i in 0..N_TX {
                let eor = if i == N_TX - 1 { EOR } else { 0 };
                unsafe { write_volatile(Rtl8168::desc(&tx, i), Desc { opts1: eor, opts2: 0, addr: tx.bufs[i] }) };
            }
        }

        // Yapılandırma yazmaçlarının kilidini aç.
        nic.w8(CFG9346, 0xC0);
        nic.w16(CPLUS_CMD, nic.r16(CPLUS_CMD) | (1 << 3)); // PCI çoklu okuma/yazma
        nic.w16(RX_MAX_SIZE, BUF as u16);
        nic.w8(MAX_TX_SIZE, 0x3B);
        {
            let rx = nic.rx.lock();
            nic.w32(RX_DESC_LO, rx.desc_phys as u32);
            nic.w32(RX_DESC_HI, (rx.desc_phys >> 32) as u32);
            let tx = nic.tx.lock();
            nic.w32(TX_DESC_LO, tx.desc_phys as u32);
            nic.w32(TX_DESC_HI, (tx.desc_phys >> 32) as u32);
        }
        nic.w8(CHIP_CMD, CMD_RX_EN | CMD_TX_EN);
        // Gönderme: standart çerçeve arası boşluk, sınırsız DMA çoğuşması.
        nic.w32(TX_CONFIG, (3 << 24) | (7 << 8));
        // Alma: yayın + çoklu yayın + bize gelen; eşik yok, sınırsız DMA.
        nic.w32(RX_CONFIG, (7 << 13) | (7 << 8) | 0x0E);
        for i in 0..8 {
            nic.w8(MAR0 + i, 0xFF);
        }
        nic.w8(CFG9346, 0x00);

        nic.msi = crate::arch::interrupts::alloc_vector(irq).is_some_and(|v| dev.enable_msi(v));
        nic.w16(INTR_STATUS, 0xFFFF);
        if nic.msi {
            DEVS.lock().push(base);
            nic.w16(INTR_MASK, INTR_ALL);
        }
        info!(
            "{:<13}: {} sürüm {:#x}, MAC {}{}",
            "RTL8168",
            dev.addr,
            version,
            crate::net::fmt_mac(&nic.mac),
            if nic.msi { ", MSI" } else { ", yoklama" }
        );
        let nic = Arc::new(nic);
        let iface = crate::net::register(nic.clone());
        crate::task::spawn("rtl8168-rx", move || rx_task(nic, iface));
    }
}
