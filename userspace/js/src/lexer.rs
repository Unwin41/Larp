//! Sözcükleyici ve ad tablosu.

use alloc::string::String;
use alloc::vec::Vec;

use crate::ast::Atom;
use crate::str::JsStr;

macro_rules! names {
    ($($id:ident $s:literal)*) => {
        /// Önceden bilinen adlar
        pub mod a {
            #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
            #[repr(u32)]
            enum N { $($id),* }
            $(pub const $id: u32 = N::$id as u32;)*
        }
        const KNOWN: &[&str] = &[$($s),*];
    };
}

names! {
    EMPTY ""
    // Ayrılmış sözcükler (BREAK..=WITH)
    BREAK "break" CASE "case" CATCH "catch" CLASS "class" CONST "const" CONTINUE "continue" DEBUGGER "debugger" DEFAULT "default"
    DELETE "delete" DO "do" ELSE "else" ENUM "enum" EXPORT "export" EXTENDS "extends" FALSE "false" FINALLY "finally" FOR "for"
    FUNCTION "function" IF "if" IMPORT "import" IN "in" INSTANCEOF "instanceof" NEW "new" NULL "null" RETURN "return" SUPER "super"
    SWITCH "switch" THIS "this" THROW "throw" TRUE "true" TRY "try" TYPEOF "typeof" VAR "var" VOID "void" WHILE "while" WITH "with"
    // Yalnızca katı kipte ayrılmışlar (IMPLEMENTS..=YIELD)
    IMPLEMENTS "implements" INTERFACE "interface" LET "let" PACKAGE "package" PRIVATE "private" PROTECTED "protected" PUBLIC "public"
    STATIC "static" YIELD "yield"
    AWAIT "await" ASYNC "async" OF "of" GET "get" SET "set" AS "as" FROM "from" META "meta" TARGET "target" EVAL "eval"
    ARGUMENTS "arguments" USE_STRICT "use strict"
    // Derleyicinin sözde değişkenleri
    NEW_TARGET "%newtarget" HOME "%home" SELF "%self"
    // Yerleşik özellik adları
    CONSTRUCTOR "constructor" PROTOTYPE "prototype" PROTO "__proto__" LENGTH "length" NAME "name" MESSAGE "message" STACK "stack"
    CAUSE "cause" ERRORS "errors" VALUE "value" DONE "done" NEXT "next" THROW_ "throw" RETURN_ "return" INDEX "index" INPUT "input"
    GROUPS "groups" INDICES "indices" LAST_INDEX "lastIndex" SOURCE "source" FLAGS "flags" RAW "raw" TO_STRING "toString" VALUE_OF "valueOf" TO_JSON "toJSON"
    THEN "then" WRITABLE "writable" ENUMERABLE "enumerable" CONFIGURABLE "configurable" UNDEFINED "undefined" CALLEE "callee"
    ANONYMOUS "anonymous" STAR "*" EXEC "exec" RESOLVE "resolve" FILE_NAME "fileName" LINE_NUMBER "lineNumber" JOIN "join" ADD "add" HAS "has" KEYS "keys" SIZE "size"
    DEFAULT_STAR "*default*" PROXY "proxy" REVOKE "revoke" APPLY "apply" CONSTRUCT "construct" DEFINE_PROPERTY "defineProperty" DELETE_PROPERTY "deleteProperty"
    GET_OWN_PROPERTY_DESCRIPTOR "getOwnPropertyDescriptor" GET_PROTOTYPE_OF "getPrototypeOf" SET_PROTOTYPE_OF "setPrototypeOf"
    IS_EXTENSIBLE "isExtensible" PREVENT_EXTENSIONS "preventExtensions" OWN_KEYS "ownKeys" GLOBAL_THIS "globalThis" CALLER "caller"
}

pub fn reserved(n: Atom) -> bool {
    (a::BREAK..=a::WITH).contains(&n)
}

pub fn strict_reserved(n: Atom) -> bool {
    (a::IMPLEMENTS..=a::YIELD).contains(&n)
}

/// Ad tablosu: her ayrı metne bir numara verir.
pub struct Names {
    list: Vec<JsStr>,
    table: Vec<u32>,
}

impl Default for Names {
    fn default() -> Names {
        let mut n = Names { list: Vec::new(), table: alloc::vec![0; 1024] };
        // "throw" ve "return" iki kez yazılıdır: ilk numara geçerlidir.
        for (i, s) in KNOWN.iter().enumerate() {
            let s = JsStr::new(s);
            if n.find(&s).is_none() {
                n.insert(s, i as u32);
            } else {
                n.list.push(s);
            }
        }
        n
    }
}

impl Names {
    fn slot(&self, s: &JsStr) -> Result<u32, usize> {
        let mask = self.table.len() - 1;
        let mut i = s.hash() as usize & mask;
        loop {
            match self.table[i] {
                0 => return Err(i),
                n if self.list[n as usize - 1] == *s => return Ok(n - 1),
                _ => i = (i + 1) & mask,
            }
        }
    }

    fn find(&self, s: &JsStr) -> Option<u32> {
        self.slot(s).ok()
    }

    fn insert(&mut self, s: JsStr, n: u32) {
        if (self.list.len() + 1) * 2 > self.table.len() {
            let len = self.table.len() * 2;
            self.table = alloc::vec![0; len];
            for i in 0..self.list.len() {
                if let Err(at) = self.slot(&self.list[i]) {
                    self.table[at] = i as u32 + 1;
                }
            }
        }
        if let Err(at) = self.slot(&s) {
            self.table[at] = n + 1;
        }
        self.list.push(s);
    }

    pub fn add(&mut self, s: &JsStr) -> Atom {
        if let Some(a) = s.atom() {
            return a;
        }
        match self.slot(s) {
            Ok(n) => {
                s.set_atom(n);
                n
            }
            Err(_) => {
                let n = self.list.len() as u32;
                s.set_atom(n);
                self.insert(s.clone(), n);
                n
            }
        }
    }

    pub fn str(&mut self, s: &str) -> Atom {
        self.add(&JsStr::new(s))
    }

    pub fn get(&self, a: Atom) -> &JsStr {
        &self.list[a as usize]
    }
}

macro_rules! puncts {
    ($($id:ident $s:literal)*) => {
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub enum P { $($id),* }
        // Uzun olanlar önce denenir
        const PUNCTS: &[(&str, P)] = &[$(($s, P::$id)),*];
        impl P {
            pub fn text(self) -> &'static str {
                PUNCTS[self as usize].0
            }
        }
    };
}

puncts! {
    UShrSet ">>>="
    Dots "..." SEq "===" SNe "!==" UShr ">>>" ExpSet "**=" ShlSet "<<=" ShrSet ">>=" AndAndSet "&&=" OrOrSet "||=" NullishSet "??="
    Arrow "=>" Eq "==" Ne "!=" Le "<=" Ge ">=" AndAnd "&&" OrOr "||" Nullish "??" Opt "?." Inc "++" Dec "--" AddSet "+=" SubSet "-="
    MulSet "*=" DivSet "/=" ModSet "%=" AndSet "&=" OrSet "|=" XorSet "^=" Shl "<<" Shr ">>" Exp "**"
    LBrace "{" RBrace "}" LParen "(" RParen ")" LBracket "[" RBracket "]" Dot "." Semi ";" Comma "," Lt "<" Gt ">" Add "+" Sub "-"
    Mul "*" Div "/" Mod "%" And "&" Or "|" Xor "^" Not "!" BitNot "~" Quest "?" Colon ":" Set "="
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Eof,
    /// (ad, kaçış içeriyor mu)
    Ident(Atom, bool),
    Private(Atom),
    P(P),
    Num(f64),
    BigInt,
    /// (değer, eski sekizli kaçış var mı)
    Str(JsStr, bool),
    /// (pişmiş, ham, son parça mı)
    Template(Option<JsStr>, JsStr, bool),
}

#[derive(Clone)]
pub struct Lexer<'a> {
    pub src: &'a str,
    pub pos: usize,
    pub line: u32,
    /// Son sözcükten önce satır sonu var mıydı
    pub newline: bool,
    /// Eski biçimli sekizli sayı (katı kipte yasak)
    pub octal: bool,
    /// Modülde eski HTML açıklamaları yoktur
    pub module: bool,
}

pub type LexRes<T> = Result<T, String>;

pub fn id_start(c: char) -> bool {
    c.is_ascii_alphabetic()
        || c == '$'
        || c == '_'
        || !c.is_ascii() && (c.is_alphabetic() && c != '\u{2E2F}' && !combining(c) || matches!(c, '\u{2118}' | '\u{212E}' | '\u{309B}' | '\u{309C}' | '\u{1885}' | '\u{1886}'))
}

pub fn id_part(c: char) -> bool {
    id_start(c) || c.is_ascii_digit() || matches!(c, '\u{200C}' | '\u{200D}') || !c.is_ascii() && (c.is_alphanumeric() && c != '\u{2E2F}' || combining(c))
}

/// `is_alphanumeric`e girmeyen ID_Continue karakterleri (birleşen imler…):
/// ardışık (atlanan, süren) çiftleri
#[rustfmt::skip]
static MARKS: &[u32] = &[
    183, 1, 584, 112, 23, 1, 251, 5, 265, 45, 1, 1, 1, 2, 1, 2, 1, 1, 72, 11, 48, 21, 16, 1, 101, 7, 2, 6, 2, 2, 1, 4, 35, 1, 30, 27, 91, 11, 58, 9, 9, 1,
    24, 4, 1, 9, 1, 3, 1, 5, 43, 3, 60, 8, 42, 24, 1, 33, 54, 3, 1, 18, 1, 7, 10, 2, 29, 3, 56, 1, 1, 7, 2, 2, 2, 3, 9, 1, 10, 2, 26, 1, 2, 3, 56, 1, 1,
    5, 4, 2, 2, 3, 3, 1, 30, 2, 3, 1, 11, 3, 56, 1, 1, 8, 1, 3, 1, 3, 20, 2, 22, 6, 1, 3, 56, 1, 1, 7, 2, 2, 2, 3, 7, 3, 10, 2, 30, 1, 59, 5, 3, 3, 1, 4,
    9, 1, 40, 5, 55, 1, 1, 7, 1, 3, 1, 4, 7, 2, 11, 2, 29, 3, 56, 1, 1, 7, 1, 3, 1, 4, 7, 2, 11, 2, 15, 1, 12, 4, 55, 2, 1, 7, 1, 3, 1, 4, 9, 1, 10, 2,
    29, 3, 70, 1, 4, 6, 1, 1, 1, 8, 18, 2, 61, 1, 2, 7, 12, 8, 98, 1, 2, 9, 11, 7, 73, 2, 27, 1, 1, 1, 1, 1, 4, 2, 49, 20, 1, 2, 5, 11, 1, 36, 9, 1, 100,
    20, 23, 4, 4, 3, 1, 3, 2, 7, 3, 4, 13, 12, 1, 1, 10, 4, 703, 3, 9, 9, 928, 4, 28, 3, 29, 2, 30, 2, 64, 32, 9, 1, 45, 3, 1, 1, 117, 2, 34, 1, 118, 12,
    4, 12, 158, 1, 60, 5, 57, 10, 1, 29, 2, 1, 48, 14, 1, 16, 49, 5, 47, 17, 38, 9, 12, 3, 30, 13, 56, 14, 48, 20, 152, 3, 1, 21, 4, 1, 6, 1, 2, 3, 198,
    64, 524, 2, 49, 2, 19, 1, 123, 13, 4, 1, 3, 12, 3070, 3, 141, 1, 96, 32, 554, 6, 105, 2, 96, 1, 30067, 1, 4, 10, 32, 2, 80, 2, 272, 1, 3, 1, 4, 1, 23,
    5, 4, 1, 83, 2, 50, 18, 26, 18, 13, 1, 38, 8, 25, 13, 44, 4, 47, 14, 36, 1, 67, 14, 12, 1, 8, 2, 45, 3, 50, 1, 1, 3, 2, 2, 5, 2, 1, 1, 41, 5, 5, 2,
    236, 8, 1, 2, 20272, 1, 737, 16, 16, 16, 3, 2, 24, 3, 239, 1, 37, 1, 663, 1, 226, 1, 149, 5, 1670, 3, 1, 2, 5, 4, 40, 3, 4, 1, 165, 2, 573, 4, 387, 2,
    80, 3, 70, 11, 49, 4, 122, 3, 53, 15, 41, 1, 2, 2, 10, 4, 45, 11, 7, 1, 61, 3, 36, 14, 16, 2, 44, 1, 12, 3, 48, 14, 8, 4, 1, 2, 92, 12, 6, 1, 2, 1,
    157, 12, 21, 4, 55, 2, 1, 7, 2, 2, 2, 3, 9, 1, 10, 2, 2, 7, 3, 5, 192, 18, 23, 1, 81, 20, 235, 7, 2, 9, 27, 2, 82, 17, 106, 13, 101, 15, 256, 15, 245,
    6, 1, 2, 2, 4, 1, 1, 1, 2, 141, 7, 2, 7, 3, 1, 28, 10, 40, 7, 1, 4, 8, 1, 9, 11, 46, 16, 405, 8, 1, 8, 82, 22, 1, 14, 122, 6, 3, 1, 1, 2, 1, 7, 1, 1,
    66, 5, 1, 2, 1, 5, 347, 4, 9, 2, 1, 1, 48, 7, 3, 5, 5373, 1, 6, 15, 13978, 5, 59, 7, 1048, 1, 1, 55, 7, 4, 81, 1, 11, 2, 19627, 2, 4705, 46, 2, 23,
    542, 5, 3, 6, 8, 8, 2, 7, 30, 4, 148, 3, 1979, 55, 4, 50, 8, 1, 14, 1, 22, 5, 1, 15, 1360, 7, 1, 17, 2, 7, 1, 2, 1, 5, 100, 1, 160, 7, 375, 1, 61, 4,
    508, 4, 992, 7, 109, 7, 792501, 240,
];

fn combining(c: char) -> bool {
    let mut left = c as u32;
    for p in MARKS.chunks_exact(2) {
        if left < p[0] {
            return false;
        }
        left -= p[0];
        if left < p[1] {
            return true;
        }
        left -= p[1];
    }
    false
}

fn space(c: char) -> bool {
    u16::try_from(c as u32).is_ok_and(crate::num::is_space)
}

fn line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Lexer<'a> {
        let mut l = Lexer { src, pos: 0, line: 1, newline: true, octal: false, module: false };
        if src.starts_with("#!") {
            l.skip_line();
        }
        l
    }

    #[inline]
    fn peek(&self) -> Option<char> {
        match self.src.as_bytes().get(self.pos) {
            Some(&b) if b < 128 => Some(b as char),
            None => None,
            _ => self.src[self.pos..].chars().next(),
        }
    }

    fn byte(&self, o: usize) -> u8 {
        self.src.as_bytes().get(self.pos + o).copied().unwrap_or(0)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        if c == '\n' || c == '\r' && self.byte(0) != b'\n' || matches!(c, '\u{2028}' | '\u{2029}') {
            self.line += 1;
        }
        Some(c)
    }

    fn skip_line(&mut self) {
        while self.peek().is_some_and(|c| !line_end(c)) {
            self.pos += self.peek().map_or(0, char::len_utf8);
        }
    }

    fn skip_space(&mut self) -> LexRes<()> {
        loop {
            match self.peek() {
                Some(c) if line_end(c) => {
                    self.newline = true;
                    self.bump();
                }
                Some(c) if space(c) => self.pos += c.len_utf8(),
                Some('/') if self.byte(1) == b'/' => self.skip_line(),
                Some('/') if self.byte(1) == b'*' => {
                    self.pos += 2;
                    loop {
                        match self.peek() {
                            None => return Err("unterminated comment".into()),
                            Some('*') if self.byte(1) == b'/' => break,
                            Some(c) => {
                                self.newline |= line_end(c);
                                self.bump();
                            }
                        }
                    }
                    self.pos += 2;
                }
                // Eski HTML açıklamaları
                Some('<') if !self.module && self.src[self.pos..].starts_with("<!--") => self.skip_line(),
                Some('-') if self.newline && !self.module && self.src[self.pos..].starts_with("-->") => self.skip_line(),
                _ => return Ok(()),
            }
        }
    }

    pub fn next(&mut self, names: &mut Names) -> LexRes<(Tok, usize)> {
        self.newline = self.pos == 0;
        self.skip_space()?;
        let start = self.pos;
        let Some(c) = self.peek() else {
            return Ok((Tok::Eof, start));
        };
        let t = match c {
            '"' | '\'' => self.string(c)?,
            '`' => {
                self.pos += 1;
                self.template()?
            }
            '0'..='9' => self.number()?,
            '.' if self.byte(1).is_ascii_digit() => self.number()?,
            '#' => {
                self.pos += 1;
                match self.ident(names)? {
                    Some(Tok::Ident(n, _)) => {
                        // Özel adlar öteki adlarla karışmasın
                        let s = JsStr::new("#").concat(names.get(n));
                        Tok::Private(names.add(&s))
                    }
                    _ => return Err("invalid private name".into()),
                }
            }
            _ => match self.ident(names)? {
                Some(t) => t,
                None => {
                    // Tek başına duranlar en sık geçenlerdir
                    let single = match c {
                        '(' => Some(P::LParen),
                        ')' => Some(P::RParen),
                        '{' => Some(P::LBrace),
                        '}' => Some(P::RBrace),
                        '[' => Some(P::LBracket),
                        ']' => Some(P::RBracket),
                        ',' => Some(P::Comma),
                        ';' => Some(P::Semi),
                        ':' => Some(P::Colon),
                        '=' if !matches!(self.byte(1), b'=' | b'>') => Some(P::Set),
                        _ => None,
                    };
                    if let Some(p) = single {
                        self.pos += 1;
                        return Ok((Tok::P(p), start));
                    }
                    let rest = &self.src[self.pos..];
                    let Some(&(s, p)) = PUNCTS.iter().find(|(s, p)| s.as_bytes()[0] == rest.as_bytes()[0] && rest.starts_with(s) && !(*p == P::Opt && rest.as_bytes().get(2).is_some_and(u8::is_ascii_digit))) else {
                        return Err(alloc::format!("unexpected character '{c}'"));
                    };
                    self.pos += s.len();
                    Tok::P(p)
                }
            },
        };
        Ok((t, start))
    }

    fn ident(&mut self, names: &mut Names) -> LexRes<Option<Tok>> {
        let start = self.pos;
        let b = self.src.as_bytes();
        // Hızlı yol: yalnızca ASCII
        while self.pos < b.len() && (b[self.pos].is_ascii_alphanumeric() || matches!(b[self.pos], b'$' | b'_')) {
            self.pos += 1;
        }
        if b.get(self.pos).is_none_or(|&c| c < 128 && c != b'\\') {
            if self.pos == start {
                return Ok(None);
            }
            return Ok(Some(Tok::Ident(names.str(&self.src[start..self.pos]), false)));
        }
        self.pos = start;
        let mut s = String::new();
        let mut escaped = false;
        while let Some(mut c) = self.peek() {
            let here = self.pos;
            self.pos += c.len_utf8();
            if c == '\\' {
                escaped = true;
                if self.bump() != Some('u') {
                    return Err("invalid escape in identifier".into());
                }
                c = self.unicode_escape()?.and_then(char::from_u32).ok_or("invalid escape in identifier")?;
                if !(if s.is_empty() { id_start(c) } else { id_part(c) }) {
                    return Err("invalid escape in identifier".into());
                }
            } else if !(if s.is_empty() { id_start(c) } else { id_part(c) }) {
                self.pos = here;
                break;
            }
            s.push(c);
        }
        Ok((!s.is_empty()).then(|| Tok::Ident(names.str(&s), escaped)))
    }

    /// `\u`dan sonrası
    fn unicode_escape(&mut self) -> LexRes<Option<u32>> {
        if self.byte(0) == b'{' {
            self.pos += 1;
            let mut v = 0u32;
            let mut n = 0;
            loop {
                match self.byte(0) as char {
                    '}' if n > 0 => {
                        self.pos += 1;
                        return Ok(Some(v));
                    }
                    c => {
                        let Some(d) = c.to_digit(16) else {
                            return Ok(None);
                        };
                        v = v * 16 + d;
                        if v > 0x10FFFF {
                            return Ok(None);
                        }
                        n += 1;
                        self.pos += 1;
                    }
                }
            }
        }
        Ok(self.hex(4))
    }

    fn hex(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = v * 16 + (self.byte(0) as char).to_digit(16)?;
            self.pos += 1;
        }
        Some(v)
    }

    fn number(&mut self) -> LexRes<Tok> {
        let b = self.src.as_bytes();
        let start = self.pos;
        let radix = match (b[start], self.byte(1) | 32) {
            (b'0', b'x') => 16,
            (b'0', b'o') => 8,
            (b'0', b'b') => 2,
            _ => 10,
        };
        let bad = || String::from("invalid number");
        let mut text = String::new();
        // Basamaklar; alt çizgi yalnızca iki basamak arasında
        let run = |l: &mut Self, text: &mut String, radix: u32| -> LexRes<()> {
            loop {
                let c = l.byte(0) as char;
                if c == '_' {
                    if !text.ends_with(|c: char| c.is_digit(radix)) || !(l.byte(1) as char).is_digit(radix) {
                        return Err("invalid number".into());
                    }
                } else if c.is_digit(radix) {
                    text.push(c);
                } else {
                    return Ok(());
                }
                l.pos += 1;
            }
        };
        let v;
        let mut int = true;
        if radix != 10 {
            self.pos += 2;
            run(self, &mut text, radix)?;
            if text.is_empty() {
                return Err(bad());
            }
            v = crate::num::from_digits(text.chars().filter_map(|c| c.to_digit(radix)), radix);
        } else {
            run(self, &mut text, 10)?;
            if text.len() > 1 && text.starts_with('0') {
                // Eski sekizli (010) ya da onluk (09)
                self.octal = true;
                if b[start..self.pos].contains(&b'_') {
                    return Err(bad());
                }
                if text.bytes().all(|c| c < b'8') {
                    if id_start(self.peek().unwrap_or(' ')) {
                        return Err(bad());
                    }
                    return Ok(Tok::Num(crate::num::from_digits(text.chars().filter_map(|c| c.to_digit(8)), 8)));
                }
            }
            if self.byte(0) == b'.' {
                int = false;
                self.pos += 1;
                text.push('.');
                if self.byte(0) == b'_' {
                    return Err(bad());
                }
                run(self, &mut text, 10)?;
            }
            if self.byte(0) | 32 == b'e' {
                int = false;
                self.pos += 1;
                text.push('e');
                if matches!(self.byte(0), b'+' | b'-') {
                    text.push(self.byte(0) as char);
                    self.pos += 1;
                }
                let n = text.len();
                run(self, &mut text, 10)?;
                if text.len() == n {
                    return Err(bad());
                }
            }
            v = text.parse().map_err(|_| bad())?;
        }
        if int && self.byte(0) == b'n' {
            self.pos += 1;
            return Ok(Tok::BigInt);
        }
        if self.peek().is_some_and(|c| id_start(c) || c.is_ascii_digit() || c == '\\') {
            return Err(bad());
        }
        Ok(Tok::Num(v))
    }

    /// Ters bölüden sonrası. `None`: geçersiz (şablonlarda hata değildir).
    fn escape(&mut self, out: &mut Vec<u16>, template: bool, octal: &mut bool) -> LexRes<Option<()>> {
        let Some(c) = self.bump() else {
            return Err("unterminated string".into());
        };
        let v = match c {
            'n' => 10,
            't' => 9,
            'r' => 13,
            'b' => 8,
            'f' => 12,
            'v' => 11,
            '\r' => {
                if self.byte(0) == b'\n' {
                    self.bump();
                }
                return Ok(Some(()));
            }
            '\n' | '\u{2028}' | '\u{2029}' => return Ok(Some(())),
            'x' => match self.hex(2) {
                Some(v) => v,
                None => return Ok(None),
            },
            'u' => match self.unicode_escape()? {
                Some(v) => v,
                None => return Ok(None),
            },
            '0' if !self.byte(0).is_ascii_digit() => 0,
            '0'..='7' => {
                if template {
                    return Ok(None);
                }
                *octal = true;
                let mut v = c as u32 - 48;
                for _ in 0..2 {
                    let d = self.byte(0);
                    if !(b'0'..b'8').contains(&d) || v * 8 + (d - b'0') as u32 > 255 {
                        break;
                    }
                    v = v * 8 + (d - b'0') as u32;
                    self.pos += 1;
                }
                v
            }
            '8' | '9' => {
                if template {
                    return Ok(None);
                }
                *octal = true;
                c as u32
            }
            c => c as u32,
        };
        push_cp(out, v);
        Ok(Some(()))
    }

    fn string(&mut self, q: char) -> LexRes<Tok> {
        self.pos += 1;
        let start = self.pos;
        let b = self.src.as_bytes();
        // Kaçışsız ASCII metin doğrudan alınır
        while self.pos < b.len() && b[self.pos] < 128 && !matches!(b[self.pos], b'\\' | b'\n' | b'\r') {
            if b[self.pos] == q as u8 {
                self.pos += 1;
                return Ok(Tok::Str(JsStr::new(&self.src[start..self.pos - 1]), false));
            }
            self.pos += 1;
        }
        let mut out: Vec<u16> = self.src[start..self.pos].encode_utf16().collect();
        let mut octal = false;
        loop {
            match self.bump() {
                None | Some('\n' | '\r') => return Err("unterminated string".into()),
                Some('\\') => self.escape(&mut out, false, &mut octal)?.ok_or("invalid escape in string")?,
                Some(c) if c == q => return Ok(Tok::Str(JsStr::units(out), octal)),
                Some(c) => push_cp(&mut out, c as u32),
            }
        }
    }

    /// Şablonun ters tırnaktan ya da `}`den sonraki parçası
    pub fn template(&mut self) -> LexRes<Tok> {
        let mut out = Vec::new();
        let mut raw = Vec::new();
        let mut ok = true;
        loop {
            let at = self.pos;
            let tail = match self.bump() {
                None => return Err("unterminated template".into()),
                Some('`') => true,
                Some('$') if self.byte(0) == b'{' => {
                    self.pos += 1;
                    false
                }
                Some('\\') => {
                    ok &= self.escape(&mut out, true, &mut false)?.is_some();
                    for l in self.src[at..self.pos].replace("\r\n", "\n").replace('\r', "\n").encode_utf16() {
                        raw.push(l);
                    }
                    continue;
                }
                Some('\r') => {
                    if self.byte(0) == b'\n' {
                        self.bump();
                    }
                    out.push(10);
                    raw.push(10);
                    continue;
                }
                Some(c) => {
                    push_cp(&mut out, c as u32);
                    push_cp(&mut raw, c as u32);
                    continue;
                }
            };
            return Ok(Tok::Template(ok.then(|| JsStr::units(out)), JsStr::units(raw), tail));
        }
    }

    /// `/`den sonra düzenli ifade: (gövde, bayraklar)
    pub fn regex(&mut self) -> LexRes<(JsStr, JsStr)> {
        let start = self.pos;
        let mut class = false;
        loop {
            match self.bump() {
                Some('\\') => {
                    if self.bump().is_none_or(line_end) {
                        return Err("unterminated regular expression".into());
                    }
                }
                Some('[') => class = true,
                Some(']') => class = false,
                Some('/') if !class => break,
                Some(c) if !line_end(c) => {}
                _ => return Err("unterminated regular expression".into()),
            }
        }
        let body = &self.src[start..self.pos - 1];
        let f = self.pos;
        while self.peek().is_some_and(id_part) {
            self.bump();
        }
        Ok((JsStr::new(body), JsStr::new(&self.src[f..self.pos])))
    }
}

pub fn push_cp(out: &mut Vec<u16>, c: u32) {
    if c < 0x10000 {
        out.push(c as u16);
    } else {
        out.push(0xD800 + ((c - 0x10000) >> 10) as u16);
        out.push(0xDC00 + ((c - 0x10000) & 0x3FF) as u16);
    }
}
