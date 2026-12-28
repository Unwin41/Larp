//! IPv4: paket kurma, doğrulama ve üst katmanlara dağıtma.
//! Gelen parçalı paketler birleştirilir; MTU'dan büyük yükler parçalanarak
//! gönderilir (küçükler DF bayrağıyla).

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};

use larp_abi::errno::*;

use super::frag::{self, MAX_PAYLOAD, Reassembler};
use super::{Interface, Ip, Mac, arp, checksum};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

pub const ICMP: u8 = 1;
pub const TCP: u8 = 6;
pub const UDP: u8 = 17;

static NEXT_ID: AtomicU16 = AtomicU16::new(1);
/// Ethernet MTU'sunda bir IP paketinin taşıyabileceği en büyük yük
pub const MTU_PAYLOAD: usize = 1480;

static REASM: IrqMutex<Reassembler> = IrqMutex::new(Reassembler::new());

fn build(src: Ip, dst: Ip, proto: u8, payload: &[u8], ttl: u8) -> Vec<u8> {
    build_frag(src, dst, proto, payload, ttl, NEXT_ID.fetch_add(1, Ordering::Relaxed), 0x4000) // DF
}

/// `frag`: bayraklar + parça konumu (8 bayt birimiyle) alanı.
fn build_frag(src: Ip, dst: Ip, proto: u8, payload: &[u8], ttl: u8, id: u16, frag: u16) -> Vec<u8> {
    let total = 20 + payload.len();
    let mut p = Vec::with_capacity(total);
    p.extend_from_slice(&[0x45, 0]);
    p.extend_from_slice(&(total as u16).to_be_bytes());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&frag.to_be_bytes());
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
    if payload.len() > MAX_PAYLOAD {
        return Err(EMSGSIZE);
    }
    if dst[0] == 127 || super::is_local(dst) {
        // Yerel döngü: kendi adresimize giden paketler ayrı bir görevde işlenir
        // (gönderen kilit tutuyor olabilir).
        loop_back(build(dst, dst, proto, payload, 64));
        return Ok(());
    }
    let (iface, hop, src) = super::route(dst).ok_or(ENETUNREACH)?;
    if payload.len() <= MTU_PAYLOAD {
        let p = build(src, dst, proto, payload, 64);
        return arp::send_ip(&iface, hop, p);
    }
    // Parçala: her parça 8'in katı uzunlukta (sonuncusu hariç), MF bayrağıyla.
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    for (off, more, range) in frag::split(payload.len(), MTU_PAYLOAD) {
        let field = (off / 8) as u16 | if more { 0x2000 } else { 0 };
        let p = build_frag(src, dst, proto, &payload[range], 64, id, field);
        arp::send_ip(&iface, hop, p)?;
    }
    Ok(())
}

/// Süresi dolan yarım paketleri atar (ağ zamanlayıcısından çağrılır).
pub fn tick(now: u64) {
    REASM.lock().expire(now);
}

static LOOPBACK: IrqMutex<VecDeque<Vec<u8>>> = IrqMutex::new(VecDeque::new());
static LOOP_WQ: WaitQueue = WaitQueue::new();

/// Paketi (IPv4 ya da IPv6) yerel döngü kuyruğuna koyar.
pub fn loop_back(p: Vec<u8>) {
    let mut q = LOOPBACK.lock();
    if q.len() < 256 {
        q.push_back(p);
    }
    drop(q);
    LOOP_WQ.wake_all();
}

/// Yerel döngü görevi.
pub fn loopback_task() {
    loop {
        LOOP_WQ.wait_until_uninterruptible(|| !LOOPBACK.lock().is_empty());
        loop {
            // Kilit dağıtımdan önce bırakılmalı: işleyici yanıtı aynı kuyruğa ekler.
            let next = LOOPBACK.lock().pop_front();
            let Some(p) = next else { break };
            if p[0] >> 4 == 6 {
                super::ip6::handle_loopback(&p);
                continue;
            }
            let proto = p[9];
            let src: Ip = p[12..16].try_into().unwrap();
            let dst: Ip = p[16..20].try_into().unwrap();
            dispatch( proto, src, dst, &p[20..]);
        }
    }
}

fn dispatch(proto: u8, src: Ip, dst: Ip, payload: &[u8]) {
    match proto {
        ICMP => super::icmp::handle(src, dst, payload),
        UDP => {
            super::udp::handle(src.into(), dst.into(), payload);
        }
        TCP => super::tcp::handle(src.into(), dst.into(), payload),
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
    if frag & 0x3FFF != 0 {
        // Parça: hepsi gelince birleşik yük dağıtılır.
        let key = (src.into(), dst.into(), u16::from_be_bytes([p[4], p[5]]) as u32, proto);
        let off = (frag & 0x1FFF) as usize * 8;
        let more = frag & 0x2000 != 0;
        let now = crate::time::uptime_ms();
        let whole = REASM.lock().add(key, off, more, &p[ihl..total], now);
        if let Some(data) = whole {
            dispatch(proto, src, dst, &data);
        }
        return;
    }
    let payload = &p[ihl..total];
    if proto == UDP && dst == cfg.ip && !super::udp::handle(src.into(), dst.into(), payload) {
        // Kapalı UDP portu: "port ulaşılamaz" bildir (özgün başlık + 8 bayt).
        super::icmp::send_unreachable(src, 3, &p[..(ihl + 8).min(total)]);
        return;
    }
    dispatch(proto, src, dst, payload);
}
