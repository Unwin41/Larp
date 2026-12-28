//! IPv6: paket gönderme ve alma, komşu bulma (NDP), kendiliğinden adres alma
//! (SLAAC), ICMPv6 ve çoklu yayın üyeliği (MLDv2).
//!
//! Her arayüz MAC'inden türetilen bir `fe80::` adresi alır; yönlendirici bir
//! /64 öneki duyurursa o ağda da rastgele bir adres kurar (MAC dışarı
//! sızmaz). Yeni adres kullanılmadan önce ağda başkasında olup olmadığı
//! sorulur (DAD). İleti biçimleri `ip6wire` modülündedir.

use alloc::sync::Arc;
use alloc::vec::Vec;

use larp_abi::errno::*;
use larp_abi::net::{Addr, Addr6, NetInfo};
use log::{info, warn};

use super::frag::{self, Reassembler};
use super::ip::{self, TCP, UDP};
use super::ip6wire::{self as wire, ALL_NODES, ALL_ROUTERS, Body, HEADER, ICMP6};
use super::{Interface, Mac, transport_checksum};
use crate::fs::KResult;
use crate::sync::IrqMutex;

const ETHERTYPE: u16 = 0x86DD;
/// Adres denetiminde (DAD) yanıt bekleme süresi
const DAD_MS: u64 = 1000;
/// Komşunun erişilebilir sayıldığı süre; sonra kullanılırken yeniden sorulur
const REACHABLE_MS: u64 = 30_000;
const NEIGHBOR_TTL_MS: u64 = 10 * 60 * 1000;
const MAX_NEIGHBORS: usize = 256;
const MAX_PENDING: usize = 64;
const MAX_PROBES: u8 = 3;
const FOREVER: u64 = u64::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AddrState {
    /// Denetim sorusu henüz gönderilmedi / gönderildi (ne zaman)
    New,
    Checking(u64),
    Ready,
    Conflict,
}

#[derive(Clone, Copy)]
struct Own {
    addr: Addr,
    prefix: u8,
    state: AddrState,
    valid: u64,
    preferred: u64,
}

/// Arayüzün IPv6 durumu
pub struct State {
    link: bool,
    addrs: Vec<Own>,
    /// Doğrudan bağlı ağlar: (önek, uzunluk, geçerlilik)
    onlink: Vec<(Addr, u8, u64)>,
    routers: Vec<(Addr, u64)>,
    dns: Vec<(Addr, u64)>,
    mtu: usize,
    hops: u8,
    /// Kalan yönlendirici isteği sayısı ve sıradakinin zamanı
    solicit: (u8, u64),
}

impl State {
    pub const fn new() -> State {
        State {
            link: false,
            addrs: Vec::new(),
            onlink: Vec::new(),
            routers: Vec::new(),
            dns: Vec::new(),
            mtu: 1500,
            hops: 64,
            solicit: (0, 0),
        }
    }

    fn own(&self, a: &Addr) -> Option<&Own> {
        self.addrs.iter().find(|o| o.addr == *a)
    }

    fn ready(&self, a: &Addr) -> bool {
        self.own(a).is_some_and(|o| o.state == AddrState::Ready)
    }

    /// `dst`'ye giderken kullanılacak kaynak adres (RFC 6724'ün özü)
    fn source(&self, dst: &Addr) -> Option<Addr> {
        let now = crate::time::uptime_ms();
        let local = dst.is_link_local() || dst.0[0] == 0xFF && dst.0[1] & 15 <= 2;
        self.addrs
            .iter()
            .filter(|o| o.state == AddrState::Ready && o.addr.is_link_local() == local)
            .max_by_key(|o| (o.preferred > now, o.addr.is_global6() == dst.is_global6(), o.addr.same_prefix(dst, o.prefix)))
            .map(|o| o.addr)
    }
}

struct Neighbor {
    addr: Addr,
    mac: Mac,
    iface: Arc<Interface>,
    /// Son doğrulama ve kullanım
    confirmed: u64,
    probes: u8,
    probed: u64,
}

struct Pending {
    iface: Arc<Interface>,
    hop: Addr,
    packet: Vec<u8>,
    at: u64,
    asked: u64,
}

static NEIGHBORS: IrqMutex<Vec<Neighbor>> = IrqMutex::new(Vec::new());
static PENDING: IrqMutex<Vec<Pending>> = IrqMutex::new(Vec::new());
static REASM: IrqMutex<Reassembler> = IrqMutex::new(Reassembler::new());
/// Yol MTU'su Ethernet'inkinden küçük olan hedefler: (hedef, MTU, son geçerlilik)
static PATH_MTU: IrqMutex<Vec<(Addr, usize, u64)>> = IrqMutex::new(Vec::new());

fn now() -> u64 {
    crate::time::uptime_ms()
}

/// `s` saniye sonrası; `u32::MAX` süresizdir.
fn after(s: u32) -> u64 {
    if s == u32::MAX { FOREVER } else { now() + s as u64 * 1000 }
}

// ───────────────────────────── Yönlendirme ─────────────────────────────

/// Bu adres bizim mi (denetimi bitmiş)?
pub fn is_local(a: &Addr) -> bool {
    *a == Addr::LOOPBACK6 || super::interfaces().iter().any(|i| i.v6.lock().ready(a))
}

/// İnternete IPv6 ile çıkılabiliyor mu (genel adres ve yönlendirici var)?
pub fn online() -> bool {
    super::interfaces().iter().any(|i| {
        let v = i.v6.lock();
        !v.routers.is_empty() && v.addrs.iter().any(|o| o.state == AddrState::Ready && o.addr.is_global6())
    })
}

/// Hedefe giden yol: (arayüz, sonraki durak, kaynak adres)
fn route(dst: &Addr) -> Option<(Arc<Interface>, Addr, Addr)> {
    let list = super::interfaces();
    let via = |i: &Arc<Interface>, hop: Addr| i.v6.lock().source(dst).map(|s| (i.clone(), hop, s));
    if dst.is_link_local() || dst.is_multicast() {
        // Hangi ağda olduğu biliniyorsa oradan
        let known = NEIGHBORS.lock().iter().find(|n| n.addr == *dst).map(|n| n.iface.clone());
        return known.iter().chain(&list).find_map(|i| via(i, *dst));
    }
    let on = list.iter().filter(|i| i.v6.lock().onlink.iter().any(|p| p.0.same_prefix(dst, p.1)));
    on.into_iter().find_map(|i| via(i, *dst)).or_else(|| {
        list.iter().find_map(|i| {
            let r = i.v6.lock().routers.first().map(|r| r.0)?;
            via(i, r)
        })
    })
}

pub fn source_for(dst: &Addr) -> Option<Addr> {
    if is_local(dst) { Some(*dst) } else { route(dst).map(|r| r.2) }
}

/// Hedefe parçalanmadan giden en büyük paket
pub fn path_mtu(dst: &Addr) -> usize {
    if is_local(dst) {
        return 1500;
    }
    let link = route(dst).map_or(1500, |r| r.0.v6.lock().mtu);
    PATH_MTU.lock().iter().find(|p| p.0 == *dst).map_or(link, |p| link.min(p.1))
}

// ───────────────────────────── Gönderme ─────────────────────────────

/// Paket gönderir. `src` verilmezse yönlendirmeyle seçilir.
pub fn send(src: Option<Addr>, dst: Addr, proto: u8, payload: &[u8]) -> KResult<()> {
    if payload.len() > frag::MAX_PAYLOAD {
        return Err(EMSGSIZE);
    }
    if is_local(&dst) {
        ip::loop_back(wire::build(&src.unwrap_or(dst), &dst, proto, 64, payload));
        return Ok(());
    }
    let (iface, hop, chosen) = route(&dst).ok_or(ENETUNREACH)?;
    let src = src.unwrap_or(chosen);
    if src == Addr::LOOPBACK6 {
        return Err(EINVAL);
    }
    let hops = iface.v6.lock().hops;
    let mtu = path_mtu(&dst);
    if HEADER + payload.len() <= mtu {
        return send_via(&iface, hop, wire::build(&src, &dst, proto, hops, payload));
    }
    let id = crate::fs::devfs::random_u64() as u32;
    for (off, more, range) in frag::split(payload.len(), (mtu - HEADER - 8) & !7) {
        let part = wire::fragment(proto, id, off, more, &payload[range]);
        send_via(&iface, hop, wire::build(&src, &dst, 44, hops, &part))?;
    }
    Ok(())
}

/// Paketi komşuya verir; Ethernet adresi bilinmiyorsa bekletip sorar.
fn send_via(iface: &Arc<Interface>, hop: Addr, packet: Vec<u8>) -> KResult<()> {
    if hop.is_multicast() {
        return iface.send_eth(wire::multicast_mac(&hop), ETHERTYPE, &packet);
    }
    let t = now();
    let mut probe = false;
    let mac = NEIGHBORS.lock().iter_mut().find(|n| n.addr == hop).map(|n| {
        if t - n.confirmed > REACHABLE_MS && t - n.probed >= 1000 {
            (n.probes, n.probed, probe) = (n.probes + 1, t, true);
        }
        n.mac
    });
    match mac {
        Some(mac) => {
            if probe {
                solicit(iface, hop, Some(mac));
            }
            iface.send_eth(mac, ETHERTYPE, &packet)
        }
        None => {
            let ask = {
                let mut p = PENDING.lock();
                let ask = !p.iter().any(|x| x.hop == hop);
                if p.len() >= MAX_PENDING {
                    p.remove(0);
                }
                p.push(Pending { iface: iface.clone(), hop, packet, at: t, asked: t });
                ask
            };
            if ask {
                solicit(iface, hop, None);
            }
            Ok(())
        }
    }
}

/// ICMPv6 iletisini sağlama toplamını hesaplayıp doğrudan arayüzden gönderir
/// (komşu bulma iletileri: durak sınırı 255).
fn send_nd(iface: &Interface, src: Addr, dst: Addr, mac: Mac, mut m: Vec<u8>) {
    sign(&src, &dst, &mut m);
    let _ = iface.send_eth(mac, ETHERTYPE, &wire::build(&src, &dst, ICMP6, 255, &m));
}

fn sign(src: &Addr, dst: &Addr, m: &mut [u8]) {
    m[2..4].fill(0);
    let c = transport_checksum(&src.0, &dst.0, ICMP6, m);
    m[2..4].copy_from_slice(&c.to_be_bytes());
}

fn option(m: &mut Vec<u8>, kind: u8, mac: Mac) {
    m.extend_from_slice(&[kind, 1]);
    m.extend_from_slice(&mac);
}

/// Komşu isteği. `mac` biliniyorsa yalnızca ona sorulur.
fn solicit(iface: &Interface, target: Addr, mac: Option<Mac>) {
    let Some(src) = iface.v6.lock().source(&target) else { return };
    let dst = if mac.is_some() { target } else { wire::solicited_node(&target) };
    let mut m = alloc::vec![135, 0, 0, 0, 0, 0, 0, 0];
    m.extend_from_slice(&target.0);
    option(&mut m, 1, iface.mac());
    send_nd(iface, src, dst, mac.unwrap_or(wire::multicast_mac(&dst)), m);
}

/// Komşu ilanı: `target` bizim adresimizdir.
fn advertise(iface: &Interface, target: Addr, dst: Addr, mac: Mac, solicited: bool) {
    let mut m = alloc::vec![136, 0, 0, 0, 0x20 | (solicited as u8) << 6, 0, 0, 0];
    m.extend_from_slice(&target.0);
    option(&mut m, 2, iface.mac());
    send_nd(iface, target, dst, mac, m);
}

/// Dinlediğimiz grupları yönlendiricilere ve anahtarlara bildirir.
fn report_groups(iface: &Interface) {
    let (src, groups) = {
        let v = iface.v6.lock();
        let mut g: Vec<Addr> = v.addrs.iter().map(|o| wire::solicited_node(&o.addr)).collect();
        g.sort_unstable();
        g.dedup();
        (v.source(&wire::MLD_ROUTERS).unwrap_or(Addr::ANY), g)
    };
    if groups.is_empty() {
        return;
    }
    let mut m = wire::mld_report(&groups);
    sign(&src, &wire::MLD_ROUTERS, &mut m);
    let p = wire::build(&src, &wire::MLD_ROUTERS, 0, 1, &wire::router_alert(&m));
    let _ = iface.send_eth(wire::multicast_mac(&wire::MLD_ROUTERS), ETHERTYPE, &p);
}

/// Hata iletisi (`info`: tür 1'de 0, tür 4'te sorunlu baytın yeri). Hatalara,
/// çoklu yayına ve kaynağı belirsiz paketlere gönderilmez.
fn send_error(h: &wire::Header, kind: u8, code: u8, info: u32, orig: &[u8]) {
    if h.src.is_any() || h.src.is_multicast() || h.dst.is_multicast() || h.next == ICMP6 || !super::icmp::allow_error() {
        return;
    }
    let mut m = alloc::vec![kind, code, 0, 0];
    m.extend_from_slice(&info.to_be_bytes());
    m.extend_from_slice(&orig[..orig.len().min(1280 - HEADER - 8)]);
    sign(&h.dst, &h.src, &mut m);
    let _ = send(Some(h.dst), h.src, ICMP6, &m);
}

// ───────────────────────────── Alma ─────────────────────────────

pub fn handle(iface: &Arc<Interface>, p: &[u8], src_mac: Mac) {
    let Some(h) = wire::parse(p) else { return };
    // Hattan gelemeyecek adresler
    if h.src.is_multicast() || h.src.is_v4() || h.dst.is_v4() || h.src == Addr::LOOPBACK6 || h.dst == Addr::LOOPBACK6 {
        return;
    }
    let for_us = {
        let v = iface.v6.lock();
        h.dst == ALL_NODES || v.addrs.iter().any(|o| o.addr == h.dst || wire::solicited_node(&o.addr) == h.dst)
    };
    if for_us {
        deliver(Some((iface, src_mac)), &h, &p[..HEADER + h.len]);
    }
}

/// Yerel döngüden gelen paket
pub fn handle_loopback(p: &[u8]) {
    if let Some(h) = wire::parse(p) {
        deliver(None, &h, p);
    }
}

fn deliver(from: Option<(&Arc<Interface>, Mac)>, h: &wire::Header, p: &[u8]) {
    match wire::body(h.next, &p[HEADER..]) {
        Body::Payload { proto, data } => dispatch(from, h, proto, data, p),
        Body::Fragment { next, id, offset, more, data } => {
            // Sonuncu dışındaki parçalar 8'in katıdır.
            if more && data.len() % 8 != 0 {
                return;
            }
            let whole = REASM.lock().add((h.src, h.dst, id, next), offset, more, data, now());
            if let Some(d) = whole
                && let Body::Payload { proto, data } = wire::body(next, &d)
            {
                dispatch(from, h, proto, data, p);
            }
        }
        Body::Unknown(code) => send_error(h, 4, code, HEADER as u32, p),
        Body::Drop => {}
    }
}

fn dispatch(from: Option<(&Arc<Interface>, Mac)>, h: &wire::Header, proto: u8, data: &[u8], orig: &[u8]) {
    match proto {
        ICMP6 => icmp(from, h, data),
        TCP if !h.dst.is_multicast() => super::tcp::handle(h.src, h.dst, data),
        UDP => {
            if !super::udp::handle(h.src, h.dst, data) {
                send_error(h, 1, 4, 0, orig);
            }
        }
        TCP => {}
        _ => send_error(h, 4, 1, 6, orig),
    }
}

fn icmp(from: Option<(&Arc<Interface>, Mac)>, h: &wire::Header, p: &[u8]) {
    if p.len() < 8 || transport_checksum(&h.src.0, &h.dst.0, ICMP6, p) != 0 {
        return;
    }
    match p[0] {
        1 => {
            let err = match p[1] {
                0 => ENETUNREACH,
                4 => ECONNREFUSED,
                _ => EHOSTUNREACH,
            };
            if let Some((proto, dst, sport, dport)) = quoted(&p[8..]) {
                match proto {
                    UDP => super::udp::on_unreachable(sport, dst, dport, err),
                    TCP => super::tcp::on_unreachable(sport, dst, dport, err),
                    _ => {}
                }
            }
        }
        2 => {
            let mtu = u32::from_be_bytes([p[4], p[5], p[6], p[7]]) as usize;
            if let Some((_, dst, _, _)) = quoted(&p[8..])
                && mtu < 1500
            {
                let mtu = mtu.max(1280);
                let mut l = PATH_MTU.lock();
                l.retain(|x| x.0 != dst && x.2 > now());
                if l.len() < 64 {
                    l.push((dst, mtu, now() + 600_000));
                }
                drop(l);
                super::tcp::on_too_big(dst, mtu - 60);
            }
        }
        128 => {
            let mut r = p.to_vec();
            r[0] = 129;
            let src = if h.dst.is_multicast() { source_for(&h.src) } else { Some(h.dst) };
            if let Some(src) = src {
                sign(&src, &h.src, &mut r);
                let _ = send(Some(src), h.src, ICMP6, &r);
            }
        }
        129 => super::icmp::deliver_echo(h.src, p),
        130 => {
            if let Some((i, _)) = from {
                report_groups(i);
            }
        }
        // Komşu bulma: başka ağdan gelmiş olamaz (durak sınırı 255)
        133..=137 if h.hops == 255 && p[1] == 0 => {
            if let Some((i, mac)) = from {
                match p[0] {
                    134 if h.src.is_link_local() => on_router(i, h.src, mac, p),
                    135 if p.len() >= 24 => on_solicit(i, h, mac, p),
                    136 if p.len() >= 24 => on_advert(i, mac, p),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// Hata iletisinin içindeki, bizim gönderdiğimiz paket: (protokol, hedef, portlar)
fn quoted(p: &[u8]) -> Option<(u8, Addr, u16, u16)> {
    if p.len() < HEADER || p[0] >> 4 != 6 {
        return None;
    }
    let src = Addr(p[8..24].try_into().unwrap());
    let dst = Addr(p[24..40].try_into().unwrap());
    if !is_local(&src) {
        return None;
    }
    let (next, d) = match wire::body(p[6], &p[HEADER..]) {
        Body::Payload { proto, data } => (proto, data),
        Body::Fragment { next, offset: 0, data, .. } => (next, data),
        _ => return Some((0, dst, 0, 0)),
    };
    let port = |i: usize| d.get(i..i + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
    Some((next, dst, port(0), port(2)))
}

/// Komşuyu kaydeder ve onu bekleyen paketleri gönderir.
fn learn(iface: &Arc<Interface>, addr: Addr, mac: Mac, confirmed: bool) {
    if addr.is_any() || addr.is_multicast() || mac[0] & 1 != 0 {
        return;
    }
    let t = now();
    let at = if confirmed { t } else { t.saturating_sub(REACHABLE_MS + 1) };
    {
        let mut l = NEIGHBORS.lock();
        match l.iter_mut().find(|n| n.addr == addr) {
            Some(n) => {
                if confirmed || n.mac != mac {
                    (n.confirmed, n.probes) = (at, 0);
                }
                n.mac = mac;
                n.iface = iface.clone();
            }
            None => {
                if l.len() >= MAX_NEIGHBORS {
                    // En eski doğrulananı çıkar
                    if let Some(i) = (0..l.len()).min_by_key(|&i| l[i].confirmed) {
                        l.swap_remove(i);
                    }
                }
                l.push(Neighbor { addr, mac, iface: iface.clone(), confirmed: at, probes: 0, probed: 0 });
            }
        }
    }
    let ready: Vec<Pending> = {
        let mut p = PENDING.lock();
        p.extract_if(.., |x| x.hop == addr).collect()
    };
    for p in ready {
        let _ = p.iface.send_eth(mac, ETHERTYPE, &p.packet);
    }
}

/// Komşu isteği: bizim adresimizi soruyorsa yanıtla.
fn on_solicit(iface: &Arc<Interface>, h: &wire::Header, src_mac: Mac, p: &[u8]) {
    let target = Addr(p[8..24].try_into().unwrap());
    let state = iface.v6.lock().own(&target).map(|o| o.state);
    match state {
        Some(AddrState::Ready) if h.src.is_any() => {
            advertise(iface, target, ALL_NODES, wire::multicast_mac(&ALL_NODES), false);
        }
        Some(AddrState::Ready) => {
            let mac = wire::link_addr(&p[24..], 1).unwrap_or(src_mac);
            learn(iface, h.src, mac, false);
            advertise(iface, target, h.src, mac, true);
        }
        // Başkası da aynı adresi denetliyor (kendi sorumuz geri gelmediyse)
        Some(AddrState::Checking(_)) if h.src.is_any() && src_mac != iface.mac() => conflict(iface, target),
        _ => {}
    }
}

fn on_advert(iface: &Arc<Interface>, src_mac: Mac, p: &[u8]) {
    let target = Addr(p[8..24].try_into().unwrap());
    if iface.v6.lock().own(&target).is_some() {
        if src_mac != iface.mac() {
            conflict(iface, target);
        }
        return;
    }
    let (solicited, over) = (p[4] & 0x40 != 0, p[4] & 0x20 != 0);
    let known = NEIGHBORS.lock().iter().find(|n| n.addr == target).map(|n| n.mac);
    let waiting = PENDING.lock().iter().any(|x| x.hop == target);
    let mac = wire::link_addr(&p[24..], 2).unwrap_or(src_mac);
    // İstemediğimiz ilanlar tabloya yeni komşu ekleyemez.
    if known == Some(mac) || waiting || known.is_some() && over {
        learn(iface, target, mac, solicited);
    }
}

/// Adres başkasında çıktı: denetimdeyse bırakılır.
fn conflict(iface: &Interface, addr: Addr) {
    let mut v = iface.v6.lock();
    let Some(o) = v.addrs.iter_mut().find(|o| o.addr == addr && o.state != AddrState::Conflict) else { return };
    if o.state == AddrState::Ready {
        warn!("{}: {addr} ağdaki başka bir aygıtta da var", iface.name);
        return;
    }
    warn!("{}: {addr} kullanımda, bırakıldı", iface.name);
    if addr.is_link_local() {
        o.state = AddrState::Conflict;
    } else {
        // Aynı ağda başka bir rastgele adres dene
        (o.addr, o.state) = (random_host(&addr), AddrState::New);
    }
}

/// Önekin içinde rastgele adres
fn random_host(prefix: &Addr) -> Addr {
    let mut a = *prefix;
    a.0[8..].copy_from_slice(&crate::fs::devfs::random_u64().to_be_bytes());
    // Ayrılmış kimliklerden (hepsi 0, fdff:…) uzak dur
    a.0[8] = a.0[8] & 0x7F | 1;
    a
}

fn on_router(iface: &Arc<Interface>, src: Addr, src_mac: Mac, p: &[u8]) {
    let Some(ra) = wire::router_advert(p) else { return };
    learn(iface, src, ra.mac.unwrap_or(src_mac), false);
    let t = now();
    let mut v = iface.v6.lock();
    v.solicit.0 = 0;
    v.routers.retain(|r| r.0 != src);
    if ra.lifetime > 0 && v.routers.len() < 4 {
        v.routers.push((src, after(ra.lifetime as u32)));
    }
    if ra.hop_limit != 0 {
        v.hops = ra.hop_limit;
    }
    if let Some(m) = ra.mtu {
        v.mtu = (m as usize).min(1500);
    }
    for (a, life) in ra.dns {
        v.dns.retain(|d| d.0 != a);
        if life > 0 && v.dns.len() < 4 {
            v.dns.push((a, after(life)));
        }
    }
    for x in ra.prefixes {
        if x.addr.is_link_local() || x.addr.is_multicast() || x.preferred > x.valid {
            continue;
        }
        if x.on_link {
            v.onlink.retain(|o| (o.0, o.1) != (x.addr, x.bits));
            if x.valid > 0 && v.onlink.len() < 16 {
                v.onlink.push((x.addr, x.bits, after(x.valid)));
            }
        }
        if !x.autonomous || x.bits != 64 {
            continue;
        }
        let room = v.addrs.len() < 4;
        match v.addrs.iter_mut().find(|o| o.prefix == 64 && !o.addr.is_link_local() && o.addr.same_prefix(&x.addr, 64)) {
            Some(o) => {
                // Sahte ilan adresi hemen düşüremesin: kalan süre 2 saatin altına inmez.
                let left = o.valid.saturating_sub(t);
                if x.valid > 7200 || after(x.valid) > o.valid {
                    o.valid = after(x.valid);
                } else if left > 7_200_000 {
                    o.valid = t + 7_200_000;
                }
                o.preferred = after(x.preferred);
            }
            None if x.valid > 0 && room => {
                v.addrs.push(Own { addr: random_host(&x.addr), prefix: 64, state: AddrState::New, valid: after(x.valid), preferred: after(x.preferred) });
            }
            None => {}
        }
    }
}

// ───────────────────────────── Zamanlayıcı ─────────────────────────────

/// Ağ zamanlayıcısından çağrılır: adres denetimi, istekler, süresi dolanlar.
pub fn tick(t: u64) {
    for iface in super::interfaces() {
        tick_iface(&iface, t);
    }
    NEIGHBORS.lock().retain(|n| (n.probes <= MAX_PROBES || t - n.probed < 1000) && t.saturating_sub(n.confirmed) < NEIGHBOR_TTL_MS);
    let mut ask = Vec::new();
    PENDING.lock().retain_mut(|p| {
        if t - p.at >= MAX_PROBES as u64 * 1000 {
            return false;
        }
        if t - p.asked >= 1000 {
            p.asked = t;
            if !ask.iter().any(|(_, h)| *h == p.hop) {
                ask.push((p.iface.clone(), p.hop));
            }
        }
        true
    });
    for (i, hop) in ask {
        solicit(&i, hop, None);
    }
    REASM.lock().expire(t);
}

fn tick_iface(iface: &Arc<Interface>, t: u64) {
    let up = iface.dev.link_up();
    let mut check = Vec::new();
    let mut routers = false;
    {
        let mut v = iface.v6.lock();
        if up != v.link {
            // Kablo takıldı ya da çıktı: başka bir ağ olabilir, baştan başla.
            *v = State::new();
            v.link = up;
            if up {
                let addr = wire::link_local(iface.mac());
                v.addrs.push(Own { addr, prefix: 64, state: AddrState::New, valid: FOREVER, preferred: FOREVER });
                v.solicit = (3, t);
            }
        }
        if !up {
            return;
        }
        for o in v.addrs.iter_mut() {
            match o.state {
                AddrState::New => {
                    o.state = AddrState::Checking(t);
                    check.push(o.addr);
                }
                AddrState::Checking(at) if t - at >= DAD_MS => {
                    o.state = AddrState::Ready;
                    if !o.addr.is_link_local() {
                        info!("{}: IPv6 adresi {}/{}", iface.name, o.addr, o.prefix);
                    }
                }
                _ => {}
            }
        }
        v.addrs.retain(|o| o.valid > t);
        v.onlink.retain(|o| o.2 > t);
        v.routers.retain(|o| o.1 > t);
        v.dns.retain(|o| o.1 > t);
        if v.solicit.0 > 0 && t >= v.solicit.1 && v.addrs[0].state == AddrState::Ready {
            v.solicit = (v.solicit.0 - 1, t + 4000);
            routers = true;
        }
    }
    if !check.is_empty() {
        report_groups(iface);
    }
    for a in check {
        let dst = wire::solicited_node(&a);
        let mut m = alloc::vec![135, 0, 0, 0, 0, 0, 0, 0];
        m.extend_from_slice(&a.0);
        send_nd(iface, Addr::ANY, dst, wire::multicast_mac(&dst), m);
    }
    if routers {
        let src = wire::link_local(iface.mac());
        let mut m = alloc::vec![133, 0, 0, 0, 0, 0, 0, 0];
        option(&mut m, 1, iface.mac());
        send_nd(iface, src, ALL_ROUTERS, wire::multicast_mac(&ALL_ROUTERS), m);
        report_groups(iface);
    }
}

// ───────────────────────────── Bilgi ─────────────────────────────

pub fn dns_server() -> Option<Addr> {
    super::interfaces().iter().find_map(|i| i.v6.lock().dns.first().map(|d| d.0))
}

pub fn fill_info(iface: &Interface, n: &mut NetInfo) {
    let v = iface.v6.lock();
    for (slot, o) in n.addr6.iter_mut().zip(&v.addrs) {
        let state = match o.state {
            AddrState::New | AddrState::Checking(_) => 1,
            AddrState::Ready => 2,
            AddrState::Conflict => 3,
        };
        *slot = Addr6 { addr: o.addr, prefix: o.prefix, state };
    }
    n.gateway6 = v.routers.first().map(|r| r.0).unwrap_or_default();
    n.dns6 = v.dns.first().map(|r| r.0).unwrap_or_default();
}
