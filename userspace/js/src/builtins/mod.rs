//! Yerleşik nesneler. Betik işlevi çağırmayanlar Rust'ta, çağıranlar
//! (`map`, `sort`, `then`…) `prelude.js`tedir: böylece uzun süren geri
//! çağrılar sırasında da çöp toplanabilir.

mod array;
mod binary;
mod collections;
mod date;
pub mod json;
mod math;
mod text;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::heap::*;
use crate::lexer::a;
use crate::str::JsStr;
use crate::vm::*;

pub use array::walk;

impl Vm {
    pub fn native_fn(&mut self, name: &str, len: u32, ctor: bool, data: Value, f: NativeFn) -> Obj {
        let o = self.add(self.p.function, Kind::Native { f, ctor, data });
        let p = &mut self.heap.get_mut(o).props;
        p.push(Key::atom(a::LENGTH), Value::Num(len as f64), C);
        p.push(Key::atom(a::NAME), name.into(), C);
        o
    }

    /// `@@iterator` gibi adlar bilinen simgelerdir.
    pub fn named_key(&mut self, name: &str) -> Key {
        match name.strip_prefix("@@") {
            Some(s) => Key::sym(SYMBOLS.iter().position(|x| *x == s).unwrap_or(0) as u32),
            None => {
                let s = JsStr::new(name);
                self.key_str(&s)
            }
        }
    }

    fn shown_name(name: &str) -> String {
        name.strip_prefix("@@").map_or(name.into(), |s| format!("[Symbol.{s}]"))
    }

    pub fn method(&mut self, o: Obj, name: &str, len: u32, f: NativeFn) -> Obj {
        let v = self.native_fn(&Self::shown_name(name), len, false, Value::Undefined, f);
        let k = self.named_key(name);
        self.def(o, k, v.into(), HIDDEN);
        v
    }

    pub fn getter(&mut self, o: Obj, name: &str, f: NativeFn) {
        self.accessor(o, name, Some(f), None);
    }

    pub fn accessor(&mut self, o: Obj, name: &str, get: Option<NativeFn>, set: Option<NativeFn>) {
        let n = Self::shown_name(name);
        let g = get.map(|f| self.native_fn(&format!("get {n}"), 0, false, Value::Undefined, f));
        let s = set.map(|f| self.native_fn(&format!("set {n}"), 1, false, Value::Undefined, f));
        let k = self.named_key(name);
        self.heap.get_mut(o).props.put(k, pair(g, s), C);
    }

    pub fn constant(&mut self, o: Obj, name: &str, v: impl Into<Value>) {
        let k = self.named_key(name);
        self.def(o, k, v.into(), 0);
    }

    pub fn tag(&mut self, o: Obj, name: &str) {
        self.def(o, Key::sym(SYM_TO_STRING_TAG), name.into(), C);
    }

    /// Kurucu; ilkörneğe ve genel nesneye bağlanır.
    pub fn class(&mut self, name: &str, len: u32, proto: Obj, f: NativeFn) -> Obj {
        let c = self.native_fn(name, len, true, Value::Undefined, f);
        self.def(c, Key::atom(a::PROTOTYPE), proto.into(), 0);
        self.def(proto, Key::atom(a::CONSTRUCTOR), c.into(), HIDDEN);
        self.expose(name, c);
        c
    }

    pub fn expose(&mut self, name: &str, v: impl Into<Value>) {
        let k = self.named_key(name);
        self.def(self.global, k, v.into(), HIDDEN);
    }

    pub fn need_new(&mut self, a: &Args, name: &str) -> Res<()> {
        if a.is_new() { Ok(()) } else { Err(self.type_error(&format!("constructor {name} requires 'new'"))) }
    }

    pub fn plain(&mut self) -> Obj {
        self.add(self.p.object, Kind::Plain)
    }

    pub fn need_obj(&mut self, v: &Value, what: &str) -> Res<Obj> {
        v.obj().ok_or_else(|| self.type_error(&format!("{what} is not an object")))
    }

    /// Çözücü işlev çifti
    pub fn wrap_str(&mut self, a: &Args) -> Res<JsStr> {
        if a.this.is_nullish() {
            return Err(self.type_error("String.prototype method called on null or undefined"));
        }
        self.to_str(&a.this)
    }
}

pub fn freeze(vm: &mut Vm, o: Obj) {
    let _ = set_integrity(vm, o, true);
}

fn set_integrity(vm: &mut Vm, o: Obj, frozen: bool) -> Res<bool> {
    if !vm.prevent_extensions(o)? {
        return Ok(false);
    }
    for k in vm.own_keys(o)? {
        let mut d = crate::object::Desc { c: Some(false), ..Default::default() };
        if frozen {
            let Some(e) = vm.get_own(o, k)? else { continue };
            if e.accessor().is_none() {
                d.w = Some(false);
            }
        }
        if !vm.define(o, k, d)? {
            return Err(vm.type_error("cannot redefine property"));
        }
    }
    Ok(true)
}

fn test_integrity(vm: &mut Vm, o: Obj, frozen: bool) -> Res<bool> {
    if vm.is_extensible(o)? {
        return Ok(false);
    }
    for k in vm.own_keys(o)? {
        if let Some(e) = vm.get_own(o, k)?
            && (e.flags & C != 0 || frozen && e.accessor().is_none() && e.flags & W != 0)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Sözün çözücü ve reddedicisi; yalnızca ilki geçerlidir.
pub fn resolvers(vm: &mut Vm, p: Obj) -> (Value, Value) {
    let state = vm.array(Vec::from([p.into(), false.into()]));
    fn take(vm: &mut Vm, a: &Args) -> Option<Obj> {
        let Kind::Native { data: Value::Obj(s), .. } = vm.heap.get(a.func).kind else {
            return None;
        };
        let Kind::Array(ar) = &mut vm.heap.get_mut(s).kind else {
            return None;
        };
        if core::mem::replace(&mut ar.dense[1], true.into()).truthy() { None } else { ar.dense[0].obj() }
    }
    let ok = vm.native_fn("", 1, false, state.into(), |vm, a| {
        if let Some(p) = take(vm, a) {
            vm.resolve(p, a.get(0));
        }
        Ok(Value::Undefined)
    });
    let no = vm.native_fn("", 1, false, state.into(), |vm, a| {
        if let Some(p) = take(vm, a) {
            vm.reject(p, a.get(0));
        }
        Ok(Value::Undefined)
    });
    (ok.into(), no.into())
}

pub fn install(vm: &mut Vm) {
    let bare = |vm: &mut Vm, proto: Option<Obj>, kind| vm.heap.add(Object { proto, extensible: true, props: Props::default(), kind, lazy: false });
    let object = bare(vm, None, Kind::Plain);
    vm.p.object = object;
    vm.p.function = bare(vm, Some(object), Kind::Native { f: |_, _| Ok(Value::Undefined), ctor: false, data: Value::Undefined });
    let fp = vm.p.function;
    vm.def(fp, Key::atom(a::LENGTH), Value::Num(0.0), C);
    vm.def(fp, Key::atom(a::NAME), "".into(), C);
    vm.global = vm.plain();
    let g = vm.global;
    vm.def(g, Key::atom(a::GLOBAL_THIS), g.into(), HIDDEN);
    vm.constant(g, "undefined", Value::Undefined);
    vm.constant(g, "NaN", f64::NAN);
    vm.constant(g, "Infinity", f64::INFINITY);
    let natives = vm.plain();
    vm.p.iterator = vm.plain();
    vm.p.async_iterator = vm.plain();
    install_object(vm);
    install_function(vm);
    install_symbol(vm);
    install_errors(vm);
    install_reflect(vm);
    install_generators(vm);
    install_promise(vm, natives);
    array::install(vm, natives);
    text::install(vm, natives);
    math::install(vm, natives);
    collections::install(vm, natives);
    binary::install(vm, natives);
    date::install(vm);
    json::install(vm, natives);

    // Söz dizimi hatası olursa sınamalarda görülür
    vm.method(natives, "def", 2, |vm, a| {
        let (Value::Obj(to), Value::Obj(from)) = (a.get(0), a.get(1)) else {
            return Ok(Value::Undefined);
        };
        for k in vm.own_keys(from)? {
            if let Some(e) = vm.own(from, k) {
                let f = if e.accessor().is_some() { C } else { HIDDEN };
                vm.heap.get_mut(to).props.put(k, e.value, f);
            }
        }
        Ok(Value::Obj(to))
    });
    vm.method(natives, "constructor", 1, |vm, a| Ok(vm.constructor(&a.get(0)).into()));
    vm.method(natives, "proto", 1, |vm, a| {
        let t = vm.to_str(&a.get(0))?;
        let p = &vm.p;
        let list = [("iterator", p.iterator), ("asyncIterator", p.async_iterator), ("typed", p.typed), ("asyncGenerator", p.async_generator)];
        Ok(list.iter().find(|x| t.eq_str(x.0)).map_or(Value::Undefined, |x| x.1.into()))
    });
    let f = vm.compile("prelude.js", include_str!("../prelude.js"), true);
    let r = match f {
        Ok(f) => vm.call_top(&f.into(), g.into(), &[]).and_then(|f| vm.call_top(&f, Value::Undefined, &[natives.into()])),
        Err(e) => Err(e),
    };
    if let Err(e) = r {
        panic!("prelude.js: {}", vm.describe_error(&e));
    }
    install_intl(vm);
}

impl Vm {
    /// intl.js'in yardımcıları; ilk çağrıda derlenir.
    fn intl(&mut self) -> Res<Obj> {
        if let Some(o) = self.intl {
            return Ok(o);
        }
        let offset = self.native_fn("offset", 1, false, Value::Undefined, |vm, a| {
            let t = vm.to_num(&a.get(0))?;
            Ok(vm.host.offset(t).into())
        });
        let sys: JsStr = self.host.locale().into();
        let g = self.global;
        let f = self.compile("intl.js", include_str!("../intl.js"), true)?;
        let f = self.call_top(&f.into(), g.into(), &[])?;
        let Value::Obj(o) = self.call_top(&f, Value::Undefined, &[Value::Str(sys), offset.into()])? else {
            return Err(self.type_error("Intl is not available"));
        };
        self.intl = Some(o);
        Ok(o)
    }

    fn intl_call(&mut self, name: &str, args: &[Value]) -> Res<Value> {
        let o = self.intl()?;
        let f = self.get_name(o, name)?;
        self.call_top(&f, Value::Undefined, args)
    }
}

fn install_intl(vm: &mut Vm) {
    let g = vm.global;
    vm.accessor(
        g,
        "Intl",
        Some(|vm, _| {
            vm.nested(|vm| {
                let o = vm.intl()?;
                let v = vm.get_name(o, "Intl")?;
                let g = vm.global;
                vm.def_name(g, "Intl", v.clone());
                Ok(v)
            })
        }),
        Some(|vm, a| {
            let g = vm.global;
            vm.def_name(g, "Intl", a.get(0));
            Ok(Value::Undefined)
        }),
    );
    let p = vm.p.number;
    vm.method(p, "toLocaleString", 0, |vm, a| {
        let x = vm.this_num(a)?;
        vm.nested(|vm| vm.intl_call("number", &[x.into(), a.get(0), a.get(1)]))
    });
    let p = vm.p.date;
    fn date(vm: &mut Vm, a: &Args, kind: &str) -> Res<Value> {
        let t = vm.date_of(&a.this)?;
        vm.nested(|vm| vm.intl_call("date", &[t.into(), a.get(0), a.get(1), kind.into()]))
    }
    vm.method(p, "toLocaleString", 0, |vm, a| date(vm, a, "any"));
    vm.method(p, "toLocaleDateString", 0, |vm, a| date(vm, a, "date"));
    vm.method(p, "toLocaleTimeString", 0, |vm, a| date(vm, a, "time"));
}

fn install_object(vm: &mut Vm) {
    let p = vm.p.object;
    vm.method(p, "hasOwnProperty", 1, |vm, a| {
        let k = vm.key(&a.get(0))?;
        let o = vm.to_object(&a.this)?;
        Ok(vm.get_own(o, k)?.is_some().into())
    });
    vm.method(p, "isPrototypeOf", 1, |vm, a| {
        let Value::Obj(v) = a.get(0) else {
            return Ok(false.into());
        };
        let o = vm.to_object(&a.this)?;
        let mut c = vm.get_proto(v)?;
        while let Some(x) = c {
            if x == o {
                return Ok(true.into());
            }
            c = vm.get_proto(x)?;
        }
        Ok(false.into())
    });
    vm.method(p, "propertyIsEnumerable", 1, |vm, a| {
        let k = vm.key(&a.get(0))?;
        let o = vm.to_object(&a.this)?;
        Ok(vm.get_own(o, k)?.is_some_and(|e| e.flags & EN != 0).into())
    });
    vm.method(p, "toString", 0, |vm, a| {
        let o = match &a.this {
            Value::Undefined => return Ok("[object Undefined]".into()),
            Value::Null => return Ok("[object Null]".into()),
            v => vm.to_object(v)?,
        };
        let array = vm.is_array(&o.into())?;
        let base = match &vm.heap.get(o).kind {
            _ if array => "Array",
            Kind::Arguments => "Arguments",
            Kind::Error => "Error",
            Kind::Wrap(Value::Bool(_)) => "Boolean",
            Kind::Wrap(Value::Num(_)) => "Number",
            Kind::Wrap(Value::Str(_)) => "String",
            Kind::Date(_) => "Date",
            Kind::RegExp(..) => "RegExp",
            _ if vm.callable(&o.into()) => "Function",
            _ => "Object",
        };
        let t = vm.get(o, Key::sym(SYM_TO_STRING_TAG))?;
        Ok(Value::Str(match t {
            Value::Str(s) => format!("[object {s}]").into(),
            _ => format!("[object {base}]").into(),
        }))
    });
    vm.method(p, "toLocaleString", 0, |vm, a| {
        let f = vm.get_v(&a.this, Key::atom(a::TO_STRING))?;
        vm.call(&f, a.this.clone(), &[])
    });
    vm.method(p, "valueOf", 0, |vm, a| vm.to_object(&a.this).map(Value::Obj));
    vm.accessor(
        p,
        "__proto__",
        Some(|vm, a| {
            let o = vm.to_object(&a.this)?;
            Ok(vm.get_proto(o)?.map_or(Value::Null, Value::Obj))
        }),
        Some(|vm, a| {
            if a.this.is_nullish() {
                return Err(vm.type_error("Object.prototype.__proto__ called on null or undefined"));
            }
            let Value::Obj(o) = a.this else {
                return Ok(Value::Undefined);
            };
            let to = match a.get(0) {
                Value::Obj(p) => Some(p),
                Value::Null => None,
                _ => return Ok(Value::Undefined),
            };
            if !vm.set_proto(o, to)? {
                return Err(vm.type_error("cannot set prototype"));
            }
            Ok(Value::Undefined)
        }),
    );
    vm.method(p, "__defineGetter__", 2, |vm, a| define_half(vm, a, true));
    vm.method(p, "__defineSetter__", 2, |vm, a| define_half(vm, a, false));
    vm.method(p, "__lookupGetter__", 1, |vm, a| lookup_half(vm, a, true));
    vm.method(p, "__lookupSetter__", 1, |vm, a| lookup_half(vm, a, false));

    let c = vm.class("Object", 1, p, |vm, a| {
        if a.is_new() && !a.new_target.strict_eq(&a.func.into()) {
            let p = vm.proto_from(&a.new_target, vm.p.object)?;
            return Ok(vm.add(p, Kind::Plain).into());
        }
        let v = a.get(0);
        if v.is_nullish() { Ok(vm.object().into()) } else { vm.to_object(&v).map(Value::Obj) }
    });
    vm.method(c, "getPrototypeOf", 1, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        Ok(vm.get_proto(o)?.map_or(Value::Null, Value::Obj))
    });
    vm.method(c, "setPrototypeOf", 2, |vm, a| {
        let v = a.get(0);
        if v.is_nullish() {
            return Err(vm.type_error("Object.setPrototypeOf called on null or undefined"));
        }
        let p = proto_arg(vm, &a.get(1))?;
        if let Value::Obj(o) = v
            && !vm.set_proto(o, p)?
        {
            return Err(vm.type_error("cannot set prototype"));
        }
        Ok(v)
    });
    vm.method(c, "create", 2, |vm, a| {
        let p = proto_arg(vm, &a.get(0))?;
        let o = vm.object();
        vm.heap.get_mut(o).proto = p;
        if !a.get(1).is_undefined() {
            define_all(vm, o, &a.get(1))?;
        }
        Ok(o.into())
    });
    vm.method(c, "defineProperty", 3, |vm, a| {
        let o = vm.need_obj(&a.get(0), "Object.defineProperty target")?;
        let k = vm.key(&a.get(1))?;
        let d = vm.need_obj(&a.get(2), "property descriptor")?;
        let d = vm.to_desc(d)?;
        if !vm.define(o, k, d)? {
            let m = format!("cannot redefine property: {}", vm.key_text(k));
            return Err(vm.type_error(&m));
        }
        Ok(o.into())
    });
    vm.method(c, "defineProperties", 2, |vm, a| {
        let o = vm.need_obj(&a.get(0), "Object.defineProperties target")?;
        define_all(vm, o, &a.get(1))?;
        Ok(o.into())
    });
    vm.method(c, "getOwnPropertyDescriptor", 2, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let k = vm.key(&a.get(1))?;
        Ok(vm.own_desc(o, k)?.map_or(Value::Undefined, |d| vm.from_desc(&d)))
    });
    vm.method(c, "getOwnPropertyDescriptors", 1, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let out = vm.object();
        for k in vm.own_keys(o)? {
            if let Some(d) = vm.own_desc(o, k)? {
                let v = vm.from_desc(&d);
                vm.def(out, k, v, ALL);
            }
        }
        Ok(out.into())
    });
    vm.method(c, "getOwnPropertyNames", 1, |vm, a| names(vm, a, false));
    vm.method(c, "getOwnPropertySymbols", 1, |vm, a| names(vm, a, true));
    vm.method(c, "keys", 1, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let v = vm.enumerable_keys(o)?.into_iter().map(|k| vm.key_value(k)).collect();
        Ok(vm.array(v).into())
    });
    vm.method(c, "values", 1, |vm, a| list_props(vm, a, false));
    vm.method(c, "entries", 1, |vm, a| list_props(vm, a, true));
    vm.method(c, "assign", 2, |vm, a| {
        let to = vm.to_object(&a.get(0))?;
        for s in a.args.iter().skip(1) {
            if s.is_nullish() {
                continue;
            }
            let src = vm.to_object(s)?;
            for k in vm.own_keys(src)? {
                if vm.get_own(src, k)?.is_some_and(|e| e.flags & EN != 0) {
                    let v = vm.get(src, k)?;
                    vm.put(to, k, v)?;
                }
            }
        }
        Ok(to.into())
    });
    vm.method(c, "is", 2, |_, a| Ok(a.get(0).same_value(&a.get(1)).into()));
    vm.method(c, "hasOwn", 2, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let k = vm.key(&a.get(1))?;
        Ok(vm.get_own(o, k)?.is_some().into())
    });
    vm.method(c, "preventExtensions", 1, |vm, a| {
        if let Value::Obj(o) = a.get(0)
            && !vm.prevent_extensions(o)?
        {
            return Err(vm.type_error("cannot prevent extensions"));
        }
        Ok(a.get(0))
    });
    vm.method(c, "isExtensible", 1, |vm, a| Ok(a.get(0).obj().map(|o| vm.is_extensible(o)).transpose()?.unwrap_or(false).into()));
    vm.method(c, "freeze", 1, |vm, a| integrity(vm, a, true));
    vm.method(c, "seal", 1, |vm, a| integrity(vm, a, false));
    vm.method(c, "isFrozen", 1, |vm, a| Ok(a.get(0).obj().map(|o| test_integrity(vm, o, true)).transpose()?.unwrap_or(true).into()));
    vm.method(c, "isSealed", 1, |vm, a| Ok(a.get(0).obj().map(|o| test_integrity(vm, o, false)).transpose()?.unwrap_or(true).into()));
}

fn define_half(vm: &mut Vm, a: &Args, get: bool) -> Res<Value> {
    let o = vm.to_object(&a.this)?;
    if !vm.callable(&a.get(1)) {
        return Err(vm.type_error("getter or setter must be a function"));
    }
    let k = vm.key(&a.get(0))?;
    let f = Some(a.get(1).obj());
    let mut d = crate::object::Desc { e: Some(true), c: Some(true), ..Default::default() };
    if get {
        d.get = f
    } else {
        d.set = f
    }
    if !vm.define(o, k, d)? {
        return Err(vm.type_error("cannot redefine property"));
    }
    Ok(Value::Undefined)
}

fn lookup_half(vm: &mut Vm, a: &Args, get: bool) -> Res<Value> {
    let mut c = Some(vm.to_object(&a.this)?);
    let k = vm.key(&a.get(0))?;
    while let Some(o) = c {
        if let Some(e) = vm.get_own(o, k)? {
            return Ok(e.accessor().and_then(|x| if get { x.0 } else { x.1 }).map_or(Value::Undefined, Value::Obj));
        }
        c = vm.get_proto(o)?;
    }
    Ok(Value::Undefined)
}

fn integrity(vm: &mut Vm, a: &Args, frozen: bool) -> Res<Value> {
    if let Value::Obj(o) = a.get(0) {
        if frozen && matches!(vm.heap.get(o).kind, Kind::Typed { len, .. } if len > 0) {
            return Err(vm.type_error("cannot freeze array buffer views with elements"));
        }
        if !set_integrity(vm, o, frozen)? {
            return Err(vm.type_error("cannot prevent extensions"));
        }
    }
    Ok(a.get(0))
}

fn proto_arg(vm: &mut Vm, v: &Value) -> Res<Option<Obj>> {
    match v {
        Value::Obj(p) => Ok(Some(*p)),
        Value::Null => Ok(None),
        _ => Err(vm.type_error("object prototype may only be an Object or null")),
    }
}

fn define_all(vm: &mut Vm, o: Obj, props: &Value) -> Res<()> {
    let src = vm.to_object(props)?;
    let mut list = Vec::new();
    for k in vm.own_keys(src)? {
        if vm.get_own(src, k)?.is_some_and(|e| e.flags & EN != 0) {
            let v = vm.get(src, k)?;
            let d = vm.need_obj(&v, "property descriptor")?;
            list.push((k, vm.to_desc(d)?));
        }
    }
    for (k, d) in list {
        if !vm.define(o, k, d)? {
            let m = format!("cannot redefine property: {}", vm.key_text(k));
            return Err(vm.type_error(&m));
        }
    }
    Ok(())
}

fn names(vm: &mut Vm, a: &Args, symbols: bool) -> Res<Value> {
    let o = vm.to_object(&a.get(0))?;
    let v = vm.own_keys(o)?.into_iter().filter(|k| k.as_sym().is_some() == symbols).map(|k| vm.key_value(k)).collect();
    Ok(vm.array(v).into())
}

fn list_props(vm: &mut Vm, a: &Args, pairs: bool) -> Res<Value> {
    let o = vm.to_object(&a.get(0))?;
    let mut out = Vec::new();
    for k in vm.own_keys(o)? {
        if k.as_sym().is_some() || vm.get_own(o, k)?.is_none_or(|e| e.flags & EN == 0) {
            continue;
        }
        let v = vm.get(o, k)?;
        out.push(if pairs {
            let k = vm.key_value(k);
            vm.array(Vec::from([k, v])).into()
        } else {
            v
        });
    }
    Ok(vm.array(out).into())
}

fn install_function(vm: &mut Vm) {
    let p = vm.p.function;
    let nop: NativeFn = |_, _| Ok(Value::Undefined);
    // Bu ikisini sanal makine kendisi yürütür (bkz. `begin_call`)
    let f = vm.native_fn("call", 1, false, Value::Hole, nop);
    vm.def_hidden(p, "call", f);
    let mark = vm.heap.cell(Value::Undefined);
    let f = vm.native_fn("apply", 2, false, Value::Cell(mark), nop);
    vm.def_hidden(p, "apply", f);
    vm.method(p, "bind", 1, |vm, a| {
        let t = a.this.clone();
        if !vm.callable(&t) {
            return Err(vm.type_error("Bind must be called on a function"));
        }
        let Value::Obj(target) = t else { return Ok(t) };
        let args: Vec<Value> = a.args.iter().skip(1).cloned().collect();
        let n = args.len() as f64;
        let proto = vm.get_proto(target)?;
        let o = vm.add(vm.p.function, Kind::Bound { target, this: a.get(0), args });
        vm.heap.get_mut(o).proto = proto;
        let mut len = 0.0;
        if vm.get_own(target, Key::atom(a::LENGTH))?.is_some()
            && let Value::Num(x) = vm.get(target, Key::atom(a::LENGTH))?
        {
            len = if x.is_nan() { 0.0 } else { (libm::trunc(x) - n).max(0.0) };
        }
        let name = match vm.get(target, Key::atom(a::NAME))? {
            Value::Str(s) => s,
            _ => JsStr::empty(),
        };
        vm.def(o, Key::atom(a::LENGTH), Value::Num(len), C);
        vm.def(o, Key::atom(a::NAME), JsStr::new("bound ").concat(&name).into(), C);
        Ok(o.into())
    });
    vm.method(p, "toString", 0, |vm, a| {
        if !vm.callable(&a.this) {
            return Err(vm.type_error("Function.prototype.toString requires that 'this' be a Function"));
        }
        let Value::Obj(o) = a.this else {
            return Ok(Value::Undefined);
        };
        if let Kind::Function(c) = &vm.heap.get(o).kind
            && !c.code.source.native
        {
            let (s, e) = c.code.span;
            return Ok(c.code.source.text.get(s..e).unwrap_or_default().into());
        }
        let n = match vm.own(o, Key::atom(a::NAME)) {
            Some(Entry { value: Value::Str(s), .. }) => format!("{s}"),
            _ => String::new(),
        };
        Ok(Value::Str(format!("function {n}() {{ [native code] }}").into()))
    });
    let h = vm.native_fn("[Symbol.hasInstance]", 1, false, Value::Undefined, |vm, a| Ok(vm.has_instance(&a.this, &a.get(0))?.into()));
    vm.def(p, Key::sym(SYM_HAS_INSTANCE), h.into(), 0);
    vm.p.has_instance = h;
    // `arguments` ve `caller`: katı işlevlerde yasak
    let thrower = vm.native_fn("", 0, false, Value::Undefined, |vm, _| Err(vm.type_error("'caller', 'callee', and 'arguments' may not be accessed on strict mode functions")));
    for n in [a::LENGTH, a::NAME] {
        if let Some(e) = vm.heap.get_mut(thrower).props.get_mut(Key::atom(n)) {
            e.flags = 0;
        }
    }
    vm.heap.get_mut(thrower).extensible = false;
    for n in [a::ARGUMENTS, a::CALLER] {
        vm.heap.get_mut(p).props.put(Key::atom(n), pair(Some(thrower), Some(thrower)), C);
    }
    vm.class("Function", 1, p, |vm, a| make_function(vm, a, "function", vm.p.function));

    let fp = vm.p.function;
    let list: [(&str, NativeFn); 3] = [
        ("AsyncFunction", |vm, a| make_function(vm, a, "async function", vm.p.async_function)),
        ("GeneratorFunction", |vm, a| make_function(vm, a, "function*", vm.p.generator_function)),
        ("AsyncGeneratorFunction", |vm, a| make_function(vm, a, "async function*", vm.p.async_generator_function)),
    ];
    let mut out = [Obj(0); 3];
    for (i, (name, f)) in list.into_iter().enumerate() {
        let p = vm.add(fp, Kind::Plain);
        let c = vm.native_fn(name, 1, true, Value::Undefined, f);
        let k = Key::atom(vm.names.str("Function"));
        if let Some(Value::Obj(f)) = vm.own(vm.global, k).map(|e| e.value) {
            vm.heap.get_mut(c).proto = Some(f);
        }
        vm.def(c, Key::atom(a::PROTOTYPE), p.into(), 0);
        vm.def(p, Key::atom(a::CONSTRUCTOR), c.into(), C);
        vm.tag(p, name);
        out[i] = p;
    }
    (vm.p.async_function, vm.p.generator_function, vm.p.async_generator_function) = (out[0], out[1], out[2]);
}

fn make_function(vm: &mut Vm, a: &Args, head: &str, proto: Obj) -> Res<Value> {
    let mut args = Vec::new();
    for v in &a.args {
        args.push(format!("{}", vm.to_str(v)?));
    }
    let body = args.pop().unwrap_or_default();
    let params = args.join(",");
    // Parametreler ve gövde birbirine karışamaz: ayrı ayrı da geçerli olmalılar
    vm.function_from(&format!("{head} anonymous({params}\n) {{\n}}"))?;
    vm.function_from(&format!("{head} anonymous(\n) {{\n{body}\n}}"))?;
    let f = vm.function_from(&format!("{head} anonymous({params}\n) {{\n{body}\n}}"))?;
    let nt = if a.is_new() { a.new_target.clone() } else { a.func.into() };
    let p = vm.proto_from(&nt, proto)?;
    vm.heap.get_mut(f).proto = Some(p);
    Ok(f.into())
}

impl Vm {
    fn def_hidden(&mut self, o: Obj, name: &str, v: Obj) {
        let k = self.named_key(name);
        self.def(o, k, v.into(), HIDDEN);
    }

    fn this_symbol(&mut self, v: &Value) -> Res<u32> {
        if let Value::Sym(s) = v {
            return Ok(*s);
        }
        if let Value::Obj(o) = v
            && let Kind::Wrap(Value::Sym(s)) = self.heap.get(*o).kind
        {
            return Ok(s);
        }
        Err(self.type_error("not a symbol"))
    }
}

fn install_symbol(vm: &mut Vm) {
    let p = vm.plain();
    vm.p.symbol = p;
    let c = vm.class("Symbol", 0, p, |vm, a| {
        if a.is_new() {
            return Err(vm.type_error("Symbol is not a constructor"));
        }
        let text = if a.get(0).is_undefined() { None } else { Some(vm.to_str(&a.get(0))?) };
        vm.symbols.push(SymInfo { text, private: false, registered: false });
        Ok(Value::Sym(vm.symbols.len() as u32 - 1))
    });
    for (i, s) in SYMBOLS.iter().enumerate() {
        vm.constant(c, s, Value::Sym(i as u32));
    }
    vm.method(c, "for", 1, |vm, a| {
        let s = vm.to_str(&a.get(0))?;
        if let Some(e) = vm.registry.iter().find(|e| e.0 == s) {
            return Ok(Value::Sym(e.1));
        }
        vm.symbols.push(SymInfo { text: Some(s.clone()), private: false, registered: true });
        let n = vm.symbols.len() as u32 - 1;
        vm.registry.push((s, n));
        Ok(Value::Sym(n))
    });
    vm.method(c, "keyFor", 1, |vm, a| {
        let Value::Sym(s) = a.get(0) else {
            return Err(vm.type_error("not a symbol"));
        };
        Ok(vm.registry.iter().find(|e| e.1 == s).map_or(Value::Undefined, |e| e.0.clone().into()))
    });
    vm.method(p, "toString", 0, |vm, a| {
        let s = vm.this_symbol(&a.this)?;
        Ok(Value::Str(vm.key_text(Key::sym(s)).into()))
    });
    vm.method(p, "valueOf", 0, |vm, a| vm.this_symbol(&a.this).map(Value::Sym));
    vm.getter(p, "description", |vm, a| {
        let s = vm.this_symbol(&a.this)?;
        Ok(vm.symbols[s as usize].text.clone().map_or(Value::Undefined, Value::Str))
    });
    let f = vm.native_fn("[Symbol.toPrimitive]", 1, false, Value::Undefined, |vm, a| vm.this_symbol(&a.this).map(Value::Sym));
    vm.def(p, Key::sym(SYM_TO_PRIMITIVE), f.into(), C);
    vm.tag(p, "Symbol");
}

fn make_error(vm: &mut Vm, a: &Args, default: Obj, message: usize) -> Res<Obj> {
    let nt = if a.is_new() { a.new_target.clone() } else { a.func.into() };
    let p = vm.proto_from(&nt, default)?;
    let o = vm.add(p, Kind::Error);
    let m = a.get(message);
    if !m.is_undefined() {
        let m = vm.to_str(&m)?;
        vm.def(o, Key::atom(a::MESSAGE), m.into(), HIDDEN);
    }
    if let Value::Obj(opts) = a.get(message + 1)
        && vm.has(opts, Key::atom(a::CAUSE))?
    {
        let v = vm.get(opts, Key::atom(a::CAUSE))?;
        vm.def(o, Key::atom(a::CAUSE), v, HIDDEN);
    }
    vm.set_stack(o);
    Ok(o)
}

fn install_errors(vm: &mut Vm) {
    let p = vm.plain();
    vm.p.error = p;
    let base = vm.class("Error", 1, p, |vm, a| make_error(vm, a, vm.p.error, 0).map(Value::Obj));
    vm.def(p, Key::atom(a::NAME), "Error".into(), HIDDEN);
    vm.def(p, Key::atom(a::MESSAGE), "".into(), HIDDEN);
    vm.method(p, "toString", 0, |vm, a| {
        let o = vm.need_obj(&a.this, "Error.prototype.toString receiver")?;
        let n = vm.get(o, Key::atom(a::NAME))?;
        let n = if n.is_undefined() { "Error".into() } else { vm.to_str(&n)? };
        let m = vm.get(o, Key::atom(a::MESSAGE))?;
        let m = if m.is_undefined() { JsStr::empty() } else { vm.to_str(&m)? };
        Ok(Value::Str(if n.is_empty() {
            m
        } else if m.is_empty() {
            n
        } else {
            n.concat(&": ".into()).concat(&m)
        }))
    });
    vm.method(base, "captureStackTrace", 2, |vm, a| {
        if let Value::Obj(o) = a.get(0) {
            vm.set_stack(o);
        }
        Ok(Value::Undefined)
    });
    vm.method(base, "isError", 1, |vm, a| Ok(a.get(0).obj().is_some_and(|o| matches!(vm.heap.get(o).kind, Kind::Error)).into()));
    let list: [(&str, NativeFn); 6] = [
        ("TypeError", |vm, a| make_error(vm, a, vm.p.type_error, 0).map(Value::Obj)),
        ("RangeError", |vm, a| make_error(vm, a, vm.p.range_error, 0).map(Value::Obj)),
        ("SyntaxError", |vm, a| make_error(vm, a, vm.p.syntax_error, 0).map(Value::Obj)),
        ("ReferenceError", |vm, a| make_error(vm, a, vm.p.reference_error, 0).map(Value::Obj)),
        ("EvalError", |vm, a| make_error(vm, a, vm.p.eval_error, 0).map(Value::Obj)),
        ("URIError", |vm, a| make_error(vm, a, vm.p.uri_error, 0).map(Value::Obj)),
    ];
    let mut out = Vec::new();
    for (name, f) in list {
        out.push(sub_error(vm, name, 1, base, f));
    }
    let q = &mut vm.p;
    [q.type_error, q.range_error, q.syntax_error, q.reference_error, q.eval_error, q.uri_error] = out[..].try_into().unwrap_or([p; 6]);
    sub_error(vm, "AggregateError", 2, base, |vm, a| {
        let d = vm.get_name(a.func, "prototype")?.obj().unwrap_or(vm.p.error);
        let o = make_error(vm, a, d, 1)?;
        let list = vm.collect_iter(&a.get(0))?;
        let l = vm.array(list);
        vm.def(o, Key::atom(a::ERRORS), l.into(), HIDDEN);
        Ok(o.into())
    });
}

fn sub_error(vm: &mut Vm, name: &str, len: u32, base: Obj, f: NativeFn) -> Obj {
    let p = vm.add(vm.p.error, Kind::Plain);
    let c = vm.class(name, len, p, f);
    vm.heap.get_mut(c).proto = Some(base);
    vm.def(p, Key::atom(a::NAME), name.into(), HIDDEN);
    vm.def(p, Key::atom(a::MESSAGE), "".into(), HIDDEN);
    p
}

fn install_reflect(vm: &mut Vm) {
    let r = vm.plain();
    vm.expose("Reflect", r);
    vm.tag(r, "Reflect");
    fn target(vm: &mut Vm, a: &Args) -> Res<Obj> {
        vm.need_obj(&a.get(0), "Reflect target")
    }
    vm.method(r, "apply", 3, |vm, a| {
        if !vm.callable(&a.get(0)) {
            return Err(vm.type_error("Reflect.apply target is not a function"));
        }
        let args = vm.list_from(&a.get(2))?;
        vm.call(&a.get(0), a.get(1), &args)
    });
    vm.method(r, "construct", 2, |vm, a| {
        let nt = if a.args.len() > 2 { a.get(2) } else { a.get(0) };
        if !vm.constructor(&a.get(0)) || !vm.constructor(&nt) {
            return Err(vm.type_error("Reflect.construct target is not a constructor"));
        }
        let args = vm.list_from(&a.get(1))?;
        vm.construct(&a.get(0), &args, Some(nt))
    });
    vm.method(r, "defineProperty", 3, |vm, a| {
        let o = target(vm, a)?;
        let k = vm.key(&a.get(1))?;
        let d = vm.need_obj(&a.get(2), "property descriptor")?;
        let d = vm.to_desc(d)?;
        Ok(vm.define(o, k, d)?.into())
    });
    vm.method(r, "deleteProperty", 2, |vm, a| {
        let o = target(vm, a)?;
        let k = vm.key(&a.get(1))?;
        Ok(vm.delete(o, k)?.into())
    });
    vm.method(r, "get", 2, |vm, a| {
        let o = target(vm, a)?;
        let k = vm.key(&a.get(1))?;
        let this = if a.args.len() > 2 { a.get(2) } else { o.into() };
        vm.get_for(o, k, &this)
    });
    vm.method(r, "set", 3, |vm, a| {
        let o = target(vm, a)?;
        let k = vm.key(&a.get(1))?;
        let this = if a.args.len() > 3 { a.get(3) } else { o.into() };
        Ok(vm.set_for(o, k, a.get(2), &this)?.into())
    });
    vm.method(r, "has", 2, |vm, a| {
        let o = target(vm, a)?;
        let k = vm.key(&a.get(1))?;
        Ok(vm.has(o, k)?.into())
    });
    vm.method(r, "getOwnPropertyDescriptor", 2, |vm, a| {
        let o = target(vm, a)?;
        let k = vm.key(&a.get(1))?;
        Ok(vm.own_desc(o, k)?.map_or(Value::Undefined, |d| vm.from_desc(&d)))
    });
    vm.method(r, "getPrototypeOf", 1, |vm, a| {
        let o = target(vm, a)?;
        Ok(vm.get_proto(o)?.map_or(Value::Null, Value::Obj))
    });
    vm.method(r, "setPrototypeOf", 2, |vm, a| {
        let o = target(vm, a)?;
        let p = proto_arg(vm, &a.get(1))?;
        Ok(vm.set_proto(o, p)?.into())
    });
    vm.method(r, "isExtensible", 1, |vm, a| {
        let o = target(vm, a)?;
        Ok(vm.is_extensible(o)?.into())
    });
    vm.method(r, "preventExtensions", 1, |vm, a| {
        let o = target(vm, a)?;
        Ok(vm.prevent_extensions(o)?.into())
    });
    vm.method(r, "ownKeys", 1, |vm, a| {
        let o = target(vm, a)?;
        let v = vm.own_keys(o)?.into_iter().map(|k| vm.key_value(k)).collect();
        Ok(vm.array(v).into())
    });

    fn proxy(vm: &mut Vm, a: &Args) -> Res<Obj> {
        let (Value::Obj(t), Value::Obj(h)) = (a.get(0), a.get(1)) else {
            return Err(vm.type_error("cannot create proxy with a non-object as target or handler"));
        };
        let (f, c) = (vm.callable(&t.into()), vm.constructor(&t.into()));
        Ok(vm.heap.add(Object { proto: None, extensible: true, props: Props::default(), kind: Kind::Proxy(Some((t, h)), f, c), lazy: false }))
    }
    let c = vm.native_fn("Proxy", 2, true, Value::Undefined, |vm, a| {
        vm.need_new(a, "Proxy")?;
        proxy(vm, a).map(Value::Obj)
    });
    vm.expose("Proxy", c);
    vm.method(c, "revocable", 2, |vm, a| {
        let p = proxy(vm, a)?;
        let f = vm.native_fn("", 0, false, p.into(), |vm, a| {
            if let Kind::Native { data, .. } = &mut vm.heap.get_mut(a.func).kind
                && let Value::Obj(p) = core::mem::take(data)
                && let Kind::Proxy(x, ..) = &mut vm.heap.get_mut(p).kind
            {
                *x = None;
            }
            Ok(Value::Undefined)
        });
        let o = vm.object();
        vm.def(o, Key::atom(a::PROXY), p.into(), ALL);
        vm.def(o, Key::atom(a::REVOKE), f.into(), ALL);
        Ok(o.into())
    });

    let g = vm.global;
    vm.method(g, "eval", 1, |vm, a| {
        let Value::Str(s) = a.get(0) else {
            return Ok(a.get(0));
        };
        vm.nested(|vm| {
            let f = vm.compile_as("eval", &format!("{s}"), false, true)?;
            vm.call_top(&f.into(), vm.global.into(), &[])
        })
    });
}

fn install_generators(vm: &mut Vm) {
    let p = vm.add(vm.p.iterator, Kind::Plain);
    vm.p.generator = p;
    vm.method(p, "next", 1, |vm, a| vm.generator_resume(&a.this, 0, a.get(0)));
    vm.method(p, "return", 1, |vm, a| vm.generator_resume(&a.this, 2, a.get(0)));
    vm.method(p, "throw", 1, |vm, a| vm.generator_resume(&a.this, 1, a.get(0)));
    vm.tag(p, "Generator");
    let q = vm.add(vm.p.async_iterator, Kind::Plain);
    vm.p.async_generator = q;
    vm.method(q, "next", 1, |vm, a| Ok(vm.async_generator_enqueue(&a.this, 0, a.get(0))));
    vm.method(q, "return", 1, |vm, a| Ok(vm.async_generator_enqueue(&a.this, 2, a.get(0))));
    vm.method(q, "throw", 1, |vm, a| Ok(vm.async_generator_enqueue(&a.this, 1, a.get(0))));
    vm.tag(q, "AsyncGenerator");
    for (f, p) in [(vm.p.generator_function, p), (vm.p.async_generator_function, q)] {
        vm.def(f, Key::atom(a::PROTOTYPE), p.into(), C);
        vm.def(p, Key::atom(a::CONSTRUCTOR), f.into(), C);
    }
    for (o, n) in [(vm.p.iterator, "@@iterator"), (vm.p.async_iterator, "@@asyncIterator")] {
        vm.method(o, n, 0, |_, a| Ok(a.this.clone()));
    }
}

fn install_promise(vm: &mut Vm, n: Obj) {
    let p = vm.plain();
    vm.p.promise = p;
    vm.tag(p, "Promise");
    vm.p.promise_ctor = vm.class("Promise", 1, p, |vm, a| {
        vm.need_new(a, "Promise")?;
        let f = a.get(0);
        if !vm.callable(&f) {
            return Err(vm.type_error("Promise resolver is not a function"));
        }
        let proto = vm.proto_from(&a.new_target, vm.p.promise)?;
        let p = vm.new_promise();
        vm.heap.get_mut(p).proto = Some(proto);
        let (ok, no) = resolvers(vm, p);
        if let Err(e) = vm.call(&f, Value::Undefined, &[ok, no.clone()]) {
            if vm.killed {
                return Err(e);
            }
            vm.call(&no, Value::Undefined, &[e])?;
        }
        Ok(p.into())
    });
    vm.method(n, "isPromise", 1, |vm, a| Ok(vm.is_promise(&a.get(0)).is_some().into()));
    // (söz, başarı, hata, çöz, reddet)
    vm.method(n, "react", 5, |vm, a| {
        let Some(p) = vm.is_promise(&a.get(0)) else {
            return Err(vm.type_error("not a promise"));
        };
        let cap = if a.get(3).is_undefined() { None } else { Some((a.get(3), a.get(4))) };
        vm.react(p, Reaction::Then { ok: a.get(1), fail: a.get(2), cap });
        Ok(Value::Undefined)
    });
}
