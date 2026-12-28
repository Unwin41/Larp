//! JSON.

use alloc::format;
use alloc::vec::Vec;

use super::array::Joiner;
use crate::heap::*;
use crate::lexer::a;
use crate::object::Desc;
use crate::str::{JsStr, View};
use crate::vm::*;

struct Reader<'a> {
    s: View<'a>,
    i: usize,
}

impl Reader<'_> {
    fn space(&mut self) {
        while matches!(self.s.get(self.i), Some(32 | 9 | 10 | 13)) {
            self.i += 1;
        }
    }

    fn fail<T>(&self, vm: &mut Vm) -> Res<T> {
        let m = match self.s.get(self.i) {
            None => "unexpected end of JSON input".into(),
            Some(_) => format!("unexpected token '{}' in JSON at position {}", JsStr::from_code_point(self.s.code_point(self.i).0), self.i),
        };
        Err(vm.error(vm.p.syntax_error, &m))
    }

    fn value(&mut self, vm: &mut Vm, depth: u32) -> Res<Value> {
        if depth > 1000 {
            return Err(vm.range_error("JSON is nested too deeply"));
        }
        self.space();
        let Some(c) = self.s.get(self.i) else {
            return self.fail(vm);
        };
        match c {
            0x7B => {
                self.i += 1;
                let o = vm.object();
                self.space();
                if self.s.get(self.i) == Some(0x7D) {
                    self.i += 1;
                    return Ok(o.into());
                }
                loop {
                    self.space();
                    if self.s.get(self.i) != Some(34) {
                        return self.fail(vm);
                    }
                    let k = self.string(vm)?;
                    let k = vm.key_str(&k);
                    self.space();
                    if self.s.get(self.i) != Some(58) {
                        return self.fail(vm);
                    }
                    self.i += 1;
                    let v = self.value(vm, depth + 1)?;
                    vm.def(o, k, v, ALL);
                    self.space();
                    match self.s.get(self.i) {
                        Some(44) => self.i += 1,
                        Some(0x7D) => {
                            self.i += 1;
                            return Ok(o.into());
                        }
                        _ => return self.fail(vm),
                    }
                }
            }
            0x5B => {
                self.i += 1;
                let mut out = Vec::new();
                self.space();
                if self.s.get(self.i) == Some(0x5D) {
                    self.i += 1;
                    return Ok(vm.array(out).into());
                }
                loop {
                    out.push(self.value(vm, depth + 1)?);
                    self.space();
                    match self.s.get(self.i) {
                        Some(44) => self.i += 1,
                        Some(0x5D) => {
                            self.i += 1;
                            return Ok(vm.array(out).into());
                        }
                        _ => return self.fail(vm),
                    }
                }
            }
            34 => self.string(vm).map(Value::Str),
            45 | 48..=57 => {
                let s = self.i;
                if c == 45 {
                    self.i += 1;
                }
                match self.s.get(self.i) {
                    Some(48) => self.i += 1,
                    Some(49..=57) => self.digits(),
                    _ => return self.fail(vm),
                }
                if self.s.get(self.i) == Some(46) {
                    self.i += 1;
                    if !matches!(self.s.get(self.i), Some(48..=57)) {
                        return self.fail(vm);
                    }
                    self.digits();
                }
                if matches!(self.s.get(self.i), Some(69 | 101)) {
                    self.i += 1;
                    if matches!(self.s.get(self.i), Some(43 | 45)) {
                        self.i += 1;
                    }
                    if !matches!(self.s.get(self.i), Some(48..=57)) {
                        return self.fail(vm);
                    }
                    self.digits();
                }
                if self.i - s < 10 && (s..self.i).all(|i| self.s.at(i) >= 48 && self.s.at(i) < 58) {
                    return Ok(Value::Num((s..self.i).fold(0.0, |x, i| x * 10.0 + (self.s.at(i) - 48) as f64)));
                }
                let t: Vec<u8> = (s..self.i).map(|i| self.s.at(i) as u8).collect();
                Ok(Value::Num(core::str::from_utf8(&t).ok().and_then(|t| t.parse().ok()).unwrap_or(f64::NAN)))
            }
            _ => {
                for (t, v) in [("true", Value::Bool(true)), ("false", Value::Bool(false)), ("null", Value::Null)] {
                    if self.s.starts_with(View::L(t.as_bytes()), self.i) {
                        self.i += t.len();
                        return Ok(v);
                    }
                }
                self.fail(vm)
            }
        }
    }

    fn digits(&mut self) {
        while matches!(self.s.get(self.i), Some(48..=57)) {
            self.i += 1;
        }
    }

    fn string(&mut self, vm: &mut Vm) -> Res<JsStr> {
        self.i += 1;
        let mut out = Joiner::default();
        loop {
            let Some(c) = self.s.get(self.i) else {
                return self.fail(vm);
            };
            if c < 32 {
                return self.fail(vm);
            }
            self.i += 1;
            match c {
                34 => {
                    vm.heap.fresh += 48 + out.len();
                    return Ok(out.into_str());
                }
                92 => {
                    let e = self.s.get(self.i).unwrap_or(0);
                    out.unit(match e {
                        34 | 92 | 47 => e,
                        98 => 8,
                        102 => 12,
                        110 => 10,
                        114 => 13,
                        116 => 9,
                        117 => {
                            let mut x = 0;
                            for j in 1..5 {
                                let Some(d) = self.s.get(self.i + j).and_then(|c| char::from_u32(c as u32)?.to_digit(16)) else {
                                    self.i += j;
                                    return self.fail(vm);
                                };
                                x = x * 16 + d as u16;
                            }
                            self.i += 4;
                            x
                        }
                        _ => return self.fail(vm),
                    });
                    self.i += 1;
                }
                c => out.unit(c),
            }
        }
    }
}

pub fn parse(vm: &mut Vm, s: &JsStr) -> Res<Value> {
    let mut r = Reader { s: s.view(), i: 0 };
    let v = r.value(vm, 0)?;
    r.space();
    if r.i < r.s.len() { r.fail(vm) } else { Ok(v) }
}

fn quote(out: &mut Joiner, s: &JsStr) {
    let v = s.view();
    out.unit(34);
    if let View::L(b) = v
        && !b.iter().any(|&c| c < 32 || c == 34 || c == 92)
    {
        out.push_view(v);
        return out.unit(34);
    }
    let mut i = 0;
    while i < v.len() {
        let (c, n) = v.code_point(i);
        match c {
            34 => out.text("\\\""),
            92 => out.text("\\\\"),
            8 => out.text("\\b"),
            9 => out.text("\\t"),
            10 => out.text("\\n"),
            12 => out.text("\\f"),
            13 => out.text("\\r"),
            c if c < 32 || (0xD800..0xE000).contains(&c) => out.text(&format!("\\u{c:04x}")),
            _ => (i..i + n).for_each(|j| out.unit(v.at(j))),
        }
        i += n;
    }
    out.unit(34);
}

struct Writer {
    out: Joiner,
    replacer: Value,
    allow: Option<Vec<Key>>,
    gap: JsStr,
    stack: Vec<Obj>,
}

impl Writer {
    /// Yazıldıysa doğru; `undefined` ve işlevlerde yanlış
    fn value(&mut self, vm: &mut Vm, holder: Option<Obj>, k: Key, v: Value) -> Res<bool> {
        let mut v = v;
        if matches!(v, Value::Obj(_)) {
            let f = vm.get_v(&v, Key::atom(a::TO_JSON))?;
            if vm.callable(&f) {
                let key = vm.key_value(k);
                v = vm.call(&f, v, &[key])?;
            }
        }
        if !self.replacer.is_undefined() {
            let h = match holder {
                Some(h) => h,
                None => {
                    let h = vm.object();
                    vm.def(h, k, v.clone(), ALL);
                    h
                }
            };
            let key = vm.key_value(k);
            let f = self.replacer.clone();
            v = vm.call(&f, h.into(), &[key, v])?;
        }
        if let Value::Obj(o) = v
            && let Kind::Wrap(w) = &vm.heap.get(o).kind
        {
            v = match w.clone() {
                Value::Num(_) => Value::Num(vm.to_num(&v)?),
                Value::Str(_) => vm.to_str(&v)?.into(),
                Value::Bool(b) => b.into(),
                _ => v,
            };
        }
        match &v {
            Value::Null => self.out.text("null"),
            Value::Bool(b) => self.out.text(if *b { "true" } else { "false" }),
            Value::Num(x) if !x.is_finite() => self.out.text("null"),
            Value::Num(_) => {
                let s = vm.to_str(&v)?;
                self.out.push(&s);
            }
            Value::Str(s) => quote(&mut self.out, s),
            Value::Obj(o) if !vm.callable(&v) => {
                if self.stack.contains(o) {
                    return Err(vm.type_error("converting circular structure to JSON"));
                }
                if self.out.len() > 1 << 28 {
                    return Err(vm.range_error("invalid string length"));
                }
                vm.enter()?;
                self.stack.push(*o);
                let r = self.object(vm, *o);
                self.stack.pop();
                vm.leave_native();
                r?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn line(&mut self) {
        if !self.gap.is_empty() {
            self.out.unit(10);
            for _ in 0..self.stack.len() {
                self.out.push(&self.gap);
            }
        }
    }

    fn object(&mut self, vm: &mut Vm, o: Obj) -> Res<()> {
        let mut first = true;
        if vm.is_array(&o.into())? {
            self.out.unit(0x5B);
            for i in 0..vm.length_of(o)? {
                vm.spend()?;
                if !core::mem::replace(&mut first, false) {
                    self.out.unit(44);
                }
                self.line();
                let v = vm.at(o, i)?;
                let k = vm.key_at(i);
                if !self.value(vm, Some(o), k, v)? {
                    self.out.text("null");
                }
            }
            let depth = self.stack.pop();
            if !first {
                self.line();
            }
            self.stack.extend(depth);
            self.out.unit(0x5D);
            return Ok(());
        }
        let keys = match &self.allow {
            Some(k) => k.clone(),
            None => vm.enumerable_keys(o)?,
        };
        self.out.unit(0x7B);
        for k in keys {
            vm.spend()?;
            let v = vm.get(o, k)?;
            // Değer yazılmazsa buraya geri dönülür
            let mark = self.out.len();
            if !first {
                self.out.unit(44);
            }
            let Value::Str(s) = vm.key_value(k) else {
                continue;
            };
            self.line();
            quote(&mut self.out, &s);
            self.out.unit(58);
            if !self.gap.is_empty() {
                self.out.unit(32);
            }
            if self.value(vm, Some(o), k, v)? {
                first = false;
            } else {
                self.out.truncate(mark);
            }
        }
        let depth = self.stack.pop();
        if !first {
            self.line();
        }
        self.stack.extend(depth);
        self.out.unit(0x7D);
        Ok(())
    }
}

pub fn install(vm: &mut Vm, _: Obj) {
    let j = vm.plain();
    vm.expose("JSON", j);
    vm.tag(j, "JSON");
    vm.method(j, "parse", 2, |vm, a| {
        let s = vm.to_str(&a.get(0))?;
        let v = parse(vm, &s)?;
        let f = a.get(1);
        if !vm.callable(&f) {
            return Ok(v);
        }
        let root = vm.object();
        let k = Key::atom(a::EMPTY);
        vm.def(root, k, v, ALL);
        revive(vm, &f, root, k)
    });
    vm.method(j, "stringify", 3, |vm, a| {
        let mut w = Writer { out: Joiner::default(), replacer: Value::Undefined, allow: None, gap: JsStr::empty(), stack: Vec::new() };
        let r = a.get(1);
        if vm.callable(&r) {
            w.replacer = r;
        } else if vm.is_array(&r)?
            && let Value::Obj(o) = r
        {
            let mut keys = Vec::new();
            for i in 0..vm.length_of(o)? {
                let v = vm.at(o, i)?;
                let ok = match &v {
                    Value::Str(_) | Value::Num(_) => true,
                    Value::Obj(o) => matches!(vm.heap.get(*o).kind, Kind::Wrap(Value::Str(_) | Value::Num(_))),
                    _ => false,
                };
                if ok {
                    let s = vm.to_str(&v)?;
                    let k = vm.key_str(&s);
                    if !keys.contains(&k) {
                        keys.push(k);
                    }
                }
            }
            w.allow = Some(keys);
        }
        let mut sp = a.get(2);
        if let Value::Obj(o) = sp
            && let Kind::Wrap(x) = &vm.heap.get(o).kind
        {
            sp = match x {
                Value::Num(_) => Value::Num(vm.to_num(&sp)?),
                Value::Str(_) => vm.to_str(&sp)?.into(),
                _ => sp,
            };
        }
        w.gap = match sp {
            Value::Num(_) => {
                let n = vm.to_integer(&sp)?.clamp(0.0, 10.0) as usize;
                JsStr::latin1(alloc::vec![32; n])
            }
            Value::Str(s) => s.slice(0, s.len().min(10)),
            _ => JsStr::empty(),
        };
        if w.value(vm, None, Key::atom(a::EMPTY), a.get(0))? { Ok(w.out.finish(vm).into()) } else { Ok(Value::Undefined) }
    });
}

fn revive(vm: &mut Vm, f: &Value, holder: Obj, k: Key) -> Res<Value> {
    let v = vm.get(holder, k)?;
    if let Value::Obj(o) = v {
        let keys = if vm.is_array(&v)? { (0..vm.length_of(o)?).map(|i| vm.key_at(i)).collect() } else { vm.enumerable_keys(o)? };
        for k in keys {
            let r = vm.nested(|vm| revive(vm, f, o, k))?;
            if r.is_undefined() {
                vm.delete(o, k)?;
            } else {
                vm.define(o, k, Desc::data(r, ALL))?;
            }
        }
    }
    let kv = vm.key_value(k);
    vm.call(f, holder.into(), &[kv, v])
}
