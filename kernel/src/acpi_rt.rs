//! ACPI çalışma zamanı: AML ad alanı, SCI kesmesi, sabit olaylar (güç
//! düğmesi), GPE'ler, gömülü denetleyici (EC) sorguları ve Notify
//! işleme; kapak, pil ve AC bilgisi.
//!
//! Kesme işleyicisi yalnızca durum bitlerini okur, olayı kaynağında
//! susturur ve "acpi" görevini uyandırır. AML yalnızca bu görevde (ve
//! başlatma/kapanış sırasında) çalışır; tüm AML erişimi tek bir uyuyan
//! kilitle sıralanır.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};

use log::{debug, info, warn};
use spin::Once;

use crate::aml::{self, Handler, Interp, Value};
use crate::arch::port::{Port8, Port16, Port32};
use crate::mm::{self, paging::CacheMode};
use crate::sync::{IrqMutex, Mutex, WaitQueue};

struct Aml(Interp);
// Yorumlayıcı Rc/RefCell kullanır; tüm erişim AML kilidiyle sıralanır.
unsafe impl Send for Aml {}

static AML: Mutex<Option<Aml>> = Mutex::new(None);

/// AML yorumlayıcısıyla bir işlem yapar (yoksa `None`).
pub fn with<R>(f: impl FnOnce(&mut Interp) -> R) -> Option<R> {
    let mut g = AML.lock();
    g.as_mut().map(|a| f(&mut a.0))
}

// ───────────────────────────── İşletim sistemi hizmetleri ─────────────────────────────

struct Kh {
    /// Fiziksel sayfa → sanal adres (iki sayfalık eşlemeler)
    maps: IrqMutex<BTreeMap<u64, u64>>,
}

impl Kh {
    fn virt(&self, phys: u64) -> u64 {
        let page = phys & !0xFFF;
        let mut m = self.maps.lock();
        let v = *m.entry(page).or_insert_with(|| {
            let cache = if mm::is_ram(page) { CacheMode::WriteBack } else { CacheMode::Uncached };
            mm::map_physical(page, 8192, cache) as u64
        });
        v + (phys & 0xFFF)
    }
}

impl Handler for Kh {
    fn read_mem(&self, addr: u64, bits: u8) -> u64 {
        let v = self.virt(addr);
        unsafe {
            match bits {
                8 => core::ptr::read_volatile(v as *const u8) as u64,
                16 => core::ptr::read_volatile(v as *const u16) as u64,
                32 => core::ptr::read_volatile(v as *const u32) as u64,
                _ => core::ptr::read_volatile(v as *const u64),
            }
        }
    }

    fn write_mem(&self, addr: u64, bits: u8, val: u64) {
        let v = self.virt(addr);
        unsafe {
            match bits {
                8 => core::ptr::write_volatile(v as *mut u8, val as u8),
                16 => core::ptr::write_volatile(v as *mut u16, val as u16),
                32 => core::ptr::write_volatile(v as *mut u32, val as u32),
                _ => core::ptr::write_volatile(v as *mut u64, val),
            }
        }
    }

    fn read_io(&self, port: u16, bits: u8) -> u32 {
        unsafe {
            match bits {
                8 => Port8::new(port).read() as u32,
                16 => Port16::new(port).read() as u32,
                32 => Port32::new(port).read(),
                // 64 bit G/Ç yok: iki 32 bitlik okuma yerine alt yarı
                _ => Port32::new(port).read(),
            }
        }
    }

    fn write_io(&self, port: u16, bits: u8, v: u32) {
        unsafe {
            match bits {
                8 => Port8::new(port).write(v as u8),
                16 => Port16::new(port).write(v as u16),
                _ => Port32::new(port).write(v),
            }
        }
    }

    fn read_pci(&self, seg: u16, bus: u8, dev: u8, func: u8, off: u16, bits: u8) -> u32 {
        use crate::drivers::pci;
        let a = pci::Address { segment: seg, bus, device: dev, function: func };
        match bits {
            8 => pci::read8(a, off) as u32,
            16 => pci::read16(a, off) as u32,
            _ => pci::read32(a, off),
        }
    }

    fn write_pci(&self, seg: u16, bus: u8, dev: u8, func: u8, off: u16, bits: u8, v: u32) {
        use crate::drivers::pci;
        let a = pci::Address { segment: seg, bus, device: dev, function: func };
        match bits {
            8 => pci::write8(a, off, v as u8),
            16 => pci::write16(a, off, v as u16),
            _ => pci::write32(a, off, v),
        }
    }

    fn ec_read(&self, off: u8) -> u8 {
        ec::read(off).unwrap_or(0)
    }

    fn ec_write(&self, off: u8, v: u8) {
        let _ = ec::write(off, v);
    }

    fn sleep_ms(&self, ms: u64) {
        if crate::arch::interrupts::are_enabled() {
            crate::task::sleep_ms(ms);
        } else {
            crate::time::busy_wait_ms(ms);
        }
    }

    fn stall_us(&self, us: u64) {
        crate::time::busy_wait_ns(us * 1000);
    }

    fn timer_100ns(&self) -> u64 {
        crate::time::uptime_ns() / 100
    }

    fn notify(&self, path: &str, value: u64) {
        NOTIFY.lock().push_back((String::from(path), value));
        EVENTS.wake_all();
    }

    fn debug(&self, msg: &str) {
        debug!("{msg}");
    }

    fn table(&self, sig: &str, oem: &str, oem_table: &str) -> Option<&'static [u8]> {
        let info = crate::acpi::try_info()?;
        info.tables.iter().find_map(|(s, _, d)| {
            let ok = s == sig.as_bytes()
                && (oem.is_empty() || d.get(10..16).is_some_and(|x| trim_eq(x, oem)))
                && (oem_table.is_empty() || d.get(16..24).is_some_and(|x| trim_eq(x, oem_table)));
            ok.then_some(*d)
        })
    }
}

fn trim_eq(a: &[u8], b: &str) -> bool {
    core::str::from_utf8(a).map(|s| s.trim_end_matches(['\0', ' '])).ok() == Some(b.trim_end_matches(['\0', ' ']))
}

// ───────────────────────────── Gömülü denetleyici (EC) ─────────────────────────────

mod ec {
    use super::*;

    pub static DATA: AtomicU16 = AtomicU16::new(0);
    pub static CMD: AtomicU16 = AtomicU16::new(0);
    static LOCK: IrqMutex<()> = IrqMutex::new(());
    static WARNED: AtomicBool = AtomicBool::new(false);

    const OBF: u8 = 0x01;
    const IBF: u8 = 0x02;
    pub const SCI_EVT: u8 = 0x20;

    pub fn present() -> bool {
        CMD.load(Ordering::Relaxed) != 0
    }

    pub fn status() -> u8 {
        unsafe { Port8::new(CMD.load(Ordering::Relaxed)).read() }
    }

    fn wait(cond: impl Fn(u8) -> bool) -> Option<()> {
        let t = crate::time::uptime_ns();
        while !cond(status()) {
            if crate::time::uptime_ns() - t > 20_000_000 {
                if !WARNED.swap(true, Ordering::Relaxed) {
                    warn!("EC yanıt vermiyor (durum {:#x})", status());
                }
                return None;
            }
            core::hint::spin_loop();
        }
        Some(())
    }

    fn out_cmd(v: u8) -> Option<()> {
        wait(|s| s & IBF == 0)?;
        unsafe { Port8::new(CMD.load(Ordering::Relaxed)).write(v) };
        Some(())
    }

    fn out_data(v: u8) -> Option<()> {
        wait(|s| s & IBF == 0)?;
        unsafe { Port8::new(DATA.load(Ordering::Relaxed)).write(v) };
        Some(())
    }

    fn in_data() -> Option<u8> {
        wait(|s| s & OBF != 0)?;
        Some(unsafe { Port8::new(DATA.load(Ordering::Relaxed)).read() })
    }

    pub fn read(addr: u8) -> Option<u8> {
        if !present() {
            return None;
        }
        let _g = LOCK.lock();
        out_cmd(0x80)?;
        out_data(addr)?;
        in_data()
    }

    pub fn write(addr: u8, v: u8) -> Option<()> {
        if !present() {
            return None;
        }
        let _g = LOCK.lock();
        out_cmd(0x81)?;
        out_data(addr)?;
        out_data(v)?;
        wait(|s| s & IBF == 0)
    }

    /// Bekleyen sorgu olayının numarası (0 = yok)
    pub fn query() -> Option<u8> {
        let _g = LOCK.lock();
        out_cmd(0x84)?;
        in_data()
    }
}

// ───────────────────────────── Olaylar ─────────────────────────────

const PWRBTN: u16 = 1 << 8;
const SLPBTN: u16 = 1 << 9;

static EVENTS: WaitQueue = WaitQueue::new();
static NOTIFY: IrqMutex<VecDeque<(String, u64)>> = IrqMutex::new(VecDeque::new());
static PENDING_FIXED: AtomicU32 = AtomicU32::new(0);
static PENDING_GPE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Kenar tetiklemeli GPE'ler (durum biti kesmede temizlenir)
static GPE_EDGE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Çalışma zamanında açık tutulan GPE'ler
static GPE_ON: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static GPE_LOCK: IrqMutex<()> = IrqMutex::new(());
static EC_GPE: AtomicU16 = AtomicU16::new(0xFFFF);
static SCI_COUNT: AtomicU64 = AtomicU64::new(0);
static LID_OPEN: AtomicU8 = AtomicU8::new(2); // 2 = bilinmiyor

#[derive(Clone, Copy)]
struct GpeBlock {
    port: u16,
    /// Durum (ya da etkinleştirme) yazmaçlarının bayt sayısı
    len: u16,
    base: u16,
}

struct Hw {
    pm1a_evt: u16,
    pm1b_evt: u16,
    pm1_len: u16,
    blocks: Vec<GpeBlock>,
}

static HW: Once<Hw> = Once::new();

/// Aygıt bilgileri (başlatmada bulunur)
#[derive(Default)]
struct Devices {
    ec: Option<String>,
    batteries: Vec<String>,
    lids: Vec<String>,
    ac: Vec<String>,
    power_buttons: Vec<String>,
}

static DEVICES: Mutex<Devices> = Mutex::new(Devices {
    ec: None,
    batteries: Vec::new(),
    lids: Vec::new(),
    ac: Vec::new(),
    power_buttons: Vec::new(),
});

fn gpe_ports(hw: &Hw, n: u16) -> Option<(u16, u16, u8)> {
    hw.blocks.iter().find_map(|b| {
        (n >= b.base && n < b.base + b.len * 8).then(|| {
            let i = n - b.base;
            (b.port + i / 8, b.port + b.len + i / 8, 1u8 << (i % 8))
        })
    })
}

fn set_gpe_enabled(n: u16, on: bool) {
    let Some(hw) = HW.get() else { return };
    let Some((_, en, bit)) = gpe_ports(hw, n) else { return };
    let _g = GPE_LOCK.lock();
    unsafe {
        let p = Port8::new(en);
        let v = p.read();
        p.write(if on { v | bit } else { v & !bit });
    }
}

fn clear_gpe_status(n: u16) {
    let Some(hw) = HW.get() else { return };
    if let Some((st, _, bit)) = gpe_ports(hw, n) {
        unsafe { Port8::new(st).write(bit) };
    }
}

fn sci_irq(_: &mut crate::arch::interrupts::TrapFrame) {
    let Some(hw) = HW.get() else { return };
    SCI_COUNT.fetch_add(1, Ordering::Relaxed);
    let mut any = false;
    for evt in [hw.pm1a_evt, hw.pm1b_evt] {
        if evt == 0 {
            continue;
        }
        unsafe {
            let sts = Port16::new(evt).read();
            let en = Port16::new(evt + hw.pm1_len / 2).read();
            let ev = sts & en & (PWRBTN | SLPBTN);
            if ev != 0 {
                Port16::new(evt).write(ev);
                PENDING_FIXED.fetch_or(ev as u32, Ordering::AcqRel);
                any = true;
            }
        }
    }
    let _g = GPE_LOCK.lock();
    for b in &hw.blocks {
        for i in 0..b.len {
            unsafe {
                let sts = Port8::new(b.port + i).read();
                let en_port = Port8::new(b.port + b.len + i);
                let en = en_port.read();
                let act = sts & en;
                if act == 0 {
                    continue;
                }
                // Görev işleyene kadar sustur.
                en_port.write(en & !act);
                for bit in 0..8 {
                    if act & (1 << bit) == 0 {
                        continue;
                    }
                    let n = (b.base + i * 8 + bit) as usize;
                    if n >= 256 {
                        continue;
                    }
                    if GPE_EDGE[n / 64].load(Ordering::Relaxed) & (1 << (n % 64)) != 0 {
                        Port8::new(b.port + i).write(1 << bit);
                    }
                    PENDING_GPE[n / 64].fetch_or(1 << (n % 64), Ordering::AcqRel);
                    any = true;
                }
            }
        }
    }
    if any {
        EVENTS.wake_all();
    }
}

fn pending() -> bool {
    PENDING_FIXED.load(Ordering::Acquire) != 0
        || PENDING_GPE.iter().any(|w| w.load(Ordering::Acquire) != 0)
        || !NOTIFY.lock().is_empty()
}

fn event_task() {
    loop {
        EVENTS.wait_until_uninterruptible(pending);
        let fixed = PENDING_FIXED.swap(0, Ordering::AcqRel) as u16;
        if fixed & PWRBTN != 0 {
            power_button();
        }
        if fixed & SLPBTN != 0 {
            info!("Uyku düğmesine basıldı (uyku kipi desteklenmiyor)");
        }
        for w in 0..4 {
            let mut bits = PENDING_GPE[w].swap(0, Ordering::AcqRel);
            while bits != 0 {
                let b = bits.trailing_zeros();
                bits &= bits - 1;
                handle_gpe((w * 64) as u16 + b as u16);
            }
        }
        loop {
            let next = NOTIFY.lock().pop_front();
            let Some((path, v)) = next else { break };
            handle_notify(&path, v);
        }
    }
}

fn handle_gpe(n: u16) {
    let edge = GPE_EDGE[n as usize / 64].load(Ordering::Relaxed) & (1 << (n % 64)) != 0;
    if n == EC_GPE.load(Ordering::Relaxed) {
        ec_queries();
    } else {
        let l = format!("\\_GPE._L{n:02X}");
        let e = format!("\\_GPE._E{n:02X}");
        let r = with(|i| {
            let m = if i.exists(&l) { l.clone() } else { e.clone() };
            i.try_eval(&m, Vec::new()).map(|r| r.map(|_| ()))
        });
        match r.flatten() {
            Some(Err(err)) => warn!("GPE {n:#x}: {err}"),
            None => debug!("GPE {n:#x}: işleyici yok"),
            _ => {}
        }
    }
    if !edge {
        clear_gpe_status(n);
    }
    if GPE_ON[n as usize / 64].load(Ordering::Relaxed) & (1 << (n % 64)) != 0 {
        set_gpe_enabled(n, true);
    }
}

fn ec_queries() {
    let Some(ec_path) = DEVICES.lock().ec.clone() else { return };
    for _ in 0..32 {
        if ec::status() & ec::SCI_EVT == 0 {
            break;
        }
        let Some(q) = ec::query() else { break };
        if q == 0 {
            break;
        }
        let m = aml::join(&ec_path, &format!("_Q{q:02X}"));
        match with(|i| i.try_eval(&m, Vec::new())).flatten() {
            Some(Err(e)) => warn!("EC sorgusu {q:#x}: {e}"),
            None => debug!("EC sorgusu {q:#x}: işleyici yok"),
            _ => {}
        }
    }
}

fn handle_notify(path: &str, v: u64) {
    let hid = with(|i| i.hid(path)).flatten().unwrap_or_default();
    match hid.as_str() {
        "PNP0C0C" if v == 0x80 => power_button(),
        "PNP0C0E" if v == 0x80 => info!("Uyku düğmesine basıldı (uyku kipi desteklenmiyor)"),
        "PNP0C0D" => {
            let open = with(|i| i.eval_int(&aml::join(path, "_LID")).ok()).flatten();
            if let Some(o) = open {
                LID_OPEN.store((o != 0) as u8, Ordering::Relaxed);
                info!("Kapak {}", if o != 0 { "açıldı" } else { "kapandı" });
            }
        }
        "ACPI0003" => {
            let on = with(|i| i.eval_int(&aml::join(path, "_PSR")).ok()).flatten();
            if let Some(on) = on {
                info!("Güç kaynağı {}", if on != 0 { "takıldı" } else { "çıkarıldı" });
            }
        }
        "PNP0C0A" => debug!("Pil durumu değişti ({path}, {v:#x})"),
        _ => debug!("ACPI Notify({path}, {v:#x})"),
    }
}

static POWER_PRESSED: AtomicBool = AtomicBool::new(false);

fn power_button() {
    if POWER_PRESSED.swap(true, Ordering::AcqRel) {
        return;
    }
    info!("Güç düğmesine basıldı: sistem kapatılıyor");
    crate::println!("\n\x1b[1;33mGüç düğmesine basıldı, sistem kapatılıyor...\x1b[0m");
    crate::power::shutdown();
}

// ───────────────────────────── Başlatma ─────────────────────────────

fn enable_acpi_mode(f: &crate::acpi::FadtInfo) {
    if f.pm1a_control == 0 {
        return;
    }
    let sci_en = || unsafe { Port16::new(f.pm1a_control as u16).read() } & 1 != 0;
    if sci_en() || f.smi_command == 0 || f.acpi_enable == 0 {
        return;
    }
    unsafe { Port8::new(f.smi_command as u16).write(f.acpi_enable) };
    let t = crate::time::uptime_ms();
    while !sci_en() && crate::time::uptime_ms() - t < 3000 {
        crate::task::sleep_ms(10);
    }
    if sci_en() {
        debug!("ACPI kipi açıldı");
    } else {
        warn!("ACPI kipi açılamadı");
    }
}

/// _CRS kaynak şablonundan G/Ç portlarını çıkarır.
fn io_ports(crs: &[u8]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < crs.len() {
        let t = crs[i];
        if t & 0x80 != 0 {
            // Büyük öğe: 3 baytlık başlık
            if i + 3 > crs.len() {
                break;
            }
            let len = u16::from_le_bytes([crs[i + 1], crs[i + 2]]) as usize;
            i += 3 + len;
            continue;
        }
        let name = (t >> 3) & 0xF;
        let len = (t & 7) as usize;
        match name {
            0x8 if i + 4 <= crs.len() => out.push(u16::from_le_bytes([crs[i + 2], crs[i + 3]])),
            0x9 if i + 3 <= crs.len() => out.push(u16::from_le_bytes([crs[i + 1], crs[i + 2]])),
            0xF => break,
            _ => {}
        }
        i += 1 + len;
    }
    out
}

/// AML yorumlayıcısını kurar, aygıtları başlatır ve olayları açar.
pub fn init() {
    let Some(info) = crate::acpi::try_info() else { return };
    let Some(fadt) = info.fadt else { return };
    let t0 = crate::time::uptime_ms();
    let mut i = Interp::new(Box::new(Kh { maps: IrqMutex::new(BTreeMap::new()) }));
    let mut tables = 0;
    for sig in [*b"DSDT", *b"SSDT"] {
        for (s, _, data) in &info.tables {
            if *s == sig {
                if let Err(e) = i.load_table(data) {
                    warn!("AML: {} yüklenemedi: {e}", core::str::from_utf8(s).unwrap_or("?"));
                }
                tables += 1;
            }
        }
    }
    let objects = i.paths().count();
    // APIC kipi
    if let Some(Err(e)) = i.try_eval("\\_PIC", vec![Value::Int(1)]) {
        debug!("\\_PIC: {e}");
    }
    enable_acpi_mode(&fadt);

    // Gömülü denetleyici: önce ECDT, yoksa PNP0C09 aygıtı
    let mut devs = Devices::default();
    if let Some((_, _, d)) = info.tables.iter().find(|(s, _, _)| s == b"ECDT")
        && d.len() >= 66
        && d[36] == 1
        && d[48] == 1
    {
        ec::CMD.store(u64::from_le_bytes(d[40..48].try_into().unwrap()) as u16, Ordering::Relaxed);
        ec::DATA.store(u64::from_le_bytes(d[52..60].try_into().unwrap()) as u16, Ordering::Relaxed);
        EC_GPE.store(d[64] as u16, Ordering::Relaxed);
        let id: String = d[65..].iter().take_while(|&&b| b != 0).map(|&b| b as char).collect();
        devs.ec = Some(aml::normalize(&id));
    }
    if let Some(path) = i.find_hid("PNP0C09").into_iter().find(|p| {
        let st = i.status(p);
        st & 1 != 0
    }) {
        if !ec::present() {
            let crs = i.eval(&aml::join(&path, "_CRS"), Vec::new()).ok();
            if let Some(Value::Buf(b)) = crs {
                let ports = io_ports(&b.borrow());
                if ports.len() >= 2 {
                    ec::DATA.store(ports[0], Ordering::Relaxed);
                    ec::CMD.store(ports[1], Ordering::Relaxed);
                }
            }
        }
        if let Ok(g) = i.eval_int(&aml::join(&path, "_GPE")) {
            EC_GPE.store(g as u16, Ordering::Relaxed);
        }
        devs.ec = Some(path);
    }
    for space in [0u8, 1, 2] {
        i.run_reg(space);
    }
    if ec::present() {
        i.run_reg(3);
        info!(
            "{:<13}: veri {:#x}, komut {:#x}, GPE {:#x}",
            "EC",
            ec::DATA.load(Ordering::Relaxed),
            ec::CMD.load(Ordering::Relaxed),
            EC_GPE.load(Ordering::Relaxed)
        );
    } else {
        devs.ec = None;
    }

    let init_errors = i.init_devices();
    let present = |i: &mut Interp, v: Vec<String>| -> Vec<String> { v.into_iter().filter(|p| i.status(p) & 1 != 0).collect() };
    let mut bats = i.find_hid("PNP0C0A");
    bats.retain(|p| i.status(p) & 1 != 0);
    devs.batteries = bats;
    let lids = i.find_hid("PNP0C0D");
    devs.lids = present(&mut i, lids);
    let ac = i.find_hid("ACPI0003");
    devs.ac = present(&mut i, ac);
    let pb = i.find_hid("PNP0C0C");
    devs.power_buttons = present(&mut i, pb);
    if let Some(l) = devs.lids.first()
        && let Ok(o) = i.eval_int(&aml::join(l, "_LID"))
    {
        LID_OPEN.store((o != 0) as u8, Ordering::Relaxed);
    }

    // GPE'ler: yöntemi olanlar açılır; yalnızca uyandırma için olanlar (_PRW) açılmaz.
    let mut wake = Vec::new();
    for d in i.devices() {
        if let Some(Ok(v)) = i.try_eval(&aml::join(&d, "_PRW"), Vec::new())
            && let Value::Pkg(p) = v
        {
            let first = p.borrow().first().cloned();
            if let Some(Value::Int(n)) = first {
                wake.push(n as u16);
            }
        }
    }
    let mut methods = Vec::new();
    for c in i.children("\\_GPE") {
        let seg = aml::last_seg(&c);
        let (kind, num) = seg.split_at(2);
        if (kind == "_L" || kind == "_E")
            && let Ok(n) = u16::from_str_radix(num, 16)
        {
            methods.push((n, kind == "_E"));
        }
    }
    let n_methods = methods.len();
    let ms = crate::time::uptime_ms() - t0;
    info!(
        "{:<13}: {tables} tablo, {objects} nesne, {} yükleme / {init_errors} başlatma hatası ({ms} ms)",
        "AML",
        i.load_errors
    );
    let mut parts: Vec<String> = Vec::new();
    if !devs.batteries.is_empty() {
        parts.push(format!("{} pil", devs.batteries.len()));
    }
    if !devs.ac.is_empty() {
        parts.push("AC adaptörü".into());
    }
    if !devs.lids.is_empty() {
        parts.push("kapak".into());
    }
    if !devs.power_buttons.is_empty() || fadt.flags & (1 << 4) == 0 {
        parts.push("güç düğmesi".into());
    }
    if !parts.is_empty() {
        info!("{:<13}: {}", "ACPI aygıtlar", parts.join(", "));
    }

    *DEVICES.lock() = devs;
    *AML.lock() = Some(Aml(i));

    setup_events(&fadt, &methods, &wake);
    debug!("GPE: {n_methods} yöntem, {} uyandırma", wake.len());
}

fn setup_events(f: &crate::acpi::FadtInfo, methods: &[(u16, bool)], wake: &[u16]) {
    let mut blocks = Vec::new();
    if f.gpe0_block != 0 && f.gpe0_len >= 2 {
        blocks.push(GpeBlock { port: f.gpe0_block as u16, len: f.gpe0_len as u16 / 2, base: 0 });
    }
    if f.gpe1_block != 0 && f.gpe1_len >= 2 {
        blocks.push(GpeBlock { port: f.gpe1_block as u16, len: f.gpe1_len as u16 / 2, base: f.gpe1_base as u16 });
    }
    let hw = HW.call_once(|| Hw {
        pm1a_evt: f.pm1a_event as u16,
        pm1b_evt: f.pm1b_event as u16,
        pm1_len: f.pm1_event_len.max(4) as u16,
        blocks,
    });
    // Tüm GPE'leri kapat ve durumlarını temizle.
    for b in &hw.blocks {
        for i in 0..b.len {
            unsafe {
                Port8::new(b.port + b.len + i).write(0);
                Port8::new(b.port + i).write(0xFF);
            }
        }
    }
    let enable = |n: u16, edge: bool| {
        if gpe_ports(hw, n).is_none() || n >= 256 {
            return;
        }
        let (w, bit) = (n as usize / 64, 1u64 << (n % 64));
        if edge {
            GPE_EDGE[w].fetch_or(bit, Ordering::Relaxed);
        }
        GPE_ON[w].fetch_or(bit, Ordering::Relaxed);
    };
    for &(n, edge) in methods {
        if !wake.contains(&n) {
            enable(n, edge);
        }
    }
    let ec_gpe = EC_GPE.load(Ordering::Relaxed);
    if ec::present() && ec_gpe != 0xFFFF {
        enable(ec_gpe, true);
    }

    // SCI kesmesi: varsayılan düzey tetiklemeli, etkin düşük
    let (gsi, flags) = crate::acpi::isa_irq_to_gsi(f.sci_interrupt as u8);
    let active_low = matches!(flags & 3, 0 | 3);
    let level = matches!((flags >> 2) & 3, 0 | 3);
    let Some(vec) = crate::arch::interrupts::alloc_vector(sci_irq) else {
        warn!("SCI için kesme vektörü yok");
        return;
    };
    crate::task::spawn("acpi", event_task);
    if !crate::arch::apic::route_gsi(gsi, vec, crate::arch::apic::id(), active_low, level) {
        warn!("SCI (GSI {gsi}) yönlendirilemedi");
        return;
    }
    for w in 0..4 {
        let mut bits = GPE_ON[w].load(Ordering::Relaxed);
        while bits != 0 {
            let b = bits.trailing_zeros();
            bits &= bits - 1;
            set_gpe_enabled((w * 64) as u16 + b as u16, true);
        }
    }
    // Sabit güç düğmesi (FADT PWR_BUTTON bayrağı 0 ise vardır)
    if f.flags & (1 << 4) == 0 {
        for evt in [hw.pm1a_evt, hw.pm1b_evt] {
            if evt != 0 {
                unsafe {
                    Port16::new(evt).write(PWRBTN);
                    let en = Port16::new(evt + hw.pm1_len / 2);
                    en.write(en.read() | PWRBTN);
                }
            }
        }
    }
    debug!("SCI: GSI {gsi}, vektör {vec:#x}{}", if level { ", düzey" } else { "" });
}

// ───────────────────────────── Uyku ve bilgi ─────────────────────────────

/// Kapanmadan önce: `\_PTS(5)` çalıştırır ve `\_S5` değerlerini döner.
pub fn prepare_sleep(state: u8) -> Option<(u16, u16)> {
    let mut g = AML.try_lock()?;
    let i = &mut g.as_mut()?.0;
    if let Some(Err(e)) = i.try_eval("\\_PTS", vec![Value::Int(state as u64)]) {
        debug!("\\_PTS: {e}");
    }
    let name = format!("\\_S{state}_");
    let v = i.eval(&name, Vec::new()).ok()?;
    let Value::Pkg(p) = v else { return None };
    let items = p.borrow().clone();
    let a = i.to_int(items.first()?.clone()).ok()? as u16;
    let b = items.get(1).cloned().and_then(|x| i.to_int(x).ok()).unwrap_or(a as u64) as u16;
    Some((a, b))
}

fn pkg_items(i: &mut Interp, v: Value) -> Vec<Value> {
    match i.resolve(v) {
        Ok(Value::Pkg(p)) => p.borrow().clone(),
        _ => Vec::new(),
    }
}

fn item_int(i: &mut Interp, items: &[Value], n: usize) -> u64 {
    items.get(n).cloned().and_then(|x| i.to_int(x).ok()).unwrap_or(0xFFFF_FFFF)
}

fn item_str(i: &mut Interp, items: &[Value], n: usize) -> String {
    match items.get(n).cloned().and_then(|x| i.resolve(x).ok()) {
        Some(Value::Str(s)) => String::from(s.trim()),
        Some(Value::Buf(b)) => {
            let b = b.borrow();
            String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]).trim().into()
        }
        _ => String::new(),
    }
}

/// /proc/pil: AC, kapak ve pil durumu.
pub fn power_report() -> String {
    let mut s = String::new();
    let devs = DEVICES.lock();
    let (bats, ac, lids) = (devs.batteries.clone(), devs.ac.clone(), devs.lids.clone());
    drop(devs);
    let r = with(|i| {
        for a in &ac {
            if let Ok(on) = i.eval_int(&aml::join(a, "_PSR")) {
                let _ = writeln!(s, "ac: {}", if on != 0 { "takılı" } else { "çıkarılmış" });
            }
        }
        if let Some(l) = lids.first()
            && let Ok(o) = i.eval_int(&aml::join(l, "_LID"))
        {
            let _ = writeln!(s, "kapak: {}", if o != 0 { "açık" } else { "kapalı" });
        }
        if bats.is_empty() {
            let _ = writeln!(s, "pil: yok");
        }
        for b in &bats {
            let name = aml::last_seg(b);
            if i.status(b) & 0x10 == 0 {
                let _ = writeln!(s, "pil {name}: takılı değil");
                continue;
            }
            // _BIX (ACPI 4+) ya da _BIF
            let (info, off) = match i.try_eval(&aml::join(b, "_BIX"), Vec::new()) {
                Some(Ok(v)) => (pkg_items(i, v), 1),
                _ => match i.try_eval(&aml::join(b, "_BIF"), Vec::new()) {
                    Some(Ok(v)) => (pkg_items(i, v), 0),
                    _ => (Vec::new(), 0),
                },
            };
            let bst = match i.try_eval(&aml::join(b, "_BST"), Vec::new()) {
                Some(Ok(v)) => pkg_items(i, v),
                _ => Vec::new(),
            };
            let unit = if item_int(i, &info, off) == 1 { "mAh" } else { "mWh" };
            let design = item_int(i, &info, off + 1);
            let mut full = item_int(i, &info, off + 2);
            if full == 0 || full == 0xFFFF_FFFF {
                full = design;
            }
            let state = item_int(i, &bst, 0);
            let rate = item_int(i, &bst, 1);
            let left = item_int(i, &bst, 2);
            let volt = item_int(i, &bst, 3);
            let pct = if full != 0 && full != 0xFFFF_FFFF && left != 0xFFFF_FFFF {
                (left * 100 / full).min(100)
            } else {
                0
            };
            let st = if state & 2 != 0 {
                "şarj oluyor"
            } else if state & 1 != 0 {
                "boşalıyor"
            } else {
                "dolu"
            };
            let (model, oem) = if off == 1 { (16, 19) } else { (9, 12) };
            let model = item_str(i, &info, model);
            let oem = item_str(i, &info, oem);
            let _ = write!(
                s,
                "pil {name}: yüzde={pct} durum={} kalan={left} tam={full} tasarım={design} birim={unit}",
                st.replace(' ', "_")
            );
            if rate != 0xFFFF_FFFF {
                let _ = write!(s, " oran={rate}");
            }
            if volt != 0xFFFF_FFFF {
                let _ = write!(s, " gerilim={volt}");
            }
            if state & 1 != 0 && rate != 0 && rate != 0xFFFF_FFFF {
                let _ = write!(s, " kalan_dk={}", left * 60 / rate);
            }
            if state & 4 != 0 {
                s.push_str(" kritik=evet");
            }
            let _ = writeln!(s, " model=\"{model}\" üretici=\"{oem}\"");
        }
    });
    if r.is_none() {
        s.push_str("ACPI yok\n");
    }
    s
}

/// /proc/aml: ad alanı dökümü
pub fn dump() -> String {
    with(|i| i.dump()).unwrap_or_default()
}

/// /proc/acpi'ye eklenecek özet satırı
pub fn summary() -> String {
    format!(
        "SCI kesmeleri: {}  kapak: {}\n",
        SCI_COUNT.load(Ordering::Relaxed),
        match LID_OPEN.load(Ordering::Relaxed) {
            0 => "kapalı",
            1 => "açık",
            _ => "yok",
        }
    )
}
