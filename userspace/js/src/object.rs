//! Nesnelerin iç yöntemleri: özellik okuma, yazma, tanımlama, silme ve
//! dizi, dize, türlü dizi, vekil gibi özel davranışlar.

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::compiler::Ctor;
use crate::heap::*;
use crate::lexer::a;
use crate::str::JsStr;
use crate::vm::{Res, Vm};

/// Özellik tanımı; verilmeyen alanlar `None`
#[derive(Default, Clone, Debug)]
pub struct Desc {
    pub value: Option<Value>,
    pub get: Option<Option<Obj>>,
    pub set: Option<Option<Obj>>,
    pub w: Option<bool>,
    pub e: Option<bool>,
    pub c: Option<bool>,
}

impl Desc {
    pub fn data(v: Value, flags: u8) -> Desc {
        Desc { value: Some(v), get: None, set: None, w: Some(flags & W != 0), e: Some(flags & EN != 0), c: Some(flags & C != 0) }
    }

    pub fn is_accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }

    pub fn is_data(&self) -> bool {
        self.value.is_some() || self.w.is_some()
    }

    fn of(e: &Entry) -> Desc {
        match e.accessor() {
            Some((g, s)) => Desc { value: None, get: Some(g), set: Some(s), w: None, e: Some(e.flags & EN != 0), c: Some(e.flags & C != 0) },
            None => Desc::data(e.value.clone(), e.flags),
        }
    }
}

/// Bundan büyük boşluk bırakan yazmalar seyrek saklanır.
const MAX_GAP: usize = 4096;

fn entry(key: Key, value: Value, flags: u8) -> Option<Entry> {
    Some(Entry { key, flags, value })
}

impl Vm {
    pub fn add(&mut self, proto: Obj, kind: Kind) -> Obj {
        self.heap.add(Object { proto: Some(proto), extensible: true, props: Props::default(), kind, lazy: false })
    }

    pub fn object(&mut self) -> Obj {
        self.add(self.p.object, Kind::Plain)
    }

    pub fn array(&mut self, v: Vec<Value>) -> Obj {
        self.heap.fresh += v.len() * 16;
        let len = v.len() as u32;
        self.add(self.p.array, Kind::Array(Box::new(Array { dense: v, len, len_locked: false, slow: false })))
    }

    pub fn key_int(&mut self, i: u32) -> Key {
        if i <= MAX_INT_KEY { Key::int(i) } else { Key::atom(self.names.str(&alloc::format!("{i}"))) }
    }

    pub fn key_str(&mut self, s: &JsStr) -> Key {
        if let Some(a) = s.atom() {
            return Key::atom(a);
        }
        match s.index() {
            Some(i) if i <= MAX_INT_KEY => Key::int(i),
            _ => Key::atom(self.names.add(s)),
        }
    }

    pub fn key(&mut self, v: &Value) -> Res<Key> {
        Ok(match v {
            Value::Num(x) if *x >= 0.0 && *x == *x as u32 as f64 && *x <= MAX_INT_KEY as f64 => Key::int(*x as u32),
            Value::Str(s) => self.key_str(s),
            Value::Sym(s) => Key::sym(*s),
            Value::Obj(_) => {
                let v = self.to_primitive(v, 1)?;
                self.key(&v)?
            }
            v => {
                let s = self.to_str(v)?;
                self.key_str(&s)
            }
        })
    }

    /// Anahtarın değer karşılığı (dize ya da simge)
    pub fn key_value(&self, k: Key) -> Value {
        if let Some(i) = k.as_int() {
            return Value::Str(alloc::format!("{i}").into());
        }
        if let Some(s) = k.as_sym() {
            return Value::Sym(s);
        }
        Value::Str(self.names.get(k.0).clone())
    }

    pub fn key_text(&self, k: Key) -> alloc::string::String {
        match self.key_value(k) {
            Value::Str(s) => alloc::format!("{s}"),
            _ => alloc::format!("Symbol({})", k.as_sym().and_then(|s| self.symbols[s as usize].text.as_ref()).map(|s| alloc::format!("{s}")).unwrap_or_default()),
        }
    }

    /// Dizi sırası olabilecek anahtarın değeri (2³⁰'dan büyükler ad olarak durur)
    fn array_index(&self, k: Key) -> Option<u32> {
        k.as_int().or_else(|| k.as_atom().and_then(|a| self.names.get(a).index()))
    }

    /// Tembel işlev özelliklerini tabloya yazar.
    fn settle(&mut self, o: Obj) {
        let ob = self.heap.get_mut(o);
        if !ob.lazy {
            return;
        }
        ob.lazy = false;
        let Kind::Function(c) = &ob.kind else { return };
        let code = c.code.clone();
        let name = self.names.get(code.name).clone();
        let ob = self.heap.get_mut(o);
        // Durağan üyelerden önce gelirler
        ob.props.push(Key::atom(a::LENGTH), Value::Num(code.length as f64), C);
        ob.props.push(Key::atom(a::NAME), Value::Str(name), C);
        if code.ctor == Ctor::Base {
            let p = self.object();
            self.heap.get_mut(p).props.push(Key::atom(a::CONSTRUCTOR), Value::Obj(o), HIDDEN);
            self.heap.get_mut(o).props.push(Key::atom(a::PROTOTYPE), Value::Obj(p), W);
        } else if code.generator {
            let p = self.add(if code.is_async { self.p.async_generator } else { self.p.generator }, Kind::Plain);
            self.heap.get_mut(o).props.push(Key::atom(a::PROTOTYPE), Value::Obj(p), W);
        }
    }

    /// Kendi özelliği (vekiller dışında)
    pub fn own(&mut self, o: Obj, k: Key) -> Option<Entry> {
        let ob = self.heap.get(o);
        if ob.lazy && matches!(k.as_atom(), Some(a::NAME | a::LENGTH | a::PROTOTYPE)) {
            self.settle(o);
            return self.heap.get(o).props.get(k).cloned();
        }
        match &ob.kind {
            Kind::Array(ar) => {
                if let Some(i) = k.as_int() {
                    match ar.dense.get(i as usize) {
                        Some(Value::Hole) => return None,
                        Some(v) => return entry(k, v.clone(), ALL),
                        None => {}
                    }
                } else if k == Key::atom(a::LENGTH) {
                    return entry(k, Value::Num(ar.len as f64), if ar.len_locked { 0 } else { W });
                }
            }
            Kind::Wrap(Value::Str(s)) => {
                if k == Key::atom(a::LENGTH) {
                    return entry(k, s.len().into(), 0);
                }
                if let Some(i) = k.as_int().filter(|&i| (i as usize) < s.len()) {
                    return entry(k, JsStr::from_unit(s.at(i as usize)).into(), EN);
                }
            }
            Kind::Typed { .. } => {
                if let Some(i) = self.typed_index(k) {
                    return self.typed_get(o, i).and_then(|v| entry(k, v, ALL));
                }
            }
            &Kind::Host(c, i) if c >= EXOTIC => {
                if let Some((get, _)) = self.exotic
                    && let Some(v) = get(self, c, i, k)
                {
                    return entry(k, v, ALL);
                }
                return self.heap.get(o).props.get(k).cloned();
            }
            Kind::Namespace(v) => {
                if let Some(n) = k.as_atom() {
                    return v.iter().find(|x| x.0 == n).and_then(|x| entry(k, self.heap.cell_get(x.1).clone(), W | EN));
                }
            }
            _ => {}
        }
        ob.props.get(k).cloned()
    }

    /// Türlü dizilerde kurallı sayısal anahtar: sırası ya da geçersizse `usize::MAX`
    fn typed_index(&self, k: Key) -> Option<usize> {
        if let Some(i) = k.as_int() {
            return Some(i as usize);
        }
        let s = self.names.get(k.as_atom()?);
        if s.is_empty() || !matches!(s.at(0), 48..=57 | 45 | 73 | 78) {
            return None;
        }
        if s.eq_str("-0") {
            return Some(usize::MAX);
        }
        let x = crate::num::parse(s);
        (crate::num::to_js(x) == *s).then_some(usize::MAX)
    }

    pub fn typed_get(&self, o: Obj, i: usize) -> Option<Value> {
        let Kind::Typed { buf, off, len, elem } = self.heap.get(o).kind else {
            return None;
        };
        let Kind::Buffer(b) = &self.heap.get(buf).kind else {
            return None;
        };
        if i >= len {
            return None;
        }
        b.get(off + i * elem.size()..off + (i + 1) * elem.size()).map(|b| Value::Num(elem.read(b)))
    }

    pub fn typed_set(&mut self, o: Obj, i: usize, x: f64) -> bool {
        let Kind::Typed { buf, off, len, elem } = self.heap.get(o).kind else {
            return false;
        };
        let Kind::Buffer(b) = &mut self.heap.get_mut(buf).kind else {
            return false;
        };
        if i >= len {
            return false;
        }
        match b.get_mut(off + i * elem.size()..off + (i + 1) * elem.size()) {
            Some(b) => elem.write(b, x),
            None => return false,
        }
        true
    }

    pub fn is_proxy(&self, o: Obj) -> bool {
        matches!(self.heap.get(o).kind, Kind::Proxy(..))
    }

    /// Vekilin hedefi, işleyicisi ve tuzağı
    pub fn trap(&mut self, o: Obj, name: u32) -> Res<(Obj, Obj, Option<Value>)> {
        let Kind::Proxy(p, ..) = self.heap.get(o).kind else {
            return Err(self.type_error("not a proxy"));
        };
        let Some((t, h)) = p else {
            return Err(self.type_error("proxy has been revoked"));
        };
        self.enter()?;
        let f = self.get(h, Key::atom(name));
        self.leave_native();
        let f = f?;
        if f.is_nullish() {
            return Ok((t, h, None));
        }
        if !self.callable(&f) {
            return Err(self.type_error("proxy trap is not a function"));
        }
        Ok((t, h, Some(f)))
    }

    pub fn get_own(&mut self, o: Obj, k: Key) -> Res<Option<Entry>> {
        if !self.is_proxy(o) {
            let e = self.own(o, k);
            if matches!(e, Some(Entry { value: Value::Hole, .. })) {
                return Err(self.ref_error_uninit(k));
            }
            return Ok(e);
        }
        if k.as_sym().is_some_and(|s| self.symbols[s as usize].private) {
            return Ok(self.heap.get(o).props.get(k).cloned());
        }
        let (t, h, f) = self.trap(o, a::GET_OWN_PROPERTY_DESCRIPTOR)?;
        let Some(f) = f else {
            return self.get_own(t, k);
        };
        let kv = self.key_value(k);
        let r = self.call(&f, h.into(), &[t.into(), kv])?;
        let te = self.get_own(t, k)?;
        if r.is_undefined() {
            let Some(te) = te else { return Ok(None) };
            if te.flags & C == 0 || !self.is_extensible(t)? {
                return Err(self.type_error("proxy getOwnPropertyDescriptor trap result is inconsistent"));
            }
            return Ok(None);
        }
        let Value::Obj(r) = r else {
            return Err(self.type_error("proxy getOwnPropertyDescriptor trap must return an object or undefined"));
        };
        let ext = self.is_extensible(t)?;
        let d = self.to_desc(r)?;
        let mut f = 0;
        for (x, b) in [(d.w, W), (d.e, EN), (d.c, C)] {
            if x == Some(true) {
                f |= b;
            }
        }
        let ok = match &te {
            None => ext && f & C != 0,
            Some(te) => compatible(te, &d) && (f & C != 0 || te.flags & C == 0) && !(d.w == Some(false) && f & C == 0 && te.flags & W != 0 && te.accessor().is_none()),
        };
        if !ok {
            return Err(self.type_error("proxy getOwnPropertyDescriptor trap result is inconsistent"));
        }
        let value = if d.is_accessor() { pair(d.get.flatten(), d.set.flatten()) } else { d.value.unwrap_or_default() };
        Ok(entry(k, value, f))
    }

    pub fn get_proto(&mut self, o: Obj) -> Res<Option<Obj>> {
        if !self.is_proxy(o) {
            return Ok(self.heap.get(o).proto);
        }
        let (t, h, f) = self.trap(o, a::GET_PROTOTYPE_OF)?;
        let Some(f) = f else {
            return self.nested(|vm| vm.get_proto(t));
        };
        let r = self.call(&f, h.into(), &[t.into()])?;
        let r = match r {
            Value::Obj(p) => Some(p),
            Value::Null => None,
            _ => {
                return Err(self.type_error("proxy getPrototypeOf trap must return an object or null"));
            }
        };
        if !self.is_extensible(t)? && self.get_proto(t)? != r {
            return Err(self.type_error("proxy getPrototypeOf trap result is inconsistent"));
        }
        Ok(r)
    }

    pub fn set_proto(&mut self, o: Obj, p: Option<Obj>) -> Res<bool> {
        if self.is_proxy(o) {
            let (t, h, f) = self.trap(o, a::SET_PROTOTYPE_OF)?;
            let Some(f) = f else {
                return self.nested(|vm| vm.set_proto(t, p));
            };
            let r = self.call(&f, h.into(), &[t.into(), p.map_or(Value::Null, Value::Obj)])?;
            if !r.truthy() {
                return Ok(false);
            }
            if !self.is_extensible(t)? && self.get_proto(t)? != p {
                return Err(self.type_error("proxy setPrototypeOf trap result is inconsistent"));
            }
            return Ok(true);
        }
        if self.heap.get(o).proto == p {
            return Ok(true);
        }
        if !self.heap.get(o).extensible || o == self.p.object {
            return Ok(false);
        }
        let mut c = p;
        while let Some(x) = c {
            if x == o {
                return Ok(false);
            }
            if self.is_proxy(x) {
                break;
            }
            c = self.heap.get(x).proto;
        }
        self.heap.get_mut(o).proto = p;
        Ok(true)
    }

    pub fn is_extensible(&mut self, o: Obj) -> Res<bool> {
        if !self.is_proxy(o) {
            return Ok(self.heap.get(o).extensible);
        }
        let (t, h, f) = self.trap(o, a::IS_EXTENSIBLE)?;
        let Some(f) = f else {
            return self.nested(|vm| vm.is_extensible(t));
        };
        let r = self.call(&f, h.into(), &[t.into()])?.truthy();
        if r != self.is_extensible(t)? {
            return Err(self.type_error("proxy isExtensible trap result is inconsistent"));
        }
        Ok(r)
    }

    pub fn prevent_extensions(&mut self, o: Obj) -> Res<bool> {
        if !self.is_proxy(o) {
            self.settle(o);
            self.heap.get_mut(o).extensible = false;
            return Ok(true);
        }
        let (t, h, f) = self.trap(o, a::PREVENT_EXTENSIONS)?;
        let Some(f) = f else {
            return self.nested(|vm| vm.prevent_extensions(t));
        };
        let r = self.call(&f, h.into(), &[t.into()])?.truthy();
        if r && self.is_extensible(t)? {
            return Err(self.type_error("proxy preventExtensions trap result is inconsistent"));
        }
        Ok(r)
    }

    pub fn has(&mut self, o: Obj, k: Key) -> Res<bool> {
        let mut c = Some(o);
        while let Some(o) = c {
            if self.is_proxy(o) {
                let (t, h, f) = self.trap(o, a::HAS)?;
                let Some(f) = f else {
                    return self.nested(|vm| vm.has(t, k));
                };
                let kv = self.key_value(k);
                let r = self.call(&f, h.into(), &[t.into(), kv])?.truthy();
                if !r
                    && let Some(e) = self.get_own(t, k)?
                    && (e.flags & C == 0 || !self.is_extensible(t)?)
                {
                    return Err(self.type_error("proxy has trap result is inconsistent"));
                }
                return Ok(r);
            }
            if self.own(o, k).is_some() {
                return Ok(true);
            }
            if matches!(self.heap.get(o).kind, Kind::Typed { .. }) && self.typed_index(k).is_some() {
                return Ok(false);
            }
            c = self.heap.get(o).proto;
        }
        Ok(false)
    }

    #[inline]
    pub fn get(&mut self, o: Obj, k: Key) -> Res<Value> {
        self.get_for(o, k, &Value::Obj(o))
    }

    pub fn get_name(&mut self, o: Obj, n: &str) -> Res<Value> {
        let k = Key::atom(self.names.str(n));
        self.get(o, k)
    }

    pub fn get_for(&mut self, o: Obj, k: Key, this: &Value) -> Res<Value> {
        let mut c = Some(o);
        while let Some(o) = c {
            let ob = self.heap.get(o);
            match &ob.kind {
                Kind::Proxy(..) => {
                    let (t, h, f) = self.trap(o, a::GET)?;
                    let Some(f) = f else {
                        return self.nested(|vm| vm.get_for(t, k, this));
                    };
                    let kv = self.key_value(k);
                    let v = self.call(&f, h.into(), &[t.into(), kv, this.clone()])?;
                    if let Some(e) = self.get_own(t, k)?
                        && e.flags & C == 0
                    {
                        let bad = match e.accessor() {
                            Some((g, _)) => g.is_none() && !v.is_undefined(),
                            None => e.flags & W == 0 && !e.value.same_value(&v),
                        };
                        if bad {
                            return Err(self.type_error("proxy get trap result is inconsistent"));
                        }
                    }
                    return Ok(v);
                }
                Kind::Typed { .. } => {
                    if let Some(i) = self.typed_index(k) {
                        return Ok(self.typed_get(o, i).unwrap_or_default());
                    }
                }
                _ => {}
            }
            if let Some(e) = self.own(o, k) {
                return match e.accessor() {
                    Some((Some(g), _)) => self.call(&g.into(), this.clone(), &[]),
                    Some(_) => Ok(Value::Undefined),
                    None if matches!(e.value, Value::Hole) => Err(self.ref_error_uninit(k)),
                    None => Ok(e.value),
                };
            }
            c = self.heap.get(o).proto;
        }
        Ok(Value::Undefined)
    }

    /// İlkel değerlerde de çalışan okuma
    pub fn get_v(&mut self, v: &Value, k: Key) -> Res<Value> {
        let p = match v {
            Value::Obj(o) => return self.get(*o, k),
            Value::Str(s) => {
                if k == Key::atom(a::LENGTH) {
                    return Ok(s.len().into());
                }
                if let Some(i) = k.as_int().filter(|&i| (i as usize) < s.len()) {
                    return Ok(JsStr::from_unit(s.at(i as usize)).into());
                }
                self.p.string
            }
            Value::Num(_) => self.p.number,
            Value::Bool(_) => self.p.boolean,
            Value::Sym(_) => self.p.symbol,
            _ => {
                let t = alloc::format!("cannot read properties of {} (reading '{}')", if matches!(v, Value::Null) { "null" } else { "undefined" }, self.key_text(k));
                return Err(self.type_error(&t));
            }
        };
        self.get_for(p, k, v)
    }

    /// Yöntemi al; boşsa `None`
    pub fn method_of(&mut self, v: &Value, k: Key) -> Res<Option<Value>> {
        let f = self.get_v(v, k)?;
        if f.is_nullish() {
            return Ok(None);
        }
        if !self.callable(&f) {
            let t = alloc::format!("{} is not a function", self.key_text(k));
            return Err(self.type_error(&t));
        }
        Ok(Some(f))
    }

    pub fn set(&mut self, o: Obj, k: Key, v: Value) -> Res<bool> {
        self.set_for(o, k, v, &Value::Obj(o))
    }

    /// Yazamazsa hata veren atama
    pub fn put(&mut self, o: Obj, k: Key, v: Value) -> Res<()> {
        if self.set(o, k, v)? {
            return Ok(());
        }
        let t = alloc::format!("cannot assign to read only property '{}'", self.key_text(k));
        Err(self.type_error(&t))
    }

    pub fn set_for(&mut self, o: Obj, k: Key, v: Value, this: &Value) -> Res<bool> {
        let mut c = Some(o);
        while let Some(o) = c {
            let same = matches!(this, Value::Obj(t) if *t == o);
            match &self.heap.get(o).kind {
                Kind::Proxy(..) => {
                    let (t, h, f) = self.trap(o, a::SET)?;
                    let Some(f) = f else {
                        return self.nested(|vm| vm.set_for(t, k, v, this));
                    };
                    let kv = self.key_value(k);
                    if !self.call(&f, h.into(), &[t.into(), kv, v.clone(), this.clone()])?.truthy() {
                        return Ok(false);
                    }
                    if let Some(e) = self.get_own(t, k)?
                        && e.flags & C == 0
                    {
                        let bad = match e.accessor() {
                            Some((_, s)) => s.is_none(),
                            None => e.flags & W == 0 && !e.value.same_value(&v),
                        };
                        if bad {
                            return Err(self.type_error("proxy set trap result is inconsistent"));
                        }
                    }
                    return Ok(true);
                }
                Kind::Typed { len, .. } => {
                    let len = *len;
                    if let Some(i) = self.typed_index(k) {
                        if same {
                            let x = self.to_num(&v)?;
                            self.typed_set(o, i, x);
                            return Ok(true);
                        }
                        if i >= len {
                            return Ok(true);
                        }
                    }
                }
                Kind::Array(ar) if same => {
                    if let Some(i) = k.as_int()
                        && let Some(x) = ar.dense.get(i as usize)
                        && !matches!(x, Value::Hole)
                    {
                        if let Kind::Array(ar) = &mut self.heap.get_mut(o).kind {
                            ar.dense[i as usize] = v;
                        }
                        return Ok(true);
                    }
                }
                Kind::Namespace(_) => return Ok(false),
                _ => {}
            }
            if let Some(e) = self.own(o, k) {
                if let Some((_, s)) = e.accessor() {
                    let Some(s) = s else { return Ok(false) };
                    self.call(&s.into(), this.clone(), &[v])?;
                    return Ok(true);
                }
                if e.flags & W == 0 {
                    return Ok(false);
                }
                if same {
                    if let Some(e) = self.heap.get_mut(o).props.get_mut(k) {
                        e.value = v;
                        return Ok(true);
                    }
                    return self.define(o, k, Desc { value: Some(v), ..Desc::default() });
                }
                break;
            }
            c = self.heap.get(o).proto;
        }
        // Alıcıda yeni özellik
        let Value::Obj(r) = this else {
            return Ok(false);
        };
        let r = *r;
        if r != o || self.is_proxy(r) {
            if let Some(e) = self.get_own(r, k)? {
                if e.accessor().is_some() || e.flags & W == 0 {
                    return Ok(false);
                }
                return self.define(r, k, Desc { value: Some(v), ..Desc::default() });
            }
            return self.define(r, k, Desc::data(v, ALL));
        }
        self.create(r, k, v)
    }

    /// Bulunmadığı bilinen sıradan özelliği ekler.
    fn create(&mut self, o: Obj, k: Key, v: Value) -> Res<bool> {
        let ob = self.heap.get_mut(o);
        if !ob.extensible {
            return Ok(false);
        }
        if ob.lazy {
            self.settle(o);
        }
        if matches!(self.heap.get(o).kind, Kind::Array(_)) && self.array_index(k).is_some() {
            return self.define(o, k, Desc::data(v, ALL));
        }
        self.heap.fresh += 24;
        self.heap.get_mut(o).props.push(k, v, ALL);
        Ok(true)
    }

    /// Yerleşikler için: sorgusuz yazar.
    pub fn def(&mut self, o: Obj, k: Key, v: Value, flags: u8) {
        self.heap.fresh += 24;
        self.settle(o);
        let ob = self.heap.get_mut(o);
        if let Kind::Array(ar) = &mut ob.kind
            && let Some(i) = k.as_int()
            && !ar.slow
            && i as usize == ar.dense.len()
            && ar.len == i
            && flags == ALL
        {
            ar.dense.push(v);
            ar.len += 1;
            return;
        }
        if matches!(ob.kind, Kind::Array(_)) {
            let _ = self.define(o, k, Desc::data(v, flags));
            return;
        }
        ob.props.put(k, v, flags);
    }

    pub fn def_name(&mut self, o: Obj, n: &str, v: impl Into<Value>) {
        let k = Key::atom(self.names.str(n));
        self.def(o, k, v.into(), ALL);
    }

    /// Dizinin öğelerini genel tabloya taşır (özel nitelik gerektiğinde).
    fn slow_array(&mut self, o: Obj) {
        let ob = self.heap.get_mut(o);
        if let Kind::Array(ar) = &mut ob.kind
            && !ar.slow
        {
            ar.slow = true;
            for (i, v) in core::mem::take(&mut ar.dense).into_iter().enumerate() {
                if !matches!(v, Value::Hole) {
                    ob.props.put(Key::int(i as u32), v, ALL);
                }
            }
        }
    }

    pub fn define(&mut self, o: Obj, k: Key, d: Desc) -> Res<bool> {
        if self.is_proxy(o) && !k.as_sym().is_some_and(|s| self.symbols[s as usize].private) {
            let (t, h, f) = self.trap(o, a::DEFINE_PROPERTY)?;
            let Some(f) = f else {
                return self.nested(|vm| vm.define(t, k, d));
            };
            let kv = self.key_value(k);
            let dv = self.from_desc(&d);
            if !self.call(&f, h.into(), &[t.into(), kv, dv])?.truthy() {
                return Ok(false);
            }
            let te = self.get_own(t, k)?;
            let bad = match &te {
                None => !self.is_extensible(t)? || d.c == Some(false),
                Some(te) => !compatible(te, &d) || d.c == Some(false) && te.flags & C != 0 || te.accessor().is_none() && te.flags & (C | W) == W && d.w == Some(false),
            };
            if bad {
                return Err(self.type_error("proxy defineProperty trap result is inconsistent"));
            }
            return Ok(true);
        }
        self.settle(o);
        match &self.heap.get(o).kind {
            Kind::Typed { len, .. } => {
                let len = *len;
                if let Some(i) = self.typed_index(k) {
                    if i >= len || d.c == Some(false) || d.e == Some(false) || d.is_accessor() || d.w == Some(false) {
                        return Ok(false);
                    }
                    if let Some(v) = d.value {
                        let x = self.to_num(&v)?;
                        self.typed_set(o, i, x);
                    }
                    return Ok(true);
                }
            }
            Kind::Namespace(_) => {
                let Some(e) = self.own(o, k) else {
                    return Ok(false);
                };
                return Ok(compatible(&Entry { flags: if e.flags & W != 0 { W | EN } else { 0 }, ..e.clone() }, &d) && d.value.is_none_or(|v| v.same_value(&e.value)));
            }
            Kind::Array(ar) => {
                if k == Key::atom(a::LENGTH) {
                    return self.define_length(o, d);
                }
                if let Some(i) = self.array_index(k) {
                    if i >= ar.len && ar.len_locked {
                        return Ok(false);
                    }
                    let plain = !d.is_accessor() && d.w != Some(false) && d.e != Some(false) && d.c != Some(false);
                    let at = i as usize;
                    let n = ar.dense.len();
                    let exists = at < n && !matches!(ar.dense[at], Value::Hole);
                    let full = d.w == Some(true) && d.e == Some(true) && d.c == Some(true);
                    let ext = self.heap.get(o).extensible;
                    if !ar.slow && (exists && plain || !exists && full && ext && at <= n + MAX_GAP.max(n / 2) && self.heap.get(o).props.get(k).is_none()) {
                        let Kind::Array(ar) = &mut self.heap.get_mut(o).kind else {
                            return Ok(false);
                        };
                        if at >= n {
                            ar.dense.resize(at + 1, Value::Hole);
                            ar.len = ar.len.max(i + 1);
                        }
                        if let Some(v) = d.value {
                            ar.dense[at] = v;
                        } else if !exists {
                            ar.dense[at] = Value::Undefined;
                        }
                        self.heap.fresh += (at + 1).saturating_sub(n) * 16;
                        return Ok(true);
                    }
                    self.slow_array(o);
                    if !self.define_plain(o, k, d) {
                        return Ok(false);
                    }
                    if let Kind::Array(ar) = &mut self.heap.get_mut(o).kind {
                        ar.len = ar.len.max(i + 1);
                    }
                    return Ok(true);
                }
            }
            Kind::Wrap(Value::Str(_)) => {
                if let Some(e) = self.own(o, k)
                    && self.heap.get(o).props.get(k).is_none()
                {
                    return Ok(compatible(&e, &d));
                }
            }
            _ => {}
        }
        Ok(self.define_plain(o, k, d))
    }

    fn define_plain(&mut self, o: Obj, k: Key, d: Desc) -> bool {
        self.heap.fresh += 24;
        let ob = self.heap.get_mut(o);
        let flag = |x: Option<bool>, b: u8, old: u8| if x.unwrap_or(old & b != 0) { b } else { 0 };
        let Some(e) = ob.props.get_mut(k) else {
            if !ob.extensible {
                return false;
            }
            let f = flag(d.e, EN, 0) | flag(d.c, C, 0);
            if d.is_accessor() {
                ob.props.push(k, pair(d.get.flatten(), d.set.flatten()), f);
            } else {
                ob.props.push(k, d.value.unwrap_or_default(), f | flag(d.w, W, 0));
            }
            return true;
        };
        if !compatible(e, &d) {
            return false;
        }
        let f = flag(d.e, EN, e.flags) | flag(d.c, C, e.flags);
        if d.is_accessor() {
            let (g, s) = e.accessor().unwrap_or((None, None));
            e.value = pair(d.get.unwrap_or(g), d.set.unwrap_or(s));
            e.flags = f;
        } else if d.is_data() && e.accessor().is_some() {
            e.value = d.value.unwrap_or_default();
            e.flags = f | flag(d.w, W, 0);
        } else {
            if let Some(v) = d.value {
                e.value = v;
            }
            e.flags = f | if matches!(e.value, Value::Pair(..)) { 0 } else { flag(d.w, W, e.flags) };
        }
        true
    }

    fn define_length(&mut self, o: Obj, d: Desc) -> Res<bool> {
        let mut len = None;
        if let Some(v) = &d.value {
            let n = self.to_num(v)?;
            let n = crate::num::to_int32(n) as u32;
            let x = self.to_num(v)?;
            if n as f64 != x {
                return Err(self.range_error("invalid array length"));
            }
            len = Some(n);
        }
        let Kind::Array(ar) = &mut self.heap.get_mut(o).kind else {
            return Ok(false);
        };
        if d.c == Some(true) || d.e == Some(true) || d.is_accessor() || ar.len_locked && (d.w == Some(true) || len.is_some_and(|l| l != ar.len)) {
            return Ok(false);
        }
        let lock = d.w == Some(false);
        let Some(n) = len else {
            ar.len_locked |= lock;
            return Ok(true);
        };
        let old = ar.len;
        ar.len = n;
        ar.dense.truncate(n as usize);
        let mut ok = true;
        if n < old && !self.heap.get(o).props.is_empty() {
            let mut keys: Vec<(u32, Key)> = self.heap.get(o).props.iter().filter_map(|e| Some((self.array_index(e.key)?, e.key))).filter(|e| e.0 >= n).collect();
            keys.sort_unstable();
            for (i, k) in keys.into_iter().rev() {
                let ob = self.heap.get_mut(o);
                if ob.props.get(k).is_some_and(|e| e.flags & C == 0) {
                    if let Kind::Array(ar) = &mut ob.kind {
                        ar.len = i + 1;
                    }
                    ok = false;
                    break;
                }
                ob.props.remove(k);
            }
        }
        if let Kind::Array(ar) = &mut self.heap.get_mut(o).kind {
            ar.len_locked |= lock;
        }
        Ok(ok)
    }

    pub fn delete(&mut self, o: Obj, k: Key) -> Res<bool> {
        if self.is_proxy(o) {
            let (t, h, f) = self.trap(o, a::DELETE_PROPERTY)?;
            let Some(f) = f else {
                return self.nested(|vm| vm.delete(t, k));
            };
            let kv = self.key_value(k);
            if !self.call(&f, h.into(), &[t.into(), kv])?.truthy() {
                return Ok(false);
            }
            if let Some(e) = self.get_own(t, k)?
                && (e.flags & C == 0 || !self.is_extensible(t)?)
            {
                return Err(self.type_error("proxy deleteProperty trap result is inconsistent"));
            }
            return Ok(true);
        }
        self.settle(o);
        let Some(e) = self.own(o, k) else {
            return Ok(true);
        };
        if e.flags & C == 0 || matches!(self.heap.get(o).kind, Kind::Typed { .. }) && self.typed_index(k).is_some() {
            return Ok(false);
        }
        let ob = self.heap.get_mut(o);
        if let Kind::Array(ar) = &mut ob.kind
            && let Some(i) = k.as_int()
            && let Some(x) = ar.dense.get_mut(i as usize)
        {
            *x = Value::Hole;
            return Ok(true);
        }
        ob.props.remove(k);
        Ok(true)
    }

    pub fn own_keys(&mut self, o: Obj) -> Res<Vec<Key>> {
        if self.is_proxy(o) {
            return self.proxy_keys(o);
        }
        self.settle(o);
        let shown = match (self.heap.get(o).kind.exotic(), self.exotic) {
            (Some((c, i)), Some((_, len))) => len(self, c, i),
            _ => 0,
        };
        let ob = self.heap.get(o);
        let mut ints: Vec<Key> = (0..shown as u32).map(Key::int).collect();
        let mut names = Vec::new();
        match &ob.kind {
            Kind::Array(ar) => {
                ints.extend(ar.dense.iter().enumerate().filter(|(_, v)| !matches!(v, Value::Hole)).map(|(i, _)| Key::int(i as u32)));
                names.push(Key::atom(a::LENGTH));
            }
            Kind::Wrap(Value::Str(s)) => {
                ints.extend((0..s.len() as u32).map(Key::int));
                names.push(Key::atom(a::LENGTH));
            }
            Kind::Typed { len, .. } => ints.extend((0..*len as u32).map(Key::int)),
            Kind::Namespace(v) => {
                names.extend(v.iter().map(|x| Key::atom(x.0)));
            }
            _ => {}
        }
        let mut syms = Vec::new();
        for e in ob.props.iter() {
            if e.key.as_int().is_some() {
                ints.push(e.key);
            } else if let Some(s) = e.key.as_sym() {
                if !self.symbols[s as usize].private {
                    syms.push(e.key);
                }
            } else {
                names.push(e.key);
            }
        }
        if !ints.is_sorted() {
            ints.sort_unstable();
        }
        ints.extend(names);
        ints.extend(syms);
        Ok(ints)
    }

    fn proxy_keys(&mut self, o: Obj) -> Res<Vec<Key>> {
        let (t, h, f) = self.trap(o, a::OWN_KEYS)?;
        let Some(f) = f else {
            return self.nested(|vm| vm.own_keys(t));
        };
        let r = self.call(&f, h.into(), &[t.into()])?;
        let Value::Obj(r) = r else {
            return Err(self.type_error("proxy ownKeys trap must return an object"));
        };
        let n = self.length_of(r)?;
        let mut keys = Vec::new();
        for i in 0..n {
            let k = self.key_int(i as u32);
            let v = self.get(r, k)?;
            if !matches!(v, Value::Str(_) | Value::Sym(_)) {
                return Err(self.type_error("proxy ownKeys trap result must be strings or symbols"));
            }
            let k = self.key(&v)?;
            if keys.contains(&k) {
                return Err(self.type_error("proxy ownKeys trap result has duplicates"));
            }
            keys.push(k);
        }
        let ext = self.is_extensible(t)?;
        let tk = self.own_keys(t)?;
        for k in &tk {
            let fixed = self.get_own(t, *k)?.is_some_and(|e| e.flags & C == 0);
            if (fixed || !ext) && !keys.contains(k) {
                return Err(self.type_error("proxy ownKeys trap result is inconsistent"));
            }
        }
        if !ext && keys.len() != tk.len() {
            return Err(self.type_error("proxy ownKeys trap result is inconsistent"));
        }
        Ok(keys)
    }

    /// Kendi sayılabilir dize anahtarları
    pub fn enumerable_keys(&mut self, o: Obj) -> Res<Vec<Key>> {
        let mut v = self.own_keys(o)?;
        v.retain(|k| k.as_sym().is_none());
        let simple = matches!(self.heap.get(o).kind, Kind::Plain | Kind::Host(..)) && self.heap.get(o).kind.exotic().is_none();
        let mut out = Vec::with_capacity(v.len());
        for k in v {
            let e = if simple { self.heap.get(o).props.get(k).map(|e| e.flags) } else { self.get_own(o, k)?.map(|e| e.flags) };
            if e.is_some_and(|f| f & EN != 0) {
                out.push(k);
            }
        }
        Ok(out)
    }

    pub fn to_desc(&mut self, o: Obj) -> Res<Desc> {
        let mut d = Desc::default();
        let field = |vm: &mut Vm, n: u32| -> Res<Option<Value>> {
            let k = Key::atom(n);
            if vm.has(o, k)? { vm.get(o, k).map(Some) } else { Ok(None) }
        };
        d.e = field(self, a::ENUMERABLE)?.map(|v| v.truthy());
        d.c = field(self, a::CONFIGURABLE)?.map(|v| v.truthy());
        d.value = field(self, a::VALUE)?;
        d.w = field(self, a::WRITABLE)?.map(|v| v.truthy());
        for (n, get) in [(a::GET, true), (a::SET, false)] {
            if let Some(v) = field(self, n)? {
                let f = match v {
                    Value::Undefined => None,
                    v if self.callable(&v) => v.obj(),
                    _ => return Err(self.type_error("getter or setter must be a function")),
                };
                if get { d.get = Some(f) } else { d.set = Some(f) }
            }
        }
        if d.is_accessor() && d.is_data() {
            return Err(self.type_error("invalid property descriptor: cannot both specify accessors and a value"));
        }
        Ok(d)
    }

    pub fn from_desc(&mut self, d: &Desc) -> Value {
        let o = self.object();
        let f = |x: Option<Obj>| x.map_or(Value::Undefined, Value::Obj);
        let list = [
            (a::VALUE, d.value.clone()),
            (a::WRITABLE, d.w.map(Value::Bool)),
            (a::GET, d.get.map(f)),
            (a::SET, d.set.map(f)),
            (a::ENUMERABLE, d.e.map(Value::Bool)),
            (a::CONFIGURABLE, d.c.map(Value::Bool)),
        ];
        for (n, v) in list {
            if let Some(v) = v {
                self.def(o, Key::atom(n), v, ALL);
            }
        }
        o.into()
    }

    pub fn own_desc(&mut self, o: Obj, k: Key) -> Res<Option<Desc>> {
        Ok(self.get_own(o, k)?.map(|e| Desc::of(&e)))
    }

    pub fn length_of(&mut self, o: Obj) -> Res<usize> {
        if let Kind::Array(ar) = &self.heap.get(o).kind {
            return Ok(ar.len as usize);
        }
        if let Kind::Typed { len, .. } = self.heap.get(o).kind {
            return Ok(len);
        }
        let v = self.get(o, Key::atom(a::LENGTH))?;
        self.to_length(&v)
    }

    pub fn is_array(&mut self, v: &Value) -> Res<bool> {
        let Value::Obj(o) = v else { return Ok(false) };
        match &self.heap.get(*o).kind {
            Kind::Array(_) => Ok(true),
            Kind::Proxy(Some((t, _)), ..) => {
                let t = *t;
                self.nested(|vm| vm.is_array(&t.into()))
            }
            Kind::Proxy(None, ..) => Err(self.type_error("proxy has been revoked")),
            _ => Ok(false),
        }
    }
}

/// Var olan özellik bu tanıma dönüştürülebilir mi
fn compatible(e: &Entry, d: &Desc) -> bool {
    if e.flags & C != 0 {
        return true;
    }
    if d.c == Some(true) || d.e.is_some_and(|x| x != (e.flags & EN != 0)) {
        return false;
    }
    match e.accessor() {
        Some((g, s)) => !d.is_data() && d.get.is_none_or(|x| x == g) && d.set.is_none_or(|x| x == s),
        None => !d.is_accessor() && (e.flags & W != 0 || d.w != Some(true) && d.value.as_ref().is_none_or(|v| v.same_value(&e.value))),
    }
}
