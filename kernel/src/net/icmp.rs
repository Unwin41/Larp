//! ICMP: yankı isteklerine yanıt verir; yankı yanıtlarını ICMP soketlerine
//! (ping) iletir; "ulaşılamaz" iletilerini gönderir ve ilgili TCP/UDP
//! soketlerine hata olarak bildirir.

use alloc::collections::VecDeque;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};

use larp_abi::errno::*;

use super::{Addr, Ip, checksum, ip};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

pub struct IcmpSock {
    pub id: u16,
    pub queue: IrqMutex<VecDeque<(Addr, Vec<u8>)>>,
    pub wq: Arc<WaitQueue>,
}

static SOCKS: IrqMutex<Vec<Weak<IcmpSock>>> = IrqMutex::new(Vec::new());
static NEXT_ID: AtomicU16 = AtomicU16::new(0x4c00);

impl IcmpSock {
    pub fn new(wq: Arc<WaitQueue>) -> Arc<IcmpSock> {
        let s = Arc::new(IcmpSock {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            queue: IrqMutex::new(VecDeque::new()),
            wq,
        });
        let mut l = SOCKS.lock();
        l.retain(|w| w.strong_count() > 0);
        l.push(Arc::downgrade(&s));
        s
    }

    /// Kullanıcının hazırladığı ICMP iletisini gönderir: kimlik alanı bu
    /// soketinkiyle değiştirilir, sağlama toplamı hesaplanır. IPv6 hedefte
    /// yankı isteğinin türü ICMPv6'daki karşılığına çevrilir.
    pub fn send(&self, dst: Addr, msg: &[u8]) -> KResult<usize> {
        if msg.len() < 8 || msg.len() > 65507 {
            return Err(EINVAL);
        }
        let mut m = msg.to_vec();
        m[4..6].copy_from_slice(&self.id.to_be_bytes());
        m[2..4].fill(0);
        match dst.as_v4() {
            Some(v4) => {
                let c = checksum(&m);
                m[2..4].copy_from_slice(&c.to_be_bytes());
                ip::send(v4, ip::ICMP, &m)?;
            }
            None => {
                if m[0] != 8 {
                    return Err(EINVAL);
                }
                m[0] = 128;
                let src = super::ip6::source_for(&dst).ok_or(ENETUNREACH)?;
                let c = super::transport_checksum(&src.0, &dst.0, super::ip6wire::ICMP6, &m);
                m[2..4].copy_from_slice(&c.to_be_bytes());
                super::ip6::send(Some(src), dst, super::ip6wire::ICMP6, &m)?;
            }
        }
        Ok(msg.len())
    }
}

/// Hata iletisi gönderilebilir mi: saniyede en çok ~20 (taşkın ve yansıtma
/// saldırılarına karşı).
pub fn allow_error() -> bool {
    static LAST: IrqMutex<(u64, u32)> = IrqMutex::new((0, 0));
    let now = crate::time::uptime_ms();
    let mut l = LAST.lock();
    if now / 1000 != l.0 {
        *l = (now / 1000, 0);
    }
    l.1 += 1;
    l.1 <= 20
}

/// "Hedef ulaşılamaz" (tür 3) iletisi gönderir. `orig`: özgün IP başlığı + ilk 8 bayt.
pub fn send_unreachable(dst: Ip, code: u8, orig: &[u8]) {
    if !allow_error() {
        return;
    }
    let mut m = Vec::with_capacity(8 + orig.len());
    m.extend_from_slice(&[3, code, 0, 0, 0, 0, 0, 0]);
    m.extend_from_slice(orig);
    let c = checksum(&m);
    m[2..4].copy_from_slice(&c.to_be_bytes());
    let _ = ip::send(dst, ip::ICMP, &m);
}

/// Gelen "ulaşılamaz" iletisini, içindeki özgün başlığa göre sokete iletir.
fn on_unreachable(code: u8, mtu: u16, inner: &[u8]) {
    if inner.len() < 20 || inner[0] >> 4 != 4 {
        return;
    }
    let ihl = ((inner[0] & 0x0F) as usize) * 4;
    let Some(ports) = inner.get(ihl..ihl + 4) else { return };
    let proto = inner[9];
    let dst: Ip = inner[16..20].try_into().unwrap();
    let sport = u16::from_be_bytes([ports[0], ports[1]]);
    let dport = u16::from_be_bytes([ports[2], ports[3]]);
    if code == 4 && proto == ip::TCP && mtu >= 576 {
        super::tcp::on_too_big(dst.into(), mtu as usize - 40);
        return;
    }
    let err = match code {
        2 | 3 => ECONNREFUSED, // protokol / port ulaşılamaz
        4 => EMSGSIZE,
        0 | 6 => ENETUNREACH,
        _ => EHOSTUNREACH,
    };
    match proto {
        ip::UDP => super::udp::on_unreachable(sport, dst.into(), dport, err),
        ip::TCP => super::tcp::on_unreachable(sport, dst.into(), dport, err),
        _ => {}
    }
}

pub fn handle(src: Ip, _dst: Ip, p: &[u8]) {
    if p.len() < 8 || checksum(p) != 0 {
        return;
    }
    match p[0] {
        // Yankı isteği → yanıt
        8 => {
            let mut r = p.to_vec();
            r[0] = 0;
            r[2..4].fill(0);
            let c = checksum(&r);
            r[2..4].copy_from_slice(&c.to_be_bytes());
            let _ = ip::send(src, ip::ICMP, &r);
        }
        // Yankı yanıtı → bekleyen sokete
        0 => deliver_echo(src.into(), p),
        // Hedef ulaşılamaz
        3 => on_unreachable(p[1], u16::from_be_bytes([p[6], p[7]]), &p[8..]),
        _ => {}
    }
}

/// Yankı yanıtını (IPv4 ya da IPv6) bekleyen sokete verir; tür alanı ikisinde de 0'dır.
pub fn deliver_echo(src: Addr, p: &[u8]) {
    let id = u16::from_be_bytes([p[4], p[5]]);
    let sock = SOCKS.lock().iter().filter_map(|w| w.upgrade()).find(|s| s.id == id);
    if let Some(s) = sock {
        let mut m = p.to_vec();
        m[0] = 0;
        let mut q = s.queue.lock();
        if q.len() < 64 {
            q.push_back((src, m));
        }
        drop(q);
        s.wq.wake_all();
    }
}
