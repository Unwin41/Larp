//! Ayrıştırıcı: kaynak metinden sözdizim ağacına.
//!
//! Ok işlevlerinin parametreleri ve yıkıcı atamaların sol yanları önce ifade
//! olarak okunur, sonra desene çevrilir ([`Parser::to_target`]).

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::ast::*;
use crate::lexer::{Lexer, Names, P, Tok, a, reserved, strict_reserved};
use crate::str::JsStr;

/// İç içe geçme sınırı (yığın taşmasın)
const MAX_DEPTH: u32 = 800;

#[derive(Debug)]
pub struct SyntaxError {
    pub message: String,
    pub line: u32,
}

type Res<T> = Result<T, SyntaxError>;

#[derive(Default)]
struct Ctx {
    /// Anılan bütün adlar (iç işlevlerinkiler dahil)
    refs: Vec<Atom>,
    /// Yalnızca iç işlevlerde anılanlar
    inner: Vec<Atom>,
    strict: bool,
    /// Gövdenin kendi "use strict" yönergesi var
    directive: bool,
    /// Parametre listesi okunuyor: `yield` ve `await` ifadeleri yasak
    in_params: bool,
    /// Async ok işlevinin parametreleri: `await` ad da olamaz
    no_await: bool,
    is_async: bool,
    generator: bool,
    /// Ok işlevi: `this`, `arguments` dışarıdan gelir
    arrow: bool,
    /// Ok işlevi olmayan en az bir işlevin içinde (`new.target`)
    in_func: bool,
    uses_args: bool,
    uses_this: bool,
    allow_super: bool,
    allow_super_call: bool,
    labels: Vec<(Atom, bool)>,
    loops: u32,
    breakable: u32,
    /// Sınıf alanı başlatıcısı ya da durağan blok: `arguments` yasak
    no_args: bool,
    static_block: bool,
}

pub struct Parser<'a, 'n> {
    lex: Lexer<'a>,
    names: &'n mut Names,
    tok: Tok,
    /// Geçerli sözcüğün başı, satırı; öncesinde satır sonu var mı
    start: usize,
    line: u32,
    nl: bool,
    prev_end: usize,
    ctx: Vec<Ctx>,
    depth: u32,
    module: bool,
    no_in: bool,
    /// Açık `with` deyimlerinin gizli adları
    withs: Vec<Atom>,
    /// İçinde bulunulan sınıfların bildirdiği özel adlar ve henüz bulunmayanlar
    privates: Vec<Vec<(Atom, u8)>>,
    wanted_privates: Vec<(Atom, usize)>,
    /// Desene çevrilmeyi bekleyen `{a = 1}` yazımlarının sayısı
    cover: u32,
    program: (Vec<Import>, Vec<Export>, Vec<JsStr>),
    exported: Vec<Atom>,
    local_exports: Vec<Atom>,
}

fn add(v: &mut Vec<Atom>, n: Atom) {
    if !v.contains(&n) {
        v.push(n);
    }
}

fn merge(v: &mut Vec<Atom>, o: &[Atom]) {
    // Büyük listelerde karesel aramadan kaçınmak için sıralı tutulur
    let mut all = core::mem::take(v);
    all.extend_from_slice(o);
    all.sort_unstable();
    all.dedup();
    *v = all;
}

fn strip(e: &Expr) -> &Expr {
    match e {
        Expr::Paren(e) => strip(e),
        e => e,
    }
}

impl<'a, 'n> Parser<'a, 'n> {
    pub fn new(src: &'a str, names: &'n mut Names, module: bool) -> Parser<'a, 'n> {
        Parser {
            lex: Lexer { module, ..Lexer::new(src) },
            names,
            tok: Tok::Eof,
            start: 0,
            line: 1,
            nl: true,
            prev_end: 0,
            ctx: Vec::new(),
            depth: 0,
            module,
            no_in: false,
            withs: Vec::new(),
            privates: Vec::new(),
            wanted_privates: Vec::new(),
            cover: 0,
            program: Default::default(),
            exported: Vec::new(),
            local_exports: Vec::new(),
        }
    }

    // ───────────────────────────── Sözcükler ─────────────────────────────

    fn err<T>(&self, m: impl Into<String>) -> Res<T> {
        Err(SyntaxError { message: m.into(), line: self.line })
    }

    fn unexpected<T>(&self) -> Res<T> {
        let t = match &self.tok {
            Tok::Eof => return self.err("unexpected end of input"),
            Tok::Ident(n, _) | Tok::Private(n) => self.names.get(*n).to_string(),
            Tok::P(p) => p.text().to_string(),
            Tok::Num(x) => crate::num::to_string(*x),
            Tok::Str(..) => "string".into(),
            Tok::BigInt => return self.err("BigInt is not supported"),
            Tok::Template(..) => "template".into(),
        };
        self.err(format!("unexpected token '{t}'"))
    }

    fn advance(&mut self) -> Res<Tok> {
        self.prev_end = self.lex.pos;
        match self.lex.next(self.names) {
            Ok((t, start)) => {
                self.start = start;
                self.nl = self.lex.newline;
                // Şablonlar birden çok satır sürebilir; başlangıç satırı yeter
                self.line = self.lex.line;
                if self.lex.octal && self.strict() {
                    return self.err("legacy octal literals are not allowed in strict mode");
                }
                self.lex.octal = false;
                Ok(core::mem::replace(&mut self.tok, t))
            }
            Err(message) => Err(SyntaxError { message, line: self.lex.line }),
        }
    }

    /// Bir sonraki sözcük ve öncesinde satır sonu olup olmadığı
    fn peek(&mut self) -> Res<(Tok, bool)> {
        let mut l = self.lex.clone();
        match l.next(self.names) {
            Ok((t, _)) => Ok((t, l.newline)),
            Err(message) => Err(SyntaxError { message, line: l.line }),
        }
    }

    fn is(&self, p: P) -> bool {
        self.tok == Tok::P(p)
    }

    fn eat(&mut self, p: P) -> Res<bool> {
        let y = self.is(p);
        if y {
            self.advance()?;
        }
        Ok(y)
    }

    fn need(&mut self, p: P) -> Res<()> {
        if self.eat(p)? { Ok(()) } else { self.unexpected() }
    }

    /// Kaçışsız yazılmış anahtar sözcük mü
    fn kw(&self, n: Atom) -> bool {
        self.tok == Tok::Ident(n, false)
    }

    fn eat_kw(&mut self, n: Atom) -> Res<bool> {
        let y = self.kw(n);
        if y {
            self.advance()?;
        }
        Ok(y)
    }

    fn need_kw(&mut self, n: Atom) -> Res<()> {
        if self.eat_kw(n)? { Ok(()) } else { self.unexpected() }
    }

    fn semi(&mut self) -> Res<()> {
        if self.eat(P::Semi)? || self.nl || self.is(P::RBrace) || self.tok == Tok::Eof { Ok(()) } else { self.unexpected() }
    }

    fn cx(&mut self) -> &mut Ctx {
        self.ctx.last_mut().expect("işlev bağlamı")
    }

    fn strict(&self) -> bool {
        self.ctx.last().is_some_and(|c| c.strict)
    }

    fn nest<T>(&mut self, f: impl FnOnce(&mut Self) -> Res<T>) -> Res<T> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.err("program is nested too deeply");
        }
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn refer(&mut self, n: Atom) -> Res<()> {
        for i in 0..self.withs.len() {
            let w = self.withs[i];
            add(&mut self.cx().refs, w);
        }
        if n == a::ARGUMENTS {
            // Ok işlevlerinde en yakın gerçek işlevinkidir
            for c in self.ctx.iter_mut().rev() {
                if c.no_args {
                    return self.err("'arguments' is not allowed here");
                }
                c.uses_args = true;
                if !c.arrow {
                    break;
                }
            }
        }
        add(&mut self.cx().refs, n);
        Ok(())
    }

    fn refer_this(&mut self) {
        for c in self.ctx.iter_mut().rev() {
            c.uses_this = true;
            add(&mut c.refs, a::THIS);
            if !c.arrow {
                break;
            }
        }
    }

    /// Bağlama ya da değişken adı olarak kullanılabilir mi
    fn check_name(&self, n: Atom, binding: bool) -> Res<()> {
        let c = self.ctx.last();
        let bad = reserved(n)
            || self.strict() && (strict_reserved(n) || binding && matches!(n, a::EVAL | a::ARGUMENTS))
            || n == a::YIELD && c.is_some_and(|c| c.generator)
            || n == a::AWAIT && (self.module || c.is_some_and(|c| c.is_async || c.static_block || c.no_await));
        if bad { self.err(format!("'{}' cannot be used as a name here", self.names.get(n))) } else { Ok(()) }
    }

    fn binding_name(&mut self) -> Res<Atom> {
        let Tok::Ident(n, _) = self.tok else {
            return self.unexpected();
        };
        self.check_name(n, true)?;
        self.advance()?;
        Ok(n)
    }

    // ───────────────────────────── Program ─────────────────────────────

    pub fn program(mut self) -> Res<Program> {
        self.ctx.push(Ctx { strict: self.module, is_async: self.module, ..Ctx::default() });
        self.advance()?;
        let body = self.body(Tok::Eof)?;
        if let Some(&(n, _)) = self.wanted_privates.first() {
            return self.err(format!("undeclared private name {}", self.names.get(n)));
        }
        if self.module {
            let mut n = Vec::new();
            lexical_names(&body, &mut n);
            n.extend(self.program.0.iter().flat_map(|i| i.names.iter().map(|n| n.1)));
            let mut v = Vec::new();
            body.iter().for_each(|s| var_names(s, &mut v));
            if let Some(n) = clash(&n, &v) {
                return self.err(format!("identifier '{}' has already been declared", self.names.get(n)));
            }
        }
        if let Some(e) = redeclared(&body, !self.module) {
            return self.err(format!("identifier '{}' has already been declared", self.names.get(e)));
        }
        let c = self.ctx.pop().unwrap_or_default();
        if self.module {
            let mut have = Vec::new();
            top_names(&body, &mut have);
            have.extend(self.program.0.iter().flat_map(|i| i.names.iter().map(|n| n.1)));
            if let Some(n) = self.local_exports.iter().find(|n| !have.contains(n)) {
                return self.err(format!("export '{}' is not defined", self.names.get(*n)));
            }
        }
        let (imports, exports, requests) = self.program;
        Ok(Program {
            func: Func {
                name: None,
                kind: FuncKind::Normal,
                is_async: self.module,
                generator: false,
                params: Vec::new(),
                rest: None,
                body,
                strict: c.strict,
                inner: c.inner,
                uses_args: false,
                uses_this: c.uses_this,
                span: (0, self.lex.src.len()),
                self_name: false,
                line: 1,
            },
            imports,
            exports,
            requests,
        })
    }

    /// `new Function(parametreler, gövde)` kaynağındaki tek işlev
    pub fn function_only(mut self) -> Res<Rc<Func>> {
        self.ctx.push(Ctx::default());
        self.advance()?;
        let is_async = self.kw(a::ASYNC);
        let start = self.start;
        if is_async {
            self.advance()?;
        }
        let f = self.function(is_async, true, start)?;
        if self.tok != Tok::Eof { self.unexpected() } else { Ok(f) }
    }

    /// Yönergeler ve deyimler, `end` sözcüğüne dek
    fn body(&mut self, end: Tok) -> Res<Vec<Stmt>> {
        let mut out = Vec::new();
        let mut directives = true;
        let mut octal = false;
        while self.tok != end {
            if directives {
                if let Tok::Str(_, o) = &self.tok {
                    octal |= o;
                    let raw = &self.lex.src[self.start + 1..self.lex.pos - 1];
                    let strict = raw == "use strict" && {
                        let (t, nl) = self.peek()?;
                        matches!(t, Tok::P(P::Semi | P::RBrace) | Tok::Eof) || nl && !matches!(t, Tok::P(p) if !matches!(p, P::LBrace | P::Inc | P::Dec | P::Not | P::BitNot))
                    };
                    if strict {
                        self.cx().strict = true;
                        self.cx().directive = true;
                    }
                    if octal && self.strict() {
                        return self.err("octal escapes are not allowed in strict mode");
                    }
                } else {
                    directives = false;
                }
            }
            out.push(self.item()?);
        }
        Ok(out)
    }

    /// Bildirim ya da deyim
    fn item(&mut self) -> Res<Stmt> {
        self.nest(|p| p.item_in())
    }

    fn item_in(&mut self) -> Res<Stmt> {
        if let Tok::Ident(n, false) = self.tok {
            match n {
                a::CLASS => {
                    let c = self.class(true)?;
                    return Ok(Stmt::Class(c));
                }
                a::CONST => return self.lexical(Decl::Const),
                a::LET => {
                    let (t, _) = self.peek()?;
                    if matches!(t, Tok::P(P::LBracket | P::LBrace)) || matches!(t, Tok::Ident(n, _) if !matches!(n, a::IN | a::INSTANCEOF)) {
                        return self.lexical(Decl::Let);
                    }
                }
                a::FUNCTION => return Ok(Stmt::Func(self.function(false, true, self.start)?)),
                a::ASYNC => {
                    if let (Tok::Ident(a::FUNCTION, false), false) = self.peek()? {
                        let start = self.start;
                        self.advance()?;
                        return Ok(Stmt::Func(self.function(true, true, start)?));
                    }
                }
                a::IMPORT if self.module && self.ctx.len() == 1 && self.depth == 1 => {
                    let (t, _) = self.peek()?;
                    if !matches!(t, Tok::P(P::LParen | P::Dot)) {
                        return self.import();
                    }
                }
                a::EXPORT if self.module && self.ctx.len() == 1 && self.depth == 1 => {
                    return self.export();
                }
                _ => {}
            }
        }
        self.stmt()
    }

    fn lexical(&mut self, d: Decl) -> Res<Stmt> {
        let line = self.line;
        self.advance()?;
        let v = self.declarators(d, false)?;
        self.semi()?;
        Ok(Stmt::Decl(d, v, line))
    }

    fn declarators(&mut self, d: Decl, in_for: bool) -> Res<Vec<(Target, Option<Expr>)>> {
        let mut v = Vec::new();
        loop {
            let t = self.binding()?;
            if d != Decl::Var {
                let mut n = Vec::new();
                target_names(&t, &mut n);
                if n.contains(&a::LET) {
                    return self.err("'let' cannot be used as a name here");
                }
            }
            let init = if self.eat(P::Set)? { Some(self.named_assign(&t)?) } else { None };
            if init.is_none() && !in_for && (d == Decl::Const || !matches!(t, Target::Ident(..))) {
                return self.err("missing initializer");
            }
            v.push((t, init));
            if !self.eat(P::Comma)? {
                return Ok(v);
            }
        }
    }

    /// Adsız işlev ve sınıflar atandıkları değişkenin adını alır.
    fn named_assign(&mut self, t: &Target) -> Res<Expr> {
        let e = self.assign()?;
        Ok(match t {
            Target::Ident(n, _) => name_it(e, *n),
            _ => e,
        })
    }

    fn binding(&mut self) -> Res<Target> {
        self.nest(|p| match p.tok {
            Tok::P(P::LBracket) => {
                p.advance()?;
                let mut v = Vec::new();
                let mut rest = None;
                while !p.is(P::RBracket) {
                    if p.eat(P::Comma)? {
                        v.push(None);
                        continue;
                    }
                    if p.eat(P::Dots)? {
                        rest = Some(Box::new(p.binding()?));
                        break;
                    }
                    v.push(Some(p.binding_elem()?));
                    if !p.is(P::RBracket) {
                        p.need(P::Comma)?;
                    }
                }
                p.need(P::RBracket)?;
                Ok(Target::Array(v, rest))
            }
            Tok::P(P::LBrace) => {
                p.advance()?;
                let mut v = Vec::new();
                let mut rest = None;
                while !p.is(P::RBrace) {
                    if p.eat(P::Dots)? {
                        let line = p.line;
                        rest = Some(Box::new(Target::Ident(p.binding_name()?, line)));
                        break;
                    }
                    let line = p.line;
                    let name = if let Tok::Ident(n, _) = p.tok { Some(n) } else { None };
                    let key = p.prop_key()?;
                    if p.eat(P::Colon)? {
                        v.push((key, p.binding_elem()?));
                    } else {
                        let (PropKey::Name(_), Some(n)) = (&key, name) else {
                            return p.unexpected();
                        };
                        p.check_name(n, true)?;
                        let default = if p.eat(P::Set)? { Some(name_it(p.assign_in()?, n)) } else { None };
                        v.push((key, Elem { target: Target::Ident(n, line), default }));
                    }
                    if !p.is(P::RBrace) {
                        p.need(P::Comma)?;
                    }
                }
                p.need(P::RBrace)?;
                Ok(Target::Object(v, rest))
            }
            _ => {
                let line = p.line;
                Ok(Target::Ident(p.binding_name()?, line))
            }
        })
    }

    fn binding_elem(&mut self) -> Res<Elem> {
        let target = self.binding()?;
        let default = if self.eat(P::Set)? {
            let e = self.assign_in()?;
            Some(if let Target::Ident(n, _) = target { name_it(e, n) } else { e })
        } else {
            None
        };
        Ok(Elem { target, default })
    }

    // ───────────────────────────── Modüller ─────────────────────────────

    fn module_name(&mut self) -> Res<Atom> {
        match &self.tok {
            Tok::Ident(n, _) => {
                let n = *n;
                self.advance()?;
                Ok(n)
            }
            Tok::Str(s, _) => {
                if !s.is_well_formed() {
                    return self.err("module export name is not well-formed");
                }
                let n = self.names.add(&s.clone());
                self.advance()?;
                Ok(n)
            }
            _ => self.unexpected(),
        }
    }

    fn module_source(&mut self) -> Res<JsStr> {
        let Tok::Str(s, _) = self.tok.clone() else {
            return self.unexpected();
        };
        self.advance()?;
        // `with { type: "json" }`
        if self.kw(a::WITH) {
            self.advance()?;
            self.object()?;
        }
        self.semi()?;
        if !self.program.2.contains(&s) {
            self.program.2.push(s.clone());
        }
        Ok(s)
    }

    fn import(&mut self) -> Res<Stmt> {
        self.advance()?;
        let mut names = Vec::new();
        if !matches!(self.tok, Tok::Str(..)) {
            let mut more = true;
            if matches!(self.tok, Tok::Ident(..)) {
                names.push((Some(a::DEFAULT), self.binding_name()?));
                more = self.eat(P::Comma)?;
            }
            if more {
                if self.eat(P::Mul)? {
                    self.need_kw(a::AS)?;
                    names.push((None, self.binding_name()?));
                } else {
                    self.need(P::LBrace)?;
                    while !self.is(P::RBrace) {
                        let is_str = matches!(self.tok, Tok::Str(..));
                        let from = self.module_name()?;
                        let local = if self.eat_kw(a::AS)? {
                            self.binding_name()?
                        } else {
                            if is_str {
                                return self.unexpected();
                            }
                            self.check_name(from, true)?;
                            from
                        };
                        names.push((Some(from), local));
                        if !self.is(P::RBrace) {
                            self.need(P::Comma)?;
                        }
                    }
                    self.need(P::RBrace)?;
                }
            }
            self.need_kw(a::FROM)?;
        }
        let from = self.module_source()?;
        self.program.0.push(Import { from, names });
        Ok(Stmt::Empty)
    }

    fn add_export(&mut self, e: Export) -> Res<()> {
        if let Export::Local(_, n) | Export::From(_, _, Some(n)) = e {
            if self.exported.contains(&n) {
                return self.err(format!("duplicate export '{}'", self.names.get(n)));
            }
            self.exported.push(n);
        }
        self.program.1.push(e);
        Ok(())
    }

    fn export(&mut self) -> Res<Stmt> {
        self.advance()?;
        if self.eat(P::Mul)? {
            let name = if self.eat_kw(a::AS)? { Some(self.module_name()?) } else { None };
            self.need_kw(a::FROM)?;
            let s = self.module_source()?;
            self.add_export(Export::From(s, None, name))?;
            return Ok(Stmt::Empty);
        }
        if self.eat(P::LBrace)? {
            let mut v = Vec::new();
            let mut strings = false;
            while !self.is(P::RBrace) {
                strings |= matches!(self.tok, Tok::Str(..)) || matches!(self.tok, Tok::Ident(n, _) if reserved(n));
                let local = self.module_name()?;
                let out = if self.eat_kw(a::AS)? { self.module_name()? } else { local };
                v.push((local, out));
                if !self.is(P::RBrace) {
                    self.need(P::Comma)?;
                }
            }
            self.need(P::RBrace)?;
            if self.eat_kw(a::FROM)? {
                let s = self.module_source()?;
                for (l, o) in v {
                    self.add_export(Export::From(s.clone(), Some(l), Some(o)))?;
                }
            } else {
                if strings {
                    return self.unexpected();
                }
                self.semi()?;
                for (l, o) in v {
                    self.cx().refs.push(l);
                    self.local_exports.push(l);
                    self.add_export(Export::Local(l, o))?;
                }
            }
            return Ok(Stmt::Empty);
        }
        if self.eat_kw(a::DEFAULT)? {
            let start = self.start;
            let is_async = self.kw(a::ASYNC) && matches!(self.peek()?, (Tok::Ident(a::FUNCTION, false), false));
            if is_async || self.kw(a::FUNCTION) {
                if is_async {
                    self.advance()?;
                }
                let f = self.function_opt(is_async, start)?;
                let local = f.name.unwrap_or(a::DEFAULT_STAR);
                self.add_export(Export::Local(local, a::DEFAULT))?;
                if f.name.is_none() {
                    let mut f = Rc::into_inner(f).expect("tek sahip");
                    f.name = Some(a::DEFAULT_STAR);
                    return Ok(Stmt::Func(Rc::new(f)));
                }
                return Ok(Stmt::Func(f));
            }
            if self.kw(a::CLASS) {
                let mut c = self.class(false)?;
                let local = c.name.unwrap_or(a::DEFAULT_STAR);
                self.add_export(Export::Local(local, a::DEFAULT))?;
                if c.name.is_none() {
                    c.name = Some(a::DEFAULT);
                    return Ok(Stmt::Decl(Decl::Let, Vec::from([(Target::Ident(a::DEFAULT_STAR, self.line), Some(Expr::Class(Box::new(c))))]), self.line));
                }
                return Ok(Stmt::Class(c));
            }
            let e = self.assign()?;
            self.semi()?;
            self.add_export(Export::Local(a::DEFAULT_STAR, a::DEFAULT))?;
            return Ok(Stmt::Decl(Decl::Let, Vec::from([(Target::Ident(a::DEFAULT_STAR, self.line), Some(name_it(e, a::DEFAULT)))]), self.line));
        }
        let s = if self.kw(a::VAR) { self.stmt()? } else { self.item()? };
        let mut n = Vec::new();
        match &s {
            Stmt::Decl(_, v, _) => v.iter().for_each(|(t, _)| target_names(t, &mut n)),
            Stmt::Func(f) => n.extend(f.name),
            Stmt::Class(c) => n.extend(c.name),
            _ => return self.unexpected(),
        }
        for n in n {
            self.add_export(Export::Local(n, n))?;
        }
        Ok(s)
    }

    // ───────────────────────────── Deyimler ─────────────────────────────

    /// Döngü, `if` gövdesi: bildirim olamaz
    fn sub_stmt(&mut self) -> Res<Stmt> {
        self.sub_stmt_in(false)
    }

    fn sub_stmt_in(&mut self, labelled: bool) -> Res<Stmt> {
        self.nest(|p| {
            if p.kw(a::CLASS) || p.kw(a::CONST) || p.kw(a::FUNCTION) || p.kw(a::LET) && matches!(p.peek()?.0, Tok::P(P::LBracket)) {
                return p.unexpected();
            }
            if p.kw(a::ASYNC) && matches!(p.peek()?, (Tok::Ident(a::FUNCTION, false), false)) {
                return p.unexpected();
            }
            let s = p.stmt()?;
            // Etiketli işlev yalnızca deyim listesinde olabilir
            if matches!(s, Stmt::Label(..)) && matches!(unlabel(&s), Stmt::Func(_)) && !labelled { p.err("function declaration is not allowed here") } else { Ok(s) }
        })
    }

    fn if_branch(&mut self) -> Res<Stmt> {
        // Eski yazım: `if (x) function f() {}`
        if self.kw(a::FUNCTION) && !self.strict() {
            let s = self.item()?;
            if matches!(&s, Stmt::Func(f) if f.generator) {
                return self.err("generators are not allowed here");
            }
            return Ok(Stmt::Block(Vec::from([s])));
        }
        self.sub_stmt()
    }

    fn loop_body(&mut self) -> Res<Box<Stmt>> {
        self.cx().loops += 1;
        self.cx().breakable += 1;
        let s = self.sub_stmt()?;
        self.cx().loops -= 1;
        self.cx().breakable -= 1;
        Ok(Box::new(s))
    }

    fn block(&mut self) -> Res<Vec<Stmt>> {
        self.need(P::LBrace)?;
        let mut v = Vec::new();
        while !self.is(P::RBrace) {
            v.push(self.item()?);
        }
        self.advance()?;
        if let Some(n) = redeclared(&v, false) {
            return self.err(format!("identifier '{}' has already been declared", self.names.get(n)));
        }
        Ok(v)
    }

    fn paren(&mut self) -> Res<Expr> {
        self.need(P::LParen)?;
        let e = self.expr()?;
        self.need(P::RParen)?;
        Ok(e)
    }

    fn stmt(&mut self) -> Res<Stmt> {
        let line = self.line;
        match self.tok {
            Tok::P(P::LBrace) => return Ok(Stmt::Block(self.block()?)),
            Tok::P(P::Semi) => {
                self.advance()?;
                return Ok(Stmt::Empty);
            }
            Tok::Ident(n, false) => match n {
                a::VAR => {
                    self.advance()?;
                    let v = self.declarators(Decl::Var, false)?;
                    self.semi()?;
                    return Ok(Stmt::Decl(Decl::Var, v, line));
                }
                a::IF => {
                    self.advance()?;
                    let c = self.paren()?;
                    let t = Box::new(self.if_branch()?);
                    let e = if self.eat_kw(a::ELSE)? { Some(Box::new(self.if_branch()?)) } else { None };
                    return Ok(Stmt::If(c, t, e));
                }
                a::FOR => return self.for_stmt(),
                a::WHILE => {
                    self.advance()?;
                    let c = self.paren()?;
                    return Ok(Stmt::While(c, self.loop_body()?));
                }
                a::DO => {
                    self.advance()?;
                    let b = self.loop_body()?;
                    self.need_kw(a::WHILE)?;
                    let c = self.paren()?;
                    self.eat(P::Semi)?;
                    return Ok(Stmt::DoWhile(b, c));
                }
                a::RETURN => {
                    if self.ctx.len() == 1 || self.cx().static_block {
                        return self.err("illegal return statement");
                    }
                    self.advance()?;
                    let e = if self.nl || self.is(P::Semi) || self.is(P::RBrace) || self.tok == Tok::Eof { None } else { Some(self.expr()?) };
                    self.semi()?;
                    return Ok(Stmt::Return(e));
                }
                a::BREAK | a::CONTINUE => {
                    self.advance()?;
                    let label = match self.tok {
                        Tok::Ident(l, _) if !self.nl && !reserved(l) => {
                            self.advance()?;
                            Some(l)
                        }
                        _ => None,
                    };
                    let c = self.cx();
                    let ok = match label {
                        Some(l) => c.labels.iter().any(|&(x, is_loop)| x == l && (n == a::BREAK || is_loop)),
                        None => (if n == a::BREAK { c.breakable } else { c.loops }) > 0,
                    };
                    if !ok {
                        return self.err("illegal break or continue");
                    }
                    self.semi()?;
                    return Ok(if n == a::BREAK { Stmt::Break(label) } else { Stmt::Continue(label) });
                }
                a::THROW => {
                    self.advance()?;
                    if self.nl {
                        return self.unexpected();
                    }
                    let e = self.expr()?;
                    self.semi()?;
                    return Ok(Stmt::Throw(e, line));
                }
                a::TRY => {
                    self.advance()?;
                    let b = self.block()?;
                    let mut c = None;
                    if self.eat_kw(a::CATCH)? {
                        let t = if self.eat(P::LParen)? {
                            let t = self.binding()?;
                            self.need(P::RParen)?;
                            Some(t)
                        } else {
                            None
                        };
                        let body = self.block()?;
                        if let Some(t) = &t {
                            let mut n = Vec::new();
                            target_names(t, &mut n);
                            let dup = n.iter().enumerate().any(|(i, x)| n[..i].contains(x));
                            let mut lex = Vec::new();
                            lexical_names(&body, &mut lex);
                            if dup || n.iter().any(|x| lex.contains(x)) {
                                return self.err("catch variable has already been declared");
                            }
                        }
                        c = Some((t, body));
                    }
                    let f = if self.eat_kw(a::FINALLY)? { Some(self.block()?) } else { None };
                    if c.is_none() && f.is_none() {
                        return self.unexpected();
                    }
                    return Ok(Stmt::Try(b, c, f));
                }
                a::SWITCH => {
                    self.advance()?;
                    let e = self.paren()?;
                    self.need(P::LBrace)?;
                    self.cx().breakable += 1;
                    let mut cases: Vec<(Option<Expr>, Vec<Stmt>)> = Vec::new();
                    while !self.eat(P::RBrace)? {
                        let test = if self.eat_kw(a::DEFAULT)? {
                            if cases.iter().any(|c| c.0.is_none()) {
                                return self.err("more than one default clause");
                            }
                            None
                        } else {
                            self.need_kw(a::CASE)?;
                            Some(self.expr()?)
                        };
                        self.need(P::Colon)?;
                        let mut body = Vec::new();
                        while !self.kw(a::CASE) && !self.kw(a::DEFAULT) && !self.is(P::RBrace) {
                            body.push(self.item()?);
                        }
                        cases.push((test, body));
                    }
                    self.cx().breakable -= 1;
                    let mut lex = Vec::new();
                    let mut vars = Vec::new();
                    let strict = self.strict();
                    for (_, b) in &cases {
                        for s in b {
                            // Blok içinde aynı adlı işlevler gevşek kipte olabilir
                            if let Stmt::Func(f) = unlabel(s)
                                && !strict
                                && f.name.is_some_and(|n| lex.contains(&n))
                                && cases.iter().flat_map(|c| &c.1).filter(|s| matches!(unlabel(s), Stmt::Func(g) if g.name == f.name && !g.is_async && !g.generator)).count() > 1
                            {
                                continue;
                            }
                            lexical_names(core::slice::from_ref(s), &mut lex);
                        }
                        b.iter().for_each(|s| var_names(s, &mut vars));
                    }
                    if let Some(n) = clash(&lex, &vars) {
                        return self.err(format!("identifier '{}' has already been declared", self.names.get(n)));
                    }
                    return Ok(Stmt::Switch(e, cases));
                }
                a::DEBUGGER => {
                    self.advance()?;
                    self.semi()?;
                    return Ok(Stmt::Empty);
                }
                a::WITH => {
                    if self.strict() {
                        return self.err("'with' is not allowed in strict mode");
                    }
                    self.advance()?;
                    let o = self.paren()?;
                    let w = self.names.str(&format!("%with {}", self.withs.len()));
                    self.withs.push(w);
                    let s = self.sub_stmt()?;
                    self.withs.pop();
                    return Ok(Stmt::With(o, w, Box::new(s)));
                }
                _ => {
                    if !reserved(n) && matches!(self.peek()?.0, Tok::P(P::Colon)) {
                        self.check_name(n, false)?;
                        self.advance()?;
                        self.advance()?;
                        if self.cx().labels.iter().any(|l| l.0 == n) {
                            return self.err("label has already been declared");
                        }
                        // Etiket zincirinin sonundaki deyim döngü mü
                        let mut l = self.lex.clone();
                        let mut t = self.tok.clone();
                        let is_loop = loop {
                            match t {
                                Tok::Ident(a::FOR | a::WHILE | a::DO, false) => break true,
                                Tok::Ident(..) if matches!(l.next(self.names), Ok((Tok::P(P::Colon), _))) => match l.next(self.names) {
                                    Ok((n, _)) => t = n,
                                    Err(_) => break false,
                                },
                                _ => break false,
                            }
                        };
                        self.cx().labels.push((n, is_loop));
                        let s = if self.kw(a::FUNCTION) && !self.strict() { self.item()? } else { self.sub_stmt_in(true)? };
                        if matches!(&s, Stmt::Func(f) if f.generator) {
                            return self.err("generators cannot be labelled");
                        }
                        self.cx().labels.pop();
                        return Ok(Stmt::Label(n, Box::new(s)));
                    }
                }
            },
            _ => {}
        }
        if let Tok::Ident(n, true) = self.tok
            && matches!(self.peek()?.0, Tok::P(P::Colon))
        {
            self.check_name(n, false)?;
            self.advance()?;
            self.advance()?;
            self.cx().labels.push((n, false));
            let s = self.sub_stmt_in(true)?;
            self.cx().labels.pop();
            return Ok(Stmt::Label(n, Box::new(s)));
        }
        if self.kw(a::FUNCTION) || self.kw(a::CLASS) {
            return self.unexpected();
        }
        let e = self.expr()?;
        self.semi()?;
        Ok(Stmt::Expr(e))
    }

    fn for_stmt(&mut self) -> Res<Stmt> {
        self.advance()?;
        let line = self.line;
        let is_await = self.kw(a::AWAIT);
        if is_await {
            if !self.cx().is_async {
                return self.unexpected();
            }
            self.advance()?;
        }
        self.need(P::LParen)?;
        let decl = match self.tok {
            Tok::Ident(a::VAR, false) => Some(Decl::Var),
            Tok::Ident(a::CONST, false) => Some(Decl::Const),
            Tok::Ident(a::LET, false) => match self.peek()?.0 {
                Tok::P(P::LBracket | P::LBrace) => Some(Decl::Let),
                Tok::Ident(n, _)
                    if n != a::IN
                        && (n != a::OF || {
                            // `for (let of ...` : `of` bir değişken adı olabilir
                            let mut l = self.lex.clone();
                            let _ = l.next(self.names);
                            matches!(l.next(self.names), Ok((Tok::P(P::Set | P::Semi | P::Comma), _)))
                        }) =>
                {
                    Some(Decl::Let)
                }
                _ => None,
            },
            _ => None,
        };
        let init = if let Some(d) = decl {
            self.advance()?;
            let old = core::mem::replace(&mut self.no_in, true);
            let v = self.declarators(d, true);
            self.no_in = old;
            let mut v = v?;
            if d != Decl::Var {
                let mut n = Vec::new();
                v.iter().for_each(|(t, _)| target_names(t, &mut n));
                if n.iter().enumerate().any(|(i, x)| n[..i].contains(x)) {
                    return self.err("variable has already been declared");
                }
            }
            let head_ok = v.len() == 1 && (v[0].1.is_none() || d == Decl::Var && !self.strict() && matches!(v[0].0, Target::Ident(..)) && self.kw(a::IN));
            if head_ok && (self.kw(a::OF) || self.kw(a::IN)) {
                let (t, _) = v.remove(0);
                return self.for_in(ForHead::Decl(d, t), is_await, line);
            }
            if v.iter().any(|(t, i)| i.is_none() && (d == Decl::Const || !matches!(t, Target::Ident(..)))) {
                return self.err("missing initializer");
            }
            ForInit::Decl(d, v)
        } else if self.is(P::Semi) {
            ForInit::None
        } else {
            let (let_start, async_of) = (self.kw(a::LET), self.kw(a::ASYNC) && matches!(self.peek()?.0, Tok::Ident(a::OF, false)));
            let cover = self.cover;
            let old = core::mem::replace(&mut self.no_in, true);
            let e = self.expr_cover();
            self.no_in = old;
            let e = e?;
            if self.kw(a::OF) && !let_start && !(async_of && !is_await) || self.kw(a::IN) {
                self.cover = cover;
                if matches!(e, Expr::Seq(_)) {
                    return self.unexpected();
                }
                let t = self.to_target(e, false)?;
                return self.for_in(ForHead::Target(t), is_await, line);
            }
            self.check_cover(cover)?;
            ForInit::Expr(e)
        };
        if is_await {
            return self.unexpected();
        }
        self.need(P::Semi)?;
        let test = if self.is(P::Semi) { None } else { Some(self.expr()?) };
        self.need(P::Semi)?;
        let step = if self.is(P::RParen) { None } else { Some(self.expr()?) };
        self.need(P::RParen)?;
        let body = self.loop_body()?;
        if let ForInit::Decl(Decl::Let | Decl::Const, v) = &init {
            let mut n = Vec::new();
            v.iter().for_each(|(t, _)| target_names(t, &mut n));
            let mut b = Vec::new();
            var_names(&body, &mut b);
            if n.iter().any(|x| b.contains(x)) {
                return self.err("variable has already been declared");
            }
        }
        Ok(Stmt::For(init, test, step, body))
    }

    fn for_in(&mut self, h: ForHead, is_await: bool, line: u32) -> Res<Stmt> {
        let of = self.kw(a::OF);
        if is_await && !of {
            return self.unexpected();
        }
        self.advance()?;
        let e = if of { self.assign()? } else { self.expr()? };
        self.need(P::RParen)?;
        let k = match (of, is_await) {
            (false, _) => ForKind::In,
            (true, false) => ForKind::Of,
            _ => ForKind::AwaitOf,
        };
        let body = self.loop_body()?;
        if let ForHead::Decl(d, t) = &h
            && *d != Decl::Var
        {
            let mut n = Vec::new();
            target_names(t, &mut n);
            let mut v = Vec::new();
            var_names(&body, &mut v);
            if n.iter().any(|x| v.contains(x)) {
                return self.err("variable has already been declared");
            }
        }
        Ok(Stmt::ForIn(k, h, e, body, line))
    }

    // ───────────────────────────── İşlevler ─────────────────────────────

    fn function_opt(&mut self, is_async: bool, start: usize) -> Res<Rc<Func>> {
        self.function_any(is_async, None, start)
    }

    /// `function` sözcüğünden başlayarak
    fn function(&mut self, is_async: bool, decl: bool, start: usize) -> Res<Rc<Func>> {
        self.function_any(is_async, Some(decl), start)
    }

    fn function_any(&mut self, is_async: bool, decl: Option<bool>, start: usize) -> Res<Rc<Func>> {
        self.need_kw(a::FUNCTION)?;
        let generator = self.eat(P::Mul)?;
        let mut name = None;
        if let Tok::Ident(n, _) = self.tok {
            if decl == Some(false) {
                // İfadenin adı kendi içindedir
                if n == a::YIELD && generator || n == a::AWAIT && is_async {
                    return self.unexpected();
                }
                if reserved(n) || self.strict() && (strict_reserved(n) || matches!(n, a::EVAL | a::ARGUMENTS)) {
                    return self.unexpected();
                }
            } else {
                self.check_name(n, true)?;
            }
            self.advance()?;
            name = Some(n);
        } else if decl == Some(true) {
            return self.unexpected();
        }
        let f = self.func_rest(name, FuncKind::Normal, is_async, generator, start, decl == Some(false) && name.is_some())?;
        Ok(Rc::new(f))
    }

    fn open(&mut self, kind: FuncKind, is_async: bool, generator: bool) {
        let up = self.ctx.last();
        let arrow = kind == FuncKind::Arrow;
        let c = Ctx {
            strict: up.is_some_and(|c| c.strict),
            is_async,
            generator,
            arrow,
            no_await: arrow && up.is_some_and(|c| c.no_await),
            in_func: !arrow || up.is_some_and(|c| c.in_func),
            allow_super: if arrow { up.is_some_and(|c| c.allow_super) } else { kind != FuncKind::Normal },
            allow_super_call: if arrow { up.is_some_and(|c| c.allow_super_call) } else { kind == FuncKind::Derived },
            no_args: matches!(kind, FuncKind::Fields),
            ..Ctx::default()
        };
        self.ctx.push(c);
    }

    /// Bağlamı kapatır; içerideki adları dıştaki işleve bildirir.
    fn close(&mut self) -> Ctx {
        let mut c = self.ctx.pop().unwrap_or_default();
        c.inner.sort_unstable();
        c.inner.dedup();
        let up = self.cx();
        merge(&mut up.inner, &c.refs);
        merge(&mut up.inner, &c.inner);
        c
    }

    /// Parametre listesinden gövdenin sonuna
    fn func_rest(&mut self, name: Option<Atom>, kind: FuncKind, is_async: bool, generator: bool, start: usize, self_name: bool) -> Res<Func> {
        let line = self.line;
        self.open(kind, is_async, generator);
        self.cx().in_params = true;
        let no_in = core::mem::replace(&mut self.no_in, false);
        self.need(P::LParen)?;
        let mut params = Vec::new();
        let mut rest = None;
        while !self.is(P::RParen) {
            if self.eat(P::Dots)? {
                rest = Some(self.binding()?);
                break;
            }
            params.push(self.binding_elem()?);
            if !self.is(P::RParen) {
                self.need(P::Comma)?;
            }
        }
        self.need(P::RParen)?;
        match kind {
            FuncKind::Getter if !params.is_empty() || rest.is_some() => {
                return self.err("getter must have no parameters");
            }
            FuncKind::Setter if params.len() != 1 || rest.is_some() => {
                return self.err("setter must have exactly one parameter");
            }
            _ => {}
        }
        self.cx().in_params = false;
        let f = self.func_body(name, kind, is_async, generator, params, rest, start, self_name, line)?;
        self.no_in = no_in;
        Ok(f)
    }

    #[allow(clippy::too_many_arguments)]
    fn func_body(
        &mut self,
        name: Option<Atom>,
        kind: FuncKind,
        is_async: bool,
        generator: bool,
        params: Vec<Elem>,
        rest: Option<Target>,
        start: usize,
        self_name: bool,
        line: u32,
    ) -> Res<Func> {
        if !self.is(P::LBrace) {
            return self.unexpected();
        }
        self.advance()?;
        let body = self.body(Tok::P(P::RBrace))?;
        let strict = self.strict();
        let end = self.lex.pos;
        let simple = rest.is_none() && params.iter().all(|p| p.default.is_none() && matches!(p.target, Target::Ident(..)));
        if self.cx().directive && !simple {
            return self.err("\"use strict\" not allowed with non-simple parameters");
        }
        self.check_params(&params, &rest, name.filter(|_| kind == FuncKind::Normal), strict, !simple || kind != FuncKind::Normal, &body)?;
        let c = self.close();
        self.advance()?;
        Ok(Func {
            name,
            kind,
            is_async,
            generator,
            params,
            rest,
            body,
            strict,
            inner: c.inner,
            uses_args: c.uses_args,
            uses_this: c.uses_this,
            span: (start, end),
            self_name,
            line,
        })
    }

    fn check_params(&self, params: &[Elem], rest: &Option<Target>, name: Option<Atom>, strict: bool, unique: bool, body: &[Stmt]) -> Res<()> {
        let mut n = Vec::new();
        params.iter().for_each(|p| target_names(&p.target, &mut n));
        rest.iter().for_each(|r| target_names(r, &mut n));
        if strict && n.iter().chain(name.iter()).any(|&n| matches!(n, a::EVAL | a::ARGUMENTS) || strict_reserved(n)) {
            return self.err("invalid name in strict mode");
        }
        if strict || unique {
            let mut s = n.clone();
            s.sort_unstable();
            if s.windows(2).any(|w| w[0] == w[1]) {
                return self.err("duplicate parameter name");
            }
        }
        let mut lex = Vec::new();
        body.iter().for_each(|s| match s {
            Stmt::Decl(Decl::Let | Decl::Const, v, _) => v.iter().for_each(|(t, _)| target_names(t, &mut lex)),
            Stmt::Class(c) => lex.extend(c.name),
            _ => {}
        });
        if let Some(&x) = lex.iter().find(|x| n.contains(x)) {
            return self.err(format!("identifier '{}' has already been declared", self.names.get(x)));
        }
        if let Some(x) = redeclared(body, true) {
            return self.err(format!("identifier '{}' has already been declared", self.names.get(x)));
        }
        Ok(())
    }

    /// `=>` sözcüğünden sonrası; parametreler ifade olarak okunmuştu.
    fn arrow(&mut self, params: Vec<Elem>, rest: Option<Target>, is_async: bool, start: usize, refs: usize, line: u32) -> Res<Expr> {
        if self.nl {
            return self.unexpected();
        }
        // Parametrelerin öntanımlı değerlerinde anılan adlar artık içeridedir
        let all = &self.cx().refs;
        let moved = all[refs.min(all.len())..].to_vec();
        let uses_this = moved.contains(&a::THIS);
        self.open(FuncKind::Arrow, is_async, false);
        self.cx().refs = moved;
        self.cx().uses_this = uses_this;
        for p in &params {
            let mut n = Vec::new();
            target_names(&p.target, &mut n);
            for n in n {
                self.check_name(n, true)?;
            }
        }
        self.advance()?;
        if self.is(P::LBrace) {
            let no_in = core::mem::replace(&mut self.no_in, false);
            let f = self.func_body(None, FuncKind::Arrow, is_async, false, params, rest, start, false, line)?;
            self.no_in = no_in;
            return Ok(Expr::Func(Rc::new(f)));
        }
        let e = self.assign()?;
        let strict = self.strict();
        self.check_params(&params, &rest, None, strict, true, &[])?;
        let c = self.close();
        let body = Vec::from([Stmt::Return(Some(e))]);
        let end = self.prev_end;
        Ok(Expr::Func(Rc::new(Func {
            name: None,
            kind: FuncKind::Arrow,
            is_async,
            generator: false,
            params,
            rest,
            body,
            strict,
            inner: c.inner,
            uses_args: c.uses_args,
            uses_this: c.uses_this,
            span: (start, end),
            self_name: false,
            line,
        })))
    }

    // ───────────────────────────── Sınıflar ─────────────────────────────

    fn class(&mut self, need_name: bool) -> Res<Class> {
        self.nest(|p| p.class_in(need_name))
    }

    fn class_in(&mut self, need_name: bool) -> Res<Class> {
        let start = self.start;
        self.advance()?;
        let old = core::mem::replace(&mut self.cx().strict, true);
        let mut name = None;
        if matches!(self.tok, Tok::Ident(n, _) if n != a::EXTENDS) {
            name = Some(self.binding_name()?);
        } else if need_name {
            return self.unexpected();
        }
        // Sınıf içindeki adlar ayrı toplanır ki kendi adı yakalanmış mı bilinsin
        let refs = core::mem::take(&mut self.cx().refs);
        let inner = core::mem::take(&mut self.cx().inner);
        let parent = if self.eat_kw(a::EXTENDS)? { Some(self.lhs()?) } else { None };
        self.need(P::LBrace)?;
        self.privates.push(Vec::new());
        let mut ctor = None;
        let mut items = Vec::new();
        while !self.eat(P::RBrace)? {
            if self.eat(P::Semi)? {
                continue;
            }
            self.class_item(parent.is_some(), &mut ctor, &mut items)?;
        }
        let end = self.prev_end;
        // Bulunamayan özel adlar dıştaki sınıfa kalır
        let own = self.privates.pop().unwrap_or_default();
        let level = self.privates.len();
        let mut left = core::mem::take(&mut self.wanted_privates);
        left.retain(|(n, l)| *l != level + 1 || !own.iter().any(|(o, _)| o == n));
        for w in &mut left {
            w.1 = w.1.min(level);
        }
        if level == 0
            && let Some(&(n, _)) = left.first()
        {
            return self.err(format!("undeclared private name {}", self.names.get(n)));
        }
        self.wanted_privates = left;
        let c = self.cx();
        c.strict = old;
        let mine = core::mem::replace(&mut c.inner, inner);
        merge(&mut c.inner, &mine);
        let r = core::mem::replace(&mut c.refs, refs);
        r.iter().for_each(|&n| add(&mut c.refs, n));
        let mut mine_sorted = mine;
        mine_sorted.sort_unstable();
        mine_sorted.dedup();
        Ok(Class { name, parent, ctor, items, span: (start, end), inner: mine_sorted })
    }

    fn declare_private(&mut self, n: Atom, kind: u8) -> Res<()> {
        // 1 okuyucu, 2 yazıcı, 3 öteki; +4 durağan
        let list = self.privates.last_mut().expect("sınıf içinde");
        if let Some(o) = list.iter_mut().find(|o| o.0 == n) {
            if o.1 & 4 != kind & 4 || (o.1 & 3) + (kind & 3) != 3 || o.1 & 3 == 0 || kind & 3 == 3 || o.1 & 3 == 3 {
                return self.err("private name has already been declared");
            }
            o.1 |= kind;
            return Ok(());
        }
        list.push((n, kind));
        Ok(())
    }

    fn class_item(&mut self, derived: bool, ctor: &mut Option<Rc<Func>>, items: &mut Vec<ClassItem>) -> Res<()> {
        let mut start = self.start;
        // Bir değiştirici sözcük, ardından gelen imzaya göre üye adının kendisi olabilir
        let ends = |t: &Tok| matches!(t, Tok::P(P::LParen | P::Set | P::Semi | P::RBrace) | Tok::Eof);
        let mut is_static = false;
        if self.kw(a::STATIC) && !ends(&self.peek()?.0) {
            self.advance()?;
            is_static = true;
            start = self.start;
            if self.is(P::LBrace) {
                let line = self.line;
                self.open(FuncKind::Fields, false, false);
                self.cx().static_block = true;
                self.advance()?;
                let mut body = Vec::new();
                while !self.is(P::RBrace) {
                    body.push(self.item()?);
                }
                if let Some(n) = redeclared(&body, true) {
                    return self.err(format!("identifier '{}' has already been declared", self.names.get(n)));
                }
                let end = self.lex.pos;
                let c = self.close();
                self.advance()?;
                items.push(ClassItem::StaticBlock(Rc::new(Func {
                    name: None,
                    kind: FuncKind::Fields,
                    is_async: false,
                    generator: false,
                    params: Vec::new(),
                    rest: None,
                    body,
                    strict: true,
                    inner: c.inner,
                    uses_args: false,
                    uses_this: c.uses_this,
                    span: (start, end),
                    self_name: false,
                    line,
                })));
                return Ok(());
            }
        }
        let mut is_async = false;
        let mut kind = None;
        if self.kw(a::ASYNC) {
            let (t, nl) = self.peek()?;
            if !ends(&t) && !nl {
                self.advance()?;
                is_async = true;
            }
        } else if self.kw(a::GET) || self.kw(a::SET) {
            let (t, nl) = self.peek()?;
            if !ends(&t) && !(nl && matches!(t, Tok::P(P::Mul))) && !matches!(t, Tok::P(P::Mul)) {
                kind = Some(if self.kw(a::GET) { MemberKind::Get } else { MemberKind::Set });
                self.advance()?;
            }
        }
        let generator = self.eat(P::Mul)?;
        let plain = kind.is_none() && !is_async && !generator;
        let key = if let Tok::Private(n) = self.tok {
            if self.names.get(n).eq_str("#constructor") {
                return self.err("private name cannot be '#constructor'");
            }
            self.advance()?;
            PropKey::Private(n)
        } else {
            self.prop_key()?
        };
        let is_ctor = matches!(key, PropKey::Name(a::CONSTRUCTOR));
        let st = if is_static { 4 } else { 0 };
        if self.is(P::LParen) {
            if is_ctor && !is_static {
                if !plain || ctor.is_some() {
                    return self.err("invalid constructor");
                }
                let f = self.func_rest(Some(a::CONSTRUCTOR), if derived { FuncKind::Derived } else { FuncKind::Constructor }, false, false, start, false)?;
                *ctor = Some(Rc::new(f));
                return Ok(());
            }
            if is_static && matches!(key, PropKey::Name(a::PROTOTYPE)) {
                return self.err("static member cannot be named 'prototype'");
            }
            let kind = kind.unwrap_or(MemberKind::Method);
            if let PropKey::Private(n) = key {
                self.declare_private(
                    n,
                    st | match kind {
                        MemberKind::Get => 1,
                        MemberKind::Set => 2,
                        MemberKind::Method => 3,
                    },
                )?;
            }
            let fk = match kind {
                MemberKind::Method => FuncKind::Method,
                MemberKind::Get => FuncKind::Getter,
                MemberKind::Set => FuncKind::Setter,
            };
            let name = key_name(&key, self.names);
            let func = Rc::new(self.func_rest(name, fk, is_async, generator, start, false)?);
            items.push(ClassItem::Method { is_static, key, kind, func });
            return Ok(());
        }
        if !plain || is_ctor || is_static && matches!(key, PropKey::Name(a::PROTOTYPE)) {
            return self.unexpected();
        }
        if let PropKey::Private(n) = key {
            self.declare_private(n, st | 3)?;
        }
        let value = if self.is(P::Set) {
            let line = self.line;
            self.open(FuncKind::Fields, false, false);
            self.advance()?;
            let from = self.start;
            let e = self.assign_in()?;
            let e = match key_name(&key, self.names) {
                Some(n) => name_it(e, n),
                None => e,
            };
            let c = self.close();
            Some(Rc::new(Func {
                name: None,
                kind: FuncKind::Fields,
                is_async: false,
                generator: false,
                params: Vec::new(),
                rest: None,
                body: Vec::from([Stmt::Return(Some(e))]),
                strict: true,
                inner: c.inner,
                uses_args: false,
                uses_this: c.uses_this,
                span: (from, self.prev_end),
                self_name: false,
                line,
            }))
        } else {
            None
        };
        self.semi()?;
        items.push(ClassItem::Field { is_static, key, value });
        Ok(())
    }

    // ───────────────────────────── İfadeler ─────────────────────────────

    pub fn expr(&mut self) -> Res<Expr> {
        let c = self.cover;
        let e = self.expr_cover()?;
        self.check_cover(c)?;
        Ok(e)
    }

    fn check_cover(&mut self, before: u32) -> Res<()> {
        if self.cover != before {
            return self.err("invalid shorthand property initializer");
        }
        Ok(())
    }

    fn expr_cover(&mut self) -> Res<Expr> {
        let e = self.assign_cover()?;
        if !self.is(P::Comma) {
            return Ok(e);
        }
        let mut v = Vec::from([e]);
        while self.eat(P::Comma)? {
            v.push(self.assign_cover()?);
        }
        Ok(Expr::Seq(v))
    }

    fn assign(&mut self) -> Res<Expr> {
        let c = self.cover;
        let e = self.assign_cover()?;
        self.check_cover(c)?;
        Ok(e)
    }

    /// `in` işlecinin serbest olduğu yerde atama ifadesi
    fn assign_in(&mut self) -> Res<Expr> {
        let old = core::mem::replace(&mut self.no_in, false);
        let e = self.assign();
        self.no_in = old;
        e
    }

    fn assign_cover(&mut self) -> Res<Expr> {
        self.nest(|p| p.assign_raw())
    }

    fn assign_raw(&mut self) -> Res<Expr> {
        let line = self.line;
        let start = self.start;
        if self.kw(a::YIELD) && self.cx().generator {
            if self.cx().in_params {
                return self.err("yield is not allowed in parameters");
            }
            self.advance()?;
            if self.nl || matches!(self.tok, Tok::Eof | Tok::P(P::RParen | P::RBracket | P::RBrace | P::Comma | P::Semi | P::Colon)) || self.kw(a::IN) || self.kw(a::OF) {
                return Ok(Expr::Yield(None, false));
            }
            let star = self.eat(P::Mul)?;
            return Ok(Expr::Yield(Some(Box::new(self.assign()?)), star));
        }
        let refs = self.cx().refs.len();
        // x => …, async x => …
        if let Tok::Ident(n, esc) = self.tok {
            let (t, nl) = self.peek()?;
            if t == Tok::P(P::Arrow) && !nl && !reserved(n) {
                self.check_name(n, true)?;
                self.advance()?;
                return self.arrow(Vec::from([Elem { target: Target::Ident(n, line), default: None }]), None, false, start, refs, line);
            }
            if n == a::ASYNC && !esc && !nl {
                if let Tok::Ident(p, _) = t
                    && p != a::FUNCTION
                    && !reserved(p)
                {
                    self.advance()?;
                    if p == a::AWAIT {
                        return self.unexpected();
                    }
                    self.check_name(p, true)?;
                    self.advance()?;
                    if !self.is(P::Arrow) {
                        return self.unexpected();
                    }
                    return self.arrow(Vec::from([Elem { target: Target::Ident(p, line), default: None }]), None, true, start, refs, line);
                }
                if t == Tok::P(P::LParen) {
                    // async (…) => … ya da async(…) çağrısı
                    let saved = (self.lex.clone(), self.tok.clone(), self.start, self.line, self.nl, self.prev_end);
                    self.advance()?;
                    if self.skip_parens() && self.is(P::Arrow) && !self.nl {
                        (self.lex, self.tok, self.start, self.line, self.nl, self.prev_end) = saved;
                        self.advance()?;
                        // Parametrelerdeki `await` bu işlevindir
                        let was = core::mem::replace(&mut self.cx().is_async, false);
                        let no = core::mem::replace(&mut self.cx().no_await, true);
                        let r = self.paren_list();
                        self.cx().is_async = was;
                        self.cx().no_await = no;
                        let (params, rest) = r?;
                        return self.arrow(params, rest, true, start, refs, line);
                    }
                    (self.lex, self.tok, self.start, self.line, self.nl, self.prev_end) = saved;
                }
            }
        }
        if self.is(P::LParen) {
            // Ok işlevi mi: kapanan ayraçtan sonra `=>` var mı
            let saved = (self.lex.clone(), self.tok.clone(), self.start, self.line, self.nl, self.prev_end);
            let arrow = self.skip_parens() && self.is(P::Arrow) && !self.nl;
            (self.lex, self.tok, self.start, self.line, self.nl, self.prev_end) = saved;
            if arrow {
                let (params, rest) = self.paren_list()?;
                return self.arrow(params, rest, false, start, refs, line);
            }
        }
        let cover = self.cover;
        let left = self.cond()?;
        let Tok::P(p) = self.tok else { return Ok(left) };
        let op = match p {
            P::Set => AssignOp::Set,
            P::AddSet => AssignOp::Bin(Bin::Add),
            P::SubSet => AssignOp::Bin(Bin::Sub),
            P::MulSet => AssignOp::Bin(Bin::Mul),
            P::DivSet => AssignOp::Bin(Bin::Div),
            P::ModSet => AssignOp::Bin(Bin::Mod),
            P::ExpSet => AssignOp::Bin(Bin::Exp),
            P::ShlSet => AssignOp::Bin(Bin::Shl),
            P::ShrSet => AssignOp::Bin(Bin::Shr),
            P::UShrSet => AssignOp::Bin(Bin::UShr),
            P::AndSet => AssignOp::Bin(Bin::BitAnd),
            P::OrSet => AssignOp::Bin(Bin::BitOr),
            P::XorSet => AssignOp::Bin(Bin::BitXor),
            P::AndAndSet => AssignOp::Logic(Logic::And),
            P::OrOrSet => AssignOp::Logic(Logic::Or),
            P::NullishSet => AssignOp::Logic(Logic::Nullish),
            _ => return Ok(left),
        };
        let paren = matches!(left, Expr::Paren(_));
        let target = if op == AssignOp::Set {
            self.cover = cover;
            self.to_target(left, false)?
        } else {
            self.simple_target(left)?
        };
        self.advance()?;
        let value = self.assign()?;
        let value = match &target {
            Target::Ident(n, _) if !paren && !matches!(op, AssignOp::Bin(_)) => name_it(value, *n),
            _ => value,
        };
        Ok(Expr::Assign(op, Box::new(target), Box::new(value), line))
    }

    /// Dengeli ayraçları yalnızca sözcükleyerek atlar; sonra gelen sözcük
    /// `tok`ta kalır. Çözülemezse `false`.
    fn skip_parens(&mut self) -> bool {
        let mut stack: Vec<P> = Vec::new();
        // `}` şablon parçasını mı kapatıyor
        let mut templates: Vec<usize> = Vec::new();
        let mut before = Tok::Eof;
        loop {
            match &self.tok {
                Tok::Eof => return false,
                Tok::P(P::LParen) => stack.push(P::RParen),
                Tok::P(P::LBracket) => stack.push(P::RBracket),
                Tok::P(P::LBrace) => stack.push(P::RBrace),
                Tok::Template(_, _, false) => {
                    templates.push(stack.len());
                    stack.push(P::RBrace);
                }
                Tok::P(P::RBrace) if templates.last() == Some(&(stack.len().wrapping_sub(1))) => match self.lex.template() {
                    Ok(Tok::Template(c, r, true)) => {
                        templates.pop();
                        stack.pop();
                        self.tok = Tok::Template(c, r, true);
                    }
                    Ok(t) => self.tok = t,
                    Err(_) => return false,
                },
                Tok::P(p @ (P::RParen | P::RBracket | P::RBrace)) if stack.pop() != Some(*p) => {
                    return false;
                }
                Tok::P(P::Div | P::DivSet) => {
                    // Bölme mi düzenli ifade mi: önceki sözcüğe göre
                    let value = matches!(before, Tok::Num(_) | Tok::Str(..) | Tok::Private(_) | Tok::Template(_, _, true) | Tok::P(P::RParen | P::RBracket | P::RBrace))
                        || matches!(before, Tok::Ident(n, _) if !matches!(n, a::RETURN | a::TYPEOF | a::IN | a::OF | a::DELETE | a::VOID | a::NEW | a::INSTANCEOF | a::CASE | a::DO | a::ELSE));
                    if !value {
                        self.lex.pos = self.start + 1;
                        if self.lex.regex().is_err() {
                            return false;
                        }
                        self.tok = Tok::Num(0.0);
                    }
                }
                _ => {}
            }
            before = self.tok.clone();
            if self.advance().is_err() {
                return false;
            }
            if stack.is_empty() {
                return true;
            }
        }
    }

    /// Ok işlevinin ayraçlı parametreleri
    fn paren_list(&mut self) -> Res<(Vec<Elem>, Option<Target>)> {
        self.need(P::LParen)?;
        let old = core::mem::replace(&mut self.no_in, false);
        let within = core::mem::replace(&mut self.cx().in_params, true);
        let mut params = Vec::new();
        let mut rest = None;
        while !self.is(P::RParen) {
            if self.eat(P::Dots)? {
                rest = Some(self.binding()?);
                break;
            }
            params.push(self.binding_elem()?);
            if !self.is(P::RParen) {
                self.need(P::Comma)?;
            }
        }
        self.need(P::RParen)?;
        self.no_in = old;
        self.cx().in_params = within;
        Ok((params, rest))
    }

    /// Yalnızca ad ya da üye ifadesi
    fn simple_target(&mut self, e: Expr) -> Res<Target> {
        match e {
            Expr::Paren(e) => self.simple_target(*e),
            Expr::Ident(n, l) => {
                self.check_name(n, true)?;
                Ok(Target::Ident(n, l))
            }
            Expr::Member(..) | Expr::Index(..) | Expr::Private(..) | Expr::SuperMember(..) => Ok(Target::Expr(e)),
            _ => self.err("invalid assignment target"),
        }
    }

    /// İfadeyi yıkıcı atama desenine çevirir.
    fn to_target(&mut self, e: Expr, nested_paren: bool) -> Res<Target> {
        match e {
            Expr::Array(items) if !nested_paren => {
                let n = items.len();
                let mut v = Vec::new();
                let mut rest = None;
                for (i, it) in items.into_iter().enumerate() {
                    match it {
                        Arg::Hole => v.push(None),
                        Arg::Expr(e) => v.push(Some(self.to_elem(e)?)),
                        Arg::Spread(e) if i + 1 == n => rest = Some(Box::new(self.to_target(e, false)?)),
                        Arg::Spread(_) => return self.err("rest element must be last"),
                    }
                }
                Ok(Target::Array(v, rest))
            }
            Expr::Object(props) if !nested_paren => {
                let n = props.len();
                let mut v = Vec::new();
                let mut rest = None;
                for (i, p) in props.into_iter().enumerate() {
                    match p {
                        PropDef::KeyValue(k, e) => v.push((k, self.to_elem(e)?)),
                        PropDef::Short(n, d, l) => {
                            self.check_name(n, true)?;
                            v.push((PropKey::Name(n), Elem { target: Target::Ident(n, l), default: d.map(|d| name_it(d, n)) }));
                        }
                        PropDef::Spread(e) if i + 1 == n => rest = Some(Box::new(self.simple_target(e)?)),
                        _ => return self.err("invalid destructuring assignment"),
                    }
                }
                Ok(Target::Object(v, rest))
            }
            Expr::Paren(e) => self.to_target(*e, true),
            e => self.simple_target(e),
        }
    }

    fn to_elem(&mut self, e: Expr) -> Res<Elem> {
        if let Expr::Assign(AssignOp::Set, t, d, _) = e {
            return Ok(Elem { target: *t, default: Some(*d) });
        }
        Ok(Elem { target: self.to_target(e, false)?, default: None })
    }

    fn cond(&mut self) -> Res<Expr> {
        let c = self.binary(0)?;
        if !self.is(P::Quest) {
            return Ok(c);
        }
        self.advance()?;
        let x = self.assign_in()?;
        self.need(P::Colon)?;
        let y = self.assign()?;
        Ok(Expr::Cond(Box::new(c), Box::new(x), Box::new(y)))
    }

    fn binary(&mut self, min: u8) -> Res<Expr> {
        let mut left = if let Tok::Private(n) = self.tok {
            self.advance()?;
            if !self.kw(a::IN) || self.no_in || min > 7 {
                return self.unexpected();
            }
            self.advance()?;
            self.want_private(n)?;
            let r = self.binary(8)?;
            Expr::PrivateIn(n, Box::new(r))
        } else {
            self.unary()?
        };
        // `??`, `&&` ve `||` ayraçsız karıştırılamaz
        let mut mix = 0u8;
        loop {
            let line = self.line;
            enum K {
                B(Bin),
                L(Logic),
            }
            let (prec, k) = match &self.tok {
                Tok::P(p) => match p {
                    P::Nullish => (1, K::L(Logic::Nullish)),
                    P::OrOr => (1, K::L(Logic::Or)),
                    P::AndAnd => (2, K::L(Logic::And)),
                    P::Or => (3, K::B(Bin::BitOr)),
                    P::Xor => (4, K::B(Bin::BitXor)),
                    P::And => (5, K::B(Bin::BitAnd)),
                    P::Eq => (6, K::B(Bin::Eq)),
                    P::Ne => (6, K::B(Bin::Ne)),
                    P::SEq => (6, K::B(Bin::SEq)),
                    P::SNe => (6, K::B(Bin::SNe)),
                    P::Lt => (7, K::B(Bin::Lt)),
                    P::Le => (7, K::B(Bin::Le)),
                    P::Gt => (7, K::B(Bin::Gt)),
                    P::Ge => (7, K::B(Bin::Ge)),
                    P::Shl => (8, K::B(Bin::Shl)),
                    P::Shr => (8, K::B(Bin::Shr)),
                    P::UShr => (8, K::B(Bin::UShr)),
                    P::Add => (9, K::B(Bin::Add)),
                    P::Sub => (9, K::B(Bin::Sub)),
                    P::Mul => (10, K::B(Bin::Mul)),
                    P::Div => (10, K::B(Bin::Div)),
                    P::Mod => (10, K::B(Bin::Mod)),
                    P::Exp => (11, K::B(Bin::Exp)),
                    _ => return Ok(left),
                },
                Tok::Ident(a::IN, false) if !self.no_in => (7, K::B(Bin::In)),
                Tok::Ident(a::INSTANCEOF, false) => (7, K::B(Bin::InstanceOf)),
                _ => return Ok(left),
            };
            if prec <= min {
                return Ok(left);
            }
            if prec == 11 && matches!(left, Expr::Unary(..) | Expr::Await(..)) {
                return self.err("unary operator before '**' must be parenthesized");
            }
            self.advance()?;
            let right = self.nest(|p| p.binary(if prec == 11 { 10 } else { prec }))?;
            left = match k {
                K::B(b) => Expr::Binary(b, Box::new(left), Box::new(right), line),
                K::L(l) => {
                    let bit = if l == Logic::Nullish { 1 } else { 2 };
                    let and = |e: &Expr| matches!(e, Expr::Logic(Logic::And, ..));
                    if mix | bit == 3 || l == Logic::Nullish && (and(&left) || and(&right)) {
                        return self.err("cannot mix '??' with '&&' or '||' without parentheses");
                    }
                    if prec == 1 {
                        mix |= bit;
                    }
                    Expr::Logic(l, Box::new(left), Box::new(right))
                }
            };
        }
    }

    fn unary(&mut self) -> Res<Expr> {
        self.nest(|p| p.unary_in())
    }

    fn unary_in(&mut self) -> Res<Expr> {
        let line = self.line;
        let is_async = self.cx().is_async;
        let op = match self.tok {
            Tok::P(P::Not) => Un::Not,
            Tok::P(P::Sub) => Un::Neg,
            Tok::P(P::Add) => Un::Plus,
            Tok::P(P::BitNot) => Un::BitNot,
            Tok::Ident(a::TYPEOF, false) => Un::Typeof,
            Tok::Ident(a::VOID, false) => Un::Void,
            Tok::Ident(a::DELETE, false) => Un::Delete,
            Tok::P(P::Inc | P::Dec) => {
                let inc = self.is(P::Inc);
                self.advance()?;
                let e = self.unary()?;
                let e = self.update_target(e)?;
                return Ok(Expr::Update(inc, true, Box::new(e), line));
            }
            Tok::Ident(a::AWAIT, false) if is_async => {
                if self.cx().in_params {
                    return self.err("await is not allowed in parameters");
                }
                self.advance()?;
                let e = self.unary()?;
                return Ok(Expr::Await(Box::new(e), line));
            }
            _ => {
                let e = self.lhs()?;
                if !self.nl && matches!(self.tok, Tok::P(P::Inc | P::Dec)) {
                    let inc = self.is(P::Inc);
                    let e = self.update_target(e)?;
                    self.advance()?;
                    return Ok(Expr::Update(inc, false, Box::new(e), line));
                }
                return Ok(e);
            }
        };
        self.advance()?;
        let e = self.unary()?;
        if op == Un::Delete {
            let bad = match strip(&e) {
                Expr::Ident(..) => self.strict(),
                Expr::Private(..) => true,
                Expr::Chain(c) => matches!(**c, Expr::Private(..)),
                _ => false,
            };
            if bad {
                return self.err("cannot delete this expression");
            }
        }
        if op == Un::Neg
            && let Expr::Num(x) = e
        {
            return Ok(Expr::Num(-x))
                .map(|e| Expr::Paren(Box::new(e)))
                .and_then(|e| if self.is(P::Exp) { self.err("unary operator before '**' must be parenthesized") } else { Ok(e) });
        }
        Ok(Expr::Unary(op, Box::new(e)))
    }

    fn update_target(&mut self, e: Expr) -> Res<Expr> {
        Ok(match self.simple_target(e)? {
            Target::Ident(n, l) => Expr::Ident(n, l),
            Target::Expr(e) => e,
            _ => return self.err("invalid target"),
        })
    }

    fn want_private(&mut self, n: Atom) -> Res<()> {
        let level = self.privates.len();
        if level == 0 {
            return self.err(format!("undeclared private name {}", self.names.get(n)));
        }
        self.wanted_privates.push((n, level));
        add(&mut self.cx().refs, n);
        Ok(())
    }

    fn args(&mut self) -> Res<Vec<Arg>> {
        self.need(P::LParen)?;
        let old = core::mem::replace(&mut self.no_in, false);
        let mut v = Vec::new();
        while !self.is(P::RParen) {
            v.push(if self.eat(P::Dots)? { Arg::Spread(self.assign()?) } else { Arg::Expr(self.assign()?) });
            if !self.is(P::RParen) {
                self.need(P::Comma)?;
            }
        }
        self.no_in = old;
        self.advance()?;
        Ok(v)
    }

    /// Sol yan ifadesi: üye erişimi, çağrı, `new`, isteğe bağlı zincir
    fn lhs(&mut self) -> Res<Expr> {
        let line = self.line;
        let mut e = match self.tok {
            Tok::Ident(a::NEW, false) => self.new_expr()?,
            Tok::Ident(a::SUPER, false) => {
                self.advance()?;
                match self.tok {
                    Tok::P(P::LParen) => {
                        if !self.cx().allow_super_call {
                            return self.err("'super' call is not allowed here");
                        }
                        self.refer_this();
                        for c in self.ctx.iter_mut().rev() {
                            add(&mut c.refs, a::NEW_TARGET);
                            add(&mut c.refs, a::SELF);
                            if !c.arrow {
                                break;
                            }
                        }
                        Expr::SuperCall(self.args()?, line)
                    }
                    Tok::P(P::Dot | P::LBracket) => self.super_member(line)?,
                    _ => return self.unexpected(),
                }
            }
            Tok::Ident(a::IMPORT, false) => {
                self.advance()?;
                if self.eat(P::Dot)? {
                    if !self.module || !self.kw(a::META) {
                        return self.unexpected();
                    }
                    self.advance()?;
                    Expr::ImportMeta
                } else {
                    self.need(P::LParen)?;
                    let e = self.assign_in()?;
                    if self.eat(P::Comma)? && !self.is(P::RParen) {
                        self.assign_in()?;
                        self.eat(P::Comma)?;
                    }
                    self.need(P::RParen)?;
                    Expr::Import(Box::new(e), line)
                }
            }
            _ => self.primary()?,
        };
        let mut chain = false;
        loop {
            let line = self.line;
            match self.tok {
                Tok::P(P::Dot) => {
                    self.advance()?;
                    e = self.member(e, line)?;
                }
                Tok::P(P::Opt) => {
                    self.advance()?;
                    chain = true;
                    e = Expr::Optional(Box::new(e));
                    match self.tok {
                        Tok::P(P::LParen) => e = Expr::Call(Box::new(e), self.args()?, line),
                        Tok::P(P::LBracket) => {}
                        Tok::Template(..) => return self.unexpected(),
                        _ => e = self.member(e, line)?,
                    }
                    if self.is(P::LBracket) && matches!(e, Expr::Optional(_)) {
                        e = self.index(e, line)?;
                    }
                }
                Tok::P(P::LBracket) => e = self.index(e, line)?,
                Tok::P(P::LParen) => e = Expr::Call(Box::new(e), self.args()?, line),
                Tok::Template(..) => {
                    if chain {
                        return self.unexpected();
                    }
                    e = self.tagged(e, line)?;
                }
                _ => break,
            }
            if self.depth > MAX_DEPTH {
                return self.err("program is nested too deeply");
            }
        }
        Ok(if chain { Expr::Chain(Box::new(e)) } else { e })
    }

    fn index(&mut self, e: Expr, line: u32) -> Res<Expr> {
        self.need(P::LBracket)?;
        let old = core::mem::replace(&mut self.no_in, false);
        let i = self.expr()?;
        self.no_in = old;
        self.need(P::RBracket)?;
        Ok(match i {
            // Sabit ad doğrudan üye erişimidir
            Expr::Str(s) if s.index().is_none() => Expr::Member(Box::new(e), self.names.add(&s), line),
            i => Expr::Index(Box::new(e), Box::new(i), line),
        })
    }

    /// Noktadan sonraki ad
    fn member(&mut self, e: Expr, line: u32) -> Res<Expr> {
        match self.tok {
            Tok::Ident(n, _) => {
                self.advance()?;
                Ok(Expr::Member(Box::new(e), n, line))
            }
            Tok::Private(n) => {
                self.want_private(n)?;
                self.advance()?;
                Ok(Expr::Private(Box::new(e), n, line))
            }
            _ => self.unexpected(),
        }
    }

    fn super_member(&mut self, line: u32) -> Res<Expr> {
        if !self.cx().allow_super {
            return self.err("'super' is not allowed here");
        }
        self.refer_this();
        for c in self.ctx.iter_mut().rev() {
            add(&mut c.refs, a::HOME);
            if !c.arrow {
                break;
            }
        }
        let key = if self.eat(P::Dot)? {
            let Tok::Ident(n, _) = self.tok else {
                return self.unexpected();
            };
            self.advance()?;
            Expr::Str(self.names.get(n).clone())
        } else {
            self.need(P::LBracket)?;
            let i = self.expr()?;
            self.need(P::RBracket)?;
            i
        };
        Ok(Expr::SuperMember(Box::new(key), line))
    }

    fn new_expr(&mut self) -> Res<Expr> {
        let line = self.line;
        self.advance()?;
        if self.eat(P::Dot)? {
            if !self.kw(a::TARGET) || !self.cx().in_func {
                return self.unexpected();
            }
            self.advance()?;
            for c in self.ctx.iter_mut().rev() {
                add(&mut c.refs, a::NEW_TARGET);
                if !c.arrow {
                    break;
                }
            }
            return Ok(Expr::NewTarget);
        }
        let mut e = match self.tok {
            Tok::Ident(a::NEW, false) => self.nest(|p| p.new_expr())?,
            Tok::Ident(a::IMPORT, false) => return self.unexpected(),
            Tok::Ident(a::SUPER, false) => {
                self.advance()?;
                self.super_member(line)?
            }
            _ => self.primary()?,
        };
        loop {
            let line = self.line;
            match self.tok {
                Tok::P(P::Dot) => {
                    self.advance()?;
                    e = self.member(e, line)?;
                }
                Tok::P(P::LBracket) => e = self.index(e, line)?,
                Tok::Template(..) => e = self.tagged(e, line)?,
                Tok::P(P::Opt) => return self.unexpected(),
                _ => break,
            }
        }
        let args = if self.is(P::LParen) { self.args()? } else { Vec::new() };
        Ok(Expr::New(Box::new(e), args, line))
    }

    #[allow(clippy::type_complexity)]
    fn template_parts(&mut self) -> Res<(Vec<(Option<JsStr>, JsStr)>, Vec<Expr>)> {
        let mut parts = Vec::new();
        let mut exprs = Vec::new();
        let old = core::mem::replace(&mut self.no_in, false);
        loop {
            let Tok::Template(c, r, tail) = self.tok.clone() else {
                return self.unexpected();
            };
            parts.push((c, r));
            if tail {
                self.no_in = old;
                self.advance()?;
                return Ok((parts, exprs));
            }
            self.advance()?;
            exprs.push(self.expr()?);
            if !self.is(P::RBrace) {
                return self.unexpected();
            }
            self.tok = self.lex.template().map_err(|message| SyntaxError { message, line: self.lex.line })?;
        }
    }

    fn tagged(&mut self, e: Expr, line: u32) -> Res<Expr> {
        let (p, x) = self.template_parts()?;
        Ok(Expr::Tagged(Box::new(e), p, x, line))
    }

    fn primary(&mut self) -> Res<Expr> {
        let line = self.line;
        let start = self.start;
        match &self.tok {
            Tok::Num(x) => {
                let e = Expr::Num(*x);
                self.advance()?;
                Ok(e)
            }
            Tok::BigInt => {
                self.advance()?;
                Ok(Expr::BigInt)
            }
            Tok::Str(s, octal) => {
                if *octal && self.strict() {
                    return self.err("octal escapes are not allowed in strict mode");
                }
                let e = Expr::Str(s.clone());
                self.advance()?;
                Ok(e)
            }
            Tok::Template(..) => {
                let (p, x) = self.template_parts()?;
                let mut parts = Vec::new();
                for (c, _) in p {
                    let Some(c) = c else {
                        return self.err("invalid escape in template");
                    };
                    parts.push(c);
                }
                Ok(Expr::Template(parts, x))
            }
            Tok::P(P::LParen) => {
                self.advance()?;
                let old = core::mem::replace(&mut self.no_in, false);
                let e = self.expr()?;
                self.no_in = old;
                self.need(P::RParen)?;
                Ok(Expr::Paren(Box::new(e)))
            }
            Tok::P(P::LBracket) => {
                self.advance()?;
                let old = core::mem::replace(&mut self.no_in, false);
                let mut v = Vec::new();
                while !self.is(P::RBracket) {
                    if self.eat(P::Comma)? {
                        v.push(Arg::Hole);
                        continue;
                    }
                    let spread = self.eat(P::Dots)?;
                    let e = self.assign_cover()?;
                    v.push(if spread { Arg::Spread(e) } else { Arg::Expr(e) });
                    if !self.is(P::RBracket) {
                        self.need(P::Comma)?;
                        if let Some(Arg::Spread(e)) = v.last_mut().filter(|_| self.is(P::RBracket)) {
                            // `[...a,]` dizi olarak geçerli, desen olarak değil:
                            // tek öğeli sıra ifadesi atama hedefi olamaz
                            *e = Expr::Seq(Vec::from([core::mem::replace(e, Expr::Undefined)]));
                        }
                    }
                }
                self.no_in = old;
                self.advance()?;
                Ok(Expr::Array(v))
            }
            Tok::P(P::LBrace) => self.object(),
            Tok::P(P::Div | P::DivSet) => {
                self.lex.pos = self.start + 1;
                let (b, f) = self.lex.regex().map_err(|message| SyntaxError { message, line })?;
                if let Err(m) = crate::regexp::Regex::new(&b, &f) {
                    return self.err(format!("invalid regular expression: {m}"));
                }
                self.advance()?;
                Ok(Expr::Regex(b, f))
            }
            Tok::Ident(n, esc) => {
                let (n, esc) = (*n, *esc);
                if !esc {
                    match n {
                        a::THIS => {
                            self.refer_this();
                            self.advance()?;
                            return Ok(Expr::This);
                        }
                        a::NULL | a::TRUE | a::FALSE => {
                            self.advance()?;
                            return Ok(match n {
                                a::NULL => Expr::Null,
                                n => Expr::Bool(n == a::TRUE),
                            });
                        }
                        a::FUNCTION => {
                            return Ok(Expr::Func(self.nest(|p| p.function(false, false, start))?));
                        }
                        a::CLASS => return Ok(Expr::Class(Box::new(self.class(false)?))),
                        a::ASYNC => {
                            if let (Tok::Ident(a::FUNCTION, false), false) = self.peek()? {
                                self.advance()?;
                                return Ok(Expr::Func(self.nest(|p| p.function(true, false, start))?));
                            }
                        }
                        _ => {}
                    }
                }
                self.check_name(n, false)?;
                self.refer(n)?;
                self.advance()?;
                Ok(Expr::Ident(n, line))
            }
            _ => self.unexpected(),
        }
    }

    fn prop_key(&mut self) -> Res<PropKey> {
        let k = match &self.tok {
            Tok::Ident(n, _) => PropKey::Name(*n),
            Tok::Str(s, _) => match s.index() {
                Some(i) => PropKey::Num(i as f64),
                None => PropKey::Name(self.names.add(&s.clone())),
            },
            Tok::Num(x) => PropKey::Num(*x),
            Tok::P(P::LBracket) => {
                self.advance()?;
                let e = self.assign_in()?;
                self.need(P::RBracket)?;
                return Ok(PropKey::Computed(e));
            }
            _ => return self.unexpected(),
        };
        self.advance()?;
        Ok(k)
    }

    fn object(&mut self) -> Res<Expr> {
        self.need(P::LBrace)?;
        let old = core::mem::replace(&mut self.no_in, false);
        let mut v = Vec::new();
        let mut proto = false;
        while !self.is(P::RBrace) {
            let p = self.nest(|p| p.property(&mut proto))?;
            v.push(p);
            if !self.is(P::RBrace) {
                self.need(P::Comma)?;
            }
        }
        self.no_in = old;
        self.advance()?;
        Ok(Expr::Object(v))
    }

    fn property(&mut self, proto: &mut bool) -> Res<PropDef> {
        let line = self.line;
        let start = self.start;
        if self.eat(P::Dots)? {
            let e = self.assign_cover()?;
            return Ok(PropDef::Spread(if self.is(P::Comma) { Expr::Seq(Vec::from([e])) } else { e }));
        }
        let ends = |t: &Tok| matches!(t, Tok::P(P::LParen | P::Colon | P::Comma | P::RBrace | P::Set));
        let mut is_async = false;
        let mut kind = None;
        if self.kw(a::ASYNC) {
            let (t, nl) = self.peek()?;
            if !ends(&t) && !nl {
                self.advance()?;
                is_async = true;
            }
        } else if self.kw(a::GET) || self.kw(a::SET) {
            let (t, _) = self.peek()?;
            if !ends(&t) {
                kind = Some(self.kw(a::GET));
                self.advance()?;
            }
        }
        let generator = self.eat(P::Mul)?;
        if generator && kind.is_some() {
            return self.unexpected();
        }
        let ident = if let Tok::Ident(n, _) = self.tok { Some(n) } else { None };
        let key = self.prop_key()?;
        if let Some(get) = kind {
            let name = key_name(&key, self.names);
            let f = Rc::new(self.func_rest(name, if get { FuncKind::Getter } else { FuncKind::Setter }, false, false, start, false)?);
            return Ok(if get { PropDef::Get(key, f) } else { PropDef::Set(key, f) });
        }
        if self.is(P::LParen) {
            let name = key_name(&key, self.names);
            let f = Rc::new(self.func_rest(name, FuncKind::Method, is_async, generator, start, false)?);
            return Ok(PropDef::Method(key, f));
        }
        if is_async || generator {
            return self.unexpected();
        }
        if self.eat(P::Colon)? {
            let is_proto = matches!(key, PropKey::Name(a::PROTO));
            if is_proto && core::mem::replace(proto, true) {
                return self.err("duplicate __proto__");
            }
            let e = self.assign_cover()?;
            let e = match key_name(&key, self.names) {
                Some(n) if !is_proto => name_it(e, n),
                _ => e,
            };
            return Ok(PropDef::KeyValue(key, e));
        }
        let Some(n) = ident else {
            return self.unexpected();
        };
        self.check_name(n, false)?;
        self.refer(n)?;
        if self.is(P::Set) {
            self.advance()?;
            let d = self.assign_in()?;
            self.cover += 1;
            return Ok(PropDef::Short(n, Some(d), line));
        }
        Ok(PropDef::Short(n, None, line))
    }
}

fn key_name(k: &PropKey, names: &mut Names) -> Option<Atom> {
    match k {
        PropKey::Name(n) | PropKey::Private(n) => Some(*n),
        PropKey::Num(x) => Some(names.str(&crate::num::to_string(*x))),
        PropKey::Computed(_) => None,
    }
}

/// Adsız işlev ya da sınıf ifadesine ad verir.
pub fn name_it(e: Expr, n: Atom) -> Expr {
    match e {
        Expr::Func(f) if f.name.is_none() => match Rc::into_inner(f) {
            Some(mut f) => {
                f.name = Some(n);
                Expr::Func(Rc::new(f))
            }
            None => Expr::Undefined,
        },
        Expr::Class(c) if c.name.is_none() && !c.items.iter().any(|i| matches!(i, ClassItem::Method { is_static: true, key: PropKey::Name(a::NAME), .. })) => Expr::Tagless(n, c),
        Expr::Paren(e) => Expr::Paren(Box::new(name_it(*e, n))),
        e => e,
    }
}

// ───────────────────────────── Bildirilen adlar ─────────────────────────────

pub fn target_names(t: &Target, out: &mut Vec<Atom>) {
    match t {
        Target::Ident(n, _) => out.push(*n),
        Target::Expr(_) => {}
        Target::Array(v, r) => {
            v.iter().flatten().for_each(|e| target_names(&e.target, out));
            r.iter().for_each(|r| target_names(r, out));
        }
        Target::Object(v, r) => {
            v.iter().for_each(|(_, e)| target_names(&e.target, out));
            r.iter().for_each(|r| target_names(r, out));
        }
    }
}

/// Deyim listesinin kendi kapsamına bildirdiği adlar (let, const, class, işlev)
pub fn lexical_names(body: &[Stmt], out: &mut Vec<Atom>) {
    for s in body {
        match unlabel(s) {
            Stmt::Decl(Decl::Let | Decl::Const, v, _) => v.iter().for_each(|(t, _)| target_names(t, out)),
            Stmt::Class(c) => out.extend(c.name),
            Stmt::Func(f) => out.extend(f.name),
            _ => {}
        }
    }
}

pub fn unlabel(s: &Stmt) -> &Stmt {
    match s {
        Stmt::Label(_, s) => unlabel(s),
        s => s,
    }
}

/// `var` ile bildirilenler (iç bloklar dahil, işlevler hariç)
pub fn var_names(s: &Stmt, out: &mut Vec<Atom>) {
    let mut all = |v: &[Stmt]| v.iter().for_each(|s| var_names(s, out));
    match s {
        Stmt::Decl(Decl::Var, v, _) => v.iter().for_each(|(t, _)| target_names(t, out)),
        Stmt::If(_, x, y) => {
            var_names(x, out);
            y.iter().for_each(|y| var_names(y, out));
        }
        Stmt::For(i, _, _, b) => {
            if let ForInit::Decl(Decl::Var, v) = i {
                v.iter().for_each(|(t, _)| target_names(t, out));
            }
            var_names(b, out);
        }
        Stmt::ForIn(_, h, _, b, _) => {
            if let ForHead::Decl(Decl::Var, t) = h {
                target_names(t, out);
            }
            var_names(b, out);
        }
        Stmt::With(_, _, b) | Stmt::While(_, b) | Stmt::DoWhile(b, _) | Stmt::Label(_, b) => var_names(b, out),
        Stmt::Block(v) => all(v),
        Stmt::Try(b, c, f) => {
            all(b);
            c.iter().for_each(|c| all(&c.1));
            f.iter().for_each(|f| all(f));
        }
        Stmt::Switch(_, c) => c.iter().for_each(|c| all(&c.1)),
        _ => {}
    }
}

fn clash(lex: &[Atom], vars: &[Atom]) -> Option<Atom> {
    let mut l = lex.to_vec();
    l.sort_unstable();
    if let Some(w) = l.windows(2).find(|w| w[0] == w[1]) {
        return Some(w[0]);
    }
    vars.iter().copied().find(|v| l.binary_search(v).is_ok())
}

/// Aynı kapsamda iki kez bildirilen ad. İşlev gövdesinde işlevler `var` gibidir.
fn redeclared(body: &[Stmt], func: bool) -> Option<Atom> {
    let plain = |f: &Func| !f.strict && !f.is_async && !f.generator;
    let mut lex = Vec::new();
    let mut vars = Vec::new();
    for s in body {
        match unlabel(s) {
            Stmt::Func(f) if func => vars.extend(f.name),
            // Blok içinde aynı adlı işlevler gevşek kipte olabilir
            Stmt::Func(f)
                if plain(f)
                    && f.name.is_some_and(|n| lex.contains(&n))
                    && body.iter().all(|s| !matches!(unlabel(s), Stmt::Func(g) if g.name == f.name && !plain(g)))
                    && body.iter().filter(|s| matches!(unlabel(s), Stmt::Func(g) if g.name == f.name)).count() > 1 => {}
            _ => lexical_names(core::slice::from_ref(s), &mut lex),
        }
        var_names(s, &mut vars);
    }
    clash(&lex, &vars)
}

fn top_names(body: &[Stmt], out: &mut Vec<Atom>) {
    lexical_names(body, out);
    body.iter().for_each(|s| var_names(s, out));
}
