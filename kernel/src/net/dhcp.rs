//! DHCP istemcisi: açılışta arayüze adres, ağ maskesi, ağ geçidi ve DNS alır.

use alloc::sync::Arc;
use alloc::vec::Vec;

use log::{info, warn};

use super::udp::{self, UdpSock};
use super::{BROADCAST_IP, Interface, IpConfig, Ip, fmt_ip};
use crate::sync::WaitQueue;

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;

fn packet(iface: &Interface, xid: u32, kind: u8, requested: Option<(Ip, Ip)>) -> Vec<u8> {
    let mut p = alloc::vec![0u8; 240];
    p[0] = 1; // BOOTREQUEST
    p[1] = 1; // Ethernet
    p[2] = 6;
    p[4..8].copy_from_slice(&xid.to_be_bytes());
    p[10..12].copy_from_slice(&0x8000u16.to_be_bytes()); // yanıtı yayınla
    p[28..34].copy_from_slice(&iface.mac());
    p[236..240].copy_from_slice(&[99, 130, 83, 99]);
    p.extend_from_slice(&[53, 1, kind]);
    if let Some((ip, server)) = requested {
        p.extend_from_slice(&[50, 4]);
        p.extend_from_slice(&ip);
        p.extend_from_slice(&[54, 4]);
        p.extend_from_slice(&server);
    }
    p.extend_from_slice(&[12, 4, b'l', b'a', b'r', b'p']); // ana makine adı
    p.extend_from_slice(&[55, 4, 1, 3, 6, 51]); // istenen seçenekler
    p.push(255);
    p
}

struct Reply {
    kind: u8,
    yiaddr: Ip,
    server: Ip,
    mask: Ip,
    router: Ip,
    dns: Ip,
    lease: u32,
}

fn parse(p: &[u8], xid: u32) -> Option<Reply> {
    if p.len() < 240 || p[0] != 2 || u32::from_be_bytes(p[4..8].try_into().unwrap()) != xid || p[236..240] != [99, 130, 83, 99] {
        return None;
    }
    let mut r = Reply {
        kind: 0,
        yiaddr: p[16..20].try_into().unwrap(),
        server: [0; 4],
        mask: [255, 255, 255, 0],
        router: [0; 4],
        dns: [0; 4],
        lease: 0,
    };
    let mut i = 240;
    while i < p.len() {
        let code = p[i];
        if code == 255 {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        let len = *p.get(i + 1)? as usize;
        let v = p.get(i + 2..i + 2 + len)?;
        let ip4 = || -> Ip { if v.len() >= 4 { v[..4].try_into().unwrap() } else { [0; 4] } };
        match code {
            53 if len == 1 => r.kind = v[0],
            1 => r.mask = ip4(),
            3 => r.router = ip4(),
            6 => r.dns = ip4(),
            54 => r.server = ip4(),
            51 if len == 4 => r.lease = u32::from_be_bytes(v.try_into().unwrap()),
            _ => {}
        }
        i += 2 + len;
    }
    Some(r)
}

/// Belirli türde bir yanıt bekler (en çok `ms` milisaniye).
fn wait_reply(sock: &UdpSock, xid: u32, kinds: &[u8], ms: u64) -> Option<Reply> {
    let deadline = crate::time::uptime_ms() + ms;
    loop {
        let now = crate::time::uptime_ms();
        if now >= deadline {
            return None;
        }
        match sock.recv(false, Some(deadline - now)) {
            Ok((_, _, data)) => {
                if let Some(r) = parse(&data, xid)
                    && kinds.contains(&r.kind)
                {
                    return Some(r);
                }
            }
            Err(_) => return None,
        }
    }
}

/// Arayüzü DHCP ile yapılandırır (çekirdek görevi olarak çalışır).
pub fn run(iface: Arc<Interface>) {
    let Ok(sock) = UdpSock::bind(68, Arc::new(WaitQueue::new())) else {
        warn!("{}: DHCP portu kullanımda", iface.name);
        return;
    };
    // Bağlantının gelmesini biraz bekle.
    for _ in 0..20 {
        if iface.dev.link_up() {
            break;
        }
        crate::task::sleep_ns(250_000_000);
    }
    let generation = iface.generation.load(core::sync::atomic::Ordering::SeqCst);
    let xid = crate::fs::devfs::random_u64() as u32;
    for attempt in 0..4u64 {
        let send = |p: &[u8]| udp::send_raw(&iface, [0; 4], BROADCAST_IP, 68, 67, p);
        if send(&packet(&iface, xid, DISCOVER, None)).is_err() {
            break;
        }
        let Some(offer) = wait_reply(&sock, xid, &[OFFER], 2000 + attempt * 1000) else { continue };
        let _ = send(&packet(&iface, xid, REQUEST, Some((offer.yiaddr, offer.server))));
        let Some(ack) = wait_reply(&sock, xid, &[ACK, NAK], 3000) else { continue };
        if ack.kind == NAK {
            continue;
        }
        let cfg = IpConfig { ip: ack.yiaddr, mask: ack.mask, gateway: ack.router, dns: ack.dns };
        // Bu arada elle yapılandırıldıysa (ya da DHCP yeniden başlatıldıysa) dokunma
        {
            let mut g = iface.config.lock();
            if iface.generation.load(core::sync::atomic::Ordering::SeqCst) != generation {
                drop(g);
                info!("{}: DHCP yanıtı geldi ama arayüz yeniden yapılandırılmış; yok sayıldı", iface.name);
                return;
            }
            *g = cfg;
        }
        info!(
            "{}: DHCP ile adres alındı: {} / {}, ağ geçidi {}, DNS {} (kira {} sn)",
            iface.name,
            fmt_ip(&cfg.ip),
            fmt_ip(&cfg.mask),
            fmt_ip(&cfg.gateway),
            fmt_ip(&cfg.dns),
            ack.lease
        );
        // Ağ geçidinin adresini önceden öğren.
        if cfg.gateway != [0; 4] {
            super::arp::request(&iface, cfg.gateway);
        }
        return;
    }
    warn!("{}: DHCP yanıt vermedi; ağ yapılandırılmadı", iface.name);
}
