//! Ağ yığını: Ethernet, ARP, IPv4, IPv6 (komşu bulma, SLAAC), ICMP, UDP, TCP,
//! DHCP istemcisi ve DNS çözücü. TCP, UDP ve soketler iki IP sürümünü de aynı
//! adres türüyle ([`Addr`]) taşır.
//!
//! Sürücüler [`NetDevice`] uygular ve [`register`] ile bir [`Interface`] alır.
//! Gelen çerçeveler sürücünün alma görevinden [`Interface::receive`] ile verilir;
//! zamanlayıcıya bağlı işler (TCP yeniden gönderimi, ARP zaman aşımı) `net`
//! çekirdek görevinde yürür. Kullanıcı programları soket sistem çağrılarıyla
//! ([`socket::syscall`]) erişir.

pub mod arp;
pub mod checksum;
pub mod cubic;
pub mod dhcp;
pub mod dhcpwire;
pub mod frag;
pub mod dns;
pub mod dnswire;
pub mod icmp;
pub mod ip;
pub mod ip6;
pub mod ip6wire;
pub mod socket;
pub mod tcp;
pub mod tcpbuf;
pub mod tcpsack;
pub mod tcpwire;
pub mod udp;

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use log::info;

use crate::fs::KResult;
use crate::sync::IrqMutex;

pub use checksum::{checksum, transport_checksum};
pub use larp_abi::net::Addr;
use larp_abi::net::HostPort;
pub use socket::syscall;

pub type Mac = [u8; 6];
pub type Ip = [u8; 4];

pub const BROADCAST_MAC: Mac = [0xFF; 6];
pub const BROADCAST_IP: Ip = [255; 4];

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

/// Arayüzün IPv4 ayarları (DHCP ile doldurulur).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IpConfig {
    pub ip: Ip,
    pub mask: Ip,
    pub gateway: Ip,
    pub dns: Ip,
}

impl IpConfig {
    pub fn configured(&self) -> bool {
        self.ip != [0; 4]
    }

    /// Hedef aynı yerel ağda mı?
    pub fn on_link(&self, dst: Ip) -> bool {
        (0..4).all(|i| dst[i] & self.mask[i] == self.ip[i] & self.mask[i])
    }

    pub fn broadcast(&self) -> Ip {
        core::array::from_fn(|i| self.ip[i] | !self.mask[i])
    }
}

pub struct Interface {
    pub name: String,
    pub dev: Arc<dyn NetDevice>,
    pub config: IrqMutex<IpConfig>,
    pub v6: IrqMutex<ip6::State>,
    pub rx_packets: AtomicU64,
    pub tx_packets: AtomicU64,
    pub rx_bytes: AtomicU64,
    pub tx_bytes: AtomicU64,
    /// Her yapılandırma değişikliğinde artar; DHCP görevi yanıtı ancak
    /// başladığı kuşak hâlâ geçerliyse uygular (elle ayar DHCP'ye ezilmez).
    pub generation: AtomicU64,
    /// Adres DHCP ile mi alınıyor
    pub dhcp: AtomicBool,
}

impl Interface {
    pub fn mac(&self) -> Mac {
        self.dev.mac()
    }

    pub fn config(&self) -> IpConfig {
        *self.config.lock()
    }

    pub fn send(&self, frame: &[u8]) -> KResult<()> {
        self.tx_packets.fetch_add(1, Ordering::Relaxed);
        self.tx_bytes.fetch_add(frame.len() as u64, Ordering::Relaxed);
        self.dev.transmit(frame)
    }

    /// Ethernet çerçevesi kurup gönderir (en az 60 bayta doldurulur).
    pub fn send_eth(&self, dst: Mac, ethertype: u16, payload: &[u8]) -> KResult<()> {
        let mut f = Vec::with_capacity((14 + payload.len()).max(60));
        f.extend_from_slice(&dst);
        f.extend_from_slice(&self.mac());
        f.extend_from_slice(&ethertype.to_be_bytes());
        f.extend_from_slice(payload);
        if f.len() < 60 {
            f.resize(60, 0);
        }
        self.send(&f)
    }

    /// Sürücüden gelen çerçeve (görev bağlamında çağrılır).
    pub fn receive(self: &Arc<Self>, frame: &[u8]) {
        self.rx_packets.fetch_add(1, Ordering::Relaxed);
        self.rx_bytes.fetch_add(frame.len() as u64, Ordering::Relaxed);
        if frame.len() < 14 {
            return;
        }
        let src: Mac = frame[6..12].try_into().unwrap();
        match u16::from_be_bytes([frame[12], frame[13]]) {
            0x0806 => arp::handle(self, &frame[14..]),
            0x0800 => ip::handle(self, &frame[14..], src),
            0x86DD => ip6::handle(self, &frame[14..], src),
            _ => {}
        }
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
        "Ağ arayüzü   : {name} ({}) MAC {}, bağlantı {}",
        dev.driver(),
        fmt_mac(&m),
        if dev.link_up() { "var" } else { "yok" }
    );
    let iface = Arc::new(Interface {
        name,
        dev,
        config: IrqMutex::new(IpConfig::default()),
        v6: IrqMutex::new(ip6::State::new()),
        rx_packets: AtomicU64::new(0),
        tx_packets: AtomicU64::new(0),
        rx_bytes: AtomicU64::new(0),
        tx_bytes: AtomicU64::new(0),
        generation: AtomicU64::new(0),
        dhcp: AtomicBool::new(true),
    });
    list.push(iface.clone());
    iface
}

/// Hedefe giden yol: (arayüz, sonraki durak, kaynak adres).
pub fn route(dst: Ip) -> Option<(Arc<Interface>, Ip, Ip)> {
    let list = interfaces();
    // Önce doğrudan bağlı ağlar
    for i in &list {
        let c = i.config();
        if c.configured() && (c.on_link(dst) || dst == BROADCAST_IP || dst == c.broadcast()) {
            return Some((i.clone(), dst, c.ip));
        }
    }
    // Sonra varsayılan ağ geçidi
    for i in &list {
        let c = i.config();
        if c.configured() && c.gateway != [0; 4] {
            return Some((i.clone(), c.gateway, c.ip));
        }
    }
    None
}

/// Üst katmanların paket gönderme yolu: IP sürümünü adres belirler.
pub fn send(src: Addr, dst: Addr, proto: u8, payload: &[u8]) -> KResult<()> {
    match dst.as_v4() {
        Some(v4) => ip::send(v4, proto, payload),
        None => ip6::send(Some(src), dst, proto, payload),
    }
}

/// Bir hedefe giderken kullanılacak yerel adres
pub fn source_for(dst: Addr) -> Option<Addr> {
    match dst.as_v4() {
        Some(v4) => ip::source_for(v4).map(Addr::v4),
        None => ip6::source_for(&dst),
    }
}

/// Bir hedefe giden en büyük TCP bölümü
pub fn max_segment(dst: Addr) -> usize {
    if dst.is_v4() { tcpwire::MSS } else { ip6::path_mtu(&dst) - 60 }
}

/// Bu adres bizim mi?
pub fn is_local(ip: Ip) -> bool {
    interfaces().iter().any(|i| i.config().ip == ip)
}

pub fn fmt_ip(ip: &Ip) -> String {
    alloc::format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

pub fn fmt_mac(m: &Mac) -> String {
    alloc::format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
}

/// İnternet sağlama toplamı için 16 bitlik toplam (katlanmamış).
/// Ağ yığınını başlatır: zamanlayıcı görevi ve DHCP.
pub fn init() {
    crate::task::spawn("lo", ip::loopback_task);
    crate::task::spawn("net", || {
        loop {
            // 20 ms: gecikmeli ACK'ler ve yeniden gönderimler için yeterince sık
            crate::task::sleep_ns(20_000_000);
            let now = crate::time::uptime_ms();
            tcp::tick(now);
            arp::tick(now);
            ip::tick(now);
            ip6::tick(now);
        }
    });
    if !interfaces().is_empty() {
        crate::task::spawn("dhcp", dhcp::run);
    }
}

/// Arayüzü elle yapılandırır (`Some`) ya da DHCP'yi yeniden başlatır (`None`).
pub fn configure(index: usize, cfg: Option<IpConfig>) -> KResult<()> {
    let iface = interfaces().get(index).cloned().ok_or(larp_abi::errno::ENODEV)?;
    match cfg {
        Some(c) => {
            // Maske bitişik olmalı (255.255.255.0 gibi)
            let m = u32::from_be_bytes(c.mask);
            if m.leading_ones() + m.trailing_zeros() != 32 || c.ip == [0; 4] {
                return Err(larp_abi::errno::EINVAL);
            }
            {
                // Kuşak artışı ve atama aynı kilit altında: DHCP arada yazamaz
                let mut g = iface.config.lock();
                iface.generation.fetch_add(1, Ordering::SeqCst);
                iface.dhcp.store(false, Ordering::SeqCst);
                *g = c;
            }
            info!(
                "{}: elle yapılandırıldı: {} / {}, ağ geçidi {}, DNS {}",
                iface.name,
                fmt_ip(&c.ip),
                fmt_ip(&c.mask),
                fmt_ip(&c.gateway),
                fmt_ip(&c.dns)
            );
            if c.gateway != [0; 4] {
                arp::request(&iface, c.gateway);
            }
        }
        None => {
            {
                let mut g = iface.config.lock();
                iface.generation.fetch_add(1, Ordering::SeqCst);
                iface.dhcp.store(true, Ordering::SeqCst);
                *g = IpConfig::default();
            }
            info!("{}: DHCP yeniden başlatılıyor", iface.name);
        }
    }
    Ok(())
}

/// /proc/net: arayüzler, TCP bağlantıları, UDP portları.
pub fn describe() -> String {
    use core::fmt::Write;
    let mut s = String::new();
    for iface in interfaces().iter() {
        let c = *iface.config.lock();
        let _ = writeln!(s, "{} {} {} {}", iface.name, fmt_mac(&iface.mac()), fmt_ip(&c.ip), fmt_ip(&c.mask));
    }
    for (l, r, st) in tcp::list() {
        let _ = writeln!(s, "tcp {} {} {}", HostPort(l.0, l.1), HostPort(r.0, r.1), st.name());
    }
    for p in udp::ports() {
        let _ = writeln!(s, "udp [::]:{} [::]:0 -", p);
    }
    s
}
