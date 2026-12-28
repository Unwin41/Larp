//! Düzenli ifade motoru (geri izlemeli sanal makine, ziyaret kümesiyle
//! üstel patlama önlenir).
//!
//! Genişletilmiş sözdizimi (ERE, [`Regex::new`]): `.` `*` `+` `?` `{m,n}`
//! `^` `$` `|` `( )` `[abc]` `[^a-z]` `[[:alpha:]]`, kaçışlar `\d \D \w \W
//! \s \S \b \B \< \>` ve geri başvuru `\1`…`\9`.
//! Temel sözdizimi (BRE, [`Regex::new_basic`]; `sed` ve `grep -G`):
//! `\( \) \{ \} \| \+ \?` özeldir, yalın hâlleri düz karakterdir.
//!
//! Konumlar karakter indeksidir (bayt değil).

use crate::dil;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Debug)]
enum Inst {
    Char(char),
    Any,
    /// Aralıklar, olumsuz mu
    Class(Vec<(char, char)>, bool),
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Bol,
    Eol,
    WordB(bool),
    WordStart,
    WordEnd,
    Backref(usize),
    Match,
}

#[derive(Clone, Debug)]
enum Node {
    Char(char),
    Any,
    Class(Vec<(char, char)>, bool),
    Bol,
    Eol,
    WordB(bool),
    WordStart,
    WordEnd,
    Backref(usize),
    Group(Box<Node>, Option<usize>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    /// en az, en çok (None: sınırsız), açgözlü mü
    Repeat(Box<Node>, u32, Option<u32>, bool),
}

use alloc::boxed::Box;

/// Derlenmiş düzenli ifade
#[derive(Clone, Debug)]
pub struct Regex {
    prog: Vec<Inst>,
    groups: usize,
    icase: bool,
    /// Desen `^` ile başlıyor (yalnızca 0'dan denenir)
    anchored: bool,
    has_backref: bool,
}

struct Parser<'a> {
    c: &'a [char],
    i: usize,
    basic: bool,
    groups: usize,
}

fn class_escape(c: char) -> Option<(Vec<(char, char)>, bool)> {
    let word = alloc::vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_'), ('\u{80}', '\u{10FFFF}')];
    let space = alloc::vec![(' ', ' '), ('\t', '\r')];
    Some(match c {
        'd' => (alloc::vec![('0', '9')], false),
        'D' => (alloc::vec![('0', '9')], true),
        'w' => (word, false),
        'W' => (word, true),
        's' => (space, false),
        'S' => (space, true),
        _ => return None,
    })
}

fn posix_class(name: &str) -> Option<Vec<(char, char)>> {
    Some(match name {
        "alpha" => alloc::vec![('a', 'z'), ('A', 'Z'), ('\u{80}', '\u{10FFFF}')],
        "digit" => alloc::vec![('0', '9')],
        "alnum" => alloc::vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('\u{80}', '\u{10FFFF}')],
        "upper" => alloc::vec![('A', 'Z')],
        "lower" => alloc::vec![('a', 'z')],
        "space" => alloc::vec![(' ', ' '), ('\t', '\r')],
        "blank" => alloc::vec![(' ', ' '), ('\t', '\t')],
        "punct" => alloc::vec![('!', '/'), (':', '@'), ('[', '`'), ('{', '~')],
        "xdigit" => alloc::vec![('0', '9'), ('a', 'f'), ('A', 'F')],
        "cntrl" => alloc::vec![('\0', '\x1f'), ('\x7f', '\x7f')],
        "print" => alloc::vec![(' ', '~'), ('\u{a0}', '\u{10FFFF}')],
        "graph" => alloc::vec![('!', '~'), ('\u{a1}', '\u{10FFFF}')],
        _ => return None,
    })
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }

    /// Geçerli konumda (BRE'de `\` önekli) özel işleç var mı?
    fn at_op(&self, op: char) -> bool {
        if self.basic {
            self.peek() == Some('\\') && self.c.get(self.i + 1) == Some(&op)
        } else {
            self.peek() == Some(op)
        }
    }

    fn eat_op(&mut self, op: char) -> bool {
        if self.at_op(op) {
            self.i += if self.basic { 2 } else { 1 };
            true
        } else {
            false
        }
    }

    fn alt(&mut self) -> Result<Node, &'static str> {
        let mut alts = alloc::vec![self.concat()?];
        while self.eat_op('|') {
            alts.push(self.concat()?);
        }
        Ok(if alts.len() == 1 { alts.pop().unwrap() } else { Node::Alt(alts) })
    }

    fn concat(&mut self) -> Result<Node, &'static str> {
        let mut items = Vec::new();
        while self.i < self.c.len() && !self.at_op('|') && !self.at_op(')') {
            let atom = self.atom(items.is_empty())?;
            let atom = self.quantifiers(atom)?;
            items.push(atom);
        }
        Ok(Node::Concat(items))
    }

    fn quantifiers(&mut self, mut atom: Node) -> Result<Node, &'static str> {
        loop {
            let (min, max) = if self.peek() == Some('*') {
                self.i += 1;
                (0, None)
            } else if self.eat_op('+') {
                (1, None)
            } else if self.eat_op('?') {
                (0, Some(1))
            } else if self.at_op('{') {
                let save = self.i;
                self.eat_op('{');
                let num = |p: &mut Self| -> Option<u32> {
                    let s = p.i;
                    while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                        p.i += 1;
                    }
                    p.c[s..p.i].iter().collect::<String>().parse().ok()
                };
                let min = num(self);
                let max = if self.peek() == Some(',') {
                    self.i += 1;
                    num(self)
                } else {
                    min
                };
                if min.is_none() || !self.eat_op('}') {
                    if self.basic {
                        return Err(dil!("geçersiz \\{…\\}", "invalid \\{…\\}"));
                    }
                    // ERE'de `{` düz karakter olabilir
                    self.i = save;
                    return Ok(atom);
                }
                if max.is_some_and(|m| m < min.unwrap()) || min.unwrap() > 1000 {
                    return Err(dil!("geçersiz tekrar aralığı", "invalid repetition range"));
                }
                (min.unwrap(), max)
            } else {
                return Ok(atom);
            };
            // Tembel (`*?`) yalnızca ERE'de
            let greedy = !(!self.basic && self.peek() == Some('?') && {
                self.i += 1;
                true
            });
            atom = Node::Repeat(Box::new(atom), min, max, greedy);
        }
    }

    fn atom(&mut self, first: bool) -> Result<Node, &'static str> {
        if self.eat_op('(') {
            self.groups += 1;
            let g = self.groups;
            let inner = self.alt()?;
            if !self.eat_op(')') {
                return Err(dil!("kapanmamış grup", "unclosed group"));
            }
            return Ok(Node::Group(Box::new(inner), Some(g)));
        }
        let c = self.peek().ok_or(dil!("desen eksik", "incomplete pattern"))?;
        self.i += 1;
        Ok(match c {
            '.' => Node::Any,
            '^' if first || !self.basic => Node::Bol,
            '$' if !self.basic || self.i == self.c.len() || self.at_op(')') || self.at_op('|') => Node::Eol,
            '*' if first => Node::Char('*'),
            '*' | '+' | '?' if !self.basic => return Err(dil!("tekrar işlecinden önce ifade yok", "nothing before the repetition operator")),
            '[' => self.bracket()?,
            '\\' => {
                let e = self.peek().ok_or(dil!("desen `\\` ile bitiyor", "pattern ends with `\\`"))?;
                self.i += 1;
                if let Some((r, neg)) = class_escape(e) {
                    return Ok(Node::Class(r, neg));
                }
                match e {
                    'b' => Node::WordB(true),
                    'B' => Node::WordB(false),
                    '<' => Node::WordStart,
                    '>' => Node::WordEnd,
                    'n' => Node::Char('\n'),
                    't' => Node::Char('\t'),
                    '1'..='9' => {
                        let n = e as usize - '0' as usize;
                        if n > self.groups {
                            return Err(dil!("geçersiz geri başvuru", "invalid back-reference"));
                        }
                        Node::Backref(n)
                    }
                    c => Node::Char(c),
                }
            }
            c => Node::Char(c),
        })
    }

    fn bracket(&mut self) -> Result<Node, &'static str> {
        let mut neg = false;
        if self.peek() == Some('^') {
            neg = true;
            self.i += 1;
        }
        let mut ranges = Vec::new();
        let mut first = true;
        loop {
            let c = self.peek().ok_or(dil!("kapanmamış `[`", "unclosed `[`"))?;
            self.i += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            if c == '[' && self.peek() == Some(':') {
                let start = self.i + 1;
                let mut j = start;
                while j + 1 < self.c.len() && !(self.c[j] == ':' && self.c[j + 1] == ']') {
                    j += 1;
                }
                let name: String = self.c[start..j.min(self.c.len())].iter().collect();
                let r = posix_class(&name).ok_or(dil!("bilinmeyen [:sınıf:]", "unknown [:class:]"))?;
                ranges.extend(r);
                self.i = j + 2;
                continue;
            }
            let lo = if c == '\\' && !self.basic {
                let e = self.peek().ok_or(dil!("kapanmamış `[`", "unclosed `[`"))?;
                self.i += 1;
                if let Some((r, false)) = class_escape(e) {
                    ranges.extend(r);
                    continue;
                }
                match e {
                    'n' => '\n',
                    't' => '\t',
                    o => o,
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.c.get(self.i + 1).is_some_and(|&h| h != ']') {
                let hi = self.c[self.i + 1];
                self.i += 2;
                if hi < lo {
                    return Err(dil!("geçersiz aralık", "invalid range"));
                }
                ranges.push((lo, hi));
            } else {
                ranges.push((lo, lo));
            }
        }
        Ok(Node::Class(ranges, neg))
    }
}

struct Compiler {
    prog: Vec<Inst>,
}

impl Compiler {
    fn emit(&mut self, i: Inst) -> usize {
        self.prog.push(i);
        self.prog.len() - 1
    }

    fn node(&mut self, n: &Node) -> Result<(), &'static str> {
        if self.prog.len() > 50_000 {
            return Err(dil!("desen çok büyük", "pattern too large"));
        }
        match n {
            Node::Char(c) => {
                self.emit(Inst::Char(*c));
            }
            Node::Any => {
                self.emit(Inst::Any);
            }
            Node::Class(r, neg) => {
                self.emit(Inst::Class(r.clone(), *neg));
            }
            Node::Bol => {
                self.emit(Inst::Bol);
            }
            Node::Eol => {
                self.emit(Inst::Eol);
            }
            Node::WordB(b) => {
                self.emit(Inst::WordB(*b));
            }
            Node::WordStart => {
                self.emit(Inst::WordStart);
            }
            Node::WordEnd => {
                self.emit(Inst::WordEnd);
            }
            Node::Backref(k) => {
                self.emit(Inst::Backref(*k));
            }
            Node::Group(inner, g) => {
                if let Some(g) = g {
                    self.emit(Inst::Save(2 * g));
                    self.node(inner)?;
                    self.emit(Inst::Save(2 * g + 1));
                } else {
                    self.node(inner)?;
                }
            }
            Node::Concat(items) => {
                for it in items {
                    self.node(it)?;
                }
            }
            Node::Alt(alts) => {
                let mut jumps = Vec::new();
                for (k, a) in alts.iter().enumerate() {
                    if k + 1 < alts.len() {
                        let split = self.emit(Inst::Split(0, 0));
                        self.node(a)?;
                        jumps.push(self.emit(Inst::Jmp(0)));
                        let next = self.prog.len();
                        self.prog[split] = Inst::Split(split + 1, next);
                    } else {
                        self.node(a)?;
                    }
                }
                let end = self.prog.len();
                for j in jumps {
                    self.prog[j] = Inst::Jmp(end);
                }
            }
            Node::Repeat(inner, min, max, greedy) => {
                for _ in 0..*min {
                    self.node(inner)?;
                }
                match max {
                    None => {
                        // L: split body, end; body; jmp L
                        let l = self.emit(Inst::Split(0, 0));
                        self.node(inner)?;
                        self.emit(Inst::Jmp(l));
                        let end = self.prog.len();
                        self.prog[l] = if *greedy { Inst::Split(l + 1, end) } else { Inst::Split(end, l + 1) };
                    }
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.emit(Inst::Split(0, 0)));
                            self.node(inner)?;
                        }
                        let end = self.prog.len();
                        for s in splits {
                            self.prog[s] = if *greedy { Inst::Split(s + 1, end) } else { Inst::Split(end, s + 1) };
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn is_word(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || *c == '_')
}

fn lower(c: char) -> char {
    // Türkçe büyük İ/I için de makul davranış
    match c {
        'İ' => 'i',
        'I' => 'ı',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

fn eq_ci(a: char, b: char) -> bool {
    a == b || lower(a) == lower(b) || a.to_lowercase().eq(b.to_lowercase())
}

impl Regex {
    /// Genişletilmiş (ERE) sözdizimiyle derler.
    pub fn new(pattern: &str, icase: bool) -> Result<Regex, &'static str> {
        Self::compile(pattern, icase, false)
    }

    /// Temel (BRE) sözdizimiyle derler.
    pub fn new_basic(pattern: &str, icase: bool) -> Result<Regex, &'static str> {
        Self::compile(pattern, icase, true)
    }

    fn compile(pattern: &str, icase: bool, basic: bool) -> Result<Regex, &'static str> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut p = Parser { c: &chars, i: 0, basic, groups: 0 };
        let node = p.alt()?;
        if p.i < chars.len() {
            return Err(dil!("eşleşmeyen `)`", "unmatched `)`"));
        }
        let anchored = match &node {
            Node::Concat(items) => matches!(items.first(), Some(Node::Bol)),
            _ => false,
        };
        let mut c = Compiler { prog: Vec::new() };
        c.emit(Inst::Save(0));
        c.node(&node)?;
        c.emit(Inst::Save(1));
        c.emit(Inst::Match);
        let has_backref = c.prog.iter().any(|i| matches!(i, Inst::Backref(_)));
        Ok(Regex { prog: c.prog, groups: p.groups, icase, anchored, has_backref })
    }

    /// Grup sayısı (0. grup, eşleşmenin tamamı, hariç).
    pub fn groups(&self) -> usize {
        self.groups
    }

    /// Satırda eşleşme var mı; varsa (başlangıç, bitiş) karakter indeksleri.
    pub fn find(&self, text: &str) -> Option<(usize, usize)> {
        let chars: Vec<char> = text.chars().collect();
        self.find_chars(&chars, 0)
    }

    /// `start` karakterinden itibaren ilk eşleşme.
    pub fn find_chars(&self, chars: &[char], start: usize) -> Option<(usize, usize)> {
        let caps = self.captures_chars(chars, start)?;
        caps[0]
    }

    /// Eşleşme ve grupları: `caps[0]` tamamı, `caps[k]` k. grup.
    pub fn captures_chars(&self, chars: &[char], start: usize) -> Option<Vec<Option<(usize, usize)>>> {
        let nslots = 2 * (self.groups + 1);
        let width = chars.len() + 1;
        let mut visited = alloc::vec![0u64; (self.prog.len() * width).div_ceil(64)];
        let mut s = start;
        loop {
            if let Some(slots) = self.run(chars, s, nslots, &mut visited, width) {
                let mut caps = Vec::with_capacity(self.groups + 1);
                for g in 0..=self.groups {
                    caps.push(match (slots[2 * g], slots[2 * g + 1]) {
                        (Some(a), Some(b)) => Some((a, b)),
                        _ => None,
                    });
                }
                return Some(caps);
            }
            if self.anchored || s >= chars.len() {
                return None;
            }
            s += 1;
        }
    }

    fn run(&self, t: &[char], start: usize, nslots: usize, visited: &mut [u64], width: usize) -> Option<Vec<Option<usize>>> {
        // Yığın: (pc, konum) ya da kayıt geri alma (yuva, eski değer)
        enum Job {
            Try(usize, usize),
            Restore(usize, Option<usize>),
        }
        let mut slots: Vec<Option<usize>> = alloc::vec![None; nslots];
        let mut stack = alloc::vec![Job::Try(0, start)];
        while let Some(job) = stack.pop() {
            let (mut pc, mut pos) = match job {
                Job::Restore(slot, v) => {
                    slots[slot] = v;
                    continue;
                }
                Job::Try(pc, pos) => (pc, pos),
            };
            loop {
                // Geri başvurusuz desenlerde aynı (pc, konum) ikinci kez denenmez.
                let key = pc * width + pos;
                if visited[key / 64] & (1 << (key % 64)) != 0 {
                    break;
                }
                visited[key / 64] |= 1 << (key % 64);
                match &self.prog[pc] {
                    Inst::Match => return Some(slots),
                    Inst::Char(c) => {
                        match t.get(pos) {
                            Some(&x) if x == *c || (self.icase && eq_ci(x, *c)) => {}
                            _ => break,
                        }
                        pc += 1;
                        pos += 1;
                    }
                    Inst::Any => {
                        if pos >= t.len() || t[pos] == '\n' {
                            break;
                        }
                        pc += 1;
                        pos += 1;
                    }
                    Inst::Class(ranges, neg) => {
                        let Some(&x) = t.get(pos) else { break };
                        let hit = |c: char| ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi);
                        let mut m = hit(x);
                        if !m && self.icase {
                            m = x.to_lowercase().any(hit) || x.to_uppercase().any(hit);
                        }
                        if m == *neg {
                            break;
                        }
                        pc += 1;
                        pos += 1;
                    }
                    Inst::Split(a, b) => {
                        stack.push(Job::Try(*b, pos));
                        pc = *a;
                    }
                    Inst::Jmp(a) => pc = *a,
                    Inst::Save(k) => {
                        stack.push(Job::Restore(*k, slots[*k]));
                        slots[*k] = Some(pos);
                        pc += 1;
                    }
                    Inst::Bol => {
                        if pos != 0 {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::Eol => {
                        if pos != t.len() {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::WordB(want) => {
                        let at = is_word(pos.checked_sub(1).and_then(|p| t.get(p))) != is_word(t.get(pos));
                        if at != *want {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::WordStart => {
                        if is_word(pos.checked_sub(1).and_then(|p| t.get(p))) || !is_word(t.get(pos)) {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::WordEnd => {
                        if !is_word(pos.checked_sub(1).and_then(|p| t.get(p))) || is_word(t.get(pos)) {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::Backref(k) => {
                        let (Some(a), Some(b)) = (slots[2 * k], slots[2 * k + 1]) else { break };
                        let len = b - a;
                        if pos + len > t.len() {
                            break;
                        }
                        let ok = (0..len).all(|i| {
                            let (x, y) = (t[a + i], t[pos + i]);
                            x == y || (self.icase && eq_ci(x, y))
                        });
                        if !ok {
                            break;
                        }
                        // Geri başvuru ziyaret kümesini geçersiz kılar: sonraki
                        // konumlar farklı yakalamalarla yeniden denenebilmeli.
                        for v in visited.iter_mut() {
                            *v = 0;
                        }
                        pc += 1;
                        pos += len;
                    }
                }
            }
        }
        // Başarısız (pc, konum) durumları sonraki başlangıçta da başarısızdır;
        // geri başvuru varsa yakalamaya bağlı olduklarından temizlenir.
        if self.has_backref {
            for v in visited.iter_mut() {
                *v = 0;
            }
        }
        None
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.find(text).is_some()
    }
}
