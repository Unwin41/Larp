//! IPv4: paket kurma, doğrulama ve üst katmanlara dağıtma.
//! Parçalanmış paketler desteklenmez (gönderirken DF bayrağı kullanılır).

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};

use larp_abi::errno::*;

use super::{Interface, Ip, Mac, arp, checksum};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

pub const ICMP: u8 = 1;
pub const TCP: u8 = 6;
pub const UDP: u8 = 17;

static NEXT_ID: AtomicU16 = AtomicU16::new(1);

fn build(src: Ip, dst: Ip, proto: u8, payload: &[u8], ttl: u8) -> Vec<u8> {
    let total = 20 + payload.len();
    let mut p = Vec::with_capacity(total);
    p.extend_from_slice(&[0x45, 0]);
    p.extend_from_slice(&(total as u16).to_be_bytes());
    p.extend_from_slice(&NEXT_ID.fetch_add(1, Ordering::Relaxed).to_be_bytes());
    p.extend_from_slice(&0x4000u16.to_be_bytes()); // DF
    p.push(ttl);
    p.push(proto);
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(&src);
    p.extend_from_slice(&dst);
    let c = checksum(&p[..20]);
    p[10..12].copy_from_slice(&c.to_be_bytes());
    p.extend_from_slice(payload);
    p
}

/// Bir IP paketi gönderir; kaynak adres ve arayüz yönlendirmeyle seçilir.
pub fn send(dst: Ip, proto: u8, payload: &[u8]) -> KResult<()> {
    if payload.len() > 1480 {
        return Err(EINVAL);
    }
    if dst[0] == 127 || super::is_local(dst) {
        // Yerel döngü: kendi adresimize giden paketler ayrı bir görevde işlenir
        // (gönderen kilit tutuyor olabilir).
        let p = build(dst, dst, proto, payload, 64);
        let mut q = LOOPBACK.lock();
        if q.len() < 256 {
            q.push_back(p);
        }
        drop(q);
        LOOP_WQ.wake_all();
        return Ok(());
    }
    let (iface, hop, src) = super::route(dst).ok_or(ENETUNREACH)?;
    let p = build(src, dst, proto, payload, 64);
    arp::send_ip(&iface, hop, p)
}

static LOOPBACK: IrqMutex<VecDeque<Vec<u8>>> = IrqMutex::new(VecDeque::new());
static LOOP_WQ: WaitQueue = WaitQueue::new();

/// Yerel döngü görevi.
pub fn loopback_task() {
    loop {
        LOOP_WQ.wait_until_uninterruptible(|| !LOOPBACK.lock().is_empty());
        loop {
            // Kilit dağıtımdan önce bırakılmalı: işleyici yanıtı aynı kuyruğa ekler.
            let next = LOOPBACK.lock().pop_front();
            let Some(p) = next else { break };
            let proto = p[9];
            let src: Ip = p[12..16].try_into().unwrap();
            let dst: Ip = p[16..20].try_into().unwrap();
            dispatch(None, proto, src, dst, &p[20..]);
        }
    }
}

fn dispatch(iface: Option<&Arc<Interface>>, proto: u8, src: Ip, dst: Ip, payload: &[u8]) {
    match proto {
        ICMP => super::icmp::handle(src, dst, payload),
        UDP => super::udp::handle(iface, src, dst, payload),
        TCP => super::tcp::handle(src, dst, payload),
        _ => {}
    }
}

/// Kaynak adresi verilerek belirli arayüzden gönderir (DHCP: 0.0.0.0 → yayın).
pub fn send_raw(iface: &Arc<Interface>, src: Ip, dst: Ip, proto: u8, payload: &[u8]) -> KResult<()> {
    let p = build(src, dst, proto, payload, 64);
    arp::send_ip(iface, dst, p)
}

/// Kaynak adresi (bir hedefe giderken kullanılacak yerel adres).
pub fn source_for(dst: Ip) -> Option<Ip> {
    if dst[0] == 127 || super::is_local(dst) {
        return Some(dst);
    }
    super::route(dst).map(|(_, _, s)| s)
}

pub fn handle(iface: &Arc<Interface>, p: &[u8], src_mac: Mac) {
    if p.len() < 20 || p[0] >> 4 != 4 {
        return;
    }
    let ihl = ((p[0] & 0x0F) as usize) * 4;
    let total = u16::from_be_bytes([p[2], p[3]]) as usize;
    if ihl < 20 || total < ihl || total > p.len() || checksum(&p[..ihl]) != 0 {
        return;
    }
    let frag = u16::from_be_bytes([p[6], p[7]]);
    if frag & 0x2000 != 0 || frag & 0x1FFF != 0 {
        return; // parçalar desteklenmiyor
    }
    let proto = p[9];
    let src: Ip = p[12..16].try_into().unwrap();
    let dst: Ip = p[16..20].try_into().unwrap();
    let cfg = iface.config();
    let for_us = dst == cfg.ip || dst == super::BROADCAST_IP || (cfg.configured() && dst == cfg.broadcast());
    // Adres alınmadan önce (DHCP) gelen her UDP'yi kabul et.
    if !for_us && !(!cfg.configured() && proto == UDP) {
        return;
    }
    // Aynı ağdan gelenlerin Ethernet adresini öğren (ARP sorgusu gerekmesin).
    if cfg.configured() && cfg.on_link(src) && src != [0; 4] {
        arp::insert(src, src_mac);
    }
    dispatch(Some(iface), proto, src, dst, &p[ihl..total]);
}
