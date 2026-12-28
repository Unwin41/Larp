//! Disk biçimleri: GPT bölüm tablosu, FAT32 ve ext2 biçimlendirme.
//!
//! `bolum`, `mkfs` ve `kur` bu modülü kullanır. Bütün işlemler bir blok
//! aygıt dosyası (`/dev/vda`, `/dev/vda1`...) üzerinden yapılır; sektör
//! boyutu 512 bayt kabul edilir.

use crate::dil;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::fs::File;
use crate::{Error, Result};

pub const SECTOR: u64 = 512;
const MIB: u64 = 1024 * 1024;

fn r16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn r32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn r64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn w16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn w32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn w64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

/// Belirli bir konuma yazar.
pub fn pwrite(f: &File, off: u64, buf: &[u8]) -> Result<()> {
    f.seek(off as i64, larp_abi::seek::SET)?;
    f.write_all(buf)
}

/// Belirli bir konumdan tam okur.
pub fn pread(f: &File, off: u64, buf: &mut [u8]) -> Result<()> {
    f.seek(off as i64, larp_abi::seek::SET)?;
    let mut done = 0;
    while done < buf.len() {
        let n = f.read(&mut buf[done..])?;
        if n == 0 {
            return Err(Error(larp_abi::errno::EIO));
        }
        done += n;
    }
    Ok(())
}

/// Bir aralığı sıfırlar (büyük parçalarla).
pub fn zero_range(f: &File, off: u64, len: u64) -> Result<()> {
    let chunk = vec![0u8; 256 * 1024];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(chunk.len() as u64) as usize;
        pwrite(f, off + done, &chunk[..n])?;
        done += n as u64;
    }
    Ok(())
}

/// Aygıtın bayt cinsinden boyutu.
pub fn device_size(f: &File) -> Result<u64> {
    Ok(f.stat()?.size)
}

// ───────────────────────────── CRC32 ve GUID ─────────────────────────────

/// IEEE 802.3 CRC32 (GPT, gzip).
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0, data)
}

pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// Disk üzerindeki (karışık-endian) biçimde GUID.
pub type Guid = [u8; 16];

pub fn random_guid() -> Guid {
    let mut g = [0u8; 16];
    crate::crypto::random_bytes(&mut g);
    // RFC 4122 sürüm 4. Alan 3 küçük-endian saklanır: sürüm baytı 7.
    g[7] = (g[7] & 0x0F) | 0x40;
    g[8] = (g[8] & 0x3F) | 0x80;
    g
}

pub fn guid_to_string(g: &Guid) -> String {
    alloc::format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        u32::from_le_bytes([g[0], g[1], g[2], g[3]]),
        u16::from_le_bytes([g[4], g[5]]),
        u16::from_le_bytes([g[6], g[7]]),
        g[8],
        g[9],
        g[10],
        g[11],
        g[12],
        g[13],
        g[14],
        g[15]
    )
}

pub fn guid_from_str(s: &str) -> Option<Guid> {
    let hex: Vec<u8> = s.bytes().filter(|&c| c != b'-').collect();
    if hex.len() != 32 || s.len() != 36 {
        return None;
    }
    let mut raw = [0u8; 16];
    for i in 0..16 {
        let h = core::str::from_utf8(&hex[i * 2..i * 2 + 2]).ok()?;
        raw[i] = u8::from_str_radix(h, 16).ok()?;
    }
    // İlk üç alan küçük-endian
    raw[0..4].reverse();
    raw[4..6].reverse();
    raw[6..8].reverse();
    Some(raw)
}

const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> Guid {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}

pub const TYPE_EFI: Guid = guid(0xC12A7328, 0xF81F, 0x11D2, [0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B]);
pub const TYPE_LINUX: Guid = guid(0x0FC63DAF, 0x8483, 0x4772, [0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47, 0x7D, 0xE4]);
pub const TYPE_BASIC_DATA: Guid = guid(0xEBD0A0A2, 0xB9E5, 0x4433, [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7]);
pub const TYPE_SWAP: Guid = guid(0x0657FD6D, 0xA4AB, 0x43C4, [0x84, 0xE5, 0x09, 0x33, 0xC8, 0x4B, 0x4F, 0x4F]);
pub const TYPE_BIOS_BOOT: Guid = guid(0x21686148, 0x6449, 0x6E6F, [0x74, 0x4E, 0x65, 0x65, 0x64, 0x45, 0x46, 0x49]);

/// Bölüm türü adları (`bolum ekle ... <tür>`).
pub fn part_types() -> [(&'static str, Guid, &'static str); 5] {
    [
    ("efi", TYPE_EFI, dil!("EFI sistem bölümü", "EFI system partition")),
    ("linux", TYPE_LINUX, dil!("Linux / Larp kökü", "Linux / Larp root")),
    ("veri", TYPE_BASIC_DATA, dil!("temel veri (FAT, NTFS)", "basic data (FAT, NTFS)")),
    ("takas", TYPE_SWAP, dil!("takas alanı", "swap")),
    ("bios", TYPE_BIOS_BOOT, dil!("BIOS önyükleme", "BIOS boot")),
]
}

pub fn type_name(g: &Guid) -> &'static str {
    part_types().iter().find(|t| t.1 == *g).map(|t| t.2).unwrap_or(dil!("bilinmeyen", "unknown"))
}

// ───────────────────────────── GPT ─────────────────────────────

const GPT_ENTRIES: usize = 128;
const GPT_ENTRY_SIZE: usize = 128;
/// Girdi tablosunun kapladığı sektör sayısı (128 × 128 / 512)
const GPT_TABLE_SECTORS: u64 = (GPT_ENTRIES * GPT_ENTRY_SIZE) as u64 / SECTOR;

#[derive(Clone, Debug)]
pub struct GptPart {
    /// 1'den başlayan girdi numarası (aygıt adı: vda<n>)
    pub index: usize,
    pub type_guid: Guid,
    pub uuid: Guid,
    pub first: u64,
    pub last: u64,
    pub attrs: u64,
    pub name: String,
}

impl GptPart {
    pub fn size(&self) -> u64 {
        (self.last - self.first + 1) * SECTOR
    }
}

#[derive(Clone, Debug)]
pub struct Gpt {
    pub disk_guid: Guid,
    /// Diskin toplam sektör sayısı
    pub sectors: u64,
    pub first_usable: u64,
    pub last_usable: u64,
    pub parts: Vec<GptPart>,
}

impl Gpt {
    /// Boş bir tablo (bölümsüz).
    pub fn new(sectors: u64) -> Gpt {
        Gpt {
            disk_guid: random_guid(),
            sectors,
            first_usable: 2 + GPT_TABLE_SECTORS,
            last_usable: sectors - 2 - GPT_TABLE_SECTORS,
            parts: Vec::new(),
        }
    }

    /// Boş alanlar: (ilk, son) sektör, 1 MiB hizalı.
    pub fn free_ranges(&self) -> Vec<(u64, u64)> {
        let align = MIB / SECTOR;
        let mut used: Vec<(u64, u64)> = self.parts.iter().map(|p| (p.first, p.last)).collect();
        used.sort();
        let mut out = Vec::new();
        let mut cur = self.first_usable.div_ceil(align) * align;
        for (f, l) in used {
            if f > cur && f - cur >= align {
                out.push((cur, f - 1));
            }
            cur = cur.max((l + 1).div_ceil(align) * align);
        }
        if self.last_usable > cur && self.last_usable - cur + 1 >= align {
            out.push((cur, self.last_usable));
        }
        out
    }

    /// İlk uygun boş alana bölüm ekler. `size` bayt (`None` = kalan alanın tamamı).
    pub fn add(&mut self, size: Option<u64>, type_guid: Guid, name: &str) -> Result<usize> {
        let index = (1..=GPT_ENTRIES)
            .find(|i| !self.parts.iter().any(|p| p.index == *i))
            .ok_or(Error(larp_abi::errno::ENOSPC))?;
        let want = size.map(|s| s.div_ceil(SECTOR));
        let (first, last) = self
            .free_ranges()
            .into_iter()
            .find_map(|(f, l)| match want {
                Some(n) if l - f + 1 >= n => Some((f, f + n - 1)),
                Some(_) => None,
                None => Some((f, l)),
            })
            .ok_or(Error(larp_abi::errno::ENOSPC))?;
        self.parts.push(GptPart {
            index,
            type_guid,
            uuid: random_guid(),
            first,
            last,
            attrs: 0,
            name: String::from(name),
        });
        self.parts.sort_by_key(|p| p.index);
        Ok(index)
    }

    pub fn remove(&mut self, index: usize) -> bool {
        let before = self.parts.len();
        self.parts.retain(|p| p.index != index);
        self.parts.len() != before
    }

    fn table_bytes(&self) -> Vec<u8> {
        let mut t = vec![0u8; GPT_ENTRIES * GPT_ENTRY_SIZE];
        for p in &self.parts {
            let e = &mut t[(p.index - 1) * GPT_ENTRY_SIZE..p.index * GPT_ENTRY_SIZE];
            e[0..16].copy_from_slice(&p.type_guid);
            e[16..32].copy_from_slice(&p.uuid);
            w64(e, 32, p.first);
            w64(e, 40, p.last);
            w64(e, 48, p.attrs);
            for (i, c) in p.name.encode_utf16().take(36).enumerate() {
                w16(e, 56 + i * 2, c);
            }
        }
        t
    }

    fn header(&self, my_lba: u64, alt_lba: u64, entries_lba: u64, table_crc: u32) -> Vec<u8> {
        let mut h = vec![0u8; SECTOR as usize];
        h[0..8].copy_from_slice(b"EFI PART");
        w32(&mut h, 8, 0x0001_0000);
        w32(&mut h, 12, 92);
        w64(&mut h, 24, my_lba);
        w64(&mut h, 32, alt_lba);
        w64(&mut h, 40, self.first_usable);
        w64(&mut h, 48, self.last_usable);
        h[56..72].copy_from_slice(&self.disk_guid);
        w64(&mut h, 72, entries_lba);
        w32(&mut h, 80, GPT_ENTRIES as u32);
        w32(&mut h, 84, GPT_ENTRY_SIZE as u32);
        w32(&mut h, 88, table_crc);
        let crc = crc32(&h[..92]);
        w32(&mut h, 16, crc);
        h
    }

    /// Koruyucu MBR, birincil ve yedek tabloyu yazar. MBR'nin önyükleme
    /// kodu alanı (ilk 440 bayt) korunur.
    pub fn write(&self, dev: &File) -> Result<()> {
        let table = self.table_bytes();
        let tcrc = crc32(&table);
        let last = self.sectors - 1;
        let mut mbr = vec![0u8; SECTOR as usize];
        pread(dev, 0, &mut mbr)?;
        mbr[440..510].fill(0);
        let e = &mut mbr[446..462];
        e[1..4].copy_from_slice(&[0x00, 0x02, 0x00]);
        e[4] = 0xEE;
        e[5..8].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
        w32(e, 8, 1);
        w32(e, 12, (self.sectors - 1).min(0xFFFF_FFFF) as u32);
        mbr[510] = 0x55;
        mbr[511] = 0xAA;
        pwrite(dev, 0, &mbr)?;
        pwrite(dev, 2 * SECTOR, &table)?;
        pwrite(dev, SECTOR, &self.header(1, last, 2, tcrc))?;
        let backup_entries = last - GPT_TABLE_SECTORS;
        pwrite(dev, backup_entries * SECTOR, &table)?;
        pwrite(dev, last * SECTOR, &self.header(last, 1, backup_entries, tcrc))?;
        Ok(())
    }

    /// Birincil (bozuksa yedek) GPT'yi okur. GPT yoksa `None`.
    pub fn read(dev: &File) -> Result<Option<Gpt>> {
        let sectors = device_size(dev)? / SECTOR;
        if sectors < 64 {
            return Ok(None);
        }
        for lba in [1, sectors - 1] {
            let mut h = vec![0u8; SECTOR as usize];
            pread(dev, lba * SECTOR, &mut h)?;
            if &h[0..8] != b"EFI PART" {
                continue;
            }
            let hsize = r32(&h, 12) as usize;
            if !(92..=512).contains(&hsize) {
                continue;
            }
            let stored = r32(&h, 16);
            let mut tmp = h[..hsize].to_vec();
            w32(&mut tmp, 16, 0);
            if crc32(&tmp) != stored {
                continue;
            }
            let entries_lba = r64(&h, 72);
            let count = r32(&h, 80) as usize;
            let esize = r32(&h, 84) as usize;
            if esize < 128 || count == 0 || count * esize > 1024 * 1024 {
                continue;
            }
            let mut table = vec![0u8; count * esize];
            pread(dev, entries_lba * SECTOR, &mut table)?;
            if crc32(&table) != r32(&h, 88) {
                continue;
            }
            let mut disk_guid = [0u8; 16];
            disk_guid.copy_from_slice(&h[56..72]);
            let mut parts = Vec::new();
            for i in 0..count {
                let e = &table[i * esize..(i + 1) * esize];
                if e[0..16].iter().all(|&b| b == 0) {
                    continue;
                }
                let mut type_guid = [0u8; 16];
                type_guid.copy_from_slice(&e[0..16]);
                let mut uuid = [0u8; 16];
                uuid.copy_from_slice(&e[16..32]);
                let name: Vec<u16> =
                    e[56..128].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
                parts.push(GptPart {
                    index: i + 1,
                    type_guid,
                    uuid,
                    first: r64(e, 32),
                    last: r64(e, 40),
                    attrs: r64(e, 48),
                    name: String::from_utf16_lossy(&name),
                });
            }
            return Ok(Some(Gpt {
                disk_guid,
                sectors,
                first_usable: r64(&h, 40),
                last_usable: r64(&h, 48),
                parts,
            }));
        }
        Ok(None)
    }
}

/// Bölüm aygıtının adı: vda + 2 → vda2, nvme0n1 + 2 → nvme0n1p2.
pub fn part_name(disk: &str, index: usize) -> String {
    if disk.ends_with(|c: char| c.is_ascii_digit()) {
        alloc::format!("{disk}p{index}")
    } else {
        alloc::format!("{disk}{index}")
    }
}

// ───────────────────────────── FAT32 ─────────────────────────────

/// FAT32 biçimlendirmesinin özeti
pub struct FatInfo {
    pub clusters: u32,
    pub cluster_size: u32,
}

/// Aygıtı (bölümü) FAT32 olarak biçimlendirir. `hidden`: bölümün disk
/// üzerindeki başlangıç sektörü (yalnızca bilgi; 0 olabilir).
pub fn mkfs_fat32(dev: &File, label: &str, hidden: u32) -> Result<FatInfo> {
    let size = device_size(dev)?;
    let total = size / SECTOR;
    let spc: u32 = match size {
        s if s <= 260 * MIB => 1,
        s if s <= 8 * 1024 * MIB => 8,
        s if s <= 16 * 1024 * MIB => 16,
        s if s <= 32 * 1024 * MIB => 32,
        _ => 64,
    };
    let reserved: u64 = 32;
    let nfats: u64 = 2;
    if total > u32::MAX as u64 {
        return Err(Error(larp_abi::errno::EFBIG));
    }
    let mut fat_sectors: u64 = 1;
    let clusters = loop {
        let data = total.saturating_sub(reserved + nfats * fat_sectors);
        let clusters = data / spc as u64;
        let need = ((clusters + 2) * 4).div_ceil(SECTOR);
        if need <= fat_sectors {
            break clusters;
        }
        fat_sectors = need;
    };
    if clusters < 65525 {
        // FAT32 en az 65525 küme ister (~33 MiB).
        return Err(Error(larp_abi::errno::ENOSPC));
    }
    let mut lbl = [b' '; 11];
    for (i, c) in label.bytes().filter(|c| c.is_ascii_graphic() || *c == b' ').take(11).enumerate() {
        lbl[i] = c.to_ascii_uppercase();
    }
    let mut volid = [0u8; 4];
    crate::crypto::random_bytes(&mut volid);

    let mut bs = vec![0u8; SECTOR as usize];
    bs[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    bs[3..11].copy_from_slice(b"LARP    ");
    w16(&mut bs, 11, SECTOR as u16);
    bs[13] = spc as u8;
    w16(&mut bs, 14, reserved as u16);
    bs[16] = nfats as u8;
    bs[21] = 0xF8;
    w16(&mut bs, 24, 32); // sektör/iz
    w16(&mut bs, 26, 64); // kafa
    w32(&mut bs, 28, hidden);
    w32(&mut bs, 32, total as u32);
    w32(&mut bs, 36, fat_sectors as u32);
    w32(&mut bs, 44, 2); // kök kümesi
    w16(&mut bs, 48, 1); // FSInfo
    w16(&mut bs, 50, 6); // yedek önyükleme sektörü
    bs[64] = 0x80;
    bs[66] = 0x29;
    bs[67..71].copy_from_slice(&volid);
    bs[71..82].copy_from_slice(&lbl);
    bs[82..90].copy_from_slice(b"FAT32   ");
    // Önyüklenemez: "int 18h" (sonraki aygıtı dene)
    bs[90..95].copy_from_slice(&[0xCD, 0x18, 0xF4, 0xEB, 0xFD]);
    bs[510] = 0x55;
    bs[511] = 0xAA;

    let mut fsinfo = vec![0u8; SECTOR as usize];
    w32(&mut fsinfo, 0, 0x4161_5252);
    w32(&mut fsinfo, 484, 0x6141_7272);
    w32(&mut fsinfo, 488, (clusters - 1) as u32); // kök kümesi kullanımda
    w32(&mut fsinfo, 492, 3);
    w32(&mut fsinfo, 508, 0xAA55_0000);

    // Ayrılmış alan + FAT'lar + kök kümesi sıfırlanır.
    let data_start = reserved + nfats * fat_sectors;
    zero_range(dev, 0, (data_start + spc as u64) * SECTOR)?;
    for base in [0u64, 6] {
        pwrite(dev, base * SECTOR, &bs)?;
        pwrite(dev, (base + 1) * SECTOR, &fsinfo)?;
    }
    let mut fat = vec![0u8; SECTOR as usize];
    w32(&mut fat, 0, 0x0FFF_FFF8);
    w32(&mut fat, 4, 0x0FFF_FFFF);
    w32(&mut fat, 8, 0x0FFF_FFFF); // kök dizin: tek küme
    for i in 0..nfats {
        pwrite(dev, (reserved + i * fat_sectors) * SECTOR, &fat)?;
    }
    if lbl != [b' '; 11] {
        let mut ent = [0u8; 32];
        ent[0..11].copy_from_slice(&lbl);
        ent[11] = 0x08;
        pwrite(dev, data_start * SECTOR, &ent)?;
    }
    Ok(FatInfo {
        clusters: clusters as u32,
        cluster_size: spc * SECTOR as u32,
    })
}

// ───────────────────────────── ext2 ─────────────────────────────

/// ext2 biçimlendirmesinin özeti
pub struct Ext2Info {
    pub block_size: u32,
    pub blocks: u32,
    pub groups: u32,
    pub inodes: u32,
    pub uuid: Guid,
}

fn has_super(g: u32) -> bool {
    if g <= 1 {
        return true;
    }
    for p in [3u32, 5, 7] {
        let mut x = p;
        while x < g {
            x *= p;
        }
        if x == g {
            return true;
        }
    }
    false
}

/// Aygıtı ext2 (rev 1: filetype, sparse_super, large_file) olarak biçimlendirir.
/// Kök dizinin sahibi `owner` (uid, gid).
pub fn mkfs_ext2(dev: &File, label: &str, owner: (u32, u32)) -> Result<Ext2Info> {
    let size = device_size(dev)?;
    if size < 2 * MIB {
        return Err(Error(larp_abi::errno::ENOSPC));
    }
    let bs: u32 = if size >= 512 * MIB { 4096 } else { 1024 };
    let inode_ratio: u64 = if size >= 512 * MIB { 16384 } else { 4096 };
    let isz: u32 = 128;
    let mut blocks = (size / bs as u64).min(u32::MAX as u64) as u32;
    let fdb: u32 = if bs == 1024 { 1 } else { 0 };
    let bpg = 8 * bs;
    let per_block = bs / isz;
    let (ngroups, gdt_blocks, ipg, itb) = loop {
        let ngroups = (blocks - fdb).div_ceil(bpg);
        let gdt_blocks = (ngroups * 32).div_ceil(bs);
        let want = (size / inode_ratio).max(64) as u32;
        let mut ipg = want.div_ceil(ngroups);
        ipg = ipg.div_ceil(per_block) * per_block;
        ipg = ipg.div_ceil(8) * 8;
        ipg = ipg.clamp(16, bs * 8);
        let itb = ipg * isz / bs;
        let last = blocks - fdb - (ngroups - 1) * bpg;
        let overhead = if has_super(ngroups - 1) { 1 + gdt_blocks } else { 0 } + 2 + itb;
        if ngroups > 1 && last < overhead + 50 {
            // Son grup çok küçük: diski kısalt.
            blocks -= last;
            continue;
        }
        break (ngroups, gdt_blocks, ipg, itb);
    };
    let now = crate::time::unix_time() as u32;
    let mut uuid = random_guid();
    uuid[6] = (uuid[6] & 0x0F) | 0x40;
    let first_ino = 11u32;
    let group_start = |g: u32| fdb + g * bpg;
    let group_blocks = |g: u32| (blocks - group_start(g)).min(bpg);

    // Grup yerleşimi ve sayaçlar
    struct G {
        block_bitmap: u32,
        inode_bitmap: u32,
        inode_table: u32,
        data: u32,
        free_blocks: u32,
        free_inodes: u32,
        used_dirs: u32,
    }
    let mut groups: Vec<G> = Vec::new();
    for g in 0..ngroups {
        let mut cur = group_start(g);
        if has_super(g) {
            cur += 1 + gdt_blocks;
        }
        let used = cur - group_start(g) + 2 + itb;
        groups.push(G {
            block_bitmap: cur,
            inode_bitmap: cur + 1,
            inode_table: cur + 2,
            data: cur + 2 + itb,
            free_blocks: group_blocks(g) - used,
            free_inodes: ipg,
            used_dirs: 0,
        });
    }
    // Kök (2) ve lost+found (11): ilk grubun ilk iki veri bloğu
    let root_blk = groups[0].data;
    let lf_blk = groups[0].data + 1;
    groups[0].free_blocks -= 2;
    groups[0].free_inodes -= first_ino; // 1..11 kullanımda
    groups[0].used_dirs = 2;

    let free_blocks: u32 = groups.iter().map(|g| g.free_blocks).sum();
    let free_inodes: u32 = groups.iter().map(|g| g.free_inodes).sum();

    // Süperblok
    let mut sb = vec![0u8; 1024];
    w32(&mut sb, 0, ipg * ngroups);
    w32(&mut sb, 4, blocks);
    w32(&mut sb, 8, blocks / 20);
    w32(&mut sb, 12, free_blocks);
    w32(&mut sb, 16, free_inodes);
    w32(&mut sb, 20, fdb);
    let log = bs.trailing_zeros() - 10;
    w32(&mut sb, 24, log);
    w32(&mut sb, 28, log);
    w32(&mut sb, 32, bpg);
    w32(&mut sb, 36, bpg);
    w32(&mut sb, 40, ipg);
    w32(&mut sb, 48, now);
    w16(&mut sb, 54, 0xFFFF);
    w16(&mut sb, 56, 0xEF53);
    w16(&mut sb, 58, 1);
    w16(&mut sb, 60, 1);
    w32(&mut sb, 64, now);
    w32(&mut sb, 76, 1);
    w32(&mut sb, 84, first_ino);
    w16(&mut sb, 88, isz as u16);
    w32(&mut sb, 96, 0x2); // filetype
    w32(&mut sb, 100, 0x1 | 0x2); // sparse_super, large_file
    sb[104..120].copy_from_slice(&uuid);
    for (i, b) in label.bytes().take(16).enumerate() {
        sb[120 + i] = b;
    }
    w32(&mut sb, 264, now); // s_mkfs_time

    // Grup tanımlayıcı tablosu
    let mut gdt = vec![0u8; (gdt_blocks * bs) as usize];
    for (g, gr) in groups.iter().enumerate() {
        let o = g * 32;
        w32(&mut gdt, o, gr.block_bitmap);
        w32(&mut gdt, o + 4, gr.inode_bitmap);
        w32(&mut gdt, o + 8, gr.inode_table);
        w16(&mut gdt, o + 12, gr.free_blocks as u16);
        w16(&mut gdt, o + 14, gr.free_inodes as u16);
        w16(&mut gdt, o + 16, gr.used_dirs as u16);
    }

    let bsz = bs as u64;
    // Eski imzaları sil (ilk 64 KiB) ve inode tablolarını sıfırla.
    zero_range(dev, 0, (64 * 1024).min(size))?;
    for gr in &groups {
        zero_range(dev, gr.inode_table as u64 * bsz, itb as u64 * bsz)?;
    }
    for g in 0..ngroups {
        let gr = &groups[g as usize];
        if has_super(g) {
            let mut copy = sb.clone();
            w16(&mut copy, 90, g as u16);
            let at = if g == 0 { 1024 } else { group_start(g) as u64 * bsz };
            pwrite(dev, at, &copy)?;
            let gdt_at = if g == 0 { (fdb as u64 + 1) * bsz } else { (group_start(g) as u64 + 1) * bsz };
            pwrite(dev, gdt_at, &gdt)?;
        }
        // Blok bit eşlemi: yönetim blokları + (grup 0'da) iki dizin bloğu + dolgu
        let mut bm = vec![0u8; bs as usize];
        let used = gr.data - group_start(g) + if g == 0 { 2 } else { 0 };
        for i in 0..used {
            bm[(i / 8) as usize] |= 1 << (i % 8);
        }
        for i in group_blocks(g)..bs * 8 {
            bm[(i / 8) as usize] |= 1 << (i % 8);
        }
        pwrite(dev, gr.block_bitmap as u64 * bsz, &bm)?;
        // Inode bit eşlemi: 1..11 (grup 0) + dolgu
        let mut im = vec![0u8; bs as usize];
        if g == 0 {
            for i in 0..first_ino {
                im[(i / 8) as usize] |= 1 << (i % 8);
            }
        }
        for i in ipg..bs * 8 {
            im[(i / 8) as usize] |= 1 << (i % 8);
        }
        pwrite(dev, gr.inode_bitmap as u64 * bsz, &im)?;
    }

    // Kök ve lost+found inode'ları
    let inode = |mode: u16, links: u16, blk: u32, uid: u32, gid: u32| {
        let mut r = vec![0u8; isz as usize];
        w16(&mut r, 0, mode);
        w16(&mut r, 2, uid as u16);
        w32(&mut r, 4, bs);
        w32(&mut r, 8, now);
        w32(&mut r, 12, now);
        w32(&mut r, 16, now);
        w16(&mut r, 24, gid as u16);
        w16(&mut r, 26, links);
        w32(&mut r, 28, bs / 512);
        w32(&mut r, 40, blk);
        w16(&mut r, 120, (uid >> 16) as u16);
        w16(&mut r, 122, (gid >> 16) as u16);
        r
    };
    let itab = groups[0].inode_table as u64 * bsz;
    pwrite(dev, itab + (ROOT_INO - 1) as u64 * isz as u64, &inode(0o40755, 3, root_blk, owner.0, owner.1))?;
    pwrite(dev, itab + (first_ino - 1) as u64 * isz as u64, &inode(0o40700, 2, lf_blk, 0, 0))?;

    let dirent = |buf: &mut [u8], pos: usize, ino: u32, rec: usize, name: &str| {
        w32(buf, pos, ino);
        w16(buf, pos + 4, rec as u16);
        buf[pos + 6] = name.len() as u8;
        buf[pos + 7] = 2;
        buf[pos + 8..pos + 8 + name.len()].copy_from_slice(name.as_bytes());
    };
    let mut d = vec![0u8; bs as usize];
    dirent(&mut d, 0, ROOT_INO, 12, ".");
    dirent(&mut d, 12, ROOT_INO, 12, "..");
    dirent(&mut d, 24, first_ino, bs as usize - 24, "lost+found");
    pwrite(dev, root_blk as u64 * bsz, &d)?;
    let mut d = vec![0u8; bs as usize];
    dirent(&mut d, 0, first_ino, 12, ".");
    dirent(&mut d, 12, ROOT_INO, bs as usize - 12, "..");
    pwrite(dev, lf_blk as u64 * bsz, &d)?;

    crate::fs::sync();
    Ok(Ext2Info {
        block_size: bs,
        blocks,
        groups: ngroups,
        inodes: ipg * ngroups,
        uuid,
    })
}

const ROOT_INO: u32 = 2;

/// Takas alanı başlığı yazar (Linux "SWAPSPACE2" biçimi): aygıtın ya da
/// dosyanın ilk `size` baytı takas olur. Kullanılabilir boyutu döner.
pub fn mkswap(dev: &File, size: u64, label: &str) -> Result<u64> {
    const PAGE: u64 = 4096;
    let pages = size / PAGE;
    if pages < 10 {
        return Err(crate::Error(crate::abi::errno::EINVAL));
    }
    let mut h = vec![0u8; PAGE as usize];
    w32(&mut h, 1024, 1); // sürüm
    w32(&mut h, 1028, (pages - 1).min(u32::MAX as u64) as u32); // son sayfa
    w32(&mut h, 1032, 0); // kötü sayfa sayısı
    h[1036..1052].copy_from_slice(&random_guid());
    let l = label.as_bytes();
    let n = l.len().min(15);
    h[1052..1052 + n].copy_from_slice(&l[..n]);
    h[PAGE as usize - 10..].copy_from_slice(b"SWAPSPACE2");
    pwrite(dev, 0, &h)?;
    Ok((pages - 1) * PAGE)
}

/// Aygıttaki dosya sistemini tanır: "ext2", "fat32", "takas" ya da `None`.
pub fn detect_fs(dev: &File) -> Option<&'static str> {
    let mut b = vec![0u8; 4096];
    pread(dev, 0, &mut b).ok()?;
    if &b[4086..] == b"SWAPSPACE2" {
        return Some("takas");
    }
    if r16(&b, 1024 + 56) == 0xEF53 {
        return Some("ext2");
    }
    if b[510] == 0x55 && b[511] == 0xAA && &b[82..87] == b"FAT32" {
        return Some("fat32");
    }
    None
}

/// ext2 süperbloğundaki etiket
pub fn ext2_label(dev: &File) -> Option<String> {
    let mut b = vec![0u8; 1024];
    pread(dev, 1024, &mut b).ok()?;
    if r16(&b, 56) != 0xEF53 {
        return None;
    }
    Some(String::from_utf8_lossy(&b[120..136]).trim_end_matches('\0').into())
}
