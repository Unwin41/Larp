//! Map, Set ve zayıf koleksiyonlar.

use super::array::{walk, walker};
use crate::heap::*;
use crate::vm::*;

#[derive(Clone, Copy, PartialEq)]
enum Of {
    Map,
    Set,
    WeakMap,
    WeakSet,
}

fn table<'a>(vm: &'a mut Vm, v: &Value, of: Of) -> Res<&'a mut Table> {
    let ok = v
        .obj()
        .filter(|&o| matches!((&vm.heap.get(o).kind, of), (Kind::Map(_), Of::Map) | (Kind::Set(_), Of::Set) | (Kind::WeakMap(_), Of::WeakMap) | (Kind::WeakSet(_), Of::WeakSet)));
    let Some(o) = ok else {
        return Err(vm.type_error("method called on an incompatible receiver"));
    };
    match &mut vm.heap.get_mut(o).kind {
        Kind::Map(t) | Kind::Set(t) | Kind::WeakMap(t) | Kind::WeakSet(t) => Ok(t),
        _ => unreachable!("yukarıda denetlendi"),
    }
}

/// Zayıf anahtar olabilir mi
fn holdable(vm: &Vm, v: &Value) -> bool {
    match v {
        Value::Obj(_) => true,
        Value::Sym(s) => !vm.symbols[*s as usize].registered,
        _ => false,
    }
}

fn weak_key(vm: &mut Vm, v: &Value) -> Res<()> {
    if holdable(vm, v) { Ok(()) } else { Err(vm.type_error("invalid value used as weak map key or in weak set")) }
}

/// Yineleyiciden doldurma (`set` ya da `add` ile)
fn fill(vm: &mut Vm, o: Obj, src: &Value, method: &str, pairs: bool) -> Res<()> {
    if src.is_nullish() {
        return Ok(());
    }
    let f = vm.get_name(o, method)?;
    if !vm.callable(&f) {
        return Err(vm.type_error("adder is not a function"));
    }
    let (it, next) = vm.get_iter(src)?;
    while let Some(v) = vm.iter_next(&it, &next)? {
        let r = (|| {
            if !pairs {
                return vm.call(&f, o.into(), &[v]);
            }
            let e = vm.need_obj(&v, "iterator value")?;
            let k = vm.at(e, 0)?;
            let v = vm.at(e, 1)?;
            vm.call(&f, o.into(), &[k, v])
        })();
        if let Err(e) = r {
            let _ = vm.close_iter(&it);
            return Err(e);
        }
        vm.spend()?;
    }
    Ok(())
}

pub fn install(vm: &mut Vm, n: Obj) {
    let list: [(&str, NativeFn); 4] = [
        ("Map", |vm, a| make(vm, a, Of::Map)),
        ("Set", |vm, a| make(vm, a, Of::Set)),
        ("WeakMap", |vm, a| make(vm, a, Of::WeakMap)),
        ("WeakSet", |vm, a| make(vm, a, Of::WeakSet)),
    ];
    let mut ps = [Obj(0); 4];
    for (i, (name, f)) in list.into_iter().enumerate() {
        ps[i] = vm.plain();
        let c = vm.class(name, 0, ps[i], f);
        vm.tag(ps[i], name);
        if i < 2 {
            vm.getter(c, "@@species", |_, a| Ok(a.this.clone()));
        }
    }
    let [map, set, wmap, wset] = ps;
    (vm.p.map, vm.p.set, vm.p.weak_map, vm.p.weak_set) = (map, set, wmap, wset);

    macro_rules! shared {
        ($p:expr, $of:expr) => {
            vm.method($p, "has", 1, |vm, a| Ok(table(vm, &a.this, $of)?.find(&a.get(0)).is_some().into()));
            vm.method($p, "delete", 1, |vm, a| Ok(table(vm, &a.this, $of)?.remove(&a.get(0)).into()));
        };
    }
    macro_rules! ordered {
        ($p:expr, $of:expr) => {
            vm.method($p, "clear", 0, |vm, a| {
                table(vm, &a.this, $of)?.clear();
                Ok(Value::Undefined)
            });
            vm.getter($p, "size", |vm, a| Ok(table(vm, &a.this, $of)?.live.into()));
        };
    }
    macro_rules! mapped {
        ($p:expr, $of:expr) => {
            vm.method($p, "get", 1, |vm, a| Ok(table(vm, &a.this, $of)?.get(&a.get(0)).cloned().unwrap_or_default()));
        };
    }
    mapped!(map, Of::Map);
    vm.method(map, "set", 2, |vm, a| {
        table(vm, &a.this, Of::Map)?.set(a.get(0), a.get(1));
        vm.heap.fresh += 64;
        Ok(a.this.clone())
    });
    shared!(map, Of::Map);
    ordered!(map, Of::Map);
    vm.method(set, "add", 1, |vm, a| {
        table(vm, &a.this, Of::Set)?.set(a.get(0), Value::Undefined);
        vm.heap.fresh += 64;
        Ok(a.this.clone())
    });
    shared!(set, Of::Set);
    ordered!(set, Of::Set);
    mapped!(wmap, Of::WeakMap);
    vm.method(wmap, "set", 2, |vm, a| {
        table(vm, &a.this, Of::WeakMap)?;
        weak_key(vm, &a.get(0))?;
        table(vm, &a.this, Of::WeakMap)?.set(a.get(0), a.get(1));
        vm.heap.fresh += 64;
        Ok(a.this.clone())
    });
    shared!(wmap, Of::WeakMap);
    vm.method(wset, "add", 1, |vm, a| {
        table(vm, &a.this, Of::WeakSet)?;
        weak_key(vm, &a.get(0))?;
        table(vm, &a.this, Of::WeakSet)?.set(a.get(0), Value::Undefined);
        vm.heap.fresh += 64;
        Ok(a.this.clone())
    });
    shared!(wset, Of::WeakSet);

    macro_rules! walkers {
        ($p:expr, $of:expr, $it:ident, $tag:literal, $($n:literal $k:ident)*) => {{
            let it = vm.add(vm.p.iterator, Kind::Plain);
            vm.p.$it = it;
            vm.tag(it, $tag);
            vm.method(it, "next", 0, |vm, a| {
                let o = vm.need_obj(&a.this, $tag)?;
                if !matches!(vm.heap.get(o).kind, Kind::Walker(..)) || vm.heap.get(o).proto != Some(vm.p.$it) {
                    return Err(vm.type_error(concat!("not a ", $tag)));
                }
                let v = walk(vm, o)?;
                let done = v.is_none();
                Ok(vm.iter_result(v.unwrap_or_default(), done))
            });
            $(vm.method($p, $n, 0, |vm, a| {
                table(vm, &a.this, $of)?;
                let o = vm.need_obj(&a.this, "receiver")?;
                Ok(walker(vm, vm.p.$it, o, WalkKind::$k))
            });)*
        }};
    }
    walkers!(map, Of::Map, map_iterator, "Map Iterator", "keys" Keys "values" Values "entries" Entries);
    walkers!(set, Of::Set, set_iterator, "Set Iterator", "values" Values "entries" Entries);
    for (o, from, to) in [(map, "entries", "@@iterator"), (set, "values", "keys"), (set, "values", "@@iterator")] {
        let k = vm.named_key(from);
        if let Some(f) = vm.own(o, k).and_then(|e| e.value.obj()) {
            vm.def_hidden(o, to, f);
        }
    }
    // prelude.js: gezgin kur ve sıradaki [anahtar, değer]i al
    vm.method(n, "walker", 2, |vm, a| {
        let of = if a.get(1).truthy() { Of::Map } else { Of::Set };
        table(vm, &a.get(0), of)?;
        let o = vm.need_obj(&a.get(0), "receiver")?;
        Ok(walker(vm, vm.p.object, o, WalkKind::Entries))
    });
    vm.method(n, "step", 1, |vm, a| {
        let Value::Obj(o) = a.get(0) else {
            return Ok(Value::Undefined);
        };
        Ok(walk(vm, o)?.unwrap_or_default())
    });

    let p = vm.plain();
    vm.p.weak_ref = p;
    vm.class("WeakRef", 1, p, |vm, a| {
        vm.need_new(a, "WeakRef")?;
        weak_key(vm, &a.get(0))?;
        let p = vm.proto_from(&a.new_target, vm.p.weak_ref)?;
        Ok(vm.add(p, Kind::WeakRef(a.get(0).obj())).into())
    });
    vm.tag(p, "WeakRef");
    vm.method(p, "deref", 0, |vm, a| {
        if let Value::Obj(o) = a.this
            && let Kind::WeakRef(r) = vm.heap.get(o).kind
        {
            return Ok(r.map_or(Value::Undefined, Value::Obj));
        }
        Err(vm.type_error("not a WeakRef"))
    });
}

fn make(vm: &mut Vm, a: &Args, of: Of) -> Res<Value> {
    let (name, d, kind, method) = match of {
        Of::Map => ("Map", vm.p.map, Kind::Map(Table::default()), "set"),
        Of::Set => ("Set", vm.p.set, Kind::Set(Table::default()), "add"),
        Of::WeakMap => ("WeakMap", vm.p.weak_map, Kind::WeakMap(Table::default()), "set"),
        Of::WeakSet => ("WeakSet", vm.p.weak_set, Kind::WeakSet(Table::default()), "add"),
    };
    vm.need_new(a, name)?;
    let p = vm.proto_from(&a.new_target, d)?;
    let o = vm.add(p, kind);
    fill(vm, o, &a.get(0), method, matches!(of, Of::Map | Of::WeakMap))?;
    Ok(o.into())
}
