//! UDP: datagram soketleri.

use alloc::collections::VecDeque;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};

use larp_abi::errno::*;

use super::{Addr, Interface, Ip, ip, transport_checksum};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

const MAX_QUEUE: usize = 128;

pub struct UdpSock {
    pub port: AtomicU16,
    pub queue: IrqMutex<VecDeque<(Addr, u16, Vec<u8>)>>,
    pub wq: Arc<WaitQueue>,
    /// `connect` ile verilen varsayılan hedef
    pub remote: IrqMutex<Option<(Addr, u16)>>,
    /// ICMP ile bildirilen bekleyen hata (bir kez döner)
    pub error: IrqMutex<Option<isize>>,
}

static SOCKS: IrqMutex<Vec<Weak<UdpSock>>> = IrqMutex::new(Vec::new());
static NEXT_PORT: AtomicU16 = AtomicU16::new(49152);

fn in_use(l: &[Weak<UdpSock>], port: u16) -> bool {
    l.iter().filter_map(|w| w.upgrade()).any(|s| s.port.load(Ordering::Relaxed) == port)
}

fn ephemeral(l: &[Weak<UdpSock>]) -> u16 {
    loop {
        let p = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
        let p = if p < 49152 { NEXT_PORT.store(49153, Ordering::Relaxed); 49152 } else { p };
        if !in_use(l, p) {
            return p;
        }
    }
}

impl UdpSock {
    /// Bir porta bağlı soket açar (0: geçici port).
    pub fn bind(port: u16, wq: Arc<WaitQueue>) -> KResult<Arc<UdpSock>> {
        let mut l = SOCKS.lock();
        l.retain(|w| w.strong_count() > 0);
        let port = if port == 0 {
            ephemeral(&l)
        } else if in_use(&l, port) {
            return Err(EADDRINUSE);
        } else {
            port
        };
        let s = Arc::new(UdpSock {
            port: AtomicU16::new(port),
            queue: IrqMutex::new(VecDeque::new()),
            wq,
            remote: IrqMutex::new(None),
            error: IrqMutex::new(None),
        });
        l.push(Arc::downgrade(&s));
        Ok(s)
    }

    /// Portu değiştirir (`bind` sistem çağrısı).
    pub fn rebind(&self, port: u16) -> KResult<()> {
        let l = SOCKS.lock();
        if port != 0 && in_use(&l, port) {
            return Err(EADDRINUSE);
        }
        let p = if port == 0 { ephemeral(&l) } else { port };
        self.port.store(p, Ordering::Relaxed);
        Ok(())
    }

    pub fn send_to(&self, dst: Addr, dport: u16, data: &[u8]) -> KResult<usize> {
        send(self.port.load(Ordering::Relaxed), dst, dport, data)?;
        Ok(data.len())
    }

    /// Bir datagram bekler. `timeout_ms` = None: süresiz.
    pub fn recv(&self, nonblock: bool, timeout_ms: Option<u64>) -> KResult<(Addr, u16, Vec<u8>)> {
        let mut got = None;
        let mut err = None;
        let mut cond = || {
            got = self.queue.lock().pop_front();
            if got.is_none() {
                err = self.error.lock().take();
            }
            got.is_some() || err.is_some() || nonblock
        };
        let ok = match timeout_ms {
            Some(t) => self.wq.wait_until_timeout(&mut cond, t.saturating_mul(1_000_000)),
            None => self.wq.wait_until(&mut cond),
        };
        if let Some(g) = got {
            return Ok(g);
        }
        if let Some(e) = err {
            return Err(e);
        }
        if nonblock {
            return Err(EAGAIN);
        }
        if !ok && crate::task::current().interrupted() {
            return Err(EINTR);
        }
        Err(ETIMEDOUT)
    }
}

/// UDP datagramı gönderir.
pub fn send(sport: u16, dst: Addr, dport: u16, data: &[u8]) -> KResult<()> {
    if dst == Addr::v4(super::BROADCAST_IP) && data.len() + 8 <= ip::MTU_PAYLOAD {
        // Yayın, bağlı bütün ağlara gider (yönlendirme yalnızca ilkini seçerdi).
        let mut sent = Err(ENETUNREACH);
        for i in super::interfaces() {
            let c = i.config();
            if c.configured() && send_raw(&i, c.ip, super::BROADCAST_IP, sport, dport, data).is_ok() {
                sent = Ok(());
            }
        }
        return sent;
    }
    let src = super::source_for(dst).ok_or(ENETUNREACH)?;
    let seg = segment(src, dst, sport, dport, data);
    super::send(src, dst, ip::UDP, &seg)
}

pub fn segment(src: Addr, dst: Addr, sport: u16, dport: u16, data: &[u8]) -> Vec<u8> {
    let len = 8 + data.len();
    let mut s = Vec::with_capacity(len);
    s.extend_from_slice(&sport.to_be_bytes());
    s.extend_from_slice(&dport.to_be_bytes());
    s.extend_from_slice(&(len as u16).to_be_bytes());
    s.extend_from_slice(&[0, 0]);
    s.extend_from_slice(data);
    let mut c = transport_checksum(&src.0, &dst.0, ip::UDP, &s);
    if c == 0 {
        c = 0xFFFF;
    }
    s[6..8].copy_from_slice(&c.to_be_bytes());
    s
}

/// Belirli bir arayüzden, kaynak adres verilerek gönderir (DHCP için).
pub fn send_raw(iface: &Arc<Interface>, src: Ip, dst: Ip, sport: u16, dport: u16, data: &[u8]) -> KResult<()> {
    let seg = segment(src.into(), dst.into(), sport, dport, data);
    ip::send_raw(iface, src, dst, ip::UDP, &seg)
}

/// Gelen datagramı sokete iletir. Dönüş: alıcı soket bulundu mu (ya da
/// paket geçersiz olduğu için atıldı mı); `false` ise port kapalıdır.
pub fn handle(src: Addr, dst: Addr, p: &[u8]) -> bool {
    if p.len() < 8 {
        return true;
    }
    let sport = u16::from_be_bytes([p[0], p[1]]);
    let dport = u16::from_be_bytes([p[2], p[3]]);
    let len = u16::from_be_bytes([p[4], p[5]]) as usize;
    if len < 8 || len > p.len() {
        return true;
    }
    let csum = u16::from_be_bytes([p[6], p[7]]);
    // IPv4'te 0 "hesaplanmadı" demektir; IPv6'da geçersizdir.
    if (csum != 0 || !src.is_v4()) && (csum == 0 || transport_checksum(&src.0, &dst.0, ip::UDP, &p[..len]) != 0) {
        return true;
    }
    let sock = SOCKS.lock().iter().filter_map(|w| w.upgrade()).find(|s| s.port.load(Ordering::Relaxed) == dport);
    match sock {
        Some(s) => {
            let mut q = s.queue.lock();
            if q.len() < MAX_QUEUE {
                q.push_back((src, sport, p[8..len].to_vec()));
            }
            drop(q);
            s.wq.wake_all();
            true
        }
        None => false,
    }
}

/// ICMP "ulaşılamaz" iletisi: bu porttan o hedefe gönderen sokete hata bildir.
pub fn on_unreachable(sport: u16, dst: Addr, dport: u16, err: isize) {
    let sock = SOCKS.lock().iter().filter_map(|w| w.upgrade()).find(|s| s.port.load(Ordering::Relaxed) == sport);
    if let Some(s) = sock {
        let remote = *s.remote.lock();
        // Yalnızca bağlı (connect) soketlere ya da son gönderilen hedefe bildir.
        if remote.is_none_or(|r| r == (dst, dport)) {
            *s.error.lock() = Some(err);
            s.wq.wake_all();
        }
    }
}

/// Bağlı UDP portları (netstat için).
pub fn ports() -> Vec<u16> {
    SOCKS.lock().iter().filter_map(|w| w.upgrade()).map(|s| s.port.load(Ordering::Relaxed)).filter(|&p| p != 0).collect()
}
