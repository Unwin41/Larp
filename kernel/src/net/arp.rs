//! ARP: IPv4 adreslerini Ethernet adreslerine çözümler.
//!
//! Gönderim hiçbir zaman beklemez: adres bilinmiyorsa paket kısa bir süre
//! bekletilir ve ARP isteği yayınlanır; yanıt gelince bekleyenler gönderilir.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{BROADCAST_MAC, Interface, Ip, Mac};
use crate::fs::KResult;
use crate::sync::IrqMutex;

/// Önbellek kaydı ömrü (ms)
const TTL_MS: u64 = 10 * 60 * 1000;
/// Bekleyen paketin ömrü (ms)
const PENDING_MS: u64 = 3000;
const MAX_PENDING: usize = 64;

struct Entry {
    ip: Ip,
    mac: Mac,
    at: u64,
}

struct Pending {
    iface: Arc<Interface>,
    hop: Ip,
    packet: Vec<u8>,
    at: u64,
}

static CACHE: IrqMutex<Vec<Entry>> = IrqMutex::new(Vec::new());
static PENDING: IrqMutex<Vec<Pending>> = IrqMutex::new(Vec::new());
/// Son istek zamanları (aynı adrese saniyede bir istek)
static ASKED: IrqMutex<Vec<(Ip, u64)>> = IrqMutex::new(Vec::new());

pub fn lookup(ip: Ip) -> Option<Mac> {
    CACHE.lock().iter().find(|e| e.ip == ip).map(|e| e.mac)
}

/// Önbelleği (ARP tablosunu) döner: (ip, mac, yaş ms).
pub fn table() -> Vec<(Ip, Mac, u64)> {
    let now = crate::time::uptime_ms();
    CACHE.lock().iter().map(|e| (e.ip, e.mac, now.saturating_sub(e.at))).collect()
}

/// Bir eşlemeyi kaydeder ve bu adrese bekleyen paketleri gönderir.
pub fn insert(ip: Ip, mac: Mac) {
    if ip == [0; 4] || mac == BROADCAST_MAC {
        return;
    }
    let now = crate::time::uptime_ms();
    {
        let mut c = CACHE.lock();
        match c.iter_mut().find(|e| e.ip == ip) {
            Some(e) => {
                e.mac = mac;
                e.at = now;
            }
            None => c.push(Entry { ip, mac, at: now }),
        }
    }
    let ready: Vec<Pending> = {
        let mut p = PENDING.lock();
        let mut out = Vec::new();
        let mut i = 0;
        while i < p.len() {
            if p[i].hop == ip {
                out.push(p.remove(i));
            } else {
                i += 1;
            }
        }
        out
    };
    for p in ready {
        let _ = p.iface.send_eth(mac, 0x0800, &p.packet);
    }
}

fn send_arp(iface: &Interface, op: u16, dst_mac: Mac, target_mac: Mac, target_ip: Ip) -> KResult<()> {
    let mac = iface.mac();
    let ip = iface.config().ip;
    let mut p = [0u8; 28];
    p[0..2].copy_from_slice(&1u16.to_be_bytes()); // Ethernet
    p[2..4].copy_from_slice(&0x0800u16.to_be_bytes());
    p[4] = 6;
    p[5] = 4;
    p[6..8].copy_from_slice(&op.to_be_bytes());
    p[8..14].copy_from_slice(&mac);
    p[14..18].copy_from_slice(&ip);
    p[18..24].copy_from_slice(&target_mac);
    p[24..28].copy_from_slice(&target_ip);
    iface.send_eth(dst_mac, 0x0806, &p)
}

pub fn request(iface: &Interface, target: Ip) {
    let now = crate::time::uptime_ms();
    {
        let mut a = ASKED.lock();
        a.retain(|(_, t)| now.saturating_sub(*t) < 1000);
        if a.iter().any(|(ip, _)| *ip == target) {
            return;
        }
        a.push((target, now));
    }
    let _ = send_arp(iface, 1, BROADCAST_MAC, [0; 6], target);
}

pub fn handle(iface: &Arc<Interface>, p: &[u8]) {
    if p.len() < 28 || p[4] != 6 || p[5] != 4 {
        return;
    }
    let op = u16::from_be_bytes([p[6], p[7]]);
    let sender_mac: Mac = p[8..14].try_into().unwrap();
    let sender_ip: Ip = p[14..18].try_into().unwrap();
    let target_ip: Ip = p[24..28].try_into().unwrap();
    let cfg = iface.config();
    if !cfg.configured() {
        return;
    }
    // Bize yönelik istek ya da yanıtsa göndereni öğren.
    if target_ip == cfg.ip || lookup(sender_ip).is_some() {
        insert(sender_ip, sender_mac);
    }
    if op == 1 && target_ip == cfg.ip {
        let _ = send_arp(iface, 2, sender_mac, sender_mac, sender_ip);
    }
}

/// IP paketini `hop` adresine gönderir; adres bilinmiyorsa bekletir.
pub fn send_ip(iface: &Arc<Interface>, hop: Ip, packet: Vec<u8>) -> KResult<()> {
    let cfg = iface.config();
    if hop == super::BROADCAST_IP || (cfg.configured() && hop == cfg.broadcast()) {
        return iface.send_eth(BROADCAST_MAC, 0x0800, &packet);
    }
    if let Some(mac) = lookup(hop) {
        return iface.send_eth(mac, 0x0800, &packet);
    }
    {
        let mut p = PENDING.lock();
        if p.len() >= MAX_PENDING {
            p.remove(0);
        }
        p.push(Pending { iface: iface.clone(), hop, packet, at: crate::time::uptime_ms() });
    }
    request(iface, hop);
    Ok(())
}

pub fn tick(now: u64) {
    PENDING.lock().retain(|p| now.saturating_sub(p.at) < PENDING_MS);
    CACHE.lock().retain(|e| now.saturating_sub(e.at) < TTL_MS);
}
