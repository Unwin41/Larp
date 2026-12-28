//! DHCP istemcisi: bütün arayüzlere adres, ağ maskesi, ağ geçidi ve DNS alır,
//! kirayı yeniler. Tek görevde ve tek soketle çalışır; ileti biçimi ve
//! durumlar `dhcpwire` modülündedir.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use log::{info, warn};

use super::dhcpwire::{self as wire, Client, Message};
use super::udp::{self, UdpSock};
use super::{BROADCAST_IP, Interface, IpConfig, fmt_ip};
use crate::sync::WaitQueue;

struct Port {
    iface: Arc<Interface>,
    client: Client,
    /// Arayüz elle yapılandırılınca ya da DHCP'ye dönünce değişir.
    generation: u64,
    link: bool,
}

fn now() -> u64 {
    crate::time::uptime_ms()
}

impl Port {
    fn new(iface: Arc<Interface>) -> Port {
        let generation = iface.generation.load(Ordering::SeqCst);
        Port { iface, client: fresh(), generation, link: false }
    }

    /// Ayarı arayüze yazar. Bu arada elle yapılandırıldıysa dokunmaz.
    fn apply(&self, cfg: IpConfig) -> bool {
        let mut g = self.iface.config.lock();
        let ours = self.iface.generation.load(Ordering::SeqCst) == self.generation;
        if ours {
            *g = cfg;
        }
        ours
    }

    fn poll(&mut self) {
        let generation = self.iface.generation.load(Ordering::SeqCst);
        if generation != self.generation {
            self.generation = generation;
            self.client = fresh();
        }
        let link = self.iface.dev.link_up();
        if link && !self.link && self.client.lease.is_some() {
            // Kablo yeniden takıldı: başka bir ağ olabilir. Eski adres yeni
            // yanıt gelene dek kalır.
            self.client = fresh();
        }
        self.link = link;
        if !link || !self.iface.dhcp.load(Ordering::SeqCst) {
            return;
        }
        let had = self.client.lease.is_some();
        let msg = self.client.poll(now());
        if had && self.client.lease.is_none() {
            warn!("{}: DHCP kirası doldu, adres bırakıldı", self.iface.name);
            self.apply(IpConfig::default());
        }
        if msg.is_some() && self.client.tries() == 5 {
            warn!("{}: DHCP yanıt vermedi; sorulmaya devam edilecek", self.iface.name);
        }
        if let Some(m) = msg {
            let p = wire::packet(self.iface.mac(), self.client.xid, &m);
            let (src, dst) = match m {
                Message::Renew { ip, server } => (ip, server.unwrap_or(BROADCAST_IP)),
                _ => ([0; 4], BROADCAST_IP),
            };
            let _ = udp::send_raw(&self.iface, src, dst, 68, 67, &p);
        }
    }

    fn reply(&mut self, data: &[u8]) {
        let Some(r) = wire::parse(data, self.client.xid) else { return };
        let old = self.client.lease;
        if !self.client.reply(&r, now()) {
            if old.is_some() && self.client.lease.is_none() {
                self.apply(IpConfig::default());
            }
            return;
        }
        let Some(l) = self.client.lease else { return };
        let cfg = IpConfig { ip: l.ip, mask: l.mask, gateway: l.router, dns: l.dns };
        if !self.apply(cfg) {
            info!("{}: DHCP yanıtı geldi ama arayüz yeniden yapılandırılmış; yok sayıldı", self.iface.name);
            return;
        }
        if old.is_some_and(|o| o.ip == l.ip) {
            return; // yalnızca uzatıldı
        }
        info!(
            "{}: DHCP ile adres alındı: {} / {}, ağ geçidi {}, DNS {} (kira {} sn)",
            self.iface.name,
            fmt_ip(&cfg.ip),
            fmt_ip(&cfg.mask),
            fmt_ip(&cfg.gateway),
            fmt_ip(&cfg.dns),
            l.seconds
        );
        // Ağ geçidinin adresini önceden öğren.
        if cfg.gateway != [0; 4] {
            super::arp::request(&self.iface, cfg.gateway);
        }
    }
}

fn fresh() -> Client {
    Client::new(crate::fs::devfs::random_u64() as u32, now())
}

/// DHCP görevi
pub fn run() {
    let Ok(sock) = UdpSock::bind(68, Arc::new(WaitQueue::new())) else {
        warn!("DHCP portu kullanımda");
        return;
    };
    let mut ports: Vec<Port> = super::interfaces().into_iter().map(Port::new).collect();
    loop {
        for p in ports.iter_mut() {
            p.poll();
        }
        if let Ok((_, 67, data)) = sock.recv(false, Some(250)) {
            for p in ports.iter_mut() {
                p.reply(&data);
            }
        }
    }
}
