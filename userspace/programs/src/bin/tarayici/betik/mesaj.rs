//! Yapısal kopya: betik değerlerini baytlara, baytları değerlere çevirir.
//! Baytlar başka bir betik dünyasına (çerçeve, `Worker`) taşınabilir.
//!
//! Motorun tanımadığı nesneler (`Blob`, `MessagePort`…) için `dom.js`teki
//! işleve sorulur: `[etiket, içerik]` döndürürse karşı tarafta aynı etiketle
//! yeniden kurulur, `undefined` döndürürse düz nesne sayılır.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;

use js::heap::{ALL, Elem, HIDDEN, Table};
use js::regexp::Regex;
use js::str::View;
use js::vm::Res;
use js::{JsStr, Kind, Obj, Value, Vm};

/// İç içe en çok nesne
const DEPTH: u32 = 600;

#[repr(u8)]
#[derive(Clone, Copy, PartialEq)]
enum Tag {
    Undefined,
    Null,
    False,
    True,
    Num,
    Latin,
    Wide,
    /// Daha önce yazılmış nesne
    Again,
    Object,
    Array,
    Wrap,
    Date,
    RegExp,
    Map,
    Set,
    Error,
    Buffer,
    Typed,
    View,
    Host,
    End,
    Hole,
}

const TAGS: [Tag; 22] = [
    Tag::Undefined,
    Tag::Null,
    Tag::False,
    Tag::True,
    Tag::Num,
    Tag::Latin,
    Tag::Wide,
    Tag::Again,
    Tag::Object,
    Tag::Array,
    Tag::Wrap,
    Tag::Date,
    Tag::RegExp,
    Tag::Map,
    Tag::Set,
    Tag::Error,
    Tag::Buffer,
    Tag::Typed,
    Tag::View,
    Tag::Host,
    Tag::End,
    Tag::Hole,
];

struct Writer<'a> {
    vm: &'a mut Vm,
    out: Vec<u8>,
    seen: BTreeMap<u32, u32>,
    host: Value,
    depth: u32,
}

impl Writer<'_> {
    fn tag(&mut self, t: Tag) {
        self.out.push(t as u8);
    }

    fn len(&mut self, n: usize) {
        self.out.extend_from_slice(&(n as u32).to_le_bytes());
    }

    fn num(&mut self, x: f64) {
        self.tag(Tag::Num);
        self.out.extend_from_slice(&x.to_le_bytes());
    }

    fn str(&mut self, s: &JsStr) {
        match s.view() {
            View::L(b) => {
                self.tag(Tag::Latin);
                self.len(b.len());
                self.out.extend_from_slice(b);
            }
            View::W(u) => {
                self.tag(Tag::Wide);
                self.len(u.len());
                self.out.extend(u.iter().flat_map(|c| c.to_le_bytes()));
            }
        }
    }

    fn props(&mut self, o: Obj) -> Res<()> {
        for k in self.vm.enumerable_keys(o)? {
            // Bir okuyucu sıradaki özelliği silmiş olabilir
            if self.vm.own(o, k).is_none() {
                continue;
            }
            let v = self.vm.get(o, k)?;
            if let Value::Str(s) = self.vm.key_value(k) {
                self.str(&s);
                self.value(&v)?;
            }
        }
        self.tag(Tag::End);
        Ok(())
    }

    fn value(&mut self, v: &Value) -> Res<()> {
        match v {
            Value::Undefined => self.tag(Tag::Undefined),
            Value::Null => self.tag(Tag::Null),
            Value::Bool(b) => self.tag(if *b { Tag::True } else { Tag::False }),
            Value::Num(x) => self.num(*x),
            Value::Str(s) => self.str(s),
            Value::Obj(o) => {
                if let Some(&i) = self.seen.get(&o.0) {
                    self.tag(Tag::Again);
                    self.len(i as usize);
                    return Ok(());
                }
                self.depth += 1;
                if self.depth > DEPTH {
                    return Err(self.vm.range_error("the object is nested too deeply to be cloned"));
                }
                self.object(*o)?;
                self.depth -= 1;
            }
            // Simge: hatayı dom.js verir
            v => {
                let host = self.host.clone();
                self.vm.call(&host, Value::Undefined, core::slice::from_ref(v))?;
                self.tag(Tag::Undefined);
            }
        }
        Ok(())
    }

    fn object(&mut self, o: Obj) -> Res<()> {
        enum Shape {
            Plain,
            Array(u32),
            Wrap(Value),
            Date(f64),
            RegExp(JsStr, JsStr),
            Map(Vec<(Value, Value)>),
            Set(Vec<Value>),
            Error,
            Buffer,
            Typed(Obj, usize, usize, u8),
            View(Obj, usize, usize),
            Other,
        }
        let ob = self.vm.heap.get(o);
        let live = |t: &Table| t.list.iter().filter(|e| !matches!(e.0, Value::Hole)).cloned().collect::<Vec<_>>();
        let shape = match &ob.kind {
            Kind::Plain if ob.proto.is_none_or(|p| p == self.vm.p.object) => Shape::Plain,
            Kind::Array(a) => Shape::Array(a.len),
            Kind::Wrap(v) if !matches!(v, Value::Sym(_)) => Shape::Wrap(v.clone()),
            Kind::Date(x) => Shape::Date(*x),
            Kind::RegExp(_, s, f) => Shape::RegExp(s.clone(), f.clone()),
            Kind::Map(t) => Shape::Map(live(t)),
            Kind::Set(t) => Shape::Set(live(t).into_iter().map(|e| e.0).collect()),
            Kind::Buffer(_) => Shape::Buffer,
            Kind::Typed { buf, off, len, elem } => Shape::Typed(*buf, *off, *len, Elem::EACH.iter().position(|e| e.0 == *elem).unwrap_or(0) as u8),
            Kind::View { buf, off, len } => Shape::View(*buf, *off, *len),
            Kind::Error => Shape::Error,
            _ => Shape::Other,
        };
        let shape = if matches!(shape, Shape::Other | Shape::Error) {
            let host = self.host.clone();
            let r = self.vm.call(&host, Value::Undefined, &[o.into()])?;
            if let Value::Obj(r) = r {
                let (name, data) = (self.vm.at(r, 0)?, self.vm.at(r, 1)?);
                self.seen.insert(o.0, self.seen.len() as u32);
                self.tag(Tag::Host);
                self.value(&name)?;
                return self.value(&data);
            }
            if matches!(shape, Shape::Error) { shape } else { Shape::Plain }
        } else {
            shape
        };
        self.seen.insert(o.0, self.seen.len() as u32);
        match shape {
            Shape::Plain | Shape::Other => {
                self.tag(Tag::Object);
                self.props(o)?;
            }
            Shape::Array(n) => {
                self.tag(Tag::Array);
                self.len(n as usize);
                // Sıradan diziler değer değer, seyrekler anahtarlarıyla
                let dense = match &self.vm.heap.get(o).kind {
                    Kind::Array(a) if !a.slow => a.dense.len(),
                    _ => 0,
                };
                self.len(dense);
                for i in 0..dense {
                    let v = match &self.vm.heap.get(o).kind {
                        Kind::Array(a) if !a.slow => a.dense.get(i).cloned().unwrap_or(Value::Hole),
                        _ => self.vm.at(o, i)?,
                    };
                    if matches!(v, Value::Hole) { self.tag(Tag::Hole) } else { self.value(&v)? }
                }
                for k in self.vm.enumerable_keys(o)? {
                    if k.as_int().is_some_and(|i| (i as usize) < dense) || self.vm.own(o, k).is_none() {
                        continue;
                    }
                    let v = self.vm.get(o, k)?;
                    if let Value::Str(s) = self.vm.key_value(k) {
                        self.str(&s);
                        self.value(&v)?;
                    }
                }
                self.tag(Tag::End);
            }
            Shape::Wrap(v) => {
                self.tag(Tag::Wrap);
                self.value(&v)?;
            }
            Shape::Date(x) => {
                self.tag(Tag::Date);
                self.num(x);
            }
            Shape::RegExp(s, f) => {
                self.tag(Tag::RegExp);
                self.str(&s);
                self.str(&f);
            }
            Shape::Map(list) => {
                self.tag(Tag::Map);
                self.len(list.len());
                for (k, v) in list {
                    self.value(&k)?;
                    self.value(&v)?;
                }
            }
            Shape::Set(list) => {
                self.tag(Tag::Set);
                self.len(list.len());
                for k in list {
                    self.value(&k)?;
                }
            }
            Shape::Error => {
                self.tag(Tag::Error);
                let name = self.vm.get_name(o, "name")?;
                let name = self.vm.to_str(&name)?;
                self.str(&name);
                for k in ["message", "stack", "cause"] {
                    let key = self.vm.named_key(k);
                    match self.vm.own(o, key) {
                        Some(_) => {
                            let v = self.vm.get(o, key)?;
                            if k == "cause" {
                                self.value(&v)?;
                            } else {
                                let s = self.vm.to_str(&v)?;
                                self.str(&s);
                            }
                        }
                        None => self.tag(Tag::Hole),
                    }
                }
            }
            Shape::Buffer => {
                self.tag(Tag::Buffer);
                let v = o.into();
                let n = self.vm.bytes_of(&v).map_or(0, <[u8]>::len);
                self.len(n);
                self.out.extend_from_slice(self.vm.bytes_of(&v).unwrap_or_default());
            }
            Shape::Typed(buf, off, len, elem) => {
                self.tag(Tag::Typed);
                self.out.push(elem);
                self.len(off);
                self.len(len);
                self.value(&buf.into())?;
            }
            Shape::View(buf, off, len) => {
                self.tag(Tag::View);
                self.len(off);
                self.len(len);
                self.value(&buf.into())?;
            }
        }
        Ok(())
    }
}

/// `v`yi baytlara çevirir. `host`: tanınmayan nesneler için işlev.
pub fn pack(vm: &mut Vm, v: &Value, host: Value) -> Res<Vec<u8>> {
    let mut w = Writer { vm, out: Vec::new(), seen: BTreeMap::new(), host, depth: 0 };
    w.value(v)?;
    Ok(w.out)
}

struct Reader<'a> {
    vm: &'a mut Vm,
    b: &'a [u8],
    seen: Vec<Obj>,
    host: Value,
}

impl Reader<'_> {
    fn bad(&mut self) -> Value {
        self.vm.type_error("malformed message")
    }

    fn take(&mut self, n: usize) -> Res<&[u8]> {
        match self.b.split_at_checked(n) {
            Some((a, rest)) => {
                self.b = rest;
                Ok(a)
            }
            None => Err(self.bad()),
        }
    }

    fn len(&mut self) -> Res<usize> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }

    fn tag(&mut self) -> Res<Tag> {
        let t = self.take(1)?[0];
        match TAGS.get(t as usize) {
            Some(t) => Ok(*t),
            None => Err(self.bad()),
        }
    }

    fn value(&mut self) -> Res<Value> {
        let t = self.tag()?;
        self.tagged(t)
    }

    fn string(&mut self) -> Res<JsStr> {
        match self.value()? {
            Value::Str(s) => Ok(s),
            _ => Err(self.bad()),
        }
    }

    fn keep(&mut self, o: Obj) -> Obj {
        self.seen.push(o);
        o
    }

    /// Ad-değer çiftleri, bitiş işaretine dek
    fn props(&mut self, o: Obj) -> Res<()> {
        loop {
            let t = self.tag()?;
            if t == Tag::End {
                return Ok(());
            }
            let Value::Str(k) = self.tagged(t)? else { return Err(self.bad()) };
            let v = self.value()?;
            let k = self.vm.key_str(&k);
            self.vm.def(o, k, v, ALL);
        }
    }

    fn tagged(&mut self, t: Tag) -> Res<Value> {
        Ok(match t {
            Tag::Undefined | Tag::End | Tag::Hole => Value::Undefined,
            Tag::Null => Value::Null,
            Tag::False => Value::Bool(false),
            Tag::True => Value::Bool(true),
            Tag::Num => {
                let b = self.take(8)?;
                Value::Num(f64::from_le_bytes(b.try_into().unwrap_or_default()))
            }
            Tag::Latin => {
                let n = self.len()?;
                Value::Str(JsStr::latin1(self.take(n)?.to_vec()))
            }
            Tag::Wide => {
                let n = self.len()?;
                Value::Str(JsStr::units(self.take(n * 2)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()))
            }
            Tag::Again => {
                let i = self.len()?;
                match self.seen.get(i) {
                    Some(o) => (*o).into(),
                    None => return Err(self.bad()),
                }
            }
            Tag::Object => {
                let o = self.vm.object();
                self.keep(o);
                self.props(o)?;
                o.into()
            }
            Tag::Array => {
                let (len, dense) = (self.len()?, self.len()?);
                let o = self.vm.array(Vec::new());
                self.keep(o);
                for _ in 0..dense {
                    let t = self.tag()?;
                    let v = if t == Tag::Hole { Value::Hole } else { self.tagged(t)? };
                    if let Kind::Array(a) = &mut self.vm.heap.get_mut(o).kind {
                        a.dense.push(v);
                        a.len = a.dense.len() as u32;
                    }
                }
                self.vm.heap.fresh += dense * 16;
                self.props(o)?;
                if len > dense {
                    let k = self.vm.named_key("length");
                    self.vm.set(o, k, len.into())?;
                }
                o.into()
            }
            Tag::Wrap => {
                // İlkel sarmalar başka nesne taşımaz; sıra numarası önce verilmeli
                let at = self.seen.len();
                self.seen.push(Obj(0));
                let v = self.value()?;
                let o = self.vm.to_object(&v)?;
                self.seen[at] = o;
                o.into()
            }
            Tag::Date => {
                let Value::Num(x) = self.value()? else { return Err(self.bad()) };
                let o = self.vm.add(self.vm.p.date, Kind::Date(x));
                self.keep(o).into()
            }
            Tag::RegExp => {
                let (s, f) = (self.string()?, self.string()?);
                let Ok(re) = Regex::new(&s, &f) else { return Err(self.bad()) };
                let o = self.vm.regexp(Rc::new(re), s, f);
                self.keep(o).into()
            }
            Tag::Map | Tag::Set => {
                let map = t == Tag::Map;
                let n = self.len()?;
                let o = if map { self.vm.add(self.vm.p.map, Kind::Map(Table::default())) } else { self.vm.add(self.vm.p.set, Kind::Set(Table::default())) };
                self.keep(o);
                for _ in 0..n {
                    let k = self.value()?;
                    let v = if map { self.value()? } else { Value::Undefined };
                    if let Kind::Map(t) | Kind::Set(t) = &mut self.vm.heap.get_mut(o).kind {
                        t.set(k, v);
                    }
                }
                o.into()
            }
            Tag::Error => {
                let name = self.string()?;
                let p = &self.vm.p;
                let proto = match () {
                    _ if name.eq_str("TypeError") => p.type_error,
                    _ if name.eq_str("RangeError") => p.range_error,
                    _ if name.eq_str("SyntaxError") => p.syntax_error,
                    _ if name.eq_str("ReferenceError") => p.reference_error,
                    _ if name.eq_str("EvalError") => p.eval_error,
                    _ if name.eq_str("URIError") => p.uri_error,
                    _ => p.error,
                };
                let o = self.vm.add(proto, Kind::Error);
                self.keep(o);
                for k in ["message", "stack", "cause"] {
                    let t = self.tag()?;
                    if t != Tag::Hole {
                        let v = self.tagged(t)?;
                        let k = self.vm.named_key(k);
                        self.vm.def(o, k, v, HIDDEN);
                    }
                }
                o.into()
            }
            Tag::Buffer => {
                let n = self.len()?;
                let b = self.take(n)?.to_vec();
                let o = self.vm.buffer(b);
                self.keep(o).into()
            }
            Tag::Typed | Tag::View => {
                let elem = if t == Tag::Typed { self.take(1)?[0] as usize } else { 0 };
                let (off, len) = (self.len()?, self.len()?);
                let at = self.seen.len();
                self.seen.push(Obj(0));
                let Value::Obj(buf) = self.value()? else { return Err(self.bad()) };
                let total = self.vm.bytes_of(&buf.into()).map_or(0, <[u8]>::len);
                let Some(&(kind, _)) = Elem::EACH.get(elem) else { return Err(self.bad()) };
                let size = if t == Tag::Typed { kind.size() } else { 1 };
                if len.checked_mul(size).and_then(|n| n.checked_add(off)).is_none_or(|e| e > total) {
                    return Err(self.bad());
                }
                let o = if t == Tag::Typed {
                    let p = self.vm.typed_protos[elem];
                    self.vm.add(p, Kind::Typed { buf, off, len, elem: kind })
                } else {
                    self.vm.add(self.vm.p.view, Kind::View { buf, off, len })
                };
                self.seen[at] = o;
                o.into()
            }
            Tag::Host => {
                let at = self.seen.len();
                self.seen.push(Obj(0));
                let (name, data) = (self.value()?, self.value()?);
                let host = self.host.clone();
                let v = self.vm.call(&host, Value::Undefined, &[name, data])?;
                if let Value::Obj(o) = v {
                    self.seen[at] = o;
                }
                v
            }
        })
    }
}

/// [`pack`]'in tersi. `host`: (etiket, içerik) → nesne
pub fn unpack(vm: &mut Vm, b: &[u8], host: Value) -> Res<Value> {
    Reader { vm, b, seen: Vec::new(), host }.value()
}

pub fn install(vm: &mut Vm, o: Obj) {
    vm.method(o, "pack", 2, |vm, a| {
        let b = pack(vm, &a.get(0), a.get(1))?;
        Ok(super::bytes(vm, b))
    });
    vm.method(o, "unpack", 2, |vm, a| {
        let b = vm.bytes_of(&a.get(0)).unwrap_or_default().to_vec();
        unpack(vm, &b, a.get(1))
    });
    // Aktarılan tampon gönderende boş kalır
    vm.method(o, "detach", 1, |vm, a| {
        if let Value::Obj(b) = a.get(0) {
            vm.heap.detach(b);
        }
        Ok(Value::Undefined)
    });
}

