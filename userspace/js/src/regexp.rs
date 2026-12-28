//! Düzenli ifadeler: desen, geri izlemeli küçük bir makinenin komutlarına
//! çevrilir. Geri izleme yığını ayrıdır; derin desenler yığını taşırmaz.

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::str::{JsStr, View};

const NONE: usize = usize::MAX;
const INF: u32 = u32::MAX;
/// Tek aramada en çok adım (üstel geri izleme sayfayı kilitlemesin)
const MAX_STEPS: u64 = 40_000_000;

#[derive(Debug, Clone)]
enum Item {
    Range(u32, u32),
    /// Büyük harfli kaçışlar için olumsuz
    Digit(bool),
    Word(bool),
    Space(bool),
    /// `\p{…}` aralıkları
    Prop(Rc<[(u32, u32)]>, bool),
    Nested(Box<Class>),
}

#[derive(Debug, Clone, Default)]
struct Class {
    items: Vec<Item>,
    neg: bool,
    /// `--` ve `&&` (v bayrağı)
    minus: Vec<Class>,
    and: Vec<Class>,
}

#[derive(Debug, Clone)]
enum Node {
    Empty,
    Char(u32),
    Any,
    Class(Class),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group(Box<Node>, u32),
    Start,
    End,
    Word(bool),
    Look {
        node: Box<Node>,
        ahead: bool,
        neg: bool,
    },
    Back(u32),
    Named(JsStr),
    /// (düğüm, en az, en çok, açgözlü, içindeki ilk ve son grup)
    Repeat(Box<Node>, u32, u32, bool, u32, u32),
}

#[derive(Debug, Clone, Copy)]
enum Op {
    Char(u32, bool),
    Any(bool),
    Class(u32, bool),
    Split(u32),
    Jump(u32),
    Save(u32),
    Reset(u32, u32),
    Start,
    End,
    Word(bool),
    Back(u32, bool),
    /// Alt program hemen ardındadır; `end` sonrasıdır.
    Look {
        neg: bool,
        end: u32,
    },
    Set(u32),
    Check {
        reg: u32,
        min: u32,
        max: u32,
        greedy: bool,
        exit: u32,
    },
    Mark(u32),
    Again {
        reg: u32,
        min: u32,
        top: u32,
    },
    /// Tek karakterlik açgözlü yineleme; ardından gelen komut o karakterdir
    Run {
        min: u32,
        max: u32,
    },
    Match,
}

#[derive(Debug)]
pub struct Regex {
    ops: Vec<Op>,
    classes: Vec<Class>,
    pub groups: u32,
    pub names: Vec<(JsStr, u32)>,
    regs: u32,
    pub global: bool,
    pub icase: bool,
    pub multiline: bool,
    pub dot_all: bool,
    pub unicode: bool,
    pub sets: bool,
    pub sticky: bool,
    pub indices: bool,
    /// Eşleşme hep bu karakterle başlar
    first: Option<u32>,
}

pub type Caps = Vec<Option<(usize, usize)>>;

struct Parser<'a> {
    s: View<'a>,
    i: usize,
    u: bool,
    v: bool,
    groups: u32,
    names: Vec<(JsStr, u32)>,
    has_names: bool,
    total: u32,
    depth: u32,
}

type Res<T> = Result<T, String>;

fn syntax<T>(m: &str) -> Res<T> {
    Err(m.into())
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).and_then(|c| char::from_u32(c as u32)).or(self.s.get(self.i).map(|_| '\u{FFFD}'))
    }

    fn eat(&mut self, c: char) -> bool {
        let y = self.s.get(self.i) == Some(c as u16);
        self.i += y as usize;
        y
    }

    fn looking(&self, t: &str) -> bool {
        t.bytes().enumerate().all(|(j, b)| self.s.get(self.i + j) == Some(b as u16))
    }

    fn take(&mut self) -> Option<u32> {
        if self.i >= self.s.len() {
            return None;
        }
        let (c, n) = if self.u { self.s.code_point(self.i) } else { (self.s.at(self.i) as u32, 1) };
        self.i += n;
        Some(c)
    }

    fn alt(&mut self) -> Res<Node> {
        self.depth += 1;
        if self.depth > 200 {
            return syntax("nested too deeply");
        }
        let mut v = Vec::from([self.seq()?]);
        while self.eat('|') {
            v.push(self.seq()?);
        }
        self.depth -= 1;
        Ok(if v.len() == 1 { v.remove(0) } else { Node::Alt(v) })
    }

    fn seq(&mut self) -> Res<Node> {
        let mut v = Vec::new();
        while self.i < self.s.len() && !matches!(self.peek(), Some('|' | ')')) {
            let g = self.groups;
            let (n, can) = self.atom()?;
            let (min, max) = match self.peek() {
                Some('*') => (0, INF),
                Some('+') => (1, INF),
                Some('?') => (0, 1),
                Some('{') => match self.braces()? {
                    Some(r) => r,
                    None => {
                        v.push(n);
                        continue;
                    }
                },
                _ => {
                    v.push(n);
                    continue;
                }
            };
            if !can {
                return syntax("nothing to repeat");
            }
            self.i += 1;
            let greedy = !self.eat('?');
            v.push(Node::Repeat(Box::new(n), min, max, greedy, g + 1, self.groups));
        }
        Ok(match v.len() {
            0 => Node::Empty,
            1 => v.remove(0),
            _ => Node::Seq(v),
        })
    }

    /// `{n,m}`; imleç kapanan ayracın üstünde kalır.
    fn braces(&mut self) -> Res<Option<(u32, u32)>> {
        let at = self.i;
        self.i += 1;
        let min = self.decimal();
        let mut max = min;
        if min.is_some() && self.eat(',') {
            max = if self.peek() == Some('}') { Some(INF) } else { self.decimal() };
        }
        if let (Some(a), Some(b), Some('}')) = (min, max, self.peek()) {
            if a > b {
                return syntax("numbers out of order in quantifier");
            }
            return Ok(Some((a, b)));
        }
        if self.u {
            return syntax("incomplete quantifier");
        }
        self.i = at;
        Ok(None)
    }

    fn decimal(&mut self) -> Option<u32> {
        let mut v = None;
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            v = Some(v.unwrap_or(0u32).saturating_mul(10).saturating_add(d).min(INF - 1));
            self.i += 1;
        }
        v
    }

    fn atom(&mut self) -> Res<(Node, bool)> {
        let c = self.peek().unwrap_or('\0');
        match c {
            '^' => {
                self.i += 1;
                return Ok((Node::Start, false));
            }
            '$' => {
                self.i += 1;
                return Ok((Node::End, false));
            }
            '.' => {
                self.i += 1;
                return Ok((Node::Any, true));
            }
            '(' => return self.group(),
            '[' => {
                self.i += 1;
                return Ok((Node::Class(self.class()?), true));
            }
            '\\' => return self.escape(),
            '*' | '+' | '?' => return syntax("nothing to repeat"),
            '{' if self.u => return syntax("nothing to repeat"),
            '{' => {
                if self.braces()?.is_some() {
                    return syntax("nothing to repeat");
                }
            }
            '}' | ']' if self.u => return syntax("lone quantifier brackets"),
            _ => {}
        }
        Ok((Node::Char(self.take().unwrap_or(0)), true))
    }

    fn group(&mut self) -> Res<(Node, bool)> {
        self.i += 1;
        let look = [("?=", true, false), ("?!", true, true), ("?<=", false, false), ("?<!", false, true)];
        for (t, ahead, neg) in look {
            if self.looking(t) {
                self.i += t.len();
                let n = self.alt()?;
                if !self.eat(')') {
                    return syntax("unterminated group");
                }
                return Ok((Node::Look { node: Box::new(n), ahead, neg }, ahead && !self.u));
            }
        }
        let mut index = 0;
        if self.looking("?:") {
            self.i += 2;
        } else if self.looking("?<") {
            self.i += 2;
            let name = self.group_name()?;
            self.groups += 1;
            index = self.groups;
            if self.names.iter().any(|n| n.0 == name) {
                return syntax("duplicate capture group name");
            }
            self.names.push((name, index));
        } else if self.peek() == Some('?') {
            return syntax("invalid group");
        } else {
            self.groups += 1;
            index = self.groups;
        }
        let n = self.alt()?;
        if !self.eat(')') {
            return syntax("unterminated group");
        }
        Ok((if index > 0 { Node::Group(Box::new(n), index) } else { n }, true))
    }

    /// `<`den sonrası, `>` dahil
    fn group_name(&mut self) -> Res<JsStr> {
        let mut out = Vec::new();
        loop {
            let u = core::mem::replace(&mut self.u, true);
            let c = self.take();
            let c = match c {
                Some(62) => break self.u = u,
                Some(92) => {
                    if !self.eat('u') {
                        return syntax("invalid capture group name");
                    }
                    self.unicode()?
                }
                c => c,
            };
            self.u = u;
            let ch = c.and_then(char::from_u32).filter(|&c| if out.is_empty() { crate::lexer::id_start(c) } else { crate::lexer::id_part(c) });
            let Some(ch) = ch else {
                return syntax("invalid capture group name");
            };
            crate::lexer::push_cp(&mut out, ch as u32);
        }
        if out.is_empty() { syntax("invalid capture group name") } else { Ok(JsStr::units(out)) }
    }

    fn hex(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for j in 0..n {
            v = v * 16 + self.s.get(self.i + j).and_then(|c| char::from_u32(c as u32)).and_then(|c| c.to_digit(16))?;
        }
        self.i += n;
        Some(v)
    }

    /// `\u`dan sonrası
    fn unicode(&mut self) -> Res<Option<u32>> {
        if self.u && self.eat('{') {
            let mut v = 0u32;
            let mut n = 0;
            while let Some(d) = self.peek().and_then(|c| c.to_digit(16)) {
                v = (v * 16 + d).min(0x110000);
                n += 1;
                self.i += 1;
            }
            if n == 0 || v > 0x10FFFF || !self.eat('}') {
                return syntax("invalid Unicode escape");
            }
            return Ok(Some(v));
        }
        let Some(a) = self.hex(4) else {
            return if self.u { syntax("invalid Unicode escape") } else { Ok(None) };
        };
        if self.u && (0xD800..0xDC00).contains(&a) && self.looking("\\u") {
            let at = self.i;
            self.i += 2;
            if let Some(b) = self.hex(4).filter(|b| (0xDC00..0xE000).contains(b)) {
                return Ok(Some(0x10000 + ((a - 0xD800) << 10) + (b - 0xDC00)));
            }
            self.i = at;
        }
        Ok(Some(a))
    }

    fn class_escape(&mut self, c: char) -> Res<Option<Item>> {
        Ok(Some(match c {
            'd' => Item::Digit(false),
            'D' => Item::Digit(true),
            'w' => Item::Word(false),
            'W' => Item::Word(true),
            's' => Item::Space(false),
            'S' => Item::Space(true),
            'p' | 'P' if self.u => {
                if !self.eat('{') {
                    return syntax("invalid property name");
                }
                let mut name = String::new();
                loop {
                    match self.take().and_then(char::from_u32) {
                        Some('}') => break,
                        Some(c) => name.push(c),
                        None => return syntax("invalid property name"),
                    }
                }
                Item::Prop(property(&name).ok_or("invalid property name")?, c == 'P')
            }
            _ => return Ok(None),
        }))
    }

    /// `\`den sonra karakter kaçışı (sınıf ve geri başvuru dışındakiler)
    fn char_escape(&mut self, class: bool) -> Res<u32> {
        let Some(c) = self.take() else {
            return syntax("\\ at end of pattern");
        };
        let ch = char::from_u32(c).unwrap_or('\u{FFFD}');
        Ok(match ch {
            't' => 9,
            'n' => 10,
            'v' => 11,
            'f' => 12,
            'r' => 13,
            'b' if class => 8,
            '-' if class && self.u => 45,
            'c' => {
                let l = self.peek();
                match l {
                    Some(l) if l.is_ascii_alphabetic() || class && !self.u && (l.is_ascii_digit() || l == '_') => {
                        self.i += 1;
                        l as u32 % 32
                    }
                    _ if self.u => return syntax("invalid unicode escape"),
                    _ => {
                        self.i -= 1;
                        92
                    }
                }
            }
            '0' if !self.peek().is_some_and(|c| c.is_ascii_digit()) => 0,
            '0'..='7' if !self.u => {
                let mut v = c - 48;
                for _ in 0..2 {
                    match self.peek().and_then(|c| c.to_digit(8)) {
                        Some(d) if v * 8 + d <= 255 => {
                            v = v * 8 + d;
                            self.i += 1;
                        }
                        _ => break,
                    }
                }
                v
            }
            'x' => match self.hex(2) {
                Some(v) => v,
                None if self.u => return syntax("invalid escape"),
                None => 'x' as u32,
            },
            'u' => self.unicode()?.unwrap_or('u' as u32),
            _ if self.u && !"^$\\.*+?()[]{}|/".contains(ch) && !(self.v && class && "&-!#%,:;<=>@`~".contains(ch)) => {
                return syntax("invalid escape");
            }
            'k' if self.has_names => return syntax("invalid named reference"),
            _ => c,
        })
    }

    fn escape(&mut self) -> Res<(Node, bool)> {
        self.i += 1;
        let c = self.peek().unwrap_or('\0');
        match c {
            'b' | 'B' => {
                self.i += 1;
                return Ok((Node::Word(c == 'b'), false));
            }
            '1'..='9' => {
                let at = self.i;
                let n = self.decimal().unwrap_or(0);
                if n <= self.total {
                    return Ok((Node::Back(n), true));
                }
                if self.u {
                    return syntax("invalid escape");
                }
                self.i = at;
                if c >= '8' {
                    self.i += 1;
                    return Ok((Node::Char(c as u32), true));
                }
            }
            'k' if self.u || self.has_names => {
                self.i += 1;
                if !self.eat('<') {
                    return syntax("invalid named reference");
                }
                return Ok((Node::Named(self.group_name()?), true));
            }
            _ => {
                self.i += 1;
                if let Some(it) = self.class_escape(c)? {
                    return Ok((Node::Class(Class { items: Vec::from([it]), ..Class::default() }), true));
                }
                self.i -= 1;
            }
        }
        Ok((Node::Char(self.char_escape(false)?), true))
    }

    /// Sınıfın bir öğesi: tek karakterse ayrıca değeri
    fn class_atom(&mut self) -> Res<(Item, Option<u32>)> {
        if self.v && self.eat('[') {
            return Ok((Item::Nested(Box::new(self.class()?)), None));
        }
        if self.eat('\\') {
            let c = self.peek().unwrap_or('\0');
            self.i += 1;
            if let Some(it) = self.class_escape(c)? {
                return Ok((it, None));
            }
            if self.v && c == 'q' && self.eat('{') {
                // Tek karakterlik seçenekler desteklenir
                let mut items = Vec::new();
                while let Some(c) = self.take().filter(|&c| c != '}' as u32) {
                    if c != '|' as u32 {
                        items.push(Item::Range(c, c));
                    }
                }
                return Ok((Item::Nested(Box::new(Class { items, ..Class::default() })), None));
            }
            self.i -= 1;
            let c = self.char_escape(true)?;
            return Ok((Item::Range(c, c), Some(c)));
        }
        let Some(c) = self.take() else {
            return syntax("unterminated character class");
        };
        Ok((Item::Range(c, c), Some(c)))
    }

    /// `[`den sonrası, `]` dahil
    fn class(&mut self) -> Res<Class> {
        self.depth += 1;
        if self.depth > 200 {
            return syntax("nested too deeply");
        }
        let mut k = Class { neg: self.eat('^'), ..Class::default() };
        loop {
            if self.eat(']') {
                self.depth -= 1;
                return Ok(k);
            }
            if self.i >= self.s.len() {
                return syntax("unterminated character class");
            }
            if self.v && (self.looking("--") || self.looking("&&")) {
                let minus = self.looking("--");
                self.i += 2;
                let (it, _) = self.class_atom()?;
                let c = Class { items: Vec::from([it]), ..Class::default() };
                if minus {
                    k.minus.push(c)
                } else {
                    k.and.push(c)
                }
                continue;
            }
            let (a, x) = self.class_atom()?;
            if self.peek() == Some('-') && self.s.get(self.i + 1).is_some_and(|c| c != ']' as u16) && !(self.v && self.looking("--")) {
                self.i += 1;
                let (b, y) = self.class_atom()?;
                match (x, y) {
                    (Some(x), Some(y)) => {
                        if x > y {
                            return syntax("range out of order in character class");
                        }
                        k.items.push(Item::Range(x, y));
                    }
                    _ if self.u => return syntax("invalid character class"),
                    _ => k.items.extend([a, Item::Range(45, 45), b]),
                }
            } else {
                k.items.push(a);
            }
        }
    }
}

struct Build {
    ops: Vec<Op>,
    classes: Vec<Class>,
    regs: u32,
    names: Vec<(JsStr, u32)>,
}

impl Build {
    fn node(&mut self, n: &Node, back: bool) -> Res<()> {
        if self.ops.len() > 200_000 {
            return syntax("regular expression too large");
        }
        match n {
            Node::Empty => {}
            Node::Char(c) => self.ops.push(Op::Char(*c, back)),
            Node::Any => self.ops.push(Op::Any(back)),
            Node::Class(c) => {
                self.classes.push(c.clone());
                self.ops.push(Op::Class(self.classes.len() as u32 - 1, back));
            }
            Node::Seq(v) => {
                if back {
                    v.iter().rev().try_for_each(|n| self.node(n, back))?;
                } else {
                    v.iter().try_for_each(|n| self.node(n, back))?;
                }
            }
            Node::Alt(v) => {
                let mut ends = Vec::new();
                for (i, n) in v.iter().enumerate() {
                    if i + 1 < v.len() {
                        let s = self.ops.len();
                        self.ops.push(Op::Split(0));
                        self.node(n, back)?;
                        ends.push(self.ops.len());
                        self.ops.push(Op::Jump(0));
                        self.ops[s] = Op::Split(self.ops.len() as u32);
                    } else {
                        self.node(n, back)?;
                    }
                }
                let e = self.ops.len() as u32;
                ends.into_iter().for_each(|i| self.ops[i] = Op::Jump(e));
            }
            Node::Group(n, i) => {
                self.ops.push(Op::Save(i * 2 + back as u32));
                self.node(n, back)?;
                self.ops.push(Op::Save(i * 2 + !back as u32));
            }
            Node::Start => self.ops.push(Op::Start),
            Node::End => self.ops.push(Op::End),
            Node::Word(b) => self.ops.push(Op::Word(*b)),
            Node::Back(i) => self.ops.push(Op::Back(*i, back)),
            Node::Named(n) => {
                let Some(i) = self.names.iter().find(|x| x.0 == *n) else {
                    return syntax("invalid named capture referenced");
                };
                self.ops.push(Op::Back(i.1, back));
            }
            Node::Look { node, ahead, neg } => {
                let at = self.ops.len();
                self.ops.push(Op::Match);
                self.node(node, !ahead)?;
                self.ops.push(Op::Match);
                self.ops[at] = Op::Look { neg: *neg, end: self.ops.len() as u32 };
            }
            Node::Repeat(n, min, max, greedy, first, last) => {
                if *max == 0 {
                    return Ok(());
                }
                if *greedy && !back && matches!(**n, Node::Char(_) | Node::Any | Node::Class(_)) {
                    self.ops.push(Op::Run { min: *min, max: *max });
                    return self.node(n, back);
                }
                let reg = self.regs;
                self.regs += 2;
                self.ops.push(Op::Set(reg));
                let top = self.ops.len();
                self.ops.push(Op::Match);
                self.ops.push(Op::Mark(reg + 1));
                if last >= first {
                    self.ops.push(Op::Reset(*first, *last));
                }
                self.node(n, back)?;
                self.ops.push(Op::Again { reg, min: *min, top: top as u32 });
                self.ops[top] = Op::Check { reg, min: *min, max: *max, greedy: *greedy, exit: self.ops.len() as u32 };
            }
        }
        Ok(())
    }
}

enum Undo {
    Branch(u32, usize),
    Cap(u32, usize),
    Reg(u32, usize),
    /// Açgözlü koşu: (sonraki komut, en az, şimdiki)
    Give(u32, usize, usize),
}

struct Machine<'a> {
    re: &'a Regex,
    s: View<'a>,
    caps: Vec<usize>,
    regs: Vec<usize>,
    stack: Vec<Undo>,
    steps: u64,
}

fn upper(c: u32) -> u32 {
    if c < 128 {
        return if (97..123).contains(&c) { c - 32 } else { c };
    }
    let Some(ch) = char::from_u32(c) else {
        return c;
    };
    let mut u = ch.to_uppercase();
    match (u.next(), u.next()) {
        // ASCII dışından ASCII'ye geçilmez
        (Some(x), None) if x as u32 >= 128 => x as u32,
        _ => c,
    }
}

fn lower(c: u32) -> u32 {
    let Some(ch) = char::from_u32(c) else {
        return c;
    };
    let mut u = ch.to_lowercase();
    match (u.next(), u.next()) {
        (Some(x), None) => x as u32,
        _ => c,
    }
}

fn canon(c: u32, unicode: bool) -> u32 {
    if unicode {
        match c {
            0x17F => 's' as u32,
            0x212A => 'k' as u32,
            0x130 => c,
            _ => lower(upper(c)),
        }
    } else {
        upper(c)
    }
}

fn word(c: u32) -> bool {
    c < 128 && ((c as u8).is_ascii_alphanumeric() || c == 95)
}

fn line_end(c: u32) -> bool {
    matches!(c, 10 | 13 | 0x2028 | 0x2029)
}

impl Class {
    fn has(&self, c: u32) -> bool {
        let y = self.items.iter().any(|i| match i {
            Item::Range(a, b) => (*a..=*b).contains(&c),
            Item::Digit(n) => (48..58).contains(&c) != *n,
            Item::Word(n) => word(c) != *n,
            Item::Space(n) => u16::try_from(c).is_ok_and(crate::num::is_space) != *n,
            Item::Prop(p, n) => within(p, c) != *n,
            Item::Nested(k) => k.test(c),
        });
        y && !self.minus.iter().any(|k| k.test(c)) && self.and.iter().all(|k| k.test(c))
    }

    fn test(&self, c: u32) -> bool {
        self.has(c) != self.neg
    }

    fn test_icase(&self, c: u32, unicode: bool) -> bool {
        let u = upper(c);
        let hit = self.has(c)
            || self.has(u)
            || {
                let l = lower(c);
                (canon(l, unicode) == canon(c, unicode)) && self.has(l)
            }
            || unicode && (c | 32 == 's' as u32 && self.has(0x17F) || c | 32 == 'k' as u32 && self.has(0x212A) || matches!(c, 0x17F | 0x212A) && self.has(canon(c, true)))
            || c > 128 && self.has(canon(c, unicode));
        hit != self.neg
    }
}

impl Machine<'_> {
    /// `pos`tan (geriye doğruysa öncesinden) bir karakter: (karakter, yeni yer)
    #[inline]
    fn step(&self, pos: usize, back: bool) -> Option<(u32, usize)> {
        if !back {
            if pos >= self.s.len() {
                return None;
            }
            if self.re.unicode {
                let (c, n) = self.s.code_point(pos);
                return Some((c, pos + n));
            }
            return Some((self.s.at(pos) as u32, pos + 1));
        }
        if pos == 0 {
            return None;
        }
        if self.re.unicode && pos >= 2 {
            let (c, n) = self.s.code_point(pos - 2);
            if n == 2 {
                return Some((c, pos - 2));
            }
        }
        Some((self.s.at(pos - 1) as u32, pos - 1))
    }

    #[inline]
    fn single(&self, op: Op, pos: usize) -> Option<usize> {
        let back = match op {
            Op::Char(_, b) | Op::Any(b) | Op::Class(_, b) => b,
            _ => false,
        };
        let (c, next) = self.step(pos, back)?;
        let re = self.re;
        let ok = match op {
            Op::Char(x, _) => c == x || re.icase && canon(c, re.unicode) == canon(x, re.unicode),
            Op::Any(_) => re.dot_all || !line_end(c),
            Op::Class(i, _) => {
                let k = &re.classes[i as usize];
                if re.icase { k.test_icase(c, re.unicode) } else { k.test(c) }
            }
            _ => false,
        };
        ok.then_some(next)
    }

    fn is_word(&self, pos: usize) -> bool {
        self.s.get(pos).is_some_and(|c| word(c as u32) || self.re.icase && self.re.unicode && matches!(c, 0x17F | 0x212A))
    }

    fn cap(&mut self, i: u32, v: usize) {
        let old = core::mem::replace(&mut self.caps[i as usize], v);
        self.stack.push(Undo::Cap(i, old));
    }

    fn reg(&mut self, i: u32, v: usize) {
        let old = core::mem::replace(&mut self.regs[i as usize], v);
        self.stack.push(Undo::Reg(i, old));
    }

    /// `pc`den eşleşmeye dek; bitiş yeri
    fn run(&mut self, mut pc: usize, mut pos: usize, depth: u32) -> Option<usize> {
        let base = self.stack.len();
        loop {
            self.steps += 1;
            if self.steps > MAX_STEPS || depth > 100 {
                return None;
            }
            let op = self.re.ops[pc];
            let ok = match op {
                Op::Char(..) | Op::Any(_) | Op::Class(..) => match self.single(op, pos) {
                    Some(p) => {
                        pos = p;
                        true
                    }
                    None => false,
                },
                Op::Run { min, max } => {
                    let one = self.re.ops[pc + 1];
                    let start = pos;
                    let mut n = 0;
                    let mut least = pos;
                    while n < max {
                        let Some(p) = self.single(one, pos) else {
                            break;
                        };
                        pos = p;
                        n += 1;
                        if n == min {
                            least = pos;
                        }
                    }
                    self.steps += n as u64 / 8;
                    if n < min {
                        false
                    } else {
                        if min == 0 {
                            least = start;
                        }
                        if pos > least {
                            self.stack.push(Undo::Give(pc as u32 + 2, least, pos));
                        }
                        pc += 2;
                        continue;
                    }
                }
                Op::Split(t) => {
                    self.stack.push(Undo::Branch(t, pos));
                    true
                }
                Op::Jump(t) => {
                    pc = t as usize;
                    continue;
                }
                Op::Save(i) => {
                    self.cap(i, pos);
                    true
                }
                Op::Reset(a, b) => {
                    for i in a * 2..=b * 2 + 1 {
                        if self.caps[i as usize] != NONE {
                            self.cap(i, NONE);
                        }
                    }
                    true
                }
                Op::Start => pos == 0 || self.re.multiline && line_end(self.s.at(pos - 1) as u32),
                Op::End => pos == self.s.len() || self.re.multiline && line_end(self.s.at(pos) as u32),
                Op::Word(want) => ((pos > 0 && self.is_word(pos - 1)) != self.is_word(pos)) == want,
                Op::Back(i, back) => {
                    let (a, b) = (self.caps[i as usize * 2], self.caps[i as usize * 2 + 1]);
                    if a == NONE || b == NONE {
                        true
                    } else {
                        let n = b - a;
                        let from = if back { pos.checked_sub(n) } else { (pos + n <= self.s.len()).then_some(pos) };
                        match from {
                            Some(f)
                                if (0..n).all(|j| {
                                    let (x, y) = (self.s.at(a + j) as u32, self.s.at(f + j) as u32);
                                    x == y || self.re.icase && canon(x, self.re.unicode) == canon(y, self.re.unicode)
                                }) =>
                            {
                                pos = if back { f } else { f + n };
                                true
                            }
                            _ => false,
                        }
                    }
                }
                Op::Look { neg, end } => {
                    let mark = self.stack.len();
                    let hit = self.run(pc + 1, pos, depth + 1).is_some();
                    if hit && neg {
                        self.unwind(mark);
                    } else if hit {
                        // İçerideki seçenekler unutulur, yakalamalar kalır
                        let mut j = mark;
                        for i in mark..self.stack.len() {
                            if matches!(self.stack[i], Undo::Cap(..) | Undo::Reg(..)) {
                                self.stack.swap(i, j);
                                j += 1;
                            }
                        }
                        self.stack.truncate(j);
                    }
                    if hit != neg {
                        pc = end as usize;
                        continue;
                    }
                    false
                }
                Op::Set(r) => {
                    self.reg(r, 0);
                    true
                }
                Op::Mark(r) => {
                    self.reg(r, pos);
                    true
                }
                Op::Check { reg, min, max, greedy, exit } => {
                    let n = self.regs[reg as usize] as u32;
                    if n < min {
                        true
                    } else if max != INF && n >= max {
                        pc = exit as usize;
                        continue;
                    } else if greedy {
                        self.stack.push(Undo::Branch(exit, pos));
                        true
                    } else {
                        self.stack.push(Undo::Branch(pc as u32 + 1, pos));
                        pc = exit as usize;
                        continue;
                    }
                }
                Op::Again { reg, min, top } => {
                    let n = self.regs[reg as usize];
                    if pos == self.regs[reg as usize + 1] && n >= min as usize {
                        false
                    } else {
                        self.reg(reg, n + 1);
                        pc = top as usize;
                        continue;
                    }
                }
                Op::Match => return Some(pos),
            };
            if ok {
                pc += 1;
                continue;
            }
            // Son seçeneğe dön
            loop {
                if self.stack.len() == base {
                    return None;
                }
                match self.stack.pop() {
                    Some(Undo::Cap(i, v)) => self.caps[i as usize] = v,
                    Some(Undo::Reg(i, v)) => self.regs[i as usize] = v,
                    Some(Undo::Branch(p, at)) => {
                        pc = p as usize;
                        pos = at;
                        break;
                    }
                    Some(Undo::Give(p, least, at)) => {
                        let at = if self.re.unicode { self.step(at, true).map_or(at, |s| s.1) } else { at - 1 };
                        if at > least {
                            self.stack.push(Undo::Give(p, least, at));
                        }
                        pc = p as usize;
                        pos = at;
                        break;
                    }
                    None => return None,
                }
            }
        }
    }

    fn unwind(&mut self, to: usize) {
        while self.stack.len() > to {
            match self.stack.pop() {
                Some(Undo::Cap(i, v)) => self.caps[i as usize] = v,
                Some(Undo::Reg(i, v)) => self.regs[i as usize] = v,
                _ => {}
            }
        }
    }
}

impl Regex {
    pub fn new(pattern: &JsStr, flags: &JsStr) -> Result<Regex, String> {
        let mut re = Regex {
            ops: Vec::new(),
            classes: Vec::new(),
            groups: 0,
            names: Vec::new(),
            regs: 0,
            global: false,
            icase: false,
            multiline: false,
            dot_all: false,
            unicode: false,
            sets: false,
            sticky: false,
            indices: false,
            first: None,
        };
        for c in flags.view().iter() {
            let f = match c as u8 as char {
                'g' => &mut re.global,
                'i' => &mut re.icase,
                'm' => &mut re.multiline,
                's' => &mut re.dot_all,
                'u' => &mut re.unicode,
                'v' => &mut re.sets,
                'y' => &mut re.sticky,
                'd' => &mut re.indices,
                _ => return syntax("invalid flags"),
            };
            if core::mem::replace(f, true) || c > 127 {
                return syntax("invalid flags");
            }
        }
        if re.unicode && re.sets {
            return syntax("invalid flags");
        }
        re.unicode |= re.sets;
        let s = pattern.view();
        // Geri başvurular için önce gruplar sayılır
        let (mut total, mut has_names, mut class, mut i) = (0, false, false, 0);
        while i < s.len() {
            match s.at(i) as u8 as char {
                '\\' => i += 1,
                '[' => class = true,
                ']' => class = false,
                '(' if !class => {
                    if s.get(i + 1) != Some('?' as u16) {
                        total += 1;
                    } else if s.get(i + 2) == Some('<' as u16) && !matches!(s.get(i + 3), Some(0x3D | 0x21)) {
                        total += 1;
                        has_names = true;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        let mut p = Parser { s, i: 0, u: re.unicode, v: re.sets, groups: 0, names: Vec::new(), has_names, total, depth: 0 };
        let n = p.alt()?;
        if p.i < s.len() {
            return syntax("unmatched ')'");
        }
        re.groups = p.groups;
        let mut b = Build { ops: Vec::new(), classes: Vec::new(), regs: 0, names: p.names };
        b.node(&n, false)?;
        b.ops.push(Op::Match);
        if !re.icase {
            re.first = b.ops.iter().find(|o| !matches!(o, Op::Save(_))).and_then(|o| if let Op::Char(c, false) = o { (*c < 0xD800).then_some(*c) } else { None });
        }
        (re.ops, re.classes, re.regs, re.names) = (b.ops, b.classes, b.regs, b.names);
        Ok(re)
    }

    /// `start`tan başlayarak ilk eşleşme (yapışkansa yalnızca orada)
    pub fn exec(&self, s: View, start: usize, sticky: bool) -> Option<Caps> {
        let n = (self.groups as usize + 1) * 2;
        let mut m = Machine { re: self, s, caps: alloc::vec![NONE; n], regs: alloc::vec![0; self.regs as usize], stack: Vec::new(), steps: 0 };
        let mut at = start;
        while at <= s.len() {
            if let Some(c) = self.first
                && !sticky
            {
                at = (at..s.len()).find(|&i| s.at(i) as u32 == c)?;
            }
            if let Some(end) = m.run(0, at, 0) {
                m.caps[0] = at;
                m.caps[1] = end;
                return Some(m.caps.chunks(2).map(|c| (c[0] != NONE && c[1] != NONE).then(|| (c[0], c[1]))).collect());
            }
            if sticky || m.steps > MAX_STEPS {
                return None;
            }
            m.unwind(0);
            at += if self.unicode && at < s.len() { s.code_point(at).1 } else { 1 };
        }
        None
    }
}

/// `\p{…}` tabloları; biçimi için bkz. tools/ozellik.pl
static PROPS: &[u8] = include_bytes!("ozellik.bin");

fn varint(at: &mut usize) -> usize {
    let (mut x, mut s) = (0, 0);
    loop {
        let b = PROPS[*at];
        *at += 1;
        x |= (b as usize & 127) << s;
        s += 7;
        if b < 128 {
            return x;
        }
    }
}

/// Bir özelliğin aralıkları (sonlar dahil). `kind`: g(enel), s(cript),
/// x (script uzantıları), b (iki değerli)
fn table(kind: &str, name: &str) -> Option<Vec<(u32, u32)>> {
    let mut at = 0;
    while at < PROPS.len() {
        let n = varint(&mut at);
        let names = core::str::from_utf8(&PROPS[at..at + n]).unwrap_or("");
        at += n;
        let len = varint(&mut at);
        let end = at + len;
        let mut l = names.split('|');
        if l.next() == Some(kind) && l.any(|x| x == name) {
            let mut out = Vec::new();
            let mut c = 0;
            while at < end {
                c += varint(&mut at) as u32;
                let a = c;
                c += varint(&mut at) as u32;
                out.push((a, c - 1));
            }
            return Some(out);
        }
        at = end;
    }
    None
}

fn property(s: &str) -> Option<Rc<[(u32, u32)]>> {
    let one = |l: Option<Vec<(u32, u32)>>| l.map(Rc::from);
    if let Some((k, v)) = s.split_once('=') {
        return match k {
            "Script" | "sc" => one(table("s", v)),
            "Script_Extensions" | "scx" => one(table("x", v).or_else(|| table("s", v))),
            "General_Category" | "gc" => category(v),
            _ => None,
        };
    }
    match s {
        "Any" => Some(Rc::from([(0, 0x10FFFF)])),
        "ASCII" => Some(Rc::from([(0, 127)])),
        "Assigned" => {
            let mut at = 0;
            let mut out = Vec::new();
            for (a, b) in table("g", "Cn")? {
                if a > at {
                    out.push((at, a - 1));
                }
                at = b + 1;
            }
            one(Some(out))
        }
        // Yalnızca belirtimin tanıdığı kısa adlar
        "Other_Alphabetic" | "Expands_On_NFC" => None,
        _ => category(s).or_else(|| one(table("b", s))),
    }
}

fn category(v: &str) -> Option<Rc<[(u32, u32)]>> {
    let group: &[&str] = match v {
        "L" | "Letter" => &["Lu", "Ll", "Lt", "Lm", "Lo"],
        "LC" | "Cased_Letter" => &["Lu", "Ll", "Lt"],
        "M" | "Mark" | "Combining_Mark" => &["Mn", "Mc", "Me"],
        "N" | "Number" => &["Nd", "Nl", "No"],
        "P" | "Punctuation" | "punct" => &["Pc", "Pd", "Pe", "Pf", "Pi", "Po", "Ps"],
        "S" | "Symbol" => &["Sc", "Sk", "Sm", "So"],
        "Z" | "Separator" => &["Zs", "Zl", "Zp"],
        "C" | "Other" => &["Cc", "Cf", "Cs", "Co", "Cn"],
        "cntrl" => &["Cc"],
        "digit" => &["Nd"],
        _ => return table("g", v).map(Rc::from),
    };
    let mut out: Vec<(u32, u32)> = group.iter().filter_map(|g| table("g", g)).flatten().collect();
    out.sort_unstable();
    Some(out.into())
}

fn within(t: &[(u32, u32)], c: u32) -> bool {
    let i = t.partition_point(|r| r.1 < c);
    t.get(i).is_some_and(|r| r.0 <= c)
}
