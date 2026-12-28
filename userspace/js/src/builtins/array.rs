//! Array: betik işlevi çağırmayan yöntemler (ötekiler `prelude.js`te).

use alloc::vec::Vec;

use crate::heap::*;
use crate::lexer::a;
use crate::object::Desc;
use crate::str::JsStr;
use crate::vm::*;

const MAX: usize = 9007199254740991;

impl Vm {
    pub fn key_at(&mut self, i: usize) -> Key {
        if i <= MAX_INT_KEY as usize {
            return Key::int(i as u32);
        }
        let s = crate::num::to_js(i as f64);
        self.key_str(&s)
    }

    pub fn at(&mut self, o: Obj, i: usize) -> Res<Value> {
        if let Kind::Array(ar) = &self.heap.get(o).kind
            && let Some(v) = ar.dense.get(i)
            && !matches!(v, Value::Hole)
        {
            return Ok(v.clone());
        }
        let k = self.key_at(i);
        self.get(o, k)
    }

    /// Varsa öğe (boşluklar `None`)
    fn some_at(&mut self, o: Obj, i: usize) -> Res<Option<Value>> {
        if let Kind::Array(ar) = &self.heap.get(o).kind
            && let Some(v) = ar.dense.get(i)
            && !matches!(v, Value::Hole)
        {
            return Ok(Some(v.clone()));
        }
        let k = self.key_at(i);
        if self.has(o, k)? { self.get(o, k).map(Some) } else { Ok(None) }
    }

    pub fn put_at(&mut self, o: Obj, i: usize, v: Value) -> Res<()> {
        let k = self.key_at(i);
        self.put(o, k, v)
    }

    pub fn put_len(&mut self, o: Obj, n: usize) -> Res<()> {
        self.put(o, Key::atom(a::LENGTH), n.into())
    }

    /// Kendi veri özelliği kurar; olmazsa hata
    pub fn create_at(&mut self, o: Obj, i: usize, v: Value) -> Res<()> {
        let k = self.key_at(i);
        if self.define(o, k, Desc::data(v, ALL))? { Ok(()) } else { Err(self.type_error("cannot define array element")) }
    }

    fn delete_at(&mut self, o: Obj, i: usize) -> Res<()> {
        let k = self.key_at(i);
        if self.delete(o, k)? { Ok(()) } else { Err(self.type_error("cannot delete array element")) }
    }

    /// Boşluksuz sıradan dizinin öğeleri
    pub fn dense(&mut self, o: Obj) -> Option<&mut Vec<Value>> {
        let ob = self.heap.get_mut(o);
        let ext = ob.extensible;
        match &mut ob.kind {
            Kind::Array(ar) if ext && !ar.slow && !ar.len_locked && ar.dense.len() == ar.len as usize && !ar.dense.iter().any(|v| matches!(v, Value::Hole)) => Some(&mut ar.dense),
            _ => None,
        }
    }

    fn sync(&mut self, o: Obj) {
        if let Kind::Array(ar) = &mut self.heap.get_mut(o).kind {
            ar.len = ar.dense.len() as u32;
        }
    }

    /// Aynı türden yeni dizi (`Symbol.species`)
    pub fn species(&mut self, o: Obj, n: usize) -> Res<Obj> {
        let mut c = Value::Undefined;
        if self.is_array(&o.into())? {
            c = self.get(o, Key::atom(a::CONSTRUCTOR))?;
            if let Value::Obj(f) = c {
                c = if f == self.p.array_ctor && self.plain_species(f) { Value::Undefined } else { self.get(f, Key::sym(SYM_SPECIES))? };
                if matches!(c, Value::Null) {
                    c = Value::Undefined;
                }
            }
        }
        if c.is_undefined() {
            if n > u32::MAX as usize {
                return Err(self.range_error("invalid array length"));
            }
            let r = self.array(Vec::new());
            if let Kind::Array(ar) = &mut self.heap.get_mut(r).kind {
                ar.len = n as u32;
            }
            return Ok(r);
        }
        let r = self.construct(&c, &[n.into()], None)?;
        self.need_obj(&r, "species result")
    }

    fn plain_species(&self, f: Obj) -> bool {
        self.heap.get(f).props.get(Key::sym(SYM_SPECIES)).is_some_and(|e| matches!(e.value, Value::Pair(..)))
    }

    /// Yeni kurulmuş sıradan dizi: doğrudan doldurulabilir
    fn fresh_array(&self, r: Obj) -> bool {
        matches!(&self.heap.get(r).kind, Kind::Array(ar) if ar.dense.is_empty() && !ar.slow) && self.heap.get(r).proto == Some(self.p.array) && self.heap.get(r).props.is_empty()
    }

    fn fill_fresh(&mut self, r: Obj, v: Vec<Value>) {
        self.heap.fresh += v.len() * 16;
        if let Kind::Array(ar) = &mut self.heap.get_mut(r).kind {
            ar.len = v.len() as u32;
            ar.dense = v;
        }
    }
}

/// Gezginin sıradaki değeri
pub fn walk(vm: &mut Vm, w: Obj) -> Res<Option<Value>> {
    let Kind::Walker(src, i, kind) = vm.heap.get(w).kind else {
        return Err(vm.type_error("not an iterator"));
    };
    let Some(src) = src else { return Ok(None) };
    let (next, item) = match &vm.heap.get(src).kind {
        Kind::Map(t) | Kind::Set(t) => match t.after(i) {
            Some((n, (k, v))) => (n, Some((k.clone(), v.clone()))),
            None => (0, None),
        },
        k => {
            let n = match k {
                Kind::Typed { .. } => super::binary::live_len(vm, src)?,
                _ => vm.length_of(src)?,
            };
            if i < n {
                let v = if kind == WalkKind::Keys { Value::Undefined } else { vm.at(src, i)? };
                (i + 1, Some((i.into(), v)))
            } else {
                (0, None)
            }
        }
    };
    let set = matches!(vm.heap.get(src).kind, Kind::Set(_));
    let Kind::Walker(s, at, _) = &mut vm.heap.get_mut(w).kind else {
        return Ok(None);
    };
    *at = next;
    let Some((k, v)) = item else {
        *s = None;
        return Ok(None);
    };
    let v = if set { k.clone() } else { v };
    Ok(Some(match kind {
        WalkKind::Keys => k,
        WalkKind::Values => v,
        WalkKind::Entries => vm.array(Vec::from([k, v])).into(),
    }))
}

pub fn walker(vm: &mut Vm, proto: Obj, src: Obj, k: WalkKind) -> Value {
    vm.add(proto, Kind::Walker(Some(src), 0, k)).into()
}

fn list(vm: &mut Vm, a: &Args) -> Res<(Obj, usize)> {
    let o = vm.to_object(&a.this)?;
    let n = vm.length_of(o)?;
    Ok((o, n))
}

pub fn install(vm: &mut Vm, n: Obj) {
    let p = vm.array(Vec::new());
    vm.heap.get_mut(p).proto = Some(vm.p.object);
    vm.p.array = p;
    let c = vm.class("Array", 1, p, |vm, a| {
        let nt = if a.is_new() { a.new_target.clone() } else { a.func.into() };
        let proto = vm.proto_from(&nt, vm.p.array)?;
        let o = vm.array(Vec::new());
        vm.heap.get_mut(o).proto = Some(proto);
        if let [Value::Num(x)] = a.args[..] {
            if x != x as u32 as f64 {
                return Err(vm.range_error("invalid array length"));
            }
            if let Kind::Array(ar) = &mut vm.heap.get_mut(o).kind {
                ar.len = x as u32;
            }
        } else {
            vm.fill_fresh(o, a.args.clone());
        }
        Ok(o.into())
    });
    vm.p.array_ctor = c;
    vm.getter(c, "@@species", |_, a| Ok(a.this.clone()));
    vm.method(c, "isArray", 1, |vm, a| Ok(vm.is_array(&a.get(0))?.into()));

    vm.method(p, "at", 1, |vm, a| {
        let (o, n) = list(vm, a)?;
        let i = vm.to_integer(&a.get(0))?;
        let i = if i < 0.0 { i + n as f64 } else { i };
        if i < 0.0 || i >= n as f64 { Ok(Value::Undefined) } else { vm.at(o, i as usize) }
    });
    vm.method(p, "push", 1, |vm, a| {
        if let Value::Obj(o) = a.this
            && let Kind::Array(ar) = &mut vm.heap.get_mut(o).kind
            && !ar.slow
            && !ar.len_locked
            && ar.dense.len() == ar.len as usize
            && ar.len as usize + a.args.len() < MAX_INT_KEY as usize
            && vm.heap.get(o).extensible
        {
            vm.heap.fresh += a.args.len() * 16;
            if let Kind::Array(ar) = &mut vm.heap.get_mut(o).kind {
                ar.dense.extend(a.args.iter().cloned());
                ar.len = ar.dense.len() as u32;
                return Ok(ar.dense.len().into());
            }
        }
        let (o, n) = list(vm, a)?;
        if n + a.args.len() > MAX {
            return Err(vm.type_error("array is too long"));
        }
        for (i, v) in a.args.iter().enumerate() {
            vm.put_at(o, n + i, v.clone())?;
        }
        vm.put_len(o, n + a.args.len())?;
        Ok((n + a.args.len()).into())
    });
    vm.method(p, "pop", 0, |vm, a| {
        let (o, n) = list(vm, a)?;
        if n == 0 {
            vm.put_len(o, 0)?;
            return Ok(Value::Undefined);
        }
        if let Kind::Array(ar) = &mut vm.heap.get_mut(o).kind
            && !ar.slow
            && !ar.len_locked
            && ar.dense.len() == n
            && !matches!(ar.dense[n - 1], Value::Hole)
        {
            ar.len -= 1;
            return Ok(ar.dense.pop().unwrap_or_default());
        }
        let v = vm.at(o, n - 1)?;
        vm.delete_at(o, n - 1)?;
        vm.put_len(o, n - 1)?;
        Ok(v)
    });
    vm.method(p, "shift", 0, |vm, a| {
        let (o, n) = list(vm, a)?;
        if n == 0 {
            vm.put_len(o, 0)?;
            return Ok(Value::Undefined);
        }
        if let Some(d) = vm.dense(o) {
            let v = d.remove(0);
            vm.sync(o);
            return Ok(v);
        }
        let v = vm.at(o, 0)?;
        for i in 1..n {
            vm.spend()?;
            match vm.some_at(o, i)? {
                Some(x) => vm.put_at(o, i - 1, x)?,
                None => vm.delete_at(o, i - 1)?,
            }
        }
        vm.delete_at(o, n - 1)?;
        vm.put_len(o, n - 1)?;
        Ok(v)
    });
    vm.method(p, "unshift", 1, |vm, a| {
        let (o, n) = list(vm, a)?;
        let c = a.args.len();
        if let Some(d) = vm.dense(o) {
            d.splice(0..0, a.args.iter().cloned());
            vm.sync(o);
            vm.heap.fresh += c * 16;
            return Ok((n + c).into());
        }
        if c > 0 {
            if n + c > MAX {
                return Err(vm.type_error("array is too long"));
            }
            for i in (0..n).rev() {
                vm.spend()?;
                match vm.some_at(o, i)? {
                    Some(x) => vm.put_at(o, i + c, x)?,
                    None => vm.delete_at(o, i + c)?,
                }
            }
            for (i, v) in a.args.iter().enumerate() {
                vm.put_at(o, i, v.clone())?;
            }
        }
        vm.put_len(o, n + c)?;
        Ok((n + c).into())
    });
    vm.method(p, "slice", 2, |vm, a| {
        let (o, n) = list(vm, a)?;
        let s = vm.to_relative(&a.get(0), n, 0)?;
        let e = vm.to_relative(&a.get(1), n, n)?.max(s);
        let r = vm.species(o, e - s)?;
        if vm.fresh_array(r)
            && let Some(d) = vm.dense(o)
            && let Some(v) = d.get(s..e)
        {
            let v = v.to_vec();
            vm.fill_fresh(r, v);
            return Ok(r.into());
        }
        for i in s..e {
            vm.spend()?;
            if let Some(v) = vm.some_at(o, i)? {
                vm.create_at(r, i - s, v)?;
            }
        }
        vm.put_len(r, e - s)?;
        Ok(r.into())
    });
    vm.method(p, "splice", 2, |vm, a| {
        let (o, n) = list(vm, a)?;
        let s = vm.to_relative(&a.get(0), n, 0)?;
        let del = match a.args.len() {
            0 => 0,
            1 => n - s,
            _ => vm.to_integer(&a.get(1))?.clamp(0.0, (n - s) as f64) as usize,
        };
        let add = a.args.get(2..).unwrap_or_default();
        if n + add.len() - del > MAX {
            return Err(vm.type_error("array is too long"));
        }
        let r = vm.species(o, del)?;
        if vm.fresh_array(r)
            && let Some(d) = vm.dense(o)
            && d.len() == n
        {
            let gone: Vec<Value> = d.splice(s..s + del, add.iter().cloned()).collect();
            vm.sync(o);
            vm.fill_fresh(r, gone);
            vm.heap.fresh += add.len() * 16;
            return Ok(r.into());
        }
        for i in 0..del {
            vm.spend()?;
            if let Some(v) = vm.some_at(o, s + i)? {
                vm.create_at(r, i, v)?;
            }
        }
        vm.put_len(r, del)?;
        let mv = |vm: &mut Vm, i: usize| -> Res<()> {
            vm.spend()?;
            match vm.some_at(o, i + del)? {
                Some(x) => vm.put_at(o, i + add.len(), x),
                None => vm.delete_at(o, i + add.len()),
            }
        };
        if add.len() < del {
            for i in s..n - del {
                mv(vm, i)?;
            }
            for i in (n - del + add.len()..n).rev() {
                vm.spend()?;
                vm.delete_at(o, i)?;
            }
        } else if add.len() > del {
            for i in (s..n - del).rev() {
                mv(vm, i)?;
            }
        }
        for (i, v) in add.iter().enumerate() {
            vm.put_at(o, s + i, v.clone())?;
        }
        vm.put_len(o, n - del + add.len())?;
        Ok(r.into())
    });
    vm.method(p, "concat", 1, |vm, a| {
        let o = vm.to_object(&a.this)?;
        let r = vm.species(o, 0)?;
        let fast = vm.fresh_array(r);
        let mut out: Vec<Value> = Vec::new();
        let mut n = 0;
        for v in core::iter::once(&Value::Obj(o)).chain(&a.args) {
            let spread = match v {
                Value::Obj(x) => {
                    let s = vm.get(*x, Key::sym(11))?;
                    if s.is_undefined() { vm.is_array(v)? } else { s.truthy() }
                }
                _ => false,
            };
            if let (true, Value::Obj(x)) = (spread, v) {
                if fast
                    && out.len() == n
                    && let Some(d) = vm.dense(*x)
                {
                    out.extend(d.iter().cloned());
                    n = out.len();
                    continue;
                }
                let len = vm.length_of(*x)?;
                if n + len > MAX {
                    return Err(vm.type_error("array is too long"));
                }
                if fast && len < 1 << 20 {
                    for i in 0..len {
                        out.push(vm.some_at(*x, i)?.unwrap_or(Value::Hole));
                    }
                } else {
                    for i in 0..len {
                        vm.spend()?;
                        if let Some(e) = vm.some_at(*x, i)? {
                            vm.create_at(r, n + i, e)?;
                        }
                    }
                }
                n += len;
            } else {
                if fast {
                    out.push(v.clone())
                } else {
                    vm.create_at(r, n, v.clone())?
                }
                n += 1;
            }
        }
        if fast && out.len() == n {
            vm.fill_fresh(r, out);
            return Ok(r.into());
        }
        for (i, v) in out.into_iter().enumerate() {
            if !matches!(v, Value::Hole) {
                vm.create_at(r, i, v)?;
            }
        }
        vm.put_len(r, n)?;
        Ok(r.into())
    });
    vm.method(p, "join", 1, |vm, a| {
        let (o, n) = list(vm, a)?;
        let sep = if a.get(0).is_undefined() { ",".into() } else { vm.to_str(&a.get(0))? };
        join(vm, o, n, &sep)
    });
    vm.method(p, "reverse", 0, |vm, a| {
        let (o, n) = list(vm, a)?;
        if let Some(d) = vm.dense(o) {
            d.reverse();
            return Ok(o.into());
        }
        for i in 0..n / 2 {
            vm.spend()?;
            let j = n - 1 - i;
            let x = vm.some_at(o, i)?;
            let y = vm.some_at(o, j)?;
            match y {
                Some(y) => vm.put_at(o, i, y)?,
                None if x.is_some() => vm.delete_at(o, i)?,
                None => {}
            }
            match x {
                Some(x) => vm.put_at(o, j, x)?,
                None => {
                    let k = vm.key_at(j);
                    if vm.has(o, k)? {
                        vm.delete_at(o, j)?;
                    }
                }
            }
        }
        Ok(o.into())
    });
    vm.method(p, "indexOf", 1, |vm, a| {
        let (o, n) = list(vm, a)?;
        if n == 0 {
            return Ok(Value::Num(-1.0));
        }
        let s = vm.to_relative(&a.get(1), n, 0)?;
        let v = a.get(0);
        if let Some(d) = vm.dense(o) {
            return Ok(d.get(s..).and_then(|d| d.iter().position(|x| x.strict_eq(&v))).map_or(Value::Num(-1.0), |i| (i + s).into()));
        }
        for i in s..n {
            vm.spend()?;
            if vm.some_at(o, i)?.is_some_and(|x| x.strict_eq(&v)) {
                return Ok(i.into());
            }
        }
        Ok(Value::Num(-1.0))
    });
    vm.method(p, "lastIndexOf", 1, |vm, a| {
        let (o, n) = list(vm, a)?;
        if n == 0 {
            return Ok(Value::Num(-1.0));
        }
        let s = if a.args.len() > 1 { vm.to_integer(&a.get(1))? } else { n as f64 - 1.0 };
        let s = if s < 0.0 { n as f64 + s } else { s.min(n as f64 - 1.0) };
        if s < 0.0 {
            return Ok(Value::Num(-1.0));
        }
        let v = a.get(0);
        for i in (0..=s as usize).rev() {
            vm.spend()?;
            if vm.some_at(o, i)?.is_some_and(|x| x.strict_eq(&v)) {
                return Ok(i.into());
            }
        }
        Ok(Value::Num(-1.0))
    });
    vm.method(p, "includes", 1, |vm, a| {
        let (o, n) = list(vm, a)?;
        if n == 0 {
            return Ok(false.into());
        }
        let s = vm.to_relative(&a.get(1), n, 0)?;
        for i in s..n {
            vm.spend()?;
            if vm.at(o, i)?.same_value_zero(&a.get(0)) {
                return Ok(true.into());
            }
        }
        Ok(false.into())
    });
    vm.method(p, "fill", 1, |vm, a| {
        let (o, n) = list(vm, a)?;
        let s = vm.to_relative(&a.get(1), n, 0)?;
        let e = vm.to_relative(&a.get(2), n, n)?;
        // `new Array(n).fill(x)`: bütünüyle boş diziye doğrudan
        if s == 0 && e == n && n < 1 << 24 && vm.fresh_array(o) && vm.heap.get(o).extensible {
            vm.fill_fresh(o, alloc::vec![a.get(0); n]);
            return Ok(o.into());
        }
        for i in s..e {
            vm.spend()?;
            vm.put_at(o, i, a.get(0))?;
        }
        Ok(o.into())
    });
    vm.method(p, "copyWithin", 2, |vm, a| {
        let (o, n) = list(vm, a)?;
        let to = vm.to_relative(&a.get(0), n, 0)?;
        let from = vm.to_relative(&a.get(1), n, 0)?;
        let end = vm.to_relative(&a.get(2), n, n)?;
        let c = end.saturating_sub(from).min(n - to);
        let back = from < to && to < from + c;
        for i in 0..c {
            vm.spend()?;
            let i = if back { c - 1 - i } else { i };
            match vm.some_at(o, from + i)? {
                Some(v) => vm.put_at(o, to + i, v)?,
                None => vm.delete_at(o, to + i)?,
            }
        }
        Ok(o.into())
    });
    vm.method(p, "toReversed", 0, |vm, a| {
        let (o, n) = list(vm, a)?;
        let mut v = copy(vm, o, n)?;
        v.reverse();
        Ok(vm.array(v).into())
    });
    vm.method(p, "with", 2, |vm, a| {
        let (o, n) = list(vm, a)?;
        let i = vm.to_integer(&a.get(0))?;
        let i = if i < 0.0 { i + n as f64 } else { i };
        if i < 0.0 || i >= n as f64 {
            return Err(vm.range_error("index out of range"));
        }
        let mut v = copy(vm, o, n)?;
        v[i as usize] = a.get(1);
        Ok(vm.array(v).into())
    });
    vm.method(p, "toSpliced", 2, |vm, a| {
        let (o, n) = list(vm, a)?;
        let s = vm.to_relative(&a.get(0), n, 0)?;
        let del = match a.args.len() {
            0 => 0,
            1 => n - s,
            _ => vm.to_integer(&a.get(1))?.clamp(0.0, (n - s) as f64) as usize,
        };
        let add = a.args.get(2..).unwrap_or_default();
        let len = n + add.len() - del;
        if len > MAX {
            return Err(vm.type_error("array is too long"));
        }
        if len > u32::MAX as usize {
            return Err(vm.range_error("invalid array length"));
        }
        let mut v = Vec::new();
        for i in 0..s {
            v.push(vm.at(o, i)?);
        }
        v.extend(add.iter().cloned());
        for i in s + del..n {
            v.push(vm.at(o, i)?);
        }
        Ok(vm.array(v).into())
    });

    let it = vm.add(vm.p.iterator, Kind::Plain);
    vm.p.array_iterator = it;
    vm.tag(it, "Array Iterator");
    vm.p.array_next = vm.method(it, "next", 0, |vm, a| {
        let o = vm.need_obj(&a.this, "Array Iterator")?;
        if !matches!(vm.heap.get(o).kind, Kind::Walker(..)) || !vm.heap.get(o).proto.is_some_and(|p| p != vm.p.map_iterator && p != vm.p.set_iterator) {
            return Err(vm.type_error("not an Array Iterator"));
        }
        let v = walk(vm, o)?;
        let done = v.is_none();
        Ok(vm.iter_result(v.unwrap_or_default(), done))
    });
    vm.p.array_values = vm.method(p, "values", 0, |vm, a| {
        let o = vm.to_object(&a.this)?;
        Ok(walker(vm, vm.p.array_iterator, o, WalkKind::Values))
    });
    vm.def(p, Key::sym(SYM_ITERATOR), vm.p.array_values.into(), HIDDEN);
    vm.method(p, "keys", 0, |vm, a| {
        let o = vm.to_object(&a.this)?;
        Ok(walker(vm, vm.p.array_iterator, o, WalkKind::Keys))
    });
    vm.method(p, "entries", 0, |vm, a| {
        let o = vm.to_object(&a.this)?;
        Ok(walker(vm, vm.p.array_iterator, o, WalkKind::Entries))
    });

    // ── prelude.js'in kullandıkları ──
    let call = vm.native_fn("call", 2, false, Value::Pair(0, 0), |_, _| Ok(Value::Undefined));
    vm.def_name(n, "call", call);
    vm.method(n, "species", 2, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let n = vm.to_length(&a.get(1))?;
        vm.species(o, n).map(Value::Obj)
    });
    vm.method(n, "define", 3, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let k = vm.key(&a.get(1))?;
        if vm.define(o, k, Desc::data(a.get(2), ALL))? { Ok(Value::Undefined) } else { Err(vm.type_error("cannot define property")) }
    });
    vm.method(n, "object", 1, |vm, a| vm.to_object(&a.get(0)).map(Value::Obj));
    vm.method(n, "length", 1, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        Ok(vm.length_of(o)?.into())
    });
    vm.method(n, "toLength", 1, |vm, a| Ok(vm.to_length(&a.get(0))?.into()));
    vm.method(n, "toInteger", 1, |vm, a| Ok(vm.to_integer(&a.get(0))?.into()));
    vm.method(n, "toString", 1, |vm, a| vm.to_str(&a.get(0)).map(Value::Str));
    vm.method(n, "callable", 1, |vm, a| {
        if vm.callable(&a.get(0)) {
            return Ok(a.get(0));
        }
        let m = alloc::format!("{} is not a function", vm.type_of(&a.get(0)));
        Err(vm.type_error(&m))
    });
    vm.method(n, "isCallable", 1, |vm, a| Ok(vm.callable(&a.get(0)).into()));
    vm.method(n, "has", 2, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let k = vm.key(&a.get(1))?;
        Ok(vm.has(o, k)?.into())
    });
    // Yalnızca sayı ve dize karşılaştırması: sıralamanın işlevsiz hali
    vm.method(n, "sortPlain", 1, |vm, a| {
        let l = vm.list_from(&a.get(0))?;
        let mut keys = Vec::with_capacity(l.len());
        for v in l {
            keys.push((vm.to_str(&v)?, v));
        }
        keys.sort_by(|x, y| x.0.cmp(&y.0));
        Ok(vm.array(keys.into_iter().map(|x| x.1).collect()).into())
    });
    // Var olan öğeler (boşluklar atlanarak ya da tanımsız sayılarak)
    vm.method(n, "items", 2, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let n = vm.length_of(o)?;
        let mut out = Vec::new();
        for i in 0..n {
            vm.spend()?;
            if a.get(1).truthy() {
                out.push(vm.at(o, i)?);
            } else if let Some(v) = vm.some_at(o, i)? {
                out.push(v);
            }
        }
        Ok(vm.array(out).into())
    });
    // Sıralanmış öğeleri yerine yazar; artan yerler silinir
    vm.method(n, "store", 3, |vm, a| {
        let (Value::Obj(o), Value::Obj(l)) = (a.get(0), a.get(1)) else {
            return Ok(Value::Undefined);
        };
        let n = vm.to_length(&a.get(2))?;
        let v = vm.list_from(&l.into())?;
        let c = v.len();
        if vm.dense(o).is_some_and(|d| d.len() == c) {
            if let Some(d) = vm.dense(o) {
                *d = v;
            }
            return Ok(o.into());
        }
        for (i, v) in v.into_iter().enumerate() {
            vm.put_at(o, i, v)?;
        }
        for i in c..n {
            vm.spend()?;
            let k = vm.key_at(i);
            if vm.has(o, k)? {
                vm.delete_at(o, i)?;
            }
        }
        Ok(o.into())
    });
}

fn copy(vm: &mut Vm, o: Obj, n: usize) -> Res<Vec<Value>> {
    if n > u32::MAX as usize {
        return Err(vm.range_error("invalid array length"));
    }
    let mut v = Vec::new();
    for i in 0..n {
        vm.spend()?;
        v.push(vm.at(o, i)?);
    }
    Ok(v)
}

/// Birleştirilmekte olan diziler: kendini içeren dizi boş görünür
fn join(vm: &mut Vm, o: Obj, n: usize, sep: &JsStr) -> Res<Value> {
    if vm.joining.contains(&o) {
        return Ok("".into());
    }
    vm.joining.push(o);
    let r = vm.nested(|vm| {
        let mut out = Joiner::default();
        for i in 0..n {
            vm.spend()?;
            if i > 0 {
                out.push(sep);
            }
            let v = vm.at(o, i)?;
            if !v.is_nullish() {
                let s = vm.to_str(&v)?;
                out.push(&s);
            }
            if out.len() > 1 << 28 {
                return Err(vm.range_error("invalid string length"));
            }
        }
        Ok(out.finish(vm))
    });
    vm.joining.pop();
    r.map(Value::Str)
}

/// Metin parçalarını kopyalayarak biriktirir.
#[derive(Default)]
pub struct Joiner {
    latin: Vec<u8>,
    wide: Vec<u16>,
}

impl Joiner {
    pub fn len(&self) -> usize {
        self.latin.len() + self.wide.len()
    }

    pub fn truncate(&mut self, n: usize) {
        self.latin.truncate(n);
        self.wide.truncate(n);
    }

    pub fn push(&mut self, s: &JsStr) {
        self.push_view(s.view());
    }

    pub fn push_view(&mut self, v: crate::str::View) {
        match v {
            crate::str::View::L(b) if self.wide.is_empty() => self.latin.extend_from_slice(b),
            v => {
                self.widen();
                self.wide.extend(v.iter());
            }
        }
    }

    fn widen(&mut self) {
        if !self.latin.is_empty() {
            self.wide = core::mem::take(&mut self.latin).into_iter().map(u16::from).collect();
        }
    }

    pub fn unit(&mut self, c: u16) {
        if c < 256 && self.wide.is_empty() {
            self.latin.push(c as u8);
        } else {
            self.widen();
            self.wide.push(c);
        }
    }

    pub fn text(&mut self, s: &str) {
        if s.is_ascii() && self.wide.is_empty() {
            self.latin.extend_from_slice(s.as_bytes());
        } else {
            s.encode_utf16().for_each(|c| self.unit(c));
        }
    }

    pub fn finish(self, vm: &mut Vm) -> JsStr {
        vm.heap.fresh += self.latin.len() + self.wide.len() * 2;
        self.into_str()
    }

    pub fn into_str(self) -> JsStr {
        if self.wide.is_empty() { JsStr::latin1(self.latin) } else { JsStr::units(self.wide) }
    }
}
