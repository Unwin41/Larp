//! IPv6 ileti biçimleri: başlık ve uzantı zinciri (RFC 8200), komşu bulma
//! seçenekleri ve yönlendirici ilanı (RFC 4861, 8106).
//!
//! Yalnızca `alloc` kullanır; ana makinede birim testleriyle de derlenir
//! (tools/hosttest).

use alloc::vec::Vec;

use larp_abi::net::Addr;

pub const HEADER: usize = 40;
pub const ICMP6: u8 = 58;
const HOP_BY_HOP: u8 = 0;
const ROUTING: u8 = 43;
const FRAGMENT: u8 = 44;
const DEST_OPTS: u8 = 60;
const NO_NEXT: u8 = 59;

pub const ALL_NODES: Addr = Addr([0xFF, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
pub const ALL_ROUTERS: Addr = Addr([0xFF, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]);
/// MLDv2 raporlarını dinleyen yönlendiriciler
pub const MLD_ROUTERS: Addr = Addr([0xFF, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x16]);

/// Komşu isteğinin gönderildiği çoklu yayın adresi (`ff02::1:ffXX:XXXX`)
pub fn solicited_node(a: &Addr) -> Addr {
    let mut m = [0xFF, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0xFF, 0, 0, 0];
    m[13..].copy_from_slice(&a.0[13..]);
    Addr(m)
}

/// Çoklu yayın adresinin Ethernet karşılığı (`33:33:…`)
pub fn multicast_mac(a: &Addr) -> [u8; 6] {
    [0x33, 0x33, a.0[12], a.0[13], a.0[14], a.0[15]]
}

/// MAC adresinden arayüz kimliği (EUI-64) ile bağlantı yerel adres
pub fn link_local(mac: [u8; 6]) -> Addr {
    let mut a = [0u8; 16];
    (a[0], a[1]) = (0xFE, 0x80);
    a[8..].copy_from_slice(&[mac[0] ^ 2, mac[1], mac[2], 0xFF, 0xFE, mac[3], mac[4], mac[5]]);
    Addr(a)
}

pub fn build(src: &Addr, dst: &Addr, next: u8, hops: u8, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(HEADER + payload.len());
    p.extend_from_slice(&[0x60, 0, 0, 0]);
    p.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    p.extend_from_slice(&[next, hops]);
    p.extend_from_slice(&src.0);
    p.extend_from_slice(&dst.0);
    p.extend_from_slice(payload);
    p
}

/// Bir parçanın yükü: parça başlığı + veri
pub fn fragment(next: u8, id: u32, offset: usize, more: bool, data: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(8 + data.len());
    p.extend_from_slice(&[next, 0]);
    p.extend_from_slice(&(offset as u16 | more as u16).to_be_bytes());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(data);
    p
}

#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    pub src: Addr,
    pub dst: Addr,
    pub hops: u8,
    pub next: u8,
    /// Başlıktan sonraki yükün boyu
    pub len: usize,
}

pub fn parse(p: &[u8]) -> Option<Header> {
    if p.len() < HEADER || p[0] >> 4 != 6 {
        return None;
    }
    let len = u16::from_be_bytes([p[4], p[5]]) as usize;
    if HEADER + len > p.len() {
        return None;
    }
    let at = |i: usize| Addr(p[i..i + 16].try_into().unwrap());
    Some(Header { src: at(8), dst: at(24), hops: p[7], next: p[6], len })
}

/// Uzantı başlıkları atlandıktan sonra kalan
#[derive(Debug, PartialEq, Eq)]
pub enum Body<'a> {
    Payload { proto: u8, data: &'a [u8] },
    Fragment { next: u8, id: u32, offset: usize, more: bool, data: &'a [u8] },
    /// Tanınmayan başlık ya da seçenek: "parametre sorunu" bildirilir (kod)
    Unknown(u8),
    /// Bozuk ya da sessizce atılacak
    Drop,
}

pub fn body(mut next: u8, mut p: &[u8]) -> Body<'_> {
    loop {
        match next {
            HOP_BY_HOP | DEST_OPTS | ROUTING => {
                if p.len() < 8 {
                    return Body::Drop;
                }
                let len = 8 + p[1] as usize * 8;
                if len > p.len() {
                    return Body::Drop;
                }
                if next == ROUTING {
                    // Bize ulaşan pakette kalan durak olmamalı (RFC 5095)
                    if p[3] != 0 {
                        return Body::Unknown(0);
                    }
                } else if let Some(b) = check_options(&p[2..len]) {
                    return b;
                }
                next = p[0];
                p = &p[len..];
            }
            FRAGMENT => {
                if p.len() < 8 {
                    return Body::Drop;
                }
                let field = u16::from_be_bytes([p[2], p[3]]);
                let (offset, more) = ((field & 0xFFF8) as usize, field & 1 != 0);
                if offset == 0 && !more {
                    // Tek parçalık paket
                    next = p[0];
                    p = &p[8..];
                    continue;
                }
                return Body::Fragment { next: p[0], id: u32::from_be_bytes([p[4], p[5], p[6], p[7]]), offset, more, data: &p[8..] };
            }
            NO_NEXT => return Body::Drop,
            _ => return Body::Payload { proto: next, data: p },
        }
    }
}

/// Seçeneklerde tanınmayan varsa türünün üst iki bitine göre davranır.
fn check_options(mut o: &[u8]) -> Option<Body<'static>> {
    while let [kind, rest @ ..] = o {
        if *kind == 0 {
            o = rest;
            continue;
        }
        let Some(&len) = rest.first() else { return Some(Body::Drop) };
        let Some(after) = rest.get(1 + len as usize..) else { return Some(Body::Drop) };
        match kind >> 6 {
            0 => o = after, // atla (yönlendirici uyarısı, dolgu)
            1 => return Some(Body::Drop),
            _ => return Some(Body::Unknown(2)),
        }
    }
    None
}

/// Komşu bulma seçenekleri: (tür, değer; tür ve uzunluk baytları hariç)
pub struct Options<'a>(pub &'a [u8]);

impl<'a> Iterator for Options<'a> {
    type Item = (u8, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let len = *self.0.get(1)? as usize * 8;
        if len == 0 || len > self.0.len() {
            self.0 = &[];
            return None;
        }
        let (o, rest) = self.0.split_at(len);
        self.0 = rest;
        Some((o[0], &o[2..]))
    }
}

/// Seçeneklerdeki Ethernet adresi (`kind`: 1 kaynak, 2 hedef)
pub fn link_addr(opts: &[u8], kind: u8) -> Option<[u8; 6]> {
    Options(opts).find(|o| o.0 == kind).and_then(|o| o.1.get(..6)?.try_into().ok())
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Prefix {
    pub addr: Addr,
    pub bits: u8,
    pub on_link: bool,
    pub autonomous: bool,
    /// Saniye; `u32::MAX`: süresiz
    pub valid: u32,
    pub preferred: u32,
}

/// Yönlendirici ilanı
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RouterAdvert {
    pub hop_limit: u8,
    /// Varsayılan yönlendirici olarak geçerlilik süresi (sn, 0: değil)
    pub lifetime: u16,
    pub mac: Option<[u8; 6]>,
    pub mtu: Option<u32>,
    pub prefixes: Vec<Prefix>,
    /// (adres, süre sn)
    pub dns: Vec<(Addr, u32)>,
}

/// ICMPv6 iletisinin tamamından (tür 134) ilanı çözer.
pub fn router_advert(p: &[u8]) -> Option<RouterAdvert> {
    if p.len() < 16 {
        return None;
    }
    let be32 = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let mut r = RouterAdvert { hop_limit: p[4], lifetime: u16::from_be_bytes([p[6], p[7]]), mac: link_addr(&p[16..], 1), ..Default::default() };
    for (kind, o) in Options(&p[16..]) {
        match kind {
            3 if o.len() >= 30 && o[0] <= 128 && r.prefixes.len() < 8 => r.prefixes.push(Prefix {
                bits: o[0],
                on_link: o[1] & 0x80 != 0,
                autonomous: o[1] & 0x40 != 0,
                valid: be32(&o[2..]),
                preferred: be32(&o[6..]),
                addr: Addr(o[14..30].try_into().unwrap()),
            }),
            5 if o.len() >= 6 => r.mtu = Some(be32(&o[2..])).filter(|m| *m >= 1280),
            25 if o.len() >= 22 => {
                let life = be32(&o[2..]);
                r.dns.extend(o[6..].chunks_exact(16).take(4).map(|c| (Addr(c.try_into().unwrap()), life)));
            }
            _ => {}
        }
    }
    Some(r)
}

/// Üyelik raporu (MLDv2, tür 143): bütün gruplar "dışlama listesi boş" kipinde
pub fn mld_report(groups: &[Addr]) -> Vec<u8> {
    let mut m = alloc::vec![143, 0, 0, 0, 0, 0];
    m.extend_from_slice(&(groups.len() as u16).to_be_bytes());
    for g in groups {
        m.extend_from_slice(&[4, 0, 0, 0]); // CHANGE_TO_EXCLUDE_MODE
        m.extend_from_slice(&g.0);
    }
    m
}

/// MLD iletisinin önüne gelen sekme başlığı (yönlendirici uyarısı)
pub fn router_alert(payload: &[u8]) -> Vec<u8> {
    let mut p = alloc::vec![ICMP6, 0, 5, 2, 0, 0, 1, 0];
    p.extend_from_slice(payload);
    p
}
