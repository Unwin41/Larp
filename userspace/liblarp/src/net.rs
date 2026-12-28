//! Ağ: TCP/UDP/ICMP soketleri, ad çözümleme, arayüz bilgisi.

use crate::dil;
use alloc::string::String;
use alloc::vec::Vec;

pub use larp_abi::net::{Addr, Addr6, HostPort, NetInfo, SockAddr, parse_v4 as parse_ip};
use larp_abi::net::{RESOLVE_ALL, SOCK_ICMP, SOCK_TCP, SOCK_UDP};

use crate::fs::File;
use crate::{Result, sys};

/// IPv4 adresi (arayüz ayarları); soketler [`Addr`] kullanır.
pub type Ip = [u8; 4];

pub fn fmt_ip(ip: &Ip) -> String {
    alloc::format!("{}.{}.{}.{}", ip[0], ip[1], ip[2], ip[3])
}

pub fn fmt_mac(m: &[u8; 6]) -> String {
    alloc::format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
}

/// Ana makine adının adresleri (DNS), denenecek sırayla. IPv6 adresleri
/// yalnızca IPv6 ile internete çıkılabiliyorsa gelir.
pub fn resolve_all(name: &str) -> Result<Vec<Addr>> {
    resolve_with(name, 0)
}

/// Bütün A ve AAAA kayıtları
pub fn lookup(name: &str) -> Result<Vec<Addr>> {
    resolve_with(name, RESOLVE_ALL)
}

fn resolve_with(name: &str, flags: usize) -> Result<Vec<Addr>> {
    let mut out = [Addr::ANY; 8];
    let n = sys::call(sys::nr::RESOLVE, &[name.as_ptr() as usize, name.len(), out.as_mut_ptr() as usize, out.len(), flags])?;
    Ok(out[..n].to_vec())
}

/// Adın ilk adresi
pub fn resolve(name: &str) -> Result<Addr> {
    resolve_all(name)?.first().copied().ok_or(crate::Error(larp_abi::errno::ENOENT))
}

/// Ad çözümleme hatasının açıklaması.
pub fn resolve_error(e: crate::Error) -> &'static str {
    use larp_abi::errno::*;
    match e.code() {
        ENOENT => dil!("böyle bir ana makine yok", "no such host"),
        ETIMEDOUT => dil!("DNS sunucusu yanıt vermedi", "the DNS server did not respond"),
        ENETUNREACH => dil!("ağ bağlantısı yok", "no network connection"),
        _ => e.describe(),
    }
}

/// `n`. arayüze sabit IPv4 ayarı verir (yalnızca kök).
pub fn configure(n: usize, ip: Ip, netmask: Ip, gateway: Ip, dns: Ip) -> Result<()> {
    let c = larp_abi::net::NetConf { ip, netmask, gateway, dns };
    sys::call(sys::nr::NETCONF, &[n, 0, &c as *const _ as usize]).map(|_| ())
}

/// `n`. arayüzde DHCP'yi yeniden başlatır (yalnızca kök).
pub fn dhcp(n: usize) -> Result<()> {
    sys::call(sys::nr::NETCONF, &[n, 1, 0]).map(|_| ())
}

/// Önek uzunluğundan maske (24 → 255.255.255.0)
pub fn prefix_mask(bits: u32) -> Ip {
    let m = if bits == 0 { 0 } else { u32::MAX << (32 - bits.min(32)) };
    m.to_be_bytes()
}

/// Elle ağ ayarı: "eth0 dhcp" ya da "eth0 ADRES/ÖNEK [gw ADRES] [dns ADRES]"
/// (`ifconfig`, `/etc/ag` ve Ayarlar aynı biçimi kullanır).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IfaceConf {
    pub index: usize,
    /// `None`: DHCP; yoksa (adres, önek, ağ geçidi, DNS)
    pub fixed: Option<(Ip, u32, Ip, Ip)>,
}

impl IfaceConf {
    pub fn parse(words: &[&str]) -> core::result::Result<IfaceConf, alloc::string::String> {
        use alloc::format;
        let (Some(name), Some(what)) = (words.first(), words.get(1)) else {
            return Err(dil!("arayüz ve ayar gerekli", "interface and setting required").into());
        };
        let index = name.strip_prefix("eth").and_then(|x| x.parse().ok()).ok_or_else(|| dil!(format!("{name}: bilinmeyen arayüz" => "{name}: unknown interface")))?;
        if *what == "dhcp" {
            if words.len() > 2 {
                return Err(dil!(format!("bilinmeyen seçenek: {}" => "unknown option: {}", words[2])));
            }
            return Ok(IfaceConf { index, fixed: None });
        }
        let (addr, prefix) = what.split_once('/').unwrap_or((what, "24"));
        let ip = parse_ip(addr).ok_or_else(|| dil!(format!("{addr}: geçersiz adres" => "{addr}: invalid address")))?;
        let bits: u32 = prefix.parse().ok().filter(|b| (1..=32).contains(b)).ok_or_else(|| dil!(format!("/{prefix}: geçersiz önek" => "/{prefix}: invalid prefix")))?;
        let (mut gw, mut dns) = ([0u8; 4], [0u8; 4]);
        for pair in words[2..].chunks(2) {
            let v = pair.get(1).and_then(|v| parse_ip(v)).ok_or_else(|| dil!(format!("{}: adres bekleniyordu" => "{}: address expected", pair[0])))?;
            match pair[0] {
                "gw" | "ag-gecidi" => gw = v,
                "dns" => dns = v,
                o => return Err(dil!(format!("bilinmeyen seçenek: {o}" => "unknown option: {o}"))),
            }
        }
        Ok(IfaceConf { index, fixed: Some((ip, bits, gw, dns)) })
    }

    /// Ayarı çekirdeğe uygular (yalnızca kök).
    pub fn apply(&self) -> Result<()> {
        match self.fixed {
            None => dhcp(self.index),
            Some((ip, bits, gw, dns)) => configure(self.index, ip, prefix_mask(bits), gw, dns),
        }
    }
}

impl core::fmt::Display for IfaceConf {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "eth{}", self.index)?;
        let Some((ip, bits, gw, dns)) = self.fixed else { return f.write_str(" dhcp") };
        write!(f, " {}/{bits}", fmt_ip(&ip))?;
        for (k, v) in [("gw", gw), ("dns", dns)] {
            if v != [0; 4] {
                write!(f, " {k} {}", fmt_ip(&v))?;
            }
        }
        Ok(())
    }
}

/// `n`. ağ arayüzünün bilgisi.
pub fn interface(n: usize) -> Result<NetInfo> {
    let mut info = NetInfo::default();
    sys::call(sys::nr::NETINFO, &[n, &mut info as *mut _ as usize])?;
    Ok(info)
}

fn socket(kind: usize) -> Result<File> {
    sys::call(sys::nr::SOCKET, &[kind]).map(File::from_fd)
}

fn addr(ip: Addr, port: u16) -> SockAddr {
    SockAddr { ip, port, _pad: 0 }
}

/// TCP bağlantısı.
pub struct TcpStream {
    file: File,
}

impl TcpStream {
    /// `host` bir ad ya da adres olabilir; birden çok adresi varsa bağlanan
    /// bulunana dek sırayla denenir.
    pub fn connect(host: &str, port: u16) -> Result<TcpStream> {
        Self::connect_any(&resolve_all(host)?, port)
    }

    /// Adresleri sırayla dener. Başka seçenek varken yanıtsız kalan adreste
    /// uzun beklenmez.
    pub fn connect_any(ips: &[Addr], port: u16) -> Result<TcpStream> {
        let mut err = crate::Error(larp_abi::errno::ENOENT);
        for (i, ip) in ips.iter().enumerate() {
            match Self::connect_timeout(*ip, port, if i + 1 < ips.len() { 2000 } else { 0 }) {
                Err(e) if e.code() != larp_abi::errno::EINTR => err = e,
                r => return r,
            }
        }
        Err(err)
    }

    pub fn connect_ip(ip: Addr, port: u16) -> Result<TcpStream> {
        Self::connect_timeout(ip, port, 0)
    }

    /// `timeout_ms` = 0: çekirdeğin süresi
    fn connect_timeout(ip: Addr, port: u16, timeout_ms: usize) -> Result<TcpStream> {
        let file = socket(SOCK_TCP)?;
        let a = addr(ip, port);
        sys::call(sys::nr::CONNECT, &[file.fd(), &a as *const _ as usize, timeout_ms])?;
        Ok(TcpStream { file })
    }

    pub fn fd(&self) -> usize {
        self.file.fd()
    }

    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        self.file.read(buf)
    }

    pub fn write_all(&self, buf: &[u8]) -> Result<()> {
        self.file.write_all(buf)
    }

    /// Beklemeden sığdığı kadarını gönderir; yer yoksa `EAGAIN`.
    pub fn try_write(&self, buf: &[u8]) -> Result<usize> {
        sys::call(sys::nr::SENDTO, &[self.file.fd(), buf.as_ptr() as usize, buf.len(), 1])
    }

    /// Devralınmış tanımlayıcıdan (başka bir sürecin açtığı bağlantı)
    pub fn from_fd(fd: usize) -> TcpStream {
        TcpStream { file: File::from_fd(fd) }
    }

    pub fn read_to_end(&self) -> Result<Vec<u8>> {
        self.file.read_to_end()
    }

    /// Gönderme yönünü kapatır (karşı taraf dosya sonu görür).
    pub fn shutdown(&self) -> Result<()> {
        sys::call(sys::nr::SHUTDOWN, &[self.file.fd()]).map(|_| ())
    }
}

/// Dinleyen TCP soketi.
pub struct TcpListener {
    file: File,
}

impl TcpListener {
    pub fn bind(port: u16) -> Result<TcpListener> {
        let file = socket(SOCK_TCP)?;
        let a = addr(Addr::ANY, port);
        sys::call(sys::nr::BIND, &[file.fd(), &a as *const _ as usize])?;
        sys::call(sys::nr::LISTEN, &[file.fd(), 16])?;
        Ok(TcpListener { file })
    }

    pub fn fd(&self) -> usize {
        self.file.fd()
    }

    /// Bir bağlantı bekler; (bağlantı, uzak adres).
    pub fn accept(&self) -> Result<(TcpStream, SockAddr)> {
        let mut a = SockAddr::default();
        let fd = sys::call(sys::nr::ACCEPT, &[self.file.fd(), &mut a as *mut _ as usize])?;
        Ok((TcpStream { file: File::from_fd(fd) }, a))
    }
}

/// UDP soketi.
pub struct UdpSocket {
    file: File,
}

impl UdpSocket {
    /// `port` = 0: geçici port.
    pub fn bind(port: u16) -> Result<UdpSocket> {
        let file = socket(SOCK_UDP)?;
        if port != 0 {
            let a = addr(Addr::ANY, port);
            sys::call(sys::nr::BIND, &[file.fd(), &a as *const _ as usize])?;
        }
        Ok(UdpSocket { file })
    }

    pub fn fd(&self) -> usize {
        self.file.fd()
    }

    /// Sahipliği bırakır (C kütüphanesi ham tanımlayıcıyla çalışır).
    pub fn into_fd(self) -> usize {
        let fd = self.file.fd();
        core::mem::forget(self);
        fd
    }

    /// [`UdpSocket::into_fd`] ile bırakılmış tanımlayıcıyı geri alır.
    pub fn from_fd(fd: usize) -> UdpSocket {
        UdpSocket { file: File::from_fd(fd) }
    }

    pub fn send_to(&self, data: &[u8], ip: impl Into<Addr>, port: u16) -> Result<usize> {
        let a = addr(ip.into(), port);
        sys::call(sys::nr::SENDTO, &[self.file.fd(), data.as_ptr() as usize, data.len(), &a as *const _ as usize])
    }

    /// Datagram bekler (`timeout_ms` = None: süresiz).
    pub fn recv_from(&self, buf: &mut [u8], timeout_ms: Option<u64>) -> Result<(usize, SockAddr)> {
        let mut a = SockAddr::default();
        let t = timeout_ms.map(|t| t.max(1) as usize).unwrap_or(usize::MAX);
        let n = sys::call(
            sys::nr::RECVFROM,
            &[self.file.fd(), buf.as_mut_ptr() as usize, buf.len(), &mut a as *mut _ as usize, t],
        )?;
        Ok((n, a))
    }
}

/// ICMP yankı soketi (ping).
pub struct IcmpSocket {
    file: File,
}

impl IcmpSocket {
    pub fn new() -> Result<IcmpSocket> {
        Ok(IcmpSocket { file: socket(SOCK_ICMP)? })
    }

    /// ICMP iletisi gönderir (kimlik ve sağlama toplamını çekirdek doldurur).
    pub fn send(&self, ip: Addr, msg: &[u8]) -> Result<usize> {
        let a = addr(ip, 0);
        sys::call(sys::nr::SENDTO, &[self.file.fd(), msg.as_ptr() as usize, msg.len(), &a as *const _ as usize])
    }

    pub fn recv(&self, buf: &mut [u8], timeout_ms: u64) -> Result<(usize, Addr)> {
        let mut a = SockAddr::default();
        let n = sys::call(
            sys::nr::RECVFROM,
            &[self.file.fd(), buf.as_mut_ptr() as usize, buf.len(), &mut a as *mut _ as usize, timeout_ms.max(1) as usize],
        )?;
        Ok((n, a.ip))
    }
}

impl crate::http::Io for TcpStream {
    fn read(&mut self, buf: &mut [u8]) -> core::result::Result<usize, ()> {
        TcpStream::read(self, buf).map_err(|_| ())
    }
    fn write_all(&mut self, data: &[u8]) -> core::result::Result<(), ()> {
        TcpStream::write_all(self, data).map_err(|_| ())
    }
}
