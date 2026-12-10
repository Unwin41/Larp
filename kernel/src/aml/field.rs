//! Alan (Field) okuma/yazma ve işlem bölgesi (OperationRegion) erişimi.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::value::{Field, FieldKind, Region, Value, copy_bits, extract_bits, get_bits};
use super::{Error, Interp, Result, join, parent};

impl Interp {
    pub(crate) fn read_field(&mut self, fd: &Field) -> Result<Value> {
        let w = fd.access as u64 * 8;
        let start = fd.bit_off / w * w;
        let stop = (fd.bit_off + fd.bit_len).div_ceil(w) * w;
        let mut out = vec![0u8; fd.bit_len.div_ceil(8).max(1) as usize];
        let mut pos = start;
        while pos < stop {
            let raw = self.unit_read(&fd.kind, pos / 8, fd.access)?;
            let bytes = raw.to_le_bytes();
            let lo = pos.max(fd.bit_off);
            let hi = (pos + w).min(fd.bit_off + fd.bit_len);
            let bits = extract_bits(&bytes, lo - pos, hi - lo);
            copy_bits(&mut out, lo - fd.bit_off, &bits, hi - lo);
            pos += w;
        }
        Ok(if fd.bit_len <= if self.int32 { 32 } else { 64 } {
            Value::Int(get_bits(&out, 0, fd.bit_len))
        } else {
            Value::buf(out)
        })
    }

    pub(crate) fn write_field(&mut self, fd: &Field, v: Value) -> Result<()> {
        let data: Vec<u8> = match v {
            Value::Int(n) => n.to_le_bytes().to_vec(),
            Value::Buf(b) => b.borrow().clone(),
            Value::Str(s) => s.into_bytes(),
            Value::Uninit => vec![0],
            _ => return Err(Error::Type("alana yazılamaz")),
        };
        let w = fd.access as u64 * 8;
        let start = fd.bit_off / w * w;
        let stop = (fd.bit_off + fd.bit_len).div_ceil(w) * w;
        let mut pos = start;
        while pos < stop {
            let lo = pos.max(fd.bit_off);
            let hi = (pos + w).min(fd.bit_off + fd.bit_len);
            let full = lo == pos && hi == pos + w;
            let old = if full {
                0
            } else {
                match fd.update {
                    1 => u64::MAX,
                    2 => 0,
                    _ => self.unit_read(&fd.kind, pos / 8, fd.access)?,
                }
            };
            let mut bytes = old.to_le_bytes();
            let bits = extract_bits(&data, lo - fd.bit_off, hi - lo);
            copy_bits(&mut bytes, lo - pos, &bits, hi - lo);
            self.unit_write(&fd.kind, pos / 8, fd.access, u64::from_le_bytes(bytes))?;
            pos += w;
        }
        Ok(())
    }

    fn region_of(slot: &super::value::Slot) -> Result<Rc<Region>> {
        match &*slot.borrow() {
            Value::Region(r) => Ok(r.clone()),
            _ => Err(Error::Type("alan bir bölgeye ait değil")),
        }
    }

    fn unit_read(&mut self, kind: &FieldKind, byte_off: u64, width: u8) -> Result<u64> {
        match kind {
            FieldKind::Region(r) => {
                let r = Self::region_of(r)?;
                self.region_read(&r, byte_off, width)
            }
            FieldKind::Index { index, data } => {
                self.write_slot_field(index, Value::Int(byte_off))?;
                let v = self.read_slot_field(data)?;
                self.conv_int(&v)
            }
            FieldKind::Bank { region, bank, value } => {
                self.write_slot_field(bank, Value::Int(*value))?;
                let r = Self::region_of(region)?;
                self.region_read(&r, byte_off, width)
            }
        }
    }

    fn unit_write(&mut self, kind: &FieldKind, byte_off: u64, width: u8, v: u64) -> Result<()> {
        match kind {
            FieldKind::Region(r) => {
                let r = Self::region_of(r)?;
                self.region_write(&r, byte_off, width, v)
            }
            FieldKind::Index { index, data } => {
                self.write_slot_field(index, Value::Int(byte_off))?;
                self.write_slot_field(data, Value::Int(v))
            }
            FieldKind::Bank { region, bank, value } => {
                self.write_slot_field(bank, Value::Int(*value))?;
                let r = Self::region_of(region)?;
                self.region_write(&r, byte_off, width, v)
            }
        }
    }

    fn read_slot_field(&mut self, s: &super::value::Slot) -> Result<Value> {
        let v = s.borrow().clone();
        match v {
            Value::Field(f) => self.read_field(&f),
            v => Ok(v),
        }
    }

    fn write_slot_field(&mut self, s: &super::value::Slot, v: Value) -> Result<()> {
        let cur = s.borrow().clone();
        match cur {
            Value::Field(f) => self.write_field(&f, v),
            _ => {
                *s.borrow_mut() = v;
                Ok(())
            }
        }
    }

    pub(crate) fn region_read(&mut self, r: &Region, off: u64, width: u8) -> Result<u64> {
        let addr = r.base.wrapping_add(off);
        let bits = width * 8;
        Ok(match r.space {
            0 => self.h.read_mem(addr, bits),
            1 => self.h.read_io(addr as u16, bits) as u64,
            2 => {
                let (s, b, d, f) = self.pci_addr(r);
                self.h.read_pci(s, b, d, f, addr as u16, bits) as u64
            }
            3 => {
                let mut v = 0u64;
                for i in 0..width as u64 {
                    v |= (self.h.ec_read((addr + i) as u8) as u64) << (8 * i);
                }
                v
            }
            5 => {
                // CMOS: 0-127 birinci, 128-255 ikinci banka
                let mut v = 0u64;
                for i in 0..width as u64 {
                    let a = addr + i;
                    let (ip, dp) = if a < 128 { (0x70, 0x71) } else { (0x72, 0x73) };
                    self.h.write_io(ip, 8, (a & 0x7F) as u32);
                    v |= (self.h.read_io(dp, 8) as u64 & 0xFF) << (8 * i);
                }
                v
            }
            s => {
                self.warn_space(s);
                0
            }
        })
    }

    pub(crate) fn region_write(&mut self, r: &Region, off: u64, width: u8, v: u64) -> Result<()> {
        let addr = r.base.wrapping_add(off);
        let bits = width * 8;
        match r.space {
            0 => self.h.write_mem(addr, bits, v),
            1 => self.h.write_io(addr as u16, bits, v as u32),
            2 => {
                let (s, b, d, f) = self.pci_addr(r);
                self.h.write_pci(s, b, d, f, addr as u16, bits, v as u32);
            }
            3 => {
                for i in 0..width as u64 {
                    self.h.ec_write((addr + i) as u8, (v >> (8 * i)) as u8);
                }
            }
            5 => {
                for i in 0..width as u64 {
                    let a = addr + i;
                    let (ip, dp) = if a < 128 { (0x70, 0x71) } else { (0x72, 0x73) };
                    self.h.write_io(ip, 8, (a & 0x7F) as u32);
                    self.h.write_io(dp, 8, ((v >> (8 * i)) & 0xFF) as u32);
                }
            }
            s => self.warn_space(s),
        }
        Ok(())
    }

    /// PCI yapılandırma bölgesinin adresi: bölgeyi içeren aygıtın _ADR'si,
    /// kök köprünün _SEG/_BBN'si ve aradaki köprülerin ikincil veriyolları.
    fn pci_addr(&mut self, r: &Region) -> (u16, u8, u8, u8) {
        if let Some(a) = r.pci.get() {
            return a;
        }
        // Kapsamdan köke doğru aygıt zinciri
        let mut chain: Vec<String> = Vec::new();
        let mut p = Some(r.scope.as_str());
        while let Some(s) = p {
            if s == "\\" {
                break;
            }
            chain.push(String::from(s));
            p = parent(s);
        }
        chain.reverse();
        // Kök köprü: _HID/_CID PNP0A03/PNP0A08 ya da _BBN olan ilk aygıt
        let mut root_idx = None;
        for (i, d) in chain.iter().enumerate() {
            let hid = self.hid(d);
            if matches!(hid.as_deref(), Some("PNP0A03") | Some("PNP0A08")) || self.exists(&join(d, "_BBN")) {
                root_idx = Some(i);
                break;
            }
        }
        let int = |i: &mut Interp, path: String| -> Option<u64> {
            match i.try_eval(&path, Vec::new())? {
                Ok(v) => i.to_int(v).ok(),
                Err(_) => None,
            }
        };
        let (mut seg, mut bus) = (0u16, 0u8);
        let mut addr = (0u8, 0u8);
        if let Some(ri) = root_idx {
            let root = chain[ri].clone();
            seg = int(self, join(&root, "_SEG")).unwrap_or(0) as u16;
            bus = int(self, join(&root, "_BBN")).unwrap_or(0) as u8;
            let devs: Vec<String> = chain[ri + 1..].to_vec();
            for (i, d) in devs.iter().enumerate() {
                let adr = int(self, join(d, "_ADR")).unwrap_or(0);
                let (dv, fun) = ((adr >> 16) as u8, (adr & 0xFFFF) as u8);
                if i + 1 == devs.len() {
                    addr = (dv, fun);
                } else {
                    // Ara köprü: ikincil veriyolu numarası
                    let sec = self.h.read_pci(seg, bus, dv, fun, 0x19, 8) as u8;
                    if sec != 0 && sec != 0xFF {
                        bus = sec;
                    }
                }
            }
        } else if let Some(last) = chain.last() {
            let adr = int(self, join(last, "_ADR")).unwrap_or(0);
            addr = ((adr >> 16) as u8, (adr & 0xFFFF) as u8);
        }
        let a = (seg, bus, addr.0, addr.1);
        r.pci.set(Some(a));
        a
    }
}
