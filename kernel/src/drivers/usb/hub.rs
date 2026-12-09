//! USB 2.0 hub sınıf sürücüsü.
//!
//! Gerçek bilgisayarların çoğunda klavye, fare ve kart okuyucular kök porta
//! değil anakarttaki bir iç hub'a bağlıdır; bu sürücü olmadan görünmezler.
//! Hub'ın portları açılır, bağlantı değişimleri düzenli yoklanır; yeni aygıt
//! sıfırlanıp xHCI'ye yol dizgesiyle (ve gerekirse işlem çevirici bilgisiyle)
//! adreslenir, sonra olağan sınıf sürücüsüne bağlanır. USB 3 hub'ların
//! SuperSpeed kısmı desteklenmez; aynı hub'ın USB 2 kısmı çalışır.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;

use larp_abi::errno::*;
use log::{debug, info, warn};

use super::{HubInfo, InterfaceInfo, SetupPacket, UsbDevice};
use crate::fs::KResult;

const PORT_RESET: u16 = 4;
const PORT_POWER: u16 = 8;
const C_PORT_CONNECTION: u16 = 16;
const C_PORT_ENABLE: u16 = 17;
const C_PORT_RESET: u16 = 20;

/// Yol dizgesinin taşıyabildiği en çok hub katmanı
const MAX_DEPTH: u8 = 5;

fn set_port_feature(hub: &UsbDevice, port: u8, feature: u16) -> KResult<()> {
    hub.control_out(SetupPacket { request_type: 0x23, request: 3, value: feature, index: port as u16, length: 0 }, &[])
}

fn clear_port_feature(hub: &UsbDevice, port: u8, feature: u16) -> KResult<()> {
    hub.control_out(SetupPacket { request_type: 0x23, request: 1, value: feature, index: port as u16, length: 0 }, &[])
}

/// (wPortStatus, wPortChange)
fn port_status(hub: &UsbDevice, port: u8) -> KResult<(u16, u16)> {
    let b = hub.control_in(SetupPacket { request_type: 0xA3, request: 0, value: 0, index: port as u16, length: 4 })?;
    if b.len() < 4 {
        return Err(EIO);
    }
    Ok((u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]])))
}

pub fn attach(dev: Arc<UsbDevice>, iface: &InterfaceInfo) {
    if dev.speed >= 4 {
        info!("USB hub      : port {} USB 3 (SuperSpeed) kısmı desteklenmiyor", dev.path);
        return;
    }
    if dev.route.depth + 1 >= MAX_DEPTH {
        warn!("USB hub      : port {} çok derin, yok sayıldı", dev.path);
        return;
    }
    let d = match dev.control_in(SetupPacket { request_type: 0xA0, request: 6, value: 0x2900, index: 0, length: 71 }) {
        Ok(d) if d.len() >= 7 => d,
        _ => {
            warn!("USB hub      : port {} tanımlayıcı okunamadı", dev.path);
            return;
        }
    };
    let ports = d[2].min(15);
    let chars = u16::from_le_bytes([d[3], d[4]]);
    let power_good_ms = d[5] as u64 * 2;
    *dev.hub.lock() = Some(HubInfo { ports, think_time: ((chars >> 5) & 3) as u8, mtt: false });
    // Durum değişim uç noktasını yapılandırmak, yuva bağlamındaki hub
    // bilgisini de denetleyiciye bildirir. Değişimler ayrıca yoklanır.
    if let Some(ep) = iface.endpoints.iter().find(|e| e.is_in() && e.kind() == 3)
        && let Err(e) = dev.configure_endpoint(ep)
    {
        warn!("USB hub      : port {} uç noktası yapılandırılamadı ({})", dev.path, describe(e));
        return;
    }
    for p in 1..=ports {
        let _ = set_port_feature(&dev, p, PORT_POWER);
    }
    info!("USB hub      : port {}, {} port{}", dev.path, ports, if dev.speed == 3 { ", 480 Mbit/s" } else { "" });
    crate::task::spawn("usb-hub", move || {
        crate::task::sleep_ms(power_good_ms.max(20) + 50);
        hub_task(dev, ports)
    });
}

/// Port sıfırlar; xHCI hız kodunu döner (1 FS, 2 LS, 3 HS).
fn reset_port(hub: &UsbDevice, port: u8) -> KResult<u8> {
    set_port_feature(hub, port, PORT_RESET)?;
    let start = crate::time::uptime_ms();
    loop {
        crate::task::sleep_ms(10);
        let (st, ch) = port_status(hub, port)?;
        if st & (1 << 4) == 0 && ch & (1 << 4) != 0 {
            let _ = clear_port_feature(hub, port, C_PORT_RESET);
            if st & 1 == 0 || st & 2 == 0 {
                return Err(ENODEV); // sıfırlama sırasında çıkarıldı ya da etkinleşmedi
            }
            return Ok(if st & (1 << 9) != 0 {
                2
            } else if st & (1 << 10) != 0 {
                3
            } else {
                1
            });
        }
        if crate::time::uptime_ms() - start > 500 {
            return Err(ETIMEDOUT);
        }
    }
}

fn hub_task(hub: Arc<UsbDevice>, ports: u8) {
    let mut children: BTreeMap<u8, Arc<UsbDevice>> = BTreeMap::new();
    let mut failures = 0;
    loop {
        for port in 1..=ports {
            let (st, ch) = match port_status(&hub, port) {
                Ok(v) => {
                    failures = 0;
                    v
                }
                Err(_) => {
                    failures += 1;
                    continue;
                }
            };
            if ch & 1 != 0 {
                let _ = clear_port_feature(&hub, port, C_PORT_CONNECTION);
            }
            if ch & 2 != 0 {
                let _ = clear_port_feature(&hub, port, C_PORT_ENABLE);
            }
            let connected = st & 1 != 0;
            // Bağlantı değiştiyse (çıkar-tak) eski aygıt gitmiştir.
            if (!connected || ch & 1 != 0)
                && let Some(old) = children.remove(&port)
            {
                info!("USB: port {} aygıtı çıkarıldı", old.path);
                super::detach(&old);
            }
            if connected && !children.contains_key(&port) {
                crate::task::sleep_ms(100); // bağlantının durulması (USB 2.0 7.1.7.3)
                match attach_child(&hub, port) {
                    Ok(dev) => {
                        super::attach(&dev);
                        children.insert(port, dev);
                    }
                    Err(e) => {
                        debug!("USB port {}.{port}: numaralandırılamadı ({})", hub.path, describe(e));
                        // Aynı hatayı sürekli denememek için kısa bir ara.
                        crate::task::sleep_ms(1000);
                    }
                }
            }
        }
        if failures >= 3 * ports as u32 {
            // Hub yanıt vermiyor: çıkarılmış. Arkasındaki aygıtları da bırak.
            for (_, c) in core::mem::take(&mut children) {
                super::detach(&c);
            }
            info!("USB hub      : port {} çıkarıldı", hub.path);
            return;
        }
        crate::task::sleep_ms(250);
    }
}

fn attach_child(hub: &Arc<UsbDevice>, port: u8) -> KResult<Arc<UsbDevice>> {
    let speed = reset_port(hub, port)?;
    crate::task::sleep_ms(20); // sıfırlama sonrası toparlanma
    let mut route = hub.route.child(port);
    // Yüksek hızlı hub'a takılı düşük/tam hızlı aygıt: bu hub işlem çevirici.
    if hub.speed == 3 && speed != 3 {
        route.tt = Some((hub.slot, port));
    }
    hub.ctrl.clone().address(route, speed)
}

fn describe(e: isize) -> &'static str {
    larp_abi::errno::describe(e)
}
