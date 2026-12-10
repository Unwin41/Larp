//! DNS çözücü: ad → IPv4 adresi (A kaydı), takma ad (CNAME) zincirlerini
//! izler; basit önbellekle. İleti biçimi `dnswire` modülündedir.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use larp_abi::errno::*;

use super::dnswire::{self, Reply};
use super::udp::UdpSock;
use super::{Ip, parse_ip};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

static CACHE: IrqMutex<Vec<(String, Ip, u64)>> = IrqMutex::new(Vec::new());

fn dns_server() -> Option<Ip> {
    super::interfaces().iter().map(|i| i.config()).find(|c| c.configured() && c.dns != [0; 4]).map(|c| c.dns)
}

/// Adı çözümler. Sayısal adres ve "localhost" doğrudan döner.
pub fn resolve(name: &str) -> KResult<Ip> {
    let name = name.trim();
    if let Some(ip) = parse_ip(name) {
        return Ok(ip);
    }
    if name == "localhost" {
        return Ok([127, 0, 0, 1]);
    }
    if name.is_empty() || name.len() > 253 {
        return Err(EINVAL);
    }
    let lower = name.to_ascii_lowercase();
    let now = crate::time::uptime_ms();
    {
        let mut c = CACHE.lock();
        c.retain(|(_, _, exp)| *exp > now);
        if let Some((_, ip, _)) = c.iter().find(|(n, _, _)| *n == lower) {
            return Ok(*ip);
        }
    }
    let server = dns_server().ok_or(ENETUNREACH)?;
    let sock = UdpSock::bind(0, Arc::new(WaitQueue::new()))?;
    // Sunucu yalnızca takma adı döndürdüyse (özyineleme yapmadıysa) hedef
    // adı yeniden sor; en çok 8 adım.
    let mut name = lower.clone();
    for _ in 0..8 {
        let ans = ask(&sock, server, &name)?;
        if let Some(&(ip, ttl)) = ans.a.first() {
            let ttl_ms = (ttl as u64).clamp(5, 3600) * 1000;
            CACHE.lock().push((lower, ip, crate::time::uptime_ms() + ttl_ms));
            return Ok(ip);
        }
        let next = ans.canonical(&name);
        if next == name {
            return Err(ENOENT); // ad var ama IPv4 adresi yok
        }
        name = next;
    }
    Err(ELOOP)
}

/// Tek bir A sorgusu: 3 deneme, artan bekleme.
fn ask(sock: &UdpSock, server: Ip, name: &str) -> KResult<dnswire::Answer> {
    let id = crate::fs::devfs::random_u64() as u16;
    let q = dnswire::build_query(id, name, dnswire::TYPE_A).ok_or(EINVAL)?;
    for attempt in 0..3u64 {
        sock.send_to(server, 53, &q)?;
        let deadline = crate::time::uptime_ms() + 1500 + attempt * 1000;
        loop {
            let now = crate::time::uptime_ms();
            if now >= deadline {
                break;
            }
            match sock.recv(false, Some(deadline - now)) {
                Ok((src, 53, data)) if src == server => match dnswire::parse_reply(&data, id) {
                    Some(Reply::Records(a)) => return Ok(a),
                    Some(Reply::NoName) => return Err(ENOENT),
                    Some(Reply::Failure(_)) => return Err(EIO),
                    None => {}
                },
                Ok(_) => {}
                Err(ETIMEDOUT) => break,
                // Sunucu portu kapalı (ICMP): hemen vazgeç.
                Err(ECONNREFUSED) => return Err(ECONNREFUSED),
                Err(e) => return Err(e),
            }
        }
    }
    Err(ETIMEDOUT)
}
