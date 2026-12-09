//! virtio-net ağ kartı sürücüsü.

use alloc::sync::Arc;
use alloc::vec::Vec;

use larp_abi::errno::*;
use log::warn;

use super::{Buf, DEV_NET, Transport, Virtqueue};
use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::net::{Interface, Mac, NetDevice};
use crate::sync::{IrqMutex, WaitQueue};

const F_MAC: u64 = 1 << 5;
const F_STATUS: u64 = 1 << 16;

/// virtio_net_hdr (VERSION_1 ile num_buffers dahil 12 bayt)
const HDR: usize = 12;
const RX_BUF: usize = 2048;
const RX_COUNT: usize = 64;
const TX_COUNT: usize = 32;

static WQ: WaitQueue = WaitQueue::new();

fn irq(_: &mut crate::arch::interrupts::TrapFrame) {
    WQ.wake_all();
}

struct Rx {
    q: Virtqueue,
    /// Tanımlayıcı indeksi → arabelleğin fiziksel adresi
    bufs: Vec<u64>,
}

struct Tx {
    q: Virtqueue,
    /// Gönderim yuvaları (her biri bir sayfa)
    slots: Vec<u64>,
    /// Tanımlayıcı indeksi → yuva
    in_flight: Vec<Option<usize>>,
    free_slots: Vec<usize>,
}

pub struct VirtioNet {
    t: Transport,
    mac: Mac,
    has_status: bool,
    rx: IrqMutex<Rx>,
    tx: IrqMutex<Tx>,
}

impl VirtioNet {
    fn refill(rx: &mut Rx) {
        while rx.q.free_count() > 0 {
            let phys = match frame::alloc() {
                Some(p) => p,
                None => break,
            };
            let Some(id) = rx.q.push(&[Buf {
                phys,
                len: RX_BUF as u32,
                device_writes: true,
            }]) else {
                unsafe { frame::free(phys) };
                break;
            };
            if rx.bufs.len() <= id as usize {
                rx.bufs.resize(id as usize + 1, 0);
            }
            rx.bufs[id as usize] = phys;
        }
        rx.q.notify();
    }

    fn reclaim_tx(tx: &mut Tx) {
        while let Some((id, _)) = tx.q.pop_used() {
            if let Some(slot) = tx.in_flight.get_mut(id as usize).and_then(Option::take) {
                tx.free_slots.push(slot);
            }
        }
    }
}

impl NetDevice for VirtioNet {
    fn mac(&self) -> Mac {
        self.mac
    }

    fn transmit(&self, frame_data: &[u8]) -> KResult<()> {
        if frame_data.len() > 1514 {
            return Err(EINVAL);
        }
        let mut tx = self.tx.lock();
        Self::reclaim_tx(&mut tx);
        let slot = tx.free_slots.pop().ok_or(EAGAIN)?;
        let phys = tx.slots[slot];
        let virt = mm::phys_to_virt(phys) as *mut u8;
        unsafe {
            core::ptr::write_bytes(virt, 0, HDR);
            core::ptr::copy_nonoverlapping(frame_data.as_ptr(), virt.add(HDR), frame_data.len());
        }
        let Some(id) = tx.q.push(&[Buf {
            phys,
            len: (HDR + frame_data.len()) as u32,
            device_writes: false,
        }]) else {
            tx.free_slots.push(slot);
            return Err(EAGAIN);
        };
        if tx.in_flight.len() <= id as usize {
            tx.in_flight.resize(id as usize + 1, None);
        }
        tx.in_flight[id as usize] = Some(slot);
        tx.q.notify();
        Ok(())
    }

    fn link_up(&self) -> bool {
        !self.has_status || self.t.config16(6) & 1 != 0
    }

    fn driver(&self) -> &'static str {
        "virtio-net"
    }
}

/// Alma görevi: kullanılmış arabellekleri yığına verir ve yenilerini kuyruğa koyar.
fn rx_task(dev: Arc<VirtioNet>, iface: Arc<Interface>) {
    let mut frame_buf = alloc::vec![0u8; RX_BUF];
    loop {
        WQ.wait_until_timeout(
            || dev.rx.lock().q.has_used(),
            if dev.t.msix { 1_000_000_000 } else { 4_000_000 },
        );
        loop {
            let got = {
                let mut rx = dev.rx.lock();
                match rx.q.pop_used() {
                    Some((id, len)) => {
                        let phys = rx.bufs[id as usize];
                        let len = (len as usize).min(RX_BUF);
                        let n = len.saturating_sub(HDR);
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                (mm::phys_to_virt(phys) as *const u8).add(HDR),
                                frame_buf.as_mut_ptr(),
                                n,
                            )
                        };
                        unsafe { frame::free(phys) };
                        Some(n)
                    }
                    None => None,
                }
            };
            match got {
                Some(n) => iface.receive(&frame_buf[..n]),
                None => break,
            }
        }
        VirtioNet::refill(&mut dev.rx.lock());
        VirtioNet::reclaim_tx(&mut dev.tx.lock());
    }
}

pub fn init() {
    for dev in crate::drivers::pci::devices() {
        if super::device_type(dev) != Some(DEV_NET) {
            continue;
        }
        let Some(mut t) = Transport::new(*dev) else {
            continue;
        };
        let Some(features) = t.begin_init(F_MAC | F_STATUS) else {
            warn!("virtio-net {}: özellik anlaşması başarısız", dev.addr);
            continue;
        };
        t.setup_interrupt(irq);
        let (Some(rxq), Some(txq)) = (
            t.setup_queue(0, RX_COUNT as u16),
            t.setup_queue(1, TX_COUNT as u16),
        ) else {
            continue;
        };
        let mut mac = [0u8; 6];
        if features & F_MAC != 0 {
            for (i, b) in mac.iter_mut().enumerate() {
                *b = t.config8(i);
            }
        } else {
            mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
        }
        let tx_n = txq.size() as usize;
        let slots: Vec<u64> = (0..tx_n).filter_map(|_| frame::alloc()).collect();
        let net = Arc::new(VirtioNet {
            mac,
            has_status: features & F_STATUS != 0,
            rx: IrqMutex::new(Rx {
                q: rxq,
                bufs: Vec::new(),
            }),
            tx: IrqMutex::new(Tx {
                q: txq,
                free_slots: (0..slots.len()).collect(),
                slots,
                in_flight: Vec::new(),
            }),
            t,
        });
        VirtioNet::refill(&mut net.rx.lock());
        net.t.finish_init();
        let iface = crate::net::register(net.clone());
        crate::task::spawn("virtio-net", move || rx_task(net, iface));
    }
}
