//! Düzenli ifade motoru: geri izlemeli sanal makine.
//!
//! Genişletilmiş sözdizimi (`Regex::new`, grep -E ve sed -E): `.` `[...]`
//! `[^...]` `[[:alpha:]]` gibi sınıflar, `*` `+` `?` `{m}` `{m,}` `{m,n}`,
//! gruplar `( )`, seçenekler `|` (her düzeyde), `^` `$`, `\b` `\B`, `\d` `\w`
//! `\s` (ve büyükleri), geri başvurular `\1`..`\9`.
//!
//! Temel sözdizimi (`Regex::new_basic`, sed öntanımlısı): `\( \)`, `\{ \}`,
//! `\|`, `\+`, `\?` işleçtir; çıplak `( ) { } | + ?` düz karakterdir.
//!
//! Ziyaret edilen (komut, konum) çiftleri işaretlenir; geri başvuru yoksa
//! eşleştirme metin boyunda doğrusaldır ve boş döngülerde takılmaz.

use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone, Debug)]
enum Node {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Bol,
    Eol,
    WordB(bool),
    Backref(usize),
    Group(Box<Node>, usize),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, u32, Option<u32>),
}

use alloc::boxed::Box;

#[derive(Clone, Debug)]
enum Inst {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Bol,
    Eol,
    WordB(bool),
    Backref(usize),
    Save(usize),
    Split(usize, usize),
    Jmp(usize),
    Match,
}

#[derive(Clone, Debug)]
pub struct Regex {
    prog: Vec<Inst>,
    groups: usize,
    icase: bool,
    has_backref: bool,
}

struct Parser<'a> {
    c: Vec<char>,
    i: usize,
    basic: bool,
    groups: usize,
    _p: core::marker::PhantomData<&'a ()>,
}

const MAX_REPEAT: u32 = 1000;

fn class_named(name: &str) -> Option<Vec<(char, char)>> {
    Some(match name {
        "alpha" => vec![('a', 'z'), ('A', 'Z'), ('ç', 'ç'), ('ğ', 'ğ'), ('ı', 'ı'), ('ö', 'ö'), ('ş', 'ş'), ('ü', 'ü'), ('Ç', 'Ç'), ('Ğ', 'Ğ'), ('İ', 'İ'), ('Ö', 'Ö'), ('Ş', 'Ş'), ('Ü', 'Ü')],
        "digit" => vec![('0', '9')],
        "alnum" => vec![('a', 'z'), ('A', 'Z'), ('0', '9')],
        "upper" => vec![('A', 'Z')],
        "lower" => vec![('a', 'z')],
        "space" => vec![(' ', ' '), ('\t', '\r')],
        "blank" => vec![(' ', ' '), ('\t', '\t')],
        "punct" => vec![('!', '/'), (':', '@'), ('[', '`'), ('{', '~')],
        "xdigit" => vec![('0', '9'), ('a', 'f'), ('A', 'F')],
        "cntrl" => vec![('\0', '\x1f'), ('\x7f', '\x7f')],
        "print" => vec![(' ', '~')],
        "graph" => vec![('!', '~')],
        _ => return None,
    })
}

fn escape_class(c: char) -> Option<(Vec<(char, char)>, bool)> {
    Some(match c {
        'd' => (vec![('0', '9')], false),
        'D' => (vec![('0', '9')], true),
        'w' => (vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], false),
        'W' => (vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_')], true),
        's' => (vec![(' ', ' '), ('\t', '\r')], false),
        'S' => (vec![(' ', ' '), ('\t', '\r')], true),
        _ => return None,
    })
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }

    /// Sıradaki işleç mi (temel/genişletilmiş sözdizimine göre)
    fn is_op(&self, op: char) -> bool {
        if self.basic {
            self.peek() == Some('\\') && self.c.get(self.i + 1) == Some(&op)
        } else {
            self.peek() == Some(op)
        }
    }

    fn eat_op(&mut self, op: char) -> bool {
        if self.is_op(op) {
            self.i += if self.basic { 2 } else { 1 };
            true
        } else {
            false
        }
    }

    fn alt(&mut self) -> Result<Node, &'static str> {
        let mut branches = vec![self.concat()?];
        while self.eat_op('|') {
            branches.push(self.concat()?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap() } else { Node::Alt(branches) })
    }

    fn concat(&mut self) -> Result<Node, &'static str> {
        let mut items = Vec::new();
        while self.i < self.c.len() && !self.is_op('|') && !self.is_op(')') {
            let atom = self.atom(items.is_empty())?;
            items.push(self.repeat(atom)?);
        }
        Ok(Node::Concat(items))
    }

    fn repeat(&mut self, mut atom: Node) -> Result<Node, &'static str> {
        loop {
            let (min, max) = if self.peek() == Some('*') {
                self.i += 1;
                (0, None)
            } else if self.eat_op('+') {
                (1, None)
            } else if self.eat_op('?') {
                (0, Some(1))
            } else if self.is_op('{') {
                let save = self.i;
                self.eat_op('{');
                let num = |p: &mut Self| -> Option<u32> {
                    let s = p.i;
                    while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                        p.i += 1;
                    }
                    p.c[s..p.i].iter().collect::<alloc::string::String>().parse().ok()
                };
                let Some(lo) = num(self) else {
                    if self.basic {
                        return Err("geçersiz \\{ \\}");
                    }
                    // Genişletilmiş sözdiziminde sayı olmayan `{` düz karakter
                    self.i = save;
                    break;
                };
                let hi = if self.peek() == Some(',') {
                    self.i += 1;
                    if self.is_op('}') { None } else { Some(num(self).ok_or("geçersiz {m,n}")?) }
                } else {
                    Some(lo)
                };
                if !self.eat_op('}') {
                    return Err("kapanmamış {");
                }
                if hi.is_some_and(|h| h < lo) || lo > MAX_REPEAT || hi.is_some_and(|h| h > MAX_REPEAT) {
                    return Err("geçersiz yineleme sınırı");
                }
                (lo, hi)
            } else {
                break;
            };
            atom = Node::Repeat(Box::new(atom), min, max);
        }
        Ok(atom)
    }

    fn atom(&mut self, first: bool) -> Result<Node, &'static str> {
        if self.eat_op('(') {
            self.groups += 1;
            let idx = self.groups;
            let inner = self.alt()?;
            if !self.eat_op(')') {
                return Err("kapanmamış grup");
            }
            return Ok(Node::Group(Box::new(inner), idx));
        }
        let c = self.peek().ok_or("ifade eksik")?;
        self.i += 1;
        Ok(match c {
            '.' => Node::Any,
            '^' if first || !self.basic => Node::Bol,
            '$' if !self.basic || self.i == self.c.len() || self.is_op(')') || self.is_op('|') => Node::Eol,
            '[' => self.class()?,
            '*' if first => Node::Char('*'), // baştaki * düz karakter
            '*' | '+' | '?' if !self.basic => return Err("yinelenecek bir şey yok"),
            '\\' => {
                let e = self.peek().ok_or("sonda \\")?;
                self.i += 1;
                match e {
                    '1'..='9' => Node::Backref(e as usize - '0' as usize),
                    'b' => Node::WordB(true),
                    'B' => Node::WordB(false),
                    'n' => Node::Char('\n'),
                    't' => Node::Char('\t'),
                    _ => match escape_class(e) {
                        Some((r, neg)) => Node::Class(r, neg),
                        None => Node::Char(e),
                    },
                }
            }
            c => Node::Char(c),
        })
    }

    fn class(&mut self) -> Result<Node, &'static str> {
        let mut ranges = Vec::new();
        let neg = if self.peek() == Some('^') {
            self.i += 1;
            true
        } else {
            false
        };
        let mut first = true;
        loop {
            let c = self.peek().ok_or("kapanmamış [")?;
            if c == ']' && !first {
                self.i += 1;
                break;
            }
            first = false;
            if c == '[' && self.c.get(self.i + 1) == Some(&':') {
                let start = self.i + 2;
                let mut j = start;
                while j + 1 < self.c.len() && !(self.c[j] == ':' && self.c[j + 1] == ']') {
                    j += 1;
                }
                let name: alloc::string::String = self.c[start..j].iter().collect();
                ranges.extend(class_named(&name).ok_or("bilinmeyen karakter sınıfı")?);
                self.i = j + 2;
                continue;
            }
            self.i += 1;
            let lo = if c == '\\' {
                let e = self.peek().ok_or("kapanmamış [")?;
                self.i += 1;
                if let Some((r, false)) = escape_class(e) {
                    ranges.extend(r);
                    continue;
                }
                match e {
                    'n' => '\n',
                    't' => '\t',
                    e => e,
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.c.get(self.i + 1).is_some_and(|&n| n != ']') {
                self.i += 1;
                let hi = self.peek().unwrap();
                self.i += 1;
                if hi < lo {
                    return Err("ters aralık");
                }
                ranges.push((lo, hi));
            } else {
                ranges.push((lo, lo));
            }
        }
        Ok(Node::Class(ranges, neg))
    }
}

fn emit(n: &Node, p: &mut Vec<Inst>) {
    match n {
        Node::Char(c) => p.push(Inst::Char(*c)),
        Node::Any => p.push(Inst::Any),
        Node::Class(r, neg) => p.push(Inst::Class(r.clone(), *neg)),
        Node::Bol => p.push(Inst::Bol),
        Node::Eol => p.push(Inst::Eol),
        Node::WordB(b) => p.push(Inst::WordB(*b)),
        Node::Backref(i) => p.push(Inst::Backref(*i)),
        Node::Group(inner, idx) => {
            p.push(Inst::Save(idx * 2));
            emit(inner, p);
            p.push(Inst::Save(idx * 2 + 1));
        }
        Node::Concat(items) => items.iter().for_each(|i| emit(i, p)),
        Node::Alt(bs) => {
            let mut jumps = Vec::new();
            for (k, b) in bs.iter().enumerate() {
                if k + 1 < bs.len() {
                    let split = p.len();
                    p.push(Inst::Split(split + 1, 0));
                    emit(b, p);
                    jumps.push(p.len());
                    p.push(Inst::Jmp(0));
                    let next = p.len();
                    p[split] = Inst::Split(split + 1, next);
                } else {
                    emit(b, p);
                }
            }
            let end = p.len();
            for j in jumps {
                p[j] = Inst::Jmp(end);
            }
        }
        Node::Repeat(inner, min, max) => {
            for _ in 0..*min {
                emit(inner, p);
            }
            match max {
                None => {
                    // L: split body, out ; body ; jmp L
                    let l = p.len();
                    p.push(Inst::Split(l + 1, 0));
                    emit(inner, p);
                    p.push(Inst::Jmp(l));
                    let out = p.len();
                    p[l] = Inst::Split(l + 1, out);
                }
                Some(mx) => {
                    let mut splits = Vec::new();
                    for _ in *min..*mx {
                        splits.push(p.len());
                        p.push(Inst::Split(0, 0));
                        emit(inner, p);
                    }
                    let out = p.len();
                    for s in splits {
                        p[s] = Inst::Split(s + 1, out);
                    }
                }
            }
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Regex {
    /// Genişletilmiş sözdizimi
    pub fn new(pattern: &str, icase: bool) -> Result<Regex, &'static str> {
        Self::compile(pattern, icase, false)
    }

    /// Temel (POSIX BRE) sözdizimi
    pub fn new_basic(pattern: &str, icase: bool) -> Result<Regex, &'static str> {
        Self::compile(pattern, icase, true)
    }

    fn compile(pattern: &str, icase: bool, basic: bool) -> Result<Regex, &'static str> {
        let mut p = Parser { c: pattern.chars().collect(), i: 0, basic, groups: 0, _p: core::marker::PhantomData };
        let ast = p.alt()?;
        if p.i < p.c.len() {
            return Err("eşleşmeyen )");
        }
        let mut prog = vec![Inst::Save(0)];
        emit(&ast, &mut prog);
        prog.push(Inst::Save(1));
        prog.push(Inst::Match);
        if prog.len() > 100_000 {
            return Err("ifade çok büyük");
        }
        let has_backref = prog.iter().any(|i| matches!(i, Inst::Backref(_)));
        if prog.iter().any(|i| matches!(i, Inst::Backref(n) if *n > p.groups)) {
            return Err("geçersiz geri başvuru");
        }
        Ok(Regex { prog, groups: p.groups, icase, has_backref })
    }

    /// Grup sayısı (0. grup bütün eşleşme hariç)
    pub fn groups(&self) -> usize {
        self.groups
    }

    fn eq(&self, a: char, b: char) -> bool {
        a == b || self.icase && fold(a) == fold(b)
    }

    fn in_class(&self, c: char, ranges: &[(char, char)], neg: bool) -> bool {
        let hit = |c: char| ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi);
        let r = hit(c) || self.icase && (hit(fold(c)) || hit(upper(c)));
        r != neg
    }

    /// `start` konumunda başlayan eşleşmeyi dener (bayt konumları).
    fn run(&self, chars: &[(usize, char)], text_len: usize, start: usize, visited: &mut [u64]) -> Option<Vec<Option<usize>>> {
        let n = chars.len();
        let pos_byte = |k: usize| if k < n { chars[k].0 } else { text_len };
        let mut stack: Vec<(usize, usize, Vec<Option<usize>>)> = vec![(0, start, vec![None; 2 * (self.groups + 1)])];
        let width = n + 1;
        while let Some((mut pc, mut sp, mut caps)) = stack.pop() {
            loop {
                if !self.has_backref {
                    let key = pc * width + sp;
                    if visited[key / 64] >> (key % 64) & 1 == 1 {
                        break;
                    }
                    visited[key / 64] |= 1 << (key % 64);
                }
                match &self.prog[pc] {
                    Inst::Char(c) => {
                        if sp < n && self.eq(chars[sp].1, *c) {
                            pc += 1;
                            sp += 1;
                        } else {
                            break;
                        }
                    }
                    Inst::Any => {
                        if sp < n && chars[sp].1 != '\n' {
                            pc += 1;
                            sp += 1;
                        } else {
                            break;
                        }
                    }
                    Inst::Class(r, neg) => {
                        if sp < n && self.in_class(chars[sp].1, r, *neg) {
                            pc += 1;
                            sp += 1;
                        } else {
                            break;
                        }
                    }
                    Inst::Bol => {
                        if sp == 0 || chars[sp - 1].1 == '\n' {
                            pc += 1;
                        } else {
                            break;
                        }
                    }
                    Inst::Eol => {
                        if sp == n || chars[sp].1 == '\n' {
                            pc += 1;
                        } else {
                            break;
                        }
                    }
                    Inst::WordB(want) => {
                        let before = sp > 0 && is_word(chars[sp - 1].1);
                        let after = sp < n && is_word(chars[sp].1);
                        if (before != after) == *want {
                            pc += 1;
                        } else {
                            break;
                        }
                    }
                    Inst::Backref(g) => {
                        let (Some(s), Some(e)) = (caps[g * 2], caps[g * 2 + 1]) else { break };
                        let len = e - s;
                        if sp + len <= n && (0..len).all(|k| self.eq(chars[sp + k].1, chars[s + k].1)) {
                            sp += len;
                            pc += 1;
                        } else {
                            break;
                        }
                    }
                    Inst::Save(slot) => {
                        caps[*slot] = Some(sp);
                        pc += 1;
                    }
                    Inst::Split(a, b) => {
                        stack.push((*b, sp, caps.clone()));
                        pc = *a;
                    }
                    Inst::Jmp(a) => pc = *a,
                    Inst::Match => {
                        return Some(caps.iter().map(|c| c.map(pos_byte)).collect());
                    }
                }
            }
        }
        None
    }

    /// `start` (bayt) konumundan itibaren ilk eşleşmenin grupları: 0 bütün
    /// eşleşme, 1.. gruplar; (başlangıç, bitiş) bayt konumları.
    pub fn captures_at(&self, text: &str, start: usize) -> Option<Vec<Option<(usize, usize)>>> {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let first = chars.iter().position(|&(b, _)| b >= start).unwrap_or(chars.len());
        let mut visited = vec![0u64; (self.prog.len() * (chars.len() + 1)).div_ceil(64)];
        for s in first..=chars.len() {
            if self.has_backref {
                visited.fill(0);
            }
            if let Some(caps) = self.run(&chars, text.len(), s, &mut visited) {
                return Some((0..=self.groups).map(|g| Some((caps[g * 2]?, caps[g * 2 + 1]?))).collect());
            }
        }
        None
    }

    /// İlk eşleşme (bayt konumları)
    pub fn find(&self, text: &str) -> Option<(usize, usize)> {
        self.find_at(text, 0)
    }

    pub fn find_at(&self, text: &str, start: usize) -> Option<(usize, usize)> {
        self.captures_at(text, start)?.first().copied().flatten()
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.find(text).is_some()
    }
}

/// Büyük/küçük harf katlama: Türkçe I/ı/İ/i hepsi eşdeğer sayılır
fn fold(c: char) -> char {
    match c {
        'İ' | 'ı' | 'I' => 'i',
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

fn upper(c: char) -> char {
    match c {
        'ı' | 'i' => 'I',
        _ => c.to_uppercase().next().unwrap_or(c),
    }
}
