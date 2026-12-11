//! EHCI (USB 2.0) ana denetleyici sürücüsü.
//!
//! xHCI'si olmayan eski bilgisayarlar ve xHCI'nin yanında EHCI de bulunan
//! yonga setleri için. Aktarımlar kuyruk başları (QH) ve aktarım
//! tanımlayıcılarıyla (qTD) yapılır:
//! - Kontrol ve bulk uç noktaları eşzamansız (async) halkadadır.
//! - Kesme uç noktaları (klavye, fare, hub) periyodik listededir; her çerçeve
//!   (1 ms) yoklanır.
//! - Yüksek hızlı bir hub arkasındaki düşük/tam hızlı aygıtlara "bölünmüş
//!   işlem" (split transaction) ile ulaşılır. Intel yonga setlerindeki iç
//!   "hız uyarlayıcı hub" (RMH) sayesinde klavye ve fare de böyle çalışır.
//!
//! Kök portlara doğrudan takılı düşük/tam hızlı aygıtlar eşlik eden UHCI/OHCI
//! denetleyicisine bırakılır; bunlar desteklenmez (günlüğe yazılır).
//! Kesme kullanılmaz: tamamlanma, tanımlayıcıların durum bitleri yoklanarak
//! anlaşılır.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, fence};

use larp_abi::errno::*;
use log::{debug, info, warn};

use super::{DeviceDescriptor, EndpointInfo, Host, Route, SetupPacket, UsbDevice};
use crate::fs::KResult;
use crate::mm::{self, frame};
use crate::sync::{IrqMutex, Mutex};

// Çalışma yazmaçları
const USBCMD: usize = 0x00;
const USBSTS: usize = 0x04;
const USBINTR: usize = 0x08;
const CTRLDSSEGMENT: usize = 0x10;
const PERIODICLISTBASE: usize = 0x14;
const ASYNCLISTADDR: usize = 0x18;
const CONFIGFLAG: usize = 0x40;
const PORTSC: usize = 0x44;

const CMD_RS: u32 = 1 << 0;
const CMD_HCRESET: u32 = 1 << 1;
const CMD_PSE: u32 = 1 << 4;
const CMD_ASE: u32 = 1 << 5;
const CMD_IAAD: u32 = 1 << 6;
const STS_IAA: u32 = 1 << 5;
const STS_HALTED: u32 = 1 << 12;

const PORT_CCS: u32 = 1 << 0;
const PORT_CSC: u32 = 1 << 1;
const PORT_PE: u32 = 1 << 2;
const PORT_PEC: u32 = 1 << 3;
const PORT_OCC: u32 = 1 << 5;
const PORT_PR: u32 = 1 << 8;
const PORT_PP: u32 = 1 << 12;
const PORT_PO: u32 = 1 << 13;
const PORT_RWC: u32 = PORT_CSC | PORT_PEC | PORT_OCC;

/// Bağlantı ucu: geçersiz (T) biti ve QH türü
const LINK_T: u32 = 1;
const LINK_QH: u32 = 1 << 1;

// qTD belirteci
const TOK_ACTIVE: u32 = 1 << 7;
const TOK_HALTED: u32 = 1 << 6;
const TOK_IOC: u32 = 1 << 15;
const TOK_TOGGLE: u32 = 1 << 31;
const PID_OUT: u32 = 0;
const PID_IN: u32 = 1;
const PID_SETUP: u32 = 2;

/// 64 bit tanımlayıcı biçimi için qTD aralığı (52 bayt, 32'ye hizalı)
const QTD_STRIDE: usize = 64;
const QTDS_PER_PAGE: usize = 4096 / QTD_STRIDE;

struct Mmio(u64);

impl Mmio {
    fn r32(&self, o: usize) -> u32 {
        unsafe { read_volatile((self.0 + o as u64) as *const u32) }
    }
    fn w32(&self, o: usize, v: u32) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u32, v) }
    }
}

fn dw(phys: u64, i: usize) -> *mut u32 {
    (mm::phys_to_virt(phys) as *mut u32).wrapping_add(i)
}

fn rd(phys: u64, i: usize) -> u32 {
    unsafe { read_volatile(dw(phys, i)) }
}

fn wr(phys: u64, i: usize, v: u32) {
    unsafe { write_volatile(dw(phys, i), v) }
}

/// Uç nokta kuyruk başı
#[derive(Clone, Copy)]
struct Ep {
    addr: u8,
    qh: u64,
    periodic: bool,
    max_packet: u16,
}

/// Süren aktarım
struct Xfer {
    addr: u8,
    qh: u64,
    periodic: bool,
    page: u64,
    /// (qTD fiziksel adresi, istenen uzunluk, veri aşaması mı, IN mi)
    qtds: Vec<(u64, usize, bool, bool)>,
}

pub struct Ehci {
    op: Mmio,
    ports: u8,
    ppc: bool,
    async_head: u64,
    periodic_anchor: u64,
    /// Kısa paketten sonra gidilen boş qTD (kuyruğu durdurur)
    dead_qtd: u64,
    addr64: bool,
    /// Halka değişiklikleri ve numaralandırma sırası
    sched: Mutex<()>,
    enum_lock: Mutex<()>,
    /// (adres, uç nokta tanıtıcısı) → QH
    eps: IrqMutex<BTreeMap<(u8, u8), Ep>>,
    xfers: IrqMutex<BTreeMap<u64, Xfer>>,
    /// qTD sayfa havuzu. Biten aktarımın sayfası hemen çerçeve ayırıcıya
    /// dönmez: denetleyici (kısa paket, önceden getirme) hâlâ o qTD'lere
    /// yazabilir. Önce `limbo`'ya girer; bir eşzamansız ilerleme kapısı ve
    /// en az bir çerçeve süresi geçtikten sonra yeniden kullanılır. Sayfalar
    /// yalnızca qTD için kullanıldığından geç bir DMA yazması başka belleği
    /// bozamaz.
    pool: IrqMutex<Vec<u64>>,
    limbo: IrqMutex<Vec<(u64, u64)>>,
    addrs: IrqMutex<[bool; 128]>,
}

/// Uç nokta tanıtıcısı: EP0 = 0, diğerleri numara*2 + yön
fn handle(ep: &EndpointInfo) -> u8 {
    (ep.address & 0x0F) * 2 + ((ep.address & 0x80 != 0) as u8)
}

/// Bizim hız kodlarımız (1 FS, 2 LS, 3 HS) → EHCI EPS alanı
fn eps(speed: u8) -> u32 {
    match speed {
        1 => 0,
        2 => 1,
        _ => 2,
    }
}

impl Ehci {
    fn portsc(&self, port: u8) -> usize {
        PORTSC + 4 * (port as usize - 1)
    }

    /// Bir kuyruk başı hazırlar (bağlanmadan önce).
    fn qh_new(&self, addr: u8, ep: u8, speed: u8, mps: u16, control: bool, periodic: bool, route: &Route) -> KResult<u64> {
        let qh = frame::alloc_zeroed_dma32().ok_or(ENOMEM)?;
        let mut chars = addr as u32 | ((ep as u32) << 8) | (eps(speed) << 12) | ((mps as u32 & 0x7FF) << 16);
        if control {
            chars |= 1 << 14; // veri değişimi qTD'den
            if speed != 3 {
                chars |= 1 << 27; // yüksek hızlı olmayan kontrol uç noktası
            }
        }
        if !periodic {
            chars |= 4 << 28; // NAK yeniden yükleme sayacı
        }
        let mut caps = 1 << 30; // mult = 1
        if periodic {
            caps |= 0x01; // 0. mikroçerçevede başlat
            if speed != 3 {
                caps |= 0x1C << 8; // bölünmüş işlem tamamlama: 2-4. mikroçerçeveler
            }
        }
        if speed != 3
            && let Some((hub, port)) = route.tt
        {
            caps |= ((hub as u32) << 16) | ((port as u32) << 23);
        }
        wr(qh, 0, LINK_T);
        wr(qh, 1, chars);
        wr(qh, 2, caps);
        wr(qh, 3, 0);
        wr(qh, 4, LINK_T); // kaplama: sonraki qTD
        wr(qh, 5, LINK_T);
        wr(qh, 6, 0);
        Ok(qh)
    }

    /// QH'yi uygun halkaya bağlar.
    fn link(&self, qh: u64, periodic: bool) {
        let _g = self.sched.lock();
        let head = if periodic { self.periodic_anchor } else { self.async_head };
        wr(qh, 0, rd(head, 0));
        fence(Ordering::SeqCst);
        wr(head, 0, qh as u32 | LINK_QH);
        fence(Ordering::SeqCst);
    }

    /// QH'yi halkadan çıkarır ve denetleyicinin artık ona bakmadığından emin
    /// olunca sayfayı bırakır.
    fn unlink(&self, qh: u64, periodic: bool) {
        let _g = self.sched.lock();
        let head = if periodic { self.periodic_anchor } else { self.async_head };
        let mut prev = head;
        loop {
            let next = rd(prev, 0);
            if next & LINK_T != 0 {
                return; // bulunamadı
            }
            let n = (next & !0x1F) as u64;
            if n == qh {
                wr(prev, 0, rd(qh, 0));
                break;
            }
            if n == head {
                return;
            }
            prev = n;
        }
        fence(Ordering::SeqCst);
        if periodic {
            crate::task::sleep_ms(2); // bir çerçeve geçsin
        } else {
            self.async_doorbell();
        }
        unsafe { frame::free(qh) };
    }

    /// Eşzamansız ilerleme kapısı: denetleyici önbelleğe aldığı QH/qTD'leri
    /// bıraksın (bundan sonra eski yapılara dokunmaz).
    /// `sched` kilidi tutulurken çağrılmalı.
    fn async_doorbell(&self) {
        self.op.w32(USBSTS, STS_IAA);
        self.op.w32(USBCMD, self.op.r32(USBCMD) | CMD_IAAD);
        let t = crate::time::uptime_ms();
        while self.op.r32(USBSTS) & STS_IAA == 0 && crate::time::uptime_ms() - t < 20 {
            core::hint::spin_loop();
        }
        self.op.w32(USBSTS, STS_IAA);
    }

    /// qTD yazar. `toggle`: yalnızca kontrol uç noktalarında anlamlı.
    fn write_qtd(&self, at: u64, pid: u32, phys: u64, len: usize, toggle: bool, ioc: bool, alt: u32) {
        wr(at, 0, LINK_T);
        wr(at, 1, alt);
        let mut tok = TOK_ACTIVE | (pid << 8) | (3 << 10) | ((len as u32) << 16);
        if ioc {
            tok |= TOK_IOC;
        }
        if toggle {
            tok |= TOK_TOGGLE;
        }
        let page0 = phys & !0xFFF;
        for i in 0..5 {
            let p = if i == 0 { phys } else { page0 + 4096 * i as u64 };
            wr(at, 3 + i, if len > 0 { p as u32 } else { 0 });
            wr(at, 8 + i, if len > 0 && self.addr64 { (p >> 32) as u32 } else { 0 });
        }
        wr(at, 2, tok);
    }

    /// qTD zincirini QH'ye verir ve aktarımı kaydeder; jetonu döner.
    fn submit(&self, ep: &Ep, page: u64, qtds: Vec<(u64, usize, bool, bool)>) -> u64 {
        // Zincirle.
        for w in qtds.windows(2) {
            wr(w[0].0, 0, w[1].0 as u32);
        }
        fence(Ordering::SeqCst);
        let first = qtds[0].0;
        // Kaplamayı sıfırla (durmuşsa da), sonraki qTD'yi göster. Değişim biti
        // (bulk/kesme) korunur.
        let toggle = rd(ep.qh, 6) & TOK_TOGGLE;
        wr(ep.qh, 5, LINK_T);
        wr(ep.qh, 6, toggle);
        fence(Ordering::SeqCst);
        wr(ep.qh, 4, first as u32);
        fence(Ordering::SeqCst);
        self.xfers.lock().insert(page, Xfer { addr: ep.addr, qh: ep.qh, periodic: ep.periodic, page, qtds });
        page
    }

    /// Veriyi qTD'lere böler: her qTD en çok 5 sayfa kapsar; IN aktarımında
    /// bölme noktaları paket boyunun katıdır.
    fn data_qtds(
        &self,
        page: u64,
        start_index: usize,
        pid: u32,
        phys: u64,
        len: usize,
        mps: usize,
        toggle: bool,
        alt: u32,
        out: &mut Vec<(u64, usize, bool, bool)>,
    ) -> KResult<()> {
        let mut done = 0;
        let mut i = start_index;
        while done < len || (len == 0 && done == 0 && i == start_index) {
            if i >= QTDS_PER_PAGE - 1 {
                return Err(E2BIG);
            }
            let p = phys + done as u64;
            let room = 5 * 4096 - (p & 0xFFF) as usize;
            let mut n = (len - done).min(room);
            if n < len - done {
                n = (n / mps).max(1) * mps;
            }
            let at = page + (i * QTD_STRIDE) as u64;
            self.write_qtd(at, pid, p, n, toggle, false, alt);
            out.push((at, n, true, pid == PID_IN));
            done += n;
            i += 1;
            if len == 0 {
                break;
            }
        }
        Ok(())
    }

    fn ep(&self, addr: u8, h: u8) -> KResult<Ep> {
        self.eps.lock().get(&(addr, h)).copied().ok_or(ENODEV)
    }

    /// Aktarımın durumu: `None` sürüyor; `Some(Ok(n))` aktarılan veri.
    fn poll(&self, token: u64) -> Option<KResult<usize>> {
        let xfers = self.xfers.lock();
        let x = xfers.get(&token)?;
        let mut total = 0;
        let mut stopped_short = false;
        let mut result = None;
        for &(at, len, data, is_in) in &x.qtds {
            let tok = rd(at, 2);
            if tok & TOK_HALTED != 0 {
                let stall = tok & (0x7C) == 0; // başka hata biti yoksa STALL
                result = Some(Err(if stall { EPIPE } else { EIO }));
                break;
            }
            if tok & TOK_ACTIVE != 0 {
                // Kısa IN paketinden sonra kalan veri qTD'leri atlanır
                // (denetleyici boş qTD'ye geçti). Kontrol aktarımında ise
                // durum aşaması yine çalışır: o bitmeden sayfa bırakılamaz,
                // yoksa denetleyici bırakılmış belleğe yazar.
                if stopped_short && data {
                    result = Some(Ok(total));
                }
                break;
            }
            let left = ((tok >> 16) & 0x7FFF) as usize;
            if data {
                total += len - left;
                if is_in && left > 0 {
                    stopped_short = true;
                }
            }
        }
        let result = result.or_else(|| {
            let last = x.qtds.last()?;
            (rd(last.0, 2) & TOK_ACTIVE == 0).then_some(Ok(total))
        });
        drop(xfers);
        if result.is_some()
            && let Some(x) = self.xfers.lock().remove(&token)
        {
            self.retire(&x);
        }
        result
    }

    /// qTD sayfası: havuzdan, yoksa yeni çerçeve.
    fn page_alloc(&self) -> KResult<u64> {
        if let Some(p) = self.pool.lock().pop() {
            unsafe { core::ptr::write_bytes(mm::phys_to_virt(p) as *mut u8, 0, 4096) };
            return Ok(p);
        }
        // Bekleyen sayfalar: ilerleme kapısından sonra kullanılabilir.
        let now = crate::time::uptime_ms();
        if self.limbo.lock().iter().any(|&(_, t)| now >= t + 2) {
            {
                let _g = self.sched.lock();
                self.async_doorbell();
            }
            let mut limbo = self.limbo.lock();
            let mut pool = self.pool.lock();
            limbo.retain(|&(p, t)| {
                if now >= t + 2 {
                    pool.push(p);
                    false
                } else {
                    true
                }
            });
            if let Some(p) = pool.pop() {
                unsafe { core::ptr::write_bytes(mm::phys_to_virt(p) as *mut u8, 0, 4096) };
                return Ok(p);
            }
        }
        frame::alloc_zeroed_dma32().ok_or(ENOMEM)
    }

    /// Biten ya da iptal edilen aktarımı emekliye ayırır: kalan qTD'ler
    /// etkisizleşir, QH kaplaması sayfayı göstermez, sayfa `limbo`'ya girer.
    fn retire(&self, x: &Xfer) {
        for &(at, ..) in &x.qtds {
            wr(at, 2, rd(at, 2) & !TOK_ACTIVE);
        }
        let inside = |v: u32| v & LINK_T == 0 && (v as u64 & !0x1F) >= x.page && (v as u64) < x.page + 4096;
        if inside(rd(x.qh, 4)) {
            wr(x.qh, 4, LINK_T);
        }
        if inside(rd(x.qh, 5)) {
            wr(x.qh, 5, LINK_T);
        }
        fence(Ordering::SeqCst);
        self.limbo.lock().push((x.page, crate::time::uptime_ms()));
    }

    fn alloc_addr(&self) -> Option<u8> {
        let mut a = self.addrs.lock();
        let i = (1..128).find(|&i| !a[i])?;
        a[i] = true;
        Some(i as u8)
    }

    fn control_at(&self, addr: u8, buf: u64, setup: SetupPacket, data_out: Option<&[u8]>) -> KResult<usize> {
        let ep = self.ep(addr, 0)?;
        let len = setup.length as usize;
        if len > 4096 {
            return Err(EINVAL);
        }
        let dir_in = setup.request_type & 0x80 != 0;
        if let Some(d) = data_out {
            unsafe { core::ptr::copy_nonoverlapping(d.as_ptr(), mm::phys_to_virt(buf) as *mut u8, d.len()) };
        }
        let page = self.page_alloc()?;
        // Kurulum paketi sayfanın sonunda.
        let setup_phys = page + 4096 - 8;
        unsafe { core::ptr::copy_nonoverlapping(setup.to_bytes().as_ptr(), mm::phys_to_virt(setup_phys) as *mut u8, 8) };
        let mut qtds = Vec::new();
        self.write_qtd(page, PID_SETUP, setup_phys, 8, false, false, LINK_T);
        qtds.push((page, 8, false, false));
        if len > 0 {
            let pid = if dir_in { PID_IN } else { PID_OUT };
            // Kısa IN paketinde durum aşamasına geçilsin: alt = T (sonraki izlenir).
            if let Err(e) = self.data_qtds(page, 1, pid, buf, len, ep.max_packet as usize, true, LINK_T, &mut qtds) {
                self.pool.lock().push(page);
                return Err(e);
            }
        }
        let at = page + (qtds.len() * QTD_STRIDE) as u64;
        let status_pid = if len == 0 || !dir_in { PID_IN } else { PID_OUT };
        self.write_qtd(at, status_pid, 0, 0, true, true, LINK_T);
        qtds.push((at, 0, false, false));
        let token = self.submit(&ep, page, qtds);
        let deadline = crate::time::uptime_ms() + 2000;
        loop {
            if let Some(r) = self.poll(token) {
                return r.map(|n| if dir_in { n } else { len });
            }
            if crate::time::uptime_ms() > deadline {
                // Aktarımı iptal et: kuyruğu boşalt ve denetleyicinin
                // önbelleğindeki qTD'leri bırakmasını bekle.
                wr(ep.qh, 4, LINK_T);
                wr(ep.qh, 6, 0);
                if let Some(x) = self.xfers.lock().remove(&token) {
                    self.retire(&x);
                }
                return Err(ETIMEDOUT);
            }
            crate::task::sleep_ms(1);
        }
    }

    /// Kök portu sıfırlar. Yüksek hızlı aygıt değilse portu eşlik eden
    /// denetleyiciye bırakır ve `None` döner.
    fn reset_port(&self, port: u8) -> Option<u8> {
        let off = self.portsc(port);
        let sc = self.op.r32(off);
        if sc & PORT_CCS == 0 {
            return None;
        }
        let keep = |v: u32| v & !PORT_RWC;
        // Düşük hızlı aygıt (K durumu): sıfırlamadan eşlik edene bırak.
        if (sc >> 10) & 3 == 1 {
            self.op.w32(off, keep(sc) | PORT_PO);
            info!("EHCI port {port}: düşük hızlı aygıt eşlik eden denetleyiciye bırakıldı (desteklenmiyor)");
            return None;
        }
        // Sıfırlama başlatılırken PE'ye 0 yazılmalı (EHCI 2.3.9).
        self.op.w32(off, (keep(sc) & !PORT_PE) | PORT_PR);
        crate::task::sleep_ms(50);
        self.op.w32(off, keep(self.op.r32(off)) & !PORT_PR);
        let t = crate::time::uptime_ms();
        while self.op.r32(off) & PORT_PR != 0 && crate::time::uptime_ms() - t < 100 {
            crate::task::sleep_ms(1);
        }
        crate::task::sleep_ms(5);
        let sc = self.op.r32(off);
        self.op.w32(off, keep(sc) | (sc & PORT_RWC));
        if sc & PORT_PE == 0 {
            self.op.w32(off, keep(sc) | PORT_PO);
            info!("EHCI port {port}: tam hızlı aygıt eşlik eden denetleyiciye bırakıldı (desteklenmiyor)");
            return None;
        }
        Some(3)
    }
}

impl Host for Ehci {
    fn control(&self, dev: &UsbDevice, setup: SetupPacket, data_out: Option<&[u8]>) -> KResult<usize> {
        self.control_at(dev.slot, dev.buf_phys, setup, data_out)
    }

    fn configure_endpoint(&self, dev: &UsbDevice, ep: &EndpointInfo) -> KResult<u8> {
        let h = handle(ep);
        let periodic = match ep.kind() {
            2 => false,
            3 => true,
            _ => return Err(EINVAL),
        };
        if let Ok(old) = self.ep(dev.slot, h) {
            return Ok(h).inspect(|_| debug!("EHCI: uç nokta {h} zaten var ({:#x})", old.qh));
        }
        let mps = ep.max_packet & 0x7FF;
        let qh = self.qh_new(dev.slot, ep.address & 0x0F, dev.speed, mps, false, periodic, &dev.route)?;
        self.link(qh, periodic);
        self.eps.lock().insert((dev.slot, h), Ep { addr: dev.slot, qh, periodic, max_packet: mps.max(8) });
        Ok(h)
    }

    fn queue_transfer(&self, dev: &UsbDevice, h: u8, phys: u64, len: usize, dir_in: bool) -> KResult<u64> {
        if !self.addr64 && phys + len as u64 > 1 << 32 {
            return Err(EIO);
        }
        let ep = self.ep(dev.slot, h)?;
        let page = self.page_alloc()?;
        let mut qtds = Vec::new();
        let pid = if dir_in { PID_IN } else { PID_OUT };
        // Kısa pakette kuyruk boş qTD'ye gidip dursun.
        if let Err(e) = self.data_qtds(page, 0, pid, phys, len, ep.max_packet as usize, false, self.dead_qtd as u32, &mut qtds) {
            self.pool.lock().push(page);
            return Err(e);
        }
        if let Some(last) = qtds.last() {
            wr(last.0, 2, rd(last.0, 2) | TOK_IOC);
        }
        Ok(self.submit(&ep, page, qtds))
    }

    fn wait(&self, token: u64, _len: usize, timeout_ms: u64) -> Option<KResult<usize>> {
        let deadline = if timeout_ms == 0 { u64::MAX } else { crate::time::uptime_ms() + timeout_ms };
        loop {
            if !self.xfers.lock().contains_key(&token) {
                return Some(Err(ENODEV)); // aygıt çıkarıldı
            }
            if let Some(r) = self.poll(token) {
                return Some(r);
            }
            if crate::time::uptime_ms() >= deadline {
                // İptal: kuyruk durdurulur (değişim biti korunur), qTD'ler
                // emekliye ayrılır; sayfa denetleyici bırakana dek kullanılmaz.
                if let Some(x) = self.xfers.lock().remove(&token) {
                    wr(x.qh, 4, LINK_T);
                    wr(x.qh, 6, rd(x.qh, 6) & TOK_TOGGLE);
                    self.retire(&x);
                }
                return None;
            }
            crate::task::sleep_ms(2);
        }
    }

    fn address(self: Arc<Self>, route: Route, speed: u8) -> KResult<Arc<UsbDevice>> {
        let _g = self.enum_lock.lock();
        let addr = self.alloc_addr().ok_or(ENOSPC)?;
        let buf = frame::alloc_zeroed_dma32().ok_or(ENOMEM)?;
        let fail = |e: isize| {
            self.addrs.lock()[addr as usize] = false;
            unsafe { frame::free(buf) };
            Err(e)
        };
        // Adres 0'da EP0
        let mps0: u16 = if speed == 3 { 64 } else { 8 };
        let qh0 = match self.qh_new(0, 0, speed, mps0, true, false, &route) {
            Ok(q) => q,
            Err(e) => return fail(e),
        };
        self.link(qh0, false);
        self.eps.lock().insert((0, 0), Ep { addr: 0, qh: qh0, periodic: false, max_packet: mps0 });
        let head = self.control_at(0, buf, SetupPacket::get_descriptor(1, 0, 8), None);
        let real_mps = head
            .ok()
            .map(|_| unsafe { read_volatile((mm::phys_to_virt(buf) as *const u8).add(7)) })
            .filter(|&m| m >= 8)
            .unwrap_or(mps0 as u8) as u16;
        let set = self.control_at(
            0,
            buf,
            SetupPacket { request_type: 0, request: 5, value: addr as u16, index: 0, length: 0 },
            None,
        );
        self.eps.lock().remove(&(0, 0));
        self.unlink(qh0, false);
        if let Err(e) = set {
            return fail(e);
        }
        crate::task::sleep_ms(2); // SET_ADDRESS toparlanma süresi
        let qh = match self.qh_new(addr, 0, speed, real_mps, true, false, &route) {
            Ok(q) => q,
            Err(e) => return fail(e),
        };
        self.link(qh, false);
        self.eps.lock().insert((addr, 0), Ep { addr, qh, periodic: false, max_packet: real_mps });
        let dev = Arc::new(UsbDevice {
            ctrl: self.clone(),
            slot: addr,
            port: route.root_port,
            path: route.path(),
            route,
            hub: IrqMutex::new(None),
            speed,
            buf_phys: buf,
            lock: Mutex::new(()),
            desc: IrqMutex::new(DeviceDescriptor::default()),
        });
        let raw = match dev.control_in(SetupPacket::get_descriptor(1, 0, 18)) {
            Ok(r) => r,
            Err(e) => {
                self.release(&dev);
                return Err(e);
            }
        };
        match DeviceDescriptor::parse(&raw) {
            Some(d) => *dev.desc.lock() = d,
            None => {
                self.release(&dev);
                return Err(EIO);
            }
        }
        Ok(dev)
    }

    fn release(&self, dev: &UsbDevice) {
        // Önce bekleyen aktarımlar emekliye (QH'ler henüz geçerliyken),
        // sonra QH'ler halkadan çıkarılıp bırakılır.
        let gone: Vec<Xfer> = {
            let mut x = self.xfers.lock();
            let keys: Vec<u64> = x.iter().filter(|(_, v)| v.addr == dev.slot).map(|(k, _)| *k).collect();
            keys.into_iter().filter_map(|k| x.remove(&k)).collect()
        };
        for x in &gone {
            self.retire(x);
        }
        let eps: Vec<((u8, u8), Ep)> = {
            let mut m = self.eps.lock();
            let keys: Vec<(u8, u8)> = m.keys().filter(|k| k.0 == dev.slot).copied().collect();
            keys.into_iter().filter_map(|k| m.remove(&k).map(|e| (k, e))).collect()
        };
        for (_, ep) in eps {
            wr(ep.qh, 4, LINK_T);
            self.unlink(ep.qh, ep.periodic);
        }
        self.addrs.lock()[dev.slot as usize] = false;
    }

    fn name(&self) -> &'static str {
        "EHCI"
    }
}

/// Kök port görevi: bağlantıları yoklar.
fn root_task(c: Arc<Ehci>) {
    let mut attached: BTreeMap<u8, Arc<UsbDevice>> = BTreeMap::new();
    loop {
        for port in 1..=c.ports {
            let off = c.portsc(port);
            let sc = c.op.r32(off);
            if sc & PORT_PO != 0 {
                continue; // eşlik edene bırakılmış
            }
            let changed = sc & PORT_CSC != 0;
            if changed {
                c.op.w32(off, (sc & !PORT_RWC) | PORT_CSC);
            }
            let connected = sc & PORT_CCS != 0;
            if (!connected || changed)
                && let Some(dev) = attached.remove(&port)
            {
                info!("USB: port {} aygıtı çıkarıldı", dev.path);
                super::detach(&dev);
            }
            if connected && !attached.contains_key(&port) && (changed || sc & PORT_PE == 0) {
                crate::task::sleep_ms(100);
                let Some(speed) = c.reset_port(port) else { continue };
                match c.clone().address(Route::root(port), speed) {
                    Ok(dev) => {
                        super::attach(&dev);
                        attached.insert(port, dev);
                    }
                    Err(e) => debug!("EHCI port {port}: numaralandırılamadı ({})", larp_abi::errno::describe(e)),
                }
            }
        }
        crate::task::sleep_ms(250);
    }
}

/// BIOS'tan sahipliği alır (PCI yapılandırma alanındaki USBLEGSUP).
fn bios_handoff(dev: &crate::drivers::pci::Device, hcc: u32) {
    use crate::drivers::pci::{read32, write32};
    let mut eecp = ((hcc >> 8) & 0xFF) as u16;
    let mut guard = 0;
    while eecp >= 0x40 && guard < 8 {
        guard += 1;
        let v = read32(dev.addr, eecp);
        if v & 0xFF == 1 {
            write32(dev.addr, eecp, v | (1 << 24));
            let t = crate::time::uptime_ms();
            while read32(dev.addr, eecp) & (1 << 16) != 0 && crate::time::uptime_ms() - t < 1000 {
                core::hint::spin_loop();
            }
            if read32(dev.addr, eecp) & (1 << 16) != 0 {
                warn!("EHCI {}: BIOS denetleyiciyi bırakmadı", dev.addr);
                write32(dev.addr, eecp, read32(dev.addr, eecp) & !(1 << 16));
            }
            write32(dev.addr, eecp + 4, 0); // SMI'ları kapat
        }
        eecp = ((v >> 8) & 0xFF) as u16;
    }
}

fn init_controller(dev: &'static crate::drivers::pci::Device) -> Option<()> {
    dev.enable();
    let (base, _) = dev.map_bar(0)?;
    let cap = Mmio(base as u64);
    let caplen = cap.r32(0) & 0xFF;
    let hcs = cap.r32(0x04);
    let hcc = cap.r32(0x08);
    let op = Mmio(cap.0 + caplen as u64);
    let ports = (hcs & 0xF) as u8;
    let ppc = hcs & (1 << 4) != 0;
    let addr64 = hcc & 1 != 0;
    bios_handoff(dev, hcc);

    // Durdur, sıfırla.
    op.w32(USBINTR, 0);
    op.w32(USBCMD, op.r32(USBCMD) & !CMD_RS);
    let t = crate::time::uptime_ms();
    while op.r32(USBSTS) & STS_HALTED == 0 && crate::time::uptime_ms() - t < 50 {
        core::hint::spin_loop();
    }
    op.w32(USBCMD, CMD_HCRESET);
    let t = crate::time::uptime_ms();
    while op.r32(USBCMD) & CMD_HCRESET != 0 {
        if crate::time::uptime_ms() - t > 250 {
            warn!("EHCI {}: sıfırlanamadı", dev.addr);
            return None;
        }
        core::hint::spin_loop();
    }
    if addr64 {
        op.w32(CTRLDSSEGMENT, 0); // tüm yapılar 4 GiB altında
    }

    // Boş qTD, eşzamansız baş QH, periyodik çapa QH ve çerçeve listesi
    let dead = frame::alloc_zeroed_dma32()?;
    wr(dead, 0, LINK_T);
    wr(dead, 1, LINK_T);
    wr(dead, 2, 0);
    let head = frame::alloc_zeroed_dma32()?;
    wr(head, 0, head as u32 | LINK_QH);
    wr(head, 1, (1 << 15) | (2 << 12)); // H (halka başı), yüksek hız
    wr(head, 2, 1 << 30);
    wr(head, 4, LINK_T);
    wr(head, 5, LINK_T);
    wr(head, 6, TOK_HALTED);
    let anchor = frame::alloc_zeroed_dma32()?;
    wr(anchor, 0, LINK_T);
    wr(anchor, 1, 2 << 12);
    wr(anchor, 2, (1 << 30) | 0x01);
    wr(anchor, 4, LINK_T);
    wr(anchor, 5, LINK_T);
    wr(anchor, 6, 0);
    let list = frame::alloc_zeroed_dma32()?;
    for i in 0..1024 {
        wr(list, i, anchor as u32 | LINK_QH);
    }
    op.w32(PERIODICLISTBASE, list as u32);
    op.w32(ASYNCLISTADDR, head as u32);
    // Çalıştır: 1024 girdili çerçeve listesi, 8 mikroçerçevede bir kesme eşiği.
    op.w32(USBCMD, (8 << 16) | CMD_PSE | CMD_ASE | CMD_RS);
    op.w32(CONFIGFLAG, 1); // tüm portlar EHCI'ye
    crate::time::busy_wait_ms(5);
    if ppc {
        for p in 1..=ports {
            let off = PORTSC + 4 * (p as usize - 1);
            op.w32(off, (op.r32(off) & !PORT_RWC) | PORT_PP);
        }
        crate::time::busy_wait_ms(20);
    }
    info!("{:<13}: {}, {} port{}", "EHCI", dev.addr, ports, if addr64 { ", 64 bit" } else { "" });
    let c = Arc::new(Ehci {
        op,
        ports,
        ppc,
        async_head: head,
        periodic_anchor: anchor,
        dead_qtd: dead,
        addr64,
        sched: Mutex::new(()),
        enum_lock: Mutex::new(()),
        eps: IrqMutex::new(BTreeMap::new()),
        xfers: IrqMutex::new(BTreeMap::new()),
        pool: IrqMutex::new(Vec::new()),
        limbo: IrqMutex::new(Vec::new()),
        addrs: IrqMutex::new([false; 128]),
    });
    let _ = c.ppc;
    crate::task::spawn("ehci-port", move || root_task(c));
    Some(())
}

pub fn init() {
    for dev in crate::drivers::pci::find_class(0x0C, 0x03) {
        if dev.prog_if == 0x20 && init_controller(dev).is_none() {
            warn!("EHCI {}: başlatılamadı", dev.addr);
        }
    }
}
