//! /bin/sed — akış düzenleyici.
//!
//! `sed 's/eski/yeni/g' dosya`, `sed -n '/desen/p'`, `sed -i 's/a/b/' dosya`,
//! `sed -E 's/([0-9]+)-([0-9]+)/\2-\1/'`, `sed '2,5d'`, `sed '$!N;s/\n/ /'`.
//!
//! Adresler: `N`, `$`, `/düzenli ifade/` (`I`: büyük/küçük harf duyarsız),
//! `\%düzenli ifade%`, `ilk~adım`, `a1,a2`, `a1,+N`, `0,/re/`, sonda `!`.
//! Komutlar: `s y p P d D n N g G h H x a i c = l q Q r w b t T : { }`.
//! Seçenekler: `-n`, `-e betik`, `-f dosya`, `-E`/`-r`, `-i[sonek]`, `-s`, `-z`.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::fs::File;
use larp::regex::Regex;
use larp::{cli, env, fs, io};

larp::main!(main);

#[derive(Clone)]
enum Addr {
    Line(usize),
    Last,
    Re(Option<Regex>),
    Step(usize, usize),
    /// `0,/re/`: aralık ilk satırda da biten bir desenle başlar
    Zero,
}

#[derive(Clone)]
enum Addr2 {
    A(Addr),
    Plus(usize),
    /// `a1,~N`: sonraki N'nin katına kadar
    Multiple(usize),
}

#[derive(Clone)]
enum Repl {
    Lit(String),
    Group(usize),
    Newline,
    /// `\U`, `\L`, `\E`, `\u`, `\l`
    Case(char),
}

#[derive(Clone)]
enum Kind {
    Block(usize),
    EndBlock,
    Subst { re: Option<Regex>, repl: Vec<Repl>, global: bool, nth: usize, print: bool, wfile: Option<usize> },
    Trans(Vec<char>, Vec<char>),
    Delete,
    DeleteFirst,
    Print,
    PrintFirst,
    Next,
    NextAppend,
    Quit(i32),
    QuitSilent(i32),
    Append(String),
    Insert(String),
    Change(String),
    LineNo,
    Hold,
    HoldAppend,
    Get,
    GetAppend,
    Exchange,
    Label,
    Branch(Option<String>, Option<usize>),
    BranchIfSub(Option<String>, Option<usize>),
    BranchIfNotSub(Option<String>, Option<usize>),
    List,
    ReadFile(String),
    WriteFile(usize),
    Zap,
}

#[derive(Clone)]
struct Cmd {
    a1: Option<Addr>,
    a2: Option<Addr2>,
    neg: bool,
    kind: Kind,
    label: Option<String>,
}

struct Compiler<'a> {
    c: Vec<char>,
    i: usize,
    ere: bool,
    cmds: Vec<Cmd>,
    blocks: Vec<usize>,
    wfiles: &'a mut Vec<(String, Option<File>)>,
}

type R<T> = Result<T, String>;

impl Compiler<'_> {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(|c| c == ' ' || c == '\t') {
            self.i += 1;
        }
    }

    fn number(&mut self) -> Option<usize> {
        let s = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        self.c[s..self.i].iter().collect::<String>().parse().ok()
    }

    /// Ayraçla sınırlanmış metni okur (`\ayraç` ayraç olur, `\n` satır sonu).
    fn delimited(&mut self, d: char, keep_escapes: bool) -> R<String> {
        let mut s = String::new();
        loop {
            let c = self.peek().ok_or_else(|| dil!(larp::format!("`{d}` ile kapanmamış ifade" => "expression not closed with `{d}`")))?;
            self.i += 1;
            if c == d {
                return Ok(s);
            }
            if c == '\\' {
                let n = self.peek().ok_or(dil!("ifade `\\` ile bitiyor", "expression ends with `\\`"))?;
                self.i += 1;
                if n == d {
                    s.push(d);
                } else if n == 'n' && !keep_escapes {
                    s.push('\n');
                } else {
                    s.push('\\');
                    s.push(n);
                }
                continue;
            }
            if c == '\n' && !keep_escapes {
                return Err(String::from(dil!("ifade içinde satır sonu", "newline inside the expression")));
            }
            s.push(c);
        }
    }

    fn regex(&mut self, src: &str, icase: bool) -> R<Option<Regex>> {
        if src.is_empty() {
            return Ok(None); // son kullanılan desen
        }
        // `\n` desen içinde satır sonu
        let src = src.replace("\\n", "\n");
        let r = if self.ere { Regex::new(&src, icase) } else { Regex::new_basic(&src, icase) };
        r.map(Some).map_err(|e| larp::format!("/{src}/: {e}"))
    }

    fn addr(&mut self) -> R<Option<Addr>> {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let n = self.number().unwrap_or(0);
                if self.peek() == Some('~') {
                    self.i += 1;
                    let step = self.number().unwrap_or(0);
                    return Ok(Some(Addr::Step(n, step)));
                }
                Ok(Some(if n == 0 { Addr::Zero } else { Addr::Line(n) }))
            }
            Some('$') => {
                self.i += 1;
                Ok(Some(Addr::Last))
            }
            Some('/') | Some('\\') => {
                let d = if self.peek() == Some('\\') {
                    self.i += 1;
                    let d = self.peek().ok_or(dil!("`\\` sonrasında ayraç bekleniyordu", "delimiter expected after `\\`"))?;
                    self.i += 1;
                    d
                } else {
                    self.i += 1;
                    '/'
                };
                let src = self.delimited(d, true)?;
                let mut icase = false;
                while matches!(self.peek(), Some('I') | Some('M')) {
                    icase |= self.peek() == Some('I');
                    self.i += 1;
                }
                Ok(Some(Addr::Re(self.regex(&src, icase)?)))
            }
            _ => Ok(None),
        }
    }

    /// `a`, `i`, `c` metni: `a metin` ya da `a\` + satırlar (`\` ile devam).
    fn text_arg(&mut self) -> String {
        self.skip_ws();
        if self.peek() == Some('\\') {
            self.i += 1;
            if self.peek() == Some('\n') {
                self.i += 1;
            }
        }
        let mut s = String::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                '\\' => match self.peek() {
                    Some('\n') => {
                        self.i += 1;
                        s.push('\n');
                    }
                    Some('t') => {
                        self.i += 1;
                        s.push('\t');
                    }
                    Some(n) => {
                        self.i += 1;
                        s.push(n);
                    }
                    None => {}
                },
                '\n' => break,
                c => s.push(c),
            }
        }
        s
    }

    fn label_arg(&mut self) -> Option<String> {
        self.skip_ws();
        let s = self.i;
        while self.peek().is_some_and(|c| c != '\n' && c != ';' && c != '}') {
            self.i += 1;
        }
        let l: String = self.c[s..self.i].iter().collect::<String>().trim_end().into();
        (!l.is_empty()).then_some(l)
    }

    fn file_arg(&mut self) -> String {
        self.skip_ws();
        let s = self.i;
        while self.peek().is_some_and(|c| c != '\n') {
            self.i += 1;
        }
        self.c[s..self.i].iter().collect()
    }

    fn wfile(&mut self, name: String) -> usize {
        if let Some(i) = self.wfiles.iter().position(|(n, _)| *n == name) {
            return i;
        }
        let f = match name.as_str() {
            "/dev/stdout" | "/dev/stderr" => None,
            _ => Some(
                File::open_with(&name, larp::abi::open::WRITE | larp::abi::open::CREATE | larp::abi::open::TRUNCATE)
                    .unwrap_or_else(|e| cli::fail(larp::format_args!("{name}: {e}"))),
            ),
        };
        self.wfiles.push((name, f));
        self.wfiles.len() - 1
    }

    fn replacement(&self, s: &str) -> Vec<Repl> {
        let mut out = Vec::new();
        let mut lit = String::new();
        let mut it = s.chars().peekable();
        let flush = |lit: &mut String, out: &mut Vec<Repl>| {
            if !lit.is_empty() {
                out.push(Repl::Lit(core::mem::take(lit)));
            }
        };
        while let Some(c) = it.next() {
            match c {
                '&' => {
                    flush(&mut lit, &mut out);
                    out.push(Repl::Group(0));
                }
                '\\' => match it.next() {
                    Some(d @ '0'..='9') => {
                        flush(&mut lit, &mut out);
                        out.push(Repl::Group(d as usize - '0' as usize));
                    }
                    Some('n') => {
                        flush(&mut lit, &mut out);
                        out.push(Repl::Newline);
                    }
                    Some('t') => lit.push('\t'),
                    Some(k @ ('U' | 'L' | 'E' | 'u' | 'l')) => {
                        flush(&mut lit, &mut out);
                        out.push(Repl::Case(k));
                    }
                    Some('&') => lit.push('&'),
                    Some(o) => lit.push(o),
                    None => lit.push('\\'),
                },
                c => lit.push(c),
            }
        }
        flush(&mut lit, &mut out);
        out
    }

    fn compile(&mut self) -> R<()> {
        loop {
            // Ayraçlar ve boşluklar
            while self.peek().is_some_and(|c| c.is_whitespace() || c == ';') {
                self.i += 1;
            }
            let Some(_) = self.peek() else { break };
            if self.peek() == Some('#') {
                while self.peek().is_some_and(|c| c != '\n') {
                    self.i += 1;
                }
                continue;
            }
            let a1 = self.addr()?;
            let mut a2 = None;
            if a1.is_some() && self.peek() == Some(',') {
                self.i += 1;
                self.skip_ws();
                a2 = Some(match self.peek() {
                    Some('+') => {
                        self.i += 1;
                        Addr2::Plus(self.number().ok_or(dil!("`+` sonrasında sayı bekleniyordu", "number expected after `+`"))?)
                    }
                    Some('~') => {
                        self.i += 1;
                        Addr2::Multiple(self.number().ok_or(dil!("`~` sonrasında sayı bekleniyordu", "number expected after `~`"))?)
                    }
                    _ => Addr2::A(self.addr()?.ok_or(dil!("ikinci adres eksik", "second address missing"))?),
                });
            }
            if matches!(a1, Some(Addr::Zero)) && !matches!(a2, Some(Addr2::A(Addr::Re(_)))) {
                return Err(String::from(dil!("0 adresi yalnızca 0,/desen/ biçiminde kullanılabilir", "address 0 can only be used as 0,/pattern/")));
            }
            self.skip_ws();
            let mut neg = false;
            while self.peek() == Some('!') {
                neg = true;
                self.i += 1;
                self.skip_ws();
            }
            let c = self.peek().ok_or(dil!("komut eksik", "command missing"))?;
            self.i += 1;
            let mut label = None;
            let kind = match c {
                '{' => {
                    self.blocks.push(self.cmds.len());
                    Kind::Block(0)
                }
                '}' => {
                    let open = self.blocks.pop().ok_or(dil!("eşleşmeyen `}`", "unmatched `}`"))?;
                    let end = self.cmds.len();
                    self.cmds[open].kind = Kind::Block(end);
                    Kind::EndBlock
                }
                's' => {
                    let d = self.peek().ok_or(dil!("s: ayraç eksik", "s: delimiter missing"))?;
                    if d == '\n' || d == '\\' {
                        return Err(String::from(dil!("s: geçersiz ayraç", "s: invalid delimiter")));
                    }
                    self.i += 1;
                    let pat = self.delimited(d, true)?;
                    let rep = self.delimited(d, true)?;
                    let (mut global, mut nth, mut print, mut icase, mut wfile) = (false, 1, false, false, None);
                    loop {
                        match self.peek() {
                            Some('g') => global = true,
                            Some('p') => print = true,
                            Some('I') | Some('i') => icase = true,
                            Some('M') | Some('m') => {}
                            Some(d) if d.is_ascii_digit() => {
                                nth = self.number().unwrap_or(1).max(1);
                                continue;
                            }
                            Some('w') => {
                                self.i += 1;
                                let f = self.file_arg();
                                wfile = Some(self.wfile(f));
                                break;
                            }
                            _ => break,
                        }
                        self.i += 1;
                    }
                    let re = self.regex(&pat, icase)?;
                    let repl = self.replacement(&rep);
                    Kind::Subst { re, repl, global, nth, print, wfile }
                }
                'y' => {
                    let d = self.peek().ok_or(dil!("y: ayraç eksik", "y: delimiter missing"))?;
                    self.i += 1;
                    let a: Vec<char> = self.delimited(d, false)?.replace("\\\\", "\\").chars().collect();
                    let b: Vec<char> = self.delimited(d, false)?.replace("\\\\", "\\").chars().collect();
                    if a.len() != b.len() {
                        return Err(String::from(dil!("y: iki küme aynı uzunlukta olmalı", "y: both sets must have the same length")));
                    }
                    Kind::Trans(a, b)
                }
                'p' => Kind::Print,
                'P' => Kind::PrintFirst,
                'd' => Kind::Delete,
                'D' => Kind::DeleteFirst,
                'n' => Kind::Next,
                'N' => Kind::NextAppend,
                'g' => Kind::Get,
                'G' => Kind::GetAppend,
                'h' => Kind::Hold,
                'H' => Kind::HoldAppend,
                'x' => Kind::Exchange,
                'l' => Kind::List,
                'z' => Kind::Zap,
                '=' => Kind::LineNo,
                'q' | 'Q' => {
                    self.skip_ws();
                    let code = self.number().unwrap_or(0) as i32;
                    if c == 'q' { Kind::Quit(code) } else { Kind::QuitSilent(code) }
                }
                'a' => Kind::Append(self.text_arg()),
                'i' => Kind::Insert(self.text_arg()),
                'c' => Kind::Change(self.text_arg()),
                'r' => Kind::ReadFile(self.file_arg()),
                'w' => {
                    let f = self.file_arg();
                    Kind::WriteFile(self.wfile(f))
                }
                ':' => {
                    if a1.is_some() {
                        return Err(String::from(dil!(":etiket adres alamaz", ":label cannot have an address")));
                    }
                    label = Some(self.label_arg().ok_or(dil!("`:` sonrasında etiket bekleniyordu", "label expected after `:`"))?);
                    Kind::Label
                }
                'b' => Kind::Branch(self.label_arg(), None),
                't' => Kind::BranchIfSub(self.label_arg(), None),
                'T' => Kind::BranchIfNotSub(self.label_arg(), None),
                other => return Err(dil!(larp::format!("`{other}`: bilinmeyen komut" => "`{other}`: unknown command"))),
            };
            self.cmds.push(Cmd { a1, a2, neg, kind, label });
            // Komuttan sonra yalnızca boşluk, `;`, `}` ya da satır sonu gelebilir
            self.skip_ws();
            if matches!(self.cmds.last().map(|c| &c.kind), Some(Kind::Block(_))) {
                continue;
            }
            match self.peek() {
                None | Some(';') | Some('\n') | Some('}') | Some('#') => {}
                Some(o) => return Err(dil!(larp::format!("komuttan sonra beklenmeyen `{o}`" => "unexpected `{o}` after the command"))),
            }
        }
        if !self.blocks.is_empty() {
            return Err(String::from(dil!("kapanmamış `{`", "unclosed `{`")));
        }
        // Dal hedeflerini çöz
        let labels: Vec<(String, usize)> =
            self.cmds.iter().enumerate().filter_map(|(i, c)| c.label.clone().map(|l| (l, i))).collect();
        for c in self.cmds.iter_mut() {
            if let Kind::Branch(l, t) | Kind::BranchIfSub(l, t) | Kind::BranchIfNotSub(l, t) = &mut c.kind
                && let Some(name) = l
            {
                *t = Some(
                    labels.iter().find(|(n, _)| n == name).map(|(_, i)| *i).ok_or_else(|| dil!(larp::format!("`{name}`: etiket yok" => "`{name}`: no such label")))?,
                );
            }
        }
        Ok(())
    }
}

/// Girdi: dosyalar art arda (ya da `-s`/`-i` ile tek tek)
struct Input {
    files: Vec<String>,
    next_file: usize,
    lines: Option<io::Lines>,
    fd: Option<usize>,
    peeked: Option<String>,
    zero: bool,
    zbuf: Vec<String>,
    status: i32,
}

impl Input {
    fn raw_next(&mut self) -> Option<String> {
        loop {
            if self.zero {
                if let Some(l) = self.zbuf.pop() {
                    return Some(l);
                }
            } else if let Some(ls) = &mut self.lines
                && let Some(l) = ls.next()
            {
                return Some(l);
            }
            if let Some(fd) = self.fd.take()
                && fd != io::STDIN
            {
                let _ = larp::sys::close(fd);
            }
            self.lines = None;
            let f = self.files.get(self.next_file)?.clone();
            self.next_file += 1;
            let fd = if f == "-" {
                io::STDIN
            } else {
                match File::open(&f) {
                    Ok(file) => file.into_fd(),
                    Err(e) => {
                        cli::error(larp::format_args!("{f}: {e}"));
                        self.status = 2;
                        continue;
                    }
                }
            };
            self.fd = Some(fd);
            if self.zero {
                let data = io::read_to_end(fd).unwrap_or_default();
                let mut v: Vec<String> = String::from_utf8_lossy(&data).split('\0').map(String::from).collect();
                if v.last().is_some_and(String::is_empty) {
                    v.pop();
                }
                v.reverse();
                self.zbuf = v;
            } else {
                self.lines = Some(io::lines(fd));
            }
        }
    }

    fn next(&mut self) -> Option<String> {
        if let Some(l) = self.peeked.take() {
            return Some(l);
        }
        self.raw_next()
    }

    fn is_last(&mut self) -> bool {
        if self.peeked.is_none() {
            self.peeked = self.raw_next();
        }
        self.peeked.is_none()
    }
}

struct Sed {
    cmds: Vec<Cmd>,
    quiet: bool,
    zero: bool,
    /// Aralık durumu: komut başına (etkin mi, bitiş satırı)
    range: Vec<(bool, usize)>,
    hold: String,
    line_no: usize,
    last_re: Option<Regex>,
    out: String,
    wfiles: Vec<(String, Option<File>)>,
}

fn apply_case(s: &str, mode: char, one: &mut Option<char>) -> String {
    let mut o = String::new();
    for c in s.chars() {
        let c2: String = match one.take() {
            Some('u') => c.to_uppercase().collect(),
            Some('l') => c.to_lowercase().collect(),
            _ => match mode {
                'U' => c.to_uppercase().collect(),
                'L' => c.to_lowercase().collect(),
                _ => String::from(c),
            },
        };
        o.push_str(&c2);
    }
    o
}

impl Sed {
    fn re_match(&mut self, re: &Option<Regex>, text: &str) -> bool {
        let r = match re {
            Some(r) => {
                self.last_re = Some(r.clone());
                r
            }
            None => match &self.last_re {
                Some(r) => r,
                None => cli::fail(dil!("önceki düzenli ifade yok", "no previous regular expression")),
            },
        };
        r.is_match(text)
    }

    fn addr_match(&mut self, a: &Addr, text: &str, input: &mut Input) -> bool {
        match a {
            Addr::Line(n) => self.line_no == *n,
            Addr::Last => input.is_last(),
            Addr::Re(re) => {
                let re = re.clone();
                self.re_match(&re, text)
            }
            Addr::Step(first, step) => {
                if *step == 0 {
                    self.line_no == *first
                } else {
                    self.line_no >= *first && (self.line_no - first) % step == 0
                }
            }
            Addr::Zero => false,
        }
    }

    fn selected(&mut self, idx: usize, text: &str, input: &mut Input) -> bool {
        let cmd = self.cmds[idx].clone();
        let m = match (&cmd.a1, &cmd.a2) {
            (None, _) => true,
            (Some(a1), None) => self.addr_match(a1, text, input),
            (Some(a1), Some(a2)) => {
                let (active, end) = self.range[idx];
                if active {
                    let done = match a2 {
                        Addr2::A(Addr::Line(n)) => self.line_no >= *n,
                        Addr2::A(a) => self.addr_match(a, text, input),
                        Addr2::Plus(_) | Addr2::Multiple(_) => self.line_no >= end,
                    };
                    if done {
                        self.range[idx].0 = false;
                    }
                    true
                } else {
                    let start = match a1 {
                        Addr::Zero => self.line_no == 1,
                        a => self.addr_match(a, text, input),
                    };
                    if start {
                        // Başlangıç satırında da bitebilir mi?
                        let (still, end) = match a2 {
                            Addr2::A(Addr::Line(n)) => (*n > self.line_no, 0),
                            Addr2::A(a) if matches!(a1, Addr::Zero) => (!self.addr_match(a, text, input), 0),
                            Addr2::A(_) => (true, 0),
                            Addr2::Plus(n) => (*n > 0, self.line_no + n),
                            Addr2::Multiple(n) => {
                                let e = if *n == 0 { self.line_no } else { self.line_no.div_ceil(*n) * n };
                                (e > self.line_no, e)
                            }
                        };
                        self.range[idx] = (still, end);
                    }
                    start
                }
            }
        };
        m != cmd.neg
    }

    fn emit(&mut self, s: &str) {
        self.out.push_str(s);
        self.out.push(if self.zero { '\0' } else { '\n' });
        if self.out.len() > 32 * 1024 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        let _ = io::write_all(io::STDOUT, self.out.as_bytes());
        self.out.clear();
    }

    fn write_to(&mut self, idx: usize, s: &str) {
        let mut line = String::from(s);
        line.push('\n');
        match &self.wfiles[idx] {
            (n, None) if n == "/dev/stderr" => {
                let _ = io::write_all(io::STDERR, line.as_bytes());
            }
            (_, None) => self.out.push_str(&line),
            (_, Some(f)) => {
                let _ = io::write_all(f.fd(), line.as_bytes());
            }
        }
    }

    fn substitute(&mut self, re: &Option<Regex>, repl: &[Repl], global: bool, nth: usize, ps: &mut String) -> bool {
        let r = match re {
            Some(r) => {
                self.last_re = Some(r.clone());
                r.clone()
            }
            None => match &self.last_re {
                Some(r) => r.clone(),
                None => cli::fail(dil!("önceki düzenli ifade yok", "no previous regular expression")),
            },
        };
        let chars: Vec<char> = ps.chars().collect();
        let mut out = String::new();
        let mut pos = 0;
        let mut count = 0;
        let mut done = false;
        let mut last_end = 0;
        while pos <= chars.len() {
            let Some(caps) = r.captures_chars(&chars, pos) else { break };
            let (s, e) = caps[0].unwrap();
            count += 1;
            if count >= nth && (global || count == nth) {
                out.extend(chars[last_end..s].iter());
                let mut mode = 'E';
                let mut one = None;
                for p in repl {
                    match p {
                        Repl::Lit(t) => out.push_str(&apply_case(t, mode, &mut one)),
                        Repl::Group(g) => {
                            if let Some(Some((a, b))) = caps.get(*g) {
                                let t: String = chars[*a..*b].iter().collect();
                                out.push_str(&apply_case(&t, mode, &mut one));
                            }
                        }
                        Repl::Newline => out.push('\n'),
                        Repl::Case(c @ ('u' | 'l')) => one = Some(*c),
                        Repl::Case(c) => mode = *c,
                    }
                }
                last_end = e;
                done = true;
                if !global {
                    break;
                }
            }
            // Boş eşleşmede bir karakter ilerle
            pos = if e > s { e } else { e + 1 };
            if e == s && count >= nth && global && s < chars.len() {
                // boş eşleşmeden sonraki karakter olduğu gibi kalır
            }
        }
        if done {
            out.extend(chars[last_end.min(chars.len())..].iter());
            *ps = out;
        }
        done
    }

    /// Bir girdiyi işler; çıkış kodu (q/Q ile) dönerse durulur.
    fn run(&mut self, input: &mut Input) -> Option<i32> {
        let mut ps = String::new();
        let mut reuse = false; // D: yeni satır okumadan yeniden başla
        loop {
            if !reuse {
                let Some(l) = input.next() else { break };
                ps = l;
                self.line_no += 1;
            }
            reuse = false;
            let mut appends: Vec<String> = Vec::new();
            let mut subst_flag = false;
            let mut pc = 0;
            let mut delete = false;
            let mut quit: Option<(i32, bool)> = None;
            while pc < self.cmds.len() {
                if !self.selected(pc, &ps.clone(), input) {
                    pc = match self.cmds[pc].kind {
                        Kind::Block(end) => end + 1,
                        _ => pc + 1,
                    };
                    continue;
                }
                let kind = self.cmds[pc].kind.clone();
                pc += 1;
                match kind {
                    Kind::Block(_) | Kind::EndBlock | Kind::Label => {}
                    Kind::Subst { re, repl, global, nth, print, wfile } => {
                        if self.substitute(&re, &repl, global, nth, &mut ps) {
                            subst_flag = true;
                            if print {
                                let p = ps.clone();
                                self.emit(&p);
                            }
                            if let Some(w) = wfile {
                                let p = ps.clone();
                                self.write_to(w, &p);
                            }
                        }
                    }
                    Kind::Trans(a, b) => {
                        ps = ps.chars().map(|c| a.iter().position(|&x| x == c).map(|i| b[i]).unwrap_or(c)).collect();
                    }
                    Kind::Print => {
                        let p = ps.clone();
                        self.emit(&p);
                    }
                    Kind::PrintFirst => {
                        let p = String::from(ps.split('\n').next().unwrap_or(""));
                        self.emit(&p);
                    }
                    Kind::Delete => {
                        delete = true;
                        break;
                    }
                    Kind::DeleteFirst => {
                        match ps.find('\n') {
                            Some(i) => {
                                ps = String::from(&ps[i + 1..]);
                                reuse = true;
                            }
                            None => delete = true,
                        }
                        break;
                    }
                    Kind::Next => {
                        if input.is_last() {
                            // Girdi bitti: otomatik yazdır ve çık
                            break;
                        }
                        if !self.quiet {
                            let p = ps.clone();
                            self.emit(&p);
                        }
                        for a in appends.drain(..) {
                            self.emit(&a);
                        }
                        ps = input.next().unwrap_or_default();
                        self.line_no += 1;
                    }
                    Kind::NextAppend => {
                        if input.is_last() {
                            break;
                        }
                        ps.push('\n');
                        ps.push_str(&input.next().unwrap_or_default());
                        self.line_no += 1;
                    }
                    Kind::Quit(c) => {
                        quit = Some((c, true));
                        break;
                    }
                    Kind::QuitSilent(c) => {
                        quit = Some((c, false));
                        break;
                    }
                    Kind::Append(t) => appends.push(t),
                    Kind::Insert(t) => self.emit(&t),
                    Kind::Change(t) => {
                        // Aralıkta yalnızca son satırda metin yazılır
                        let in_range = self.cmds[pc - 1].a2.is_some() && self.range[pc - 1].0;
                        if !in_range || self.cmds[pc - 1].neg {
                            self.emit(&t);
                        }
                        delete = true;
                        break;
                    }
                    Kind::LineNo => {
                        let n = larp::format!("{}", self.line_no);
                        self.out.push_str(&n);
                        self.out.push('\n');
                    }
                    Kind::Hold => self.hold = ps.clone(),
                    Kind::HoldAppend => {
                        self.hold.push('\n');
                        self.hold.push_str(&ps);
                    }
                    Kind::Get => ps = self.hold.clone(),
                    Kind::GetAppend => {
                        ps.push('\n');
                        ps.push_str(&self.hold);
                    }
                    Kind::Exchange => core::mem::swap(&mut ps, &mut self.hold),
                    Kind::Zap => ps.clear(),
                    Kind::List => {
                        let mut s = String::new();
                        for c in ps.chars() {
                            match c {
                                '\\' => s.push_str("\\\\"),
                                '\n' => s.push_str("\\n"),
                                '\t' => s.push_str("\\t"),
                                '\x07' => s.push_str("\\a"),
                                '\x08' => s.push_str("\\b"),
                                '\x0c' => s.push_str("\\f"),
                                '\r' => s.push_str("\\r"),
                                '\x0b' => s.push_str("\\v"),
                                c if (c as u32) < 32 || c as u32 == 127 => s.push_str(&larp::format!("\\{:03o}", c as u32)),
                                c => s.push(c),
                            }
                        }
                        s.push('$');
                        self.emit(&s);
                    }
                    Kind::ReadFile(f) => {
                        if let Ok(d) = fs::read(&f) {
                            let mut t = String::from_utf8_lossy(&d).into_owned();
                            if t.ends_with('\n') {
                                t.pop();
                            }
                            appends.push(t);
                        }
                    }
                    Kind::WriteFile(w) => {
                        let p = ps.clone();
                        self.write_to(w, &p);
                    }
                    Kind::Branch(_, t) => pc = t.map(|t| t + 1).unwrap_or(self.cmds.len()),
                    Kind::BranchIfSub(_, t) => {
                        if subst_flag {
                            subst_flag = false;
                            pc = t.map(|t| t + 1).unwrap_or(self.cmds.len());
                        }
                    }
                    Kind::BranchIfNotSub(_, t) => {
                        if !subst_flag {
                            pc = t.map(|t| t + 1).unwrap_or(self.cmds.len());
                        } else {
                            subst_flag = false;
                        }
                    }
                }
            }
            if !delete && !self.quiet && quit.is_none_or(|(_, print)| print) {
                let p = ps.clone();
                self.emit(&p);
            }
            for a in appends {
                self.emit(&a);
            }
            if let Some((code, _)) = quit {
                return Some(code);
            }
        }
        None
    }
}

fn main() -> i32 {
    let all = env::args();
    let mut script = String::new();
    let mut have_script = false;
    let mut files: Vec<String> = Vec::new();
    let (mut quiet, mut ere, mut separate, mut zero) = (false, false, false, false);
    let mut in_place: Option<String> = None;
    let mut i = 1;
    let mut only_files = false;
    while i < all.len() {
        let a = all[i];
        i += 1;
        if only_files || !a.starts_with('-') || a == "-" {
            files.push(String::from(a));
            continue;
        }
        match a {
            "--" => only_files = true,
            "-n" | "--quiet" | "--silent" => quiet = true,
            "-E" | "-r" | "--regexp-extended" => ere = true,
            "-s" | "--separate" => separate = true,
            "-z" | "--null-data" => zero = true,
            "-e" => {
                let s = all.get(i).unwrap_or_else(|| cli::fail(dil!("-e bir betik ister", "-e requires a script")));
                i += 1;
                if have_script {
                    script.push('\n');
                }
                script.push_str(s);
                have_script = true;
            }
            "-f" => {
                let f = all.get(i).unwrap_or_else(|| cli::fail(dil!("-f bir dosya ister", "-f requires a file")));
                i += 1;
                let d = fs::read(f).unwrap_or_else(|e| cli::fail(larp::format_args!("{f}: {e}")));
                if have_script {
                    script.push('\n');
                }
                script.push_str(&String::from_utf8_lossy(&d));
                have_script = true;
            }
            "-h" | "--help" => {
                cli::usage(dil!("[-n] [-E] [-i[sonek]] [-s] [-z] [-e betik | -f dosya | betik] [dosya...]", "[-n] [-E] [-i[suffix]] [-s] [-z] [-e script | -f file | script] [file...]"));
                dil!(larp::println!("Örnekler: sed 's/eski/yeni/g'  ·  sed -n '10,20p'  ·  sed '/^#/d'  ·  sed -i 's/a/b/' dosya" => "Examples: sed 's/old/new/g'  ·  sed -n '10,20p'  ·  sed '/^#/d'  ·  sed -i 's/a/b/' file"));
                return 0;
            }
            o if o.starts_with("-i") => {
                in_place = Some(String::from(&o[2..]));
                separate = true;
            }
            o if o.starts_with("-n") || o.starts_with("-E") => {
                // Birleşik: -nE
                for c in o[1..].chars() {
                    match c {
                        'n' => quiet = true,
                        'E' | 'r' => ere = true,
                        's' => separate = true,
                        'z' => zero = true,
                        _ => cli::fail(dil!(larp::format!("-{c}: bilinmeyen seçenek" => "-{c}: unknown option"))),
                    }
                }
            }
            o => cli::fail(dil!(larp::format!("{o}: bilinmeyen seçenek" => "{o}: unknown option"))),
        }
        let _ = &mut only_files;
    }
    if !have_script {
        if files.is_empty() {
            cli::fail(dil!("betik gerekli (sed 's/eski/yeni/' dosya)", "a script is required (sed 's/old/new/' file)"));
        }
        script = files.remove(0);
    }
    let mut wfiles = Vec::new();
    let mut comp = Compiler { c: script.chars().collect(), i: 0, ere, cmds: Vec::new(), blocks: Vec::new(), wfiles: &mut wfiles };
    if let Err(e) = comp.compile() {
        cli::fail(dil!(larp::format!("betik: {e}" => "script: {e}")));
    }
    let cmds = core::mem::take(&mut comp.cmds);
    let n = cmds.len();
    let mut sed = Sed {
        cmds,
        quiet,
        zero,
        range: alloc::vec![(false, 0); n],
        hold: String::new(),
        line_no: 0,
        last_re: None,
        out: String::new(),
        wfiles,
    };
    if files.is_empty() {
        if in_place.is_some() {
            cli::fail(dil!("-i için dosya gerekli", "-i requires a file"));
        }
        files.push(String::from("-"));
    }
    let groups: Vec<Vec<String>> = if separate { files.iter().map(|f| alloc::vec![f.clone()]).collect() } else { alloc::vec![files] };
    let mut status = 0;
    for g in groups {
        let target = g[0].clone();
        let mut input = Input { files: g, next_file: 0, lines: None, fd: None, peeked: None, zero, zbuf: Vec::new(), status: 0 };
        if separate {
            sed.line_no = 0;
            for r in sed.range.iter_mut() {
                *r = (false, 0);
            }
        }
        let q = sed.run(&mut input);
        status = status.max(input.status);
        if let Some(suffix) = &in_place {
            if input.status != 0 {
                sed.out.clear();
                continue;
            }
            if !suffix.is_empty() {
                let _ = fs::rename(&target, &larp::format!("{target}{suffix}"));
            }
            let tmp = larp::format!("{target}.sed-tmp");
            if let Err(e) = fs::write(&tmp, sed.out.as_bytes()) {
                cli::error(larp::format_args!("{tmp}: {e}"));
                status = 4;
            } else if let Err(e) = fs::rename(&tmp, &target) {
                cli::error(larp::format_args!("{target}: {e}"));
                status = 4;
            }
            sed.out.clear();
        } else {
            sed.flush();
        }
        if let Some(code) = q {
            io::flush();
            return code;
        }
    }
    io::flush();
    status
}
