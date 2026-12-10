//! xHCI (USB 3.x) ana denetleyici sürücüsü.
//!
//! Veri yapıları: aygıt bağlam tablosu (DCBAA), komut halkası, olay halkası ve
//! her uç nokta için bir aktarım halkası. Olaylar ayrı bir görevde işlenir;
//! komut/aktarım tamamlanmaları TRB adresine göre eşleştirilip bekleyenler
//! uyandırılır. Bağlanan aygıtlar "usb-hub" görevinde numaralandırılır.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, Ordering, fence};

use larp_abi::errno::*;
use log::{debug, info, warn};

use super::{Host, Route, DeviceDescriptor, EndpointInfo, SetupPacket, UsbDevice};
use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::sync::{IrqMutex, Mutex, WaitQueue};

// TRB türleri
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_EP: u32 = 12;
const TRB_EVALUATE_CONTEXT: u32 = 13;
const TRB_DISABLE_SLOT: u32 = 10;
const TRB_EV_TRANSFER: u32 = 32;
const TRB_EV_COMMAND: u32 = 33;
const TRB_EV_PORT: u32 = 34;

const CC_SUCCESS: u8 = 1;
const CC_SHORT_PACKET: u8 = 13;

const RING_TRBS: usize = 256;

/// Uç nokta türleri (EP bağlamı)
pub const EP_ISOCH_OUT: u32 = 1;
pub const EP_BULK_OUT: u32 = 2;
pub const EP_INTERRUPT_OUT: u32 = 3;
pub const EP_CONTROL: u32 = 4;
pub const EP_BULK_IN: u32 = 6;
pub const EP_INTERRUPT_IN: u32 = 7;

#[derive(Clone, Copy)]
struct Mmio(u64);

impl Mmio {
    fn r32(self, o: usize) -> u32 {
        unsafe { read_volatile((self.0 + o as u64) as *const u32) }
    }
    fn w32(self, o: usize, v: u32) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u32, v) }
    }
    fn w64(self, o: usize, v: u64) {
        self.w32(o, v as u32);
        self.w32(o + 4, (v >> 32) as u32);
    }
}

/// Üretici halkası (komut ya da aktarım).
struct Ring {
    phys: u64,
    index: usize,
    cycle: bool,
}

impl Ring {
    fn new() -> Option<Ring> {
        let phys = frame::alloc_zeroed()?;
        // Son TRB: başa dönen bağlantı (Toggle Cycle)
        let link = (mm::phys_to_virt(phys) as *mut [u32; 4]).wrapping_add(RING_TRBS - 1);
        unsafe { write_volatile(link, [phys as u32, (phys >> 32) as u32, 0, (TRB_LINK << 10) | (1 << 1)]) };
        Some(Ring { phys, index: 0, cycle: true })
    }

    /// Bir TRB ekler; adresini döner.
    fn push(&mut self, mut trb: [u32; 4]) -> u64 {
        let base = mm::phys_to_virt(self.phys) as *mut [u32; 4];
        trb[3] = (trb[3] & !1) | self.cycle as u32;
        let addr = self.phys + (self.index * 16) as u64;
        unsafe { write_volatile(base.add(self.index), trb) };
        self.index += 1;
        if self.index == RING_TRBS - 1 {
            // Bağlantı TRB'sinin döngü bitini güncelle ve başa dön.
            let link = base.wrapping_add(RING_TRBS - 1);
            unsafe {
                let mut l = read_volatile(link);
                l[3] = (l[3] & !1) | self.cycle as u32;
                write_volatile(link, l);
            }
            self.index = 0;
            self.cycle = !self.cycle;
        }
        addr
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Completion {
    pub code: u8,
    /// Komutlarda yuva kimliği, aktarımlarda kalan (aktarılmayan) bayt
    pub value: u32,
}

pub struct Xhci {
    cap: Mmio,
    op: Mmio,
    rt: Mmio,
    db: Mmio,
    ctx_size: usize,
    max_ports: u8,
    dcbaa: u64,
    cmd: IrqMutex<Ring>,
    event_phys: u64,
    event: IrqMutex<(usize, bool)>,
    results: IrqMutex<BTreeMap<u64, Completion>>,
    wq: WaitQueue,
    port_changes: IrqMutex<VecDeque<u8>>,
    hub_wq: WaitQueue,
    /// (yuva, DCI) → aktarım halkası
    rings: IrqMutex<BTreeMap<(u8, u8), Ring>>,
    pub msi: AtomicBool,
    /// Bir yuvanın girdi bağlamı (fiziksel)
    input_ctx: IrqMutex<BTreeMap<u8, u64>>,
    /// Komut gönderimini sıralar
    cmd_lock: Mutex<()>,
}

static CONTROLLERS: IrqMutex<Vec<Arc<Xhci>>> = IrqMutex::new(Vec::new());

fn irq(_: &mut crate::arch::interrupts::TrapFrame) {
    for c in CONTROLLERS.lock().iter() {
        // IMAN.IP ve USBSTS.EINT'i temizle.
        let iman = c.rt.r32(0x20);
        c.rt.w32(0x20, iman | 1);
        c.op.w32(0x04, 1 << 3);
        c.wq.wake_all();
    }
}

impl Xhci {
    fn portsc_off(port: u8) -> usize {
        0x400 + 0x10 * (port as usize - 1)
    }

    fn ring_doorbell(&self, slot: u8, target: u32) {
        fence(Ordering::SeqCst);
        self.db.w32(slot as usize * 4, target);
    }

    /// Olay halkasını boşaltır (olay görevi).
    fn process_events(&self) {
        let mut ev = self.event.lock();
        let base = mm::phys_to_virt(self.event_phys) as *const [u32; 4];
        let mut any = false;
        loop {
            let trb = unsafe { read_volatile(base.add(ev.0)) };
            if (trb[3] & 1 != 0) != ev.1 {
                break;
            }
            any = true;
            let kind = (trb[3] >> 10) & 0x3F;
            let ptr = trb[0] as u64 | (trb[1] as u64) << 32;
            let code = (trb[2] >> 24) as u8;
            match kind {
                TRB_EV_COMMAND => {
                    self.results.lock().insert(ptr, Completion { code, value: trb[3] >> 24 });
                }
                TRB_EV_TRANSFER => {
                    self.results.lock().insert(ptr, Completion { code, value: trb[2] & 0xFF_FFFF });
                }
                TRB_EV_PORT => {
                    let port = (trb[0] >> 24) as u8;
                    self.port_changes.lock().push_back(port);
                    self.hub_wq.wake_all();
                }
                _ => {}
            }
            ev.0 += 1;
            if ev.0 == RING_TRBS {
                ev.0 = 0;
                ev.1 = !ev.1;
            }
        }
        if any {
            let erdp = self.event_phys + (ev.0 * 16) as u64;
            self.rt.w64(0x20 + 0x18, erdp | (1 << 3));
            drop(ev);
            self.wq.wake_all();
        }
    }

    /// Bir TRB'nin tamamlanmasını bekler (`timeout_ms` = 0: süresiz).
    fn wait_trb(&self, trb: u64, timeout_ms: u64) -> Option<Completion> {
        let deadline = if timeout_ms == 0 { u64::MAX } else { crate::time::uptime_ns() + timeout_ms * 1_000_000 };
        loop {
            if let Some(c) = self.results.lock().remove(&trb) {
                return Some(c);
            }
            let now = crate::time::uptime_ns();
            if now >= deadline {
                return None;
            }
            let step = if self.msi.load(Ordering::Relaxed) { 100_000_000 } else { 2_000_000 };
            self.wq.wait_until_timeout_uninterruptible(|| self.results.lock().contains_key(&trb), step.min(deadline - now));
            if !self.msi.load(Ordering::Relaxed) {
                self.process_events();
            }
        }
    }

    fn command(&self, trb: [u32; 4]) -> KResult<Completion> {
        let _g = self.cmd_lock.lock();
        let addr = self.cmd.lock().push(trb);
        self.ring_doorbell(0, 0);
        let c = self.wait_trb(addr, 2000).ok_or(ETIMEDOUT)?;
        if c.code != CC_SUCCESS {
            debug!("xHCI: komut {} hatası (kod {})", (trb[3] >> 10) & 0x3F, c.code);
            return Err(EIO);
        }
        Ok(c)
    }

    fn ctx_ptr(&self, base_phys: u64, index: usize) -> *mut u32 {
        (mm::phys_to_virt(base_phys) + (index * self.ctx_size) as u64) as *mut u32
    }

    /// Kök porttaki aygıtı sıfırlar; hız kodunu döner.
    fn reset_port(&self, port: u8) -> Option<u8> {
        let off = Self::portsc_off(port);
        let sc = self.op.r32(off);
        if sc & 1 == 0 {
            return None;
        }
        // RW1C bitlerini ve PED'i (1 yazmak kapatır) koruyarak yaz.
        let preserve = |v: u32| v & !((1 << 1) | (0x7F << 17));
        if sc & (1 << 1) == 0 {
            self.op.w32(off, preserve(sc) | (1 << 4));
            let t = crate::time::uptime_ms();
            while self.op.r32(off) & (1 << 21) == 0 {
                if crate::time::uptime_ms() - t > 500 {
                    warn!("xHCI port {port}: sıfırlama zaman aşımı");
                    return None;
                }
                crate::task::sleep_ms(5);
            }
        }
        let sc = self.op.r32(off);
        self.op.w32(off, preserve(sc) | (0x7F << 17)); // değişim bitlerini temizle
        if sc & (1 << 1) == 0 {
            return None;
        }
        Some(((sc >> 10) & 0xF) as u8)
    }

    /// Kök porttaki aygıtı sıfırlar ve adresler.
    fn enumerate(self: &Arc<Self>, port: u8) -> KResult<Arc<UsbDevice>> {
        crate::task::sleep_ms(50);
        let speed = self.reset_port(port).ok_or(ENODEV)?;
        crate::task::sleep_ms(20);
        self.address_impl(Route::root(port), speed)
    }

    /// Yuvayı kapatır (aygıt çıkarıldı); halkaları bırakır.
    pub fn disable_slot(&self, slot: u8) {
        let _ = self.command([0, 0, 0, (TRB_DISABLE_SLOT << 10) | ((slot as u32) << 24)]);
        self.rings.lock().retain(|&(s, _), _| s != slot);
        self.input_ctx.lock().remove(&slot);
        unsafe { write_volatile((mm::phys_to_virt(self.dcbaa) as *mut u64).add(slot as usize), 0) };
    }

    /// Sıfırlanmış bir aygıtı (kök portta ya da bir hub arkasında) adresler ve
    /// aygıt tanımlayıcısını okur.
    fn address_impl(self: &Arc<Self>, route: Route, speed: u8) -> KResult<Arc<UsbDevice>> {
        let port = route.root_port;
        let slot = self.command([0, 0, 0, TRB_ENABLE_SLOT << 10])?.value as u8;

        // Aygıt bağlamı ve girdi bağlamı
        let out_ctx = frame::alloc_zeroed().ok_or(ENOMEM)?;
        let in_ctx = frame::alloc_zeroed().ok_or(ENOMEM)?;
        unsafe { write_volatile((mm::phys_to_virt(self.dcbaa) as *mut u64).add(slot as usize), out_ctx) };
        self.input_ctx.lock().insert(slot, in_ctx);

        let ep0 = Ring::new().ok_or(ENOMEM)?;
        let ep0_phys = ep0.phys;
        self.rings.lock().insert((slot, 1), ep0);

        let max_packet: u32 = match speed {
            2 | 1 => 8,
            3 => 64,
            _ => 512,
        };
        unsafe {
            let icc = self.ctx_ptr(in_ctx, 0);
            write_volatile(icc.add(1), 0b11); // A0 (yuva) + A1 (EP0)
            let sc = self.ctx_ptr(in_ctx, 1);
            write_volatile(sc, (1 << 27) | ((speed as u32) << 20) | (route.route & 0xF_FFFF));
            write_volatile(sc.add(1), (port as u32) << 16);
            // Yüksek hızlı hub arkasındaki düşük/tam hızlı aygıt: işlem
            // çevirici (TT) hub'ın yuvası ve portu.
            if let Some((hub_slot, hub_port)) = route.tt {
                write_volatile(sc.add(2), hub_slot as u32 | ((hub_port as u32) << 8));
            }
            let ep = self.ctx_ptr(in_ctx, 2);
            write_volatile(ep.add(1), (3 << 1) | (EP_CONTROL << 3) | (max_packet << 16));
            write_volatile(ep.add(2), ep0_phys as u32 | 1);
            write_volatile(ep.add(3), (ep0_phys >> 32) as u32);
            write_volatile(ep.add(4), 8);
        }
        self.command([in_ctx as u32, (in_ctx >> 32) as u32, 0, (TRB_ADDRESS_DEVICE << 10) | ((slot as u32) << 24)])?;

        let buf = frame::alloc_zeroed().ok_or(ENOMEM)?;
        let dev = Arc::new(UsbDevice {
            ctrl: self.clone(),
            slot,
            port,
            path: route.path(),
            route,
            hub: IrqMutex::new(None),
            speed,
            buf_phys: buf,
            lock: Mutex::new(()),
            desc: IrqMutex::new(DeviceDescriptor::default()),
        });
        // İlk 8 bayt: gerçek EP0 paket boyutu (tam hızlı aygıtlarda 8'den büyük olabilir)
        let head = dev.control_in(SetupPacket::get_descriptor(1, 0, 8))?;
        let mps0 = head.get(7).copied().unwrap_or(8) as u32;
        let real_mps = if speed >= 4 { 1 << mps0.min(9) } else { mps0.max(8) };
        if real_mps != max_packet {
            unsafe {
                let icc = self.ctx_ptr(in_ctx, 0);
                write_volatile(icc, 0);
                write_volatile(icc.add(1), 0b10);
                let ep = self.ctx_ptr(in_ctx, 2);
                let v = read_volatile(ep.add(1));
                write_volatile(ep.add(1), (v & 0xFFFF) | (real_mps << 16));
            }
            self.command([in_ctx as u32, (in_ctx >> 32) as u32, 0, (TRB_EVALUATE_CONTEXT << 10) | ((slot as u32) << 24)])?;
        }
        let raw = dev.control_in(SetupPacket::get_descriptor(1, 0, 18))?;
        *dev.desc.lock() = DeviceDescriptor::parse(&raw).ok_or(EIO)?;
        Ok(dev)
    }

    /// Kontrol aktarımı (EP0). Veri aşaması aygıtın DMA sayfasını kullanır.
    fn control_impl(&self, dev: &UsbDevice, setup: SetupPacket, data_out: Option<&[u8]>) -> KResult<usize> {
        let len = setup.length as usize;
        if len > 4096 {
            return Err(EINVAL);
        }
        let dir_in = setup.request_type & 0x80 != 0;
        if let Some(d) = data_out {
            unsafe { core::ptr::copy_nonoverlapping(d.as_ptr(), mm::phys_to_virt(dev.buf_phys) as *mut u8, d.len()) };
        }
        let trt = if len == 0 { 0 } else if dir_in { 3 } else { 2 };
        let status_addr = {
            let mut rings = self.rings.lock();
            let ring = rings.get_mut(&(dev.slot, 1)).ok_or(ENODEV)?;
            let s = setup.to_bytes();
            ring.push([
                u32::from_le_bytes(s[0..4].try_into().unwrap()),
                u32::from_le_bytes(s[4..8].try_into().unwrap()),
                8,
                (TRB_SETUP << 10) | (1 << 6) | (trt << 16),
            ]);
            if len > 0 {
                ring.push([
                    dev.buf_phys as u32,
                    (dev.buf_phys >> 32) as u32,
                    len as u32,
                    (TRB_DATA << 10) | if dir_in { 1 << 16 } else { 0 },
                ]);
            }
            let status_in = len == 0 || !dir_in;
            ring.push([0, 0, 0, (TRB_STATUS << 10) | (1 << 5) | if status_in { 1 << 16 } else { 0 }])
        };
        self.ring_doorbell(dev.slot, 1);
        let c = self.wait_trb(status_addr, 2000).ok_or(ETIMEDOUT)?;
        if c.code != CC_SUCCESS && c.code != CC_SHORT_PACKET {
            debug!("USB: kontrol aktarımı hatası (kod {})", c.code);
            return Err(EIO);
        }
        Ok(len)
    }

    /// Bir uç noktayı yapılandırır (Configure Endpoint); DCI'yi döner.
    fn configure_endpoint_impl(&self, dev: &UsbDevice, ep: &EndpointInfo) -> KResult<u8> {
        let num = (ep.address & 0x0F) as u32;
        let dir_in = ep.address & 0x80 != 0;
        let dci = (num * 2 + dir_in as u32) as u8;
        let ep_type = match (ep.attributes & 3, dir_in) {
            (2, false) => EP_BULK_OUT,
            (2, true) => EP_BULK_IN,
            (3, false) => EP_INTERRUPT_OUT,
            (3, true) => EP_INTERRUPT_IN,
            _ => return Err(EINVAL),
        };
        let ring = Ring::new().ok_or(ENOMEM)?;
        let ring_phys = ring.phys;
        self.rings.lock().insert((dev.slot, dci), ring);
        let in_ctx = *self.input_ctx.lock().get(&dev.slot).ok_or(ENODEV)?;
        // Kesme uç noktası aralığı: HS/SS'de 2^(bInterval-1) mikroçerçeve,
        // FS/LS'de bInterval milisaniye → log2(ms * 8).
        let interval = if ep_type == EP_INTERRUPT_IN || ep_type == EP_INTERRUPT_OUT {
            if dev.speed >= 3 {
                (ep.interval.clamp(1, 16) - 1) as u32
            } else {
                let frames = (ep.interval.max(1) as u32) * 8;
                31 - frames.leading_zeros()
            }
        } else {
            0
        };
        let mps = ep.max_packet as u32 & 0x7FF;
        unsafe {
            let base = mm::phys_to_virt(in_ctx) as *mut u8;
            core::ptr::write_bytes(base, 0, self.ctx_size * 33);
            let icc = self.ctx_ptr(in_ctx, 0);
            write_volatile(icc.add(1), 1 | (1 << dci));
            // Yuva bağlamı: çıkış bağlamından kopyala, bağlam sayısını güncelle.
            let out_ctx = read_volatile((mm::phys_to_virt(self.dcbaa) as *const u64).add(dev.slot as usize));
            let src = self.ctx_ptr(out_ctx, 0);
            let sc = self.ctx_ptr(in_ctx, 1);
            for i in 0..4 {
                write_volatile(sc.add(i), read_volatile(src.add(i)));
            }
            let entries = ((read_volatile(sc) >> 27) & 0x1F).max(dci as u32);
            write_volatile(sc, (read_volatile(sc) & !(0x1F << 27)) | (entries << 27));
            write_volatile(sc.add(3), 0);
            // Hub ise: Hub bayrağı, port sayısı, TT düşünme süresi.
            if let Some(h) = *dev.hub.lock() {
                write_volatile(sc, read_volatile(sc) | (1 << 26) | if h.mtt { 1 << 25 } else { 0 });
                let d1 = read_volatile(sc.add(1)) & 0x00FF_FFFF;
                write_volatile(sc.add(1), d1 | ((h.ports as u32) << 24));
                let d2 = read_volatile(sc.add(2)) & !(3 << 16);
                write_volatile(sc.add(2), d2 | ((h.think_time as u32 & 3) << 16));
            }
            let epc = self.ctx_ptr(in_ctx, dci as usize + 1);
            write_volatile(epc, interval << 16);
            write_volatile(epc.add(1), (3 << 1) | (ep_type << 3) | (mps << 16));
            write_volatile(epc.add(2), ring_phys as u32 | 1);
            write_volatile(epc.add(3), (ring_phys >> 32) as u32);
            let avg = if ep_type == EP_BULK_IN || ep_type == EP_BULK_OUT { 3072 } else { mps.max(8) };
            write_volatile(epc.add(4), avg | (mps << 16));
        }
        self.command([in_ctx as u32, (in_ctx >> 32) as u32, 0, (TRB_CONFIGURE_EP << 10) | ((dev.slot as u32) << 24)])?;
        Ok(dci)
    }

    /// Bulk/kesme aktarımı başlatır; TRB adresini döner (bekleme ayrı).
    fn queue_trb(&self, slot: u8, dci: u8, phys: u64, len: usize, dir_in: bool) -> KResult<u64> {
        let addr = {
            let mut rings = self.rings.lock();
            let ring = rings.get_mut(&(slot, dci)).ok_or(ENODEV)?;
            ring.push([
                phys as u32,
                (phys >> 32) as u32,
                len as u32,
                (TRB_NORMAL << 10) | (1 << 5) | if dir_in { 1 << 2 } else { 0 },
            ])
        };
        self.ring_doorbell(slot, dci as u32);
        Ok(addr)
    }

    /// Tamamlanan aktarımın uzunluğu (başarısızsa hata).
    pub fn transfer_result(c: Completion, len: usize) -> KResult<usize> {
        match c.code {
            CC_SUCCESS | CC_SHORT_PACKET => Ok(len.saturating_sub(c.value as usize)),
            6 => Err(EPIPE), // stall
            _ => Err(EIO),
        }
    }
}

impl Host for Xhci {
    fn control(&self, dev: &UsbDevice, setup: SetupPacket, data_out: Option<&[u8]>) -> KResult<usize> {
        self.control_impl(dev, setup, data_out)
    }
    fn configure_endpoint(&self, dev: &UsbDevice, ep: &EndpointInfo) -> KResult<u8> {
        self.configure_endpoint_impl(dev, ep)
    }
    fn queue_transfer(&self, dev: &UsbDevice, ep: u8, phys: u64, len: usize, dir_in: bool) -> KResult<u64> {
        self.queue_trb(dev.slot, ep, phys, len, dir_in)
    }
    fn wait(&self, token: u64, len: usize, timeout_ms: u64) -> Option<KResult<usize>> {
        self.wait_trb(token, timeout_ms).map(|c| Self::transfer_result(c, len))
    }
    fn address(self: Arc<Self>, route: Route, speed: u8) -> KResult<Arc<UsbDevice>> {
        self.address_impl(route, speed)
    }
    fn release(&self, dev: &UsbDevice) {
        self.disable_slot(dev.slot);
    }
    fn name(&self) -> &'static str {
        "xHCI"
    }
}

/// Olay görevi: kesme geldikçe (ya da yoklayarak) olay halkasını işler.
fn event_task(c: Arc<Xhci>) {
    loop {
        let timeout = if c.msi.load(Ordering::Relaxed) { 50_000_000 } else { 2_000_000 };
        let ev = c.event.lock();
        let base = mm::phys_to_virt(c.event_phys) as *const [u32; 4];
        let (idx, cycle) = *ev;
        drop(ev);
        c.wq.wait_until_timeout_uninterruptible(|| unsafe { (read_volatile(base.add(idx))[3] & 1 != 0) == cycle }, timeout);
        c.process_events();
    }
}

/// Port numaralandırma görevi: açılışta tüm portlar, sonra değişen portlar.
fn hub_task(c: Arc<Xhci>) {
    let mut attached: BTreeMap<u8, Arc<UsbDevice>> = BTreeMap::new();
    let mut pending: Vec<u8> = (1..=c.max_ports).collect();
    loop {
        for port in pending.drain(..) {
            let sc = c.op.r32(Xhci::portsc_off(port));
            let connected = sc & 1 != 0;
            if !connected {
                if let Some(dev) = attached.remove(&port) {
                    info!("USB: port {port} aygıtı çıkarıldı");
                    super::detach(&dev);
                }
                continue;
            }
            if attached.contains_key(&port) {
                continue;
            }
            match c.enumerate(port) {
                Ok(dev) => {
                    super::attach(&dev);
                    attached.insert(port, dev);
                }
                Err(e) => debug!("USB port {port}: numaralandırılamadı ({})", larp_abi::errno::describe(e)),
            }
        }
        c.hub_wq.wait_until_uninterruptible(|| !c.port_changes.lock().is_empty());
        crate::task::sleep_ms(100); // bağlantı sıçramalarının durulması
        let mut q = c.port_changes.lock();
        while let Some(p) = q.pop_front() {
            if !pending.contains(&p) {
                pending.push(p);
            }
        }
    }
}

fn init_controller(dev: &crate::drivers::pci::Device) -> Option<()> {
    dev.enable();
    if dev.vendor == 0x8086 {
        // Intel 7-9. seri yonga setleri: portlar açılışta EHCI'ye yönlendirilmiş
        // olabilir. Değiştirilebilen tüm portları xHCI'ye al (USB3_PSSEN,
        // XUSB2PR; maskeler USB3PRM ve XUSB2PRM'de). Yazmaç yoksa okuma 0 döner.
        use crate::drivers::pci::{read32, write32};
        let ss_mask = read32(dev.addr, 0xDC);
        let hs_mask = read32(dev.addr, 0xD4);
        if ss_mask != 0 || hs_mask != 0 {
            write32(dev.addr, 0xD8, ss_mask);
            write32(dev.addr, 0xD0, hs_mask);
            debug!("xHCI {}: portlar EHCI'den alındı (SS {ss_mask:#x}, HS {hs_mask:#x})", dev.addr);
        }
    }
    let (base, _) = dev.map_bar(0)?;
    let cap = Mmio(base as u64);
    let caplen = cap.r32(0) & 0xFF;
    let hcs1 = cap.r32(0x04);
    let hcs2 = cap.r32(0x08);
    let hcc1 = cap.r32(0x10);
    let op = Mmio(cap.0 + caplen as u64);
    let rt = Mmio(cap.0 + (cap.r32(0x18) & !0x1F) as u64);
    let db = Mmio(cap.0 + (cap.r32(0x14) & !0x3) as u64);
    let max_slots = (hcs1 & 0xFF) as u8;
    let max_ports = (hcs1 >> 24) as u8;
    let ctx_size = if hcc1 & (1 << 2) != 0 { 64 } else { 32 };

    // BIOS'tan sahipliği al (USB Legacy Support yeteneği).
    let mut xecp = ((hcc1 >> 16) & 0xFFFF) as usize * 4;
    while xecp != 0 {
        let v = cap.r32(xecp);
        if v & 0xFF == 1 {
            cap.w32(xecp, v | (1 << 24));
            let t = crate::time::uptime_ms();
            while cap.r32(xecp) & (1 << 16) != 0 && crate::time::uptime_ms() - t < 1000 {
                core::hint::spin_loop();
            }
            cap.w32(xecp + 4, cap.r32(xecp + 4) & 0xFFFF_1FEE); // SMI'ları kapat
        }
        let next = ((v >> 8) & 0xFF) as usize * 4;
        if next == 0 {
            break;
        }
        xecp += next;
    }

    // Durdur ve sıfırla.
    op.w32(0x00, op.r32(0x00) & !1);
    let t = crate::time::uptime_ms();
    while op.r32(0x04) & 1 == 0 && crate::time::uptime_ms() - t < 100 {}
    op.w32(0x00, 1 << 1);
    let t = crate::time::uptime_ms();
    while (op.r32(0x00) & (1 << 1) != 0 || op.r32(0x04) & (1 << 11) != 0) && crate::time::uptime_ms() - t < 1000 {
        core::hint::spin_loop();
    }
    if op.r32(0x04) & (1 << 11) != 0 {
        warn!("xHCI {}: denetleyici hazır olmadı", dev.addr);
        return None;
    }

    op.w32(0x38, max_slots as u32);
    let dcbaa = frame::alloc_zeroed()?;
    // Karalama (scratchpad) arabellekleri
    let scratch = (((hcs2 >> 21) & 0x1F) << 5) | ((hcs2 >> 27) & 0x1F);
    if scratch > 0 {
        let arr = frame::alloc_zeroed()?;
        for i in 0..scratch.min(512) as usize {
            let p = frame::alloc_zeroed()?;
            unsafe { write_volatile((mm::phys_to_virt(arr) as *mut u64).add(i), p) };
        }
        unsafe { write_volatile(mm::phys_to_virt(dcbaa) as *mut u64, arr) };
    }
    op.w64(0x30, dcbaa);

    let cmd = Ring::new()?;
    op.w64(0x18, cmd.phys | 1);

    // Olay halkası (tek segment) + segment tablosu
    let event_phys = frame::alloc_zeroed()?;
    let erst = frame::alloc_zeroed()?;
    unsafe {
        let e = mm::phys_to_virt(erst) as *mut u32;
        write_volatile(e, event_phys as u32);
        write_volatile(e.add(1), (event_phys >> 32) as u32);
        write_volatile(e.add(2), RING_TRBS as u32);
    }
    let ir0 = 0x20;
    rt.w32(ir0 + 0x08, 1);
    rt.w64(ir0 + 0x18, event_phys);
    rt.w64(ir0 + 0x10, erst);
    rt.w32(ir0 + 0x04, 160); // 40 µs kesme ayırma

    let c = Arc::new(Xhci {
        cap,
        op,
        rt,
        db,
        ctx_size,
        max_ports,
        dcbaa,
        cmd: IrqMutex::new(cmd),
        event_phys,
        event: IrqMutex::new((0, true)),
        results: IrqMutex::new(BTreeMap::new()),
        wq: WaitQueue::new(),
        port_changes: IrqMutex::new(VecDeque::new()),
        hub_wq: WaitQueue::new(),
        rings: IrqMutex::new(BTreeMap::new()),
        msi: AtomicBool::new(false),
        input_ctx: IrqMutex::new(BTreeMap::new()),
        cmd_lock: Mutex::new(()),
    });
    CONTROLLERS.lock().push(c.clone());
    let msi = crate::arch::interrupts::alloc_vector(irq).is_some_and(|v| dev.enable_msix(&[v]) || dev.enable_msi(v));
    c.msi.store(msi, Ordering::Relaxed);
    if msi {
        rt.w32(ir0, (1 << 1) | 1); // IE
    }
    op.w32(0x00, 1 | if msi { 1 << 2 } else { 0 });

    let vs = cap.r32(0) >> 16;
    info!(
        "xHCI         : {} sürüm {}.{}, {} port, {} yuva{}",
        dev.addr,
        vs >> 8,
        (vs >> 4) & 0xF,
        max_ports,
        max_slots,
        if msi { "" } else { ", yoklama" }
    );
    let c1 = c.clone();
    crate::task::spawn("xhci-olay", move || event_task(c1));
    crate::task::spawn("usb-hub", move || hub_task(c));
    Some(())
}

pub fn init() {
    for dev in crate::drivers::pci::find_class(0x0C, 0x03) {
        if dev.prog_if == 0x30 && init_controller(dev).is_none() {
            warn!("xHCI {}: başlatılamadı", dev.addr);
        }
    }
}
