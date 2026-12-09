//! ELF64 çalıştırılabilir dosya yükleyici (statik, ET_EXEC).

use alloc::vec::Vec;

use larp_abi::errno::*;

use crate::fs::KResult;

pub const PT_LOAD: u32 = 1;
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
    if data[4] != 2 || data[5] != 1 || rd16(data, 18) != 0x3E || rd16(data, 16) != 2 {
        return Err(ENOEXEC);
    }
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
    for i in 0..phnum {
        let o = phoff + i * phentsize;
        if rd32(data, o) != PT_LOAD {
            continue;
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
            || seg.vaddr < 0x1000
        {
            return Err(ENOEXEC);
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        return Err(ENOEXEC);
    }
    Ok(ElfInfo { entry, segments })
}
