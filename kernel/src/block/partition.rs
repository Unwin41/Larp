//! Bölüm tabloları: MBR (DOS) ve GPT.

use alloc::string::String;
use alloc::vec::Vec;

use super::Disk;

#[derive(Clone, Debug)]
pub enum PartKind {
    /// MBR bölüm türü baytı
    Mbr(u8),
    /// GPT tür GUID'i (disk üzerindeki karışık-endian biçimde)
    Gpt([u8; 16], String),
}

#[derive(Clone, Debug)]
pub struct PartInfo {
    pub start: u64,
    pub size: u64,
    pub kind: PartKind,
    /// Bölüm numarası (GPT girdi sırası; MBR'de 1-4 birincil, 5+ mantıksal)
    pub index: usize,
    /// Linux biçiminde PARTUUID (GPT benzersiz GUID'i ya da MBR "imza-numara")
    pub partuuid: String,
}

/// GUID'i (disk üzerindeki karışık-endian biçimden) metne çevirir.
pub fn guid_string(g: &[u8]) -> String {
    alloc::format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        u32::from_le_bytes([g[0], g[1], g[2], g[3]]),
        u16::from_le_bytes([g[4], g[5]]),
        u16::from_le_bytes([g[6], g[7]]),
        g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
    )
}

const GUID_EFI_SYSTEM: [u8; 16] = guid(
    0xC12A7328,
    0xF81F,
    0x11D2,
    [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B],
);
const GUID_BASIC_DATA: [u8; 16] = guid(
    0xEBD0A0A2,
    0xB9E5,
    0x4433,
    [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7],
);
const GUID_LINUX_DATA: [u8; 16] = guid(
    0x0FC63DAF,
    0x8483,
    0x4772,
    [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4],
);
const GUID_LINUX_SWAP: [u8; 16] = guid(
    0x0657FD6D,
    0xA4AB,
    0x43C4,
    [0x84, 0xE5, 0x09, 0x33, 0xC8, 0x4B, 0x4F, 0x4F],
);
const GUID_MS_RESERVED: [u8; 16] = guid(
    0xE3C9E316,
    0x0B5C,
    0x4DB8,
    [0x81, 0x7D, 0xF9, 0x2D, 0xF0, 0x02, 0x15, 0xAE],
);

const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

impl PartInfo {
    pub fn kind_name(&self) -> &'static str {
        match &self.kind {
            PartKind::Mbr(t) => match t {
                0x01 => "FAT12",
                0x04 | 0x06 | 0x0E => "FAT16",
                0x0B | 0x0C => "FAT32",
                0x07 => "NTFS/exFAT",
                0x83 => "Linux",
                0x82 => "Linux takas",
                0xEF => "EFI sistem bölümü",
                0x05 | 0x0F => "genişletilmiş",
                _ => "bilinmeyen tür",
            },
            PartKind::Gpt(g, _) => match *g {
                GUID_EFI_SYSTEM => "EFI sistem bölümü",
                GUID_BASIC_DATA => "temel veri",
                GUID_LINUX_DATA => "Linux",
                GUID_LINUX_SWAP => "Linux takas",
                GUID_MS_RESERVED => "Microsoft ayrılmış",
                _ => "bilinmeyen tür",
            },
        }
    }

    /// FAT dosya sistemi içerebilir mi (otomatik bağlama için ipucu).
    /// Bağlanabilir bir dosya sistemi (FAT ya da ext2) içerebilir mi?
    pub fn may_have_fs(&self) -> bool {
        match &self.kind {
            PartKind::Mbr(t) => matches!(t, 0x01 | 0x04 | 0x06 | 0x0B | 0x0C | 0x0E | 0xEF | 0x07 | 0x83),
            PartKind::Gpt(g, _) => *g == GUID_EFI_SYSTEM || *g == GUID_BASIC_DATA || *g == GUID_LINUX_DATA,
        }
    }
}

fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn le64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// Aygıttaki bölümleri döndürür (tablo yoksa boş).
pub fn scan(disk: &Disk) -> Vec<PartInfo> {
    let ss = disk.dev.sector_size() as u64;
    let mut mbr = [0u8; 512];
    if disk.read_exact(0, &mut mbr).is_err() || mbr[510] != 0x55 || mbr[511] != 0xAA {
        return Vec::new();
    }
    // Koruyucu MBR → GPT
    if (0..4).any(|i| mbr[446 + i * 16 + 4] == 0xEE) {
        if let Some(v) = scan_gpt(disk, ss) {
            return v;
        }
    }
    // FAT önyükleme sektörü bölüm tablosu gibi görünebilir: "FAT" imzası varsa tablo yok say.
    if &mbr[54..57] == b"FAT" || &mbr[82..87] == b"FAT32" {
        return Vec::new();
    }
    let mut out = Vec::new();
    let sig = le32(&mbr, 440);
    for i in 0..4 {
        let e = &mbr[446 + i * 16..446 + i * 16 + 16];
        let kind = e[4];
        let lba = le32(e, 8) as u64;
        let count = le32(e, 12) as u64;
        if kind == 0 || count == 0 || e[0] & 0x7F != 0 {
            continue;
        }
        if matches!(kind, 0x05 | 0x0F | 0x85) {
            scan_extended(disk, ss, lba, sig, &mut out);
            continue;
        }
        if (lba + count) * ss <= disk.size {
            out.push(PartInfo {
                start: lba * ss,
                size: count * ss,
                kind: PartKind::Mbr(kind),
                index: i + 1,
                partuuid: alloc::format!("{sig:08x}-{:02x}", i + 1),
            });
        }
    }
    out
}

/// Genişletilmiş bölüm içindeki mantıksal bölümler (EBR zinciri).
fn scan_extended(disk: &Disk, ss: u64, ext_start: u64, sig: u32, out: &mut Vec<PartInfo>) {
    let mut ebr_lba = ext_start;
    let mut index = 5;
    for _ in 0..64 {
        let mut ebr = [0u8; 512];
        if disk.read_exact(ebr_lba * ss, &mut ebr).is_err() || ebr[510] != 0x55 || ebr[511] != 0xAA
        {
            return;
        }
        let e = &ebr[446..462];
        if e[4] != 0 && le32(e, 12) != 0 {
            let start = ebr_lba + le32(e, 8) as u64;
            out.push(PartInfo {
                start: start * ss,
                size: le32(e, 12) as u64 * ss,
                kind: PartKind::Mbr(e[4]),
                index,
                partuuid: alloc::format!("{sig:08x}-{index:02x}"),
            });
            index += 1;
        }
        let next = &ebr[462..478];
        if next[4] == 0 || le32(next, 8) == 0 {
            return;
        }
        ebr_lba = ext_start + le32(next, 8) as u64;
    }
}

fn scan_gpt(disk: &Disk, ss: u64) -> Option<Vec<PartInfo>> {
    let mut hdr = alloc::vec![0u8; ss as usize];
    disk.read_exact(ss, &mut hdr).ok()?;
    if &hdr[0..8] != b"EFI PART" {
        return None;
    }
    let entries_lba = le64(&hdr, 72);
    let count = le32(&hdr, 80).min(256) as usize;
    let esize = le32(&hdr, 84) as usize;
    if esize < 128 {
        return None;
    }
    let mut table = alloc::vec![0u8; count * esize];
    disk.read_exact(entries_lba * ss, &mut table).ok()?;
    let mut out = Vec::new();
    for i in 0..count {
        let e = &table[i * esize..(i + 1) * esize];
        let mut tguid = [0u8; 16];
        tguid.copy_from_slice(&e[0..16]);
        if tguid == [0; 16] {
            continue;
        }
        let first = le64(e, 32);
        let last = le64(e, 40);
        if last < first || (last + 1) * ss > disk.size {
            continue;
        }
        let name_utf16: Vec<u16> = e[56..128]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&c| c != 0)
            .collect();
        let name = String::from_utf16_lossy(&name_utf16);
        out.push(PartInfo {
            start: first * ss,
            size: (last - first + 1) * ss,
            kind: PartKind::Gpt(tguid, name),
            index: i + 1,
            partuuid: guid_string(&e[16..32]),
        });
    }
    Some(out)
}
