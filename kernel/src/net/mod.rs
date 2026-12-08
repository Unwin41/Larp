//! Ağ katmanı: ağ arayüzleri ve paket alma/gönderme.
//!
//! Sürücüler [`NetDevice`] uygular ve [`register`] ile bir [`Interface`] alır.
//! Gelen çerçeveler sürücünün alma görevinden [`Interface::receive`] ile verilir.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use larp_abi::errno::ENOSYS;
use log::info;

use crate::fs::KResult;
use crate::proc::Process;
use crate::sync::IrqMutex;

pub type Mac = [u8; 6];

/// Ağ kartı sürücüsünün arayüzü.
pub trait NetDevice: Send + Sync {
    fn mac(&self) -> Mac;
    /// Bir Ethernet çerçevesi gönderir (FCS hariç).
    fn transmit(&self, frame: &[u8]) -> KResult<()>;
    fn link_up(&self) -> bool {
        true
    }
    fn driver(&self) -> &'static str;
}

pub struct Interface {
    pub name: String,
    pub dev: Arc<dyn NetDevice>,
    pub rx_packets: AtomicU64,
    pub tx_packets: AtomicU64,
    pub rx_bytes: AtomicU64,
    pub tx_bytes: AtomicU64,
}

impl Interface {
    pub fn mac(&self) -> Mac {
        self.dev.mac()
    }

    pub fn send(&self, frame: &[u8]) -> KResult<()> {
        self.tx_packets.fetch_add(1, Ordering::Relaxed);
        self.tx_bytes
            .fetch_add(frame.len() as u64, Ordering::Relaxed);
        self.dev.transmit(frame)
    }

    /// Sürücüden gelen çerçeve (görev bağlamında çağrılır).
    pub fn receive(self: &Arc<Self>, frame: &[u8]) {
        self.rx_packets.fetch_add(1, Ordering::Relaxed);
        self.rx_bytes
            .fetch_add(frame.len() as u64, Ordering::Relaxed);
        handle_frame(self, frame);
    }
}

static IFACES: IrqMutex<Vec<Arc<Interface>>> = IrqMutex::new(Vec::new());

pub fn interfaces() -> Vec<Arc<Interface>> {
    IFACES.lock().clone()
}

pub fn register(dev: Arc<dyn NetDevice>) -> Arc<Interface> {
    let mut list = IFACES.lock();
    let name = alloc::format!("eth{}", list.len());
    let m = dev.mac();
    info!(
        "Ağ arayüzü   : {name} ({}) MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, bağlantı {}",
        dev.driver(),
        m[0],
        m[1],
        m[2],
        m[3],
        m[4],
        m[5],
        if dev.link_up() { "var" } else { "yok" }
    );
    let iface = Arc::new(Interface {
        name,
        dev,
        rx_packets: AtomicU64::new(0),
        tx_packets: AtomicU64::new(0),
        rx_bytes: AtomicU64::new(0),
        tx_bytes: AtomicU64::new(0),
    });
    list.push(iface.clone());
    iface
}

fn handle_frame(iface: &Arc<Interface>, frame: &[u8]) {
    if frame.len() < 14 {
        return;
    }
    let ethertype = u16::from_be_bytes([frame[12], frame[13]]);
    if ethertype == 0x0806 && frame.len() >= 42 && u16::from_be_bytes([frame[20], frame[21]]) == 2 {
        let ip = &frame[28..32];
        let mac = &frame[22..28];
        log::debug!(
            "{}: ARP yanıtı {}.{}.{}.{} → {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            iface.name,
            ip[0],
            ip[1],
            ip[2],
            ip[3],
            mac[0],
            mac[1],
            mac[2],
            mac[3],
            mac[4],
            mac[5]
        );
    }
}

/// Bir ARP isteği gönderir (sürücü sınaması için).
pub fn send_arp_request(iface: &Interface, src_ip: [u8; 4], dst_ip: [u8; 4]) -> KResult<()> {
    let mac = iface.mac();
    let mut f = [0u8; 42];
    f[0..6].fill(0xFF);
    f[6..12].copy_from_slice(&mac);
    f[12..14].copy_from_slice(&0x0806u16.to_be_bytes());
    f[14..16].copy_from_slice(&1u16.to_be_bytes());
    f[16..18].copy_from_slice(&0x0800u16.to_be_bytes());
    f[18] = 6;
    f[19] = 4;
    f[20..22].copy_from_slice(&1u16.to_be_bytes());
    f[22..28].copy_from_slice(&mac);
    f[28..32].copy_from_slice(&src_ip);
    f[38..42].copy_from_slice(&dst_ip);
    iface.send(&f)
}

/// Ağ sistem çağrıları (Aşama 12).
pub fn syscall(_p: &Arc<Process>, _n: usize, _a: [usize; 6]) -> KResult<usize> {
    Err(ENOSYS)
}
