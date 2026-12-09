//! ACPI tablolarının okunması.
//!
//! RSDP → XSDT (veya RSDT) → MADT (işlemciler, APIC'ler), HPET, FADT (güç yönetimi),
//! MCFG (PCIe yapılandırma alanı). AML yorumlayıcısı yoktur; kapatma için gereken
//! `\_S5` değerleri DSDT'den basit bir tarama ile bulunur.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::ptr;

use log::{debug, info, warn};
use spin::Once;

use crate::mm::{self, paging::CacheMode};

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Rsdp {
    signature: [u8; 8],
    checksum: u8,
    oem_id: [u8; 6],
    revision: u8,
    rsdt_address: u32,
    // ACPI 2.0+
    length: u32,
    xsdt_address: u64,
    ext_checksum: u8,
    reserved: [u8; 3],
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct SdtHeader {
    pub signature: [u8; 4],
    pub length: u32,
    pub revision: u8,
    pub checksum: u8,
    pub oem_id: [u8; 6],
    pub oem_table_id: [u8; 8],
    pub oem_revision: u32,
    pub creator_id: u32,
    pub creator_revision: u32,
}

/// ACPI "Generic Address Structure".
#[repr(C, packed)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GenericAddress {
    pub space: u8,
    pub bit_width: u8,
    pub bit_offset: u8,
    pub access_size: u8,
    pub address: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct IoApicInfo {
    pub id: u8,
    pub address: u32,
    pub gsi_base: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct InterruptOverride {
    pub source: u8,
    pub gsi: u32,
    /// Bit 0-1: polarite (3 = aktif düşük), bit 2-3: tetikleme (3 = seviye).
    pub flags: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct EcamRegion {
    pub base: u64,
    pub segment: u16,
    pub bus_start: u8,
    pub bus_end: u8,
}

#[derive(Debug, Default)]
pub struct AcpiInfo {
    pub revision: u8,
    pub oem: [u8; 6],
    pub local_apic_address: u64,
    pub cpu_apic_ids: Vec<u32>,
    pub io_apics: Vec<IoApicInfo>,
    pub overrides: Vec<InterruptOverride>,
    pub has_legacy_pic: bool,
    pub hpet_address: Option<u64>,
    pub ecam: Vec<EcamRegion>,
    pub fadt: Option<FadtInfo>,
    /// Tüm tablolar (DSDT dahil): imza, fiziksel adres, içerik
    pub tables: Vec<([u8; 4], u64, &'static [u8])>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct FadtInfo {
    pub sci_interrupt: u16,
    pub smi_command: u32,
    pub acpi_enable: u8,
    pub pm1a_control: u32,
    pub pm1b_control: u32,
    pub pm1a_event: u32,
    pub pm1b_event: u32,
    /// PM1 olay bloğu uzunluğu (durum + etkinleştirme)
    pub pm1_event_len: u8,
    /// GPE0/GPE1 blokları (G/Ç portu), uzunlukları ve GPE1'in ilk numarası
    pub gpe0_block: u32,
    pub gpe0_len: u8,
    pub gpe1_block: u32,
    pub gpe1_len: u8,
    pub gpe1_base: u8,
    pub pm_timer: u32,
    pub century_register: u8,
    pub boot_arch_flags: u16,
    pub flags: u32,
    pub reset_register: GenericAddress,
    pub reset_value: u8,
    /// `\_S5` (yumuşak kapatma) için SLP_TYP değerleri.
    pub s5: Option<(u16, u16)>,
    /// DSDT'nin fiziksel adresi
    pub dsdt: u64,
}

static INFO: Once<AcpiInfo> = Once::new();

pub fn info() -> &'static AcpiInfo {
    INFO.get().expect("ACPI başlatılmadı")
}

pub fn try_info() -> Option<&'static AcpiInfo> {
    INFO.get()
}

fn checksum_ok(p: *const u8, len: usize) -> bool {
    (0..len).fold(0u8, |acc, i| acc.wrapping_add(unsafe { *p.add(i) })) == 0
}

/// Bir ACPI tablosunu (tam uzunluğuyla) eşleyip başlığına işaretçi döner.
fn map_table(phys: u64) -> Option<*const SdtHeader> {
    if phys == 0 {
        return None;
    }
    let head = mm::map_physical(
        phys,
        core::mem::size_of::<SdtHeader>(),
        CacheMode::WriteBack,
    ) as *const SdtHeader;
    let len = unsafe { ptr::read_unaligned(&raw const (*head).length) } as usize;
    if len < core::mem::size_of::<SdtHeader>() || len > 16 * 1024 * 1024 {
        return None;
    }
    let full = mm::map_physical(phys, len, CacheMode::WriteBack) as *const SdtHeader;
    if !checksum_ok(full as *const u8, len) {
        let sig = unsafe { ptr::read_unaligned(&raw const (*full).signature) };
        warn!(
            "ACPI tablosu {:?} sağlama toplamı hatalı",
            core::str::from_utf8(&sig).unwrap_or("?")
        );
    }
    Some(full)
}

fn table_data(t: *const SdtHeader) -> &'static [u8] {
    let len = unsafe { ptr::read_unaligned(&raw const (*t).length) } as usize;
    unsafe { core::slice::from_raw_parts(t as *const u8, len) }
}

fn rd16(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}
fn rd32(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
fn rd64(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}

pub fn init() {
    let Some(rsdp_resp) = crate::boot::RSDP.response() else {
        warn!("ACPI RSDP bulunamadı");
        INFO.call_once(AcpiInfo::default);
        return;
    };
    let addr = rsdp_resp.address as u64;
    // Base revision 3 dışında Limine sanal (HHDM) adres verir.
    let rsdp_phys = if addr >= mm::hhdm() {
        addr - mm::hhdm()
    } else {
        addr
    };
    let rsdp_ptr = mm::map_physical(
        rsdp_phys,
        core::mem::size_of::<Rsdp>(),
        CacheMode::WriteBack,
    ) as *const Rsdp;
    let rsdp = unsafe { ptr::read_unaligned(rsdp_ptr) };
    if &rsdp.signature != b"RSD PTR " || !checksum_ok(rsdp_ptr as *const u8, 20) {
        warn!("ACPI RSDP geçersiz");
        INFO.call_once(AcpiInfo::default);
        return;
    }

    let mut info = AcpiInfo {
        revision: rsdp.revision,
        oem: rsdp.oem_id,
        ..Default::default()
    };

    // Kök tablo: ACPI 2.0+ ise XSDT (64-bit işaretçiler), değilse RSDT (32-bit).
    let (root, entry_size) = if rsdp.revision >= 2 && rsdp.xsdt_address != 0 {
        (rsdp.xsdt_address, 8)
    } else {
        (rsdp.rsdt_address as u64, 4)
    };
    let Some(root) = map_table(root) else {
        warn!("ACPI kök tablosu okunamadı");
        INFO.call_once(|| info);
        return;
    };
    let root_data = table_data(root);
    let hdr = core::mem::size_of::<SdtHeader>();
    let count = (root_data.len() - hdr) / entry_size;

    let mut sigs = alloc::string::String::new();
    for i in 0..count {
        let off = hdr + i * entry_size;
        let phys = if entry_size == 8 {
            rd64(root_data, off)
        } else {
            rd32(root_data, off) as u64
        };
        let Some(t) = map_table(phys) else { continue };
        let data = table_data(t);
        let sig = &data[0..4];
        info.tables.push(([sig[0], sig[1], sig[2], sig[3]], phys, data));
        sigs.push_str(core::str::from_utf8(sig).unwrap_or("????"));
        sigs.push(' ');
        match sig {
            b"APIC" => parse_madt(data, &mut info),
            b"HPET" => {
                let gas_addr = rd64(data, hdr + 4 + 4);
                info.hpet_address = Some(gas_addr);
            }
            b"MCFG" => {
                let mut o = hdr + 8;
                while o + 16 <= data.len() {
                    info.ecam.push(EcamRegion {
                        base: rd64(data, o),
                        segment: rd16(data, o + 8),
                        bus_start: data[o + 10],
                        bus_end: data[o + 11],
                    });
                    o += 16;
                }
            }
            b"FACP" => {
                let f = parse_fadt(data);
                if let Some(t) = map_table(f.dsdt) {
                    info.tables.push((*b"DSDT", f.dsdt, table_data(t)));
                }
                info.fadt = Some(f);
            }
            _ => {}
        }
    }

    let oem = core::str::from_utf8(&info.oem).unwrap_or("?").trim();
    info!(
        "ACPI {}.0 ({oem}): {} işlemci, {} I/O APIC, HPET {}",
        if info.revision >= 2 { 2 } else { 1 },
        info.cpu_apic_ids.len(),
        info.io_apics.len(),
        if info.hpet_address.is_some() {
            "var"
        } else {
            "yok"
        }
    );
    debug!("ACPI tabloları: {sigs}");
    INFO.call_once(|| info);
}

fn parse_madt(d: &[u8], info: &mut AcpiInfo) {
    let hdr = core::mem::size_of::<SdtHeader>();
    info.local_apic_address = rd32(d, hdr) as u64;
    info.has_legacy_pic = rd32(d, hdr + 4) & 1 != 0;
    let mut o = hdr + 8;
    while o + 2 <= d.len() {
        let kind = d[o];
        let len = d[o + 1] as usize;
        if len < 2 || o + len > d.len() {
            break;
        }
        match kind {
            0 => {
                // İşlemci yerel APIC: bayrak bit0 = etkin, bit1 = etkinleştirilebilir
                let flags = rd32(d, o + 4);
                if flags & 3 != 0 {
                    info.cpu_apic_ids.push(d[o + 3] as u32);
                }
            }
            1 => info.io_apics.push(IoApicInfo {
                id: d[o + 2],
                address: rd32(d, o + 4),
                gsi_base: rd32(d, o + 8),
            }),
            2 => info.overrides.push(InterruptOverride {
                source: d[o + 3],
                gsi: rd32(d, o + 4),
                flags: rd16(d, o + 8),
            }),
            5 => info.local_apic_address = rd64(d, o + 4),
            9 => {
                // x2APIC işlemci
                let flags = rd32(d, o + 8);
                if flags & 3 != 0 {
                    info.cpu_apic_ids.push(rd32(d, o + 4));
                }
            }
            _ => {}
        }
        o += len;
    }
}

fn parse_fadt(d: &[u8]) -> FadtInfo {
    let get32 = |o: usize| if o + 4 <= d.len() { rd32(d, o) } else { 0 };
    let get8 = |o: usize| if o < d.len() { d[o] } else { 0 };
    let mut f = FadtInfo {
        sci_interrupt: if d.len() >= 48 { rd16(d, 46) } else { 0 },
        smi_command: get32(48),
        acpi_enable: get8(52),
        pm1a_event: get32(56),
        pm1b_event: get32(60),
        pm1_event_len: get8(88),
        gpe0_block: get32(80),
        gpe0_len: get8(92),
        gpe1_block: get32(84),
        gpe1_len: get8(93),
        gpe1_base: get8(94),
        pm1a_control: get32(64),
        pm1b_control: get32(68),
        pm_timer: get32(76),
        century_register: get8(108),
        boot_arch_flags: if d.len() >= 111 { rd16(d, 109) } else { 0 },
        flags: get32(112),
        ..Default::default()
    };
    if d.len() >= 129 {
        f.reset_register =
            unsafe { ptr::read_unaligned(d.as_ptr().add(116) as *const GenericAddress) };
        f.reset_value = d[128];
    }
    // Yalnızca 64-bit (X_) alanlarda verilen G/Ç blokları (GAS, alan 1 = G/Ç)
    let x_io = |o: usize| -> u32 {
        if d.len() >= o + 12 && d[o] == 1 { rd64(d, o + 4) as u32 } else { 0 }
    };
    if f.pm1a_event == 0 {
        f.pm1a_event = x_io(148);
    }
    if f.pm1a_control == 0 {
        f.pm1a_control = x_io(172);
    }
    if f.gpe0_block == 0 {
        f.gpe0_block = x_io(220);
    }
    // DSDT: 64-bit X_DSDT (ofset 140) varsa onu, yoksa 32-bit DSDT (ofset 40) kullan.
    let dsdt = if d.len() >= 148 && rd64(d, 140) != 0 {
        rd64(d, 140)
    } else {
        get32(40) as u64
    };
    f.dsdt = dsdt;
    if let Some(t) = map_table(dsdt) {
        f.s5 = find_s5(table_data(t));
    }
    f
}

/// DSDT'de `\_S5` paketini bulup SLP_TYPa/b değerlerini çıkarır.
fn find_s5(dsdt: &[u8]) -> Option<(u16, u16)> {
    let pos = dsdt.windows(4).position(|w| w == b"_S5_")?;
    // Beklenen: [08 (NameOp)] _S5_ 12 (PackageOp) PkgLength NumElements öğeler...
    if pos < 1
        || (dsdt[pos - 1] != 0x08 && !(pos >= 2 && dsdt[pos - 2] == 0x08 && dsdt[pos - 1] == b'\\'))
    {
        return None;
    }
    let mut i = pos + 4;
    if *dsdt.get(i)? != 0x12 {
        return None;
    }
    i += 1;
    let pkg_len_bytes = ((dsdt[i] >> 6) & 3) as usize + 1;
    i += pkg_len_bytes + 1; // PkgLength + NumElements
    let read_int = |i: &mut usize| -> Option<u16> {
        match *dsdt.get(*i)? {
            0x0A => {
                let v = *dsdt.get(*i + 1)? as u16;
                *i += 2;
                Some(v)
            }
            0x0B => {
                let v = u16::from_le_bytes([*dsdt.get(*i + 1)?, *dsdt.get(*i + 2)?]);
                *i += 3;
                Some(v)
            }
            0x00 => {
                *i += 1;
                Some(0)
            }
            0x01 => {
                *i += 1;
                Some(1)
            }
            v if v < 0x0A => {
                *i += 1;
                Some(v as u16)
            }
            _ => None,
        }
    };
    let a = read_int(&mut i)?;
    let b = read_int(&mut i).unwrap_or(0);
    Some((a, b))
}

/// ACPI GSI'sine karşılık gelen ISA IRQ eşlemesi (yoksa birebir).
/// /proc/acpi: tablo listesi.
pub fn describe() -> String {
    let mut s = String::new();
    let Some(info) = try_info() else { return s };
    let oem = core::str::from_utf8(&info.oem).unwrap_or("?").trim();
    let _ = writeln!(s, "ACPI {} ({oem})", if info.revision >= 2 { "2.0+" } else { "1.0" });
    for (sig, phys, data) in &info.tables {
        let h = unsafe { ptr::read_unaligned(data.as_ptr() as *const SdtHeader) };
        let oem_id = h.oem_id;
        let oem_table = h.oem_table_id;
        let oem_rev = h.oem_revision;
        let _ = writeln!(
            s,
            "{} {:#010x} {:6} bayt  sürüm {}  {} {} {:#x}",
            core::str::from_utf8(sig).unwrap_or("????"),
            phys,
            data.len(),
            h.revision,
            core::str::from_utf8(&oem_id).unwrap_or("?").trim(),
            core::str::from_utf8(&oem_table).unwrap_or("?").trim(),
            oem_rev
        );
    }
    if let Some(f) = &info.fadt {
        let _ = writeln!(s, "SCI kesmesi: {}  _S5: {:?}  bayraklar: {:#x}", f.sci_interrupt, f.s5, f.flags);
    }
    s
}

/// /proc/acpi.bin: tabloların ham içeriği art arda (her biri kendi
/// başlığındaki uzunlukla ayrılır; `acpidump -b` çıktısına dönüştürülebilir).
pub fn raw_tables() -> Vec<u8> {
    let mut v = Vec::new();
    if let Some(info) = try_info() {
        for (_, _, data) in &info.tables {
            v.extend_from_slice(data);
        }
    }
    v
}

pub fn isa_irq_to_gsi(irq: u8) -> (u32, u16) {
    match INFO
        .get()
        .and_then(|i| i.overrides.iter().find(|o| o.source == irq))
    {
        Some(o) => (o.gsi, o.flags),
        None => (irq as u32, 0),
    }
}
