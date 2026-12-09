//! Kernel sembol tablosu.
//!
//! Limine kernel ELF dosyasının kendisini bize verir; `.symtab` ve `.strtab`
//! bölümlerinden adres → fonksiyon adı çözümlemesi yapılır.

use core::fmt;

use spin::Once;

#[repr(C)]
#[derive(Clone, Copy)]
struct Elf64Shdr {
    name: u32,
    kind: u32,
    flags: u64,
    addr: u64,
    offset: u64,
    size: u64,
    link: u32,
    info: u32,
    addralign: u64,
    entsize: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Elf64Sym {
    name: u32,
    info: u8,
    other: u8,
    shndx: u16,
    value: u64,
    size: u64,
}

const SHT_SYMTAB: u32 = 2;
const STT_FUNC: u8 = 2;

struct SymbolTable {
    symbols: &'static [Elf64Sym],
    strings: &'static [u8],
}

static TABLE: Once<SymbolTable> = Once::new();

/// Bellekteki ELF imajından sembol tablosunu yükler.
///
/// # Güvenlik
/// `image` geçerli ve kernel ömrü boyunca erişilebilir bir ELF64 dosyası olmalıdır.
pub unsafe fn init_from_elf(image: &'static [u8]) -> usize {
    let Some(table) = (unsafe { parse(image) }) else {
        return 0;
    };
    let n = table.symbols.len();
    TABLE.call_once(|| table);
    n
}

unsafe fn parse(image: &'static [u8]) -> Option<SymbolTable> {
    if image.len() < 64 || &image[0..4] != b"\x7fELF" || image[4] != 2 {
        return None;
    }
    let rd16 = |o: usize| u16::from_le_bytes([image[o], image[o + 1]]);
    let rd64 = |o: usize| u64::from_le_bytes(image[o..o + 8].try_into().unwrap());
    let shoff = rd64(0x28) as usize;
    let shentsize = rd16(0x3A) as usize;
    let shnum = rd16(0x3C) as usize;
    if shentsize != core::mem::size_of::<Elf64Shdr>() || shoff + shnum * shentsize > image.len() {
        return None;
    }
    let shdr = |i: usize| unsafe {
        core::ptr::read_unaligned(image.as_ptr().add(shoff + i * shentsize) as *const Elf64Shdr)
    };
    for i in 0..shnum {
        let sh = shdr(i);
        if sh.kind != SHT_SYMTAB || sh.link as usize >= shnum {
            continue;
        }
        let strtab = shdr(sh.link as usize);
        let sym_end = (sh.offset + sh.size) as usize;
        let str_end = (strtab.offset + strtab.size) as usize;
        if sym_end > image.len() || str_end > image.len() || sh.offset % 8 != 0 {
            return None;
        }
        let count = sh.size as usize / core::mem::size_of::<Elf64Sym>();
        let symbols = unsafe {
            core::slice::from_raw_parts(
                image.as_ptr().add(sh.offset as usize) as *const Elf64Sym,
                count,
            )
        };
        let strings = &image[strtab.offset as usize..str_end];
        return Some(SymbolTable { symbols, strings });
    }
    None
}

/// Sembol tablosunu kalıcı belleğe kopyalar (bootloader belleği geri alınmadan önce).
pub fn relocate(alloc: impl FnOnce(usize) -> *mut u8) {
    let Some(t) = TABLE.get() else { return };
    let funcs = t
        .symbols
        .iter()
        .filter(|s| s.info & 0xF == STT_FUNC && s.size > 0)
        .count();
    let sym_bytes = funcs * core::mem::size_of::<Elf64Sym>();
    let total = sym_bytes + t.strings.len();
    let base = alloc(total);
    if base.is_null() {
        return;
    }
    unsafe {
        let syms = base as *mut Elf64Sym;
        let mut i = 0;
        for s in t
            .symbols
            .iter()
            .filter(|s| s.info & 0xF == STT_FUNC && s.size > 0)
        {
            syms.add(i).write(*s);
            i += 1;
        }
        let strs = base.add(sym_bytes);
        core::ptr::copy_nonoverlapping(t.strings.as_ptr(), strs, t.strings.len());
        let new = SymbolTable {
            symbols: core::slice::from_raw_parts(syms, funcs),
            strings: core::slice::from_raw_parts(strs, t.strings.len()),
        };
        // Once yeniden yazılamaz; tabloyu yerinde güncelleriz (tek CPU, erken açılış).
        let slot = TABLE.get().unwrap() as *const SymbolTable as *mut SymbolTable;
        slot.write(new);
    }
}

/// Adresi içeren fonksiyonu bulur: (ham ad, fonksiyon başından uzaklık).
pub fn lookup(addr: u64) -> Option<(&'static str, u64)> {
    let t = TABLE.get()?;
    for s in t.symbols {
        if s.info & 0xF == STT_FUNC && addr >= s.value && addr < s.value + s.size.max(1) {
            let start = s.name as usize;
            let len = t.strings[start..].iter().position(|&b| b == 0)?;
            let name = core::str::from_utf8(&t.strings[start..start + len]).ok()?;
            return Some((name, addr - s.value));
        }
    }
    None
}

/// `adres <fonksiyon+ofset>` biçiminde yazar.
pub fn write_symbol(w: &mut dyn fmt::Write, addr: u64) -> fmt::Result {
    match lookup(addr) {
        Some((name, off)) => write!(w, "{addr:#018x} <{}+{off:#x}>", Demangle(name)),
        None => write!(w, "{addr:#018x} <?>"),
    }
}

/// Rust "legacy" sembol adlarını çözer: `_ZN6kernel4main17h0123456789abcdefE` → `kernel::main`.
pub struct Demangle<'a>(pub &'a str);

impl fmt::Display for Demangle<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let s = self.0;
        let Some(mut rest) = s.strip_prefix("_ZN") else {
            return f.write_str(s);
        };
        let mut first = true;
        while !rest.starts_with('E') && !rest.is_empty() {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                return f.write_str(s);
            }
            let Ok(len) = rest[..digits].parse::<usize>() else {
                return f.write_str(s);
            };
            rest = &rest[digits..];
            if len > rest.len() {
                return f.write_str(s);
            }
            let part = &rest[..len];
            rest = &rest[len..];
            // Son bileşen hash ise (h + 16 onaltılık) atla.
            let is_hash = rest.starts_with('E')
                && part.len() == 17
                && part.starts_with('h')
                && part[1..].bytes().all(|b| b.is_ascii_hexdigit());
            if is_hash {
                break;
            }
            if !first {
                f.write_str("::")?;
            }
            first = false;
            write_unescaped(f, part)?;
        }
        Ok(())
    }
}

fn write_unescaped(f: &mut fmt::Formatter, mut part: &str) -> fmt::Result {
    if part.starts_with("_$") {
        part = &part[1..];
    }
    while !part.is_empty() {
        if let Some(r) = part.strip_prefix("..") {
            f.write_str("::")?;
            part = r;
        } else if part.starts_with('$') {
            let Some(end) = part[1..].find('$') else {
                return f.write_str(part);
            };
            let code = &part[1..1 + end];
            let rep = match code {
                "SP" => "@",
                "BP" => "*",
                "RF" => "&",
                "LT" => "<",
                "GT" => ">",
                "LP" => "(",
                "RP" => ")",
                "C" => ",",
                _ => "",
            };
            if !rep.is_empty() {
                f.write_str(rep)?;
            } else if let Some(hex) = code.strip_prefix('u') {
                match u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                    Some(c) => fmt::Write::write_char(f, c)?,
                    None => f.write_str(code)?,
                }
            } else {
                f.write_str(code)?;
            }
            part = &part[end + 2..];
        } else {
            let n = part.find(['$', '.']).unwrap_or(part.len()).max(1);
            f.write_str(&part[..n])?;
            part = &part[n..];
        }
    }
    Ok(())
}
