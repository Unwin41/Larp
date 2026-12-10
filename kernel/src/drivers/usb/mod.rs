//! USB çekirdeği: tanımlayıcılar, aygıt soyutlaması ve sınıf sürücüleri.

pub mod ehci;
pub mod hid;
pub mod hub;
pub mod storage;
pub mod xhci;

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use larp_abi::errno::*;
use log::{debug, info};

use crate::fs::KResult;
use crate::mm;
use crate::sync::{IrqMutex, Mutex};

/// 8 baytlık kontrol isteği.
#[derive(Clone, Copy, Debug)]
pub struct SetupPacket {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

pub const REQ_GET_DESCRIPTOR: u8 = 6;
pub const REQ_SET_CONFIGURATION: u8 = 9;

impl SetupPacket {
    pub fn get_descriptor(kind: u8, index: u8, length: u16) -> Self {
        Self { request_type: 0x80, request: REQ_GET_DESCRIPTOR, value: ((kind as u16) << 8) | index as u16, index: 0, length }
    }

    pub fn to_bytes(&self) -> [u8; 8] {
        let v = self.value.to_le_bytes();
        let i = self.index.to_le_bytes();
        let l = self.length.to_le_bytes();
        [self.request_type, self.request, v[0], v[1], i[0], i[1], l[0], l[1]]
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DeviceDescriptor {
    pub usb_version: u16,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub max_packet0: u8,
    pub vendor: u16,
    pub product: u16,
    pub manufacturer_str: u8,
    pub product_str: u8,
    pub num_configs: u8,
}

impl DeviceDescriptor {
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 18 || b[1] != 1 {
            return None;
        }
        Some(Self {
            usb_version: u16::from_le_bytes([b[2], b[3]]),
            class: b[4],
            subclass: b[5],
            protocol: b[6],
            max_packet0: b[7],
            vendor: u16::from_le_bytes([b[8], b[9]]),
            product: u16::from_le_bytes([b[10], b[11]]),
            manufacturer_str: b[14],
            product_str: b[15],
            num_configs: b[17],
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EndpointInfo {
    pub address: u8,
    pub attributes: u8,
    pub max_packet: u16,
    pub interval: u8,
}

impl EndpointInfo {
    pub fn is_in(&self) -> bool {
        self.address & 0x80 != 0
    }
    /// 2 = bulk, 3 = kesme
    pub fn kind(&self) -> u8 {
        self.attributes & 3
    }
}

#[derive(Clone, Debug)]
pub struct InterfaceInfo {
    pub number: u8,
    pub alt: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub endpoints: Vec<EndpointInfo>,
}

/// Aygıtın denetleyiciye giden yolu.
#[derive(Clone, Copy, Debug)]
pub struct Route {
    /// Kök port (1'den başlar)
    pub root_port: u8,
    /// xHCI yol dizgesi: her hub katmanı için 4 bit port numarası
    pub route: u32,
    /// Kök porta göre derinlik (0 = doğrudan kök portta)
    pub depth: u8,
    /// Düşük/tam hızlı aygıt yüksek hızlı bir hub arkasındaysa (hub yuvası, hub portu)
    pub tt: Option<(u8, u8)>,
}

impl Route {
    pub fn root(port: u8) -> Route {
        Route { root_port: port, route: 0, depth: 0, tt: None }
    }

    /// Bu yoldaki hub'ın `port` numaralı portundaki aygıtın yolu.
    pub fn child(&self, port: u8) -> Route {
        Route {
            root_port: self.root_port,
            route: self.route | ((port.min(15) as u32) << (4 * self.depth as u32)),
            depth: self.depth + 1,
            tt: self.tt,
        }
    }

    /// İnsan için yol: "3", "3.2", "3.2.4"
    pub fn path(&self) -> String {
        let mut s = alloc::format!("{}", self.root_port);
        for i in 0..self.depth {
            let p = (self.route >> (4 * i as u32)) & 0xF;
            s.push_str(&alloc::format!(".{p}"));
        }
        s
    }
}

/// Hub özellikleri (xHCI yuva bağlamına yazılır)
#[derive(Clone, Copy, Debug)]
pub struct HubInfo {
    pub ports: u8,
    pub think_time: u8,
    pub mtt: bool,
}

/// USB denetleyicisi (xHCI, EHCI): aygıt adresleme ve aktarımlar.
pub trait Host: Send + Sync {
    /// Kontrol aktarımı (EP0); veri aşaması aygıtın DMA sayfasını kullanır.
    fn control(&self, dev: &UsbDevice, setup: SetupPacket, data_out: Option<&[u8]>) -> KResult<usize>;
    /// Bulk/kesme uç noktasını hazırlar; aktarımlarda kullanılacak tanıtıcıyı döner.
    fn configure_endpoint(&self, dev: &UsbDevice, ep: &EndpointInfo) -> KResult<u8>;
    /// Aktarım başlatır; beklemede kullanılacak jetonu döner.
    fn queue_transfer(&self, dev: &UsbDevice, ep: u8, phys: u64, len: usize, dir_in: bool) -> KResult<u64>;
    /// Aktarımı bekler (`timeout_ms` = 0: süresiz). `None`: zaman aşımı (aktarım
    /// sürer, yeniden beklenebilir); `Some`: aktarılan bayt ya da hata.
    fn wait(&self, token: u64, len: usize, timeout_ms: u64) -> Option<KResult<usize>>;
    /// Sıfırlanmış aygıtı adresler, aygıt tanımlayıcısını okur.
    fn address(self: Arc<Self>, route: Route, speed: u8) -> KResult<Arc<UsbDevice>>;
    /// Çıkarılan aygıtın kaynaklarını bırakır.
    fn release(&self, dev: &UsbDevice);
    fn name(&self) -> &'static str;
}

pub struct UsbDevice {
    pub ctrl: Arc<dyn Host>,
    /// xHCI'de yuva, EHCI'de USB adresi
    pub slot: u8,
    /// Kök port
    pub port: u8,
    /// Okunur yol ("3.2")
    pub path: String,
    pub route: Route,
    pub hub: IrqMutex<Option<HubInfo>>,
    /// 1 FS, 2 LS, 3 HS, 4+ SS
    pub speed: u8,
    /// Kontrol aktarımları için DMA sayfası
    pub buf_phys: u64,
    pub lock: Mutex<()>,
    pub desc: IrqMutex<DeviceDescriptor>,
}

impl UsbDevice {
    pub fn control_in(&self, setup: SetupPacket) -> KResult<Vec<u8>> {
        let _g = self.lock.lock();
        let n = self.ctrl.control(self, setup, None)?;
        let mut v = alloc::vec![0u8; n];
        unsafe { core::ptr::copy_nonoverlapping(mm::phys_to_virt(self.buf_phys) as *const u8, v.as_mut_ptr(), n) };
        Ok(v)
    }

    pub fn control_out(&self, setup: SetupPacket, data: &[u8]) -> KResult<()> {
        let _g = self.lock.lock();
        self.ctrl.control(self, setup, if data.is_empty() { None } else { Some(data) }).map(|_| ())
    }

    pub fn configure_endpoint(&self, ep: &EndpointInfo) -> KResult<u8> {
        self.ctrl.configure_endpoint(self, ep)
    }

    /// Eşzamanlı bulk/kesme aktarımı (`timeout_ms` = 0: süresiz).
    pub fn transfer(&self, ep: u8, phys: u64, len: usize, dir_in: bool, timeout_ms: u64) -> KResult<usize> {
        let t = self.ctrl.queue_transfer(self, ep, phys, len, dir_in)?;
        self.ctrl.wait(t, len, timeout_ms).ok_or(ETIMEDOUT)?
    }

    /// Denetleyiciyi tanıtan anahtar (/proc/usb kayıtları için)
    fn host_key(&self) -> usize {
        Arc::as_ptr(&self.ctrl) as *const () as usize
    }

    /// UTF-16 dize tanımlayıcısını okur.
    pub fn string(&self, index: u8) -> Option<String> {
        if index == 0 {
            return None;
        }
        let b = self.control_in(SetupPacket { index: 0x0409, ..SetupPacket::get_descriptor(3, index, 255) }).ok()?;
        if b.len() < 2 {
            return None;
        }
        let n = (b[0] as usize).min(b.len());
        let utf16: Vec<u16> = b[2..n].chunks(2).filter(|c| c.len() == 2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        Some(String::from_utf16_lossy(&utf16).trim().into())
    }

    /// İlk yapılandırmayı okur, etkinleştirir ve arayüzleri döner.
    pub fn set_first_config(&self) -> KResult<Vec<InterfaceInfo>> {
        let head = self.control_in(SetupPacket::get_descriptor(2, 0, 9))?;
        if head.len() < 9 {
            return Err(EIO);
        }
        let total = u16::from_le_bytes([head[2], head[3]]).min(4096);
        let config_value = head[5];
        let raw = self.control_in(SetupPacket::get_descriptor(2, 0, total))?;
        let mut ifaces: Vec<InterfaceInfo> = Vec::new();
        let mut off = 0;
        while off + 2 <= raw.len() {
            let len = raw[off] as usize;
            if len < 2 || off + len > raw.len() {
                break;
            }
            let d = &raw[off..off + len];
            match d[1] {
                4 if len >= 9 => ifaces.push(InterfaceInfo {
                    number: d[2],
                    alt: d[3],
                    class: d[5],
                    subclass: d[6],
                    protocol: d[7],
                    endpoints: Vec::new(),
                }),
                5 if len >= 7 => {
                    if let Some(i) = ifaces.last_mut() {
                        i.endpoints.push(EndpointInfo {
                            address: d[2],
                            attributes: d[3],
                            max_packet: u16::from_le_bytes([d[4], d[5]]),
                            interval: d[6],
                        });
                    }
                }
                _ => {}
            }
            off += len;
        }
        self.control_out(
            SetupPacket { request_type: 0, request: REQ_SET_CONFIGURATION, value: config_value as u16, index: 0, length: 0 },
            &[],
        )?;
        Ok(ifaces.into_iter().filter(|i| i.alt == 0).collect())
    }
}

fn speed_name(s: u8) -> &'static str {
    match s {
        1 => "12 Mbit/s",
        2 => "1.5 Mbit/s",
        3 => "480 Mbit/s",
        4 => "5 Gbit/s",
        _ => "10+ Gbit/s",
    }
}

/// Bağlı aygıtlar (/proc/usb): (denetleyici, yuva, satır)
static DEVICES: IrqMutex<Vec<(usize, u8, String)>> = IrqMutex::new(Vec::new());

/// /proc/usb
pub fn describe() -> String {
    let mut v: Vec<String> = DEVICES.lock().iter().map(|(_, _, l)| l.clone()).collect();
    v.sort();
    let mut s = String::new();
    for l in v {
        s.push_str(&l);
        s.push('\n');
    }
    s
}

/// Yeni numaralandırılmış bir aygıtı uygun sınıf sürücüsüne bağlar.
pub fn attach(dev: &Arc<UsbDevice>) {
    let d = *dev.desc.lock();
    let product = dev.string(d.product_str).unwrap_or_default();
    let maker = dev.string(d.manufacturer_str).unwrap_or_default();
    let mut classes = String::new();
    info!(
        "USB          : port {} {:04x}:{:04x} {} {} ({})",
        dev.path,
        d.vendor,
        d.product,
        maker,
        product,
        speed_name(dev.speed)
    );
    let ifaces = match dev.set_first_config() {
        Ok(i) => i,
        Err(e) => {
            debug!("USB: yapılandırma okunamadı ({})", larp_abi::errno::describe(e));
            return;
        }
    };
    for iface in &ifaces {
        classes.push_str(&alloc::format!(" {:02x}:{:02x}:{:02x}", iface.class, iface.subclass, iface.protocol));
    }
    DEVICES.lock().push((
        dev.host_key(),
        dev.slot,
        alloc::format!(
            "{:<8} {:04x}:{:04x} sınıf {:02x}{} yuva {:<3} {:<10} {} {}",
            dev.path, d.vendor, d.product, d.class, classes, dev.slot, speed_name(dev.speed), maker, product
        ),
    ));
    for iface in ifaces {
        match (iface.class, iface.subclass, iface.protocol) {
            (9, _, _) => hub::attach(dev.clone(), &iface),
            (3, _, _) => hid::attach(dev.clone(), &iface),
            (8, 6, 0x50) => storage::attach(dev.clone(), &iface, &product),
            (c, s, p) => debug!("USB: desteklenmeyen arayüz sınıfı {c:02x}:{s:02x}:{p:02x}"),
        }
    }
}

/// Çıkarılan aygıtın yuvasını kapatır; sınıf sürücülerinin bekleyen
/// aktarımları hata alıp kendiliğinden biter.
pub fn detach(dev: &Arc<UsbDevice>) {
    let key = dev.host_key();
    DEVICES.lock().retain(|(c, s, _)| !(*c == key && *s == dev.slot));
    dev.ctrl.release(dev);
}

pub fn init() {
    xhci::init();
    ehci::init();
}
