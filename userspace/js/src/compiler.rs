//! Sözdizim ağacından bayt koduna.
//!
//! Değişkenler yerel yuvalardadır; iç işlevlerin de kullandıkları birer
//! hücreye konur ve kapanış hücreleri taşır. `finally` ve gezgin kapatma,
//! [`Handler`] tablosuyla sanal makinede çözülür.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use crate::ast::*;
use crate::heap::{Obj, Value};
use crate::lexer::{Names, a};
use crate::parser::{SyntaxError, lexical_names, target_names, unlabel, var_names};
use crate::regexp::Regex;
use crate::str::JsStr;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Nop,
    Undefined,
    Null,
    True,
    False,
    Hole,
    Int(i32),
    Const(u32),
    Pop,
    Dup,
    Dup2,
    Swap,
    /// a b c → c a b
    Rot3,
    /// a b c d → d a b c
    Rot4,
    GetLocal(u16),
    SetLocal(u16),
    /// Değeri yığından alarak yazar
    PopLocal(u16),
    GetLocalCheck(u16, u32),
    SetLocalCheck(u16, u32),
    IncLocal(u16),
    DecLocal(u16),
    SetHole(u16),
    NewCell(u16),
    BoxLocal(u16),
    /// Aynı değerle yeni hücre (döngü turu)
    FreshCell(u16),
    GetCell(u16, u32),
    SetCell(u16, u32),
    InitCell(u16),
    GetUp(u16, u32),
    SetUp(u16, u32),
    InitUp(u16),
    GetGlobal(u16, u32),
    GetGlobalOrUndef(u32),
    SetGlobal(u32),
    DeclareVar(u32),
    DeclareFn(u32),
    /// (sabit mi, ad)
    DeclareLex(bool, u32),
    InitLex(u32),
    CheckLex(u32),
    ThrowConst(u32),
    ThrowBigInt,
    This,
    /// Yığındaki `this` ilk değerini aldı mı
    CheckThis,
    /// yeni-this eski-this → yeni-this; eskisi varsa hata
    CheckSuper,
    NewTarget,
    Home,
    Callee,
    GetField(u16, u32),
    SetField(u16, u32),
    GetIndex,
    SetIndex,
    /// nesne → işlev nesne
    GetMethod(u16, u32),
    GetMethodIndex,
    /// this anahtar ev → değer
    GetSuper,
    /// this anahtar ev değer → değer
    SetSuper,
    DeleteField(u32),
    DeleteIndex,
    DeleteName(u32),
    GetPrivate,
    SetPrivate,
    HasPrivate,
    NewObject,
    NewArray,
    /// Son `n` değerden dizi
    ArrayOf(u32),
    Append,
    AppendHole,
    AppendSpread,
    /// nesne değer → nesne
    DefineField(u32),
    /// nesne anahtar değer → nesne
    DefineIndex,
    DefineProto,
    CopyProps,
    ToKey,
    /// (durağan değil: sayılamaz mı, tür) nesne anahtar işlev → nesne
    DefineMethod(bool, u8),
    SetFnName,
    Regex(u32),
    Template(u32),
    Closure(u32),
    /// Yöntem: ev nesnesi yığının (0 = tepedeki, 1 = altındaki) değeridir
    Method(u16, u32),
    /// ata → kurucu ilkörnek
    Class(bool, u32),
    /// kurucu alanlar → kurucu
    SetFields,
    NewPrivate(u32),
    Bin(Bin),
    Not,
    Neg,
    Plus,
    BitNot,
    Typeof,
    Inc,
    Dec,
    ToNumeric,
    ToStr,
    Concat(u32),
    Jump(u32),
    JumpIf(u32),
    JumpIfNot(u32),
    /// Tepedeki değer yerinde kalır
    JumpIfKeep(u32),
    JumpIfNotKeep(u32),
    JumpIfNotNullishKeep(u32),
    /// Tepedeki boşsa atla (değer kalır)
    JumpNullish(u32),
    /// Tepenin altındaki boşsa atla
    JumpNullishUnder(u32),
    /// Tepedeki tanımsız değilse atla (kalır); tanımsızsa atılır
    JumpDefined(u32),
    /// `finally` ve gezgin kapatma bölgelerinden geçerek atla
    Leave(u32),
    Call(u32),
    CallSpread,
    New(u32),
    NewSpread,
    /// kurucu-ata yeni-hedef dizi → this
    SuperCall,
    /// Öntanımlı türemiş kurucu
    DefaultSuper,
    /// this kurucu → (alanlar kurulur)
    RunFields,
    Return,
    /// `finally`lerden geçerek dön
    LeaveReturn,
    /// değer this → dönüş değeri
    /// Üye anahtarını bir kez çevirir (yığında: nesne, anahtar)
    RefKey,
    /// Genel nesne
    Global,
    ToObject,
    /// Yığındaki `with` nesnesinde ad var mı (nesne kalır)
    WithHas(u32),
    // Sık çiftler (bkz. `fuse`)
    BinInt(Bin, i32),
    BinLocal(Bin, u16),
    /// Karşılaştırma tutmazsa atla
    JumpNot(Bin, u32),
    Throw,
    EndFinally,
    MakeArguments,
    MakeRest,
    RequireObject,
    /// Son `n` anahtar dışındakiler: kaynak anahtarlar… → nesne
    ObjRest(u32),
    IterInit(u16),
    AsyncIterInit(u16),
    /// (yuva, bitince atlanacak yer)
    IterNext(u16, u32),
    /// Sıradaki değer ya da tanımsız
    IterStep(u16),
    IterRest(u16),
    IterClose(u16),
    /// Async gezginin `next` çağrısı
    AsyncIterCall(u16),
    /// Beklenen sonucu çöz; bittiyse atla
    AsyncIterResult(u16, u32),
    /// Kapatmak için `return` çağrısı; yoksa atla
    AsyncIterClose(u16, u32),
    CheckObject,
    ForInInit(u16),
    ForInNext(u16, u32),
    InitialYield,
    Yield,
    /// Sürdürülünce değer ve kip yığına konur
    YieldRaw,
    Await,
    /// değer kip → sonuç
    StarCall(u16),
    /// sonuç → değer; bittiyse atla
    StarCheck(u16, u32),
    Import,
    ImportMeta,
    SetCompletion,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HandlerKind {
    Catch,
    Finally,
    /// Yuvadaki gezgini kapat
    Iter(u16),
}

#[derive(Debug, Clone, Copy)]
pub struct Handler {
    pub start: u32,
    pub end: u32,
    pub target: u32,
    pub kind: HandlerKind,
}

#[derive(Debug, Clone, Copy)]
pub struct Capture {
    pub local: bool,
    pub index: u16,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ctor {
    No,
    Base,
    Class,
    Derived,
}

pub struct TemplateSite {
    pub parts: Vec<(Option<JsStr>, JsStr)>,
    pub object: Cell<Option<Obj>>,
}

pub struct Code {
    pub ops: Vec<Op>,
    pub consts: Vec<Value>,
    pub hints: Vec<Cell<u16>>,
    pub funcs: Vec<Rc<Code>>,
    pub handlers: Vec<Handler>,
    pub lines: Vec<(u32, u32)>,
    pub regexes: Vec<(Rc<Regex>, JsStr, JsStr)>,
    pub templates: Vec<TemplateSite>,
    pub captures: Vec<Capture>,
    pub name: Atom,
    pub nparams: u16,
    pub nslots: u16,
    pub length: u16,
    pub strict: bool,
    pub is_async: bool,
    pub generator: bool,
    pub arrow: bool,
    pub ctor: Ctor,
    pub needs_args: bool,
    /// Türemiş kurucuda `this` yuvası
    pub this_slot: Option<u16>,
    pub has_iter: bool,
    pub source: Rc<Source>,
    pub span: (usize, usize),
}

pub struct Source {
    pub name: String,
    pub text: Rc<str>,
    /// Yerleşik kitaplık: `toString` kaynağı göstermez
    pub native: bool,
    /// Kaynağın ilk satırının dosyadaki yeri
    pub line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum BKind {
    Var,
    Let,
    Const,
    /// İşlev ifadesinin kendi adı: atama sessizce yok sayılır (katı kipte hata)
    SelfName,
    /// `with` nesnesi: içindeki adlar önce onda aranır
    With,
}

struct Binding {
    name: Atom,
    slot: u16,
    captured: bool,
    kind: BKind,
    init: bool,
    /// Boşluk yazan komutun yeri; denetim gerekmezse silinir
    hole: Option<usize>,
}

struct Scope {
    binds: Vec<Binding>,
    first: u16,
    /// `switch`: bildirim atlanabilir, denetim hep yapılır
    skip: bool,
}

struct UpVar {
    name: Atom,
    kind: BKind,
    capture: Capture,
}

struct Label {
    names: Vec<Atom>,
    is_loop: bool,
    switch: bool,
    breaks: Vec<usize>,
    continues: Vec<usize>,
    /// Açıldığı andaki bölge derinliği
    regions: u32,
    continue_regions: u32,
}

struct Fun {
    ops: Vec<Op>,
    consts: Vec<Value>,
    hints: u32,
    funcs: Vec<Rc<Code>>,
    handlers: Vec<Handler>,
    lines: Vec<(u32, u32)>,
    regexes: Vec<(Rc<Regex>, JsStr, JsStr)>,
    templates: Vec<TemplateSite>,
    scopes: Vec<Scope>,
    ups: Vec<UpVar>,
    inner: Vec<Atom>,
    slot: u16,
    max: u16,
    labels: Vec<Label>,
    pending: Vec<Atom>,
    regions: u32,
    strict: bool,
    derived: bool,
    is_async: bool,
    generator: bool,
    arrow: bool,
    /// En üstteki betik: sonuç değeri tutulur, bildirimler geneldir
    script: bool,
    has_iter: bool,
    /// Bloktaki işlevlerin üzerine yazamayacağı adlar: parametreler,
    /// betiğin üst düzey sözlüksel adları
    fixed: Vec<Atom>,
    chain: Vec<(Vec<usize>, Vec<usize>)>,
}

impl Fun {
    fn new(f: &Func) -> Fun {
        Fun {
            ops: Vec::new(),
            consts: Vec::new(),
            hints: 0,
            funcs: Vec::new(),
            handlers: Vec::new(),
            lines: Vec::new(),
            regexes: Vec::new(),
            templates: Vec::new(),
            scopes: Vec::new(),
            ups: Vec::new(),
            inner: f.inner.clone(),
            slot: 0,
            max: 0,
            labels: Vec::new(),
            pending: Vec::new(),
            regions: 0,
            strict: f.strict,
            derived: f.kind == FuncKind::Derived,
            is_async: f.is_async,
            generator: f.generator,
            arrow: f.kind == FuncKind::Arrow,
            script: false,
            has_iter: false,
            fixed: Vec::new(),
            chain: Vec::new(),
        }
    }
}

type Res<T = ()> = Result<T, SyntaxError>;

enum Place {
    Local(u16, bool, BKind, bool),
    Up(u16, BKind),
    Global,
}

pub struct Compiler<'a> {
    pub names: &'a mut Names,
    source: Rc<Source>,
    fns: Vec<Fun>,
    line: u32,
    /// Açık `with` sayısı
    withs: u32,
}

/// Modülün dış yüzü: adlar yukarıdan gelen hücrelerdedir.
pub struct ModuleCode {
    /// İşlev bildirimlerini kuran ön kod
    pub hoist: Rc<Code>,
    pub code: Rc<Code>,
    /// Üst düzey adlar ve `var`/işlev olup olmadıkları
    pub names: Vec<(Atom, bool)>,
}

pub fn script(p: &Program, names: &mut Names, source: Rc<Source>) -> Res<Rc<Code>> {
    let mut c = Compiler { names, source, fns: Vec::new(), line: 1, withs: 0 };
    c.fns.push(Fun::new(&p.func));
    c.f().script = true;
    c.f().strict = p.func.strict;
    c.open_scope();
    let slot = c.temp()?;
    debug_assert_eq!(slot, 0);
    // Üst düzey sözlüksel adlar ve genel değişkenler
    let mut lex = Vec::new();
    for s in &p.func.body {
        match unlabel(s) {
            Stmt::Decl(d @ (Decl::Let | Decl::Const), v, _) => {
                let mut n = Vec::new();
                v.iter().for_each(|(t, _)| target_names(t, &mut n));
                lex.extend(n.into_iter().map(|n| (n, *d == Decl::Const)));
            }
            Stmt::Class(k) => lex.extend(k.name.map(|n| (n, false))),
            _ => {}
        }
    }
    for &(n, _) in &lex {
        c.emit(Op::CheckLex(n));
    }
    let mut hide: Vec<Atom> = lex.iter().map(|l| l.0).collect();
    c.f().fixed.clone_from(&hide);
    for (n, k) in lex {
        c.emit(Op::DeclareLex(k, n));
    }
    let mut vars = Vec::new();
    p.func.body.iter().for_each(|s| var_names(s, &mut vars));
    if !p.func.strict {
        block_functions(&p.func.body, false, &mut hide, &mut vars);
    }
    vars.sort_unstable();
    vars.dedup();
    for v in vars {
        c.emit(Op::DeclareVar(v));
    }
    for s in &p.func.body {
        if let Stmt::Func(f) = unlabel(s) {
            c.closure(f)?;
            c.emit(Op::DeclareFn(f.name.unwrap_or(a::EMPTY)));
        }
    }
    for s in &p.func.body {
        c.stmt(s)?;
    }
    c.emit(Op::GetLocal(0));
    c.emit(Op::Return);
    c.finish(&p.func, 0, 0)
}

pub fn module(p: &Program, names: &mut Names, source: Rc<Source>) -> Res<ModuleCode> {
    let mut c = Compiler { names, source, fns: Vec::new(), line: 1, withs: 0 };
    let mut f = Fun::new(&p.func);
    f.strict = true;
    let mut own: Vec<(Atom, BKind)> = Vec::new();
    let mut add = |n: Atom, k: BKind| {
        if !own.iter().any(|o| o.0 == n) {
            own.push((n, k));
        }
    };
    let mut vars = Vec::new();
    p.func.body.iter().for_each(|s| var_names(s, &mut vars));
    vars.into_iter().for_each(|v| add(v, BKind::Var));
    for s in &p.func.body {
        match unlabel(s) {
            Stmt::Decl(d @ (Decl::Let | Decl::Const), v, _) => {
                let mut n = Vec::new();
                v.iter().for_each(|(t, _)| target_names(t, &mut n));
                n.into_iter().for_each(|n| add(n, if *d == Decl::Const { BKind::Const } else { BKind::Let }));
            }
            Stmt::Class(k) => k.name.into_iter().for_each(|n| add(n, BKind::Let)),
            Stmt::Func(k) => k.name.into_iter().for_each(|n| add(n, BKind::Var)),
            _ => {}
        }
    }
    let ups_of = |own: &[(Atom, BKind)]| -> Vec<UpVar> {
        let imports = p.imports.iter().flat_map(|i| i.names.iter().map(|n| (n.1, BKind::Const)));
        own.iter().copied().chain(imports).enumerate().map(|(i, (name, kind))| UpVar { name, kind, capture: Capture { local: false, index: i as u16 } }).collect()
    };
    // İşlevler, döngüsel bağımlılıklar için, modül çalışmadan önce kurulur
    let mut g = Fun::new(&p.func);
    g.strict = true;
    g.ups = ups_of(&own);
    c.fns.push(g);
    c.open_scope();
    for s in &p.func.body {
        if let Stmt::Func(f) = unlabel(s) {
            c.closure(f)?;
            c.store_init(f.name.unwrap_or(a::EMPTY));
        }
    }
    c.emit(Op::Undefined);
    c.emit(Op::Return);
    let hoist = c.finish(&Func { is_async: false, body: Vec::new(), ..p.func.head() }, 0, 0)?;
    let names_out = own.iter().map(|&(n, k)| (n, k == BKind::Var)).collect();
    f.ups = ups_of(&own);
    c.fns.push(f);
    c.open_scope();
    for s in &p.func.body {
        c.stmt(s)?;
    }
    c.emit(Op::Undefined);
    c.emit(Op::Return);
    Ok(ModuleCode { hoist, code: c.finish(&p.func, 0, 0)?, names: names_out })
}

pub fn function(f: &Rc<Func>, names: &mut Names, source: Rc<Source>) -> Res<Rc<Code>> {
    let mut c = Compiler { names, source, fns: Vec::new(), line: 1, withs: 0 };
    c.func_code(f)
}

/// Gevşek kipte bloklardaki işlevler dıştaki işlevde de `var` olarak görünür.
fn block_functions(body: &[Stmt], in_block: bool, hide: &mut Vec<Atom>, out: &mut Vec<Atom>) {
    let n = hide.len();
    if in_block {
        for s in body {
            if !matches!(unlabel(s), Stmt::Func(_)) {
                lexical_names(core::slice::from_ref(s), hide);
            }
        }
    }
    for s in body {
        match unlabel(s) {
            Stmt::Func(f) if in_block && !f.is_async && !f.generator => out.extend(f.name.filter(|n| !hide.contains(n))),
            s => inner_blocks(s, hide, out),
        }
    }
    hide.truncate(n);
}

fn inner_blocks(s: &Stmt, hide: &mut Vec<Atom>, out: &mut Vec<Atom>) {
    match unlabel(s) {
        Stmt::Block(b) => block_functions(b, true, hide, out),
        Stmt::If(_, x, y) => {
            inner_blocks(x, hide, out);
            y.iter().for_each(|y| inner_blocks(y, hide, out));
        }
        Stmt::For(i, _, _, b) => {
            let n = hide.len();
            if let ForInit::Decl(Decl::Let | Decl::Const, v) = i {
                v.iter().for_each(|(t, _)| target_names(t, hide));
            }
            inner_blocks(b, hide, out);
            hide.truncate(n);
        }
        Stmt::ForIn(_, h, _, b, _) => {
            let n = hide.len();
            if let ForHead::Decl(Decl::Let | Decl::Const, t) = h {
                target_names(t, hide);
            }
            inner_blocks(b, hide, out);
            hide.truncate(n);
        }
        Stmt::With(_, _, b) | Stmt::While(_, b) | Stmt::DoWhile(b, _) => inner_blocks(b, hide, out),
        Stmt::Try(b, c, f) => {
            block_functions(b, true, hide, out);
            if let Some((t, c)) = c {
                let n = hide.len();
                match t {
                    None | Some(Target::Ident(..)) => {}
                    Some(t) => target_names(t, hide),
                }
                block_functions(c, true, hide, out);
                hide.truncate(n);
            }
            f.iter().for_each(|f| block_functions(f, true, hide, out));
        }
        Stmt::Switch(_, c) => {
            let n = hide.len();
            for (_, b) in c {
                b.iter().filter(|s| !matches!(unlabel(s), Stmt::Func(_))).for_each(|s| lexical_names(core::slice::from_ref(s), hide));
            }
            c.iter().for_each(|(_, b)| block_functions(b, true, hide, out));
            hide.truncate(n);
        }
        _ => {}
    }
}

fn strip(e: &Expr) -> &Expr {
    if let Expr::Paren(e) = e { strip(e) } else { e }
}

/// Adsız işlev/sınıf: hesaplanan anahtarla adı çalışırken verilir.
fn anonymous(e: &Expr) -> bool {
    matches!(e, Expr::Func(f) if f.name.is_none()) || matches!(e, Expr::Class(c) if c.name.is_none())
}

impl Compiler<'_> {
    fn f(&mut self) -> &mut Fun {
        self.fns.last_mut().expect("işlev")
    }

    fn err<T>(&self, m: impl Into<String>) -> Res<T> {
        Err(SyntaxError { message: m.into(), line: self.line })
    }

    fn emit(&mut self, op: Op) -> usize {
        let line = self.line;
        let f = self.f();
        if f.lines.last().is_none_or(|l| l.1 != line) {
            f.lines.push((f.ops.len() as u32, line));
        }
        f.ops.push(op);
        f.ops.len() - 1
    }

    fn here(&mut self) -> u32 {
        self.f().ops.len() as u32
    }

    fn patch_to(&mut self, at: usize, to: u32) {
        let op = &mut self.f().ops[at];
        *op = match *op {
            Op::Jump(_) => Op::Jump(to),
            Op::JumpIf(_) => Op::JumpIf(to),
            Op::JumpIfNot(_) => Op::JumpIfNot(to),
            Op::JumpIfKeep(_) => Op::JumpIfKeep(to),
            Op::JumpIfNotKeep(_) => Op::JumpIfNotKeep(to),
            Op::JumpIfNotNullishKeep(_) => Op::JumpIfNotNullishKeep(to),
            Op::JumpNullish(_) => Op::JumpNullish(to),
            Op::JumpNullishUnder(_) => Op::JumpNullishUnder(to),
            Op::JumpDefined(_) => Op::JumpDefined(to),
            Op::Leave(_) => Op::Leave(to),
            Op::IterNext(s, _) => Op::IterNext(s, to),
            Op::ForInNext(s, _) => Op::ForInNext(s, to),
            Op::AsyncIterResult(s, _) => Op::AsyncIterResult(s, to),
            Op::AsyncIterClose(s, _) => Op::AsyncIterClose(s, to),
            Op::StarCheck(s, _) => Op::StarCheck(s, to),
            op => op,
        };
    }

    fn patch(&mut self, at: usize) {
        let h = self.here();
        self.patch_to(at, h);
    }

    fn patch_all(&mut self, v: &[usize]) {
        v.iter().for_each(|&p| self.patch(p));
    }

    fn hint(&mut self) -> u16 {
        let f = self.f();
        f.hints += 1;
        (f.hints - 1).min(u16::MAX as u32) as u16
    }

    fn constant(&mut self, v: Value) {
        let f = self.f();
        let i = f.consts.iter().rev().take(16).position(|c| match (c, &v) {
            (Value::Num(a), Value::Num(b)) => a.to_bits() == b.to_bits(),
            (Value::Str(a), Value::Str(b)) => a.same(b),
            _ => false,
        });
        let i = match i {
            Some(i) => f.consts.len() - 1 - i,
            None => {
                f.consts.push(v);
                f.consts.len() - 1
            }
        };
        self.emit(Op::Const(i as u32));
    }

    fn number(&mut self, x: f64) {
        if x == x as i32 as f64 && !(x == 0.0 && x.is_sign_negative()) {
            self.emit(Op::Int(x as i32));
        } else {
            self.constant(Value::Num(x));
        }
    }

    fn name_const(&mut self, n: Atom) {
        let s = self.names.get(n).clone();
        self.constant(Value::Str(s));
    }

    // ───────────────────────────── Kapsamlar ─────────────────────────────

    fn open_scope(&mut self) {
        let f = self.f();
        let first = f.slot;
        f.scopes.push(Scope { binds: Vec::new(), first, skip: false });
    }

    fn close_scope(&mut self) {
        let f = self.f();
        if let Some(s) = f.scopes.pop() {
            f.slot = s.first;
            // Hiç denetlenmeyen değişkenin boşluğu gereksizdir
            for b in s.binds {
                if let Some(h) = b.hole {
                    f.ops[h] = Op::Nop;
                }
            }
        }
    }

    fn temp(&mut self) -> Res<u16> {
        self.temps(1)
    }

    fn temps(&mut self, n: u16) -> Res<u16> {
        let f = self.f();
        let s = f.slot;
        if s > 60000 {
            return self.err("too many variables in one function");
        }
        f.slot += n;
        f.max = f.max.max(f.slot);
        Ok(s)
    }

    fn declare(&mut self, name: Atom, kind: BKind) -> Res<u16> {
        let slot = self.temp()?;
        self.declare_at(name, kind, slot);
        Ok(slot)
    }

    fn declare_at(&mut self, name: Atom, kind: BKind, slot: u16) {
        let f = self.f();
        let captured = f.inner.binary_search(&name).is_ok();
        let init = matches!(kind, BKind::Var | BKind::SelfName);
        f.scopes.last_mut().expect("kapsam").binds.push(Binding { name, slot, captured, kind, init, hole: None });
    }

    /// Bildirir ve ilk değerini (boşluk ya da tanımsız) yazar.
    fn declare_init(&mut self, name: Atom, kind: BKind) -> Res {
        let slot = self.declare(name, kind)?;
        self.prepare(slot, kind);
        Ok(())
    }

    fn prepare(&mut self, slot: u16, kind: BKind) {
        let b = self.f().scopes.last().and_then(|s| s.binds.last()).is_some_and(|b| b.captured);
        match (kind, b) {
            (BKind::Var | BKind::SelfName, true) => {
                self.emit(Op::Undefined);
                self.emit(Op::PopLocal(slot));
                self.emit(Op::BoxLocal(slot));
            }
            (BKind::Var | BKind::SelfName, false) => {
                self.emit(Op::Undefined);
                self.emit(Op::PopLocal(slot));
            }
            (_, true) => {
                self.emit(Op::NewCell(slot));
            }
            (_, false) => {
                let at = self.emit(Op::SetHole(slot));
                if let Some(b) = self.f().scopes.last_mut().and_then(|s| s.binds.last_mut()) {
                    b.hole = Some(at);
                }
            }
        }
    }

    fn resolve_in(&mut self, depth: usize, n: Atom) -> Option<(Capture, BKind)> {
        let f = &self.fns[depth];
        for s in f.scopes.iter().rev() {
            if let Some(b) = s.binds.iter().rev().find(|b| b.name == n) {
                debug_assert!(b.captured, "yakalanmayan değişken: {}", self.names.get(n));
                return Some((Capture { local: true, index: b.slot }, b.kind));
            }
        }
        if let Some(i) = f.ups.iter().position(|u| u.name == n) {
            return Some((Capture { local: false, index: i as u16 }, f.ups[i].kind));
        }
        let (capture, kind) = self.resolve_in(depth.checked_sub(1)?, n)?;
        let f = &mut self.fns[depth];
        f.ups.push(UpVar { name: n, kind, capture });
        Some((Capture { local: false, index: f.ups.len() as u16 - 1 }, kind))
    }

    fn resolve(&mut self, n: Atom) -> Place {
        let f = self.f();
        for s in f.scopes.iter_mut().rev() {
            let skip = s.skip;
            if let Some(b) = s.binds.iter_mut().rev().find(|b| b.name == n) {
                let check = !b.init || skip && !matches!(b.kind, BKind::Var | BKind::SelfName);
                if check {
                    b.hole = None;
                }
                return Place::Local(b.slot, b.captured, b.kind, check);
            }
        }
        let d = self.fns.len() - 1;
        match self.resolve_in(d, n) {
            Some((c, k)) => Place::Up(c.index, k),
            None => Place::Global,
        }
    }

    fn mark_init(&mut self, n: Atom) {
        for s in self.f().scopes.iter_mut().rev() {
            if let Some(b) = s.binds.iter_mut().rev().find(|b| b.name == n) {
                b.init = true;
                return;
            }
        }
    }

    /// Adın bildirimiyle burası arasındaki `with` nesneleri, içten dışa
    fn withs_for(&self, n: Atom) -> Vec<Atom> {
        let mut out = Vec::new();
        if self.withs > 0 && !matches!(format!("{}", self.names.get(n)).as_bytes().first(), Some(b'#' | b'%')) {
            for b in self.fns.iter().rev().flat_map(|f| f.scopes.iter().rev()).flat_map(|s| s.binds.iter().rev()) {
                if b.name == n {
                    break;
                }
                if b.kind == BKind::With {
                    out.push(b.name);
                }
            }
        }
        out
    }

    /// Ad bir `with` nesnesindeyse `there`, değilse `other` çalışır.
    fn through(&mut self, n: Atom, there: impl Fn(&mut Self), other: impl FnOnce(&mut Self)) {
        let mut ends = Vec::new();
        for w in self.withs_for(n) {
            self.load_plain(w);
            self.emit(Op::WithHas(n));
            let no = self.emit(Op::JumpIfNot(0));
            there(self);
            ends.push(self.emit(Op::Jump(0)));
            self.patch(no);
            self.emit(Op::Pop);
        }
        other(self);
        self.patch_all(&ends);
    }

    fn load(&mut self, n: Atom) {
        self.through(
            n,
            |c| {
                let h = c.hint();
                c.emit(Op::GetField(h, n));
            },
            |c| c.load_plain(n),
        );
    }

    fn store(&mut self, n: Atom) {
        self.through(
            n,
            |c| {
                c.emit(Op::Swap);
                let h = c.hint();
                c.emit(Op::SetField(h, n));
            },
            |c| c.store_plain(n),
        );
    }

    fn load_plain(&mut self, n: Atom) {
        match self.resolve(n) {
            Place::Local(s, true, _, _) => self.emit(Op::GetCell(s, n)),
            Place::Local(s, _, _, true) => self.emit(Op::GetLocalCheck(s, n)),
            Place::Local(s, ..) => self.emit(Op::GetLocal(s)),
            Place::Up(i, _) => self.emit(Op::GetUp(i, n)),
            Place::Global if n == a::UNDEFINED => self.emit(Op::Undefined),
            Place::Global => {
                let h = self.hint();
                self.emit(Op::GetGlobal(h, n))
            }
        };
    }

    /// Atama; değer yığında kalır.
    fn store_plain(&mut self, n: Atom) {
        let p = self.resolve(n);
        if let Place::Local(_, _, k, _) | Place::Up(_, k) = p {
            if k == BKind::SelfName {
                if self.f().strict {
                    self.emit(Op::ThrowConst(n));
                }
                return;
            }
            if k == BKind::Const {
                // Henüz ilk değerini almadıysa önce o hata verilir
                self.load_plain(n);
                self.emit(Op::ThrowConst(n));
                return;
            }
        }
        match p {
            Place::Local(s, true, ..) => self.emit(Op::SetCell(s, n)),
            Place::Local(s, _, _, true) => self.emit(Op::SetLocalCheck(s, n)),
            Place::Local(s, ..) => self.emit(Op::SetLocal(s)),
            Place::Up(i, _) => self.emit(Op::SetUp(i, n)),
            Place::Global => self.emit(Op::SetGlobal(n)),
        };
    }

    /// Bildirimin ilk değeri; yığından alınır.
    fn store_init(&mut self, n: Atom) {
        match self.resolve(n) {
            Place::Local(s, true, ..) => self.emit(Op::InitCell(s)),
            Place::Local(s, ..) => self.emit(Op::PopLocal(s)),
            Place::Up(i, _) => self.emit(Op::InitUp(i)),
            Place::Global => self.emit(Op::InitLex(n)),
        };
        self.mark_init(n);
    }

    fn lexical_scope(&mut self, body: &[&[Stmt]], skip: bool) -> Res {
        self.open_scope();
        if let Some(s) = self.f().scopes.last_mut() {
            s.skip = skip;
        }
        self.declare_lexical(body, false)?;
        for s in body.iter().copied().flatten() {
            if let Stmt::Func(f) = unlabel(s) {
                self.closure(f)?;
                self.store_init(f.name.unwrap_or(a::EMPTY));
            }
        }
        Ok(())
    }

    fn declare_lexical(&mut self, body: &[&[Stmt]], top: bool) -> Res {
        for s in body.iter().copied().flatten() {
            match unlabel(s) {
                Stmt::Decl(d @ (Decl::Let | Decl::Const), v, _) => {
                    let mut n = Vec::new();
                    v.iter().for_each(|(t, _)| target_names(t, &mut n));
                    for n in n {
                        self.declare_init(n, if *d == Decl::Const { BKind::Const } else { BKind::Let })?;
                    }
                }
                Stmt::Class(c) => {
                    if let Some(n) = c.name {
                        self.declare_init(n, BKind::Let)?;
                    }
                }
                Stmt::Func(f) if !top => {
                    if let Some(n) = f.name
                        && !self.f().scopes.last().is_some_and(|s| s.binds.iter().any(|b| b.name == n))
                    {
                        self.declare_init(n, BKind::Var)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    // ───────────────────────────── İşlevler ─────────────────────────────

    fn closure(&mut self, f: &Rc<Func>) -> Res {
        let i = self.func_index(f)?;
        self.emit(Op::Closure(i));
        Ok(())
    }

    fn func_index(&mut self, f: &Rc<Func>) -> Res<u32> {
        let line = self.line;
        let c = self.func_code(f)?;
        self.line = line;
        let g = self.f();
        g.funcs.push(c);
        Ok(g.funcs.len() as u32 - 1)
    }

    fn func_code(&mut self, f: &Rc<Func>) -> Res<Rc<Code>> {
        self.line = f.line;
        if self.fns.len() > 200 {
            return self.err("functions nested too deeply");
        }
        self.fns.push(Fun::new(f));
        let r = self.func_in(f);
        if r.is_err() {
            self.fns.pop();
        }
        r
    }

    fn func_in(&mut self, f: &Rc<Func>) -> Res<Rc<Code>> {
        self.open_scope();
        let nparams = f.params.len() as u16;
        self.temps(nparams)?;
        let arrow = f.kind == FuncKind::Arrow;
        if f.self_name {
            let n = f.name.unwrap_or(a::EMPTY);
            let s = self.declare(n, BKind::SelfName)?;
            self.emit(Op::Callee);
            self.emit(Op::PopLocal(s));
            self.box_last(s);
            // Parametre ve değişkenler bu adı gölgeleyebilir
            let slot = self.f().slot;
            self.open_scope();
            self.f().slot = slot;
        }
        if !arrow {
            // Ok işlevlerinin gereksindiği sözde değişkenler
            let has = |c: &mut Self, n: Atom| c.f().inner.binary_search(&n).is_ok();
            if f.kind == FuncKind::Derived {
                let s = self.declare(a::THIS, BKind::Let)?;
                self.prepare(s, BKind::Let);
                if let Some(b) = self.f().scopes.last_mut().and_then(|s| s.binds.last_mut()) {
                    // Denetim hep yapılır
                    b.hole = None;
                }
            } else if has(self, a::THIS) {
                self.pseudo(a::THIS, Op::This)?;
            }
            if has(self, a::NEW_TARGET) {
                self.pseudo(a::NEW_TARGET, Op::NewTarget)?;
            }
            if has(self, a::HOME) {
                self.pseudo(a::HOME, Op::Home)?;
            }
            if has(self, a::SELF) {
                self.pseudo(a::SELF, Op::Callee)?;
            }
        }
        let mut pnames = Vec::new();
        f.params.iter().for_each(|p| target_names(&p.target, &mut pnames));
        f.rest.iter().for_each(|r| target_names(r, &mut pnames));
        let simple = f.rest.is_none() && f.params.iter().all(|p| p.default.is_none() && matches!(p.target, Target::Ident(..)));
        let mut vars = Vec::new();
        f.body.iter().for_each(|s| var_names(s, &mut vars));
        let mut funcs = Vec::new();
        for s in &f.body {
            if let Stmt::Func(g) = unlabel(s) {
                funcs.push(g);
                vars.extend(g.name);
            }
        }
        let lex = {
            let mut l = Vec::new();
            f.body.iter().filter(|s| !matches!(unlabel(s), Stmt::Func(_))).for_each(|s| lexical_names(core::slice::from_ref(s), &mut l));
            l
        };
        let needs_arguments =
            f.uses_args && !arrow && !pnames.contains(&a::ARGUMENTS) && !(simple && lex.contains(&a::ARGUMENTS)) && !(simple && funcs.iter().any(|g| g.name == Some(a::ARGUMENTS)));
        if needs_arguments {
            let s = self.declare(a::ARGUMENTS, BKind::Var)?;
            self.emit(Op::MakeArguments);
            self.emit(Op::PopLocal(s));
            self.box_last(s);
        }
        if simple {
            for (i, p) in f.params.iter().enumerate() {
                let Target::Ident(n, _) = p.target else {
                    continue;
                };
                // Yinelenen adda sonuncusu geçerlidir
                self.declare_at(n, BKind::Var, i as u16);
                self.box_last(i as u16);
            }
        } else {
            for &n in &pnames {
                self.declare_init(n, BKind::Let)?;
            }
            for (i, p) in f.params.iter().enumerate() {
                self.emit(Op::GetLocal(i as u16));
                if let Some(d) = &p.default {
                    self.default_value(d)?;
                }
                self.bind(&p.target, Some(Decl::Let))?;
            }
            if let Some(r) = &f.rest {
                self.emit(Op::MakeRest);
                self.bind(r, Some(Decl::Let))?;
            }
            for s in self.f().scopes.last_mut().into_iter() {
                for b in &mut s.binds {
                    if pnames.contains(&b.name) {
                        b.kind = BKind::Var;
                    }
                }
            }
        }
        if !f.strict {
            let mut hide = lex.clone();
            hide.extend_from_slice(&pnames);
            block_functions(&f.body, false, &mut hide, &mut vars);
            self.f().fixed.clone_from(&pnames);
        }
        vars.sort_unstable();
        vars.dedup();
        for v in vars {
            if !pnames.contains(&v) && !(v == a::ARGUMENTS && needs_arguments) {
                self.declare_init(v, BKind::Var)?;
            }
        }
        self.declare_lexical(&[&f.body], true)?;
        if f.generator {
            self.emit(Op::InitialYield);
        }
        if matches!(f.kind, FuncKind::Constructor) {
            self.emit(Op::This);
            self.emit(Op::Callee);
            self.emit(Op::RunFields);
        }
        for g in funcs {
            self.closure(g)?;
            self.store_init(g.name.unwrap_or(a::EMPTY));
        }
        for s in &f.body {
            self.stmt(s)?;
        }
        self.emit(Op::Undefined);
        self.ret();
        self.finish(f, nparams, f.params.iter().position(|p| p.default.is_some()).unwrap_or(f.params.len()) as u16)
    }

    fn pseudo(&mut self, n: Atom, op: Op) -> Res {
        let s = self.declare(n, BKind::Var)?;
        self.emit(op);
        self.emit(Op::PopLocal(s));
        self.box_last(s);
        Ok(())
    }

    fn box_last(&mut self, slot: u16) {
        if self.f().scopes.last().and_then(|s| s.binds.last()).is_some_and(|b| b.captured) {
            self.emit(Op::BoxLocal(slot));
        }
    }

    fn finish(&mut self, f: &Func, nparams: u16, length: u16) -> Res<Rc<Code>> {
        while !self.f().scopes.is_empty() {
            self.close_scope();
        }
        let mut g = self.fns.pop().expect("işlev");
        strip_nops(&mut g);
        let ctor = match f.kind {
            FuncKind::Normal if !f.is_async && !f.generator => Ctor::Base,
            FuncKind::Constructor => Ctor::Class,
            FuncKind::Derived => Ctor::Derived,
            _ => Ctor::No,
        };
        let needs_args = g.ops.iter().any(|o| matches!(o, Op::MakeArguments | Op::MakeRest | Op::DefaultSuper));
        Ok(Rc::new(Code {
            ops: g.ops,
            consts: g.consts,
            hints: alloc::vec![Cell::new(0); (g.hints as usize).min(65536)],
            funcs: g.funcs,
            handlers: g.handlers,
            lines: g.lines,
            regexes: g.regexes,
            templates: g.templates,
            captures: g.ups.iter().map(|u| u.capture).collect(),
            name: f.name.map_or(a::EMPTY, |n| if n == a::DEFAULT_STAR { a::DEFAULT } else { n }),
            nparams,
            nslots: g.max,
            length,
            strict: f.strict,
            is_async: f.is_async,
            generator: f.generator,
            arrow: f.kind == FuncKind::Arrow,
            ctor,
            needs_args,

            this_slot: (f.kind == FuncKind::Derived).then_some(nparams),
            has_iter: g.has_iter,
            source: self.source.clone(),
            span: f.span,
        }))
    }

    /// Yığındaki değerle dön
    fn ret(&mut self) {
        let f = self.f();
        let deep = f.regions > 0;
        self.emit(if deep { Op::LeaveReturn } else { Op::Return });
    }

    /// `this`i denetlemeden yükler (boşluk olabilir)
    fn load_raw(&mut self, n: Atom) {
        match self.resolve(n) {
            Place::Local(s, true, ..) => self.emit(Op::GetCell(s, a::EMPTY)),
            Place::Local(s, ..) => self.emit(Op::GetLocal(s)),
            Place::Up(i, _) => self.emit(Op::GetUp(i, a::EMPTY)),
            Place::Global => self.emit(Op::Undefined),
        };
    }

    fn this(&mut self) {
        let script = self.fns[0].script;
        let f = self.fns.last().expect("işlev");
        // Türemiş kurucuda ve ok işlevlerinde `this` bir değişkendir
        if f.arrow || f.derived {
            match self.resolve(a::THIS) {
                Place::Global => {
                    // En dıştaki ok işlevi: çağıranın verdiği `this` sayılmaz
                    self.emit(if script { Op::Global } else { Op::Undefined });
                }
                _ => {
                    self.load_raw(a::THIS);
                    self.emit(Op::CheckThis);
                }
            }
        } else {
            self.emit(Op::This);
        }
    }

    fn pseudo_load(&mut self, n: Atom, op: Op) {
        if self.f().arrow {
            match self.resolve(n) {
                Place::Global => self.emit(op),
                _ => {
                    self.load_raw(n);
                    0
                }
            };
        } else {
            self.emit(op);
        }
    }

    // ───────────────────────────── Deyimler ─────────────────────────────

    fn block(&mut self, b: &[Stmt]) -> Res {
        self.lexical_scope(&[b], false)?;
        for s in b {
            self.stmt(s)?;
        }
        self.close_scope();
        Ok(())
    }

    fn stmt(&mut self, s: &Stmt) -> Res {
        if self.f().script && matches!(s, Stmt::If(..) | Stmt::With(..) | Stmt::While(..) | Stmt::DoWhile(..) | Stmt::For(..) | Stmt::ForIn(..) | Stmt::Switch(..) | Stmt::Try(..)) {
            self.emit(Op::Undefined);
            self.emit(Op::SetCompletion);
        }
        match s {
            Stmt::Empty => {}
            Stmt::Expr(e) => {
                if self.f().script {
                    self.expr(e)?;
                    self.emit(Op::SetCompletion);
                } else {
                    self.discard(e)?;
                }
            }
            Stmt::Decl(d, v, line) => {
                self.line = *line;
                for (t, init) in v {
                    self.declarator(*d, t, init.as_ref())?;
                }
            }
            Stmt::Func(f) => {
                // Gevşek kipte bloktaki işlev dıştaki `var`a da yazılır
                let n = f.name.unwrap_or(a::EMPTY);
                let g = self.f();
                if !g.strict && !f.is_async && !f.generator && g.scopes.len() > 1 {
                    let top = g.scopes.len() - 1;
                    let here = g.scopes[top].binds.iter().any(|b| b.name == n) && !g.fixed.contains(&n);
                    // Araya giren sözlüksel ad varsa yazılmaz
                    let outer = g.scopes[..top].iter().rev().find_map(|s| s.binds.iter().find(|b| b.name == n)).map(|b| b.kind);
                    let script = g.script;
                    if here && (outer == Some(BKind::Var) || outer.is_none() && script) {
                        self.load(n);
                        let scope = self.f().scopes.pop();
                        self.store(n);
                        self.emit(Op::Pop);
                        self.f().scopes.extend(scope);
                    }
                }
            }
            Stmt::Class(c) => {
                self.class(c)?;
                self.store_init(c.name.unwrap_or(a::EMPTY));
            }
            Stmt::Return(e) => {
                match e {
                    Some(e) => {
                        self.expr(e)?;
                        if self.f().is_async && self.f().generator {
                            self.emit(Op::Await);
                        }
                    }
                    None => {
                        self.emit(Op::Undefined);
                    }
                }
                self.ret();
            }
            Stmt::If(c, t, e) => {
                let no = self.cond_jump(c, false)?;
                self.stmt(t)?;
                match e {
                    Some(e) => {
                        let end = self.emit(Op::Jump(0));
                        self.patch_all(&no);
                        self.stmt(e)?;
                        self.patch(end);
                    }
                    None => self.patch_all(&no),
                }
            }
            Stmt::With(o, w, b) => {
                self.open_scope();
                self.expr(o)?;
                self.emit(Op::ToObject);
                self.declare_init(*w, BKind::With)?;
                self.store_init(*w);
                self.mark_init(*w);
                self.withs += 1;
                self.stmt(b)?;
                self.withs -= 1;
                self.close_scope();
            }
            Stmt::While(c, b) => {
                self.open_label(true);
                let top = self.here();
                let no = self.cond_jump(c, false)?;
                self.stmt(b)?;
                self.patch_continues(top);
                self.emit(Op::Jump(top));
                self.patch_all(&no);
                self.close_label();
            }
            Stmt::DoWhile(b, c) => {
                self.open_label(true);
                let top = self.here();
                self.stmt(b)?;
                let h = self.here();
                self.patch_continues(h);
                let yes = self.cond_jump(c, true)?;
                yes.iter().for_each(|&y| self.patch_to(y, top));
                self.close_label();
            }
            Stmt::For(i, c, u, b) => self.for_loop(i, c.as_ref(), u.as_ref(), b)?,
            Stmt::ForIn(k, h, e, b, line) => self.for_in(*k, h, e, b, *line)?,
            Stmt::Block(b) => {
                let own = self.take_label(false);
                self.block(b)?;
                if own {
                    self.close_label();
                }
            }
            Stmt::Break(l) => self.jump_out(*l, true),
            Stmt::Continue(l) => self.jump_out(*l, false),
            Stmt::Throw(e, line) => {
                self.expr(e)?;
                self.line = *line;
                self.emit(Op::Throw);
            }
            Stmt::Try(b, c, f) => self.try_stmt(b, c.as_ref(), f.as_deref())?,
            Stmt::Switch(e, cases) => {
                self.expr(e)?;
                self.open_label(false);
                self.open_scope();
                let v = self.temp()?;
                self.emit(Op::PopLocal(v));
                let bodies: Vec<&[Stmt]> = cases.iter().map(|c| c.1.as_slice()).collect();
                self.lexical_scope(&bodies, true)?;
                let mut jumps = Vec::new();
                for (t, _) in cases {
                    if let Some(t) = t {
                        self.emit(Op::GetLocal(v));
                        self.expr(t)?;
                        self.emit(Op::Bin(Bin::SEq));
                        jumps.push(self.emit(Op::JumpIf(0)));
                    } else {
                        jumps.push(usize::MAX);
                    }
                }
                let none = self.emit(Op::Jump(0));
                let mut has_default = false;
                for ((t, b), j) in cases.iter().zip(jumps) {
                    match t {
                        Some(_) => self.patch(j),
                        None => {
                            has_default = true;
                            self.patch(none);
                        }
                    }
                    for s in b {
                        self.stmt(s)?;
                    }
                }
                if !has_default {
                    self.patch(none);
                }
                self.close_scope();
                self.close_scope();
                self.close_label();
            }
            Stmt::Label(n, s) => {
                self.f().pending.push(*n);
                match unlabel(s) {
                    Stmt::While(..) | Stmt::DoWhile(..) | Stmt::For(..) | Stmt::ForIn(..) | Stmt::Block(_) => self.stmt(s)?,
                    _ if matches!(**s, Stmt::Label(..)) => self.stmt(s)?,
                    _ => {
                        self.take_label(false);
                        self.stmt(s)?;
                        self.close_label();
                    }
                }
            }
        }
        Ok(())
    }

    fn declarator(&mut self, d: Decl, t: &Target, init: Option<&Expr>) -> Res {
        match init {
            Some(e) => {
                self.expr(e)?;
                self.bind(t, Some(d))
            }
            None if d == Decl::Var => Ok(()),
            None => {
                self.emit(Op::Undefined);
                self.bind(t, Some(d))
            }
        }
    }

    // ───────────────────────────── Döngüler ─────────────────────────────

    fn open_label(&mut self, is_loop: bool) {
        self.push_label(is_loop, !is_loop);
    }

    fn push_label(&mut self, is_loop: bool, switch: bool) {
        let f = self.f();
        let names = core::mem::take(&mut f.pending);
        let r = f.regions;
        f.labels.push(Label { names, is_loop, switch, breaks: Vec::new(), continues: Vec::new(), regions: r, continue_regions: r });
    }

    /// Bekleyen etiket varsa açar (blok ve sıradan deyimler için).
    fn take_label(&mut self, is_loop: bool) -> bool {
        if self.f().pending.is_empty() {
            return false;
        }
        // Adsız `break` bunu görmez
        self.push_label(is_loop, false);
        true
    }

    fn close_label(&mut self) {
        if let Some(l) = self.f().labels.pop() {
            self.patch_all(&l.breaks);
        }
    }

    fn patch_continues(&mut self, to: u32) {
        let v = self.f().labels.last_mut().map(|l| core::mem::take(&mut l.continues)).unwrap_or_default();
        v.into_iter().for_each(|p| self.patch_to(p, to));
    }

    fn jump_out(&mut self, l: Option<Atom>, is_break: bool) {
        let f = self.f();
        let regions = f.regions;
        let found = f.labels.iter().rposition(|x| match l {
            Some(n) => x.names.contains(&n),
            None => x.is_loop || is_break && x.switch,
        });
        let Some(i) = found else { return };
        let out = if is_break { f.labels[i].regions } else { f.labels[i].continue_regions };
        let at = self.emit(if regions > out { Op::Leave(0) } else { Op::Jump(0) });
        let x = &mut self.f().labels[i];
        if is_break { x.breaks.push(at) } else { x.continues.push(at) }
    }

    fn for_loop(&mut self, i: &ForInit, c: Option<&Expr>, u: Option<&Expr>, b: &Stmt) -> Res {
        self.open_label(true);
        self.open_scope();
        let mut fresh = Vec::new();
        match i {
            ForInit::None => {}
            ForInit::Expr(e) => self.discard(e)?,
            ForInit::Decl(d, v) => {
                if *d != Decl::Var {
                    let mut n = Vec::new();
                    v.iter().for_each(|(t, _)| target_names(t, &mut n));
                    for n in n {
                        self.declare_init(n, if *d == Decl::Const { BKind::Const } else { BKind::Let })?;
                    }
                    if *d == Decl::Let {
                        fresh = self.f().scopes.last().map(|s| s.binds.iter().filter(|b| b.captured).map(|b| b.slot).collect()).unwrap_or_default();
                    }
                }
                for (t, init) in v {
                    self.declarator(*d, t, init.as_ref())?;
                }
            }
        }
        for &s in &fresh {
            self.emit(Op::FreshCell(s));
        }
        let top = self.here();
        let no = match c {
            Some(c) => self.cond_jump(c, false)?,
            None => Vec::new(),
        };
        self.stmt(b)?;
        let h = self.here();
        self.patch_continues(h);
        for &s in &fresh {
            self.emit(Op::FreshCell(s));
        }
        if let Some(u) = u {
            self.discard(u)?;
        }
        self.emit(Op::Jump(top));
        self.patch_all(&no);
        self.close_scope();
        self.close_label();
        Ok(())
    }

    fn for_in(&mut self, k: ForKind, h: &ForHead, e: &Expr, b: &Stmt, line: u32) -> Res {
        self.open_label(true);
        self.open_scope();
        // Başlık adları gezilen ifadede henüz kullanılamaz
        if let ForHead::Decl(d, t) = h
            && *d != Decl::Var
        {
            self.open_scope();
            let mut n = Vec::new();
            target_names(t, &mut n);
            for n in n {
                self.declare_init(n, BKind::Let)?;
            }
            self.expr(e)?;
            self.close_scope();
        } else {
            self.expr(e)?;
        }
        self.line = line;
        let it = self.temps(5)?;
        let bind = |c: &mut Self| -> Res {
            // Her turda yeni değişkenler
            match h {
                ForHead::Target(t) => c.bind(t, None),
                ForHead::Decl(Decl::Var, t) => c.bind(t, Some(Decl::Var)),
                ForHead::Decl(d, t) => {
                    let mut n = Vec::new();
                    target_names(t, &mut n);
                    for n in n {
                        c.declare_init(n, if *d == Decl::Const { BKind::Const } else { BKind::Let })?;
                    }
                    c.bind(t, Some(*d))
                }
            }
        };
        match k {
            ForKind::In => {
                self.emit(Op::ForInInit(it));
                let top = self.here();
                let end = self.emit(Op::ForInNext(it, 0));
                self.open_scope();
                bind(self)?;
                self.stmt(b)?;
                self.close_scope();
                self.patch_continues(top);
                self.emit(Op::Jump(top));
                self.patch(end);
            }
            ForKind::Of => {
                self.emit(Op::IterInit(it));
                let start = self.here();
                self.f().regions += 1;
                self.f().labels.last_mut().expect("etiket").continue_regions += 1;
                let end = self.emit(Op::IterNext(it, 0));
                self.open_scope();
                bind(self)?;
                self.stmt(b)?;
                self.close_scope();
                self.patch_continues(start);
                self.emit(Op::Jump(start));
                self.f().regions -= 1;
                self.region(start, 0, HandlerKind::Iter(it));
                self.patch(end);
            }
            ForKind::AwaitOf => {
                self.emit(Op::AsyncIterInit(it));
                let start = self.here();
                self.f().regions += 1;
                self.f().labels.last_mut().expect("etiket").continue_regions += 1;
                self.emit(Op::AsyncIterCall(it));
                self.emit(Op::Await);
                let end = self.emit(Op::AsyncIterResult(it, 0));
                self.open_scope();
                bind(self)?;
                self.stmt(b)?;
                self.close_scope();
                self.patch_continues(start);
                self.emit(Op::Jump(start));
                self.f().regions -= 1;
                let h = self.here();
                self.region(start, h, HandlerKind::Finally);
                // `finally`: yığında (değer, tür). Hatayla çıkılıyorsa (tür 1)
                // kapatırken çıkan hatalar asıl hatayı gölgelemez.
                self.emit(Op::PopLocal(it + 4));
                self.emit(Op::PopLocal(it + 3));
                let skip = self.emit(Op::AsyncIterClose(it, 0));
                let from = self.here();
                self.emit(Op::Await);
                let to = self.here();
                let throwing = |c: &mut Self| {
                    c.emit(Op::GetLocal(it + 4));
                    c.emit(Op::Int(1));
                    c.emit(Op::Bin(Bin::SEq));
                    c.emit(Op::JumpIf(0))
                };
                let quiet = throwing(self);
                self.emit(Op::CheckObject);
                self.patch(quiet);
                self.emit(Op::Pop);
                let done = self.emit(Op::Jump(0));
                let h = self.here();
                self.f().handlers.push(Handler { start: from, end: to, target: h, kind: HandlerKind::Catch });
                let quiet = throwing(self);
                self.emit(Op::Throw);
                self.patch(quiet);
                self.emit(Op::Pop);
                self.patch(skip);
                self.patch(done);
                self.emit(Op::GetLocal(it + 3));
                self.emit(Op::GetLocal(it + 4));
                self.emit(Op::EndFinally);
                self.patch(end);
            }
        }
        self.close_scope();
        self.close_label();
        Ok(())
    }

    fn region(&mut self, start: u32, target: u32, kind: HandlerKind) {
        let end = self.here();
        let f = self.f();
        f.has_iter = true;
        if start < end {
            f.handlers.push(Handler { start, end, target, kind });
        }
    }

    fn try_stmt(&mut self, b: &[Stmt], c: Option<&(Option<Target>, Vec<Stmt>)>, fin: Option<&[Stmt]>) -> Res {
        let start = self.here();
        if fin.is_some() {
            self.f().regions += 1;
        }
        self.block(b)?;
        if let Some((t, body)) = c {
            let end = self.emit(Op::Jump(0));
            let h = self.here();
            // Boş `try` da olsa bölge yalnızca gövdedir
            if start < end as u32 {
                self.f().handlers.push(Handler { start, end: end as u32, target: h, kind: HandlerKind::Catch });
            }
            self.open_scope();
            match t {
                Some(t) => {
                    let mut n = Vec::new();
                    target_names(t, &mut n);
                    for n in n {
                        self.declare_init(n, BKind::Let)?;
                    }
                    self.bind(t, Some(Decl::Let))?;
                    // Basit `catch (e)` değişkeni `var e` ile çakışabilir
                }
                None => {
                    self.emit(Op::Pop);
                }
            }
            self.block(body)?;
            self.close_scope();
            self.patch(end);
        }
        if let Some(f) = fin {
            self.f().regions -= 1;
            let h = self.here() + 3;
            self.region(start, h, HandlerKind::Finally);
            self.emit(Op::Undefined);
            self.emit(Op::Int(0));
            self.emit(Op::Jump(h));
            // (değer, tür) yuvalara: gövde yığını temiz bekler
            self.open_scope();
            let s = self.temps(2)?;
            self.emit(Op::PopLocal(s + 1));
            self.emit(Op::PopLocal(s));
            let keep = self.f().script.then(|| -> Res<u16> {
                let k = self.temp()?;
                self.emit(Op::GetLocal(0));
                self.emit(Op::PopLocal(k));
                Ok(k)
            });
            self.block(f)?;
            if let Some(k) = keep {
                self.emit(Op::GetLocal(k?));
                self.emit(Op::PopLocal(0));
            }
            self.emit(Op::GetLocal(s));
            self.emit(Op::GetLocal(s + 1));
            self.emit(Op::EndFinally);
            self.close_scope();
        }
        Ok(())
    }

    // ───────────────────────────── Desenler ─────────────────────────────

    /// Yığında: değer. Tanımsızsa öntanımlısı hesaplanır.
    fn default_value(&mut self, d: &Expr) -> Res {
        let j = self.emit(Op::JumpDefined(0));
        self.expr(d)?;
        self.patch(j);
        Ok(())
    }

    /// Yığındaki değeri hedefe yazar ve atar.
    fn bind(&mut self, t: &Target, d: Option<Decl>) -> Res {
        match t {
            Target::Ident(n, line) => {
                self.line = *line;
                match d {
                    Some(Decl::Let | Decl::Const) => self.store_init(*n),
                    _ => {
                        self.store(*n);
                        self.emit(Op::Pop);
                    }
                }
            }
            Target::Expr(e) => {
                // değer → hedefin parçaları → değer
                let depth = self.reference(e)?;
                match depth {
                    1 => self.emit(Op::Swap),
                    // v o k → o k v
                    2 => {
                        self.emit(Op::Rot3);
                        self.emit(Op::Rot3)
                    }
                    _ => {
                        self.emit(Op::Rot4);
                        self.emit(Op::Rot4);
                        self.emit(Op::Rot4)
                    }
                };
                self.write_ref(e);
                self.emit(Op::Pop);
            }
            Target::Array(v, rest) => {
                let old = self.f().slot;
                let it = self.temps(3)?;
                self.emit(Op::IterInit(it));
                let start = self.here();
                self.f().regions += 1;
                for e in v {
                    match e {
                        None => {
                            self.emit(Op::IterStep(it));
                            self.emit(Op::Pop);
                        }
                        Some(e) => self.elem(e, d, |c| {
                            c.emit(Op::IterStep(it));
                        })?,
                    }
                }
                if let Some(r) = rest {
                    self.part(r, d, None, |c| {
                        c.emit(Op::IterRest(it));
                    })?;
                }
                self.f().regions -= 1;
                self.region(start, 0, HandlerKind::Iter(it));
                self.emit(Op::IterClose(it));
                self.f().slot = old;
            }
            Target::Object(v, rest) => {
                self.emit(Op::RequireObject);
                let old = self.f().slot;
                let src = self.temp()?;
                self.emit(Op::PopLocal(src));
                let mut keys = Vec::new();
                for (k, e) in v {
                    match k {
                        PropKey::Name(n) => {
                            let n = *n;
                            keys.push(Err(n));
                            self.elem(e, d, |c| {
                                c.emit(Op::GetLocal(src));
                                let h = c.hint();
                                c.emit(Op::GetField(h, n));
                            })?;
                        }
                        _ => {
                            let s = self.temp()?;
                            match k {
                                PropKey::Num(x) => self.number(*x),
                                PropKey::Computed(e) => self.expr(e)?,
                                _ => {}
                            }
                            self.emit(Op::ToKey);
                            self.emit(Op::PopLocal(s));
                            keys.push(Ok(s));
                            self.elem(e, d, |c| {
                                c.emit(Op::GetLocal(src));
                                c.emit(Op::GetLocal(s));
                                c.emit(Op::GetIndex);
                            })?;
                        }
                    }
                }
                if let Some(r) = rest {
                    self.part(r, d, None, |c| {
                        c.emit(Op::GetLocal(src));
                        for k in &keys {
                            match k {
                                Ok(s) => {
                                    c.emit(Op::GetLocal(*s));
                                }
                                Err(n) => c.name_const(*n),
                            }
                        }
                        c.emit(Op::ObjRest(keys.len() as u32));
                    })?;
                }
                self.f().slot = old;
            }
        }
        Ok(())
    }

    fn elem(&mut self, e: &Elem, d: Option<Decl>, get: impl FnOnce(&mut Self)) -> Res {
        self.part(&e.target, d, e.default.as_ref(), get)
    }

    /// Üye hedefinin parçaları, değer alınmadan önce hesaplanır.
    fn part(&mut self, t: &Target, d: Option<Decl>, default: Option<&Expr>, get: impl FnOnce(&mut Self)) -> Res {
        if let Target::Expr(e) = t {
            self.reference(e)?;
            get(self);
            if let Some(x) = default {
                self.default_value(x)?;
            }
            self.write_ref(e);
            self.emit(Op::Pop);
            return Ok(());
        }
        get(self);
        if let Some(x) = default {
            self.default_value(x)?;
        }
        self.bind(t, d)
    }

    /// Üye ifadesinin parçalarını yığına koyar; sayısını döndürür.
    /// Hem okunup hem yazılacak hedef: anahtar yalnızca bir kez çevrilir.
    fn reference_once(&mut self, e: &Expr) -> Res<u8> {
        let n = self.reference(e)?;
        if let Expr::Index(_, k, _) = e
            && !matches!(**k, Expr::Num(_) | Expr::Str(_))
        {
            self.emit(Op::RefKey);
        }
        Ok(n)
    }

    fn reference(&mut self, e: &Expr) -> Res<u8> {
        Ok(match e {
            Expr::Member(o, ..) => {
                self.expr(o)?;
                1
            }
            Expr::Index(o, k, _) => {
                self.expr(o)?;
                self.expr(k)?;
                2
            }
            Expr::Private(o, n, _) => {
                self.expr(o)?;
                self.load(*n);
                2
            }
            Expr::SuperMember(k, _) => {
                self.this();
                self.expr(k)?;
                self.pseudo_load(a::HOME, Op::Home);
                3
            }
            _ => return self.err("invalid assignment target"),
        })
    }

    fn read_ref(&mut self, e: &Expr) {
        match e {
            Expr::Member(_, n, l) => {
                self.line = *l;
                let h = self.hint();
                self.emit(Op::GetField(h, *n));
            }
            Expr::Index(_, _, l) => {
                self.line = *l;
                self.emit(Op::GetIndex);
            }
            Expr::Private(_, _, l) => {
                self.line = *l;
                self.emit(Op::GetPrivate);
            }
            _ => {
                self.emit(Op::GetSuper);
            }
        }
    }

    /// parçalar… değer → değer
    fn write_ref(&mut self, e: &Expr) {
        match e {
            Expr::Member(_, n, l) => {
                self.line = *l;
                let h = self.hint();
                self.emit(Op::SetField(h, *n));
            }
            Expr::Index(_, _, l) => {
                self.line = *l;
                self.emit(Op::SetIndex);
            }
            Expr::Private(_, _, l) => {
                self.line = *l;
                self.emit(Op::SetPrivate);
            }
            _ => {
                self.emit(Op::SetSuper);
            }
        }
    }

    /// Parçaları yineler (okuyup yazmak için)
    fn dup_ref(&mut self, n: u8) -> Res<Option<u16>> {
        match n {
            1 => {
                self.emit(Op::Dup);
            }
            2 => {
                self.emit(Op::Dup2);
            }
            _ => {
                let s = self.temps(3)?;
                self.emit(Op::PopLocal(s + 2));
                self.emit(Op::PopLocal(s + 1));
                self.emit(Op::PopLocal(s));
                for _ in 0..2 {
                    (0..3).for_each(|i| {
                        self.emit(Op::GetLocal(s + i));
                    });
                }
                return Ok(Some(s));
            }
        }
        Ok(None)
    }

    // ───────────────────────────── İfadeler ─────────────────────────────

    /// Değeri kullanılmayan ifade
    fn discard(&mut self, e: &Expr) -> Res {
        if let Expr::Update(inc, _, t, _) = strip(e) {
            if let Expr::Ident(n, _) = strip(t)
                && let Place::Local(s, false, BKind::Var | BKind::Let, false) = self.resolve(*n)
            {
                self.emit(if *inc { Op::IncLocal(s) } else { Op::DecLocal(s) });
                return Ok(());
            }
            self.update(*inc, true, t)?;
        } else {
            self.expr(e)?;
        }
        // Yaz ve at tek komuttur
        if let Some(op) = self.f().ops.last_mut()
            && let Op::SetLocal(s) = *op
        {
            *op = Op::PopLocal(s);
            return Ok(());
        }
        self.emit(Op::Pop);
        Ok(())
    }

    /// Koşul `want` ise atlayan komutların yerleri
    fn cond_jump(&mut self, e: &Expr, want: bool) -> Res<Vec<usize>> {
        match strip(e) {
            Expr::Unary(Un::Not, e) => self.cond_jump(e, !want),
            Expr::Logic(l @ (Logic::And | Logic::Or), x, y) => {
                if (*l == Logic::And) == want {
                    // Kısa devre öteki yana düşer
                    let skip = self.cond_jump(x, !want)?;
                    let r = self.cond_jump(y, want)?;
                    self.patch_all(&skip);
                    Ok(r)
                } else {
                    let mut r = self.cond_jump(x, want)?;
                    r.extend(self.cond_jump(y, want)?);
                    Ok(r)
                }
            }
            e => {
                self.expr(e)?;
                Ok(Vec::from([self.emit(if want { Op::JumpIf(0) } else { Op::JumpIfNot(0) })]))
            }
        }
    }

    fn update(&mut self, inc: bool, prefix: bool, t: &Expr) -> Res {
        let op = if inc { Op::Inc } else { Op::Dec };
        let t = strip(t);
        if let Expr::Ident(n, l) = t {
            self.line = *l;
            self.load(*n);
            if !prefix {
                self.emit(Op::ToNumeric);
                self.emit(Op::Dup);
            }
            self.emit(op);
            self.store(*n);
            if !prefix {
                self.emit(Op::Pop);
            }
            return Ok(());
        }
        let old = self.f().slot;
        let n = self.reference_once(t)?;
        self.dup_ref(n)?;
        self.read_ref(t);
        if prefix {
            self.emit(op);
            self.write_ref(t);
        } else {
            let s = self.temp()?;
            self.emit(Op::ToNumeric);
            self.emit(Op::SetLocal(s));
            self.emit(op);
            self.write_ref(t);
            self.emit(Op::Pop);
            self.emit(Op::GetLocal(s));
        }
        self.f().slot = old;
        Ok(())
    }

    fn assign(&mut self, op: AssignOp, t: &Target, v: &Expr, line: u32) -> Res {
        match (op, t) {
            (AssignOp::Set, Target::Ident(n, _)) => {
                self.expr(v)?;
                self.line = line;
                self.store(*n);
            }
            (AssignOp::Set, Target::Expr(e)) => {
                self.reference(e)?;
                self.expr(v)?;
                self.write_ref(e);
            }
            (AssignOp::Set, _) => {
                self.expr(v)?;
                self.emit(Op::Dup);
                self.bind(t, None)?;
            }
            (AssignOp::Bin(b), Target::Ident(n, _)) => {
                self.load(*n);
                self.expr(v)?;
                self.line = line;
                self.emit(Op::Bin(b));
                self.store(*n);
            }
            (AssignOp::Bin(b), Target::Expr(e)) => {
                let old = self.f().slot;
                let n = self.reference_once(e)?;
                self.dup_ref(n)?;
                self.read_ref(e);
                self.expr(v)?;
                self.line = line;
                self.emit(Op::Bin(b));
                self.write_ref(e);
                self.f().slot = old;
            }
            (AssignOp::Logic(l), t) => {
                let jump = |l| match l {
                    Logic::And => Op::JumpIfNotKeep(0),
                    Logic::Or => Op::JumpIfKeep(0),
                    Logic::Nullish => Op::JumpIfNotNullishKeep(0),
                };
                match t {
                    Target::Ident(n, _) => {
                        self.load(*n);
                        let j = self.emit(jump(l));
                        self.expr(v)?;
                        self.store(*n);
                        self.patch(j);
                    }
                    Target::Expr(e) => {
                        let old = self.f().slot;
                        let n = self.reference_once(e)?;
                        self.dup_ref(n)?;
                        self.read_ref(e);
                        let j = self.emit(jump(l));
                        self.expr(v)?;
                        self.write_ref(e);
                        let end = self.emit(Op::Jump(0));
                        self.patch(j);
                        // parçalar değer → değer
                        let s = self.temp()?;
                        self.emit(Op::PopLocal(s));
                        (0..n).for_each(|_| {
                            self.emit(Op::Pop);
                        });
                        self.emit(Op::GetLocal(s));
                        self.patch(end);
                        self.f().slot = old;
                    }
                    _ => return self.err("invalid assignment target"),
                }
            }
            _ => return self.err("invalid assignment target"),
        }
        Ok(())
    }

    fn expr(&mut self, e: &Expr) -> Res {
        match e {
            Expr::Undefined => {
                self.emit(Op::Undefined);
            }
            Expr::Null => {
                self.emit(Op::Null);
            }
            Expr::Bool(b) => {
                self.emit(if *b { Op::True } else { Op::False });
            }
            Expr::Num(x) => self.number(*x),
            Expr::BigInt => {
                self.emit(Op::ThrowBigInt);
            }
            Expr::Str(s) => self.constant(Value::Str(s.clone())),
            Expr::Regex(b, f) => {
                let r = Regex::new(b, f).map_err(|m| SyntaxError { message: format!("invalid regular expression: {m}"), line: self.line })?;
                let g = self.f();
                g.regexes.push((Rc::new(r), b.clone(), f.clone()));
                let i = g.regexes.len() as u32 - 1;
                self.emit(Op::Regex(i));
            }
            Expr::Template(p, x) => {
                let mut n = 0;
                for (i, s) in p.iter().enumerate() {
                    if !s.is_empty() || p.len() == 1 {
                        self.constant(Value::Str(s.clone()));
                        n += 1;
                    }
                    if let Some(e) = x.get(i) {
                        self.expr(e)?;
                        self.emit(Op::ToStr);
                        n += 1;
                    }
                }
                if n > 1 {
                    self.emit(Op::Concat(n));
                }
            }
            Expr::Tagged(f, p, x, line) => {
                self.callee(f)?;
                let g = self.f();
                g.templates.push(TemplateSite { parts: p.clone(), object: Cell::new(None) });
                let i = g.templates.len() as u32 - 1;
                self.emit(Op::Template(i));
                for e in x {
                    self.expr(e)?;
                }
                self.line = *line;
                self.emit(Op::Call(x.len() as u32 + 1));
            }
            Expr::Ident(n, l) => {
                self.line = *l;
                self.load(*n);
            }
            Expr::This => self.this(),
            Expr::NewTarget => self.pseudo_load(a::NEW_TARGET, Op::NewTarget),
            Expr::ImportMeta => {
                self.emit(Op::ImportMeta);
            }
            Expr::Array(v) => self.array(v)?,
            Expr::Object(v) => self.object(v)?,
            Expr::Func(f) => self.closure(f)?,
            Expr::Class(c) => self.class(c)?,
            Expr::Tagless(n, c) => self.class_named(c, Some(*n))?,
            Expr::Unary(op, x) => self.unary(*op, x)?,
            Expr::Update(inc, prefix, t, l) => {
                self.line = *l;
                self.update(*inc, *prefix, t)?;
            }
            Expr::Binary(op, x, y, l) => {
                // Uzun `a + b + c…` zincirleri özyinelemesiz
                let mut chain = Vec::from([(*op, &**y, *l)]);
                let mut left = &**x;
                while let Expr::Binary(op, x, y, l) = left {
                    chain.push((*op, y, *l));
                    left = x;
                }
                self.expr(left)?;
                for (op, y, l) in chain.into_iter().rev() {
                    self.expr(y)?;
                    self.line = l;
                    self.emit(Op::Bin(op));
                }
            }
            Expr::Logic(l, x, y) => {
                self.expr(x)?;
                let j = self.emit(match l {
                    Logic::And => Op::JumpIfNotKeep(0),
                    Logic::Or => Op::JumpIfKeep(0),
                    Logic::Nullish => Op::JumpIfNotNullishKeep(0),
                });
                self.expr(y)?;
                self.patch(j);
            }
            Expr::Cond(c, x, y) => {
                let no = self.cond_jump(c, false)?;
                self.expr(x)?;
                let end = self.emit(Op::Jump(0));
                self.patch_all(&no);
                self.expr(y)?;
                self.patch(end);
            }
            Expr::Assign(op, t, v, l) => self.assign(*op, t, v, *l)?,
            Expr::Seq(v) => {
                let (last, init) = v.split_last().expect("boş dizi");
                for e in init {
                    self.discard(e)?;
                }
                self.expr(last)?;
            }
            Expr::Member(..) | Expr::Index(..) | Expr::Private(..) | Expr::SuperMember(..) => {
                self.reference(e)?;
                self.read_ref(e);
            }
            Expr::PrivateIn(n, o) => {
                self.expr(o)?;
                self.load(*n);
                self.emit(Op::HasPrivate);
            }
            Expr::SuperCall(args, l) => {
                self.pseudo_load(a::SELF, Op::Callee);
                self.pseudo_load(a::NEW_TARGET, Op::NewTarget);
                self.spread(args)?;
                self.line = *l;
                self.emit(Op::SuperCall);
                // this iki kez kurulamaz
                self.load_raw(a::THIS);
                self.super_result();
            }
            Expr::Call(f, args, line) => {
                self.callee(f)?;
                if args.iter().any(|a| matches!(a, Arg::Spread(_))) {
                    self.spread(args)?;
                    self.line = *line;
                    self.emit(Op::CallSpread);
                } else {
                    for a in args {
                        if let Arg::Expr(e) = a {
                            self.expr(e)?;
                        }
                    }
                    self.line = *line;
                    self.emit(Op::Call(args.len() as u32));
                }
            }
            Expr::New(f, args, line) => {
                self.expr(f)?;
                if args.iter().any(|a| matches!(a, Arg::Spread(_))) {
                    self.spread(args)?;
                    self.line = *line;
                    self.emit(Op::NewSpread);
                } else {
                    for a in args {
                        if let Arg::Expr(e) = a {
                            self.expr(e)?;
                        }
                    }
                    self.line = *line;
                    self.emit(Op::New(args.len() as u32));
                }
            }
            Expr::Optional(x) => {
                self.expr(x)?;
                let j = self.emit(Op::JumpNullish(0));
                if let Some(c) = self.f().chain.last_mut() {
                    c.0.push(j);
                }
            }
            Expr::Chain(x) => {
                self.f().chain.push(Default::default());
                self.expr(x)?;
                self.end_chain(Op::Undefined);
            }
            Expr::Yield(x, star) => self.yield_expr(x.as_deref(), *star)?,
            Expr::Await(x, l) => {
                self.expr(x)?;
                self.line = *l;
                self.emit(Op::Await);
            }
            Expr::Import(x, l) => {
                self.expr(x)?;
                self.line = *l;
                self.emit(Op::Import);
            }
            Expr::Paren(e) => self.expr(e)?,
        }
        Ok(())
    }

    /// `super(…)` sonucu: `this` olur, sınıf alanları kurulur
    fn super_result(&mut self) {
        // Yığın: yeni this, eski this
        self.emit(Op::CheckSuper);
        self.emit(Op::Dup);
        match self.resolve(a::THIS) {
            Place::Local(s, true, ..) => self.emit(Op::InitCell(s)),
            Place::Local(s, ..) => self.emit(Op::PopLocal(s)),
            Place::Up(i, _) => self.emit(Op::InitUp(i)),
            Place::Global => self.emit(Op::Pop),
        };
        self.emit(Op::Dup);
        self.pseudo_load(a::SELF, Op::Callee);
        self.emit(Op::RunFields);
    }

    fn end_chain(&mut self, otherwise: Op) {
        let (one, two) = self.f().chain.pop().unwrap_or_default();
        let end = self.emit(Op::Jump(0));
        self.patch_all(&two);
        if !two.is_empty() {
            self.emit(Op::Pop);
        }
        self.patch_all(&one);
        self.emit(Op::Pop);
        self.emit(otherwise);
        self.patch(end);
    }

    /// Çağrılacak işlev ve `this` değeri
    fn callee(&mut self, f: &Expr) -> Res {
        match f {
            Expr::Member(o, n, l) => {
                self.expr(o)?;
                self.line = *l;
                let h = self.hint();
                self.emit(Op::GetMethod(h, *n));
            }
            Expr::Index(o, k, l) => {
                self.expr(o)?;
                self.expr(k)?;
                self.line = *l;
                self.emit(Op::GetMethodIndex);
            }
            Expr::Private(o, n, _) => {
                self.expr(o)?;
                self.emit(Op::Dup);
                self.load(*n);
                self.emit(Op::GetPrivate);
                self.emit(Op::Swap);
            }
            Expr::SuperMember(..) => {
                self.reference(f)?;
                self.emit(Op::GetSuper);
                self.this();
            }
            Expr::Ident(n, l) if self.withs > 0 => {
                self.line = *l;
                self.through(
                    *n,
                    |c| {
                        let h = c.hint();
                        c.emit(Op::GetMethod(h, *n));
                    },
                    |c| {
                        c.load_plain(*n);
                        c.emit(Op::Undefined);
                    },
                );
            }
            Expr::Optional(x) => {
                self.callee(x)?;
                let j = self.emit(Op::JumpNullishUnder(0));
                if let Some(c) = self.f().chain.last_mut() {
                    c.1.push(j);
                }
            }
            // (a.b)() ve (a?.b)() da `this`i korur
            Expr::Paren(x) if matches!(**x, Expr::Member(..) | Expr::Index(..) | Expr::Private(..) | Expr::SuperMember(..) | Expr::Paren(_)) => self.callee(x)?,
            Expr::Paren(x) if matches!(**x, Expr::Chain(_)) => {
                let Expr::Chain(x) = &**x else { return Ok(()) };
                self.f().chain.push(Default::default());
                self.callee(x)?;
                let (one, two) = self.f().chain.pop().unwrap_or_default();
                let end = self.emit(Op::Jump(0));
                self.patch_all(&one);
                self.emit(Op::Undefined);
                self.patch_all(&two);
                self.patch(end);
            }
            f => {
                self.expr(f)?;
                self.emit(Op::Undefined);
            }
        }
        Ok(())
    }

    /// Bağımsız değişkenlerden dizi
    fn spread(&mut self, args: &[Arg]) -> Res {
        self.array(args)
    }

    fn array(&mut self, v: &[Arg]) -> Res {
        let plain = v.iter().take_while(|a| matches!(a, Arg::Expr(_))).count().min(1000);
        for a in &v[..plain] {
            if let Arg::Expr(e) = a {
                self.expr(e)?;
            }
        }
        self.emit(if plain == 0 { Op::NewArray } else { Op::ArrayOf(plain as u32) });
        for a in &v[plain..] {
            match a {
                Arg::Expr(e) => {
                    self.expr(e)?;
                    self.emit(Op::Append);
                }
                Arg::Spread(e) => {
                    self.expr(e)?;
                    self.emit(Op::AppendSpread);
                }
                Arg::Hole => {
                    self.emit(Op::AppendHole);
                }
            }
        }
        Ok(())
    }

    /// Hesaplanan ya da sayısal anahtarı yığına koyar.
    fn key(&mut self, k: &PropKey) -> Res {
        match k {
            PropKey::Name(n) => self.name_const(*n),
            PropKey::Num(x) => self.number(*x),
            PropKey::Computed(e) => {
                self.expr(e)?;
                self.emit(Op::ToKey);
            }
            PropKey::Private(n) => self.load(*n),
        }
        Ok(())
    }

    fn object(&mut self, v: &[PropDef]) -> Res {
        self.emit(Op::NewObject);
        for p in v {
            match p {
                PropDef::KeyValue(PropKey::Name(a::PROTO), e) => {
                    self.expr(e)?;
                    self.emit(Op::DefineProto);
                }
                PropDef::KeyValue(PropKey::Name(n), e) => {
                    self.expr(e)?;
                    self.emit(Op::DefineField(*n));
                }
                PropDef::KeyValue(k, e) => {
                    self.key(k)?;
                    self.expr(e)?;
                    if anonymous(e) {
                        self.emit(Op::SetFnName);
                    }
                    self.emit(Op::DefineIndex);
                }
                PropDef::Short(n, _, l) => {
                    self.line = *l;
                    self.load(*n);
                    self.emit(Op::DefineField(*n));
                }
                PropDef::Method(k, f) => self.method(k, f, false, 0)?,
                PropDef::Get(k, f) => self.method(k, f, false, 1)?,
                PropDef::Set(k, f) => self.method(k, f, false, 2)?,
                PropDef::Spread(e) => {
                    self.expr(e)?;
                    self.emit(Op::CopyProps);
                }
            }
        }
        Ok(())
    }

    /// Yığının tepesindeki nesneye yöntem ekler.
    fn method(&mut self, k: &PropKey, f: &Rc<Func>, hidden: bool, kind: u8) -> Res {
        self.key(k)?;
        let i = self.func_index(f)?;
        self.emit(Op::Method(1, i));
        self.emit(Op::DefineMethod(hidden, kind));
        Ok(())
    }

    fn class(&mut self, c: &Class) -> Res {
        self.class_named(c, c.name)
    }

    fn class_named(&mut self, c: &Class, name: Option<Atom>) -> Res {
        let strict = core::mem::replace(&mut self.f().strict, true);
        self.open_scope();
        if let Some(n) = c.name {
            self.declare_init(n, BKind::Const)?;
        }
        // Özel adlar: her sınıf kuruluşunda yeni simge
        let mut privates: Vec<Atom> = Vec::new();
        for i in &c.items {
            if let ClassItem::Method { key: PropKey::Private(n), .. } | ClassItem::Field { key: PropKey::Private(n), .. } = i
                && !privates.contains(n)
            {
                privates.push(*n);
            }
        }
        for &n in &privates {
            self.declare_init(n, BKind::Let)?;
            self.emit(Op::NewPrivate(n));
            self.store_init(n);
        }
        match &c.parent {
            Some(p) => self.expr(p)?,
            None => {
                self.emit(Op::Hole);
            }
        }
        let i = match &c.ctor {
            Some(f) => {
                let line = self.line;
                let code = self.func_code(f)?;
                self.line = line;
                let mut code = Rc::into_inner(code).expect("tek sahip");
                code.name = name.unwrap_or(a::EMPTY);
                code.span = c.span;
                let g = self.f();
                g.funcs.push(Rc::new(code));
                g.funcs.len() as u32 - 1
            }
            None => {
                let derived = c.parent.is_some();
                let ops = if derived { Vec::from([Op::DefaultSuper, Op::Return]) } else { Vec::from([Op::This, Op::Callee, Op::RunFields, Op::Undefined, Op::Return]) };
                let code = Code {
                    ops,
                    consts: Vec::new(),
                    hints: Vec::new(),
                    funcs: Vec::new(),
                    handlers: Vec::new(),
                    lines: Vec::from([(0, self.line)]),
                    regexes: Vec::new(),
                    templates: Vec::new(),
                    captures: Vec::new(),
                    name: name.unwrap_or(a::EMPTY),
                    nparams: 0,
                    nslots: 0,
                    length: 0,
                    strict: true,
                    is_async: false,
                    generator: false,
                    arrow: false,
                    ctor: if derived { Ctor::Derived } else { Ctor::Class },
                    needs_args: derived,
                    this_slot: None,
                    has_iter: false,
                    source: self.source.clone(),
                    span: c.span,
                };
                let g = self.f();
                g.funcs.push(Rc::new(code));
                g.funcs.len() as u32 - 1
            }
        };
        self.emit(Op::Class(name.is_some(), i));
        // Yığın: kurucu ilkörnek. Alanlar: (anahtar, tür, değer) üçlüleri
        let old = self.f().slot;
        let fields = self.temps(2)?;
        self.emit(Op::NewArray);
        self.emit(Op::PopLocal(fields));
        self.emit(Op::NewArray);
        self.emit(Op::PopLocal(fields + 1));
        for it in &c.items {
            match it {
                ClassItem::Method { is_static, key, kind, func } => {
                    if *is_static {
                        self.emit(Op::Swap);
                    }
                    let k = match kind {
                        MemberKind::Method => 0,
                        MemberKind::Get => 1,
                        MemberKind::Set => 2,
                    };
                    if let PropKey::Private(n) = key {
                        // Özel yöntemler alanlardan önce eklenir (tür 3..=5)
                        let i = self.func_index(func)?;
                        self.emit(Op::GetLocal(fields + *is_static as u16));
                        self.load(*n);
                        self.emit(Op::Append);
                        self.emit(Op::Int(3 + k as i32));
                        self.emit(Op::Append);
                        self.emit(Op::Method(1, i));
                        self.emit(Op::Append);
                        self.emit(Op::Pop);
                    } else {
                        self.method(key, func, true, k)?;
                    }
                    if *is_static {
                        self.emit(Op::Swap);
                    }
                }
                ClassItem::Field { is_static, key, value } => {
                    if *is_static {
                        self.emit(Op::Swap);
                    }
                    self.key(key)?;
                    let k = self.temp()?;
                    self.emit(Op::PopLocal(k));
                    self.emit(Op::GetLocal(fields + *is_static as u16));
                    self.emit(Op::GetLocal(k));
                    self.emit(Op::Append);
                    let anon = value.as_ref().is_some_and(|f| matches!(f.body.first(), Some(Stmt::Return(Some(e))) if anonymous(e)));
                    self.emit(Op::Int(anon as i32));
                    self.emit(Op::Append);
                    match value {
                        Some(f) => {
                            let i = self.func_index(f)?;
                            self.emit(Op::Method(1, i));
                        }
                        None => {
                            self.emit(Op::Undefined);
                        }
                    }
                    self.emit(Op::Append);
                    self.emit(Op::Pop);
                    if *is_static {
                        self.emit(Op::Swap);
                    }
                }
                ClassItem::StaticBlock(f) => {
                    self.emit(Op::Swap);
                    self.emit(Op::GetLocal(fields + 1));
                    self.emit(Op::Undefined);
                    self.emit(Op::Append);
                    self.emit(Op::Int(2));
                    self.emit(Op::Append);
                    let i = self.func_index(f)?;
                    self.emit(Op::Method(1, i));
                    self.emit(Op::Append);
                    self.emit(Op::Pop);
                    self.emit(Op::Swap);
                }
            }
        }
        self.emit(Op::Pop);
        self.emit(Op::GetLocal(fields));
        self.emit(Op::SetFields);
        if let Some(n) = c.name {
            self.emit(Op::Dup);
            self.store_init(n);
        }
        if c.items.iter().any(|i| {
            matches!(i, ClassItem::StaticBlock(_) | ClassItem::Field { is_static: true, .. }) || matches!(i, ClassItem::Method { is_static: true, key: PropKey::Private(_), .. })
        }) {
            self.emit(Op::Dup);
            self.emit(Op::GetLocal(fields + 1));
            self.emit(Op::RunFields);
        }
        self.f().slot = old;
        self.close_scope();
        self.f().strict = strict;
        Ok(())
    }

    fn unary(&mut self, op: Un, x: &Expr) -> Res {
        match op {
            Un::Typeof => {
                match strip(x) {
                    Expr::Ident(n, _) if matches!(self.resolve(*n), Place::Global) => {
                        let n = *n;
                        self.through(
                            n,
                            |c| {
                                let h = c.hint();
                                c.emit(Op::GetField(h, n));
                            },
                            |c| {
                                c.emit(Op::GetGlobalOrUndef(n));
                            },
                        );
                    }
                    x => self.expr(x)?,
                }
                self.emit(Op::Typeof);
            }
            Un::Void => {
                self.discard(x)?;
                self.emit(Op::Undefined);
            }
            Un::Delete => {
                let (x, chain) = match strip(x) {
                    Expr::Chain(x) => (&**x, true),
                    x => (x, false),
                };
                if chain {
                    self.f().chain.push(Default::default());
                }
                match x {
                    Expr::Member(o, n, _) => {
                        self.expr(o)?;
                        self.emit(Op::DeleteField(*n));
                    }
                    Expr::Index(o, k, _) => {
                        self.expr(o)?;
                        self.expr(k)?;
                        self.emit(Op::DeleteIndex);
                    }
                    Expr::Ident(n, _) => {
                        if let Place::Global = self.resolve(*n) {
                            self.emit(Op::DeleteName(*n));
                        } else {
                            self.emit(Op::False);
                        }
                    }
                    Expr::SuperMember(..) => {
                        self.this();
                        self.emit(Op::Pop);
                        self.emit(Op::ThrowConst(a::SUPER));
                    }
                    x => {
                        self.discard(x)?;
                        self.emit(Op::True);
                    }
                }
                if chain {
                    self.end_chain(Op::True);
                }
            }
            _ => {
                self.expr(x)?;
                self.emit(match op {
                    Un::Neg => Op::Neg,
                    Un::Plus => Op::Plus,
                    Un::Not => Op::Not,
                    _ => Op::BitNot,
                });
            }
        }
        Ok(())
    }

    fn yield_expr(&mut self, x: Option<&Expr>, star: bool) -> Res {
        match x {
            Some(x) => self.expr(x)?,
            None => {
                self.emit(Op::Undefined);
            }
        }
        let is_async = self.f().is_async;
        if !star {
            if is_async {
                self.emit(Op::Await);
            }
            self.emit(Op::Yield);
            return Ok(());
        }
        let it = self.temps(3)?;
        self.emit(if is_async { Op::AsyncIterInit(it) } else { Op::IterInit(it) });
        self.emit(Op::Undefined);
        self.emit(Op::Int(0));
        let top = self.here();
        self.emit(Op::StarCall(it));
        if is_async {
            self.emit(Op::Await);
        }
        let end = self.emit(Op::StarCheck(it, 0));
        self.emit(Op::YieldRaw);
        self.emit(Op::Jump(top));
        self.patch(end);
        self.f().slot = it;
        Ok(())
    }
}

/// Boş komutları siler, atlama yerlerini düzeltir.
/// Atlama hedefi
fn target(op: &Op) -> Option<u32> {
    match *op {
        Op::Jump(t)
        | Op::JumpIf(t)
        | Op::JumpIfNot(t)
        | Op::JumpIfKeep(t)
        | Op::JumpIfNotKeep(t)
        | Op::JumpIfNotNullishKeep(t)
        | Op::JumpNullish(t)
        | Op::JumpNullishUnder(t)
        | Op::JumpDefined(t)
        | Op::Leave(t)
        | Op::IterNext(_, t)
        | Op::ForInNext(_, t)
        | Op::AsyncIterResult(_, t)
        | Op::AsyncIterClose(_, t)
        | Op::StarCheck(_, t) => Some(t),
        _ => None,
    }
}

/// Art arda gelen sık işlem çiftlerini tek işleme indirir.
fn fuse(f: &mut Fun) {
    let mut hit = alloc::vec![false; f.ops.len() + 1];
    f.ops.iter().filter_map(target).for_each(|t| hit[t as usize] = true);
    for h in &f.handlers {
        for t in [h.start, h.end, h.target] {
            hit[t as usize] = true;
        }
    }
    for i in 1..f.ops.len() {
        if hit[i] {
            continue;
        }
        let two = match (f.ops[i - 1], f.ops[i]) {
            (Op::Int(k), Op::Bin(b)) => Op::BinInt(b, k),
            (Op::GetLocal(s), Op::Bin(b)) => Op::BinLocal(b, s),
            (Op::Bin(b @ (Bin::Lt | Bin::Le | Bin::Gt | Bin::Ge | Bin::Eq | Bin::Ne | Bin::SEq | Bin::SNe)), Op::JumpIfNot(t)) => Op::JumpNot(b, t),
            _ => continue,
        };
        f.ops[i - 1] = Op::Nop;
        f.ops[i] = two;
    }
}

fn strip_nops(f: &mut Fun) {
    fuse(f);
    if !f.ops.contains(&Op::Nop) {
        return;
    }
    let mut map = Vec::with_capacity(f.ops.len() + 1);
    let mut n = 0u32;
    for op in &f.ops {
        map.push(n);
        n += (*op != Op::Nop) as u32;
    }
    map.push(n);
    let m = |x: u32| map[x as usize];
    f.ops.retain(|o| *o != Op::Nop);
    for op in &mut f.ops {
        *op = match *op {
            Op::Jump(t) => Op::Jump(m(t)),
            Op::JumpIf(t) => Op::JumpIf(m(t)),
            Op::JumpIfNot(t) => Op::JumpIfNot(m(t)),
            Op::JumpNot(b, t) => Op::JumpNot(b, m(t)),
            Op::JumpIfKeep(t) => Op::JumpIfKeep(m(t)),
            Op::JumpIfNotKeep(t) => Op::JumpIfNotKeep(m(t)),
            Op::JumpIfNotNullishKeep(t) => Op::JumpIfNotNullishKeep(m(t)),
            Op::JumpNullish(t) => Op::JumpNullish(m(t)),
            Op::JumpNullishUnder(t) => Op::JumpNullishUnder(m(t)),
            Op::JumpDefined(t) => Op::JumpDefined(m(t)),
            Op::Leave(t) => Op::Leave(m(t)),
            Op::IterNext(s, t) => Op::IterNext(s, m(t)),
            Op::ForInNext(s, t) => Op::ForInNext(s, m(t)),
            Op::AsyncIterResult(s, t) => Op::AsyncIterResult(s, m(t)),
            Op::AsyncIterClose(s, t) => Op::AsyncIterClose(s, m(t)),
            Op::StarCheck(s, t) => Op::StarCheck(s, m(t)),
            op => op,
        };
    }
    for h in &mut f.handlers {
        (h.start, h.end, h.target) = (m(h.start), m(h.end), m(h.target));
    }
    for l in &mut f.lines {
        l.0 = m(l.0);
    }
}
