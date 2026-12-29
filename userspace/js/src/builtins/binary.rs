//! ArrayBuffer, türlü diziler ve DataView.

use alloc::vec::Vec;

use super::array::walker;
use crate::heap::*;
use crate::vm::*;

struct Of {
    buf: Obj,
    off: usize,
    len: usize,
    elem: Elem,
}

fn typed(vm: &mut Vm, v: &Value) -> Res<(Obj, Of)> {
    if let Value::Obj(o) = v
        && let Kind::Typed { buf, off, len, elem } = vm.heap.get(*o).kind
    {
        return Ok((*o, Of { buf, off, len, elem }));
    }
    Err(vm.type_error("not a typed array"))
}

pub fn live_len(vm: &mut Vm, o: Obj) -> Res<usize> {
    Ok(typed(vm, &o.into())?.1.len)
}

fn bytes(vm: &Vm, b: Obj) -> &[u8] {
    match &vm.heap.get(b).kind {
        Kind::Buffer(b) => b,
        _ => &[],
    }
}

/// Dizi sınırları (`ToIndex`)
fn to_index(vm: &mut Vm, v: &Value) -> Res<usize> {
    let x = vm.to_integer(v)?;
    if !(0.0..=9007199254740991.0).contains(&x) {
        return Err(vm.range_error("invalid index or length"));
    }
    Ok(x as usize)
}

impl Vm {
    pub fn buffer(&mut self, b: Vec<u8>) -> Obj {
        self.heap.fresh += b.len();
        self.add(self.p.buffer, Kind::Buffer(b))
    }

    fn zeroed(&mut self, n: usize) -> Res<Obj> {
        if n > 1 << 28 {
            return Err(self.range_error("array buffer allocation failed"));
        }
        Ok(self.buffer(alloc::vec![0; n]))
    }

    pub fn typed(&mut self, elem: Elem, b: Vec<u8>) -> Obj {
        let len = b.len() / elem.size();
        let buf = self.buffer(b);
        let i = Elem::EACH.iter().position(|e| e.0 == elem).unwrap_or(1);
        self.add(self.typed_protos[i], Kind::Typed { buf, off: 0, len, elem })
    }

    /// Tampon ya da görünümün baytları
    pub fn bytes_of(&self, v: &Value) -> Option<&[u8]> {
        let (b, s, e) = match self.heap.get(v.obj()?).kind {
            Kind::Buffer(ref b) => return Some(b),
            Kind::Typed { buf, off, len, elem } => (buf, off, off + len * elem.size()),
            Kind::View { buf, off, len } => (buf, off, off + len),
            _ => return None,
        };
        bytes(self, b).get(s..e)
    }
}

fn make_typed(vm: &mut Vm, a: &Args, i: usize) -> Res<Value> {
    let (elem, name) = Elem::EACH[i];
    vm.need_new(a, name)?;
    let size = elem.size();
    let first = a.get(0);
    let proto = vm.proto_from(&a.new_target, vm.typed_protos[i])?;
    let (buf, off, len) = match first {
        Value::Obj(o) => match &vm.heap.get(o).kind {
            Kind::Buffer(_) => {
                let off = to_index(vm, &a.get(1))?;
                if off % size != 0 {
                    return Err(vm.range_error("start offset must be a multiple of the element size"));
                }
                let given = if a.get(2).is_undefined() { None } else { Some(to_index(vm, &a.get(2))?) };
                let total = bytes(vm, o).len();
                let len = match given {
                    Some(n) => n,
                    None if total % size != 0 => {
                        return Err(vm.range_error("byte length must be a multiple of the element size"));
                    }
                    None => total.saturating_sub(off) / size,
                };
                if off > total || off + len * size > total {
                    return Err(vm.range_error("invalid typed array length"));
                }
                (o, off, len)
            }
            &Kind::Typed { buf, off, len, elem: from } => {
                let src = bytes(vm, buf)[off..off + len * from.size()].to_vec();
                let mut out = alloc::vec![0; len * size];
                for i in 0..len {
                    elem.write(&mut out[i * size..], from.read(&src[i * from.size()..]));
                }
                (vm.buffer(out), 0, len)
            }
            _ => {
                let f = vm.method_of(&first, Key::sym(SYM_ITERATOR))?;
                let list = if f.is_some() {
                    vm.collect_iter(&first)?
                } else {
                    let n = vm.length_of(o)?;
                    if n > 1 << 28 {
                        return Err(vm.range_error("invalid typed array length"));
                    }
                    let mut v = Vec::new();
                    for i in 0..n {
                        v.push(vm.at(o, i)?);
                    }
                    v
                };
                let mut out = alloc::vec![0; list.len() * size];
                for (i, v) in list.iter().enumerate() {
                    let x = vm.to_num(v)?;
                    elem.write(&mut out[i * size..], x);
                }
                (vm.buffer(out), 0, list.len())
            }
        },
        v => {
            let n = to_index(vm, &v)?;
            (vm.zeroed(n.saturating_mul(size))?, 0, n)
        }
    };
    Ok(vm.add(proto, Kind::Typed { buf, off, len, elem }).into())
}

pub fn install(vm: &mut Vm, n: Obj) {
    let p = vm.plain();
    vm.p.buffer = p;
    let c = vm.class("ArrayBuffer", 1, p, |vm, a| {
        vm.need_new(a, "ArrayBuffer")?;
        let n = to_index(vm, &a.get(0))?;
        let p = vm.proto_from(&a.new_target, vm.p.buffer)?;
        let o = vm.zeroed(n)?;
        vm.heap.get_mut(o).proto = Some(p);
        Ok(o.into())
    });
    vm.tag(p, "ArrayBuffer");
    vm.getter(c, "@@species", |_, a| Ok(a.this.clone()));
    vm.method(c, "isView", 1, |vm, a| Ok(a.get(0).obj().is_some_and(|o| matches!(vm.heap.get(o).kind, Kind::Typed { .. } | Kind::View { .. })).into()));
    fn this_buf(vm: &mut Vm, a: &Args) -> Res<Obj> {
        a.this.obj().filter(|&o| matches!(vm.heap.get(o).kind, Kind::Buffer(_))).ok_or_else(|| vm.type_error("not an ArrayBuffer"))
    }
    vm.getter(p, "byteLength", |vm, a| {
        let b = this_buf(vm, a)?;
        Ok(bytes(vm, b).len().into())
    });
    vm.getter(p, "maxByteLength", |vm, a| {
        let b = this_buf(vm, a)?;
        Ok(bytes(vm, b).len().into())
    });
    vm.getter(p, "resizable", |vm, a| {
        this_buf(vm, a)?;
        Ok(false.into())
    });
    vm.method(p, "transfer", 0, |vm, a| {
        let b = this_buf(vm, a)?;
        let n = if a.get(0).is_undefined() { bytes(vm, b).len() } else { to_index(vm, &a.get(0))? };
        if n > 1 << 28 {
            return Err(vm.range_error("array buffer allocation failed"));
        }
        let mut v = vm.heap.detach(b);
        v.resize(n, 0);
        Ok(vm.buffer(v).into())
    });
    vm.method(p, "slice", 2, |vm, a| {
        let b = this_buf(vm, a)?;
        let n = bytes(vm, b).len();
        let s = vm.to_relative(&a.get(0), n, 0)?;
        let e = vm.to_relative(&a.get(1), n, n)?.max(s);
        // Dönüşümler sayfanın kodunu çalıştırıp tamponu boşaltmış olabilir
        let v = bytes(vm, b).get(s..e).unwrap_or_default().to_vec();
        let c = vm.get(b, Key::atom(crate::lexer::a::CONSTRUCTOR))?;
        let mut sp = Value::Undefined;
        if !c.is_undefined() {
            let o = vm.need_obj(&c, "constructor")?;
            sp = vm.get(o, Key::sym(SYM_SPECIES))?;
        }
        let k = vm.names.str("ArrayBuffer");
        let own = vm.own(vm.global, Key::atom(k)).map(|e| e.value).unwrap_or_default();
        if sp.is_nullish() || sp.strict_eq(&own) {
            return Ok(vm.buffer(v).into());
        }
        let r = vm.construct(&sp, &[(e - s).into()], None)?;
        match r.obj().filter(|&o| o != b).map(|o| &mut vm.heap.get_mut(o).kind) {
            Some(Kind::Buffer(d)) if d.len() >= v.len() => d[..v.len()].copy_from_slice(&v),
            _ => return Err(vm.type_error("invalid species result")),
        }
        Ok(r)
    });

    // ── %TypedArray% ──
    let tp = vm.plain();
    vm.p.typed = tp;
    let tc = vm.native_fn("TypedArray", 0, true, Value::Undefined, |vm, _| Err(vm.type_error("abstract class TypedArray cannot be constructed directly")));
    vm.constant(tc, "prototype", tp);
    vm.def(tp, Key::atom(crate::lexer::a::CONSTRUCTOR), tc.into(), HIDDEN);
    vm.def_name(n, "TypedArray", tc);
    vm.getter(tc, "@@species", |_, a| Ok(a.this.clone()));
    vm.getter(tp, "buffer", |vm, a| Ok(typed(vm, &a.this)?.1.buf.into()));
    vm.getter(tp, "byteLength", |vm, a| {
        let t = typed(vm, &a.this)?.1;
        Ok((t.len * t.elem.size()).into())
    });
    vm.getter(tp, "byteOffset", |vm, a| Ok(typed(vm, &a.this)?.1.off.into()));
    vm.getter(tp, "length", |vm, a| Ok(typed(vm, &a.this)?.1.len.into()));
    vm.getter(tp, "@@toStringTag", |vm, a| {
        Ok(match a.this.obj().map(|o| &vm.heap.get(o).kind) {
            Some(Kind::Typed { elem, .. }) => Elem::EACH.iter().find(|e| e.0 == *elem).map_or(Value::Undefined, |e| e.1.into()),
            _ => Value::Undefined,
        })
    });
    let list: [NativeFn; 9] = [
        |vm, a| make_typed(vm, a, 0),
        |vm, a| make_typed(vm, a, 1),
        |vm, a| make_typed(vm, a, 2),
        |vm, a| make_typed(vm, a, 3),
        |vm, a| make_typed(vm, a, 4),
        |vm, a| make_typed(vm, a, 5),
        |vm, a| make_typed(vm, a, 6),
        |vm, a| make_typed(vm, a, 7),
        |vm, a| make_typed(vm, a, 8),
    ];
    for (i, f) in list.into_iter().enumerate() {
        let (elem, name) = Elem::EACH[i];
        let p = vm.add(tp, Kind::Plain);
        vm.typed_protos.push(p);
        let c = vm.class(name, 3, p, f);
        vm.heap.get_mut(c).proto = Some(tc);
        vm.constant(c, "BYTES_PER_ELEMENT", elem.size());
        vm.constant(p, "BYTES_PER_ELEMENT", elem.size());
    }
    macro_rules! walkers {
        ($($n:literal $k:ident)*) => {
            $(vm.method(tp, $n, 0, |vm, a| {
                let (o, _) = typed(vm, &a.this)?;
                Ok(walker(vm, vm.p.array_iterator, o, WalkKind::$k))
            });)*
        };
    }
    walkers!("keys" Keys "entries" Entries "values" Values);
    let k = vm.named_key("values");
    if let Some(f) = vm.own(tp, k).and_then(|e| e.value.obj()) {
        vm.def_hidden(tp, "@@iterator", f);
    }
    vm.method(tp, "set", 1, |vm, a| {
        let (o, t) = typed(vm, &a.this)?;
        let at = vm.to_integer(&a.get(1))?;
        if at < 0.0 {
            return Err(vm.range_error("offset is out of bounds"));
        }
        let src = vm.to_object(&a.get(0))?;
        if let Kind::Typed { buf, off, len, elem } = vm.heap.get(src).kind {
            if len as f64 + at > t.len as f64 {
                return Err(vm.range_error("offset is out of bounds"));
            }
            let b = bytes(vm, buf)[off..off + len * elem.size()].to_vec();
            for i in 0..len {
                vm.typed_set(o, at as usize + i, elem.read(&b[i * elem.size()..]));
            }
            return Ok(Value::Undefined);
        }
        let n = vm.length_of(src)?;
        if n as f64 + at > t.len as f64 {
            return Err(vm.range_error("offset is out of bounds"));
        }
        for i in 0..n {
            let v = vm.at(src, i)?;
            let x = vm.to_num(&v)?;
            vm.typed_set(o, at as usize + i, x);
        }
        Ok(Value::Undefined)
    });
    vm.method(tp, "fill", 1, |vm, a| {
        let (o, t) = typed(vm, &a.this)?;
        let x = vm.to_num(&a.get(0))?;
        let s = vm.to_relative(&a.get(1), t.len, 0)?;
        let e = vm.to_relative(&a.get(2), t.len, t.len)?;
        for i in s..e {
            vm.typed_set(o, i, x);
        }
        Ok(o.into())
    });
    vm.method(tp, "copyWithin", 2, |vm, a| {
        let (o, t) = typed(vm, &a.this)?;
        let to = vm.to_relative(&a.get(0), t.len, 0)?;
        let s = vm.to_relative(&a.get(1), t.len, 0)?;
        let e = vm.to_relative(&a.get(2), t.len, t.len)?;
        let c = e.saturating_sub(s).min(t.len - to);
        let z = t.elem.size();
        if let Kind::Buffer(b) = &mut vm.heap.get_mut(t.buf).kind {
            if let Some(b) = b.get_mut(t.off..t.off + t.len * z) {
                b.copy_within(s * z..(s + c) * z, to * z);
            }
        }
        Ok(o.into())
    });
    vm.method(tp, "reverse", 0, |vm, a| {
        let (o, t) = typed(vm, &a.this)?;
        let z = t.elem.size();
        if let Kind::Buffer(b) = &mut vm.heap.get_mut(t.buf).kind {
            let v: Vec<u8> = b[t.off..t.off + t.len * z].chunks(z).rev().flatten().copied().collect();
            b[t.off..t.off + t.len * z].copy_from_slice(&v);
        }
        Ok(o.into())
    });
    // İşlevsiz sıralama: sayı düzeninde, NaN sonda, -0 önce
    vm.method(n, "sortTyped", 1, |vm, a| {
        let (o, t) = typed(vm, &a.get(0))?;
        let mut v: Vec<f64> = (0..t.len).filter_map(|i| if let Some(Value::Num(x)) = vm.typed_get(o, i) { Some(x) } else { None }).collect();
        v.sort_by(|x, y| match (x.is_nan(), y.is_nan()) {
            (false, false) => x.total_cmp(y),
            (x, y) => x.cmp(&y),
        });
        for (i, x) in v.into_iter().enumerate() {
            vm.typed_set(o, i, x);
        }
        Ok(o.into())
    });
    vm.method(n, "typed", 1, |vm, a| Ok(typed(vm, &a.get(0))?.1.len.into()));
    vm.method(n, "isTyped", 1, |vm, a| Ok(typed(vm, &a.get(0)).is_ok().into()));
    // Aynı öğe türünün yerleşik kurucusu
    vm.method(n, "typedName", 1, |vm, a| {
        let e = typed(vm, &a.get(0))?.1.elem;
        Ok(Elem::EACH.iter().find(|x| x.0 == e).map_or(Value::Undefined, |x| x.1.into()))
    });

    // ── DataView ──
    let p = vm.plain();
    vm.p.view = p;
    vm.class("DataView", 1, p, |vm, a| {
        vm.need_new(a, "DataView")?;
        let Some(buf) = a.get(0).obj().filter(|&o| matches!(vm.heap.get(o).kind, Kind::Buffer(_))) else {
            return Err(vm.type_error("first argument to DataView constructor must be an ArrayBuffer"));
        };
        let off = to_index(vm, &a.get(1))?;
        let n = bytes(vm, buf).len();
        if off > n {
            return Err(vm.range_error("start offset is outside the bounds of the buffer"));
        }
        let len = if a.get(2).is_undefined() { n - off } else { to_index(vm, &a.get(2))? };
        if off + len > n {
            return Err(vm.range_error("invalid DataView length"));
        }
        let p = vm.proto_from(&a.new_target, vm.p.view)?;
        Ok(vm.add(p, Kind::View { buf, off, len }).into())
    });
    vm.tag(p, "DataView");
    fn view(vm: &mut Vm, a: &Args) -> Res<(Obj, usize, usize)> {
        if let Value::Obj(o) = a.this
            && let Kind::View { buf, off, len } = vm.heap.get(o).kind
        {
            return Ok((buf, off, len));
        }
        Err(vm.type_error("not a DataView"))
    }
    vm.getter(p, "buffer", |vm, a| Ok(view(vm, a)?.0.into()));
    vm.getter(p, "byteOffset", |vm, a| Ok(view(vm, a)?.1.into()));
    vm.getter(p, "byteLength", |vm, a| Ok(view(vm, a)?.2.into()));
    fn read(vm: &mut Vm, a: &Args, e: Elem) -> Res<Value> {
        let (buf, off, len) = view(vm, a)?;
        let i = to_index(vm, &a.get(0))?;
        let n = e.size();
        if i.saturating_add(n) > len {
            return Err(vm.range_error("offset is outside the bounds of the DataView"));
        }
        let mut t = [0; 8];
        let Some(b) = bytes(vm, buf).get(off + i..off + i + n) else {
            return Err(vm.type_error("the ArrayBuffer is detached"));
        };
        t[..n].copy_from_slice(b);
        if !a.get(1).truthy() {
            t[..n].reverse();
        }
        Ok(Value::Num(e.read(&t)))
    }
    fn write(vm: &mut Vm, a: &Args, e: Elem) -> Res<Value> {
        let (buf, off, len) = view(vm, a)?;
        let i = to_index(vm, &a.get(0))?;
        let x = vm.to_num(&a.get(1))?;
        let n = e.size();
        if i.saturating_add(n) > len {
            return Err(vm.range_error("offset is outside the bounds of the DataView"));
        }
        let mut t = [0; 8];
        e.write(&mut t, x);
        if !a.get(2).truthy() {
            t[..n].reverse();
        }
        if let Kind::Buffer(b) = &mut vm.heap.get_mut(buf).kind {
            if let Some(b) = b.get_mut(off + i..off + i + n) {
                b.copy_from_slice(&t[..n]);
                return Ok(Value::Undefined);
            }
            return Err(vm.type_error("the ArrayBuffer is detached"));
        }
        Ok(Value::Undefined)
    }
    macro_rules! access {
        ($($n:literal $e:ident)*) => {
            $(vm.method(p, concat!("get", $n), 1, |vm, a| read(vm, a, Elem::$e));
            vm.method(p, concat!("set", $n), 2, |vm, a| write(vm, a, Elem::$e));)*
        };
    }
    access!("Int8" I8 "Uint8" U8 "Int16" I16 "Uint16" U16 "Int32" I32 "Uint32" U32 "Float32" F32 "Float64" F64);
}
