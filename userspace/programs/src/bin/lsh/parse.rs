//! lsh sözdizimi: sözcük çözümleyici ve özyinelemeli iniş ayrıştırıcısı.
//!
//! Desteklenen sözdizimi (POSIX kabuğunun büyük bölümü):
//! - tırnaklar: `'tek'`, `"çift"` (`$` ve `` ` `` genişletilir), `\` kaçış,
//!   satır sonunda `\` ile devam
//! - parametreler: `$AD`, `${AD}`, `$1`…, `$#`, `$@`, `$*`, `$?`, `$$`, `$!`,
//!   `${#AD}`, `${AD:-v}`, `${AD:=v}`, `${AD:+v}`, `${AD:?ileti}`,
//!   `${AD#d}`, `${AD##d}`, `${AD%d}`, `${AD%%d}`, `${AD/a/b}`, `${AD//a/b}`,
//!   `${AD:konum:uzunluk}`
//! - komut yerine koyma `$(…)` ve `` `…` ``, aritmetik `$((…))`
//! - yönlendirme: `<`, `>`, `>>`, `2>`, `2>&1`, `>&2`, `&>`, `<<SON` (belge
//!   içi metin, `<<-` sekmeleri atar), `<<<` (dize)
//! - `|`, `;`, `&&`, `||`, `&`, `!`, `{ …; }`, `( … )`, `(( … ))`
//! - `if/elif/else/fi`, `while`/`until … do … done`, `for … in … do … done`,
//!   `for ((i=0; i<n; i++))`, `case … in kalıp) … ;; esac`, işlevler
//!   (`ad() { … }`, `function ad { … }`)
//! - `#` yorumları, `*`, `?`, `[a-z]` jokerleri

use larp::dil;
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use larp::format;

/// Sözcüğün parçası; genişletme çalıştırma anında yapılır.
#[derive(Clone, Debug)]
pub enum Part {
    /// Düz metin (tırnaklı mı)
    Lit(String, bool),
    /// Tırnaksız joker (`*`, `?`, `[…]`)
    Glob(String),
    /// Parametre genişletme
    Param { name: String, op: Box<ParamOp>, quoted: bool },
    /// Komut yerine koyma (kaynak metni)
    Subst(String, bool),
    /// Aritmetik genişletme (ifade metni)
    Arith(String, bool),
    /// Sözcük başında `~`
    Tilde,
}

/// `${…}` işleçleri. `bool` alanı `:` biçimini (boş değeri de yok sayan)
/// ya da en uzun eşleşmeyi belirtir.
#[derive(Clone, Debug)]
pub enum ParamOp {
    None,
    Length,
    Default(Word, bool),
    Assign(Word, bool),
    Alt(Word, bool),
    Error(Word, bool),
    TrimPrefix(Word, bool),
    TrimSuffix(Word, bool),
    Replace(Word, Word, bool),
    Substr(String, Option<String>),
}

/// Bir sözcük (henüz genişletilmemiş).
#[derive(Clone, Debug, Default)]
pub struct Word {
    pub parts: Vec<Part>,
}

impl Word {
    /// Yalnızca düz metinse onu döner (takma ad ve atama algılama için).
    pub fn plain(&self) -> Option<String> {
        let mut s = String::new();
        for p in &self.parts {
            match p {
                Part::Lit(t, _) => s.push_str(t),
                _ => return None,
            }
        }
        Some(s)
    }

    /// Tırnaksız düz metin (ayrılmış sözcük denetimi).
    fn bare(&self) -> Option<&str> {
        match self.parts.as_slice() {
            [Part::Lit(t, false)] => Some(t),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirOp {
    /// `<`
    In,
    /// `>`
    Out,
    /// `>>`
    Append,
    /// `n>&m`, `n<&m`
    Dup,
    /// `&>` (çıkış + hata)
    Both,
    /// `<<` (hedef: metnin kendisi)
    HereDoc,
    /// `<<<`
    HereString,
}

#[derive(Clone, Debug)]
pub struct Redir {
    pub fd: usize,
    pub op: RedirOp,
    pub target: Word,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connector {
    /// `;` ya da satır sonu
    Always,
    /// `&&`
    IfOk,
    /// `||`
    IfFail,
}

#[derive(Clone, Debug)]
pub enum CmdKind {
    Simple { assigns: Vec<(String, Word)>, words: Vec<Word> },
    Group(List),
    Subshell(List),
    If { branches: Vec<(List, List)>, els: Option<List> },
    Loop { cond: List, body: List, until: bool },
    For { var: String, items: Option<Vec<Word>>, body: List },
    ForArith { init: String, cond: String, step: String, body: List },
    Case { word: Word, arms: Vec<(Vec<Word>, List)> },
    Arith(String),
    Func { name: String, body: Rc<Command> },
}

#[derive(Clone, Debug)]
pub struct Command {
    pub kind: CmdKind,
    pub redirs: Vec<Redir>,
    /// Kaynak metni (alt kabukta çalıştırmak ve iş listesi için)
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Pipeline {
    pub negate: bool,
    pub cmds: Vec<Command>,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct AndOr {
    pub items: Vec<(Connector, Pipeline)>,
    pub background: bool,
    pub text: String,
}

pub type List = Vec<AndOr>;

/// Ayrıştırma hatası
#[derive(Debug)]
pub enum Error {
    /// Girdi eksik (kapanmamış tırnak, `fi` bekleniyor…): devam satırı istenebilir
    Incomplete,
    Syntax(String),
}

// ───────────────────────────── Sözcük çözümleyici ─────────────────────────────

#[derive(Debug, Clone)]
enum Tok {
    Word(Word),
    /// `|`, `||`, `&&`, `;`, `;;`, `&`, `(`, `)`
    Op(&'static str),
    Newline,
    Redir(usize, RedirOp),
    /// `(( … ))`
    Arith(String),
}

struct Lexer {
    chars: Vec<char>,
    i: usize,
    /// Satır sonunda metni okunacak belge içi yönlendirmeler: (belirteç sırası, sekme at, ayraç, tırnaklı)
    pending_here: Vec<(usize, bool, String, bool)>,
}

fn is_op_char(c: char) -> bool {
    matches!(c, '|' | '&' | ';' | '<' | '>' | '(' | ')')
}

pub fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn is_name(s: &str) -> bool {
    let mut it = s.chars();
    it.next().is_some_and(|c| c.is_alphabetic() || c == '_') && it.all(is_name_char)
}

/// Biriken düz metni parça olarak ekler.
fn flush(parts: &mut Vec<Part>, lit: &mut String, quoted: bool) {
    if !lit.is_empty() {
        parts.push(Part::Lit(core::mem::take(lit), quoted));
    }
}

impl Lexer {
    fn new(s: &str) -> Lexer {
        Lexer { chars: s.chars().collect(), i: 0, pending_here: Vec::new() }
    }

    fn peek(&self, off: usize) -> Option<char> {
        self.chars.get(self.i + off).copied()
    }

    /// `open` karakterinden sonra eşleşen `close`'a kadar tarar (tırnak ve
    /// iç içe parantezler gözetilir). Sonuç: aradaki metin; `i` kapanıştan sonrasını gösterir.
    fn balanced(&mut self, open: char, close: char) -> Result<String, Error> {
        let start = self.i;
        let mut depth = 0usize;
        while let Some(c) = self.peek(0) {
            match c {
                '\\' => self.i += 2,
                '\'' => {
                    self.i += 1;
                    while self.peek(0).is_some_and(|c| c != '\'') {
                        self.i += 1;
                    }
                    if self.peek(0).is_none() {
                        return Err(Error::Incomplete);
                    }
                    self.i += 1;
                }
                '"' => {
                    self.i += 1;
                    while let Some(c) = self.peek(0) {
                        if c == '\\' {
                            self.i += 2;
                            continue;
                        }
                        if c == '"' {
                            break;
                        }
                        self.i += 1;
                    }
                    if self.peek(0).is_none() {
                        return Err(Error::Incomplete);
                    }
                    self.i += 1;
                }
                c if c == open => {
                    depth += 1;
                    self.i += 1;
                }
                c if c == close => {
                    if depth == 0 {
                        let s: String = self.chars[start..self.i].iter().collect();
                        self.i += 1;
                        return Ok(s);
                    }
                    depth -= 1;
                    self.i += 1;
                }
                _ => self.i += 1,
            }
        }
        Err(Error::Incomplete)
    }

    /// `((`'dan sonra eşleşen `))`'yi arar. Bulunamazsa (ör. iç içe alt
    /// kabuk) `None` ve konum değişmez.
    fn arith_body(&mut self) -> Option<String> {
        let start = self.i;
        let mut depth = 0usize;
        let mut j = start;
        while j < self.chars.len() {
            match self.chars[j] {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    if self.chars.get(j + 1) == Some(&')') {
                        let s: String = self.chars[start..j].iter().collect();
                        self.i = j + 2;
                        return Some(s);
                    }
                    return None;
                }
                ')' => depth -= 1,
                '\n' if depth == 0 => {}
                _ => {}
            }
            j += 1;
        }
        None
    }

    /// `$` sonrasını okur (i, `$`'dan sonrayı gösterir).
    fn dollar(&mut self, quoted: bool) -> Result<Part, Error> {
        match self.peek(0) {
            Some('(') if self.peek(1) == Some('(') => {
                let save = self.i;
                self.i += 2;
                if let Some(body) = self.arith_body() {
                    return Ok(Part::Arith(body, quoted));
                }
                self.i = save + 1;
                let body = self.balanced('(', ')')?;
                Ok(Part::Subst(body, quoted))
            }
            Some('(') => {
                self.i += 1;
                let body = self.balanced('(', ')')?;
                Ok(Part::Subst(body, quoted))
            }
            Some('{') => {
                self.i += 1;
                let body = self.balanced('{', '}')?;
                parse_param(&body, quoted)
            }
            Some(c @ ('?' | '$' | '#' | '@' | '*' | '!' | '-')) => {
                self.i += 1;
                Ok(Part::Param { name: String::from(c), op: Box::new(ParamOp::None), quoted })
            }
            Some(c) if c.is_ascii_digit() => {
                self.i += 1;
                Ok(Part::Param { name: String::from(c), op: Box::new(ParamOp::None), quoted })
            }
            Some(c) if is_name_char(c) => {
                let start = self.i;
                while self.peek(0).is_some_and(is_name_char) {
                    self.i += 1;
                }
                Ok(Part::Param { name: self.chars[start..self.i].iter().collect(), op: Box::new(ParamOp::None), quoted })
            }
            _ => Ok(Part::Lit(String::from("$"), quoted)),
        }
    }

    /// `` ` `` sonrasını kapanan `` ` ``'e kadar okur.
    fn backtick(&mut self) -> Result<String, Error> {
        let mut s = String::new();
        loop {
            match self.peek(0) {
                None => return Err(Error::Incomplete),
                Some('`') => {
                    self.i += 1;
                    return Ok(s);
                }
                Some('\\') if self.peek(1).is_some_and(|c| matches!(c, '`' | '\\' | '$')) => {
                    s.push(self.peek(1).unwrap());
                    self.i += 2;
                }
                Some(c) => {
                    s.push(c);
                    self.i += 1;
                }
            }
        }
    }

    /// Çift tırnak içi (`"` okunmuş).
    fn double_quoted(&mut self, parts: &mut Vec<Part>) -> Result<(), Error> {
        let mut lit = String::new();
        let mut any = false;
        loop {
            match self.peek(0) {
                None => return Err(Error::Incomplete),
                Some('"') => {
                    self.i += 1;
                    break;
                }
                Some('\\') if self.peek(1) == Some('\n') => self.i += 2,
                Some('\\') if self.peek(1).is_some_and(|n| matches!(n, '"' | '\\' | '$' | '`')) => {
                    lit.push(self.peek(1).unwrap());
                    self.i += 2;
                }
                Some('$') => {
                    self.i += 1;
                    flush(parts, &mut lit, true);
                    parts.push(self.dollar(true)?);
                    any = true;
                }
                Some('`') => {
                    self.i += 1;
                    flush(parts, &mut lit, true);
                    let s = self.backtick()?;
                    parts.push(Part::Subst(s, true));
                    any = true;
                }
                Some(c) => {
                    self.i += 1;
                    lit.push(c);
                }
            }
        }
        if lit.is_empty() && !any {
            parts.push(Part::Lit(String::new(), true));
        }
        flush(parts, &mut lit, true);
        Ok(())
    }

    /// Bir sözcük okur. `all`: boşluk ve işleç karakterleri de sözcüğe dahil
    /// (`${…}` içi için); `in_dq`: parçalar tırnaklı sayılır.
    fn word_ext(&mut self, all: bool, in_dq: bool) -> Result<Word, Error> {
        let mut parts: Vec<Part> = Vec::new();
        let mut lit = String::new();
        if !all
            && self.peek(0) == Some('~')
            && self.peek(1).is_none_or(|c| c == '/' || c.is_whitespace() || is_op_char(c))
        {
            self.i += 1;
            parts.push(Part::Tilde);
        }
        while let Some(c) = self.peek(0) {
            if !all && (c.is_whitespace() || is_op_char(c)) {
                break;
            }
            self.i += 1;
            match c {
                '\'' if !in_dq => {
                    flush(&mut parts, &mut lit, in_dq);
                    loop {
                        match self.peek(0) {
                            None => return Err(Error::Incomplete),
                            Some('\'') => {
                                self.i += 1;
                                break;
                            }
                            Some(c) => {
                                self.i += 1;
                                lit.push(c);
                            }
                        }
                    }
                    // Boş tırnak ('') de bir sözcük üretir.
                    parts.push(Part::Lit(core::mem::take(&mut lit), true));
                }
                '"' if !in_dq => {
                    flush(&mut parts, &mut lit, false);
                    self.double_quoted(&mut parts)?;
                }
                '\\' => match self.peek(0) {
                    Some('\n') => self.i += 1,
                    Some(n) => {
                        self.i += 1;
                        flush(&mut parts, &mut lit, in_dq);
                        parts.push(Part::Lit(String::from(n), true));
                    }
                    None if all => lit.push('\\'),
                    None => return Err(Error::Incomplete),
                },
                '$' => {
                    flush(&mut parts, &mut lit, in_dq);
                    parts.push(self.dollar(in_dq)?);
                }
                '`' => {
                    flush(&mut parts, &mut lit, in_dq);
                    let s = self.backtick()?;
                    parts.push(Part::Subst(s, in_dq));
                }
                '*' | '?' if !in_dq => {
                    flush(&mut parts, &mut lit, false);
                    parts.push(Part::Glob(String::from(c)));
                }
                '[' if !in_dq => {
                    // Kapanan `]` aynı sözcükteyse karakter sınıfı
                    let mut j = self.i;
                    if matches!(self.chars.get(j), Some('!' | '^')) {
                        j += 1;
                    }
                    if self.chars.get(j) == Some(&']') {
                        j += 1;
                    }
                    while j < self.chars.len()
                        && self.chars[j] != ']'
                        && !self.chars[j].is_whitespace()
                        && !is_op_char(self.chars[j])
                    {
                        j += 1;
                    }
                    if self.chars.get(j) == Some(&']') {
                        flush(&mut parts, &mut lit, false);
                        let class: String = self.chars[self.i - 1..=j].iter().collect();
                        self.i = j + 1;
                        parts.push(Part::Glob(class));
                    } else {
                        lit.push('[');
                    }
                }
                c => lit.push(c),
            }
        }
        flush(&mut parts, &mut lit, in_dq);
        Ok(Word { parts })
    }

    fn word(&mut self) -> Result<Word, Error> {
        self.word_ext(false, false)
    }

    fn tokens(&mut self) -> Result<Vec<(Tok, usize, usize)>, Error> {
        let mut out: Vec<(Tok, usize, usize)> = Vec::new();
        let mut here_next = false;
        let mut here_strip = false;
        loop {
            // Boşluk ve satır devamı
            loop {
                match self.peek(0) {
                    Some(c) if c.is_whitespace() && c != '\n' => self.i += 1,
                    Some('\\') if self.peek(1) == Some('\n') => self.i += 2,
                    _ => break,
                }
            }
            let start = self.i;
            let Some(c) = self.peek(0) else { break };
            if c == '#' {
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.i += 1;
                }
                continue;
            }
            if c == '\n' {
                self.i += 1;
                out.push((Tok::Newline, start, self.i));
                self.read_heredocs(&mut out)?;
                continue;
            }
            if here_next {
                // Belge içi metnin ayracı
                here_next = false;
                if is_op_char(c) {
                    return Err(Error::Syntax(String::from(dil!("`<<` sonrasında ayraç bekleniyordu", "delimiter expected after `<<`"))));
                }
                let w = self.word()?;
                let quoted = w.parts.iter().any(|p| matches!(p, Part::Lit(_, true)));
                let delim: String = w
                    .parts
                    .iter()
                    .map(|p| match p {
                        Part::Lit(t, _) => t.clone(),
                        Part::Glob(g) => g.clone(),
                        _ => String::new(),
                    })
                    .collect();
                self.pending_here.push((out.len(), here_strip, delim, quoted));
                out.push((Tok::Word(Word::default()), start, self.i));
                continue;
            }
            // n> / n< / n>> / n>&m
            if c.is_ascii_digit() {
                let mut j = self.i;
                while self.chars.get(j).is_some_and(char::is_ascii_digit) {
                    j += 1;
                }
                if matches!(self.chars.get(j), Some('<' | '>')) {
                    let fd: usize = self.chars[self.i..j].iter().collect::<String>().parse().unwrap_or(1);
                    self.i = j;
                    let op = self.redir_op();
                    if op == RedirOp::HereDoc {
                        here_next = true;
                        here_strip = self.strip_flag();
                    }
                    out.push((Tok::Redir(fd, op), start, self.i));
                    continue;
                }
            }
            let tok = match c {
                '|' if self.peek(1) == Some('|') => {
                    self.i += 2;
                    Tok::Op("||")
                }
                '|' => {
                    self.i += 1;
                    Tok::Op("|")
                }
                '&' if self.peek(1) == Some('&') => {
                    self.i += 2;
                    Tok::Op("&&")
                }
                '&' if self.peek(1) == Some('>') => {
                    self.i += 2;
                    if self.peek(0) == Some('>') {
                        self.i += 1;
                    }
                    Tok::Redir(1, RedirOp::Both)
                }
                '&' => {
                    self.i += 1;
                    Tok::Op("&")
                }
                ';' if self.peek(1) == Some(';') => {
                    self.i += 2;
                    Tok::Op(";;")
                }
                ';' => {
                    self.i += 1;
                    Tok::Op(";")
                }
                '(' if self.peek(1) == Some('(') => {
                    let save = self.i;
                    self.i += 2;
                    match self.arith_body() {
                        Some(body) => Tok::Arith(body),
                        None => {
                            self.i = save + 1;
                            Tok::Op("(")
                        }
                    }
                }
                '(' => {
                    self.i += 1;
                    Tok::Op("(")
                }
                ')' => {
                    self.i += 1;
                    Tok::Op(")")
                }
                '<' | '>' => {
                    let fd = if c == '<' { 0 } else { 1 };
                    let op = self.redir_op();
                    if op == RedirOp::HereDoc {
                        here_next = true;
                        here_strip = self.strip_flag();
                    }
                    Tok::Redir(fd, op)
                }
                _ => Tok::Word(self.word()?),
            };
            out.push((tok, start, self.i));
        }
        if here_next {
            return Err(Error::Syntax(String::from(dil!("`<<` sonrasında ayraç bekleniyordu", "delimiter expected after `<<`"))));
        }
        if !self.pending_here.is_empty() {
            return Err(Error::Incomplete);
        }
        Ok(out)
    }

    /// `<<-` mi? (`-` okunur)
    fn strip_flag(&mut self) -> bool {
        if self.peek(0) == Some('-') {
            self.i += 1;
            true
        } else {
            false
        }
    }

    /// Satır sonunda bekleyen belge içi metinleri okur.
    fn read_heredocs(&mut self, out: &mut [(Tok, usize, usize)]) -> Result<(), Error> {
        for (idx, strip, delim, quoted) in core::mem::take(&mut self.pending_here) {
            let mut body = String::new();
            let mut found = false;
            while self.i < self.chars.len() {
                let start = self.i;
                while self.peek(0).is_some_and(|c| c != '\n') {
                    self.i += 1;
                }
                let mut line: String = self.chars[start..self.i].iter().collect();
                let had_nl = self.peek(0) == Some('\n');
                if had_nl {
                    self.i += 1;
                }
                if strip {
                    line = String::from(line.trim_start_matches('\t'));
                }
                if line == delim {
                    found = true;
                    break;
                }
                if !had_nl {
                    // Dosya sonu: ayraç gelmedi
                    break;
                }
                body.push_str(&line);
                body.push('\n');
            }
            if !found {
                return Err(Error::Incomplete);
            }
            let w = if quoted {
                Word { parts: alloc::vec![Part::Lit(body, true)] }
            } else {
                heredoc_word(&body)?
            };
            out[idx].0 = Tok::Word(w);
        }
        Ok(())
    }

    /// `<`, `>`, `>>`, `>&`, `<&`, `<<`, `<<<` işlecini okur.
    fn redir_op(&mut self) -> RedirOp {
        let c = self.peek(0).unwrap();
        self.i += 1;
        if c == '<' {
            return match self.peek(0) {
                Some('<') if self.peek(1) == Some('<') => {
                    self.i += 2;
                    RedirOp::HereString
                }
                Some('<') => {
                    self.i += 1;
                    RedirOp::HereDoc
                }
                Some('&') => {
                    self.i += 1;
                    RedirOp::Dup
                }
                _ => RedirOp::In,
            };
        }
        match self.peek(0) {
            Some('>') => {
                self.i += 1;
                RedirOp::Append
            }
            Some('&') => {
                self.i += 1;
                RedirOp::Dup
            }
            Some('|') => {
                self.i += 1;
                RedirOp::Out
            }
            _ => RedirOp::Out,
        }
    }
}

/// Tırnaksız belge içi metin: `$`, `` ` `` ve `\$`, `` \` ``, `\\` işlenir.
fn heredoc_word(body: &str) -> Result<Word, Error> {
    let mut lx = Lexer::new(body);
    let mut parts = Vec::new();
    let mut lit = String::new();
    while let Some(c) = lx.peek(0) {
        lx.i += 1;
        match c {
            '\\' if lx.peek(0).is_some_and(|n| matches!(n, '$' | '`' | '\\')) => {
                lit.push(lx.peek(0).unwrap());
                lx.i += 1;
            }
            '\\' if lx.peek(0) == Some('\n') => lx.i += 1,
            '$' => {
                flush(&mut parts, &mut lit, true);
                parts.push(lx.dollar(true)?);
            }
            '`' => {
                flush(&mut parts, &mut lit, true);
                let s = lx.backtick()?;
                parts.push(Part::Subst(s, true));
            }
            c => lit.push(c),
        }
    }
    flush(&mut parts, &mut lit, true);
    if parts.is_empty() {
        parts.push(Part::Lit(String::new(), true));
    }
    Ok(Word { parts })
}

/// `${…}` içeriğini çözümler.
fn parse_param(body: &str, quoted: bool) -> Result<Part, Error> {
    let chars: Vec<char> = body.chars().collect();
    let bad = || Error::Syntax(dil!(format!("${{{body}}}: geçersiz genişletme" => "${{{body}}}: invalid expansion")));
    let sub_word = |s: &[char]| -> Result<Word, Error> {
        let text: String = s.iter().collect();
        let mut lx = Lexer::new(&text);
        lx.word_ext(true, quoted)
    };
    // Kırpma/değiştirme desenleri çift tırnak içinde de desendir (bash gibi)
    let pat_word = |s: &[char]| -> Result<Word, Error> {
        let text: String = s.iter().collect();
        let mut lx = Lexer::new(&text);
        lx.word_ext(true, false)
    };
    // ${#AD}: uzunluk
    if chars.len() > 1 && chars[0] == '#' {
        let name: String = chars[1..].iter().collect();
        if is_name(&name) || name.chars().all(|c| c.is_ascii_digit()) || matches!(name.as_str(), "@" | "*") {
            return Ok(Part::Param { name, op: Box::new(ParamOp::Length), quoted });
        }
        return Err(bad());
    }
    let mut i = 0;
    if chars.first().is_some_and(|c| matches!(c, '?' | '$' | '#' | '@' | '*' | '!' | '-')) {
        i = 1;
    } else if chars.first().is_some_and(char::is_ascii_digit) {
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
    } else {
        while i < chars.len() && is_name_char(chars[i]) {
            i += 1;
        }
    }
    if i == 0 {
        return Err(bad());
    }
    let name: String = chars[..i].iter().collect();
    let rest = &chars[i..];
    let op = match rest {
        [] => ParamOp::None,
        [':', '-', w @ ..] => ParamOp::Default(sub_word(w)?, true),
        ['-', w @ ..] => ParamOp::Default(sub_word(w)?, false),
        [':', '=', w @ ..] => ParamOp::Assign(sub_word(w)?, true),
        ['=', w @ ..] => ParamOp::Assign(sub_word(w)?, false),
        [':', '+', w @ ..] => ParamOp::Alt(sub_word(w)?, true),
        ['+', w @ ..] => ParamOp::Alt(sub_word(w)?, false),
        [':', '?', w @ ..] => ParamOp::Error(sub_word(w)?, true),
        ['?', w @ ..] => ParamOp::Error(sub_word(w)?, false),
        ['#', '#', w @ ..] => ParamOp::TrimPrefix(pat_word(w)?, true),
        ['#', w @ ..] => ParamOp::TrimPrefix(pat_word(w)?, false),
        ['%', '%', w @ ..] => ParamOp::TrimSuffix(pat_word(w)?, true),
        ['%', w @ ..] => ParamOp::TrimSuffix(pat_word(w)?, false),
        ['/', w @ ..] => {
            let (all, w) = match w {
                ['/', r @ ..] => (true, r),
                r => (false, r),
            };
            // Desen ile yenisini ayıran ilk kaçışsız `/`
            let mut j = 0;
            let mut sep = None;
            while j < w.len() {
                match w[j] {
                    '\\' => j += 2,
                    '/' => {
                        sep = Some(j);
                        break;
                    }
                    _ => j += 1,
                }
            }
            let (pat, rep) = match sep {
                Some(j) => (&w[..j], &w[j + 1..]),
                None => (w, &[][..]),
            };
            ParamOp::Replace(pat_word(pat)?, sub_word(rep)?, all)
        }
        [':', w @ ..] => {
            let s: String = w.iter().collect();
            match s.split_once(':') {
                Some((a, b)) => ParamOp::Substr(String::from(a), Some(String::from(b))),
                None => ParamOp::Substr(s, None),
            }
        }
        _ => return Err(bad()),
    };
    Ok(Part::Param { name, op: Box::new(op), quoted })
}

// ───────────────────────────── Ayrıştırıcı ─────────────────────────────

struct Parser {
    toks: Vec<(Tok, usize, usize)>,
    i: usize,
    src: Vec<char>,
}

const RESERVED: &[&str] = &[
    "if", "then", "elif", "else", "fi", "while", "until", "do", "done", "for", "in", "case", "esac", "{", "}", "!",
    "function",
];

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i).map(|t| &t.0)
    }

    fn peek_at(&self, off: usize) -> Option<&Tok> {
        self.toks.get(self.i + off).map(|t| &t.0)
    }

    fn pos(&self) -> usize {
        self.toks.get(self.i).map(|t| t.1).unwrap_or(self.src.len())
    }

    fn last_end(&self) -> usize {
        if self.i == 0 { 0 } else { self.toks[self.i - 1].2 }
    }

    fn text(&self, start: usize) -> String {
        let end = self.last_end().max(start);
        self.src[start..end].iter().collect()
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if *o == op)
    }

    /// Geçerli belirteç verilen ayrılmış sözcük mü?
    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Tok::Word(w)) if w.bare() == Some(kw))
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Some(Tok::Newline)) {
            self.i += 1;
        }
    }

    fn unexpected(&self) -> Error {
        match self.peek() {
            None => Error::Incomplete,
            Some(t) => Error::Syntax(dil!(format!("beklenmeyen {}" => "unexpected {}", describe(t)))),
        }
    }

    fn expect_kw(&mut self, kw: &str) -> Result<(), Error> {
        if self.is_kw(kw) {
            self.i += 1;
            Ok(())
        } else if self.peek().is_none() {
            Err(Error::Incomplete)
        } else {
            Err(Error::Syntax(dil!(format!("`{kw}` bekleniyordu, {} geldi" => "expected `{kw}`, got {}", describe(self.peek().unwrap())))))
        }
    }

    fn expect_op(&mut self, op: &str) -> Result<(), Error> {
        if self.is_op(op) {
            self.i += 1;
            Ok(())
        } else if self.peek().is_none() {
            Err(Error::Incomplete)
        } else {
            Err(Error::Syntax(dil!(format!("`{op}` bekleniyordu, {} geldi" => "expected `{op}`, got {}", describe(self.peek().unwrap())))))
        }
    }

    /// Liste: `terms` ayrılmış sözcüklerinden birine, `)`'ye, `;;`'a ya da sona kadar.
    fn list(&mut self, terms: &[&str]) -> Result<List, Error> {
        let mut list = List::new();
        loop {
            self.skip_newlines();
            match self.peek() {
                None => break,
                Some(Tok::Op(")" | ";;")) => break,
                Some(Tok::Word(w)) if w.bare().is_some_and(|b| terms.contains(&b)) => break,
                _ => {}
            }
            let start = self.pos();
            let mut ao = self.and_or()?;
            match self.peek() {
                Some(Tok::Op(";")) => self.i += 1,
                Some(Tok::Op("&")) => {
                    self.i += 1;
                    ao.background = true;
                    // `a & ;` de kabul edilir
                    if self.is_op(";") {
                        self.i += 1;
                    }
                }
                Some(Tok::Newline) | None | Some(Tok::Op(")" | ";;")) => {}
                Some(Tok::Word(w)) if w.bare().is_some_and(|b| terms.contains(&b)) => {}
                Some(_) => return Err(self.unexpected()),
            }
            ao.text = self.text(start);
            list.push(ao);
        }
        Ok(list)
    }

    fn and_or(&mut self) -> Result<AndOr, Error> {
        let mut items = Vec::new();
        let mut conn = Connector::Always;
        loop {
            let p = self.pipeline()?;
            items.push((conn, p));
            conn = if self.is_op("&&") {
                Connector::IfOk
            } else if self.is_op("||") {
                Connector::IfFail
            } else {
                break;
            };
            self.i += 1;
            self.skip_newlines();
        }
        Ok(AndOr { items, background: false, text: String::new() })
    }

    fn pipeline(&mut self) -> Result<Pipeline, Error> {
        let start = self.pos();
        let mut negate = false;
        while self.is_kw("!") {
            self.i += 1;
            negate = !negate;
        }
        let mut cmds = alloc::vec![self.command()?];
        while self.is_op("|") {
            self.i += 1;
            self.skip_newlines();
            cmds.push(self.command()?);
        }
        Ok(Pipeline { negate, cmds, text: self.text(start) })
    }

    /// Bileşik komuttan sonraki yönlendirmeler.
    fn redirs(&mut self, out: &mut Vec<Redir>) -> Result<(), Error> {
        while let Some(Tok::Redir(fd, op)) = self.peek().cloned() {
            self.i += 1;
            match self.peek().cloned() {
                Some(Tok::Word(target)) => {
                    self.i += 1;
                    out.push(Redir { fd, op, target });
                }
                None => return Err(Error::Incomplete),
                Some(_) => return Err(Error::Syntax(String::from(dil!("yönlendirmeden sonra dosya adı bekleniyordu", "file name expected after a redirection")))),
            }
        }
        Ok(())
    }

    fn command(&mut self) -> Result<Command, Error> {
        let start = self.pos();
        let kind = match self.peek().cloned() {
            None => return Err(Error::Incomplete),
            Some(Tok::Arith(s)) => {
                self.i += 1;
                CmdKind::Arith(s)
            }
            Some(Tok::Op("(")) => {
                self.i += 1;
                let l = self.list(&[])?;
                self.expect_op(")")?;
                CmdKind::Subshell(l)
            }
            Some(Tok::Word(w)) => match w.bare() {
                Some("{") => {
                    self.i += 1;
                    let l = self.list(&["}"])?;
                    self.expect_kw("}")?;
                    CmdKind::Group(l)
                }
                Some("if") => self.if_cmd()?,
                Some(k @ ("while" | "until")) => {
                    let until = k == "until";
                    self.i += 1;
                    let cond = self.list(&["do"])?;
                    self.expect_kw("do")?;
                    let body = self.list(&["done"])?;
                    self.expect_kw("done")?;
                    CmdKind::Loop { cond, body, until }
                }
                Some("for") => self.for_cmd()?,
                Some("case") => self.case_cmd()?,
                Some("function") => {
                    self.i += 1;
                    let name = match self.peek() {
                        Some(Tok::Word(w)) if w.bare().is_some_and(|n| !RESERVED.contains(&n)) => {
                            String::from(w.bare().unwrap())
                        }
                        _ => return Err(self.unexpected()),
                    };
                    self.i += 1;
                    if self.is_op("(") {
                        self.i += 1;
                        self.expect_op(")")?;
                    }
                    self.func_body(name, start)?
                }
                Some(k) if matches!(k, "then" | "elif" | "else" | "fi" | "do" | "done" | "esac" | "}" | "in") => {
                    return Err(Error::Syntax(dil!(format!("beklenmeyen `{k}`" => "unexpected `{k}`"))));
                }
                Some(name)
                    if matches!(self.peek_at(1), Some(Tok::Op("(")))
                        && matches!(self.peek_at(2), Some(Tok::Op(")"))) =>
                {
                    let name = String::from(name);
                    if !is_name(&name) && name.contains(['/', '=']) {
                        return Err(Error::Syntax(dil!(format!("`{name}`: geçersiz işlev adı" => "`{name}`: invalid function name"))));
                    }
                    self.i += 3;
                    self.func_body(name, start)?
                }
                _ => return self.simple(start),
            },
            Some(Tok::Redir(..)) => return self.simple(start),
            Some(t) => return Err(Error::Syntax(dil!(format!("beklenmeyen {}" => "unexpected {}", describe(&t))))),
        };
        let mut redirs = Vec::new();
        if !matches!(kind, CmdKind::Func { .. }) {
            self.redirs(&mut redirs)?;
        }
        Ok(Command { kind, redirs, text: self.text(start) })
    }

    fn func_body(&mut self, name: String, start: usize) -> Result<CmdKind, Error> {
        self.skip_newlines();
        let body = self.command()?;
        if matches!(body.kind, CmdKind::Simple { .. } | CmdKind::Func { .. }) {
            return Err(Error::Syntax(String::from(dil!("işlev gövdesi bileşik komut olmalı ({ … })", "a function body must be a compound command ({ … })"))));
        }
        let _ = start;
        Ok(CmdKind::Func { name, body: Rc::new(body) })
    }

    fn if_cmd(&mut self) -> Result<CmdKind, Error> {
        self.i += 1; // if
        let mut branches = Vec::new();
        let mut els = None;
        loop {
            let cond = self.list(&["then"])?;
            self.expect_kw("then")?;
            let body = self.list(&["elif", "else", "fi"])?;
            branches.push((cond, body));
            if self.is_kw("elif") {
                self.i += 1;
                continue;
            }
            if self.is_kw("else") {
                self.i += 1;
                els = Some(self.list(&["fi"])?);
            }
            self.expect_kw("fi")?;
            break;
        }
        Ok(CmdKind::If { branches, els })
    }

    fn for_cmd(&mut self) -> Result<CmdKind, Error> {
        self.i += 1; // for
        if let Some(Tok::Arith(s)) = self.peek().cloned() {
            self.i += 1;
            let parts: Vec<&str> = s.split(';').collect();
            if parts.len() != 3 {
                return Err(Error::Syntax(String::from(dil!("for ((başlangıç; koşul; adım)) bekleniyordu", "expected for ((start; condition; step))"))));
            }
            if self.is_op(";") {
                self.i += 1;
            }
            self.skip_newlines();
            self.expect_kw("do")?;
            let body = self.list(&["done"])?;
            self.expect_kw("done")?;
            return Ok(CmdKind::ForArith {
                init: String::from(parts[0]),
                cond: String::from(parts[1]),
                step: String::from(parts[2]),
                body,
            });
        }
        let var = match self.peek() {
            Some(Tok::Word(w)) if w.bare().is_some_and(is_name) => String::from(w.bare().unwrap()),
            None => return Err(Error::Incomplete),
            _ => return Err(Error::Syntax(String::from(dil!("for: değişken adı bekleniyordu", "for: variable name expected")))),
        };
        self.i += 1;
        self.skip_newlines();
        let mut items = None;
        if self.is_kw("in") {
            self.i += 1;
            let mut v = Vec::new();
            while let Some(Tok::Word(w)) = self.peek().cloned() {
                self.i += 1;
                v.push(w);
            }
            items = Some(v);
            match self.peek() {
                Some(Tok::Op(";")) | Some(Tok::Newline) => self.i += 1,
                None => return Err(Error::Incomplete),
                _ => return Err(self.unexpected()),
            }
        } else if self.is_op(";") {
            self.i += 1;
        }
        self.skip_newlines();
        self.expect_kw("do")?;
        let body = self.list(&["done"])?;
        self.expect_kw("done")?;
        Ok(CmdKind::For { var, items, body })
    }

    fn case_cmd(&mut self) -> Result<CmdKind, Error> {
        self.i += 1; // case
        let word = match self.peek().cloned() {
            Some(Tok::Word(w)) => w,
            None => return Err(Error::Incomplete),
            Some(_) => return Err(self.unexpected()),
        };
        self.i += 1;
        self.skip_newlines();
        self.expect_kw("in")?;
        let mut arms = Vec::new();
        loop {
            self.skip_newlines();
            if self.is_kw("esac") {
                self.i += 1;
                break;
            }
            if self.is_op("(") {
                self.i += 1;
            }
            let mut pats = Vec::new();
            loop {
                match self.peek().cloned() {
                    Some(Tok::Word(w)) => {
                        self.i += 1;
                        pats.push(w);
                    }
                    None => return Err(Error::Incomplete),
                    Some(_) => return Err(self.unexpected()),
                }
                if self.is_op("|") {
                    self.i += 1;
                    continue;
                }
                break;
            }
            self.expect_op(")")?;
            let body = self.list(&["esac"])?;
            arms.push((pats, body));
            if self.is_op(";;") {
                self.i += 1;
                continue;
            }
            self.skip_newlines();
            self.expect_kw("esac")?;
            break;
        }
        Ok(CmdKind::Case { word, arms })
    }

    fn simple(&mut self, start: usize) -> Result<Command, Error> {
        let mut assigns = Vec::new();
        let mut words: Vec<Word> = Vec::new();
        let mut redirs = Vec::new();
        loop {
            match self.peek().cloned() {
                Some(Tok::Word(w)) => {
                    self.i += 1;
                    if words.is_empty()
                        && let Some((name, value)) = split_assignment(&w)
                    {
                        assigns.push((name, value));
                        continue;
                    }
                    words.push(w);
                }
                Some(Tok::Redir(..)) => self.redirs(&mut redirs)?,
                _ => break,
            }
        }
        if words.is_empty() && redirs.is_empty() && assigns.is_empty() {
            return Err(self.unexpected());
        }
        Ok(Command { kind: CmdKind::Simple { assigns, words }, redirs, text: self.text(start) })
    }
}

/// `AD=değer` biçimindeki sözcüğü ayırır.
fn split_assignment(w: &Word) -> Option<(String, Word)> {
    let Some(Part::Lit(first, false)) = w.parts.first() else { return None };
    let (name, rest) = first.split_once('=')?;
    if !is_name(name) {
        return None;
    }
    let mut parts = Vec::new();
    if !rest.is_empty() {
        parts.push(Part::Lit(String::from(rest), false));
    }
    parts.extend(w.parts[1..].iter().cloned());
    Some((String::from(name), Word { parts }))
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Word(w) => match w.plain() {
            Some(p) => format!("`{p}`"),
            None => String::from(dil!("sözcük", "word")),
        },
        Tok::Op(o) => format!("`{o}`"),
        Tok::Newline => String::from(dil!("satır sonu", "end of line")),
        Tok::Redir(..) => String::from(dil!("yönlendirme", "redirection")),
        Tok::Arith(_) => String::from("`((`"),
    }
}

/// Bir metni (bir ya da daha çok satır) ayrıştırır.
pub fn parse(src: &str) -> Result<List, Error> {
    let mut lx = Lexer::new(src);
    let toks = lx.tokens()?;
    let mut p = Parser { toks, i: 0, src: lx.chars };
    let list = p.list(&[])?;
    if p.i < p.toks.len() {
        return Err(p.unexpected());
    }
    Ok(list)
}

pub use larp::glob::glob_match;
