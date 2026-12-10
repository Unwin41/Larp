//! AML bayt kodu yürütücüsü.
//!
//! Kod ağaç kurulmadan, doğrudan bayt dizisi üzerinde yürütülür. Yükleme de
//! aynı yürütücüyle yapılır: ad tanımları ad alanına eklenir, metot
//! gövdeleri yalnızca kaydedilir, modül düzeyindeki If/Store gibi kodlar
//! çalıştırılır.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use super::value::{BufField, Field, FieldKind, Method, Ref, Region, Slot, Value, copy_bits, extract_bits, get_bits, slot};
use super::{Error, Interp, NameStr, Result};

const MAX_DEPTH: usize = 64;
const MAX_LOOP: u64 = 4_000_000;

pub(crate) struct Cursor {
    pub code: &'static [u8],
    pub pos: usize,
    pub end: usize,
    pub int32: bool,
}

impl Cursor {
    fn peek(&self) -> Result<u8> {
        if self.pos < self.end { Ok(self.code[self.pos]) } else { Err(Error::Parse("beklenmedik son", self.pos)) }
    }

    fn peek2(&self) -> Option<u8> {
        (self.pos + 1 < self.end).then(|| self.code[self.pos + 1])
    }

    fn byte(&mut self) -> Result<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Ok(b)
    }

    fn bytes(&mut self, n: usize) -> Result<&'static [u8]> {
        if self.pos + n > self.end {
            return Err(Error::Parse("beklenmedik son", self.pos));
        }
        let s = &self.code[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn le(&mut self, n: usize) -> Result<u64> {
        let b = self.bytes(n)?;
        Ok(b.iter().rev().fold(0u64, |a, &x| (a << 8) | x as u64))
    }

    /// PkgLength değerinin kendisi
    fn pkg_len_raw(&mut self) -> Result<usize> {
        let lead = self.byte()?;
        let n = (lead >> 6) as usize;
        if n == 0 {
            return Ok((lead & 0x3F) as usize);
        }
        let mut len = (lead & 0x0F) as usize;
        for i in 0..n {
            len |= (self.byte()? as usize) << (4 + 8 * i);
        }
        Ok(len)
    }

    /// PkgLength: paketin bittiği mutlak konum
    fn pkg_end(&mut self) -> Result<usize> {
        let start = self.pos;
        let len = self.pkg_len_raw()?;
        let end = start + len;
        if end > self.end {
            return Err(Error::Parse("paket uzunluğu taşıyor", start));
        }
        Ok(end)
    }

    fn name_seg(&mut self) -> Result<[u8; 4]> {
        let b = self.bytes(4)?;
        Ok([b[0], b[1], b[2], b[3]])
    }

    pub fn name(&mut self) -> Result<NameStr> {
        let mut n = NameStr { root: false, up: 0, segs: Vec::new() };
        match self.peek()? {
            b'\\' => {
                n.root = true;
                self.pos += 1;
            }
            b'^' => {
                while self.peek()? == b'^' {
                    n.up += 1;
                    self.pos += 1;
                }
            }
            _ => {}
        }
        match self.peek()? {
            0x00 => self.pos += 1,
            0x2E => {
                self.pos += 1;
                n.segs.push(self.name_seg()?);
                n.segs.push(self.name_seg()?);
            }
            0x2F => {
                self.pos += 1;
                let count = self.byte()?;
                for _ in 0..count {
                    n.segs.push(self.name_seg()?);
                }
            }
            b if is_lead_name_char(b) => n.segs.push(self.name_seg()?),
            _ => return Err(Error::Parse("geçersiz ad", self.pos)),
        }
        Ok(n)
    }

    fn sub(&self, end: usize) -> Cursor {
        Cursor { code: self.code, pos: self.pos, end, int32: self.int32 }
    }
}

fn is_lead_name_char(b: u8) -> bool {
    b == b'_' || b.is_ascii_uppercase()
}

fn is_name_start(b: u8) -> bool {
    is_lead_name_char(b) || matches!(b, b'\\' | b'^' | 0x2E | 0x2F)
}

pub(crate) struct Frame {
    pub scope: String,
    pub locals: [Slot; 8],
    pub args: [Slot; 7],
    /// Metot içinde oluşturulan adlar (çıkışta silinir)
    pub created: Vec<String>,
    pub in_method: bool,
}

impl Frame {
    pub fn new(scope: String, in_method: bool) -> Frame {
        Frame {
            scope,
            locals: core::array::from_fn(|_| slot(Value::Uninit)),
            args: core::array::from_fn(|_| slot(Value::Uninit)),
            created: Vec::new(),
            in_method,
        }
    }
}

pub(crate) enum Flow {
    Next,
    Break,
    Continue,
    Return(Value),
}

pub(crate) enum Target {
    None,
    Debug,
    Local(usize),
    Arg(usize),
    Ref(Ref),
}

impl Interp {
    fn mask(&self) -> u64 {
        if self.int32 { 0xFFFF_FFFF } else { u64::MAX }
    }

    fn int_bits(&self) -> u64 {
        if self.int32 { 32 } else { 64 }
    }

    /// Modül düzeyi kod: hatalı bir terim atlanamıyorsa kalan kod bırakılır.
    pub(crate) fn exec_top(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<()> {
        while c.pos < c.end {
            let at = c.pos;
            if let Err(e) = self.term(c, f) {
                self.load_errors += 1;
                self.h.debug(&format!("AML yükleme ({}): {e}", f.scope));
                let _ = at;
                return Err(e);
            }
        }
        Ok(())
    }

    /// Kapsam gövdeleri (Device/Scope): hata olursa gövdenin kalanı atlanır.
    fn exec_body(&mut self, c: &mut Cursor, end: usize, f: &mut Frame, scope: String) -> Result<Flow> {
        let mut sub = c.sub(end);
        let saved = core::mem::replace(&mut f.scope, scope);
        let r = if f.in_method {
            self.exec_list(&mut sub, f)
        } else {
            if let Err(e) = self.exec_top(&mut sub, f) {
                let _ = e;
            }
            Ok(Flow::Next)
        };
        f.scope = saved;
        c.pos = end;
        r
    }

    pub(crate) fn exec_list(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<Flow> {
        while c.pos < c.end {
            match self.term(c, f)? {
                Flow::Next => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Next)
    }

    fn create(&mut self, f: &mut Frame, path: String, v: Value) {
        if let Some(s) = self.ns.get(&path) {
            // Kapsam yeniden açılıyorsa (Scope) değer korunur.
            if matches!(v, Value::Scope) {
                return;
            }
            *s.borrow_mut() = v;
            return;
        }
        self.ns.insert(path.clone(), slot(v));
        if f.in_method {
            f.created.push(path);
        }
    }

    fn create_name(&mut self, c: &mut Cursor, f: &mut Frame, v: Value) -> Result<String> {
        let n = c.name()?;
        let p = self.create_path(&f.scope, &n);
        self.create(f, p.clone(), v);
        Ok(p)
    }

    /// Tek bir terim (deyim) yürütür.
    fn term(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<Flow> {
        let at = c.pos;
        let op = c.peek()?;
        match op {
            0x08 => {
                c.pos += 1;
                let n = c.name()?;
                let v = self.expr(c, f)?;
                let p = self.create_path(&f.scope, &n);
                self.create(f, p, v);
            }
            0x10 => {
                c.pos += 1;
                let end = c.pkg_end()?;
                let n = c.name()?;
                let p = self.create_path(&f.scope, &n);
                if !self.ns.contains_key(&p) {
                    self.create(f, p.clone(), Value::Scope);
                }
                return self.exec_body(c, end, f, p).map(|_| Flow::Next);
            }
            0x14 => {
                c.pos += 1;
                let end = c.pkg_end()?;
                let n = c.name()?;
                let flags = c.byte()?;
                let body = &c.code[c.pos..end];
                let m = Method {
                    argc: flags & 7,
                    serialized: flags & 8 != 0,
                    body: super::value::Body::Aml(body),
                    int32: c.int32,
                };
                let p = self.create_path(&f.scope, &n);
                self.create(f, p, Value::Method(Rc::new(m)));
                c.pos = end;
            }
            0x15 => {
                // External: yalnızca bildirim
                c.pos += 1;
                c.name()?;
                c.byte()?;
                c.byte()?;
            }
            0x06 => {
                c.pos += 1;
                let src = c.name()?;
                let alias = c.name()?;
                if let Some((_, s)) = self.lookup(&f.scope, &src) {
                    let p = self.create_path(&f.scope, &alias);
                    self.ns.insert(p.clone(), s);
                    if f.in_method {
                        f.created.push(p);
                    }
                }
            }
            0x5B => return self.ext_term(c, f),
            0x8A | 0x8B | 0x8C | 0x8D | 0x8F => {
                c.pos += 1;
                let src = self.operand(c, f)?;
                let Value::Buf(buf) = self.to_buffer_shared(src)? else { unreachable!() };
                let idx = self.int_op(c, f)?;
                let (off, len) = match op {
                    0x8A => (idx * 8, 32),
                    0x8B => (idx * 8, 16),
                    0x8C => (idx * 8, 8),
                    0x8D => (idx, 1),
                    _ => (idx * 8, 64),
                };
                self.create_name(c, f, Value::BufField(Rc::new(BufField { buf, bit_off: off, bit_len: len })))?;
            }
            0xA0 => {
                c.pos += 1;
                let end = c.pkg_end()?;
                let pred = self.int_op(c, f)? != 0;
                let mut flow = Flow::Next;
                if pred {
                    let mut sub = c.sub(end);
                    flow = self.exec_list(&mut sub, f)?;
                }
                c.pos = end;
                if c.pos < c.end && c.peek()? == 0xA1 {
                    c.pos += 1;
                    let eend = c.pkg_end()?;
                    if !pred {
                        let mut sub = c.sub(eend);
                        flow = self.exec_list(&mut sub, f)?;
                    }
                    c.pos = eend;
                }
                return Ok(flow);
            }
            0xA1 => {
                c.pos += 1;
                c.pos = c.pkg_end()?;
            }
            0xA2 => {
                c.pos += 1;
                let end = c.pkg_end()?;
                let start = c.pos;
                let t0 = self.h.timer_100ns();
                let mut n = 0u64;
                loop {
                    let mut sub = c.sub(end);
                    sub.pos = start;
                    if self.int_op(&mut sub, f)? == 0 {
                        break;
                    }
                    match self.exec_list(&mut sub, f)? {
                        Flow::Break => break,
                        Flow::Return(v) => {
                            c.pos = end;
                            return Ok(Flow::Return(v));
                        }
                        _ => {}
                    }
                    n += 1;
                    // Donanım bekleyen döngülerde süre sınırı (30 sn)
                    if n > MAX_LOOP || (n % 1024 == 0 && self.h.timer_100ns().wrapping_sub(t0) > 300_000_000) {
                        return Err(Error::Timeout);
                    }
                }
                c.pos = end;
            }
            0xA3 | 0xCC => c.pos += 1,
            0xA4 => {
                c.pos += 1;
                let v = if c.pos < c.end { self.expr(c, f)? } else { Value::Int(0) };
                let v = match v {
                    Value::Field(_) | Value::BufField(_) | Value::NameRef(_) => self.resolve(v)?,
                    v => v,
                };
                return Ok(Flow::Return(v));
            }
            0xA5 => {
                c.pos += 1;
                return Ok(Flow::Break);
            }
            0x9F => {
                c.pos += 1;
                return Ok(Flow::Continue);
            }
            0x86 => {
                c.pos += 1;
                let path = self.notify_target(c, f)?;
                let v = self.int_op(c, f)?;
                self.h.notify(&path, v);
            }
            _ => {
                let _ = at;
                self.expr(c, f)?;
            }
        }
        Ok(Flow::Next)
    }

    fn notify_target(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<String> {
        match self.target(c, f)? {
            Target::Ref(Ref::Node(p, _)) if !p.is_empty() => Ok(p),
            t @ (Target::Local(_) | Target::Arg(_)) => {
                let v = match t {
                    Target::Local(i) => f.locals[i].borrow().clone(),
                    Target::Arg(i) => f.args[i].borrow().clone(),
                    _ => unreachable!(),
                };
                match v {
                    Value::Ref(Ref::Node(p, _)) => Ok(p),
                    Value::Str(p) => Ok(self.lookup_str(&p)?.0),
                    _ => Err(Error::Type("Notify hedefi")),
                }
            }
            _ => Err(Error::Type("Notify hedefi")),
        }
    }

    fn ext_term(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<Flow> {
        let op = c.peek2().ok_or(Error::Parse("beklenmedik son", c.pos))?;
        match op {
            0x80 => {
                c.pos += 2;
                let n = c.name()?;
                let space = c.byte()?;
                let base = self.int_op(c, f)?;
                let len = self.int_op(c, f)?;
                let p = self.create_path(&f.scope, &n);
                let scope = String::from(super::parent(&p).unwrap_or("\\"));
                let r = Region { space, base, len, scope, pci: Cell::new(None) };
                self.create(f, p, Value::Region(Rc::new(r)));
            }
            0x81 => {
                c.pos += 2;
                let end = c.pkg_end()?;
                let rn = c.name()?;
                let flags = c.byte()?;
                let (_, region) = self.lookup(&f.scope, &rn).ok_or_else(|| Error::NotFound(format!("{rn}")))?;
                self.field_list(c, end, f, FieldKind::Region(region), flags)?;
            }
            0x86 => {
                c.pos += 2;
                let end = c.pkg_end()?;
                let iname = c.name()?;
                let dname = c.name()?;
                let flags = c.byte()?;
                let (_, index) = self.lookup(&f.scope, &iname).ok_or_else(|| Error::NotFound(format!("{iname}")))?;
                let (_, data) = self.lookup(&f.scope, &dname).ok_or_else(|| Error::NotFound(format!("{dname}")))?;
                self.field_list(c, end, f, FieldKind::Index { index, data }, flags)?;
            }
            0x87 => {
                c.pos += 2;
                let end = c.pkg_end()?;
                let rn = c.name()?;
                let bn = c.name()?;
                let value = self.int_op(c, f)?;
                let flags = c.byte()?;
                let (_, region) = self.lookup(&f.scope, &rn).ok_or_else(|| Error::NotFound(format!("{rn}")))?;
                let (_, bank) = self.lookup(&f.scope, &bn).ok_or_else(|| Error::NotFound(format!("{bn}")))?;
                self.field_list(c, end, f, FieldKind::Bank { region, bank, value }, flags)?;
            }
            0x82 | 0x85 | 0x83 | 0x84 => {
                c.pos += 2;
                let end = c.pkg_end()?;
                let n = c.name()?;
                let v = match op {
                    0x82 => Value::Device,
                    0x85 => Value::Thermal,
                    0x83 => {
                        c.bytes(6)?; // işlemci kimliği, PBLK adresi ve uzunluğu
                        Value::Processor
                    }
                    _ => {
                        c.bytes(3)?; // sistem düzeyi, kaynak sırası
                        Value::PowerRes
                    }
                };
                let p = self.create_path(&f.scope, &n);
                self.create(f, p.clone(), v);
                return self.exec_body(c, end, f, p).map(|_| Flow::Next);
            }
            0x01 => {
                c.pos += 2;
                self.create_name(c, f, Value::Mutex)?;
                c.byte()?;
            }
            0x02 => {
                c.pos += 2;
                self.create_name(c, f, Value::Event(Rc::new(Cell::new(0))))?;
            }
            0x13 => {
                c.pos += 2;
                let src = self.operand(c, f)?;
                let Value::Buf(buf) = self.to_buffer_shared(src)? else { unreachable!() };
                let off = self.int_op(c, f)?;
                let len = self.int_op(c, f)?;
                self.create_name(c, f, Value::BufField(Rc::new(BufField { buf, bit_off: off, bit_len: len })))?;
            }
            0x88 => {
                c.pos += 2;
                let n = c.name()?;
                for _ in 0..3 {
                    self.expr(c, f)?;
                }
                let p = self.create_path(&f.scope, &n);
                let scope = String::from(super::parent(&p).unwrap_or("\\"));
                let r = Region { space: 0x80, base: 0, len: 0, scope, pci: Cell::new(None) };
                self.create(f, p, Value::Region(Rc::new(r)));
            }
            0x21 => {
                c.pos += 2;
                let us = self.int_op(c, f)?;
                self.h.stall_us(us.min(100));
            }
            0x22 => {
                c.pos += 2;
                let ms = self.int_op(c, f)?;
                self.h.sleep_ms(ms.min(2000));
            }
            0x24 | 0x26 => {
                c.pos += 2;
                let t = self.target(c, f)?;
                if let Target::Ref(Ref::Node(_, s)) = t
                    && let Value::Event(e) = &*s.borrow()
                {
                    e.set(if op == 0x24 { e.get() + 1 } else { 0 });
                }
            }
            0x27 => {
                c.pos += 2;
                self.target(c, f)?;
            }
            0x32 => {
                c.pos += 2;
                let ty = c.byte()?;
                let code = c.le(4)?;
                let arg = self.int_op(c, f)?;
                self.h.debug(&format!("AML Fatal: tür {ty}, kod {code:#x}, argüman {arg:#x}"));
                return Err(Error::Fatal(code));
            }
            _ => {
                self.expr(c, f)?;
            }
        }
        Ok(Flow::Next)
    }

    fn field_list(&mut self, c: &mut Cursor, end: usize, f: &mut Frame, kind: FieldKind, flags: u8) -> Result<()> {
        let width = |t: u8| match t & 0xF {
            2 => 2,
            3 => 4,
            4 => 8,
            _ => 1,
        };
        let mut access = width(flags);
        let update = (flags >> 5) & 3;
        let mut bit = 0u64;
        while c.pos < end {
            match c.peek()? {
                0x00 => {
                    c.pos += 1;
                    bit += c.pkg_len_raw()? as u64;
                }
                0x01 => {
                    c.pos += 1;
                    access = width(c.byte()?);
                    c.byte()?;
                }
                0x02 => {
                    c.pos += 1;
                    if c.peek()? == 0x11 {
                        self.expr(c, f)?;
                    } else {
                        c.name()?;
                    }
                }
                0x03 => {
                    c.pos += 1;
                    access = width(c.byte()?);
                    c.byte()?;
                    c.byte()?;
                }
                _ => {
                    let seg = c.name_seg()?;
                    let len = c.pkg_len_raw()? as u64;
                    let n = NameStr { root: false, up: 0, segs: vec![seg] };
                    let p = self.create_path(&f.scope, &n);
                    let fd = Field { kind: kind.clone(), bit_off: bit, bit_len: len, access, update };
                    self.create(f, p, Value::Field(Rc::new(fd)));
                    bit += len;
                }
            }
        }
        c.pos = end;
        Ok(())
    }

    // --- İfadeler ---

    /// Değeri tamsayı olan işlenen
    fn int_op(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<u64> {
        let v = self.operand(c, f)?;
        Ok(self.conv_int(&v)? & self.mask())
    }

    /// İşlenen: başvurular çözülür.
    fn operand(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<Value> {
        let v = self.expr(c, f)?;
        self.resolve(v)
    }

    fn data_const(&mut self, c: &mut Cursor) -> Result<Option<Value>> {
        let v = match c.peek()? {
            0x00 => Value::Int(0),
            0x01 => Value::Int(1),
            0xFF => Value::Int(self.mask()),
            0x0A => {
                c.pos += 1;
                return Ok(Some(Value::Int(c.le(1)?)));
            }
            0x0B => {
                c.pos += 1;
                return Ok(Some(Value::Int(c.le(2)?)));
            }
            0x0C => {
                c.pos += 1;
                return Ok(Some(Value::Int(c.le(4)?)));
            }
            0x0E => {
                c.pos += 1;
                return Ok(Some(Value::Int(c.le(8)? & self.mask())));
            }
            0x0D => {
                c.pos += 1;
                let start = c.pos;
                while c.peek()? != 0 {
                    c.pos += 1;
                }
                let s = String::from_utf8_lossy(&c.code[start..c.pos]).into_owned();
                c.pos += 1;
                return Ok(Some(Value::Str(s)));
            }
            _ => return Ok(None),
        };
        c.pos += 1;
        Ok(Some(v))
    }

    pub(crate) fn expr(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<Value> {
        if let Some(v) = self.data_const(c)? {
            return Ok(v);
        }
        let at = c.pos;
        let op = c.peek()?;
        if is_name_start(op) {
            return self.name_expr(c, f);
        }
        c.pos += 1;
        let m = self.mask();
        Ok(match op {
            0x11 => {
                let end = c.pkg_end()?;
                let size = self.int_op(c, f)? as usize;
                let init = &c.code[c.pos..end];
                if size > 1 << 20 {
                    return Err(Error::Type("tampon çok büyük"));
                }
                let mut v = vec![0u8; size.max(init.len())];
                v[..init.len()].copy_from_slice(init);
                c.pos = end;
                Value::buf(v)
            }
            0x12 | 0x13 => {
                let end = c.pkg_end()?;
                let count = if op == 0x12 { c.byte()? as usize } else { self.int_op(c, f)? as usize };
                let mut items = Vec::new();
                let mut sub = c.sub(end);
                while sub.pos < end {
                    let b = sub.peek()?;
                    if is_name_start(b) {
                        let n = sub.name()?;
                        let p = match self.lookup(&f.scope, &n) {
                            Some((p, _)) => p,
                            None => format!("{n}"),
                        };
                        items.push(Value::NameRef(p));
                    } else {
                        items.push(self.expr(&mut sub, f)?);
                    }
                }
                c.pos = end;
                if count > 4096 {
                    return Err(Error::Type("paket çok büyük"));
                }
                items.resize(count.max(items.len().min(count)), Value::Uninit);
                items.truncate(count);
                Value::pkg(items)
            }
            0x60..=0x67 => f.locals[(op - 0x60) as usize].borrow().clone(),
            0x68..=0x6E => f.args[(op - 0x68) as usize].borrow().clone(),
            0x70 => {
                let v = self.expr(c, f)?;
                let v = match v {
                    Value::Field(_) | Value::BufField(_) | Value::NameRef(_) => self.resolve(v)?,
                    v => v,
                };
                let t = self.target(c, f)?;
                self.store(v.clone(), t, f)?;
                v
            }
            0x71 => {
                let t = self.target(c, f)?;
                Value::Ref(self.target_ref(t, f)?)
            }
            0x72 | 0x74 | 0x77 | 0x79 | 0x7A | 0x7B | 0x7C | 0x7D | 0x7E | 0x7F | 0x85 => {
                let a = self.int_op(c, f)?;
                let b = self.int_op(c, f)?;
                let r = match op {
                    0x72 => a.wrapping_add(b),
                    0x74 => a.wrapping_sub(b),
                    0x77 => a.wrapping_mul(b),
                    0x79 => {
                        if b >= 64 {
                            0
                        } else {
                            a << b
                        }
                    }
                    0x7A => {
                        if b >= 64 {
                            0
                        } else {
                            a >> b
                        }
                    }
                    0x7B => a & b,
                    0x7C => !(a & b),
                    0x7D => a | b,
                    0x7E => !(a | b),
                    0x7F => a ^ b,
                    _ => {
                        if b == 0 {
                            return Err(Error::DivideByZero);
                        }
                        a % b
                    }
                } & m;
                let t = self.target(c, f)?;
                self.store(Value::Int(r), t, f)?;
                Value::Int(r)
            }
            0x73 => {
                let a = self.operand(c, f)?;
                let b = self.operand(c, f)?;
                let r = self.concat(a, b)?;
                let t = self.target(c, f)?;
                self.store(r.clone(), t, f)?;
                r
            }
            0x84 => {
                let a = self.operand(c, f)?;
                let b = self.operand(c, f)?;
                let mut out = Vec::new();
                for v in [a, b] {
                    let Value::Buf(bb) = self.to_buffer_shared(v)? else { unreachable!() };
                    let bb = bb.borrow();
                    let n = bb.len();
                    // Son etiketi (0x79 xx) çıkar.
                    let cut = if n >= 2 && bb[n - 2] == 0x79 { n - 2 } else { n };
                    out.extend_from_slice(&bb[..cut]);
                }
                out.extend_from_slice(&[0x79, 0]);
                let r = Value::buf(out);
                let t = self.target(c, f)?;
                self.store(r.clone(), t, f)?;
                r
            }
            0x75 | 0x76 => {
                let t = self.target(c, f)?;
                let r = self.target_ref(t, f)?;
                let v = self.deref(&r)?;
                let n = self.conv_int(&v)?;
                let n = if op == 0x75 { n.wrapping_add(1) } else { n.wrapping_sub(1) } & m;
                self.store_ref(&r, Value::Int(n))?;
                Value::Int(n)
            }
            0x78 => {
                let a = self.int_op(c, f)?;
                let b = self.int_op(c, f)?;
                if b == 0 {
                    return Err(Error::DivideByZero);
                }
                let t1 = self.target(c, f)?;
                self.store(Value::Int(a % b), t1, f)?;
                let t2 = self.target(c, f)?;
                self.store(Value::Int(a / b), t2, f)?;
                Value::Int(a / b)
            }
            0x80 | 0x81 | 0x82 => {
                let a = self.int_op(c, f)?;
                let r = match op {
                    0x80 => !a & m,
                    0x81 => {
                        if a == 0 {
                            0
                        } else {
                            64 - a.leading_zeros() as u64
                        }
                    }
                    _ => {
                        if a == 0 {
                            0
                        } else {
                            a.trailing_zeros() as u64 + 1
                        }
                    }
                };
                let t = self.target(c, f)?;
                self.store(Value::Int(r), t, f)?;
                Value::Int(r)
            }
            0x83 => {
                let v = self.expr(c, f)?;
                match v {
                    Value::Ref(r) => self.deref(&r)?,
                    Value::Str(s) => {
                        let (p, sl) = self.lookup_str(&s)?;
                        self.read_slot(&p, &sl)?
                    }
                    v => self.resolve(v)?,
                }
            }
            0x87 => {
                let t = self.target(c, f)?;
                let r = self.target_ref(t, f)?;
                let v = self.deref(&r)?;
                Value::Int(match &v {
                    Value::Str(s) => s.len() as u64,
                    Value::Buf(b) => b.borrow().len() as u64,
                    Value::Pkg(p) => p.borrow().len() as u64,
                    _ => return Err(Error::Type("SizeOf")),
                })
            }
            0x88 => {
                let src = self.expr(c, f)?;
                let src = match src {
                    Value::Ref(r) => self.deref(&r)?,
                    Value::Field(_) | Value::BufField(_) | Value::NameRef(_) => self.resolve(src)?,
                    v => v,
                };
                let i = self.int_op(c, f)? as usize;
                let r = match src {
                    Value::Pkg(p) => {
                        if i >= p.borrow().len() {
                            return Err(Error::Type("Index paket sınırı dışında"));
                        }
                        Ref::Elem(p, i)
                    }
                    Value::Buf(b) => {
                        if i >= b.borrow().len() {
                            return Err(Error::Type("Index tampon sınırı dışında"));
                        }
                        Ref::Byte(b, i)
                    }
                    Value::Str(s) => {
                        if i >= s.len() {
                            return Err(Error::Type("Index dizge sınırı dışında"));
                        }
                        Ref::Byte(Rc::new(RefCell::new(s.into_bytes())), i)
                    }
                    _ => return Err(Error::Type("Index kaynağı")),
                };
                let t = self.target(c, f)?;
                self.store(Value::Ref(r.clone()), t, f)?;
                Value::Ref(r)
            }
            0x89 => {
                let pkg = self.operand(c, f)?;
                let op1 = c.byte()?;
                let v1 = self.operand(c, f)?;
                let op2 = c.byte()?;
                let v2 = self.operand(c, f)?;
                let start = self.int_op(c, f)? as usize;
                let Value::Pkg(p) = pkg else { return Err(Error::Type("Match paketi")) };
                let items = p.borrow().clone();
                let mut found = m;
                for (i, it) in items.into_iter().enumerate().skip(start) {
                    let it = match self.resolve(it) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if self.match_op(op1, &it, &v1) && self.match_op(op2, &it, &v2) {
                        found = i as u64;
                        break;
                    }
                }
                Value::Int(found)
            }
            0x8E => {
                let t = self.target(c, f)?;
                let r = self.target_ref(t, f)?;
                let v = match &r {
                    Ref::Node(_, s) => s.borrow().clone(),
                    Ref::Elem(p, i) => p.borrow()[*i].clone(),
                    Ref::Byte(..) => Value::BufField(Rc::new(BufField {
                        buf: Rc::new(RefCell::new(Vec::new())),
                        bit_off: 0,
                        bit_len: 8,
                    })),
                };
                let v = match v {
                    Value::Ref(r) => self.deref(&r)?,
                    v => v,
                };
                Value::Int(v.type_code())
            }
            0x90 | 0x91 => {
                let a = self.int_op(c, f)? != 0;
                let b = self.int_op(c, f)? != 0;
                bool_val(if op == 0x90 { a && b } else { a || b })
            }
            0x92 => match c.peek()? {
                0x93 | 0x94 | 0x95 => {
                    let sub = c.byte()?;
                    let a = self.operand(c, f)?;
                    let b = self.operand(c, f)?;
                    let ord = self.compare(&a, &b)?;
                    bool_val(match sub {
                        0x93 => ord != core::cmp::Ordering::Equal,
                        0x94 => ord != core::cmp::Ordering::Greater,
                        _ => ord != core::cmp::Ordering::Less,
                    })
                }
                _ => {
                    let a = self.int_op(c, f)?;
                    bool_val(a == 0)
                }
            },
            0x93 | 0x94 | 0x95 => {
                let a = self.operand(c, f)?;
                let b = self.operand(c, f)?;
                let ord = self.compare(&a, &b)?;
                bool_val(match op {
                    0x93 => ord == core::cmp::Ordering::Equal,
                    0x94 => ord == core::cmp::Ordering::Greater,
                    _ => ord == core::cmp::Ordering::Less,
                })
            }
            0x96 => {
                let a = self.operand(c, f)?;
                let r = self.to_buffer_shared(a)?.deep_copy();
                let t = self.target(c, f)?;
                self.store(r.clone(), t, f)?;
                r
            }
            0x97 | 0x98 => {
                let a = self.operand(c, f)?;
                let r = Value::Str(match (&a, op) {
                    (Value::Int(n), 0x97) => format!("{n}"),
                    (Value::Int(n), _) => format!("{n:X}"),
                    (Value::Buf(b), 0x97) => join_bytes(&b.borrow(), |x| format!("{x}")),
                    (Value::Buf(b), _) => join_bytes(&b.borrow(), |x| format!("0x{x:02X}")),
                    (Value::Str(s), _) => s.clone(),
                    _ => return Err(Error::Type("ToString")),
                });
                let t = self.target(c, f)?;
                self.store(r.clone(), t, f)?;
                r
            }
            0x99 => {
                let a = self.operand(c, f)?;
                let n = match &a {
                    Value::Str(s) => parse_int(s) & m,
                    other => self.conv_int(other)?,
                };
                let t = self.target(c, f)?;
                self.store(Value::Int(n), t, f)?;
                Value::Int(n)
            }
            0x9C => {
                let a = self.operand(c, f)?;
                let len = self.int_op(c, f)?;
                let Value::Buf(b) = self.to_buffer_shared(a)? else { unreachable!() };
                let b = b.borrow();
                let mut n = b.iter().position(|&x| x == 0).unwrap_or(b.len());
                if len != m && (len as usize) < n {
                    n = len as usize;
                }
                let r = Value::Str(String::from_utf8_lossy(&b[..n]).into_owned());
                drop(b);
                let t = self.target(c, f)?;
                self.store(r.clone(), t, f)?;
                r
            }
            0x9D => {
                let v = self.operand(c, f)?;
                let t = self.target(c, f)?;
                match t {
                    Target::Ref(Ref::Node(_, s)) => *s.borrow_mut() = v.deep_copy(),
                    t => self.store(v.clone(), t, f)?,
                }
                v
            }
            0x9E => {
                let src = self.operand(c, f)?;
                let idx = self.int_op(c, f)? as usize;
                let len = self.int_op(c, f)? as usize;
                let r = match &src {
                    Value::Str(s) => {
                        let b = s.as_bytes();
                        let st = idx.min(b.len());
                        let en = st.saturating_add(len).min(b.len());
                        Value::Str(String::from_utf8_lossy(&b[st..en]).into_owned())
                    }
                    Value::Buf(bb) => {
                        let b = bb.borrow();
                        let st = idx.min(b.len());
                        let en = st.saturating_add(len).min(b.len());
                        Value::buf(b[st..en].to_vec())
                    }
                    _ => return Err(Error::Type("Mid")),
                };
                let t = self.target(c, f)?;
                self.store(r.clone(), t, f)?;
                r
            }
            0x5B => {
                let ext = c.byte()?;
                match ext {
                    0x12 => {
                        // CondRefOf: ad yoksa hata değil, 0
                        let exists = match c.peek()? {
                            b if is_name_start(b) => {
                                let n = c.name()?;
                                self.lookup(&f.scope, &n).map(|(p, s)| Ref::Node(p, s))
                            }
                            _ => {
                                let t = self.target(c, f)?;
                                self.target_ref(t, f).ok()
                            }
                        };
                        let t = self.target(c, f)?;
                        match exists {
                            Some(r) => {
                                self.store(Value::Ref(r), t, f)?;
                                Value::Int(m)
                            }
                            None => Value::Int(0),
                        }
                    }
                    0x23 => {
                        self.target(c, f)?;
                        c.le(2)?;
                        Value::Int(0)
                    }
                    0x25 => {
                        let t = self.target(c, f)?;
                        let _timeout = self.int_op(c, f)?;
                        let mut timed_out = 1;
                        if let Target::Ref(Ref::Node(_, s)) = t
                            && let Value::Event(e) = &*s.borrow()
                            && e.get() > 0
                        {
                            e.set(e.get() - 1);
                            timed_out = 0;
                        }
                        Value::Int(timed_out)
                    }
                    0x28 | 0x29 => {
                        let a = self.int_op(c, f)?;
                        let r = if ext == 0x28 { from_bcd(a) } else { to_bcd(a) };
                        let t = self.target(c, f)?;
                        self.store(Value::Int(r), t, f)?;
                        Value::Int(r)
                    }
                    0x30 => Value::Int(0x2023_0628),
                    0x31 => Value::Debug,
                    0x33 => Value::Int(self.h.timer_100ns()),
                    0x20 => {
                        let t = self.target(c, f)?;
                        let r = self.target_ref(t, f)?;
                        let ok = self.load_from(&r).is_ok();
                        let t2 = self.target(c, f)?;
                        self.store(Value::Int(ok as u64), t2, f)?;
                        bool_val(ok)
                    }
                    0x1F => {
                        let mut a = Vec::new();
                        for _ in 0..6 {
                            a.push(self.operand(c, f)?);
                        }
                        let s = |v: &Value| match v {
                            Value::Str(s) => s.clone(),
                            _ => String::new(),
                        };
                        let ok = match self.h.table(&s(&a[0]), &s(&a[1]), &s(&a[2])) {
                            Some(t) => self.load_table(t).is_ok(),
                            None => false,
                        };
                        bool_val(ok)
                    }
                    _ => return Err(Error::Opcode(0x5B00 | ext as u16, at)),
                }
            }
            _ => return Err(Error::Opcode(op as u16, at)),
        })
    }

    /// Load(bölge/alan): bellekteki tabloyu yükler.
    fn load_from(&mut self, r: &Ref) -> Result<()> {
        let Ref::Node(_, s) = r else { return Err(Error::Type("Load kaynağı")) };
        let v = s.borrow().clone();
        let bytes: Vec<u8> = match v {
            Value::Region(rg) if rg.space == 0 => {
                let len = (rg.len as usize).min(1 << 20);
                let hdr: Vec<u8> = (0..8).map(|i| self.h.read_mem(rg.base + i, 8) as u8).collect();
                let tlen = (u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize).min(len);
                (0..tlen).map(|i| self.h.read_mem(rg.base + i as u64, 8) as u8).collect()
            }
            Value::Buf(b) => b.borrow().clone(),
            Value::Field(fd) => match self.read_field(&fd)? {
                Value::Buf(b) => b.borrow().clone(),
                _ => return Err(Error::Type("Load alanı")),
            },
            _ => return Err(Error::Type("Load kaynağı")),
        };
        let leaked: &'static [u8] = alloc::boxed::Box::leak(bytes.into_boxed_slice());
        self.load_table(leaked)
    }

    fn match_op(&mut self, op: u8, a: &Value, b: &Value) -> bool {
        use core::cmp::Ordering::*;
        if op == 0 {
            return true;
        }
        let Ok(o) = self.compare(a, b) else { return false };
        match op {
            1 => o == Equal,
            2 => o != Greater,
            3 => o == Less,
            4 => o != Less,
            5 => o == Greater,
            _ => false,
        }
    }

    /// Ad içeren ifade: metot çağrısı ya da nesne değeri
    fn name_expr(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<Value> {
        let at = c.pos;
        let n = c.name()?;
        if n.segs.is_empty() {
            return Ok(Value::Uninit);
        }
        let Some((path, s)) = self.lookup(&f.scope, &n) else {
            let _ = at;
            return Err(Error::NotFound(format!("{n} ({})", f.scope)));
        };
        let v = s.borrow().clone();
        match v {
            Value::Method(m) => {
                let mut args = Vec::new();
                for _ in 0..m.argc {
                    let a = self.expr(c, f)?;
                    let a = match a {
                        Value::Field(_) | Value::BufField(_) => self.resolve(a)?,
                        a => a,
                    };
                    args.push(a);
                }
                self.call_method(&path, m, args)
            }
            Value::Field(fd) => self.read_field(&fd),
            Value::BufField(b) => Ok(self.read_buf_field(&b)),
            Value::Int(_) | Value::Str(_) | Value::Buf(_) | Value::Pkg(_) => Ok(v),
            Value::NameRef(_) | Value::Ref(_) => self.resolve(v),
            Value::Uninit => Ok(Value::Uninit),
            _ => Ok(Value::Ref(Ref::Node(path, s))),
        }
    }

    pub(crate) fn call_method(&mut self, path: &str, m: Rc<Method>, args: Vec<Value>) -> Result<Value> {
        if self.depth >= MAX_DEPTH {
            return Err(Error::Depth);
        }
        let code = match &m.body {
            super::value::Body::Native(nf) => return nf(self, &args),
            super::value::Body::Aml(code) => *code,
        };
        let mut f = Frame::new(String::from(path), true);
        for (i, a) in args.into_iter().enumerate().take(7) {
            *f.args[i].borrow_mut() = a;
        }
        let saved = self.int32;
        self.int32 = m.int32;
        self.depth += 1;
        let mut c = Cursor { code, pos: 0, end: code.len(), int32: m.int32 };
        let r = self.exec_list(&mut c, &mut f);
        self.depth -= 1;
        self.int32 = saved;
        for p in f.created.drain(..).rev() {
            self.ns.remove(&p);
        }
        match r? {
            Flow::Return(v) => Ok(v),
            _ => Ok(Value::Int(0)),
        }
    }

    /// Ad alanı düğümünün değeri (alanlar okunur, metotlar çağrılır).
    pub(crate) fn read_slot(&mut self, path: &str, s: &Slot) -> Result<Value> {
        let v = s.borrow().clone();
        match v {
            Value::Field(fd) => self.read_field(&fd),
            Value::BufField(b) => Ok(self.read_buf_field(&b)),
            Value::Method(m) if m.argc == 0 => self.call_method(path, m, Vec::new()),
            Value::NameRef(_) => self.resolve(v),
            v => Ok(v),
        }
    }

    pub(crate) fn deref(&mut self, r: &Ref) -> Result<Value> {
        match r {
            Ref::Node(p, s) => self.read_slot(p, s),
            Ref::Elem(pk, i) => {
                let v = pk.borrow().get(*i).cloned().unwrap_or(Value::Uninit);
                match v {
                    Value::NameRef(_) => self.resolve(v),
                    v => Ok(v),
                }
            }
            Ref::Byte(b, i) => Ok(Value::Int(b.borrow().get(*i).copied().unwrap_or(0) as u64)),
        }
    }

    fn target(&mut self, c: &mut Cursor, f: &mut Frame) -> Result<Target> {
        let op = c.peek()?;
        Ok(match op {
            0x00 => {
                c.pos += 1;
                Target::None
            }
            0x60..=0x67 => {
                c.pos += 1;
                Target::Local((op - 0x60) as usize)
            }
            0x68..=0x6E => {
                c.pos += 1;
                Target::Arg((op - 0x68) as usize)
            }
            0x5B if c.peek2() == Some(0x31) => {
                c.pos += 2;
                Target::Debug
            }
            0x83 => {
                c.pos += 1;
                match self.expr(c, f)? {
                    Value::Ref(r) => Target::Ref(r),
                    Value::Str(s) => {
                        let (p, sl) = self.lookup_str(&s)?;
                        Target::Ref(Ref::Node(p, sl))
                    }
                    _ => return Err(Error::Type("DerefOf hedefi")),
                }
            }
            0x88 | 0x71 => match self.expr(c, f)? {
                Value::Ref(r) => Target::Ref(r),
                _ => return Err(Error::Type("Index hedefi")),
            },
            b if is_name_start(b) => {
                let n = c.name()?;
                if n.segs.is_empty() {
                    return Ok(Target::None);
                }
                let (p, s) =
                    self.lookup(&f.scope, &n).ok_or_else(|| Error::NotFound(format!("{n} ({})", f.scope)))?;
                let v = s.borrow().clone();
                if let Value::Method(m) = v {
                    // Başvuru döndüren metot çağrısı
                    let mut args = Vec::new();
                    for _ in 0..m.argc {
                        args.push(self.expr(c, f)?);
                    }
                    match self.call_method(&p, m, args)? {
                        Value::Ref(r) => Target::Ref(r),
                        _ => return Err(Error::Type("metot hedefi")),
                    }
                } else {
                    Target::Ref(Ref::Node(p, s))
                }
            }
            _ => return Err(Error::Parse("geçersiz hedef", c.pos)),
        })
    }

    fn target_ref(&self, t: Target, f: &Frame) -> Result<Ref> {
        Ok(match t {
            Target::Local(i) => Ref::Node(String::new(), f.locals[i].clone()),
            Target::Arg(i) => match &*f.args[i].borrow() {
                Value::Ref(r) => r.clone(),
                _ => Ref::Node(String::new(), f.args[i].clone()),
            },
            Target::Ref(r) => r,
            _ => return Err(Error::Type("başvuru hedefi")),
        })
    }

    fn store(&mut self, v: Value, t: Target, f: &mut Frame) -> Result<()> {
        match t {
            Target::None => Ok(()),
            Target::Debug => {
                let v = self.resolve(v).unwrap_or(Value::Uninit);
                let msg = match &v {
                    Value::Int(n) => format!("{n:#x}"),
                    Value::Str(s) => s.clone(),
                    Value::Buf(b) => format!("{:02x?}", b.borrow()),
                    other => format!("{other:?}"),
                };
                self.h.debug(&format!("AML Debug: {msg}"));
                Ok(())
            }
            Target::Local(i) => {
                *f.locals[i].borrow_mut() = v.deep_copy();
                Ok(())
            }
            Target::Arg(i) => {
                let cur = f.args[i].borrow().clone();
                match cur {
                    Value::Ref(r) => self.store_ref(&r, v),
                    _ => {
                        *f.args[i].borrow_mut() = v.deep_copy();
                        Ok(())
                    }
                }
            }
            Target::Ref(r) => self.store_ref(&r, v),
        }
    }

    pub(crate) fn store_ref(&mut self, r: &Ref, v: Value) -> Result<()> {
        match r {
            Ref::Node(path, s) => {
                let cur = s.borrow().clone();
                let named = !path.is_empty();
                match cur {
                    Value::Field(fd) => {
                        let v = self.resolve(v)?;
                        self.write_field(&fd, v)
                    }
                    Value::BufField(b) => {
                        let v = self.resolve(v)?;
                        self.write_buf_field(&b, v)
                    }
                    Value::Int(_) if named => {
                        let n = self.to_int(v)? & self.mask();
                        *s.borrow_mut() = Value::Int(n);
                        Ok(())
                    }
                    Value::Str(_) if named => {
                        let v = self.resolve(v)?;
                        let st = self.conv_string(&v);
                        *s.borrow_mut() = Value::Str(st);
                        Ok(())
                    }
                    Value::Buf(old) if named => {
                        let v = self.resolve(v)?;
                        let Value::Buf(nb) = self.to_buffer_shared(v)? else { unreachable!() };
                        let nb = nb.borrow().clone();
                        let mut o = old.borrow_mut();
                        let len = o.len().max(nb.len());
                        o.clear();
                        o.resize(len, 0);
                        o[..nb.len()].copy_from_slice(&nb);
                        Ok(())
                    }
                    Value::Ref(inner) if !named => {
                        // Başvuru tutan yerel değişkene yazmak üzerine yazar.
                        let _ = inner;
                        *s.borrow_mut() = v.deep_copy();
                        Ok(())
                    }
                    _ => {
                        let v = match v {
                            Value::Ref(_) if named => self.resolve(v)?,
                            v => v,
                        };
                        *s.borrow_mut() = v.deep_copy();
                        Ok(())
                    }
                }
            }
            Ref::Elem(p, i) => {
                let v = match v {
                    Value::Field(_) | Value::BufField(_) => self.resolve(v)?,
                    v => v,
                };
                if let Some(slot) = p.borrow_mut().get_mut(*i) {
                    *slot = v.deep_copy();
                }
                Ok(())
            }
            Ref::Byte(b, i) => {
                let n = self.to_int(v)? as u8;
                if let Some(x) = b.borrow_mut().get_mut(*i) {
                    *x = n;
                }
                Ok(())
            }
        }
    }

    // --- Dönüşümler ---

    pub(crate) fn conv_int(&self, v: &Value) -> Result<u64> {
        Ok(match v {
            Value::Int(n) => *n,
            Value::Str(s) => parse_hex(s),
            Value::Buf(b) => {
                let b = b.borrow();
                let n = if self.int32 { 4 } else { 8 };
                b.iter().take(n).rev().fold(0u64, |a, &x| (a << 8) | x as u64)
            }
            Value::Uninit => 0,
            _ => return Err(Error::Type("tamsayıya çevrilemez")),
        } & self.mask())
    }

    pub(crate) fn conv_string(&self, v: &Value) -> String {
        match v {
            Value::Str(s) => s.clone(),
            Value::Int(n) => {
                if self.int32 {
                    format!("{n:08X}")
                } else {
                    format!("{n:016X}")
                }
            }
            Value::Buf(b) => join_bytes(&b.borrow(), |x| format!("{x:02X}")),
            _ => String::new(),
        }
    }

    /// Tampona çevirir; zaten tampon ise aynı nesneyi döner.
    pub(crate) fn to_buffer_shared(&self, v: Value) -> Result<Value> {
        Ok(match v {
            Value::Buf(_) => v,
            Value::Int(n) => {
                let len = if self.int32 { 4 } else { 8 };
                Value::buf(n.to_le_bytes()[..len].to_vec())
            }
            Value::Str(s) => {
                let mut b = s.into_bytes();
                if !b.is_empty() {
                    b.push(0);
                }
                Value::buf(b)
            }
            _ => return Err(Error::Type("tampona çevrilemez")),
        })
    }

    fn concat(&mut self, a: Value, b: Value) -> Result<Value> {
        Ok(match a {
            Value::Int(x) => {
                let y = self.conv_int(&b)?;
                let len = if self.int32 { 4 } else { 8 };
                let mut v = x.to_le_bytes()[..len].to_vec();
                v.extend_from_slice(&y.to_le_bytes()[..len]);
                Value::buf(v)
            }
            Value::Str(s) => {
                let t = match &b {
                    Value::Int(n) => format!("{n:X}"),
                    other => self.conv_string(other),
                };
                Value::Str(s + &t)
            }
            Value::Buf(x) => {
                let Value::Buf(y) = self.to_buffer_shared(b)? else { unreachable!() };
                let mut v = x.borrow().clone();
                v.extend_from_slice(&y.borrow());
                Value::buf(v)
            }
            _ => return Err(Error::Type("Concatenate")),
        })
    }

    fn compare(&self, a: &Value, b: &Value) -> Result<core::cmp::Ordering> {
        Ok(match a {
            Value::Int(x) => x.cmp(&self.conv_int(b)?),
            Value::Str(s) => {
                let t = self.conv_string(b);
                s.as_bytes().cmp(t.as_bytes())
            }
            Value::Buf(x) => {
                let Value::Buf(y) = self.to_buffer_shared(b.clone())? else { unreachable!() };
                let r = x.borrow().as_slice().cmp(y.borrow().as_slice());
                r
            }
            _ => return Err(Error::Type("karşılaştırma")),
        })
    }

    // --- Tampon alanları ---

    pub(crate) fn read_buf_field(&self, b: &BufField) -> Value {
        let buf = b.buf.borrow();
        if b.bit_len <= self.int_bits() {
            Value::Int(get_bits(&buf, b.bit_off, b.bit_len))
        } else {
            Value::buf(extract_bits(&buf, b.bit_off, b.bit_len))
        }
    }

    fn write_buf_field(&mut self, b: &BufField, v: Value) -> Result<()> {
        let src = match v {
            Value::Int(n) => n.to_le_bytes().to_vec(),
            Value::Buf(x) => x.borrow().clone(),
            Value::Str(s) => s.into_bytes(),
            _ => return Err(Error::Type("tampon alanına yazma")),
        };
        let mut buf = b.buf.borrow_mut();
        copy_bits(&mut buf, b.bit_off, &src, b.bit_len);
        Ok(())
    }
}

fn bool_val(b: bool) -> Value {
    Value::Int(if b { u64::MAX } else { 0 })
}

fn join_bytes(b: &[u8], fmt: impl Fn(u8) -> String) -> String {
    let mut s = String::new();
    for (i, &x) in b.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&fmt(x));
    }
    s
}

/// Örtük dönüşüm: dizge onaltılık sayı olarak okunur.
fn parse_hex(s: &str) -> u64 {
    let t = s.trim();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let mut n = 0u64;
    for ch in t.chars() {
        match ch.to_digit(16) {
            Some(d) => n = n.wrapping_mul(16).wrapping_add(d as u64),
            None => break,
        }
    }
    n
}

/// ToInteger: "0x" önekliyse onaltılık, değilse ondalık
fn parse_int(s: &str) -> u64 {
    let t = s.trim();
    if t.starts_with("0x") || t.starts_with("0X") {
        return parse_hex(t);
    }
    let mut n = 0u64;
    for ch in t.chars() {
        match ch.to_digit(10) {
            Some(d) => n = n.wrapping_mul(10).wrapping_add(d as u64),
            None => break,
        }
    }
    n
}

fn from_bcd(mut v: u64) -> u64 {
    let mut r = 0;
    let mut mul = 1;
    while v != 0 {
        r += (v & 0xF) * mul;
        mul *= 10;
        v >>= 4;
    }
    r
}

fn to_bcd(mut v: u64) -> u64 {
    let mut r = 0;
    let mut sh = 0;
    while v != 0 && sh < 64 {
        r |= (v % 10) << sh;
        v /= 10;
        sh += 4;
    }
    r
}
