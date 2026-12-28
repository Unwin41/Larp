//! Sanal makine: bayt kodunu yürütür, çağrıları, üreteçleri, sözleri ve
//! modülleri yönetir.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::ast::{Atom, Bin, Decl, Export, Import, Stmt};
use crate::compiler::{self, Code, Ctor, HandlerKind, Op, Source};
use crate::heap::*;
use crate::lexer::{Names, a};
use crate::object::Desc;
use crate::parser::{Parser, SyntaxError, unlabel};
use crate::str::JsStr;

pub type Res<T> = Result<T, Value>;

pub const SYM_ITERATOR: u32 = 0;
pub const SYM_ASYNC_ITERATOR: u32 = 1;
pub const SYM_HAS_INSTANCE: u32 = 2;
pub const SYM_TO_PRIMITIVE: u32 = 3;
pub const SYM_TO_STRING_TAG: u32 = 4;
pub const SYM_SPECIES: u32 = 5;
pub const SYM_UNSCOPABLES: u32 = 12;
pub const SYMBOLS: [&str; 13] =
    ["iterator", "asyncIterator", "hasInstance", "toPrimitive", "toStringTag", "species", "match", "matchAll", "replace", "search", "split", "isConcatSpreadable", "unscopables"];

/// Motorun çevresinden istedikleri
pub trait Host {
    /// 1970'ten beri milisaniye
    fn now(&self) -> f64;
    /// Yerel saatin UTC'den farkı, dakika
    fn offset(&self, utc: f64) -> f64;
    /// [0, 1)
    fn random(&self) -> f64;
    /// `Intl`in varsayılan dili
    fn locale(&self) -> &str {
        "en-US"
    }
    /// Uzun süren kod durdurulsun mu (ara sıra sorulur)
    fn interrupted(&self) -> bool {
        false
    }
}

pub type ExoticGet = fn(&mut Vm, u32, u32, Key) -> Option<Value>;

pub struct Args {
    pub this: Value,
    pub args: Vec<Value>,
    /// Kurucu olarak çağrıldıysa `new.target`
    pub new_target: Value,
    pub func: Obj,
}

impl Args {
    pub fn get(&self, i: usize) -> Value {
        self.args.get(i).cloned().unwrap_or_default()
    }

    pub fn is_new(&self) -> bool {
        !self.new_target.is_undefined()
    }
}

pub struct Frame {
    pub code: Rc<Code>,
    pub pc: usize,
    pub base: usize,
    /// Sonuç yazılmadan önce yığının ineceği yer
    pub ret: usize,
    pub func: Obj,
    pub this: Value,
    pub new_target: Value,
    pub up: Rc<[u32]>,
    pub home: Option<Obj>,
    pub generator: Option<Obj>,
    pub args: Vec<Value>,
    pub construct: bool,
    /// Async işlevin ilk koşusu: çağırana söz döner
    pub first: bool,
}

pub struct SymInfo {
    pub text: Option<JsStr>,
    pub private: bool,
    pub registered: bool,
}

pub enum Job {
    React(Reaction, bool, Value),
    /// (söz, thenable, then)
    Thenable(Obj, Value, Value),
    Call(Value),
}

/// Birden çok `export *` aynı adı farklı yerden veriyor
const AMBIGUOUS: u32 = u32::MAX;

pub struct Module {
    pub url: JsStr,
    code: Rc<Code>,
    hoist: Rc<Code>,
    pub requests: Vec<(JsStr, Option<usize>)>,
    own: Vec<(Atom, bool)>,
    imports: Vec<Import>,
    exports: Vec<Export>,
    cells: Vec<(Atom, u32)>,
    func: Option<Obj>,
    namespace: Option<Obj>,
    /// Ad alanını tutan hücre (`import * as x`)
    ns_cell: Option<u32>,
    meta: Option<Obj>,
    pub promise: Option<Obj>,
    seen: bool,
}

/// `import(…)` isteği: ev sahibi modülü yükleyip sözü sonuçlandırır.
pub struct ImportRequest {
    pub from: String,
    pub name: JsStr,
    pub promise: Obj,
}

macro_rules! protos {
    ($($n:ident)*) => {
        /// Yerleşik ilkörnekler ve makinenin tanıdığı işlevler
        #[derive(Clone, Copy)]
        pub struct Protos { $(pub $n: Obj),* }
        impl Protos {
            pub fn none() -> Protos {
                Protos { $($n: Obj(0)),* }
            }
            fn each(&self, f: &mut dyn FnMut(Obj)) {
                $(f(self.$n);)*
            }
        }
    };
}

protos! {
    object function array string number boolean symbol error type_error range_error syntax_error reference_error
    eval_error uri_error iterator async_iterator array_iterator string_iterator regexp date map set weak_map weak_set weak_ref promise
    generator async_generator buffer view typed async_function generator_function async_generator_function
    has_instance array_values array_next promise_ctor array_ctor map_iterator set_iterator regexp_exec
}

pub struct Vm {
    pub heap: Heap,
    pub names: Names,
    pub symbols: Vec<SymInfo>,
    pub registry: Vec<(JsStr, u32)>,
    pub p: Protos,
    pub typed_protos: Vec<Obj>,
    pub global: Obj,
    /// Genel sözlüksel değişkenler: ad → hücre; sabitler `W` izinsizdir
    lex: Props,
    stack: Vec<Value>,
    pub frames: Vec<Frame>,
    pc: usize,
    /// Yığındaki yerel (Rust) çağrı derinliği; sıfırken çöp toplanabilir
    depth: u32,
    pub max_depth: u32,
    pub jobs: VecDeque<Job>,
    /// Yakalanmadan reddedilen sözler
    pub rejected: Vec<Obj>,
    templates: Vec<Obj>,
    pub small: Vec<JsStr>,
    unicode: Option<Rc<crate::unicode::Tables>>,
    /// intl.js'in verdiği nesne, ilk kullanımda
    pub intl: Option<Obj>,
    /// `join`i süren diziler
    pub joining: Vec<Obj>,
    pub host: Rc<dyn Host>,
    /// Ev sahibinin yerel işlevlerden ulaştığı veri
    pub user: Option<Rc<dyn core::any::Any>>,
    /// Ev sahibinin elinde tuttuğu değerler
    pub roots: Vec<Value>,
    /// Çöp toplama sırasında: (yaşatılacakları işaretler, ölenleri unutur)
    pub host_gc: Option<(fn(&mut Marker, &dyn core::any::Any), fn(&Heap, &dyn core::any::Any))>,
    /// `EXOTIC` nesneler: (özelliğin değeri, sayısal özelliklerin sayısı)
    pub exotic: Option<(ExoticGet, fn(&mut Vm, u32, u32) -> usize)>,
    root_free: Vec<usize>,
    /// Durduruldu: hiçbir `catch` yakalayamaz
    pub killed: bool,
    fuel: u32,
    gc_at: usize,
    /// Yığın alanı sınırı, bayt
    pub limit: usize,
    pub modules: Vec<Module>,
    pub imports: Vec<ImportRequest>,
}

const FUEL: u32 = 20_000;
const MAX_FRAMES: usize = 4000;

impl Vm {
    pub fn new(host: Rc<dyn Host>) -> Vm {
        let mut vm = Vm {
            heap: Heap::default(),
            names: Names::default(),
            symbols: Vec::new(),
            registry: Vec::new(),
            p: Protos::none(),
            typed_protos: Vec::new(),
            global: Obj(0),
            lex: Props::default(),
            stack: Vec::new(),
            frames: Vec::new(),
            pc: 0,
            depth: 0,
            max_depth: 100,
            jobs: VecDeque::new(),
            rejected: Vec::new(),
            templates: Vec::new(),
            small: Vec::new(),
            unicode: None,
            joining: Vec::new(),
            host,
            user: None,
            intl: None,
            roots: Vec::new(),
            host_gc: None,
            exotic: None,
            root_free: Vec::new(),
            killed: false,
            fuel: FUEL,
            gc_at: 8 << 20,
            limit: 256 << 20,
            modules: Vec::new(),
            imports: Vec::new(),
        };
        for s in SYMBOLS {
            let text = Some(JsStr::from(format!("Symbol.{s}")));
            vm.symbols.push(SymInfo { text, private: false, registered: false });
        }
        crate::builtins::install(&mut vm);
        vm
    }

    // ───────────────────────────── Çöp toplama ─────────────────────────────

    pub fn root(&mut self, v: Value) -> usize {
        match self.root_free.pop() {
            Some(i) => {
                self.roots[i] = v;
                i
            }
            None => {
                self.roots.push(v);
                self.roots.len() - 1
            }
        }
    }

    pub fn unroot(&mut self, i: usize) -> Value {
        self.root_free.push(i);
        core::mem::take(&mut self.roots[i])
    }

    /// Yalnızca elde kaydedilmemiş nesne yokken çağrılabilir.
    pub fn gc(&mut self) {
        let mut heap = core::mem::take(&mut self.heap);
        heap.collect(|m| {
            self.p.each(&mut |o| m.obj(o));
            self.typed_protos.iter().for_each(|&o| m.obj(o));
            m.obj(self.global);
            self.lex.iter().for_each(|e| m.value(&e.value));
            self.stack.iter().for_each(|v| m.value(v));
            self.frames.iter().for_each(|f| m.frame(f));
            for j in &self.jobs {
                match j {
                    Job::React(r, _, v) => {
                        m.reaction(r);
                        m.value(v);
                    }
                    Job::Thenable(p, t, f) => {
                        m.obj(*p);
                        m.value(t);
                        m.value(f);
                    }
                    Job::Call(v) => m.value(v),
                }
            }
            self.rejected.iter().for_each(|&o| m.obj(o));
            self.templates.iter().for_each(|&o| m.obj(o));
            self.roots.iter().for_each(|v| m.value(v));
            m.opt(self.intl);
            for k in &self.modules {
                k.cells.iter().for_each(|c| m.cell(c.1));
                m.opt(k.func);
                m.opt(k.namespace);
                m.opt(k.meta);
                k.ns_cell.iter().for_each(|&c| m.cell(c));
                m.opt(k.promise);
            }
            self.imports.iter().for_each(|i| m.obj(i.promise));
        }, |m| {
            if let (Some(h), Some(u)) = (&self.host_gc, &self.user) {
                (h.0)(m, &**u);
            }
        });
        if let (Some(h), Some(u)) = (&self.host_gc, &self.user) {
            (h.1)(&heap, &**u);
        }
        self.gc_at = (heap.live_bytes / 2).max(8 << 20);
        self.heap = heap;
    }

    pub fn gc_if_needed(&mut self) {
        if self.heap.fresh > self.gc_at && self.depth == 0 && self.frames.is_empty() {
            self.gc();
        }
    }

    /// Ara sıra: durdurulma ve bellek denetimi
    #[cold]
    fn tick(&mut self) -> Res<()> {
        self.fuel = FUEL;
        if self.heap.fresh > self.gc_at && self.depth == 0 {
            self.gc();
        }
        if self.heap.fresh + self.heap.live_bytes > self.limit {
            self.killed = true;
            return Err(self.range_error("out of memory"));
        }
        if self.host.interrupted() {
            self.killed = true;
            return Err(self.error(self.p.error, "script was stopped because it ran too long"));
        }
        Ok(())
    }

    // ───────────────────────────── Çağrı ─────────────────────────────

    pub fn enter(&mut self) -> Res<()> {
        if self.depth >= self.max_depth {
            return Err(self.range_error("maximum call stack size exceeded"));
        }
        self.depth += 1;
        Ok(())
    }

    pub fn leave_native(&mut self) {
        self.depth -= 1;
    }

    /// Yerel özyinelemeyi sayarak çalıştırır.
    pub fn nested<T>(&mut self, f: impl FnOnce(&mut Vm) -> Res<T>) -> Res<T> {
        self.enter()?;
        let r = f(self);
        self.leave_native();
        r
    }

    /// Yerel koddan işlev çağrısı
    pub fn call(&mut self, f: &Value, this: Value, args: &[Value]) -> Res<Value> {
        self.enter()?;
        let r = self.call_top(f, this, args);
        self.leave_native();
        r
    }

    /// Ev sahibinden çağrı: çağıranın elinde kayıtsız nesne olmamalıdır.
    pub fn call_top(&mut self, f: &Value, this: Value, args: &[Value]) -> Res<Value> {
        let floor = self.frames.len();
        let at = self.stack.len();
        self.stack.push(f.clone());
        self.stack.push(this);
        self.stack.extend_from_slice(args);
        let r = match self.begin_call(args.len()) {
            Ok(Some(v)) => Ok(v),
            Ok(None) => self.run(floor),
            Err(e) => Err(e),
        };
        self.stack.truncate(at);
        r
    }

    pub fn construct(&mut self, f: &Value, args: &[Value], new_target: Option<Value>) -> Res<Value> {
        self.nested(|vm| {
            let floor = vm.frames.len();
            let at = vm.stack.len();
            vm.stack.push(f.clone());
            vm.stack.extend_from_slice(args);
            let r = match vm.begin_new(args.len(), new_target) {
                Ok(Some(v)) => Ok(v),
                Ok(None) => vm.run(floor),
                Err(e) => Err(e),
            };
            vm.stack.truncate(at);
            r
        })
    }

    fn not_callable(&mut self, v: &Value) -> Value {
        // Kaynaktan ad bulmak yerine değerin türü söylenir
        let what = match v {
            Value::Undefined => "undefined".to_string(),
            Value::Null => "null".to_string(),
            v => format!("value of type {}", self.type_of(v)),
        };
        let hint = self.callee_name().map(|n| format!("{n} is not a function")).unwrap_or(format!("{what} is not a function"));
        self.type_error(&hint)
    }

    /// Çağrı komutundan geriye bakarak çağrılan yöntemin adı
    fn callee_name(&self) -> Option<String> {
        let f = self.frames.last()?;
        let end = self.pc.checked_sub(1)?;
        let Op::Call(n) = *f.code.ops.get(end)? else {
            return None;
        };
        let mut need = n as i32;
        for op in f.code.ops[..end].iter().rev().take(24) {
            match op {
                Op::GetMethod(_, k) if need == 0 => return Some(format!("{}", self.names.get(*k))),
                Op::Undefined | Op::GetLocal(_) | Op::GetUp(..) | Op::Const(_) | Op::Int(_) | Op::GetCell(..) | Op::True | Op::False | Op::Null | Op::Closure(_) | Op::This
                    if need > 0 =>
                {
                    need -= 1
                }
                Op::Undefined if need == 0 => need = -1,
                Op::GetGlobal(_, k) | Op::GetUp(_, k) | Op::GetCell(_, k) if need == -1 => {
                    return Some(format!("{}", self.names.get(*k)));
                }
                Op::GetGlobal(..) if need > 0 => need -= 1,
                Op::GetField(..) if need > 0 => {}
                _ => return None,
            }
        }
        None
    }

    /// Yığın: işlev this bağımsızlar… → yerel ise sonuç, değilse yeni çerçeve
    fn begin_call(&mut self, argc: usize) -> Res<Option<Value>> {
        let at = self.stack.len() - argc - 2;
        let Value::Obj(f) = self.stack[at] else {
            let v = self.stack[at].clone();
            return Err(self.not_callable(&v));
        };
        match &self.heap.get(f).kind {
            Kind::Function(c) => {
                if matches!(c.code.ctor, Ctor::Class | Ctor::Derived) {
                    let m = format!("class constructor {} cannot be invoked without 'new'", self.names.get(c.code.name));
                    return Err(self.type_error(&m));
                }
                let this = core::mem::take(&mut self.stack[at + 1]);
                self.push_frame(f, argc, at, this, Value::Undefined, false)?;
                Ok(None)
            }
            Kind::Native { f: run, data, .. } => {
                let run = *run;
                match data {
                    // Function.prototype.call
                    Value::Hole => {
                        self.stack.remove(at);
                        if argc == 0 {
                            self.stack.push(Value::Undefined);
                            return self.begin_call(0);
                        }
                        return self.begin_call(argc - 1);
                    }
                    // Function.prototype.apply
                    Value::Cell(_) => {
                        let list = if argc > 1 { core::mem::take(&mut self.stack[at + 3]) } else { Value::Undefined };
                        let this = if argc > 0 { core::mem::take(&mut self.stack[at + 2]) } else { Value::Undefined };
                        let args = if list.is_nullish() { Vec::new() } else { self.list_from(&list)? };
                        self.stack.remove(at);
                        self.stack.truncate(at + 1);
                        self.stack.push(this);
                        let n = args.len();
                        self.stack.extend(args);
                        return self.begin_call(n);
                    }
                    // prelude.js: call(işlev, this, …)
                    Value::Pair(..) => {
                        self.stack.drain(at..at + 2);
                        return self.begin_call(argc - 2);
                    }
                    _ => {}
                }
                let args: Vec<Value> = self.stack.drain(at + 2..).collect();
                let this = self.stack.pop().unwrap_or_default();
                self.stack.pop();
                self.native(run, Args { this, args, new_target: Value::Undefined, func: f }).map(Some)
            }
            Kind::Bound { target, this, args } => {
                let n = args.len();
                let (t, th, args) = (*target, this.clone(), args.clone());
                self.stack[at] = t.into();
                self.stack[at + 1] = th;
                self.stack.splice(at + 2..at + 2, args);
                self.nested(|vm| vm.begin_call(argc + n))
            }
            Kind::Proxy(_, true, _) => {
                let args: Vec<Value> = self.stack.drain(at + 2..).collect();
                let this = self.stack.pop().unwrap_or_default();
                self.stack.pop();
                let (t, h, trap) = self.trap(f, a::APPLY)?;
                let r = match trap {
                    Some(tr) => {
                        let list = self.array(args);
                        self.call(&tr, h.into(), &[t.into(), this, list.into()])
                    }
                    None => self.call(&t.into(), this, &args),
                };
                r.map(Some)
            }
            _ => Err(self.not_callable(&Value::Obj(f))),
        }
    }

    fn native(&mut self, f: NativeFn, a: Args) -> Res<Value> {
        let top = self.frames.len();
        if let Some(f) = self.frames.last_mut() {
            f.pc = self.pc;
        }
        let r = f(self, &a);
        debug_assert_eq!(top, self.frames.len());
        r
    }

    /// Yığın: kurucu bağımsızlar…
    fn begin_new(&mut self, argc: usize, new_target: Option<Value>) -> Res<Option<Value>> {
        let at = self.stack.len() - argc - 1;
        let f = self.stack[at].clone();
        if !self.constructor(&f) {
            let m = format!(
                "{} is not a constructor",
                match &f {
                    Value::Obj(_) => "this function",
                    v => self.type_of(v),
                }
            );
            return Err(self.type_error(&m));
        }
        let Value::Obj(o) = f else { return Ok(None) };
        let nt = new_target.unwrap_or(f.clone());
        match &self.heap.get(o).kind {
            Kind::Function(c) => {
                let this = if c.code.ctor == Ctor::Derived {
                    Value::Hole
                } else {
                    let p = self.proto_from(&nt, self.p.object)?;
                    self.add(p, Kind::Plain).into()
                };
                self.push_frame(o, argc, at, this, nt, true)?;
                Ok(None)
            }
            Kind::Native { f, .. } => {
                let f = *f;
                let args: Vec<Value> = self.stack.drain(at + 1..).collect();
                self.stack.pop();
                self.native(f, Args { this: Value::Undefined, args, new_target: nt, func: o }).map(Some)
            }
            Kind::Bound { target, args, .. } => {
                let t: Value = (*target).into();
                let args = args.clone();
                let n = args.len();
                let nt = if nt.strict_eq(&f) { t.clone() } else { nt };
                self.stack[at] = t;
                self.stack.splice(at + 1..at + 1, args);
                self.nested(|vm| vm.begin_new(argc + n, Some(nt)))
            }
            _ => {
                let args: Vec<Value> = self.stack.drain(at + 1..).collect();
                self.stack.pop();
                let (t, h, trap) = self.trap(o, a::CONSTRUCT)?;
                let Some(tr) = trap else {
                    return self.construct(&t.into(), &args, Some(nt)).map(Some);
                };
                let list = self.array(args);
                let r = self.call(&tr, h.into(), &[t.into(), list.into(), nt])?;
                if r.obj().is_none() {
                    return Err(self.type_error("proxy construct trap must return an object"));
                }
                Ok(Some(r))
            }
        }
    }

    /// `new.target.prototype`; nesne değilse öntanımlı
    pub fn proto_from(&mut self, nt: &Value, default: Obj) -> Res<Obj> {
        let Value::Obj(o) = nt else {
            return Ok(default);
        };
        Ok(self.get(*o, Key::atom(a::PROTOTYPE))?.obj().unwrap_or(default))
    }

    fn push_frame(&mut self, f: Obj, argc: usize, ret: usize, this: Value, new_target: Value, construct: bool) -> Res<()> {
        if self.frames.len() >= MAX_FRAMES || self.stack.len() > 1 << 20 {
            return Err(self.range_error("maximum call stack size exceeded"));
        }
        let Kind::Function(c) = &self.heap.get(f).kind else {
            return Ok(());
        };
        let (code, up, home) = (c.code.clone(), c.up.clone(), c.home);
        let base = self.stack.len() - argc;
        let args = if code.needs_args { self.stack[base..].to_vec() } else { Vec::new() };
        self.stack.truncate(base + code.nparams as usize);
        self.stack.resize(base + code.nslots as usize, Value::Undefined);
        let this = if code.strict || construct || code.arrow {
            this
        } else {
            match this {
                Value::Undefined | Value::Null => self.global.into(),
                Value::Obj(_) => this,
                v => self.to_object(&v)?.into(),
            }
        };
        let mut generator = None;
        if code.is_async && !code.generator {
            let p = self.new_promise();
            generator = Some(self.new_generator(self.p.object, GenKind::Async(p)));
        }
        if let Some(t) = self.frames.last_mut() {
            t.pc = self.pc;
        }
        self.pc = 0;
        self.frames.push(Frame { code, pc: 0, base, ret, func: f, this, new_target, up, home, generator, args, construct, first: true });
        Ok(())
    }

    fn new_generator(&mut self, proto: Obj, kind: GenKind) -> Obj {
        self.add(proto, Kind::Gen(Box::new(Gen { state: GenState::Running, frame: None, stack: Vec::new(), kind, awaiting: false, queue: Vec::new() })))
    }

    fn generator(&mut self, g: Obj) -> &mut Gen {
        match &mut self.heap.get_mut(g).kind {
            Kind::Gen(g) => g,
            _ => unreachable!("üreteç değil"),
        }
    }

    fn pop_frame(&mut self) -> Option<Frame> {
        let f = self.frames.pop()?;
        self.stack.truncate(f.ret);
        if let Some(t) = self.frames.last() {
            self.pc = t.pc;
        }
        Some(f)
    }

    /// Sonucu çağırana verir; taban çerçeveye inildiyse döndürür.
    fn deliver(&mut self, v: Value, floor: usize) -> Option<Value> {
        if self.frames.len() <= floor {
            return Some(v);
        }
        self.stack.push(v);
        None
    }

    fn finish(&mut self, v: Value, floor: usize) -> Res<Option<Value>> {
        let mut this = None;
        if let Some(f) = self.frames.last()
            && let Some(s) = f.code.this_slot
            && v.obj().is_none()
        {
            this = Some(match &self.stack[f.base + s as usize] {
                Value::Cell(c) => self.heap.cell_get(*c).clone(),
                t => t.clone(),
            });
        }
        let Some(f) = self.pop_frame() else {
            return Ok(Some(v));
        };
        // Türemiş kurucunun sonucu çağıranın yerinde denetlenir: içerideki `catch` görmez
        let mut v = match this {
            Some(_) if !v.is_undefined() => {
                return Err(self.type_error("derived constructors may only return an object or undefined"));
            }
            Some(Value::Hole) => return Err(self.uninit(a::THIS)),
            Some(t) => t,
            None if f.construct && v.obj().is_none() => f.this.clone(),
            None => v,
        };
        if let Some(g) = f.generator {
            let gen_ = self.generator(g);
            gen_.state = GenState::Done;
            if let GenKind::Async(p) = gen_.kind {
                self.resolve(p, v);
                v = if f.first { p.into() } else { Value::Undefined };
            }
        }
        Ok(self.deliver(v, floor))
    }

    /// Hatayı ilk uygun yakalayıcıya taşır. `Ok(Some)`: taban çerçeve bitti.
    fn unwind(&mut self, e: Value, floor: usize) -> Res<Option<Value>> {
        while self.frames.len() > floor {
            let i = self.frames.len() - 1;
            if self.frames[i].code.handlers.is_empty() || self.killed {
            } else {
                let code = self.frames[i].code.clone();
                let base = self.frames[i].base;
                let pc = self.pc.saturating_sub(1) as u32;
                for h in code.handlers.iter().filter(|h| (h.start..h.end).contains(&pc)) {
                    match h.kind {
                        HandlerKind::Iter(s) => {
                            let s = base + s as usize;
                            if !matches!(self.stack[s + 2], Value::Bool(true)) {
                                self.stack[s + 2] = Value::Bool(true);
                                let it = self.stack[s].clone();
                                if !matches!(self.stack[s + 1], Value::Num(_)) {
                                    let keep = self.pc;
                                    self.stack.push(e.clone());
                                    let _ = self.close_iter(&it);
                                    self.stack.pop();
                                    self.pc = keep;
                                }
                            }
                        }
                        k => {
                            self.stack.truncate(base + code.nslots as usize);
                            self.stack.push(e);
                            if k == HandlerKind::Finally {
                                self.stack.push(Value::Num(1.0));
                            }
                            self.pc = h.target as usize;
                            return Ok(None);
                        }
                    }
                }
            }
            let Some(f) = self.pop_frame() else { break };
            if let Some(g) = f.generator {
                let gen_ = self.generator(g);
                gen_.state = GenState::Done;
                if let GenKind::Async(p) = gen_.kind {
                    self.reject(p, e);
                    let v = if f.first { p.into() } else { Value::Undefined };
                    return Ok(self.deliver(v, floor));
                }
            }
        }
        Err(e)
    }

    /// `finally` ve gezgin bölgelerinden geçerek atla (tür 2) ya da dön (3).
    fn leave(&mut self, kind: u8, v: Value, floor: usize) -> Res<Option<Value>> {
        let f = self.frames.last().expect("çerçeve");
        let code = f.code.clone();
        let base = f.base;
        let pc = self.pc.saturating_sub(1) as u32;
        let to = if let (2, Value::Num(t)) = (kind, &v) { *t as u32 } else { u32::MAX };
        for h in code.handlers.iter().filter(|h| (h.start..h.end).contains(&pc) && !(h.start..h.end).contains(&to)) {
            match h.kind {
                HandlerKind::Catch => {}
                HandlerKind::Iter(s) => {
                    let s = base + s as usize;
                    if !matches!(self.stack[s + 2], Value::Bool(true)) {
                        self.stack[s + 2] = Value::Bool(true);
                        let it = self.stack[s].clone();
                        if !matches!(self.stack[s + 1], Value::Num(_)) {
                            self.stack.push(v.clone());
                            self.close_iter_checked(&it)?;
                            self.stack.pop();
                        }
                    }
                }
                HandlerKind::Finally => {
                    self.stack.truncate(base + code.nslots as usize);
                    self.stack.push(v);
                    self.stack.push(Value::Num(kind as f64));
                    self.pc = h.target as usize;
                    return Ok(None);
                }
            }
        }
        if kind == 2 {
            self.stack.truncate(base + code.nslots as usize);
            self.pc = to as usize;
            return Ok(None);
        }
        self.finish(v, floor)
    }

    // ───────────────────────────── Gezginler ─────────────────────────────

    pub fn close_iter(&mut self, it: &Value) -> Res<Value> {
        match self.method_of(it, Key::atom(a::RETURN))? {
            Some(f) => self.call(&f, it.clone(), &[]),
            None => Ok(self.p.object.into()),
        }
    }

    pub fn close_iter_checked(&mut self, it: &Value) -> Res<()> {
        let r = self.close_iter(it)?;
        if r.obj().is_none() { Err(self.type_error("iterator result is not an object")) } else { Ok(()) }
    }

    /// Dizi gezgini değiştirilmemiş mi: hızlı yol geçerli
    pub fn plain_array(&mut self, v: &Value) -> bool {
        let Value::Obj(o) = v else { return false };
        let ob = self.heap.get(*o);
        let Kind::Array(ar) = &ob.kind else {
            return false;
        };
        let same = |o: Obj, k: Key, f: Obj| self.heap.get(o).props.get(k).is_some_and(|e| matches!(e.value, Value::Obj(x) if x == f));
        !ar.slow
            && ob.proto == Some(self.p.array)
            && ob.props.is_empty()
            && same(self.p.array, Key::sym(SYM_ITERATOR), self.p.array_values)
            && same(self.p.array_iterator, Key::atom(a::NEXT), self.p.array_next)
    }

    pub fn get_iter(&mut self, v: &Value) -> Res<(Value, Value)> {
        let Some(f) = self.method_of(v, Key::sym(SYM_ITERATOR))? else {
            let m = format!("{} is not iterable", self.type_of(v));
            return Err(self.type_error(&m));
        };
        let it = self.call(&f, v.clone(), &[])?;
        let Value::Obj(o) = it else {
            return Err(self.type_error("result of the Symbol.iterator method is not an object"));
        };
        let next = self.next_of(o)?;
        Ok((it, next))
    }

    /// Yığında sayı, düz dizinin sırasını gösterir; çağrılamayan `next` öyle görünmesin.
    fn next_of(&mut self, o: Obj) -> Res<Value> {
        let n = self.get(o, Key::atom(a::NEXT))?;
        Ok(if self.callable(&n) { n } else { Value::Undefined })
    }

    /// Sıradaki değer; bittiyse `None`
    pub fn iter_next(&mut self, it: &Value, next: &Value) -> Res<Option<Value>> {
        // Yerleşik gezginlerde ara nesne kurulmaz
        if let (Value::Obj(o), Value::Obj(n)) = (it, next)
            && *n == self.p.array_next
            && matches!(self.heap.get(*o).kind, Kind::Walker(..))
        {
            return crate::builtins::walk(self, *o);
        }
        let r = self.call(next, it.clone(), &[])?;
        let Value::Obj(r) = r else {
            return Err(self.type_error("iterator result is not an object"));
        };
        if self.get(r, Key::atom(a::DONE))?.truthy() {
            return Ok(None);
        }
        self.get(r, Key::atom(a::VALUE)).map(Some)
    }

    /// Gezilebilir değerin bütün öğeleri
    pub fn collect_iter(&mut self, v: &Value) -> Res<Vec<Value>> {
        if self.plain_array(v)
            && let Some(o) = v.obj()
            && let Kind::Array(ar) = &self.heap.get(o).kind
            && ar.len as usize == ar.dense.len()
        {
            return Ok(ar.dense.iter().map(|v| if matches!(v, Value::Hole) { Value::Undefined } else { v.clone() }).collect());
        }
        let (it, next) = self.get_iter(v)?;
        let mut out = Vec::new();
        while let Some(v) = self.iter_next(&it, &next)? {
            out.push(v);
            self.spend()?;
        }
        Ok(out)
    }

    /// Yerel döngülerde de durdurma denetimi
    pub fn spend(&mut self) -> Res<()> {
        self.fuel -= 1;
        if self.fuel == 0 { self.tick() } else { Ok(()) }
    }

    /// Dizi benzeri nesneden liste
    pub fn list_from(&mut self, v: &Value) -> Res<Vec<Value>> {
        let Value::Obj(o) = v else {
            return Err(self.type_error("argument list must be an object"));
        };
        if let Kind::Array(ar) = &self.heap.get(*o).kind
            && !ar.slow
            && ar.dense.len() == ar.len as usize
            && !ar.dense.iter().any(|v| matches!(v, Value::Hole))
        {
            return Ok(ar.dense.clone());
        }
        let n = self.length_of(*o)?;
        if n > 1 << 20 {
            return Err(self.range_error("argument list is too long"));
        }
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(self.get(*o, Key::int(i as u32))?);
        }
        Ok(out)
    }

    // ───────────────────────────── Yürütme ─────────────────────────────

    /// Tepedeki çerçeveyi `floor`a inene dek çalıştırır.
    fn run(&mut self, floor: usize) -> Res<Value> {
        self.run_from(floor, None)
    }

    fn run_from(&mut self, floor: usize, first: Option<Value>) -> Res<Value> {
        let mut r = match first {
            Some(e) => Err(e),
            None => self.execute(floor),
        };
        loop {
            match r {
                Ok(v) => return Ok(v),
                Err(e) => {
                    if let Some(v) = self.unwind(e, floor)? {
                        return Ok(v);
                    }
                }
            }
            r = self.execute(floor);
        }
    }

    #[inline]
    fn pop(&mut self) -> Value {
        self.stack.pop().unwrap_or_default()
    }

    #[inline]
    fn top(&self) -> &Value {
        &self.stack[self.stack.len() - 1]
    }

    fn cell_at(&self, slot: usize) -> u32 {
        match self.stack[slot] {
            Value::Cell(c) => c,
            _ => unreachable!("hücre değil"),
        }
    }

    fn uninit(&mut self, n: Atom) -> Value {
        if n == a::EMPTY || n == a::THIS {
            return self.ref_error("must call super constructor before accessing 'this'");
        }
        self.ref_error_uninit(Key::atom(n))
    }

    fn global_value(&mut self, n: Atom) -> Res<Option<Value>> {
        let k = Key::atom(n);
        if let Some(e) = self.lex.get(k)
            && let Value::Cell(c) = e.value
        {
            let v = self.heap.cell_get(c).clone();
            return if matches!(v, Value::Hole) { Err(self.uninit(n)) } else { Ok(Some(v)) };
        }
        let g = self.global;
        if self.own(g, k).is_some() || self.has(g, k)? { self.get(g, k).map(Some) } else { Ok(None) }
    }

    fn execute(&mut self, floor: usize) -> Res<Value> {
        'frame: loop {
            let f = self.frames.last().expect("çerçeve");
            let code = f.code.clone();
            let base = f.base;
            let up = f.up.clone();
            macro_rules! done {
                ($e:expr) => {
                    match $e {
                        Some(v) => return Ok(v),
                        None => continue 'frame,
                    }
                };
            }
            macro_rules! jump {
                ($t:expr) => {{
                    let t = $t as usize;
                    if t < self.pc {
                        self.spend()?;
                    }
                    self.pc = t;
                }};
            }
            loop {
                let op = code.ops[self.pc];
                self.pc += 1;
                match op {
                    Op::Nop => {}
                    Op::Undefined => self.stack.push(Value::Undefined),
                    Op::Null => self.stack.push(Value::Null),
                    Op::True => self.stack.push(Value::Bool(true)),
                    Op::False => self.stack.push(Value::Bool(false)),
                    Op::Hole => self.stack.push(Value::Hole),
                    Op::Int(i) => self.stack.push(Value::Num(i as f64)),
                    Op::Const(i) => self.stack.push(code.consts[i as usize].clone()),
                    Op::Pop => {
                        self.stack.pop();
                    }
                    Op::Dup => {
                        let v = self.top().clone();
                        self.stack.push(v);
                    }
                    Op::Dup2 => {
                        let n = self.stack.len();
                        self.stack.extend_from_within(n - 2..);
                    }
                    Op::Swap => {
                        let n = self.stack.len();
                        self.stack.swap(n - 1, n - 2);
                    }
                    Op::Rot3 => {
                        let n = self.stack.len();
                        self.stack[n - 3..].rotate_right(1);
                    }
                    Op::Rot4 => {
                        let n = self.stack.len();
                        self.stack[n - 4..].rotate_right(1);
                    }
                    Op::GetLocal(s) => {
                        let v = self.stack[base + s as usize].clone();
                        self.stack.push(v);
                    }
                    Op::SetLocal(s) => {
                        let v = self.top().clone();
                        self.stack[base + s as usize] = v;
                    }
                    Op::PopLocal(s) => {
                        let v = self.pop();
                        self.stack[base + s as usize] = v;
                    }
                    Op::GetLocalCheck(s, n) => {
                        let v = self.stack[base + s as usize].clone();
                        if matches!(v, Value::Hole) {
                            return Err(self.uninit(n));
                        }
                        self.stack.push(v);
                    }
                    Op::SetLocalCheck(s, n) => {
                        if matches!(self.stack[base + s as usize], Value::Hole) {
                            return Err(self.uninit(n));
                        }
                        let v = self.top().clone();
                        self.stack[base + s as usize] = v;
                    }
                    Op::IncLocal(s) | Op::DecLocal(s) => {
                        let d = if matches!(op, Op::IncLocal(_)) { 1.0 } else { -1.0 };
                        let s = base + s as usize;
                        if let Value::Num(x) = &mut self.stack[s] {
                            *x += d;
                        } else {
                            let v = self.stack[s].clone();
                            let x = self.to_num(&v)?;
                            self.stack[s] = Value::Num(x + d);
                        }
                    }
                    Op::SetHole(s) => self.stack[base + s as usize] = Value::Hole,
                    Op::NewCell(s) => {
                        let c = self.heap.cell(Value::Hole);
                        self.stack[base + s as usize] = Value::Cell(c);
                    }
                    Op::BoxLocal(s) => {
                        let v = core::mem::take(&mut self.stack[base + s as usize]);
                        let c = self.heap.cell(v);
                        self.stack[base + s as usize] = Value::Cell(c);
                    }
                    Op::FreshCell(s) => {
                        let v = self.heap.cell_get(self.cell_at(base + s as usize)).clone();
                        let c = self.heap.cell(v);
                        self.stack[base + s as usize] = Value::Cell(c);
                    }
                    Op::GetCell(s, n) => {
                        let v = self.heap.cell_get(self.cell_at(base + s as usize)).clone();
                        if matches!(v, Value::Hole) && n != a::EMPTY {
                            return Err(self.uninit(n));
                        }
                        self.stack.push(v);
                    }
                    Op::SetCell(s, n) => {
                        let c = self.cell_at(base + s as usize);
                        if matches!(self.heap.cell_get(c), Value::Hole) {
                            return Err(self.uninit(n));
                        }
                        let v = self.top().clone();
                        self.heap.cell_set(c, v);
                    }
                    Op::InitCell(s) => {
                        let c = self.cell_at(base + s as usize);
                        let v = self.pop();
                        self.heap.cell_set(c, v);
                    }
                    Op::GetUp(i, n) => {
                        let v = self.heap.cell_get(up[i as usize]).clone();
                        if matches!(v, Value::Hole) && n != a::EMPTY {
                            return Err(self.uninit(n));
                        }
                        self.stack.push(v);
                    }
                    Op::SetUp(i, n) => {
                        let c = up[i as usize];
                        if matches!(self.heap.cell_get(c), Value::Hole) {
                            return Err(self.uninit(n));
                        }
                        let v = self.top().clone();
                        self.heap.cell_set(c, v);
                    }
                    Op::InitUp(i) => {
                        let v = self.pop();
                        self.heap.cell_set(up[i as usize], v);
                    }
                    Op::GetGlobal(h, n) => {
                        let hint = code.hints[h as usize].get() as usize;
                        let k = Key::atom(n);
                        // Tek sayılar sözlüksel tablonun, çiftler genel nesnenin sırasıdır
                        if hint & 1 == 1 {
                            if let Some(e) = self.lex.at(hint >> 1)
                                && e.key == k
                                && let Value::Cell(c) = e.value
                                && !matches!(self.heap.cell_get(c), Value::Hole)
                            {
                                let v = self.heap.cell_get(c).clone();
                                self.stack.push(v);
                                continue;
                            }
                        } else if let Some(e) = self.heap.get(self.global).props.at(hint >> 1)
                            && e.key == k
                            && !matches!(e.value, Value::Pair(..))
                        {
                            let v = e.value.clone();
                            self.stack.push(v);
                            continue;
                        }
                        match self.global_value(n)? {
                            Some(v) => self.stack.push(v),
                            None => {
                                let m = format!("{} is not defined", self.names.get(n));
                                return Err(self.ref_error(&m));
                            }
                        }
                        let at = self.lex.find(k).map(|i| i << 1 | 1).or_else(|| self.heap.get(self.global).props.find(k).map(|i| i << 1));
                        if let Some(i) = at.filter(|&i| i < 65536) {
                            code.hints[h as usize].set(i as u16);
                        }
                    }
                    Op::GetGlobalOrUndef(n) => {
                        let v = self.global_value(n)?.unwrap_or_default();
                        self.stack.push(v);
                    }
                    Op::SetGlobal(n) => {
                        let k = Key::atom(n);
                        let v = self.top().clone();
                        if let Some(e) = self.lex.get(k)
                            && let Value::Cell(c) = e.value
                        {
                            if matches!(self.heap.cell_get(c), Value::Hole) {
                                return Err(self.uninit(n));
                            }
                            if e.flags & W == 0 {
                                return Err(self.assign_const(n));
                            }
                            self.heap.cell_set(c, v);
                            continue;
                        }
                        let g = self.global;
                        if code.strict && !self.has(g, k)? {
                            let m = format!("{} is not defined", self.names.get(n));
                            return Err(self.ref_error(&m));
                        }
                        if !self.set(g, k, v)? && code.strict {
                            let m = format!("cannot assign to read only property '{}'", self.names.get(n));
                            return Err(self.type_error(&m));
                        }
                    }
                    Op::DeclareVar(n) => {
                        let g = self.global;
                        if self.lex.iter().any(|e| e.key == Key::atom(n)) {
                            let m = format!("identifier '{}' has already been declared", self.names.get(n));
                            return Err(self.error(self.p.syntax_error, &m));
                        }
                        if self.own(g, Key::atom(n)).is_none() {
                            self.def(g, Key::atom(n), Value::Undefined, W | EN);
                        }
                    }
                    Op::DeclareFn(n) => {
                        let v = self.pop();
                        let g = self.global;
                        let k = Key::atom(n);
                        match self.own(g, k) {
                            Some(e) if e.flags & C == 0 => {
                                if e.flags & (W | EN) != W | EN || e.accessor().is_some() {
                                    let m = format!("cannot redeclare '{}'", self.names.get(n));
                                    return Err(self.type_error(&m));
                                }
                                self.set(g, k, v)?;
                            }
                            _ => self.def(g, k, v, W | EN),
                        }
                    }
                    Op::CheckLex(n) => {
                        let k = Key::atom(n);
                        if self.lex.get(k).is_some() || self.own(self.global, k).is_some_and(|e| e.flags & C == 0) {
                            let m = format!("identifier '{}' has already been declared", self.names.get(n));
                            return Err(self.error(self.p.syntax_error, &m));
                        }
                    }
                    Op::DeclareLex(constant, n) => {
                        let k = Key::atom(n);
                        // Aynı adlı genel özelliğin yeri değişir ki önbellekler onu bulmasın
                        let props = &mut self.heap.get_mut(self.global).props;
                        if let Some(e) = props.remove(k) {
                            props.push(k, e.value, e.flags);
                        }
                        let c = self.heap.cell(Value::Hole);
                        self.lex.put(k, Value::Cell(c), if constant { 0 } else { W });
                    }
                    Op::InitLex(n) => {
                        let v = self.pop();
                        if let Some(Value::Cell(c)) = self.lex.get(Key::atom(n)).map(|e| e.value.clone()) {
                            self.heap.cell_set(c, v);
                        }
                    }
                    Op::ThrowConst(n) => return Err(self.assign_const(n)),
                    Op::ThrowBigInt => {
                        return Err(self.error(self.p.syntax_error, "BigInt is not supported"));
                    }
                    Op::This => {
                        let v = self.frames[self.frames.len() - 1].this.clone();
                        self.stack.push(v);
                    }
                    Op::CheckThis => {
                        if matches!(self.top(), Value::Hole) {
                            return Err(self.uninit(a::THIS));
                        }
                    }
                    Op::CheckSuper => {
                        if !matches!(self.pop(), Value::Hole) {
                            return Err(self.ref_error("super constructor may only be called once"));
                        }
                    }
                    Op::NewTarget => {
                        let v = self.frames[self.frames.len() - 1].new_target.clone();
                        self.stack.push(v);
                    }
                    Op::Home => {
                        let v = self.frames[self.frames.len() - 1].home.map_or(Value::Undefined, Value::Obj);
                        self.stack.push(v);
                    }
                    Op::Callee => {
                        let v = self.frames[self.frames.len() - 1].func.into();
                        self.stack.push(v);
                    }
                    Op::GetField(h, n) => {
                        let v = self.pop();
                        let v = self.field(&code, h, n, &v)?;
                        self.stack.push(v);
                    }
                    Op::GetMethod(h, n) => {
                        let v = self.pop();
                        let f = self.field(&code, h, n, &v)?;
                        self.stack.push(f);
                        self.stack.push(v);
                    }
                    Op::SetField(h, n) => {
                        let v = self.pop();
                        let o = self.pop();
                        let k = Key::atom(n);
                        if let Value::Obj(o) = o {
                            let hint = &code.hints[h as usize];
                            let ob = self.heap.get_mut(o);
                            if let Some(e) = ob.props.at_mut(hint.get() as usize)
                                && e.key == k
                                && e.flags & W != 0
                                && !matches!(e.value, Value::Pair(..))
                                && !matches!(ob.kind, Kind::Proxy(..))
                            {
                                e.value = v.clone();
                                self.stack.push(v);
                                continue;
                            }
                            if !self.set(o, k, v.clone())? && code.strict {
                                let m = format!("cannot assign to read only property '{}'", self.names.get(n));
                                return Err(self.type_error(&m));
                            }
                            if let Some(i) = self.heap.get(o).props.find(k).filter(|&i| i < 65536) {
                                hint.set(i as u16);
                            }
                        } else {
                            self.set_primitive(&o, k, v.clone(), code.strict)?;
                        }
                        self.stack.push(v);
                    }
                    Op::GetIndex => {
                        let k = self.pop();
                        let o = self.pop();
                        let v = self.index(&o, &k)?;
                        self.stack.push(v);
                    }
                    Op::GetMethodIndex => {
                        let k = self.pop();
                        let o = self.pop();
                        let f = self.index(&o, &k)?;
                        self.stack.push(f);
                        self.stack.push(o);
                    }
                    Op::SetIndex => {
                        let v = self.pop();
                        let k = self.pop();
                        let o = self.pop();
                        if let (Value::Obj(o), Value::Num(x)) = (&o, &k) {
                            let i = *x as usize;
                            if i as f64 == *x {
                                match &mut self.heap.get_mut(*o).kind {
                                    Kind::Array(ar) if i < ar.dense.len() && !matches!(ar.dense[i], Value::Hole) => {
                                        ar.dense[i] = v.clone();
                                        self.stack.push(v);
                                        continue;
                                    }
                                    Kind::Typed { .. } => {
                                        if let Value::Num(x) = v {
                                            self.typed_set(*o, i, x);
                                            self.stack.push(v);
                                            continue;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        if o.is_nullish() {
                            let m = format!("cannot set properties of {}", if matches!(o, Value::Null) { "null" } else { "undefined" });
                            return Err(self.type_error(&m));
                        }
                        let k = self.key(&k)?;
                        if let Value::Obj(o) = o {
                            if !self.set(o, k, v.clone())? && code.strict {
                                let m = format!("cannot assign to read only property '{}'", self.key_text(k));
                                return Err(self.type_error(&m));
                            }
                        } else {
                            self.set_primitive(&o, k, v.clone(), code.strict)?;
                        }
                        self.stack.push(v);
                    }
                    Op::GetSuper => {
                        let h = self.pop();
                        let k = self.pop();
                        let this = self.pop();
                        let k = self.key(&k)?;
                        let v = match h.obj().map(|h| self.get_proto(h)).transpose()?.flatten() {
                            Some(p) => self.get_for(p, k, &this)?,
                            None => return Err(self.type_error("super has no prototype")),
                        };
                        self.stack.push(v);
                    }
                    Op::SetSuper => {
                        let v = self.pop();
                        let h = self.pop();
                        let k = self.pop();
                        let this = self.pop();
                        let k = self.key(&k)?;
                        if let Some(p) = h.obj().map(|h| self.get_proto(h)).transpose()?.flatten()
                            && !self.set_for(p, k, v.clone(), &this)?
                            && code.strict
                        {
                            return Err(self.type_error("cannot assign to read only property"));
                        }
                        self.stack.push(v);
                    }
                    Op::DeleteField(n) => {
                        let o = self.pop();
                        self.remove(&o, Key::atom(n), code.strict)?;
                    }
                    Op::DeleteIndex => {
                        let k = self.pop();
                        let o = self.pop();
                        if o.is_nullish() {
                            return Err(self.type_error("cannot convert undefined or null to object"));
                        }
                        let k = self.key(&k)?;
                        self.remove(&o, k, code.strict)?;
                    }
                    Op::DeleteName(n) => {
                        let k = Key::atom(n);
                        let r = self.lex.get(k).is_none() && self.delete(self.global, k)?;
                        self.stack.push(r.into());
                    }
                    Op::GetPrivate => {
                        let k = self.pop();
                        let o = self.pop();
                        let v = self.get_private(&o, &k)?;
                        self.stack.push(v);
                    }
                    Op::SetPrivate => {
                        let v = self.pop();
                        let k = self.pop();
                        let o = self.pop();
                        self.set_private(&o, &k, v.clone())?;
                        self.stack.push(v);
                    }
                    Op::HasPrivate => {
                        let k = self.pop();
                        let (Value::Obj(o), Value::Sym(s)) = (self.pop(), k) else {
                            return Err(self.type_error("cannot use 'in' operator on a non-object"));
                        };
                        let r = self.heap.get(o).props.get(Key::sym(s)).is_some();
                        self.stack.push(r.into());
                    }
                    Op::NewObject => {
                        let o = self.object();
                        self.stack.push(o.into());
                    }
                    Op::NewArray => {
                        let o = self.array(Vec::new());
                        self.stack.push(o.into());
                    }
                    Op::ArrayOf(n) => {
                        let at = self.stack.len() - n as usize;
                        let v: Vec<Value> = self.stack.drain(at..).collect();
                        let o = self.array(v);
                        self.stack.push(o.into());
                    }
                    Op::Append | Op::AppendHole => {
                        let v = if matches!(op, Op::Append) { self.pop() } else { Value::Hole };
                        if let Value::Obj(o) = *self.top()
                            && let Kind::Array(ar) = &mut self.heap.get_mut(o).kind
                        {
                            ar.dense.push(v);
                            ar.len += 1;
                            self.heap.fresh += 16;
                        }
                    }
                    Op::AppendSpread => {
                        let v = self.pop();
                        let list = self.collect_iter(&v)?;
                        if let Value::Obj(o) = *self.top()
                            && let Kind::Array(ar) = &mut self.heap.get_mut(o).kind
                        {
                            ar.len += list.len() as u32;
                            self.heap.fresh += list.len() * 16;
                            if let Kind::Array(ar) = &mut self.heap.get_mut(o).kind {
                                ar.dense.extend(list);
                            }
                        }
                    }
                    Op::DefineField(n) => {
                        let v = self.pop();
                        if let Value::Obj(o) = *self.top() {
                            self.heap.fresh += 24;
                            self.heap.get_mut(o).props.put(Key::atom(n), v, ALL);
                        }
                    }
                    Op::DefineIndex => {
                        let v = self.pop();
                        let k = self.pop();
                        let k = self.key(&k)?;
                        if let Value::Obj(o) = *self.top() {
                            self.define(o, k, Desc::data(v, ALL))?;
                        }
                    }
                    Op::DefineProto => {
                        let v = self.pop();
                        let p = match v {
                            Value::Obj(p) => Some(p),
                            Value::Null => None,
                            _ => continue,
                        };
                        if let Value::Obj(o) = *self.top() {
                            self.heap.get_mut(o).proto = p;
                        }
                    }
                    Op::CopyProps => {
                        let v = self.pop();
                        if let Value::Obj(o) = *self.top() {
                            self.copy_props(o, &v, &[])?;
                        }
                    }
                    Op::ToKey => {
                        let v = self.pop();
                        let v = match v {
                            Value::Str(_) | Value::Sym(_) => v,
                            Value::Num(x) if x >= 0.0 && x == x as u32 as f64 => v,
                            v => {
                                let k = self.key(&v)?;
                                self.key_value(k)
                            }
                        };
                        self.stack.push(v);
                    }
                    Op::DefineMethod(hidden, kind) => {
                        let f = self.pop();
                        let k = self.pop();
                        let k = self.key(&k)?;
                        let (Value::Obj(o), Value::Obj(fo)) = (self.top().clone(), f.clone()) else {
                            continue;
                        };
                        self.name_method(fo, k, kind);
                        let flags = if hidden { HIDDEN } else { ALL };
                        let d = match kind {
                            0 => Desc::data(f, flags),
                            1 => Desc { get: Some(Some(fo)), e: Some(!hidden), c: Some(true), ..Desc::default() },
                            _ => Desc { set: Some(Some(fo)), e: Some(!hidden), c: Some(true), ..Desc::default() },
                        };
                        if !self.define(o, k, d)? {
                            return Err(self.type_error("cannot redefine property"));
                        }
                    }
                    Op::SetFnName => {
                        let n = self.stack.len();
                        if let Value::Obj(f) = self.stack[n - 1] {
                            let k = self.stack[n - 2].clone();
                            let k = self.key(&k)?;
                            self.name_method(f, k, 0);
                        }
                    }
                    Op::Regex(i) => {
                        let (r, s, f) = code.regexes[i as usize].clone();
                        let o = self.regexp(r, s, f);
                        self.stack.push(o.into());
                    }
                    Op::Template(i) => {
                        let o = self.template(&code, i as usize);
                        self.stack.push(o.into());
                    }
                    Op::Closure(i) => {
                        let c = code.funcs[i as usize].clone();
                        let o = self.make_closure(c, base, &up, None);
                        self.stack.push(o.into());
                    }
                    Op::Method(off, i) => {
                        let c = code.funcs[i as usize].clone();
                        let home = self.stack[self.stack.len() - 1 - off as usize].obj();
                        let o = self.make_closure(c, base, &up, home);
                        self.stack.push(o.into());
                    }
                    Op::Class(_, i) => {
                        let parent = self.pop();
                        let c = code.funcs[i as usize].clone();
                        let (fp, pp) = match &parent {
                            Value::Hole => (self.p.function, Some(self.p.object)),
                            Value::Null => (self.p.function, None),
                            v if self.constructor(v) => {
                                let Value::Obj(o) = *v else { continue };
                                match self.get(o, Key::atom(a::PROTOTYPE))? {
                                    Value::Obj(p) => (o, Some(p)),
                                    Value::Null => (o, None),
                                    _ => return Err(self.type_error("class extends value does not have a valid prototype property")),
                                }
                            }
                            _ => {
                                return Err(self.type_error("class extends value is not a constructor or null"));
                            }
                        };
                        let proto = self.object();
                        self.heap.get_mut(proto).proto = pp;
                        let f = self.make_closure(c, base, &up, Some(proto));
                        self.heap.get_mut(f).proto = Some(fp);
                        self.def(f, Key::atom(a::PROTOTYPE), proto.into(), 0);
                        self.def(proto, Key::atom(a::CONSTRUCTOR), f.into(), HIDDEN);
                        self.stack.push(f.into());
                        self.stack.push(proto.into());
                    }
                    Op::SetFields => {
                        let v = self.pop();
                        let (Value::Obj(list), Value::Obj(f)) = (v, self.top().clone()) else {
                            continue;
                        };
                        let empty = matches!(&self.heap.get(list).kind, Kind::Array(ar) if ar.dense.is_empty());
                        if let Kind::Function(c) = &mut self.heap.get_mut(f).kind
                            && !empty
                        {
                            c.fields = Some(list);
                        }
                    }
                    Op::NewPrivate(n) => {
                        let text = Some(self.names.get(n).clone());
                        self.symbols.push(SymInfo { text, private: true, registered: false });
                        self.stack.push(Value::Sym(self.symbols.len() as u32 - 1));
                    }
                    Op::Bin(b) => {
                        let n = self.stack.len();
                        if let (Value::Num(x), Value::Num(y)) = (&self.stack[n - 2], &self.stack[n - 1]) {
                            let v = match b {
                                Bin::Add => Value::Num(x + y),
                                Bin::Sub => Value::Num(x - y),
                                Bin::Mul => Value::Num(x * y),
                                Bin::Lt => Value::Bool(x < y),
                                _ => crate::convert::arith(b, *x, *y),
                            };
                            // `in` ve `instanceof` sayılarda hatadır
                            if !matches!(b, Bin::In | Bin::InstanceOf) {
                                self.stack.truncate(n - 1);
                                self.stack[n - 2] = v;
                                continue;
                            }
                        }
                        let y = self.pop();
                        let x = self.pop();
                        let v = self.binary(b, x, y)?;
                        self.stack.push(v);
                    }
                    Op::BinInt(b, k) => {
                        let n = self.stack.len();
                        if let Value::Num(x) = self.stack[n - 1] {
                            let k = k as f64;
                            self.stack[n - 1] = match b {
                                Bin::Add => Value::Num(x + k),
                                Bin::Sub => Value::Num(x - k),
                                Bin::Lt => Value::Bool(x < k),
                                Bin::SEq => Value::Bool(x == k),
                                _ if !matches!(b, Bin::In | Bin::InstanceOf) => crate::convert::arith(b, x, k),
                                _ => return Err(self.type_error("right-hand side is not an object")),
                            };
                            continue;
                        }
                        let x = self.pop();
                        let v = self.binary(b, x, Value::Num(k as f64))?;
                        self.stack.push(v);
                    }
                    Op::BinLocal(b, s) => {
                        let n = self.stack.len();
                        if let (&Value::Num(x), &Value::Num(y)) = (&self.stack[n - 1], &self.stack[base + s as usize])
                            && !matches!(b, Bin::In | Bin::InstanceOf)
                        {
                            self.stack[n - 1] = match b {
                                Bin::Add => Value::Num(x + y),
                                Bin::Sub => Value::Num(x - y),
                                Bin::Mul => Value::Num(x * y),
                                Bin::Lt => Value::Bool(x < y),
                                _ => crate::convert::arith(b, x, y),
                            };
                            continue;
                        }
                        let y = self.stack[base + s as usize].clone();
                        let x = self.pop();
                        let v = self.binary(b, x, y)?;
                        self.stack.push(v);
                    }
                    Op::JumpNot(b, t) => {
                        let n = self.stack.len();
                        let y = if let (&Value::Num(x), &Value::Num(y)) = (&self.stack[n - 2], &self.stack[n - 1]) {
                            self.stack.truncate(n - 2);
                            match b {
                                Bin::Lt => x < y,
                                Bin::Le => x <= y,
                                Bin::Gt => x > y,
                                Bin::Ge => x >= y,
                                Bin::Ne | Bin::SNe => x != y,
                                _ => x == y,
                            }
                        } else {
                            let y = self.pop();
                            let x = self.pop();
                            self.binary(b, x, y)?.truthy()
                        };
                        if !y {
                            jump!(t);
                        }
                    }
                    Op::Not => {
                        let v = !self.pop().truthy();
                        self.stack.push(v.into());
                    }
                    Op::Neg => {
                        let v = self.pop();
                        let x = self.to_num(&v)?;
                        self.stack.push(Value::Num(-x));
                    }
                    Op::Plus | Op::ToNumeric => {
                        if !matches!(self.top(), Value::Num(_)) {
                            let v = self.pop();
                            let x = self.to_num(&v)?;
                            self.stack.push(Value::Num(x));
                        }
                    }
                    Op::BitNot => {
                        let v = self.pop();
                        let x = self.to_i32(&v)?;
                        self.stack.push(Value::Num(!x as f64));
                    }
                    Op::Typeof => {
                        let v = self.pop();
                        let t = self.type_of(&v);
                        let t = self.names.str(t);
                        self.stack.push(self.names.get(t).clone().into());
                    }
                    Op::Inc | Op::Dec => {
                        let v = self.pop();
                        let x = self.to_num(&v)?;
                        self.stack.push(Value::Num(if matches!(op, Op::Inc) { x + 1.0 } else { x - 1.0 }));
                    }
                    Op::ToStr => {
                        if !matches!(self.top(), Value::Str(_)) {
                            let v = self.pop();
                            let s = self.to_str(&v)?;
                            self.stack.push(s.into());
                        }
                    }
                    Op::Concat(n) => {
                        let at = self.stack.len() - n as usize;
                        let parts: Vec<Value> = self.stack.drain(at..).collect();
                        let mut s = JsStr::empty();
                        for p in parts {
                            if let Value::Str(p) = p {
                                s = self.concat(&s, &p)?;
                            }
                        }
                        self.stack.push(s.into());
                    }
                    Op::Jump(t) => jump!(t),
                    Op::JumpIf(t) => {
                        if self.pop().truthy() {
                            jump!(t);
                        }
                    }
                    Op::JumpIfNot(t) => {
                        if !self.pop().truthy() {
                            jump!(t);
                        }
                    }
                    Op::JumpIfKeep(t) => {
                        if self.top().truthy() {
                            self.pc = t as usize
                        } else {
                            self.stack.pop();
                        }
                    }
                    Op::JumpIfNotKeep(t) => {
                        if !self.top().truthy() {
                            self.pc = t as usize
                        } else {
                            self.stack.pop();
                        }
                    }
                    Op::JumpIfNotNullishKeep(t) => {
                        if !self.top().is_nullish() {
                            self.pc = t as usize
                        } else {
                            self.stack.pop();
                        }
                    }
                    Op::JumpNullish(t) => {
                        if self.top().is_nullish() {
                            self.pc = t as usize;
                        }
                    }
                    Op::JumpNullishUnder(t) => {
                        if self.stack[self.stack.len() - 2].is_nullish() {
                            self.pc = t as usize;
                        }
                    }
                    Op::JumpDefined(t) => {
                        if self.top().is_undefined() {
                            self.stack.pop();
                        } else {
                            self.pc = t as usize
                        }
                    }
                    Op::Leave(t) => {
                        self.leave(2, Value::Num(t as f64), floor)?;
                    }
                    Op::Call(n) => {
                        self.spend()?;
                        match self.begin_call(n as usize)? {
                            Some(v) => self.stack.push(v),
                            None => continue 'frame,
                        }
                    }
                    Op::CallSpread => {
                        self.spend()?;
                        let l = self.pop();
                        let args = self.list_from(&l)?;
                        let n = args.len();
                        self.stack.extend(args);
                        match self.begin_call(n)? {
                            Some(v) => self.stack.push(v),
                            None => continue 'frame,
                        }
                    }
                    Op::New(n) => {
                        self.spend()?;
                        match self.begin_new(n as usize, None)? {
                            Some(v) => self.stack.push(v),
                            None => continue 'frame,
                        }
                    }
                    Op::NewSpread => {
                        self.spend()?;
                        let l = self.pop();
                        let args = self.list_from(&l)?;
                        let n = args.len();
                        self.stack.extend(args);
                        match self.begin_new(n, None)? {
                            Some(v) => self.stack.push(v),
                            None => continue 'frame,
                        }
                    }
                    Op::SuperCall => {
                        let l = self.pop();
                        let nt = self.pop();
                        let f = self.pop();
                        let args = self.list_from(&l)?;
                        let parent = match f.obj().map(|f| self.get_proto(f)).transpose()?.flatten() {
                            Some(p) if self.constructor(&p.into()) => p,
                            _ => {
                                return Err(self.type_error("super constructor is not a constructor"));
                            }
                        };
                        let n = args.len();
                        self.stack.push(parent.into());
                        self.stack.extend(args);
                        match self.begin_new(n, Some(nt))? {
                            Some(v) => self.stack.push(v),
                            None => continue 'frame,
                        }
                    }
                    Op::DefaultSuper => {
                        let i = self.frames.len() - 1;
                        let f = &mut self.frames[i];
                        let args = core::mem::take(&mut f.args);
                        let (func, nt) = (f.func, f.new_target.clone());
                        let parent = match self.get_proto(func)? {
                            Some(p) if self.constructor(&p.into()) => p,
                            _ => {
                                return Err(self.type_error("super constructor is not a constructor"));
                            }
                        };
                        let v = self.construct(&parent.into(), &args, Some(nt))?;
                        self.stack.push(v.clone());
                        self.run_fields(&v, &func.into())?;
                    }
                    Op::RunFields => {
                        let c = self.pop();
                        let t = self.pop();
                        self.run_fields(&t, &c)?;
                    }
                    Op::RefKey => {
                        let n = self.stack.len();
                        if self.stack[n - 2].is_nullish() {
                            let m = format!("cannot read properties of {}", if self.stack[n - 2].is_undefined() { "undefined" } else { "null" });
                            return Err(self.type_error(&m));
                        }
                        if matches!(self.stack[n - 1], Value::Obj(_)) {
                            let k = self.stack[n - 1].clone();
                            let k = self.key(&k)?;
                            let v = self.key_value(k);
                            self.stack[n - 1] = v;
                        }
                    }
                    Op::Global => self.stack.push(self.global.into()),
                    Op::ToObject => {
                        let v = self.pop();
                        let o = self.to_object(&v)?;
                        self.stack.push(o.into());
                    }
                    Op::WithHas(n) => {
                        let Value::Obj(o) = *self.top() else { return Err(self.type_error("with requires an object")) };
                        let mut y = self.has(o, Key::atom(n))?;
                        if y && let Value::Obj(u) = self.get(o, Key::sym(SYM_UNSCOPABLES))? {
                            y = !self.get(u, Key::atom(n))?.truthy();
                        }
                        self.stack.push(y.into());
                    }
                    Op::Return => {
                        let v = self.pop();
                        done!(self.finish(v, floor)?)
                    }
                    Op::LeaveReturn => {
                        let v = self.pop();
                        done!(self.leave(3, v, floor)?)
                    }
                    Op::Throw => {
                        let v = self.pop();
                        return Err(v);
                    }
                    Op::EndFinally => {
                        let k = self.pop();
                        let v = self.pop();
                        match k {
                            Value::Num(1.0) => return Err(v),
                            Value::Num(k) if k > 1.0 => done!(self.leave(k as u8, v, floor)?),
                            _ => {}
                        }
                    }
                    Op::MakeArguments => {
                        let i = self.frames.len() - 1;
                        let args = self.frames[i].args.clone();
                        let o = self.add(self.p.object, Kind::Arguments);
                        self.heap.fresh += args.len() * 24;
                        let (n, func) = (args.len(), self.frames[i].func);
                        let iter = self.p.array_values;
                        let p = &mut self.heap.get_mut(o).props;
                        for (i, v) in args.into_iter().enumerate() {
                            p.push(Key::int(i as u32), v, ALL);
                        }
                        p.push(Key::atom(a::LENGTH), n.into(), HIDDEN);
                        p.push(Key::sym(SYM_ITERATOR), iter.into(), HIDDEN);
                        if !code.strict {
                            p.push(Key::atom(a::CALLEE), func.into(), HIDDEN);
                        }
                        self.stack.push(o.into());
                    }
                    Op::MakeRest => {
                        let i = self.frames.len() - 1;
                        let args = &self.frames[i].args;
                        let v = args.get(code.nparams as usize..).unwrap_or_default().to_vec();
                        let o = self.array(v);
                        self.stack.push(o.into());
                    }
                    Op::RequireObject => {
                        if self.top().is_nullish() {
                            return Err(self.type_error("cannot destructure undefined or null"));
                        }
                    }
                    Op::ObjRest(n) => {
                        let at = self.stack.len() - n as usize;
                        let keys: Vec<Value> = self.stack.drain(at..).collect();
                        let mut skip = Vec::new();
                        for k in keys {
                            skip.push(self.key(&k)?);
                        }
                        let src = self.pop();
                        let o = self.object();
                        self.copy_props(o, &src, &skip)?;
                        self.stack.push(o.into());
                    }
                    Op::IterInit(s) => {
                        let v = self.pop();
                        let s = base + s as usize;
                        if self.plain_array(&v) {
                            self.stack[s] = v;
                            self.stack[s + 1] = Value::Num(0.0);
                        } else {
                            let (it, next) = self.get_iter(&v)?;
                            self.stack[s] = it;
                            self.stack[s + 1] = next;
                        }
                        self.stack[s + 2] = Value::Bool(false);
                    }
                    Op::IterNext(s, t) => match self.step(base + s as usize)? {
                        Some(v) => self.stack.push(v),
                        None => self.pc = t as usize,
                    },
                    Op::IterStep(s) => {
                        let v = self.step(base + s as usize)?.unwrap_or_default();
                        self.stack.push(v);
                    }
                    Op::IterRest(s) => {
                        let mut out = Vec::new();
                        while let Some(v) = self.step(base + s as usize)? {
                            out.push(v);
                            self.spend()?;
                        }
                        let o = self.array(out);
                        self.stack.push(o.into());
                    }
                    Op::IterClose(s) => {
                        let s = base + s as usize;
                        if !matches!(self.stack[s + 2], Value::Bool(true)) && !matches!(self.stack[s + 1], Value::Num(_)) {
                            self.stack[s + 2] = Value::Bool(true);
                            let it = self.stack[s].clone();
                            self.close_iter_checked(&it)?;
                        }
                    }
                    Op::AsyncIterInit(s) => {
                        let v = self.pop();
                        let s = base + s as usize;
                        let (it, next) = match self.method_of(&v, Key::sym(SYM_ASYNC_ITERATOR))? {
                            Some(f) => {
                                let it = self.call(&f, v, &[])?;
                                let Value::Obj(o) = it else {
                                    return Err(self.type_error("result of the Symbol.asyncIterator method is not an object"));
                                };
                                let next = self.next_of(o)?;
                                (it, next)
                            }
                            None => {
                                // Eşzamanlı gezgin, değerleri beklenerek sarılır (prelude.js)
                                let (it, next) = self.get_iter(&v)?;
                                let f = self.get_name(self.p.async_iterator, "%fromSync")?;
                                let w = self.call(&f, Value::Undefined, &[it, next])?;
                                let Value::Obj(o) = w else {
                                    return Err(self.type_error("not iterable"));
                                };
                                let next = self.get(o, Key::atom(a::NEXT))?;
                                (w, next)
                            }
                        };
                        self.stack[s] = it;
                        self.stack[s + 1] = next;
                        self.stack[s + 2] = Value::Bool(false);
                    }
                    Op::AsyncIterCall(s) => {
                        let s = base + s as usize;
                        let (it, next) = (self.stack[s].clone(), self.stack[s + 1].clone());
                        // Bu çağrıdan ve beklemesinden çıkan hata gezgini kapatmaz
                        self.stack[s + 2] = Value::Bool(true);
                        let v = self.call(&next, it, &[])?;
                        self.stack.push(v);
                    }
                    Op::AsyncIterResult(s, t) => {
                        let Value::Obj(r) = self.pop() else {
                            return Err(self.type_error("iterator result is not an object"));
                        };
                        if self.get(r, Key::atom(a::DONE))?.truthy() {
                            self.pc = t as usize;
                        } else {
                            let v = self.get(r, Key::atom(a::VALUE))?;
                            self.stack[base + s as usize + 2] = Value::Bool(false);
                            self.stack.push(v);
                        }
                    }
                    Op::AsyncIterClose(s, t) => {
                        let s = base + s as usize;
                        if matches!(self.stack[s + 2], Value::Bool(true)) {
                            self.pc = t as usize;
                            continue;
                        }
                        self.stack[s + 2] = Value::Bool(true);
                        let it = self.stack[s].clone();
                        let throwing = matches!(self.stack[s + 4], Value::Num(1.0));
                        let r = match self.method_of(&it, Key::atom(a::RETURN)) {
                            Ok(Some(f)) => self.call(&f, it, &[]).map(Some),
                            Ok(None) => Ok(None),
                            Err(e) => Err(e),
                        };
                        match r {
                            Ok(Some(v)) => self.stack.push(v),
                            Ok(None) => self.pc = t as usize,
                            Err(_) if throwing => self.pc = t as usize,
                            Err(e) => return Err(e),
                        }
                    }
                    Op::CheckObject => {
                        if self.top().obj().is_none() {
                            return Err(self.type_error("iterator result is not an object"));
                        }
                    }
                    Op::ForInInit(s) => {
                        let v = self.pop();
                        let o = if v.is_nullish() {
                            Value::Undefined
                        } else {
                            let o = self.to_object(&v)?;
                            let keys = self.for_in_keys(o)?;
                            self.add(self.p.object, Kind::ForIn(o, keys, 0)).into()
                        };
                        self.stack[base + s as usize] = o;
                    }
                    Op::ForInNext(s, t) => match self.for_in_next(base + s as usize)? {
                        Some(v) => self.stack.push(v),
                        None => self.pc = t as usize,
                    },
                    Op::InitialYield => {
                        let i = self.frames.len() - 1;
                        let func = self.frames[i].func;
                        let (d, k) = if code.is_async { (self.p.async_generator, GenKind::AsyncGen) } else { (self.p.generator, GenKind::Sync) };
                        let p = self.proto_from(&func.into(), d)?;
                        let g = self.new_generator(p, k);
                        self.frames[i].generator = Some(g);
                        self.suspend(g, GenState::Start, false);
                        done!(self.deliver(g.into(), floor))
                    }
                    Op::Yield | Op::YieldRaw => {
                        let v = self.pop();
                        let g = self.frames[self.frames.len() - 1].generator.expect("üreteç");
                        self.suspend(g, GenState::Suspended, false);
                        done!(self.deliver(v, floor))
                    }
                    Op::Await => {
                        let v = self.pop();
                        let i = self.frames.len() - 1;
                        let g = self.frames[i].generator.expect("async");
                        let first = core::mem::replace(&mut self.frames[i].first, false);
                        let p = self.promise_of(v)?;
                        self.suspend(g, GenState::Suspended, true);
                        self.react(p, Reaction::Resume(g));
                        let out = match self.generator(g).kind {
                            GenKind::Async(p) if first => p.into(),
                            _ => Value::Undefined,
                        };
                        done!(self.deliver(out, floor))
                    }
                    Op::StarCall(s) => {
                        let mode = self.pop();
                        let v = self.pop();
                        let s = base + s as usize;
                        let it = self.stack[s].clone();
                        self.stack[s + 2] = mode.clone();
                        let r = match mode {
                            Value::Num(1.0) => match self.method_of(&it, Key::atom(a::THROW))? {
                                Some(f) => self.call(&f, it, &[v])?,
                                None => {
                                    self.close_iter(&it)?;
                                    return Err(self.type_error("iterator does not have a throw method"));
                                }
                            },
                            Value::Num(2.0) => match self.method_of(&it, Key::atom(a::RETURN))? {
                                Some(f) => self.call(&f, it, &[v])?,
                                None => done!(self.leave(3, v, floor)?),
                            },
                            _ => {
                                if let Value::Num(i) = self.stack[s + 1] {
                                    // Hızlı dizi gezgini
                                    self.stack[s + 2] = Value::Bool(false);
                                    let r = self.step(s)?;
                                    self.stack[s + 2] = Value::Num(0.0);
                                    let _ = i;
                                    let done = r.is_none();
                                    self.iter_result(r.unwrap_or_default(), done)
                                } else {
                                    let next = self.stack[s + 1].clone();
                                    self.call(&next, it, &[v])?
                                }
                            }
                        };
                        self.stack.push(r);
                    }
                    Op::StarCheck(s, t) => {
                        let r = self.pop();
                        let Value::Obj(o) = r else {
                            return Err(self.type_error("iterator result is not an object"));
                        };
                        if self.get(o, Key::atom(a::DONE))?.truthy() {
                            let v = self.get(o, Key::atom(a::VALUE))?;
                            if matches!(self.stack[base + s as usize + 2], Value::Num(2.0)) {
                                done!(self.leave(3, v, floor)?);
                            }
                            self.stack.push(v);
                            self.pc = t as usize;
                        } else if code.is_async {
                            let v = self.get(o, Key::atom(a::VALUE))?;
                            self.stack.push(v);
                        } else {
                            self.stack.push(r);
                        }
                    }
                    Op::Import => {
                        let v = self.pop();
                        let p = self.new_promise();
                        match self.to_str(&v) {
                            Ok(name) => self.imports.push(ImportRequest { from: code.source.name.clone(), name, promise: p }),
                            Err(e) => self.reject(p, e),
                        }
                        self.stack.push(p.into());
                    }
                    Op::ImportMeta => {
                        let m = self.modules.iter().position(|m| Rc::ptr_eq(&m.code.source, &code.source));
                        let o = match m.and_then(|m| self.modules[m].meta) {
                            Some(o) => o,
                            None => {
                                let o = self.object();
                                self.heap.get_mut(o).proto = None;
                                let u = code.source.name.as_str().into();
                                self.def_name(o, "url", Value::Str(u));
                                if let Some(m) = m {
                                    self.modules[m].meta = Some(o);
                                }
                                o
                            }
                        };
                        self.stack.push(o.into());
                    }
                    Op::SetCompletion => {
                        let v = self.pop();
                        self.stack[base] = v;
                    }
                }
            }
        }
    }

    fn assign_const(&mut self, n: Atom) -> Value {
        if n == a::SUPER {
            return self.ref_error("cannot delete a super property");
        }
        let m = format!("assignment to constant variable '{}'", self.names.get(n));
        self.type_error(&m)
    }

    #[inline]
    fn field(&mut self, code: &Code, h: u16, n: Atom, v: &Value) -> Res<Value> {
        let k = Key::atom(n);
        let hint = &code.hints[h as usize];
        if let Value::Obj(o) = v {
            let i = hint.get() as usize;
            let ob = self.heap.get(*o);
            if let Some(e) = ob.props.at(i)
                && e.key == k
                && !matches!(e.value, Value::Pair(..))
                && !matches!(ob.kind, Kind::Proxy(..))
            {
                return Ok(e.value.clone());
            }
            // Sıradan nesne: kendisinde ya da ilkörneklerinde
            let mut c = *o;
            for _ in 0..8 {
                let ob = self.heap.get(c);
                if ob.lazy
                    || !matches!(ob.kind, Kind::Plain | Kind::Function(_) | Kind::Host(..) | Kind::Native { .. } | Kind::Map(_) | Kind::Set(_) | Kind::Error)
                        && !(matches!(ob.kind, Kind::Array(_)) && n != a::LENGTH)
                    || ob.kind.exotic().is_some()
                {
                    break;
                }
                if let Some(e) = ob.props.at(i)
                    && e.key == k
                    && !matches!(e.value, Value::Pair(..))
                {
                    return Ok(e.value.clone());
                }
                if let Some(i) = ob.props.find(k) {
                    let e = ob.props.at(i).expect("bulundu");
                    if let Some((get, _)) = e.accessor() {
                        let Some(g) = get else { return Ok(Value::Undefined) };
                        return self.call(&g.into(), v.clone(), &[]);
                    }
                    if i < 65536 {
                        hint.set(i as u16);
                    }
                    return Ok(e.value.clone());
                }
                match ob.proto {
                    Some(p) => c = p,
                    None => return Ok(Value::Undefined),
                }
            }
        }
        self.get_v(v, k)
    }

    #[inline]
    fn index(&mut self, o: &Value, k: &Value) -> Res<Value> {
        if let Value::Num(x) = k {
            let i = *x as usize;
            if i as f64 == *x {
                match o {
                    Value::Obj(o) => match &self.heap.get(*o).kind {
                        Kind::Array(ar) => {
                            if let Some(v) = ar.dense.get(i)
                                && !matches!(v, Value::Hole)
                            {
                                return Ok(v.clone());
                            }
                        }
                        Kind::Typed { .. } => return Ok(self.typed_get(*o, i).unwrap_or_default()),
                        _ => {}
                    },
                    Value::Str(s) if i < s.len() => return Ok(JsStr::from_unit(s.at(i)).into()),
                    _ => {}
                }
            }
        }
        if o.is_nullish() {
            let t = if k.obj().is_some() { String::new() } else { format!(" (reading '{}')", self.show(k)) };
            let m = format!("cannot read properties of {}{t}", if matches!(o, Value::Null) { "null" } else { "undefined" });
            return Err(self.type_error(&m));
        }
        let k = self.key(k)?;
        self.get_v(o, k)
    }

    fn set_primitive(&mut self, o: &Value, k: Key, v: Value, strict: bool) -> Res<()> {
        if o.is_nullish() {
            let m = format!("cannot set properties of {} (setting '{}')", if matches!(o, Value::Null) { "null" } else { "undefined" }, self.key_text(k));
            return Err(self.type_error(&m));
        }
        let w = self.to_object(o)?;
        let p = self.heap.get(w).proto.unwrap_or(self.p.object);
        if (self.own(w, k).is_some() || !self.set_for(p, k, v, o)?) && strict {
            let m = format!("cannot create property '{}' on {}", self.key_text(k), self.type_of(o));
            return Err(self.type_error(&m));
        }
        Ok(())
    }

    fn remove(&mut self, o: &Value, k: Key, strict: bool) -> Res<()> {
        let o = self.to_object(o)?;
        let r = self.delete(o, k)?;
        if !r && strict {
            let m = format!("cannot delete property '{}'", self.key_text(k));
            return Err(self.type_error(&m));
        }
        self.stack.push(r.into());
        Ok(())
    }

    fn get_private(&mut self, o: &Value, k: &Value) -> Res<Value> {
        let (Value::Obj(b), Value::Sym(s)) = (o, k) else {
            return Err(self.type_error("cannot read private member from a non-object"));
        };
        let Some(e) = self.heap.get(*b).props.get(Key::sym(*s)).cloned() else {
            let m = format!("cannot read private member {} from an object whose class did not declare it", self.symbols[*s as usize].text.clone().unwrap_or(JsStr::empty()));
            return Err(self.type_error(&m));
        };
        match e.accessor() {
            Some((Some(g), _)) => self.call(&g.into(), o.clone(), &[]),
            Some(_) => Err(self.type_error("private accessor was defined without a getter")),
            None => Ok(e.value),
        }
    }

    fn set_private(&mut self, o: &Value, k: &Value, v: Value) -> Res<()> {
        let (Value::Obj(b), Value::Sym(s)) = (o, k) else {
            return Err(self.type_error("cannot write private member to a non-object"));
        };
        let k = Key::sym(*s);
        let Some(e) = self.heap.get_mut(*b).props.get_mut(k) else {
            return Err(self.type_error("cannot write private member to an object whose class did not declare it"));
        };
        match e.accessor() {
            Some((_, Some(s))) => {
                self.call(&s.into(), o.clone(), &[v])?;
            }
            Some(_) => return Err(self.type_error("private accessor was defined without a setter")),
            None if e.flags & W == 0 => {
                return Err(self.type_error("private method is not writable"));
            }
            None => e.value = v,
        }
        Ok(())
    }

    fn run_fields(&mut self, this: &Value, ctor: &Value) -> Res<()> {
        let list = match ctor.obj().map(|o| &self.heap.get(o).kind) {
            Some(Kind::Function(c)) => match c.fields {
                Some(l) => l,
                None => return Ok(()),
            },
            _ => match ctor {
                Value::Obj(o) => *o,
                _ => return Ok(()),
            },
        };
        let Kind::Array(ar) = &self.heap.get(list).kind else {
            return Ok(());
        };
        let items = ar.dense.clone();
        let Value::Obj(o) = this else { return Ok(()) };
        for methods in [true, false] {
            for it in items.chunks(3) {
                let (Value::Num(kind), f) = (&it[1], &it[2]) else {
                    continue;
                };
                let kind = *kind as u8;
                if (kind >= 3) != methods {
                    continue;
                }
                if kind >= 3 {
                    let Value::Sym(s) = it[0] else { continue };
                    let k = Key::sym(s);
                    let fo = f.obj();
                    let old = self.heap.get(*o).props.get(k).cloned();
                    let v = match (kind, old.as_ref().and_then(|e| e.accessor())) {
                        (3, _) => f.clone(),
                        (4, Some((None, s))) => pair(fo, s),
                        (4, None) => pair(fo, None),
                        (5, Some((g, None))) => pair(g, fo),
                        (5, None) => pair(None, fo),
                        _ => {
                            return Err(self.type_error("cannot initialize private method twice on the same object"));
                        }
                    };
                    if old.is_some_and(|e| e.accessor().is_none()) {
                        return Err(self.type_error("cannot initialize private method twice on the same object"));
                    }
                    self.heap.get_mut(*o).props.put(k, v, 0);
                    continue;
                }
                let v = if f.is_undefined() { Value::Undefined } else { self.call(f, this.clone(), &[])? };
                if kind == 2 {
                    continue;
                }
                let k = self.key(&it[0])?;
                if kind == 1
                    && let Value::Obj(f) = v
                {
                    self.name_method(f, k, 0);
                }
                if k.as_sym().is_some_and(|s| self.symbols[s as usize].private) {
                    if self.heap.get(*o).props.get(k).is_some() {
                        return Err(self.type_error("cannot initialize private field twice on the same object"));
                    }
                    self.heap.get_mut(*o).props.push(k, v, W);
                } else if !self.define(*o, k, Desc::data(v, ALL))? {
                    let m = format!("cannot define property '{}'", self.key_text(k));
                    return Err(self.type_error(&m));
                }
            }
        }
        Ok(())
    }

    /// Yöntemin adını anahtarından verir (`get x`, `[simge]`).
    fn name_method(&mut self, f: Obj, k: Key, kind: u8) {
        let Kind::Function(c) = &self.heap.get(f).kind else {
            return;
        };
        if kind == 0 && c.code.name != a::EMPTY && k.as_sym().is_none() {
            return;
        }
        let name = Key::atom(a::NAME);
        // Sınıfın kendi `name` üyesi varsa dokunulmaz
        if self.own(f, name).is_some_and(|e| !matches!(&e.value, Value::Str(s) if s.is_empty()) && kind == 0 && k.as_sym().is_none()) {
            return;
        }
        let t = match k.as_sym() {
            Some(s) => match (&self.symbols[s as usize].text, self.symbols[s as usize].private) {
                (Some(t), true) => format!("{t}"),
                (Some(t), _) => format!("[{t}]"),
                (None, _) => String::new(),
            },
            None => self.key_text(k),
        };
        let t = match kind {
            1 => format!("get {t}"),
            2 => format!("set {t}"),
            _ => t,
        };
        self.def(f, name, Value::Str(t.into()), C);
    }

    fn make_closure(&mut self, code: Rc<Code>, base: usize, up: &Rc<[u32]>, home: Option<Obj>) -> Obj {
        let ups: Rc<[u32]> = if code.captures.is_empty() {
            Rc::from([])
        } else {
            code.captures.iter().map(|c| if c.local { self.cell_at(base + c.index as usize) } else { up[c.index as usize] }).collect()
        };
        let proto = match (code.is_async, code.generator) {
            (false, false) => self.p.function,
            (true, false) => self.p.async_function,
            (false, true) => self.p.generator_function,
            _ => self.p.async_generator_function,
        };
        // Ok işlevleri `super`i dışarıdan alır
        let home = home.or_else(|| if code.arrow { self.frames.last().and_then(|f| f.home) } else { None });
        self.closure(proto, Closure { code, up: ups, home, fields: None })
    }

    fn template(&mut self, code: &Code, i: usize) -> Obj {
        let t = &code.templates[i];
        if let Some(o) = t.object.get() {
            return o;
        }
        let cooked = t.parts.iter().map(|p| p.0.clone().map_or(Value::Undefined, Value::Str)).collect();
        let raw = t.parts.iter().map(|p| Value::Str(p.1.clone())).collect();
        let (o, r) = (self.array(cooked), self.array(raw));
        crate::builtins::freeze(self, r);
        self.def(o, Key::atom(a::RAW), r.into(), 0);
        crate::builtins::freeze(self, o);
        t.object.set(Some(o));
        self.templates.push(o);
        o
    }

    /// Kaynağın kendi sayılabilir özelliklerini kopyalar.
    pub fn copy_props(&mut self, to: Obj, from: &Value, skip: &[Key]) -> Res<()> {
        if from.is_nullish() {
            return Ok(());
        }
        let src = self.to_object(from)?;
        for k in self.own_keys(src)? {
            if skip.contains(&k) {
                continue;
            }
            if self.get_own(src, k)?.is_some_and(|e| e.flags & EN != 0) {
                let v = self.get(src, k)?;
                self.define(to, k, Desc::data(v, ALL))?;
            }
        }
        Ok(())
    }

    /// Bağlı gezginin sıradaki değeri (yuvalar: gezgin, next, bitti)
    fn step(&mut self, s: usize) -> Res<Option<Value>> {
        if matches!(self.stack[s + 2], Value::Bool(true)) {
            return Ok(None);
        }
        if let Value::Num(i) = self.stack[s + 1] {
            let Value::Obj(o) = self.stack[s] else {
                return Ok(None);
            };
            let i = i as usize;
            let v = match &self.heap.get(o).kind {
                Kind::Array(ar) if i < ar.dense.len() && !matches!(ar.dense[i], Value::Hole) => ar.dense[i].clone(),
                Kind::Array(ar) if i < ar.len as usize => self.get(o, Key::int(i as u32))?,
                _ => {
                    self.stack[s + 2] = Value::Bool(true);
                    return Ok(None);
                }
            };
            self.stack[s + 1] = Value::Num(i as f64 + 1.0);
            return Ok(Some(v));
        }
        let (it, next) = (self.stack[s].clone(), self.stack[s + 1].clone());
        // Gezginin kendi hatası onu kapatmaz
        self.stack[s + 2] = Value::Bool(true);
        let r = self.iter_next(&it, &next)?;
        self.stack[s + 2] = Value::Bool(r.is_none());
        Ok(r)
    }

    fn for_in_keys(&mut self, o: Obj) -> Res<Vec<Key>> {
        let mut out: Vec<Key> = Vec::new();
        let mut hidden: Vec<Key> = Vec::new();
        let mut c = Some(o);
        while let Some(o) = c {
            let first = out.is_empty() && hidden.is_empty();
            let next = self.get_proto(o)?;
            // Yerleşik ilkörneklerin sayılabilir özelliği yoksa atlanır
            let skip = !first && !self.is_proxy(o) && matches!(self.heap.get(o).kind, Kind::Plain) && !self.heap.get(o).props.iter().any(|e| e.flags & EN != 0);
            if !skip {
                for k in self.own_keys(o)? {
                    if k.as_sym().is_some() || !first && (out.contains(&k) || hidden.contains(&k)) {
                        continue;
                    }
                    match self.get_own(o, k)? {
                        Some(e) if e.flags & EN != 0 => out.push(k),
                        Some(_) => hidden.push(k),
                        None => {}
                    }
                }
            }
            c = next;
        }
        Ok(out)
    }

    fn for_in_next(&mut self, s: usize) -> Res<Option<Value>> {
        let Value::Obj(w) = self.stack[s] else {
            return Ok(None);
        };
        loop {
            let Kind::ForIn(o, keys, i) = &mut self.heap.get_mut(w).kind else {
                return Ok(None);
            };
            let Some(&k) = keys.get(*i) else {
                return Ok(None);
            };
            *i += 1;
            let o = *o;
            // Gezerken silinenler atlanır
            let there = !self.is_proxy(o) && self.own(o, k).is_some() || self.has(o, k)?;
            if there {
                return Ok(Some(self.key_value(k)));
            }
        }
    }

    // ───────────────────────────── Üreteçler ─────────────────────────────

    /// Tepedeki çerçeveyi üretece kaldırır.
    fn suspend(&mut self, g: Obj, state: GenState, awaiting: bool) {
        let mut f = self.frames.pop().expect("çerçeve");
        f.pc = self.pc;
        let saved: Vec<Value> = self.stack.drain(f.base..).collect();
        self.stack.truncate(f.ret);
        if let Some(t) = self.frames.last() {
            self.pc = t.pc;
        }
        self.heap.fresh += saved.len() * 16 + 200;
        let gen_ = self.generator(g);
        gen_.stack = saved;
        gen_.frame = Some(Box::new(f));
        gen_.state = state;
        gen_.awaiting = awaiting;
    }

    /// Askıdaki çerçeveyi sürdürür. `mode`: 0 değer, 1 hata, 2 dönüş
    fn resume(&mut self, g: Obj, mode: u8, v: Value) -> Res<Value> {
        let gen_ = self.generator(g);
        let was = gen_.state;
        let awaiting = core::mem::replace(&mut gen_.awaiting, false);
        gen_.state = GenState::Running;
        let saved = core::mem::take(&mut gen_.stack);
        let Some(mut f) = gen_.frame.take() else {
            return Ok(Value::Undefined);
        };
        if self.frames.len() >= MAX_FRAMES {
            self.generator(g).state = GenState::Done;
            return Err(self.range_error("maximum call stack size exceeded"));
        }
        if let Some(t) = self.frames.last_mut() {
            t.pc = self.pc;
        }
        let floor = self.frames.len();
        f.ret = self.stack.len();
        f.base = f.ret;
        self.stack.extend(saved);
        self.pc = f.pc;
        let raw = !awaiting && self.pc > 0 && matches!(f.code.ops[self.pc - 1], Op::YieldRaw);
        self.frames.push(*f);
        if raw {
            self.stack.push(v);
            self.stack.push(Value::Num(mode as f64));
            return self.run(floor);
        }
        match mode {
            1 => self.run_from(floor, Some(v)),
            2 => match self.leave(3, v, floor) {
                Ok(Some(v)) => Ok(v),
                Ok(None) => self.run(floor),
                Err(e) => self.run_from(floor, Some(e)),
            },
            _ => {
                if was != GenState::Start {
                    self.stack.push(v);
                }
                self.run(floor)
            }
        }
    }

    /// `next`, `throw`, `return`: (değer, bitti mi)
    pub fn generator_resume(&mut self, this: &Value, mode: u8, v: Value) -> Res<Value> {
        let g = match this {
            Value::Obj(o) if matches!(&self.heap.get(*o).kind, Kind::Gen(g) if g.kind == GenKind::Sync) => *o,
            _ => return Err(self.type_error("not a generator object")),
        };
        match self.generator(g).state {
            GenState::Running => return Err(self.type_error("generator is already running")),
            GenState::Start if mode != 0 => {
                let gen_ = self.generator(g);
                gen_.state = GenState::Done;
                gen_.frame = None;
                gen_.stack = Vec::new();
            }
            _ => {}
        }
        if self.generator(g).state == GenState::Done {
            return match mode {
                0 => Ok(self.iter_result(Value::Undefined, true)),
                1 => Err(v),
                _ => Ok(self.iter_result(v, true)),
            };
        }
        let raw = |vm: &mut Vm| vm.generator(g).frame.as_ref().is_some_and(|f| matches!(f.code.ops[f.pc - 1], Op::YieldRaw));
        let r = self.nested(|vm| vm.resume(g, mode, v))?;
        let done = self.generator(g).state == GenState::Done;
        // `yield*` içteki sonucu olduğu gibi verir
        if !done && raw(self) { Ok(r) } else { Ok(self.iter_result(r, done)) }
    }

    pub fn async_generator_enqueue(&mut self, this: &Value, mode: u8, v: Value) -> Value {
        let p = self.new_promise();
        let g = match this {
            Value::Obj(o) if matches!(&self.heap.get(*o).kind, Kind::Gen(g) if g.kind == GenKind::AsyncGen) => *o,
            _ => {
                let e = self.type_error("not an async generator object");
                self.reject(p, e);
                return p.into();
            }
        };
        self.generator(g).queue.push((mode, v, p));
        self.async_generator_drain(g);
        p.into()
    }

    fn settle_request(&mut self, g: Obj, r: Res<(Value, bool)>) {
        let q = &mut self.generator(g).queue;
        if q.is_empty() {
            return;
        }
        let (_, _, p) = q.remove(0);
        match r {
            Ok((v, done)) => {
                let r = self.iter_result(v, done);
                self.resolve(p, r);
            }
            Err(e) => self.reject(p, e),
        }
    }

    fn async_generator_run(&mut self, g: Obj, mode: u8, v: Value) {
        let r = self.nested(|vm| vm.resume(g, mode, v));
        self.async_generator_after(g, r);
    }

    fn async_generator_after(&mut self, g: Obj, r: Res<Value>) {
        let gen_ = self.generator(g);
        if gen_.awaiting {
            return;
        }
        let done = gen_.state == GenState::Done;
        self.settle_request(g, r.map(|v| (v, done)));
    }

    fn async_generator_drain(&mut self, g: Obj) {
        loop {
            let gen_ = self.generator(g);
            if gen_.awaiting || gen_.state == GenState::Running {
                return;
            }
            let Some((mode, v, _)) = gen_.queue.first().cloned() else {
                return;
            };
            if gen_.state == GenState::Start && mode != 0 {
                gen_.state = GenState::Done;
                gen_.frame = None;
                gen_.stack = Vec::new();
            }
            let done = gen_.state == GenState::Done;
            let raw = gen_.frame.as_ref().is_some_and(|f| f.pc > 0 && matches!(f.code.ops[f.pc - 1], Op::YieldRaw));
            if mode == 2 && !raw {
                self.generator(g).awaiting = true;
                match self.promise_of(v) {
                    Ok(p) => return self.react(p, Reaction::GenReturn(g)),
                    Err(e) => self.after_return(g, true, e),
                }
            } else if done {
                self.settle_request(g, if mode == 0 { Ok((Value::Undefined, true)) } else { Err(v) });
            } else {
                self.async_generator_run(g, mode, v);
            }
        }
    }

    fn after_return(&mut self, g: Obj, failed: bool, v: Value) {
        let gen_ = self.generator(g);
        gen_.awaiting = false;
        if gen_.state == GenState::Done {
            self.settle_request(g, if failed { Err(v) } else { Ok((v, true)) });
        } else {
            self.async_generator_run(g, if failed { 1 } else { 2 }, v);
        }
    }

    // ───────────────────────────── Sözler ─────────────────────────────

    pub fn new_promise(&mut self) -> Obj {
        self.add(self.p.promise, Kind::Promise(Box::new(Promise { state: PState::Pending, value: Value::Undefined, handled: false, reactions: Vec::new() })))
    }

    pub fn promise(&mut self, p: Obj) -> &mut Promise {
        match &mut self.heap.get_mut(p).kind {
            Kind::Promise(p) => p,
            _ => unreachable!("söz değil"),
        }
    }

    pub fn is_promise(&self, v: &Value) -> Option<Obj> {
        v.obj().filter(|&o| matches!(self.heap.get(o).kind, Kind::Promise(_)))
    }

    /// Değerin sözü (`Promise.resolve`)
    fn promise_of(&mut self, v: Value) -> Res<Obj> {
        if let Some(p) = self.is_promise(&v)
            && matches!(self.get(p, Key::atom(a::CONSTRUCTOR))?, Value::Obj(c) if c == self.p.promise_ctor)
        {
            return Ok(p);
        }
        let p = self.new_promise();
        self.resolve(p, v);
        Ok(p)
    }

    fn settle_promise(&mut self, p: Obj, state: PState, v: Value) {
        let pr = self.promise(p);
        if pr.state != PState::Pending {
            return;
        }
        pr.state = state;
        pr.value = v.clone();
        let list = core::mem::take(&mut pr.reactions);
        if state == PState::Rejected && !pr.handled {
            self.rejected.push(p);
        }
        for r in list {
            self.jobs.push_back(Job::React(r, state == PState::Rejected, v.clone()));
        }
    }

    pub fn reject(&mut self, p: Obj, e: Value) {
        self.settle_promise(p, PState::Rejected, e);
    }

    /// Sözü değere bağlar; değer `then`li ise onu izler.
    pub fn resolve(&mut self, p: Obj, v: Value) {
        if let Value::Obj(o) = v {
            if o == p {
                let e = self.type_error("chaining cycle detected for promise");
                return self.reject(p, e);
            }
            match self.get(o, Key::atom(a::THEN)) {
                Err(e) => return self.reject(p, e),
                Ok(t) if self.callable(&t) => {
                    self.jobs.push_back(Job::Thenable(p, v, t));
                    return;
                }
                _ => {}
            }
        }
        self.settle_promise(p, PState::Fulfilled, v);
    }

    pub fn react(&mut self, p: Obj, r: Reaction) {
        let pr = self.promise(p);
        pr.handled = true;
        let (s, v) = (pr.state, pr.value.clone());
        if s == PState::Pending {
            pr.reactions.push(r);
        } else {
            self.jobs.push_back(Job::React(r, s == PState::Rejected, v));
        }
    }

    /// Bekleyen bütün küçük işleri çalıştırır.
    pub fn run_jobs(&mut self) {
        while let Some(j) = self.jobs.pop_front() {
            if self.killed {
                self.jobs.clear();
                return;
            }
            self.job(j);
            if self.heap.fresh > self.gc_at && self.depth == 0 && self.frames.is_empty() {
                self.gc();
            }
        }
    }

    fn job(&mut self, j: Job) {
        match j {
            Job::Call(f) => {
                let _ = self.call_top(&f, Value::Undefined, &[]);
            }
            Job::Thenable(p, t, f) => {
                let (ok, no) = crate::builtins::resolvers(self, p);
                if let Err(e) = self.call_top(&f, t, &[ok, no.clone()]) {
                    let _ = self.call(&no, Value::Undefined, &[e]);
                }
            }
            Job::React(Reaction::Resume(g), failed, v) => {
                let kind = self.generator(g).kind;
                let r = self.resume(g, failed as u8, v);
                if kind == GenKind::AsyncGen {
                    self.async_generator_after(g, r);
                    self.async_generator_drain(g);
                }
            }
            Job::React(Reaction::GenReturn(g), failed, v) => {
                self.after_return(g, failed, v);
                self.async_generator_drain(g);
            }
            Job::React(Reaction::Then { ok, fail, cap }, failed, v) => {
                let f = if failed { fail } else { ok };
                // Türeyen söz çağrı sürerken toplanmamalı
                let at = self.stack.len();
                if let Some((x, y)) = &cap {
                    self.stack.push(x.clone());
                    self.stack.push(y.clone());
                }
                let r = if self.callable(&f) {
                    self.call_top(&f, Value::Undefined, &[v])
                } else if failed {
                    Err(v)
                } else {
                    Ok(v)
                };
                self.stack.truncate(at);
                if let Some((yes, no)) = cap {
                    let _ = match r {
                        Ok(v) => self.call(&yes, Value::Undefined, &[v]),
                        Err(e) => self.call(&no, Value::Undefined, &[e]),
                    };
                }
            }
        }
    }

    // ───────────────────────────── Betikler ─────────────────────────────

    fn syntax(&mut self, e: SyntaxError, name: &str) -> Value {
        let v = self.error(self.p.syntax_error, &e.message);
        if let Value::Obj(o) = v {
            let s = format!("SyntaxError: {}\n    at {name}:{}", e.message, e.line);
            self.def(o, Key::atom(a::STACK), Value::Str(s.into()), HIDDEN);
        }
        v
    }

    fn code_closure(&mut self, code: Rc<Code>, up: Rc<[u32]>) -> Obj {
        self.closure(self.p.function, Closure { code, up, home: None, fields: None })
    }

    pub fn compile(&mut self, name: &str, text: &str, native: bool) -> Res<Obj> {
        self.compile_as(name, text, native, false)
    }

    /// `block`: üst düzey `let`, `const` ve `class` dışarıdan görünmez (`eval`)
    pub fn compile_as(&mut self, name: &str, text: &str, native: bool, block: bool) -> Res<Obj> {
        let src = Rc::new(Source { name: name.into(), text: text.into(), native, line: 1 });
        let t = src.text.clone();
        let r = Parser::new(&t, &mut self.names, false).program().and_then(|mut p| {
            if block && p.func.body.iter().any(|s| matches!(s, Stmt::Decl(Decl::Let | Decl::Const, ..) | Stmt::Class(_))) {
                let (out, body) = core::mem::take(&mut p.func.body).into_iter().partition(|s| matches!(unlabel(s), Stmt::Func(_)));
                p.func.body = out;
                p.func.body.push(Stmt::Block(body));
            }
            compiler::script(&p, &mut self.names, src)
        });
        match r {
            Ok(c) => Ok(self.code_closure(c, Rc::from([]))),
            Err(e) => Err(self.syntax(e, name)),
        }
    }

    /// Betiği çalıştırır; sonuç son ifadenin değeridir.
    pub fn eval(&mut self, name: &str, text: &str) -> Res<Value> {
        let f = self.compile(name, text, false)?;
        self.call_top(&f.into(), self.global.into(), &[])
    }

    /// `new Function` ve benzerleri: tek işlevlik kaynak
    pub fn function_from(&mut self, text: &str) -> Res<Obj> {
        let src = Rc::new(Source { name: "anonymous".into(), text: text.into(), native: false, line: 1 });
        let t = src.text.clone();
        let r = Parser::new(&t, &mut self.names, false).function_only().and_then(|f| compiler::function(&f, &mut self.names, src));
        match r {
            Ok(c) => Ok(self.make_closure(c, 0, &Rc::from([]), None)),
            Err(e) => Err(self.syntax(e, "anonymous")),
        }
    }

    pub fn unicode(&mut self) -> Rc<crate::unicode::Tables> {
        self.unicode.get_or_insert_with(|| Rc::new(crate::unicode::load())).clone()
    }

    pub fn global_const(&self, n: &str) -> Option<Value> {
        let e = self.lex.iter().find(|e| e.key.as_atom().is_some_and(|k| self.names.get(k).eq_str(n)))?;
        if let Value::Cell(c) = e.value { Some(self.heap.cell_get(c).clone()) } else { None }
    }

    // ───────────────────────────── Modüller ─────────────────────────────

    pub fn add_module(&mut self, url: &str, text: &str) -> Res<usize> {
        let src = Rc::new(Source { name: url.into(), text: text.into(), native: false, line: 1 });
        let t = src.text.clone();
        let r = Parser::new(&t, &mut self.names, true).program().and_then(|p| compiler::module(&p, &mut self.names, src).map(|m| (p, m)));
        let (p, m) = match r {
            Ok(x) => x,
            Err(e) => return Err(self.syntax(e, url)),
        };
        self.modules.push(Module {
            url: url.into(),
            code: m.code,
            hoist: m.hoist,
            requests: p.requests.into_iter().map(|r| (r, None)).collect(),
            own: m.names,
            imports: p.imports,
            exports: p.exports,
            cells: Vec::new(),
            func: None,
            namespace: None,
            ns_cell: None,
            meta: None,
            promise: None,
            seen: false,
        });
        Ok(self.modules.len() - 1)
    }

    /// Tek öntanımlı değeri olan modül (JSON)
    pub fn add_value_module(&mut self, url: &str, v: Value) -> Res<usize> {
        let i = self.add_module(url, "let v; export { v as default };")?;
        let c = self.heap.cell(v);
        let n = self.names.str("v");
        self.modules[i].cells.push((n, c));
        self.modules[i].promise = Some(self.new_promise());
        let p = self.modules[i].promise.expect("söz");
        self.resolve(p, Value::Undefined);
        Ok(i)
    }

    fn dep(&self, m: usize, name: &JsStr) -> Option<usize> {
        self.modules[m].requests.iter().find(|r| r.0 == *name).and_then(|r| r.1)
    }

    /// Bağımlılıklar önce olmak üzere modülün bütün ağacı
    fn module_order(&mut self, root: usize) -> Vec<usize> {
        self.modules.iter_mut().for_each(|m| m.seen = false);
        let mut out = Vec::new();
        let mut stack = Vec::from([(root, 0)]);
        self.modules[root].seen = true;
        while let Some((m, i)) = stack.pop() {
            match self.modules[m].requests.get(i) {
                None => out.push(m),
                Some(&(_, d)) => {
                    stack.push((m, i + 1));
                    if let Some(d) = d
                        && !self.modules[d].seen
                    {
                        self.modules[d].seen = true;
                        stack.push((d, 0));
                    }
                }
            }
        }
        out
    }

    /// Bütün ağaç yüklendikten sonra: hücreleri bağlar.
    pub fn link_module(&mut self, root: usize) -> Res<()> {
        let order = self.module_order(root);
        for &m in &order {
            if self.modules[m].cells.is_empty() {
                let own = self.modules[m].own.clone();
                let cells = own.into_iter().map(|(n, var)| (n, self.heap.cell(if var { Value::Undefined } else { Value::Hole }))).collect();
                self.modules[m].cells = cells;
            }
        }
        for &m in &order {
            if self.modules[m].func.is_some() || self.modules[m].promise.is_some() {
                continue;
            }
            let mut up: Vec<u32> = self.modules[m].cells.iter().map(|c| c.1).collect();
            let imports = self.modules[m].imports.clone();
            for i in &imports {
                let Some(d) = self.dep(m, &i.from) else {
                    return Err(self.type_error("module is not loaded"));
                };
                for (from, _) in &i.names {
                    let cell = match from {
                        None => self.ns_cell(d)?,
                        Some(n) => self.need_export(d, *n, &i.from)?,
                    };
                    up.push(cell);
                }
            }
            let again: Vec<(JsStr, Atom)> =
                self.modules[m].exports.iter().filter_map(|e| if let Export::From(s, Some(_), Some(o)) = e { Some((s.clone(), *o)) } else { None }).collect();
            for (from, n) in again {
                self.need_export(m, n, &from)?;
            }
            let code = self.modules[m].code.clone();
            let up: Rc<[u32]> = up.into();
            let f = self.code_closure(code, up.clone());
            self.modules[m].func = Some(f);
            let f = self.code_closure(self.modules[m].hoist.clone(), up);
            self.call_top(&f.into(), Value::Undefined, &[])?;
        }
        Ok(())
    }

    fn need_export(&mut self, m: usize, n: Atom, from: &JsStr) -> Res<u32> {
        let what = match self.resolve_export(m, n, &mut Vec::new())? {
            Some(AMBIGUOUS) => "provides conflicting star exports for name",
            Some(c) => return Ok(c),
            None => "does not provide an export named",
        };
        let t = format!("the requested module '{from}' {what} '{}'", self.names.get(n));
        Err(self.error(self.p.syntax_error, &t))
    }

    fn ns_cell(&mut self, m: usize) -> Res<u32> {
        if let Some(c) = self.modules[m].ns_cell {
            return Ok(c);
        }
        let ns = self.namespace(m)?;
        let c = self.heap.cell(ns.into());
        self.modules[m].ns_cell = Some(c);
        Ok(c)
    }

    fn resolve_export(&mut self, m: usize, n: Atom, seen: &mut Vec<(usize, Atom)>) -> Res<Option<u32>> {
        if seen.contains(&(m, n)) {
            return Ok(None);
        }
        seen.push((m, n));
        enum Hit {
            Local(Atom),
            From(JsStr, Option<Atom>),
        }
        let mut hit = None;
        let mut stars = Vec::new();
        for e in &self.modules[m].exports {
            match e {
                Export::Local(l, o) if *o == n => hit = Some(Hit::Local(*l)),
                Export::From(s, i, Some(o)) if *o == n => hit = Some(Hit::From(s.clone(), *i)),
                Export::From(s, None, None) => stars.push(s.clone()),
                _ => {}
            }
        }
        match hit {
            Some(Hit::Local(l)) => {
                if let Some(c) = self.modules[m].cells.iter().find(|c| c.0 == l) {
                    return Ok(Some(c.1));
                }
                // İçe alınıp yeniden verilen ad
                let found = self.modules[m].imports.iter().find_map(|i| i.names.iter().find(|x| x.1 == l).map(|x| (i.from.clone(), x.0)));
                let Some((from, name)) = found else {
                    return Ok(None);
                };
                self.reexport(m, &from, name, seen)
            }
            Some(Hit::From(s, i)) => self.reexport(m, &s, i, seen),
            None if n == a::DEFAULT => Ok(None),
            None => {
                let mut found = None;
                for s in stars {
                    if let Some(d) = self.dep(m, &s)
                        && let Some(c) = self.resolve_export(d, n, seen)?
                    {
                        if c == AMBIGUOUS || found.is_some_and(|f| f != c) {
                            return Ok(Some(AMBIGUOUS));
                        }
                        found = Some(c);
                    }
                }
                Ok(found)
            }
        }
    }

    fn reexport(&mut self, m: usize, from: &JsStr, name: Option<Atom>, seen: &mut Vec<(usize, Atom)>) -> Res<Option<u32>> {
        let Some(d) = self.dep(m, from) else {
            return Ok(None);
        };
        match name {
            Some(n) => self.resolve_export(d, n, seen),
            None => self.ns_cell(d).map(Some),
        }
    }

    fn export_names(&self, m: usize, seen: &mut Vec<usize>, out: &mut Vec<Atom>) {
        if seen.contains(&m) {
            return;
        }
        seen.push(m);
        for e in &self.modules[m].exports {
            match e {
                Export::Local(_, n) | Export::From(_, _, Some(n)) => {
                    if !out.contains(n) {
                        out.push(*n);
                    }
                }
                Export::From(s, _, None) => {
                    if let Some(d) = self.dep(m, s) {
                        let mut v = Vec::new();
                        self.export_names(d, seen, &mut v);
                        v.retain(|n| *n != a::DEFAULT && !out.contains(n));
                        out.extend(v);
                    }
                }
            }
        }
    }

    pub fn namespace(&mut self, m: usize) -> Res<Obj> {
        if let Some(o) = self.modules[m].namespace {
            return Ok(o);
        }
        let o = self.add(self.p.object, Kind::Namespace(Vec::new()));
        self.heap.get_mut(o).proto = None;
        self.modules[m].namespace = Some(o);
        let mut names = Vec::new();
        self.export_names(m, &mut Vec::new(), &mut names);
        names.sort_by(|x, y| self.names.get(*x).cmp(self.names.get(*y)));
        let mut v = Vec::new();
        for n in names {
            if let Some(c) = self.resolve_export(m, n, &mut Vec::new())?.filter(|&c| c != AMBIGUOUS) {
                v.push((n, c));
            }
        }
        let ob = self.heap.get_mut(o);
        ob.kind = Kind::Namespace(v);
        ob.props.push(Key::sym(SYM_TO_STRING_TAG), "Module".into(), 0);
        ob.extensible = false;
        Ok(o)
    }

    /// Bağlı modül ağacını sırayla çalıştırır; söz, hepsi bitince çözülür.
    pub fn run_module(&mut self, root: usize) -> Obj {
        let order = self.module_order(root);
        let mut last = None;
        let mut waiting = Vec::new();
        for m in order {
            if self.modules[m].promise.is_none() {
                if waiting.is_empty() {
                    let Some(f) = self.modules[m].func else {
                        continue;
                    };
                    let r = self.call_top(&f.into(), Value::Undefined, &[]);
                    let p = match r {
                        Ok(v) => self.is_promise(&v).unwrap_or_else(|| self.new_promise()),
                        Err(e) => {
                            let p = self.new_promise();
                            self.reject(p, e);
                            p
                        }
                    };
                    self.modules[m].promise = Some(p);
                } else {
                    // Üst düzey `await` bekleyen var: sıra ona bağlanır (prelude.js)
                    let list = self.array(waiting.iter().map(|&p| Value::Obj(p)).collect());
                    let func = self.modules[m].func.map_or(Value::Undefined, Value::Obj);
                    let p = self.new_promise();
                    self.modules[m].promise = Some(p);
                    let r = self.get_name(self.p.async_iterator, "%after").and_then(|g| self.call_top(&g, Value::Undefined, &[list.into(), func]));
                    match r {
                        Ok(v) => self.resolve(p, v),
                        Err(e) => self.reject(p, e),
                    }
                }
            }
            let Some(p) = self.modules[m].promise else {
                continue;
            };
            last = Some(p);
            match self.promise(p).state {
                PState::Fulfilled => {}
                PState::Rejected => break,
                PState::Pending => waiting.push(p),
            }
        }
        last.unwrap_or_else(|| {
            let p = self.new_promise();
            self.resolve(p, Value::Undefined);
            p
        })
    }

    /// `import()` isteğini karşılar: bağlı modül çalışır, bitince söz ad alanıyla çözülür.
    pub fn finish_import(&mut self, m: usize, promise: Obj) {
        let done = self.run_module(m);
        match self.namespace(m) {
            Err(e) => self.reject(promise, e),
            Ok(ns) => {
                let ok = self.native_fn("", 0, false, ns.into(), |vm, a| match &vm.heap.get(a.func).kind {
                    Kind::Native { data, .. } => Ok(data.clone()),
                    _ => Ok(Value::Undefined),
                });
                let cap = crate::builtins::resolvers(self, promise);
                self.react(done, Reaction::Then { ok: ok.into(), fail: Value::Undefined, cap: Some(cap) });
            }
        }
    }

    // ───────────────────────────── Gösterim ─────────────────────────────

    pub fn location(&self, f: &Frame, pc: usize) -> (String, u32) {
        let l = f.code.lines.partition_point(|l| (l.0 as usize) < pc.max(1));
        let line = f.code.lines.get(l.wrapping_sub(1)).map_or(0, |l| l.1);
        (f.code.source.name.clone(), line + f.code.source.line - 1)
    }

    /// Hataya, kurulduğu yerdeki çağrı dökümünü yazar.
    pub fn set_stack(&mut self, o: Obj) {
        let mut head = String::new();
        for n in [a::NAME, a::MESSAGE] {
            let mut c = Some(o);
            while let Some(x) = c {
                if let Some(Entry { value: Value::Str(s), .. }) = self.heap.get(x).props.get(Key::atom(n)) {
                    if !head.is_empty() && !s.is_empty() {
                        head.push_str(": ");
                    }
                    head.push_str(&format!("{s}"));
                    break;
                }
                c = self.heap.get(x).proto;
            }
        }
        let n = self.frames.len();
        for (i, f) in self.frames.iter().enumerate().rev().filter(|(_, f)| !f.code.source.native).take(10) {
            let (file, line) = self.location(f, if i + 1 == n { self.pc } else { f.pc });
            let name = self.names.get(f.code.name);
            head.push_str(&if name.is_empty() { format!("\n    at {file}:{line}") } else { format!("\n    at {name} ({file}:{line})") });
        }
        self.def(o, Key::atom(a::STACK), Value::Str(head.into()), HIDDEN);
    }

    /// Yan etkisiz kısa gösterim (hata iletileri için)
    fn show(&self, v: &Value) -> String {
        match v {
            Value::Str(s) => format!("{s}"),
            Value::Num(x) => crate::num::to_string(*x),
            Value::Sym(s) => format!("Symbol({})", self.symbols[*s as usize].text.clone().unwrap_or(JsStr::empty())),
            Value::Bool(b) => b.to_string(),
            Value::Null => "null".into(),
            Value::Obj(_) => "object".into(),
            _ => "undefined".into(),
        }
    }

    /// Yakalanmamış hatanın metni
    pub fn describe_error(&mut self, e: &Value) -> String {
        if let Value::Obj(o) = e
            && matches!(self.heap.get(*o).kind, Kind::Error)
            && let Ok(Value::Str(s)) = self.get(*o, Key::atom(a::STACK))
        {
            return format!("{s}");
        }
        match self.to_str(e) {
            Ok(s) => format!("{s}"),
            Err(_) => self.show(e),
        }
    }
}
