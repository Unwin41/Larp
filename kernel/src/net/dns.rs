//! DNS çözücü: ad → IPv4 adresi (A kaydı), basit önbellekle.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use larp_abi::errno::*;

use super::udp::UdpSock;
use super::{Ip, parse_ip};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

static CACHE: IrqMutex<Vec<(String, Ip, u64)>> = IrqMutex::new(Vec::new());

fn dns_server() -> Option<Ip> {
    super::interfaces().iter().map(|i| i.config()).find(|c| c.configured() && c.dns != [0; 4]).map(|c| c.dns)
}

fn query(id: u16, name: &str) -> KResult<Vec<u8>> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&0x0100u16.to_be_bytes()); // özyinelemeli
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(EINVAL);
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&[0, 1, 0, 1]); // A, IN
    Ok(q)
}

/// Sıkıştırılmış adı atlar; sonraki konumu döner.
fn skip_name(p: &[u8], mut i: usize) -> Option<usize> {
    loop {
        let len = *p.get(i)? as usize;
        if len == 0 {
            return Some(i + 1);
        }
        if len & 0xC0 == 0xC0 {
            return Some(i + 2);
        }
        i += 1 + len;
    }
}

/// Yanıttan ilk A kaydını ve TTL'ini çıkarır.
fn parse(p: &[u8], id: u16) -> Option<KResult<(Ip, u32)>> {
    if p.len() < 12 || u16::from_be_bytes([p[0], p[1]]) != id || p[2] & 0x80 == 0 {
        return None;
    }
    let rcode = p[3] & 0x0F;
    if rcode == 3 {
        return Some(Err(ENOENT));
    }
    if rcode != 0 {
        return Some(Err(EIO));
    }
    let qd = u16::from_be_bytes([p[4], p[5]]);
    let an = u16::from_be_bytes([p[6], p[7]]);
    let mut i = 12;
    for _ in 0..qd {
        i = skip_name(p, i)? + 4;
    }
    for _ in 0..an {
        i = skip_name(p, i)?;
        let h = p.get(i..i + 10)?;
        let ty = u16::from_be_bytes([h[0], h[1]]);
        let ttl = u32::from_be_bytes(h[4..8].try_into().unwrap());
        let len = u16::from_be_bytes([h[8], h[9]]) as usize;
        i += 10;
        let data = p.get(i..i + len)?;
        if ty == 1 && len == 4 {
            return Some(Ok((data.try_into().unwrap(), ttl)));
        }
        i += len;
    }
    Some(Err(ENOENT))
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
    let id = crate::fs::devfs::random_u64() as u16;
    let q = query(id, &lower)?;
    for attempt in 0..3u64 {
        sock.send_to(server, 53, &q)?;
        let deadline = crate::time::uptime_ms() + 1500 + attempt * 1000;
        loop {
            let now = crate::time::uptime_ms();
            if now >= deadline {
                break;
            }
            match sock.recv(false, Some(deadline - now)) {
                Ok((src, 53, data)) if src == server => match parse(&data, id) {
                    Some(Ok((ip, ttl))) => {
                        let ttl_ms = (ttl as u64).clamp(5, 3600) * 1000;
                        CACHE.lock().push((lower, ip, crate::time::uptime_ms() + ttl_ms));
                        return Ok(ip);
                    }
                    Some(Err(e)) => return Err(e),
                    None => {}
                },
                Ok(_) => {}
                Err(ETIMEDOUT) => break,
                Err(e) => return Err(e),
            }
        }
    }
    Err(ETIMEDOUT)
}
