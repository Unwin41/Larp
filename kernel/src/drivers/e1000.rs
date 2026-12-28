//! Intel 8254x (e1000), 82574 (e1000e) ve yonga seti tümleşik (PCH:
//! 82579, I217, I218, I219) Gigabit Ethernet sürücüsü.
//!
//! PCH kartlarında PHY, başka bir işletim sistemi kapanırken "çok düşük güç"
//! (ULP) kipinde bırakılmış olabilir; açılışta LANPHYPC ile PHY'nin gücü
//! kapatılıp açılarak kipten çıkarılır, SMBus zorlaması kaldırılır.
//!
//! Klasik (legacy) alma/gönderme tanımlayıcıları kullanılır; iki model de
//! bunları destekler. Kesme olarak MSI kullanılır (e1000e); MSI yoksa alma
//! görevi kısa aralıklarla yoklar.

use alloc::sync::Arc;
use core::ptr::{read_volatile, write_volatile};

use larp_abi::errno::*;
use log::{info, warn};

use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::net::{Interface, Mac, NetDevice};
use crate::sync::{IrqMutex, WaitQueue};

const CTRL: usize = 0x0000;
const STATUS: usize = 0x0008;
const CTRL_EXT: usize = 0x0018;
const EERD: usize = 0x0014;
const ICR: usize = 0x00C0;
const IMS: usize = 0x00D0;
const IMC: usize = 0x00D8;
const RCTL: usize = 0x0100;
const TCTL: usize = 0x0400;
const TIPG: usize = 0x0410;
const RDBAL: usize = 0x2800;
const RDBAH: usize = 0x2804;
const RDLEN: usize = 0x2808;
const RDH: usize = 0x2810;
const RDT: usize = 0x2818;
const TDBAL: usize = 0x3800;
const TDBAH: usize = 0x3804;
const TDLEN: usize = 0x3808;
const TDH: usize = 0x3810;
const TDT: usize = 0x3818;
const MTA: usize = 0x5200;
const RAL: usize = 0x5400;
const RAH: usize = 0x5404;

const CTRL_SLU: u32 = 1 << 6;
const CTRL_RST: u32 = 1 << 26;
const RCTL_EN: u32 = 1 << 1;
/// Çoklu yayın çerçevelerinin hepsini al (IPv6 komşu bulma)
const RCTL_MPE: u32 = 1 << 4;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;
const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;

const N_RX: usize = 64;
const N_TX: usize = 64;
const BUF: usize = 2048;

static WQ: WaitQueue = WaitQueue::new();
static DEVS: IrqMutex<alloc::vec::Vec<u64>> = IrqMutex::new(alloc::vec::Vec::new());

fn irq(_: &mut crate::arch::interrupts::TrapFrame) {
    for &base in DEVS.lock().iter() {
        unsafe { read_volatile((base + ICR as u64) as *const u32) };
    }
    WQ.wake_all();
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RxDesc {
    addr: u64,
    len: u16,
    csum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TxDesc {
    addr: u64,
    len: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

struct Ring {
    desc_phys: u64,
    bufs: [u64; 64],
    next: usize,
}

pub struct E1000 {
    base: u64,
    mac: Mac,
    model: &'static str,
    pch: bool,
    msi: bool,
    rx: IrqMutex<Ring>,
    tx: IrqMutex<Ring>,
}

impl E1000 {
    fn r(&self, o: usize) -> u32 {
        unsafe { read_volatile((self.base + o as u64) as *const u32) }
    }
    fn w(&self, o: usize, v: u32) {
        unsafe { write_volatile((self.base + o as u64) as *mut u32, v) }
    }

    fn read_eeprom(&self, addr: u8) -> Option<u16> {
        // 8254x: başlat biti 0, tamam biti 4, adres 8. bitten itibaren.
        self.w(EERD, 1 | ((addr as u32) << 8));
        for _ in 0..10_000 {
            let v = self.r(EERD);
            if v & (1 << 4) != 0 {
                return Some((v >> 16) as u16);
            }
            core::hint::spin_loop();
        }
        None
    }

    fn rx_desc(&self, ring: &Ring, i: usize) -> *mut RxDesc {
        (mm::phys_to_virt(ring.desc_phys) as *mut RxDesc).wrapping_add(i)
    }

    fn tx_desc(&self, ring: &Ring, i: usize) -> *mut TxDesc {
        (mm::phys_to_virt(ring.desc_phys) as *mut TxDesc).wrapping_add(i)
    }
}

impl NetDevice for E1000 {
    fn mac(&self) -> Mac {
        self.mac
    }

    fn transmit(&self, data: &[u8]) -> KResult<()> {
        if data.len() > 1514 {
            return Err(EINVAL);
        }
        let mut tx = self.tx.lock();
        let i = tx.next;
        let d = self.tx_desc(&tx, i);
        let cur = unsafe { read_volatile(d) };
        // Yuva hâlâ gönderilmediyse (DD yok) halka dolu demektir.
        if cur.cmd != 0 && cur.status & 1 == 0 {
            return Err(EAGAIN);
        }
        let buf = tx.bufs[i];
        let mut frame = [0u8; 60];
        let payload: &[u8] = if data.len() < 60 {
            frame[..data.len()].copy_from_slice(data);
            &frame
        } else {
            data
        };
        unsafe {
            core::ptr::copy_nonoverlapping(
                payload.as_ptr(),
                mm::phys_to_virt(buf) as *mut u8,
                payload.len(),
            );
            write_volatile(
                d,
                TxDesc {
                    addr: buf,
                    len: payload.len() as u16,
                    cso: 0,
                    cmd: 0b1011,
                    status: 0,
                    css: 0,
                    special: 0,
                },
            );
        }
        tx.next = (i + 1) % N_TX;
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        self.w(TDT, tx.next as u32);
        Ok(())
    }

    fn link_up(&self) -> bool {
        self.r(STATUS) & 2 != 0
    }

    fn driver(&self) -> &'static str {
        self.model
    }
}

fn rx_task(dev: Arc<E1000>, iface: Arc<Interface>) {
    let mut buf = alloc::vec![0u8; BUF];
    loop {
        let ready = || {
            let rx = dev.rx.lock();
            unsafe { read_volatile(dev.rx_desc(&rx, rx.next)).status & 1 != 0 }
        };
        WQ.wait_until_timeout(ready, if dev.msi { 1_000_000_000 } else { 4_000_000 });
        loop {
            let got = {
                let mut rx = dev.rx.lock();
                let i = rx.next;
                let d = dev.rx_desc(&rx, i);
                let desc = unsafe { read_volatile(d) };
                if desc.status & 1 == 0 {
                    None
                } else {
                    let n = (desc.len as usize).min(BUF);
                    let ok = desc.status & 2 != 0 && desc.errors == 0; // EOP, hatasız
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            mm::phys_to_virt(rx.bufs[i]) as *const u8,
                            buf.as_mut_ptr(),
                            n,
                        );
                        write_volatile(
                            d,
                            RxDesc {
                                addr: rx.bufs[i],
                                len: 0,
                                csum: 0,
                                status: 0,
                                errors: 0,
                                special: 0,
                            },
                        );
                    }
                    rx.next = (i + 1) % N_RX;
                    dev.w(RDT, i as u32);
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

/// (model adı, PCH ailesinden mi)
fn model_name(id: u16) -> Option<(&'static str, bool)> {
    Some(match id {
        0x100E | 0x100F | 0x1004 | 0x1015 | 0x1019 | 0x101E | 0x1026 | 0x1075 | 0x107C => ("e1000", false),
        0x10D3 | 0x10F6 | 0x150C => ("e1000e (82574)", false),
        0x1502 | 0x1503 => ("e1000e (82579)", true),
        0x153A | 0x153B => ("e1000e (I217)", true),
        0x155A | 0x1559 | 0x15A0..=0x15A3 => ("e1000e (I218)", true),
        0x156F | 0x1570 | 0x15B7..=0x15BE | 0x15D6..=0x15D8 | 0x15DF..=0x15E3 | 0x15F4..=0x15FC | 0x0D4C..=0x0D55
        | 0x0DC5..=0x0DC8 | 0x1A1C..=0x1A1F | 0x550A..=0x5511 | 0x57A0 | 0x57A1 | 0x57B3..=0x57BA => ("e1000e (I219)", true),
        _ => return None,
    })
}

/// PCH: PHY'yi ULP kipinden çıkarır (LANPHYPC ile güç döngüsü) ve MAC'in
/// SMBus zorlamasını kaldırır. Linux e1000e'deki `e1000_toggle_lanphypc_pch_lpt`
/// adımlarının sadeleştirilmiş biçimi.
fn pch_phy_wake(nic: &E1000) {
    const LANPHYPC_OVERRIDE: u32 = 1 << 16;
    const LANPHYPC_VALUE: u32 = 1 << 17;
    const EXT_LPCD: u32 = 1 << 2;
    const EXT_FORCE_SMBUS: u32 = 1 << 11;
    const EXT_DRV_LOAD: u32 = 1 << 28;
    let ctrl = nic.r(CTRL);
    nic.w(CTRL, (ctrl | LANPHYPC_OVERRIDE) & !LANPHYPC_VALUE);
    let _ = nic.r(STATUS);
    crate::time::busy_wait_ms(1);
    nic.w(CTRL, nic.r(CTRL) & !LANPHYPC_OVERRIDE);
    let _ = nic.r(STATUS);
    // PHY güç döngüsünün bitmesini bekle (LPCD), en çok ~50 ms.
    let t = crate::time::uptime_ms();
    while nic.r(CTRL_EXT) & EXT_LPCD == 0 && crate::time::uptime_ms() - t < 50 {
        core::hint::spin_loop();
    }
    crate::time::busy_wait_ms(30);
    // SMBus kipinden çık, sürücünün yüklendiğini yönetim motoruna bildir.
    nic.w(CTRL_EXT, (nic.r(CTRL_EXT) & !EXT_FORCE_SMBUS) | EXT_DRV_LOAD);
}

pub fn init() {
    for dev in crate::drivers::pci::devices() {
        if dev.vendor != 0x8086 || dev.class != 0x02 {
            continue;
        }
        let Some((model, pch)) = model_name(dev.device) else {
            continue;
        };
        dev.enable();
        let Some((base, _)) = dev.map_bar(0) else {
            continue;
        };
        let base = base as u64;
        let (Some(rx_d), Some(tx_d)) = (frame::alloc_zeroed(), frame::alloc_zeroed()) else {
            continue;
        };
        let alloc_bufs = || -> Option<[u64; 64]> {
            let mut b = [0u64; 64];
            for pair in b.chunks_mut(2) {
                let p = frame::alloc()?;
                pair[0] = p;
                pair[1] = p + BUF as u64;
            }
            Some(b)
        };
        let (Some(rxb), Some(txb)) = (alloc_bufs(), alloc_bufs()) else {
            continue;
        };
        let mut nic = E1000 {
            base,
            mac: [0; 6],
            model,
            pch,
            msi: false,
            rx: IrqMutex::new(Ring {
                desc_phys: rx_d,
                bufs: rxb,
                next: 0,
            }),
            tx: IrqMutex::new(Ring {
                desc_phys: tx_d,
                bufs: txb,
                next: 0,
            }),
        };

        // PCH'de MAC adresi sıfırlamadan önce okunmalı: EEPROM (EERD) yok,
        // adresi açılış yazılımı RAL/RAH'a yazar.
        let fw_ral = nic.r(RAL);
        let fw_rah = nic.r(RAH);
        if nic.pch {
            pch_phy_wake(&nic);
        }
        // Sıfırla ve kesmeleri kapat.
        nic.w(IMC, 0xFFFF_FFFF);
        nic.w(CTRL, nic.r(CTRL) | CTRL_RST);
        crate::time::busy_wait_ms(10);
        let t = crate::time::uptime_ms();
        while nic.r(CTRL) & CTRL_RST != 0 && crate::time::uptime_ms() - t < 100 {}
        nic.w(IMC, 0xFFFF_FFFF);
        let _ = nic.r(ICR);
        nic.w(CTRL, (nic.r(CTRL) | CTRL_SLU) & !(1 << 3) & !(1 << 31));

        // MAC adresi: önce RAL/RAH (açılış yazılımı doldurmuşsa), yoksa EEPROM.
        let (ral, rah) = if nic.r(RAH) & (1 << 31) != 0 { (nic.r(RAL), nic.r(RAH)) } else { (fw_ral, fw_rah) };
        if rah & (1 << 31) != 0 && ral != 0 {
            nic.mac = [
                ral as u8,
                (ral >> 8) as u8,
                (ral >> 16) as u8,
                (ral >> 24) as u8,
                rah as u8,
                (rah >> 8) as u8,
            ];
            nic.w(RAL, ral);
            nic.w(RAH, rah | (1 << 31));
        } else if !nic.pch && let (Some(a), Some(b), Some(c)) =
            (nic.read_eeprom(0), nic.read_eeprom(1), nic.read_eeprom(2))
        {
            nic.mac = [
                a as u8,
                (a >> 8) as u8,
                b as u8,
                (b >> 8) as u8,
                c as u8,
                (c >> 8) as u8,
            ];
            let m = nic.mac;
            nic.w(RAL, u32::from_le_bytes([m[0], m[1], m[2], m[3]]));
            nic.w(RAH, u16::from_le_bytes([m[4], m[5]]) as u32 | (1 << 31));
        } else {
            warn!("{model} {}: MAC adresi okunamadı", dev.addr);
            continue;
        }
        for i in 0..128 {
            nic.w(MTA + i * 4, 0);
        }

        // Alma halkası
        {
            let rx = nic.rx.lock();
            for i in 0..N_RX {
                unsafe {
                    write_volatile(
                        nic.rx_desc(&rx, i),
                        RxDesc {
                            addr: rx.bufs[i],
                            len: 0,
                            csum: 0,
                            status: 0,
                            errors: 0,
                            special: 0,
                        },
                    )
                };
            }
            nic.w(RDBAL, rx.desc_phys as u32);
            nic.w(RDBAH, (rx.desc_phys >> 32) as u32);
        }
        nic.w(RDLEN, (N_RX * 16) as u32);
        nic.w(RDH, 0);
        nic.w(RDT, (N_RX - 1) as u32);
        nic.w(RCTL, RCTL_EN | RCTL_MPE | RCTL_BAM | RCTL_SECRC); // 2048 B arabellek

        // Gönderme halkası
        {
            let tx = nic.tx.lock();
            nic.w(TDBAL, tx.desc_phys as u32);
            nic.w(TDBAH, (tx.desc_phys >> 32) as u32);
        }
        nic.w(TDLEN, (N_TX * 16) as u32);
        nic.w(TDH, 0);
        nic.w(TDT, 0);
        nic.w(TCTL, TCTL_EN | TCTL_PSP | (0x0F << 4) | (0x40 << 12));
        nic.w(TIPG, 0x0060_200A);

        nic.msi = crate::arch::interrupts::alloc_vector(irq).is_some_and(|v| dev.enable_msi(v));
        if nic.msi {
            DEVS.lock().push(base);
            nic.w(IMS, (1 << 7) | (1 << 4) | (1 << 2) | (1 << 6)); // RXT0, RXDMT0, LSC, RXO
        }
        info!(
            "{:<13}: {}{}",
            model,
            dev.addr,
            if nic.msi { ", MSI" } else { ", yoklama" }
        );
        let nic = Arc::new(nic);
        let iface = crate::net::register(nic.clone());
        crate::task::spawn("e1000-rx", move || rx_task(nic, iface));
    }
}
