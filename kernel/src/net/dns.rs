//! DNS çözücü: ad → IPv4 (A) ve IPv6 (AAAA) adresleri; takma ad (CNAME)
//! zincirlerini izler, basit önbelleği vardır. İleti biçimi `dnswire`
//! modülündedir.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use larp_abi::errno::*;

use super::dnswire::{self, Reply, TYPE_A, TYPE_AAAA};
use super::udp::UdpSock;
use super::{Addr, ip6};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

struct Cached {
    name: String,
    /// IPv6 adresleri de sorulmuş muydu
    all: bool,
    addrs: Vec<Addr>,
    expires: u64,
}

static CACHE: IrqMutex<Vec<Cached>> = IrqMutex::new(Vec::new());
const MAX_CACHE: usize = 256;

fn dns_server() -> Option<Addr> {
    let v4 = super::interfaces().iter().map(|i| i.config()).find(|c| c.configured() && c.dns != [0; 4]).map(|c| Addr::v4(c.dns));
    v4.or_else(ip6::dns_server)
}

/// Adın adresleri, denenecek sırayla. Sayısal adres ve "localhost" doğrudan
/// döner. IPv6 adresleri yalnızca IPv6 ile internete çıkılabiliyorsa ya da
/// `all` istendiyse sorulur.
pub fn resolve(name: &str, all: bool) -> KResult<Vec<Addr>> {
    let name = name.trim();
    let literal = name.strip_prefix('[').and_then(|n| n.strip_suffix(']')).unwrap_or(name);
    if let Some(ip) = Addr::parse(literal) {
        return Ok(alloc::vec![ip]);
    }
    if name.eq_ignore_ascii_case("localhost") {
        return Ok(alloc::vec![Addr::v4([127, 0, 0, 1]), Addr::LOOPBACK6]);
    }
    if name.is_empty() || name.len() > 253 {
        return Err(EINVAL);
    }
    let lower = name.to_ascii_lowercase();
    let v6 = ip6::online();
    let all = all || v6;
    let now = crate::time::uptime_ms();
    {
        let mut c = CACHE.lock();
        c.retain(|e| e.expires > now);
        if let Some(e) = c.iter().find(|e| e.name == lower && e.all == all) {
            return Ok(e.addrs.clone());
        }
    }
    let server = dns_server().ok_or(ENETUNREACH)?;
    let sock = UdpSock::bind(0, Arc::new(WaitQueue::new()))?;
    let types: &[u16] = if all { &[TYPE_A, TYPE_AAAA] } else { &[TYPE_A] };
    // Sunucu yalnızca takma adı döndürdüyse (özyineleme yapmadıysa) hedef
    // adı yeniden sor; en çok 8 adım.
    let mut name = lower.clone();
    for _ in 0..8 {
        let ans = ask(&sock, server, &name, types)?;
        let v4 = ans.iter().flat_map(|a| &a.a).map(|&(ip, ttl)| (Addr::v4(ip), ttl));
        // Eşlenmiş IPv4 adresi AAAA kaydında geçersizdir.
        let six = ans.iter().flat_map(|a| &a.aaaa).map(|&(ip, ttl)| (Addr(ip), ttl)).filter(|a| !a.0.is_v4());
        let mut found: Vec<(Addr, u32)> = v4.chain(six).collect();
        if !found.is_empty() {
            // Çalışan sürüm önce; ikinci sırada öbürü (bağlanamazsa denensin).
            found.sort_by_key(|(a, _)| a.is_v4() == v6);
            if let Some(i) = found.iter().position(|(a, _)| a.is_v4() == v6)
                && i > 1
            {
                found[1..=i].rotate_right(1);
            }
            found.truncate(8);
            let ttl = found.iter().map(|f| f.1).min().unwrap_or(0) as u64;
            let addrs: Vec<Addr> = found.into_iter().map(|f| f.0).collect();
            let mut c = CACHE.lock();
            if c.len() >= MAX_CACHE {
                c.remove(0);
            }
            c.push(Cached { name: lower, all, addrs: addrs.clone(), expires: crate::time::uptime_ms() + ttl.clamp(5, 3600) * 1000 });
            return Ok(addrs);
        }
        let next = ans.iter().map(|a| a.canonical(&name)).find(|n| *n != name);
        match next {
            Some(n) => name = n,
            None => return Err(ENOENT), // ad var ama adresi yok
        }
    }
    Err(ELOOP)
}

/// Adı istenen kayıt türleriyle birlikte sorar: 3 deneme, artan bekleme.
/// Biri yanıtlanıp öbürü yanıtsız kalırsa eldekiyle döner.
fn ask(sock: &UdpSock, server: Addr, name: &str, types: &[u16]) -> KResult<Vec<dnswire::Answer>> {
    let first = crate::fs::devfs::random_u64() as u16;
    let mut left: Vec<(u16, u16)> = types.iter().enumerate().map(|(i, &t)| (first.wrapping_add(i as u16), t)).collect();
    let mut got = Vec::new();
    let mut failure = None;
    for attempt in 0..3u64 {
        for &(id, t) in &left {
            let q = dnswire::build_query(id, name, t).ok_or(EINVAL)?;
            sock.send_to(server, 53, &q)?;
        }
        let mut deadline = crate::time::uptime_ms() + 1500 + attempt * 1000;
        loop {
            let now = crate::time::uptime_ms();
            if now >= deadline {
                break;
            }
            match sock.recv(false, Some(deadline - now)) {
                Ok((src, 53, data)) if src == server && data.len() > 2 => {
                    let id = u16::from_be_bytes([data[0], data[1]]);
                    let Some(i) = left.iter().position(|l| l.0 == id) else { continue };
                    match dnswire::parse_reply(&data, id) {
                        Some(Reply::Records(a)) => got.push(a),
                        Some(Reply::NoName) => return Err(ENOENT),
                        Some(Reply::Failure(_)) => failure = Some(EIO),
                        None => continue,
                    }
                    left.remove(i);
                    deadline = deadline.min(crate::time::uptime_ms() + 500);
                }
                Ok(_) => {}
                Err(ETIMEDOUT) => break,
                // Sunucu portu kapalı (ICMP): hemen vazgeç.
                Err(e) => return Err(e),
            }
            if left.is_empty() {
                break;
            }
        }
        if left.is_empty() || !got.is_empty() {
            break;
        }
    }
    if got.is_empty() { Err(failure.unwrap_or(ETIMEDOUT)) } else { Ok(got) }
}
