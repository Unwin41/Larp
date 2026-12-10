//! ELF64 çalıştırılabilir dosya yükleyici.
//!
//! İki biçim desteklenir: sabit adresli ET_EXEC ve konumdan bağımsız
//! (static PIE) ET_DYN. ET_DYN programlar rastgele bir kaydırmayla yüklenir
//! (ASLR); yalnızca R_X86_64_RELATIVE yeniden konumlandırmaları uygulanır,
//! dinamik bağlayıcı yoktur.

use alloc::vec::Vec;

use larp_abi::errno::*;

use crate::fs::KResult;

pub const PT_LOAD: u32 = 1;
pub const PT_DYNAMIC: u32 = 2;
pub const PT_INTERP: u32 = 3;
const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const DT_NULL: u64 = 0;
const DT_RELA: u64 = 7;
const DT_RELASZ: u64 = 8;
const DT_RELAENT: u64 = 9;
const DT_REL: u64 = 17;
const DT_JMPREL: u64 = 23;
const R_X86_64_NONE: u32 = 0;
const R_X86_64_RELATIVE: u32 = 8;
pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;

#[derive(Clone, Copy, Debug)]
pub struct Segment {
    pub vaddr: u64,
    pub mem_size: u64,
    pub file_offset: u64,
    pub file_size: u64,
    pub flags: u32,
}

pub struct ElfInfo {
    pub entry: u64,
    pub segments: Vec<Segment>,
    /// Konumdan bağımsız (ET_DYN): rastgele kaydırılarak yüklenmeli
    pub pie: bool,
    /// Kaydırma uygulanmadan önce: (adres, uzunluk) yeniden konumlandırma listesi
    pub relocs: Vec<Reloc>,
}

/// Yüklenen görüntüye uygulanacak tek bir R_X86_64_RELATIVE kaydı:
/// `bias + offset` adresine `bias + addend` yazılır.
#[derive(Clone, Copy, Debug)]
pub struct Reloc {
    pub offset: u64,
    pub addend: u64,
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

/// ELF başlığını ve program başlıklarını doğrular.
pub fn parse(data: &[u8]) -> KResult<ElfInfo> {
    if data.len() < 64 || &data[0..4] != b"\x7fELF" {
        return Err(ENOEXEC);
    }
    // 64-bit, little-endian, x86_64, çalıştırılabilir
    let etype = rd16(data, 16);
    if data[4] != 2 || data[5] != 1 || rd16(data, 18) != 0x3E || (etype != ET_EXEC && etype != ET_DYN)
    {
        return Err(ENOEXEC);
    }
    let pie = etype == ET_DYN;
    let entry = rd64(data, 24);
    let phoff = rd64(data, 32) as usize;
    let phentsize = rd16(data, 54) as usize;
    let phnum = rd16(data, 56) as usize;
    if phentsize < 56
        || phoff
            .checked_add(phnum * phentsize)
            .is_none_or(|e| e > data.len())
    {
        return Err(ENOEXEC);
    }
    let mut segments = Vec::new();
    let mut dynamic = None;
    for i in 0..phnum {
        let o = phoff + i * phentsize;
        match rd32(data, o) {
            PT_LOAD => {}
            // Dinamik bağlayıcı isteyen programları çalıştıramayız.
            PT_INTERP => return Err(ENOEXEC),
            PT_DYNAMIC => {
                dynamic = Some((rd64(data, o + 8), rd64(data, o + 32)));
                continue;
            }
            _ => continue,
        }
        let seg = Segment {
            flags: rd32(data, o + 4),
            file_offset: rd64(data, o + 8),
            vaddr: rd64(data, o + 16),
            file_size: rd64(data, o + 32),
            mem_size: rd64(data, o + 40),
        };
        let user_end = crate::proc::USER_END;
        if seg.file_size > seg.mem_size
            || seg
                .file_offset
                .checked_add(seg.file_size)
                .is_none_or(|e| e as usize > data.len())
            || seg
                .vaddr
                .checked_add(seg.mem_size)
                .is_none_or(|e| e > user_end)
            || (!pie && seg.vaddr < 0x1000)
        {
            return Err(ENOEXEC);
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        return Err(ENOEXEC);
    }
    let relocs = match dynamic {
        Some((off, size)) if pie => parse_relocs(data, &segments, off, size)?,
        _ => Vec::new(),
    };
    Ok(ElfInfo { entry, segments, pie, relocs })
}

/// Sanal adresi dosya içi konuma çevirir (yalnızca dosyada bulunan baytlar).
fn vaddr_to_offset(segments: &[Segment], vaddr: u64, len: u64) -> KResult<usize> {
    for s in segments {
        if vaddr >= s.vaddr && vaddr.checked_add(len).is_some_and(|e| e <= s.vaddr + s.file_size) {
            return Ok((s.file_offset + (vaddr - s.vaddr)) as usize);
        }
    }
    Err(ENOEXEC)
}

/// `.dynamic` bölümünden RELA tablosunu bulur ve kayıtları doğrular.
fn parse_relocs(data: &[u8], segments: &[Segment], off: u64, size: u64) -> KResult<Vec<Reloc>> {
    let off = off as usize;
    if off.checked_add(size as usize).is_none_or(|e| e > data.len()) {
        return Err(ENOEXEC);
    }
    let (mut rela, mut relasz, mut relaent) = (None, 0u64, 24u64);
    for i in 0..(size as usize / 16) {
        let tag = rd64(data, off + i * 16);
        let val = rd64(data, off + i * 16 + 8);
        match tag {
            DT_NULL => break,
            DT_RELA => rela = Some(val),
            DT_RELASZ => relasz = val,
            DT_RELAENT => relaent = val,
            // REL ve PLT yeniden konumlandırmaları statik PIE'de olmamalı
            DT_REL | DT_JMPREL => return Err(ENOEXEC),
            _ => {}
        }
    }
    let Some(rela) = rela else { return Ok(Vec::new()) };
    if relaent != 24 || relasz % 24 != 0 {
        return Err(ENOEXEC);
    }
    let base = vaddr_to_offset(segments, rela, relasz)?;
    let mut out = Vec::with_capacity((relasz / 24) as usize);
    for i in 0..(relasz / 24) as usize {
        let o = base + i * 24;
        let offset = rd64(data, o);
        let info = rd64(data, o + 8);
        let addend = rd64(data, o + 16);
        match info as u32 {
            R_X86_64_NONE => {}
            R_X86_64_RELATIVE => {
                // Hedef yüklenen bir segmentin içinde olmalı.
                if !segments.iter().any(|s| {
                    offset >= s.vaddr && offset.checked_add(8).is_some_and(|e| e <= s.vaddr + s.mem_size)
                }) {
                    return Err(ENOEXEC);
                }
                out.push(Reloc { offset, addend });
            }
            _ => return Err(ENOEXEC),
        }
    }
    Ok(out)
}
