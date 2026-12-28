//! DHCP istemcisinin ileti biçimi ve durum makinesi (RFC 2131): adres isteme,
//! kirayı yenileme, süresi dolunca bırakma.
//!
//! Yalnızca `alloc` kullanır; ana makinede birim testleriyle de derlenir
//! (tools/hosttest).

use alloc::vec::Vec;

type Ip = [u8; 4];

const DISCOVER: u8 = 1;
pub const OFFER: u8 = 2;
const REQUEST: u8 = 3;
pub const ACK: u8 = 5;
pub const NAK: u8 = 6;

/// İletiyi kurar.
pub fn packet(mac: [u8; 6], xid: u32, msg: &Message) -> Vec<u8> {
    let mut p = alloc::vec![0u8; 240];
    p[0] = 1; // BOOTREQUEST
    p[1] = 1; // Ethernet
    p[2] = 6;
    p[4..8].copy_from_slice(&xid.to_be_bytes());
    p[28..34].copy_from_slice(&mac);
    p[236..240].copy_from_slice(&[99, 130, 83, 99]);
    // Henüz adresimiz yokken yanıt yayınlanmalı.
    let broadcast = 0x8000u16.to_be_bytes();
    match *msg {
        Message::Discover => {
            p[10..12].copy_from_slice(&broadcast);
            p.extend_from_slice(&[53, 1, DISCOVER]);
        }
        Message::Request { ip, server } => {
            p[10..12].copy_from_slice(&broadcast);
            p.extend_from_slice(&[53, 1, REQUEST, 50, 4]);
            p.extend_from_slice(&ip);
            p.extend_from_slice(&[54, 4]);
            p.extend_from_slice(&server);
        }
        Message::Renew { ip, .. } => {
            p[12..16].copy_from_slice(&ip);
            p.extend_from_slice(&[53, 1, REQUEST]);
        }
    }
    p.extend_from_slice(&[12, 4, b'l', b'a', b'r', b'p']); // ana makine adı
    p.extend_from_slice(&[55, 4, 1, 3, 6, 51]); // istenen seçenekler
    p.push(255);
    p
}

pub struct Reply {
    pub kind: u8,
    pub yiaddr: Ip,
    pub server: Ip,
    pub mask: Ip,
    pub router: Ip,
    pub dns: Ip,
    pub lease: u32,
}

/// Yanıtı çözer; bizim isteğimize ait değilse `None`.
pub fn parse(p: &[u8], xid: u32) -> Option<Reply> {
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

/// Gönderilecek ileti
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Discover,
    Request { ip: Ip, server: Ip },
    /// Kirayı uzat; `server` yoksa yayınla (ilk sunucu yanıt vermiyor)
    Renew { ip: Ip, server: Option<Ip> },
}

/// Alınan adres
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease {
    pub ip: Ip,
    pub server: Ip,
    pub mask: Ip,
    pub router: Ip,
    pub dns: Ip,
    pub seconds: u32,
    /// Herkese sorma ve bitiş anları (ms)
    rebind: u64,
    end: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Discover,
    Request { ip: Ip, server: Ip },
    Bound,
}

/// Bir arayüzün istemci durumu
pub struct Client {
    pub xid: u32,
    phase: Phase,
    tries: u32,
    next: u64,
    pub lease: Option<Lease>,
}

impl Client {
    pub fn new(xid: u32, now: u64) -> Client {
        Client { xid, phase: Phase::Discover, tries: 0, next: now, lease: None }
    }

    /// Kaç kez yanıtsız soruldu
    pub fn tries(&self) -> u32 {
        self.tries
    }

    fn restart(&mut self, now: u64) {
        (self.phase, self.tries, self.next) = (Phase::Discover, 0, now);
    }

    /// Zamanı geldiyse gönderilecek ileti. Kira dolduysa `lease` boşalır.
    pub fn poll(&mut self, now: u64) -> Option<Message> {
        if self.lease.is_some_and(|l| now >= l.end) {
            self.lease = None;
            self.restart(now);
        }
        if now < self.next {
            return None;
        }
        self.tries += 1;
        match self.phase {
            Phase::Discover => {
                // 2, 3, 4, 5 sn; yanıt yoksa yarım dakikada bir sürer (kablo
                // ya da yönlendirici sonradan açılabilir)
                self.next = now + if self.tries <= 4 { 1000 + self.tries as u64 * 1000 } else { 30_000 };
                Some(Message::Discover)
            }
            Phase::Request { ip, server } => {
                if self.tries > 3 {
                    self.restart(now + 1000);
                    return None;
                }
                self.next = now + 2000;
                Some(Message::Request { ip, server })
            }
            Phase::Bound => {
                let l = self.lease?;
                // Kalan sürenin yarısı kadar sonra yeniden dene, en az bir dakika
                let (until, server) = if now < l.rebind { (l.rebind, Some(l.server)) } else { (l.end, None) };
                self.next = now + ((until - now) / 2).max(60_000).min(l.end - now);
                Some(Message::Renew { ip: l.ip, server })
            }
        }
    }

    /// Yanıtı işler; yeni ya da uzatılmış kira alındıysa `true`.
    pub fn reply(&mut self, r: &Reply, now: u64) -> bool {
        match (self.phase, r.kind) {
            (Phase::Discover, OFFER) if r.yiaddr != [0; 4] => {
                (self.phase, self.tries, self.next) = (Phase::Request { ip: r.yiaddr, server: r.server }, 0, now);
                false
            }
            (Phase::Request { .. } | Phase::Bound, ACK) if r.yiaddr != [0; 4] => {
                if self.phase == Phase::Bound && self.tries == 0 {
                    return false; // yinelenen yanıt
                }
                let ms = if r.lease == u32::MAX { u64::MAX / 4 } else { (r.lease.max(60) as u64) * 1000 };
                let server = if r.server != [0; 4] { r.server } else { self.lease.map_or([0; 4], |l| l.server) };
                self.lease = Some(Lease {
                    ip: r.yiaddr,
                    server,
                    mask: r.mask,
                    router: r.router,
                    dns: r.dns,
                    seconds: r.lease,
                    rebind: now + ms / 8 * 7,
                    end: now + ms,
                });
                (self.phase, self.tries, self.next) = (Phase::Bound, 0, now + ms / 2);
                true
            }
            (Phase::Request { .. } | Phase::Bound, NAK) => {
                self.lease = None;
                self.restart(now + 1000);
                false
            }
            _ => false,
        }
    }
}
