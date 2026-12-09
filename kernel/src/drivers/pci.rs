//! PCI / PCI Express veri yolu.
//!
//! Yapılandırma alanına ACPI MCFG tablosundaki ECAM penceresinden (PCIe) ya da
//! yoksa eski 0xCF8/0xCFC G/Ç portlarından erişilir. Açılışta bütün veri yolları
//! taranır; sürücüler [`devices`] listesinden kendi aygıtlarını bulur. Kesmeler
//! için MSI ve MSI-X desteklenir.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use log::{debug, info};
use spin::Once;

use crate::arch::port::Port32;
use crate::sync::IrqMutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl core::fmt::Display for Address {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "{:04x}:{:02x}:{:02x}.{}",
            self.segment, self.bus, self.device, self.function
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Device {
    pub addr: Address,
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub prog_if: u8,
    pub revision: u8,
    pub header_type: u8,
    pub subsystem: u16,
    pub irq_line: u8,
}

#[derive(Clone, Copy, Debug)]
pub enum Bar {
    Memory {
        addr: u64,
        size: u64,
        prefetchable: bool,
    },
    Io {
        port: u16,
        size: u32,
    },
}

impl Bar {
    pub fn mem_addr(&self) -> Option<(u64, u64)> {
        match *self {
            Bar::Memory { addr, size, .. } => Some((addr, size)),
            _ => None,
        }
    }
}

// ───────────────────────────── Yapılandırma alanı ─────────────────────────────

/// ECAM: her veri yolu için 1 MiB'lık pencere, ihtiyaç oldukça eşlenir.
struct Ecam {
    base: u64,
    segment: u16,
    bus_start: u8,
    bus_end: u8,
    mapped: BTreeMap<u8, u64>,
}

static ECAM: IrqMutex<Vec<Ecam>> = IrqMutex::new(Vec::new());
static LEGACY_LOCK: IrqMutex<()> = IrqMutex::new(());

fn ecam_ptr(a: Address, offset: u16) -> Option<*mut u32> {
    let mut regions = ECAM.lock();
    let r = regions
        .iter_mut()
        .find(|r| r.segment == a.segment && a.bus >= r.bus_start && a.bus <= r.bus_end)?;
    let bus_virt = match r.mapped.get(&a.bus) {
        Some(&v) => v,
        None => {
            let phys = r.base + (((a.bus - r.bus_start) as u64) << 20);
            let v = crate::mm::map_mmio(phys, 1 << 20) as u64;
            r.mapped.insert(a.bus, v);
            v
        }
    };
    let off = ((a.device as u64) << 15) | ((a.function as u64) << 12) | (offset as u64 & 0xFFC);
    Some((bus_virt + off) as *mut u32)
}

pub fn read32(a: Address, offset: u16) -> u32 {
    if let Some(p) = ecam_ptr(a, offset) {
        return unsafe { core::ptr::read_volatile(p) };
    }
    if a.segment != 0 || offset >= 256 {
        return 0xFFFF_FFFF;
    }
    let _g = LEGACY_LOCK.lock();
    unsafe {
        Port32::new(0xCF8).write(legacy_addr(a, offset));
        Port32::new(0xCFC).read()
    }
}

pub fn write32(a: Address, offset: u16, value: u32) {
    if let Some(p) = ecam_ptr(a, offset) {
        unsafe { core::ptr::write_volatile(p, value) };
        return;
    }
    if a.segment != 0 || offset >= 256 {
        return;
    }
    let _g = LEGACY_LOCK.lock();
    unsafe {
        Port32::new(0xCF8).write(legacy_addr(a, offset));
        Port32::new(0xCFC).write(value);
    }
}

fn legacy_addr(a: Address, offset: u16) -> u32 {
    0x8000_0000
        | ((a.bus as u32) << 16)
        | ((a.device as u32) << 11)
        | ((a.function as u32) << 8)
        | (offset as u32 & 0xFC)
}

pub fn read16(a: Address, offset: u16) -> u16 {
    (read32(a, offset & !3) >> ((offset & 2) * 8)) as u16
}

pub fn read8(a: Address, offset: u16) -> u8 {
    (read32(a, offset & !3) >> ((offset & 3) * 8)) as u8
}

pub fn write16(a: Address, offset: u16, value: u16) {
    let shift = (offset & 2) * 8;
    let old = read32(a, offset & !3);
    let new = (old & !(0xFFFF << shift)) | ((value as u32) << shift);
    write32(a, offset & !3, new);
}

pub fn write8(a: Address, offset: u16, value: u8) {
    let shift = (offset & 3) * 8;
    let old = read32(a, offset & !3);
    let new = (old & !(0xFF << shift)) | ((value as u32) << shift);
    write32(a, offset & !3, new);
}

// ───────────────────────────── Aygıt işlemleri ─────────────────────────────

pub const CMD_IO: u16 = 1 << 0;
pub const CMD_MEMORY: u16 = 1 << 1;
pub const CMD_BUS_MASTER: u16 = 1 << 2;
pub const CMD_INTX_DISABLE: u16 = 1 << 10;

pub const CAP_MSI: u8 = 0x05;
pub const CAP_VENDOR: u8 = 0x09;
pub const CAP_PCIE: u8 = 0x10;
pub const CAP_MSIX: u8 = 0x11;

impl Device {
    /// Bellek/G/Ç erişimini ve DMA'yı (bus master) açar.
    pub fn enable(&self) {
        let cmd = read16(self.addr, 0x04);
        write16(self.addr, 0x04, cmd | CMD_IO | CMD_MEMORY | CMD_BUS_MASTER);
    }

    /// `index` numaralı BAR'ı (boyutuyla) okur. 64-bit BAR'lar iki yuva kaplar.
    pub fn bar(&self, index: u8) -> Option<Bar> {
        if index > 5 || (self.header_type & 0x7F) != 0 {
            return None;
        }
        let off = 0x10 + index as u16 * 4;
        let lo = read32(self.addr, off);
        // Boyutu ölçerken çözümlemeyi kapat.
        let cmd = read16(self.addr, 0x04);
        write16(self.addr, 0x04, cmd & !(CMD_IO | CMD_MEMORY));
        let bar = if lo & 1 == 1 {
            write32(self.addr, off, 0xFFFF_FFFF);
            let mask = read32(self.addr, off) & !3;
            write32(self.addr, off, lo);
            let size = (!mask).wrapping_add(1) & 0xFFFF;
            if lo & !3 == 0 {
                None
            } else {
                Some(Bar::Io {
                    port: (lo & !3) as u16,
                    size,
                })
            }
        } else {
            let is64 = (lo >> 1) & 3 == 2;
            let prefetchable = lo & 8 != 0;
            write32(self.addr, off, 0xFFFF_FFFF);
            let mask_lo = read32(self.addr, off) & !0xF;
            write32(self.addr, off, lo);
            let (addr, size) = if is64 {
                let hi = read32(self.addr, off + 4);
                write32(self.addr, off + 4, 0xFFFF_FFFF);
                let mask_hi = read32(self.addr, off + 4);
                write32(self.addr, off + 4, hi);
                let mask = ((mask_hi as u64) << 32) | mask_lo as u64;
                (
                    ((hi as u64) << 32) | (lo & !0xF) as u64,
                    (!mask).wrapping_add(1),
                )
            } else {
                (
                    (lo & !0xF) as u64,
                    (!(mask_lo as u64) & 0xFFFF_FFFF).wrapping_add(1),
                )
            };
            if addr == 0 {
                None
            } else {
                Some(Bar::Memory {
                    addr,
                    size,
                    prefetchable,
                })
            }
        };
        write16(self.addr, 0x04, cmd);
        bar
    }

    /// Bir bellek BAR'ını önbelleksiz olarak eşler.
    pub fn map_bar(&self, index: u8) -> Option<(*mut u8, u64)> {
        let (addr, size) = self.bar(index)?.mem_addr()?;
        Some((crate::mm::map_mmio(addr, size as usize), size))
    }

    /// Yetenek listesini dolaşır: (kimlik, ofset) çiftleri.
    pub fn capabilities(&self) -> Vec<(u8, u16)> {
        let mut out = Vec::new();
        if read16(self.addr, 0x06) & (1 << 4) == 0 {
            return out;
        }
        let mut ptr = read8(self.addr, 0x34) as u16 & !3;
        let mut guard = 0;
        while ptr != 0 && guard < 48 {
            let id = read8(self.addr, ptr);
            out.push((id, ptr));
            ptr = read8(self.addr, ptr + 1) as u16 & !3;
            guard += 1;
        }
        out
    }

    pub fn find_capability(&self, id: u8) -> Option<u16> {
        self.capabilities()
            .into_iter()
            .find(|&(c, _)| c == id)
            .map(|(_, o)| o)
    }

    /// MSI'yi etkinleştirir: aygıt kesmesi BSP'ye `vector` olarak gelir.
    pub fn enable_msi(&self, vector: u8) -> bool {
        let Some(cap) = self.find_capability(CAP_MSI) else {
            return false;
        };
        let ctrl = read16(self.addr, cap + 2);
        let is64 = ctrl & (1 << 7) != 0;
        let (addr, data) = msi_message(vector);
        write32(self.addr, cap + 4, addr as u32);
        if is64 {
            write32(self.addr, cap + 8, (addr >> 32) as u32);
            write16(self.addr, cap + 12, data as u16);
        } else {
            write16(self.addr, cap + 8, data as u16);
        }
        // Tek mesaj (MME = 0), etkin.
        write16(self.addr, cap + 2, (ctrl & !(7 << 4)) | 1);
        self.disable_intx();
        true
    }

    /// MSI-X'i etkinleştirir; tablodaki her girdi `vectors[i]`'ye yönlendirilir.
    pub fn enable_msix(&self, vectors: &[u8]) -> bool {
        let Some(cap) = self.find_capability(CAP_MSIX) else {
            return false;
        };
        let ctrl = read16(self.addr, cap + 2);
        let table_size = (ctrl & 0x7FF) as usize + 1;
        let table = read32(self.addr, cap + 4);
        let bir = (table & 7) as u8;
        let offset = (table & !7) as u64;
        let Some((addr, _)) = self.bar(bir).and_then(|b| b.mem_addr()) else {
            return false;
        };
        let base = crate::mm::map_mmio(addr + offset, table_size * 16) as *mut u32;
        // Etkinleştir + hepsini maskele, girdileri yaz, maskeyi kaldır.
        write16(self.addr, cap + 2, ctrl | (1 << 15) | (1 << 14));
        for i in 0..table_size {
            let (a, d) = msi_message(*vectors.get(i).unwrap_or(&vectors[vectors.len() - 1]));
            unsafe {
                let e = base.add(i * 4);
                core::ptr::write_volatile(e, a as u32);
                core::ptr::write_volatile(e.add(1), (a >> 32) as u32);
                core::ptr::write_volatile(e.add(2), d);
                core::ptr::write_volatile(e.add(3), 0); // maskesiz
            }
        }
        write16(self.addr, cap + 2, (ctrl | (1 << 15)) & !(1 << 14));
        self.disable_intx();
        true
    }

    pub fn disable_intx(&self) {
        let cmd = read16(self.addr, 0x04);
        write16(self.addr, 0x04, cmd | CMD_INTX_DISABLE);
    }

    pub fn class_name(&self) -> &'static str {
        class_name(self.class, self.subclass, self.prog_if)
    }
}

/// MSI adres/veri çifti: BSP'nin yerel APIC'ine, kenar tetiklemeli, sabit teslim.
fn msi_message(vector: u8) -> (u64, u32) {
    let dest = crate::smp::cpu(0).map(|c| c.apic_id).unwrap_or(0);
    (0xFEE0_0000 | ((dest as u64 & 0xFF) << 12), vector as u32)
}

// ───────────────────────────── Tarama ─────────────────────────────

static DEVICES: Once<Vec<Device>> = Once::new();

pub fn devices() -> &'static [Device] {
    DEVICES.get().map(|v| v.as_slice()).unwrap_or(&[])
}

/// Sınıf/alt sınıf ile eşleşen aygıtlar.
pub fn find_class(class: u8, subclass: u8) -> impl Iterator<Item = &'static Device> {
    devices()
        .iter()
        .filter(move |d| d.class == class && d.subclass == subclass)
}

pub fn find_id(vendor: u16, device: u16) -> impl Iterator<Item = &'static Device> {
    devices()
        .iter()
        .filter(move |d| d.vendor == vendor && d.device == device)
}

fn probe(a: Address) -> Option<Device> {
    let id = read32(a, 0);
    if id & 0xFFFF == 0xFFFF {
        return None;
    }
    let class = read32(a, 0x08);
    let header_type = read8(a, 0x0E);
    Some(Device {
        addr: a,
        vendor: id as u16,
        device: (id >> 16) as u16,
        revision: class as u8,
        prog_if: (class >> 8) as u8,
        subclass: (class >> 16) as u8,
        class: (class >> 24) as u8,
        header_type,
        subsystem: if header_type & 0x7F == 0 {
            read16(a, 0x2E)
        } else {
            0
        },
        irq_line: read8(a, 0x3C),
    })
}

fn scan_bus(segment: u16, bus: u8, out: &mut Vec<Device>, depth: u32) {
    if depth > 32 {
        return;
    }
    for device in 0..32u8 {
        let a = Address {
            segment,
            bus,
            device,
            function: 0,
        };
        let Some(d0) = probe(a) else { continue };
        let funcs = if d0.header_type & 0x80 != 0 { 8 } else { 1 };
        for function in 0..funcs {
            let Some(d) = probe(Address { function, ..a }) else {
                continue;
            };
            if out.iter().any(|x| x.addr == d.addr) {
                continue;
            }
            out.push(d);
            if d.class == 0x06 && d.subclass == 0x04 && d.header_type & 0x7F == 1 {
                let secondary = read8(d.addr, 0x19);
                if secondary > bus {
                    scan_bus(segment, secondary, out, depth + 1);
                }
            }
        }
    }
}

pub fn init() {
    let acpi = crate::acpi::info();
    {
        let mut e = ECAM.lock();
        for r in &acpi.ecam {
            e.push(Ecam {
                base: r.base,
                segment: r.segment,
                bus_start: r.bus_start,
                bus_end: r.bus_end,
                mapped: BTreeMap::new(),
            });
        }
    }
    let ranges: Vec<(u16, u8, u8)> = if acpi.ecam.is_empty() {
        alloc::vec![(0, 0, 255)]
    } else {
        acpi.ecam
            .iter()
            .map(|r| (r.segment, r.bus_start, r.bus_end))
            .collect()
    };

    // Köprüleri izleyerek yalnızca var olan veri yollarını tara.
    let mut found = Vec::new();
    for (segment, b0, _) in ranges {
        let host = Address {
            segment,
            bus: b0,
            device: 0,
            function: 0,
        };
        match probe(host) {
            Some(h) if h.header_type & 0x80 != 0 => {
                // Birden çok ana köprü: her işlev ayrı bir veri yolu.
                for f in 0..8u8 {
                    if probe(Address {
                        function: f,
                        ..host
                    })
                    .is_some()
                    {
                        scan_bus(segment, b0 + f, &mut found, 0);
                    }
                }
            }
            _ => scan_bus(segment, b0, &mut found, 0),
        }
    }
    for d in &found {
        debug!(
            "  {} {:04x}:{:04x} {:02x}.{:02x}.{:02x} {}",
            d.addr,
            d.vendor,
            d.device,
            d.class,
            d.subclass,
            d.prog_if,
            d.class_name()
        );
    }
    info!(
        "PCI          : {} aygıt ({})",
        found.len(),
        if acpi.ecam.is_empty() {
            "G/Ç portları"
        } else {
            "PCIe ECAM"
        }
    );
    DEVICES.call_once(|| found);
}

/// /proc/pci içeriği.
pub fn describe() -> String {
    let mut s = String::new();
    for d in devices() {
        let _ = writeln!(
            s,
            "{} {:04x}:{:04x} [{:02x}{:02x}] {} ({})",
            d.addr,
            d.vendor,
            d.device,
            d.class,
            d.subclass,
            d.class_name(),
            vendor_name(d.vendor)
        );
    }
    s
}

pub fn vendor_name(v: u16) -> &'static str {
    match v {
        0x8086 => "Intel",
        0x1022 => "AMD",
        0x10DE => "NVIDIA",
        0x1002 => "AMD/ATI",
        0x1AF4 => "Red Hat (virtio)",
        0x1B36 => "Red Hat (QEMU)",
        0x1234 => "QEMU",
        0x10EC => "Realtek",
        0x14E4 => "Broadcom",
        0x144D => "Samsung",
        0x15AD => "VMware",
        0x80EE => "VirtualBox",
        0x1B21 => "ASMedia",
        0x168C => "Qualcomm Atheros",
        _ => "bilinmeyen üretici",
    }
}

pub fn class_name(class: u8, sub: u8, prog_if: u8) -> &'static str {
    match (class, sub) {
        (0x01, 0x01) => "IDE denetleyicisi",
        (0x01, 0x06) if prog_if == 1 => "SATA denetleyicisi (AHCI)",
        (0x01, 0x06) => "SATA denetleyicisi",
        (0x01, 0x08) => "NVMe denetleyicisi",
        (0x01, 0x00) => "SCSI denetleyicisi",
        (0x01, _) => "depolama denetleyicisi",
        (0x02, 0x00) => "Ethernet denetleyicisi",
        (0x02, 0x80) => "kablosuz ağ denetleyicisi",
        (0x02, _) => "ağ denetleyicisi",
        (0x03, 0x00) => "VGA ekran denetleyicisi",
        (0x03, _) => "ekran denetleyicisi",
        (0x04, 0x01) => "ses aygıtı",
        (0x04, 0x03) => "ses aygıtı (HD Audio)",
        (0x04, _) => "çoklu ortam aygıtı",
        (0x05, _) => "bellek denetleyicisi",
        (0x06, 0x00) => "ana köprü",
        (0x06, 0x01) => "ISA köprüsü",
        (0x06, 0x04) => "PCI-PCI köprüsü",
        (0x06, _) => "köprü",
        (0x07, _) => "iletişim denetleyicisi",
        (0x08, _) => "sistem çevre birimi",
        (0x09, _) => "giriş aygıtı",
        (0x0C, 0x03) => match prog_if {
            0x00 => "USB denetleyicisi (UHCI)",
            0x10 => "USB denetleyicisi (OHCI)",
            0x20 => "USB denetleyicisi (EHCI)",
            0x30 => "USB denetleyicisi (xHCI)",
            _ => "USB denetleyicisi",
        },
        (0x0C, 0x05) => "SMBus denetleyicisi",
        (0x0C, _) => "seri veri yolu denetleyicisi",
        (0x0D, _) => "kablosuz denetleyici",
        _ => "diğer aygıt",
    }
}
