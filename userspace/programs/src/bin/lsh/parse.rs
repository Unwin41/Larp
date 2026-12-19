//! Komut satırı sözcük çözümleyicisi ve ayrıştırıcısı.
//!
//! Desteklenen sözdizimi:
//! - tırnaklar: `'tek'` (olduğu gibi), `"çift"` (`$` genişletilir), `\` kaçış
//! - değişkenler: `$AD`, `${AD}`, `$?`, `$$`; satır başında `~`
//! - yönlendirme: `<`, `>`, `>>`, `2>`, `2>>`, `2>&1`, `>&2`, `&>`
//! - boru hattı `|`, ardışık `;`, koşullu `&&` / `||`, arka plan `&`
//! - `#` ile başlayan yorumlar, `*` ve `?` joker karakterleri
//! - komut yerine koyma `$(...)` ve `` `...` ``, aritmetik `$((...))`
//! - tırnaksız değişken ve komut çıktıları boşluklardan sözcüklere bölünür

use alloc::string::String;
use alloc::vec::Vec;

/// Sözcüğün parçası; değişkenler çalıştırma anında genişletilir.
#[derive(Clone, Debug)]
pub enum Part {
    /// Düz metin (tırnaklı mı)
    Lit(String, bool),
    /// Tırnaksız joker karakter (`*` ya da `?`)
    Glob(char),
    /// Değişken (çift tırnak içinde mi)
    Var(String, bool),
    /// Komut yerine koyma: `$(...)` ya da `` `...` `` (çift tırnak içinde mi)
    Cmd(String, bool),
    /// Çalıştırılmış komut yerine koymanın çıktısı (tırnak içinde mi)
    Sub(String, bool),
    /// Aritmetik genişletme `$((...))`
    Arith(String),
    /// Satır başı `~`
    Tilde,
}

/// Bir sözcük (henüz genişletilmemiş).
#[derive(Clone, Debug, Default)]
pub struct Word {
    pub parts: Vec<Part>,
}

/// Genişletilmiş sözcük: metin ve (varsa) joker deseni.
#[derive(Clone, Debug, Default)]
pub struct Expanded {
    pub text: String,
    /// Tırnaksız `*`/`?` içeriyorsa desen (diğer joker karakterler `\` ile kaçışlı)
    pub pattern: Option<String>,
}

impl Word {
    pub fn expand(&self, vars: &impl Vars) -> Expanded {
        let mut text = String::new();
        let mut pat = String::new();
        let mut globby = false;
        for p in &self.parts {
            match p {
                Part::Lit(s, _) => {
                    text.push_str(s);
                    push_escaped(&mut pat, s);
                }
                Part::Glob(c) => {
                    globby = true;
                    text.push(*c);
                    pat.push(*c);
                }
                Part::Var(name, _) => {
                    let v = vars.get(name).unwrap_or_default();
                    text.push_str(&v);
                    push_escaped(&mut pat, &v);
                }
                Part::Sub(v, _) => {
                    text.push_str(v);
                    push_escaped(&mut pat, v);
                }
                Part::Cmd(..) => {}
                Part::Arith(e) => {
                    let v = arith_text(e, vars);
                    text.push_str(&v);
                    push_escaped(&mut pat, &v);
                }
                Part::Tilde => {
                    let h = vars.get("HOME").unwrap_or_else(|| String::from("/"));
                    text.push_str(&h);
                    push_escaped(&mut pat, &h);
                }
            }
        }
        Expanded { text, pattern: globby.then_some(pat) }
    }

    /// Sözcüğü alanlara genişletir: tırnaksız değişken ve komut çıktıları
    /// boşluklardan bölünür, `"$@"` her konumsal parametreyi ayrı alan yapar.
    /// Yalnızca boş tırnaksız değişkenden oluşan sözcük hiç alan üretmez.
    pub fn expand_fields(&self, vars: &impl Vars) -> Vec<Expanded> {
        struct Acc {
            fields: Vec<Expanded>,
            cur: Expanded,
            globby: bool,
            started: bool,
        }
        impl Acc {
            fn push_text(&mut self, s: &str, escaped: bool) {
                self.cur.text.push_str(s);
                if escaped {
                    push_escaped(self.cur.pattern.get_or_insert_with(String::new), s);
                } else {
                    self.cur.pattern.get_or_insert_with(String::new).push_str(s);
                }
                self.started = true;
            }
            fn end(&mut self) {
                if self.started {
                    let mut f = core::mem::take(&mut self.cur);
                    if !self.globby {
                        f.pattern = None;
                    }
                    self.fields.push(f);
                }
                self.cur = Expanded::default();
                self.globby = false;
                self.started = false;
            }
            /// Tırnaksız değer: boşluklar alan ayırır.
            fn push_split(&mut self, v: &str) {
                for (i, chunk) in v.split([' ', '\t', '\n']).enumerate() {
                    // Her ayırıcı o ana kadarki alanı bitirir (boşsa bir şey eklenmez).
                    if i > 0 {
                        self.end();
                    }
                    if !chunk.is_empty() {
                        self.push_text(chunk, true);
                    }
                }
            }
        }
        let mut a = Acc { fields: Vec::new(), cur: Expanded::default(), globby: false, started: false };
        for p in &self.parts {
            match p {
                Part::Lit(s, _) => a.push_text(s, true),
                Part::Glob(c) => {
                    a.globby = true;
                    let mut b = [0u8; 4];
                    a.push_text(c.encode_utf8(&mut b), false);
                }
                Part::Var(name, quoted) if name == "@" => {
                    let list = vars.list("@").unwrap_or_default();
                    for (i, v) in list.iter().enumerate() {
                        if i > 0 {
                            a.end();
                        }
                        if *quoted {
                            a.push_text(v, true);
                        } else {
                            a.push_split(v);
                        }
                    }
                }
                Part::Var(name, quoted) => {
                    let v = vars.get(name).unwrap_or_default();
                    if *quoted {
                        a.push_text(&v, true);
                    } else {
                        a.push_split(&v);
                    }
                }
                Part::Sub(v, quoted) => {
                    if *quoted {
                        a.push_text(v, true);
                    } else {
                        a.push_split(v);
                    }
                }
                Part::Cmd(..) => {}
                Part::Arith(e) => {
                    let v = arith_text(e, vars);
                    a.push_text(&v, true);
                }
                Part::Tilde => {
                    let h = vars.get("HOME").unwrap_or_else(|| String::from("/"));
                    a.push_text(&h, true);
                }
            }
        }
        a.end();
        a.fields
    }

    /// Henüz çalıştırılmamış komut yerine koyma içeriyor mu?
    pub fn has_cmd(&self) -> bool {
        self.parts.iter().any(|p| matches!(p, Part::Cmd(..)))
    }

    /// Tırnaksız düz metinse onu döner (takma ad ve atama algılama için).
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirOp {
    /// `<`
    In,
    /// `>`
    Out,
    /// `>>`
    Append,
    /// `n>&m`
    Dup,
    /// `&>` (çıkış + hata)
    Both,
}

#[derive(Clone, Debug)]
pub struct Redir {
    pub fd: usize,
    pub op: RedirOp,
    pub target: Word,
}

#[derive(Clone, Debug, Default)]
pub struct SimpleCommand {
    pub words: Vec<Word>,
    pub redirs: Vec<Redir>,
}

#[derive(Clone, Debug, Default)]
pub struct Pipeline {
    pub commands: Vec<SimpleCommand>,
    pub background: bool,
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

/// Çalıştırılacak sıra: her boru hattı, kendinden önceki bağlaçla.
pub type List = Vec<(Connector, Pipeline)>;

#[derive(Debug)]
enum Tok {
    Word(Word),
    Pipe,
    And,
    Or,
    Semi,
    Amp,
    Redir(usize, RedirOp),
}

/// Değişken değerlerini sağlayan arayüz.
pub trait Vars {
    fn get(&self, name: &str) -> Option<String>;
    /// Liste değerli özel değişkenler (`@`: konumsal parametreler)
    fn list(&self, _name: &str) -> Option<Vec<String>> {
        None
    }
}

/// `$((...))` sonucunu metne çevirir; hatada iletiyi stderr'e yazar ve "0" döner.
fn arith_text(e: &str, vars: &impl Vars) -> String {
    match crate::arith::eval(e, vars) {
        Ok(v) => alloc::format!("{v}"),
        Err(msg) => {
            larp::eprintln!("lsh: $(({e})): {msg}");
            String::from("0")
        }
    }
}

fn is_op_char(c: char) -> bool {
    matches!(c, '|' | '&' | ';' | '<' | '>')
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

struct Lexer {
    chars: Vec<char>,
    i: usize,
}

impl Lexer {
    fn peek(&self, off: usize) -> Option<char> {
        self.chars.get(self.i + off).copied()
    }

    /// `$` sonrasını okur (i, `$`'dan sonrayı gösterir).
    /// Kapanış parantezine kadar ham metni okur (iç içe parantez ve tırnaklar
    /// gözetilir). `i` açılış parantezinden sonrasını gösterir.
    fn until_close(&mut self) -> Result<String, &'static str> {
        let start = self.i;
        let mut depth = 1;
        let (mut sq, mut dq) = (false, false);
        while let Some(c) = self.peek(0) {
            self.i += 1;
            match c {
                '\\' if !sq => self.i += 1,
                '\'' if !dq => sq = !sq,
                '"' if !sq => dq = !dq,
                '(' if !sq && !dq => depth += 1,
                ')' if !sq && !dq => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(self.chars[start..self.i - 1].iter().collect());
                    }
                }
                _ => {}
            }
        }
        Err("kapanmamış parantez")
    }

    fn dollar(&mut self, quoted: bool) -> Result<Part, &'static str> {
        if self.peek(0) == Some('(') && self.peek(1) == Some('(') {
            self.i += 2;
            // İç parantez dengesi until_close'da; ardından ikinci `)` gelmeli.
            let inner = self.until_close()?;
            if self.peek(0) != Some(')') {
                return Err("`$((` için `))` bekleniyordu");
            }
            self.i += 1;
            return Ok(Part::Arith(inner));
        }
        if self.peek(0) == Some('(') {
            self.i += 1;
            return Ok(Part::Cmd(self.until_close()?, quoted));
        }
        Ok(match self.peek(0) {
            Some('{') => {
                let start = self.i + 1;
                let mut j = start;
                while j < self.chars.len() && self.chars[j] != '}' {
                    j += 1;
                }
                let name: String = self.chars[start..j].iter().collect();
                self.i = (j + 1).min(self.chars.len());
                Part::Var(name, quoted)
            }
            Some(c @ ('?' | '$' | '#' | '@' | '*' | '!')) => {
                self.i += 1;
                Part::Var(String::from(c), quoted)
            }
            Some(c) if c.is_ascii_digit() => {
                self.i += 1;
                Part::Var(String::from(c), quoted)
            }
            Some(c) if is_name_char(c) => {
                let start = self.i;
                while self.peek(0).is_some_and(is_name_char) {
                    self.i += 1;
                }
                Part::Var(self.chars[start..self.i].iter().collect(), quoted)
            }
            _ => Part::Lit(String::from("$"), false),
        })
    }

    /// Ters tırnak: `` `komut` `` (i, açılıştan sonrasını gösterir)
    fn backtick(&mut self, quoted: bool) -> Result<Part, &'static str> {
        let mut s = String::new();
        loop {
            match self.peek(0) {
                None => return Err("kapanmamış ters tırnak"),
                Some('`') => {
                    self.i += 1;
                    return Ok(Part::Cmd(s, quoted));
                }
                Some('\\') if self.peek(1).is_some() => {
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

    fn word(&mut self) -> Result<Word, &'static str> {
        let mut parts: Vec<Part> = Vec::new();
        let mut lit = String::new();
        // Biriken düz metni parça olarak ekler.
        fn flush(parts: &mut Vec<Part>, lit: &mut String, quoted: bool) {
            if !lit.is_empty() {
                parts.push(Part::Lit(core::mem::take(lit), quoted));
            }
        }
        if self.peek(0) == Some('~') && self.peek(1).is_none_or(|c| c == '/' || c.is_whitespace() || is_op_char(c)) {
            self.i += 1;
            parts.push(Part::Tilde);
        }
        while let Some(c) = self.peek(0) {
            if c.is_whitespace() || is_op_char(c) {
                break;
            }
            self.i += 1;
            match c {
                '\'' => {
                    flush(&mut parts, &mut lit, false);
                    loop {
                        match self.peek(0) {
                            None => return Err("kapanmamış tek tırnak"),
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
                '"' => {
                    flush(&mut parts, &mut lit, false);
                    let mut any = false;
                    loop {
                        match self.peek(0) {
                            None => return Err("kapanmamış çift tırnak"),
                            Some('"') => {
                                self.i += 1;
                                break;
                            }
                            Some('\\') if self.peek(1).is_some_and(|n| matches!(n, '"' | '\\' | '$' | '`')) => {
                                lit.push(self.peek(1).unwrap());
                                self.i += 2;
                            }
                            Some('$') => {
                                self.i += 1;
                                flush(&mut parts, &mut lit, true);
                                parts.push(self.dollar(true)?);
                                any = true;
                            }
                            Some('`') => {
                                self.i += 1;
                                flush(&mut parts, &mut lit, true);
                                parts.push(self.backtick(true)?);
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
                    flush(&mut parts, &mut lit, true);
                }
                '\\' => {
                    if let Some(n) = self.peek(0) {
                        self.i += 1;
                        flush(&mut parts, &mut lit, false);
                        parts.push(Part::Lit(String::from(n), true));
                    }
                }
                '$' => {
                    flush(&mut parts, &mut lit, false);
                    parts.push(self.dollar(false)?);
                }
                '`' => {
                    flush(&mut parts, &mut lit, false);
                    parts.push(self.backtick(false)?);
                }
                '*' | '?' => {
                    flush(&mut parts, &mut lit, false);
                    parts.push(Part::Glob(c));
                }
                c => lit.push(c),
            }
        }
        flush(&mut parts, &mut lit, false);
        Ok(Word { parts })
    }

    fn tokens(&mut self) -> Result<Vec<Tok>, &'static str> {
        let mut out = Vec::new();
        loop {
            while self.peek(0).is_some_and(char::is_whitespace) {
                self.i += 1;
            }
            let Some(c) = self.peek(0) else { break };
            // Yorum
            if c == '#' {
                break;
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
                    out.push(Tok::Redir(fd, op));
                    continue;
                }
            }
            match c {
                '|' if self.peek(1) == Some('|') => {
                    self.i += 2;
                    out.push(Tok::Or);
                }
                '|' => {
                    self.i += 1;
                    out.push(Tok::Pipe);
                }
                '&' if self.peek(1) == Some('&') => {
                    self.i += 2;
                    out.push(Tok::And);
                }
                '&' if self.peek(1) == Some('>') => {
                    self.i += 2;
                    out.push(Tok::Redir(1, RedirOp::Both));
                }
                '&' => {
                    self.i += 1;
                    out.push(Tok::Amp);
                }
                ';' => {
                    self.i += 1;
                    out.push(Tok::Semi);
                }
                '<' => {
                    let op = self.redir_op();
                    out.push(Tok::Redir(0, op));
                }
                '>' => {
                    let op = self.redir_op();
                    out.push(Tok::Redir(1, op));
                }
                _ => {
                    let w = self.word()?;
                    out.push(Tok::Word(w));
                }
            }
        }
        Ok(out)
    }

    /// `<`, `>`, `>>`, `>&` işlecini okur.
    fn redir_op(&mut self) -> RedirOp {
        let c = self.peek(0).unwrap();
        self.i += 1;
        if c == '<' {
            return RedirOp::In;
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
            _ => RedirOp::Out,
        }
    }
}

fn push_escaped_char(pat: &mut String, c: char) {
    if matches!(c, '*' | '?' | '\\') {
        pat.push('\\');
    }
    pat.push(c);
}

fn push_escaped(pat: &mut String, s: &str) {
    for c in s.chars() {
        push_escaped_char(pat, c);
    }
}

/// Boşlukla ayrılmış sözcükleri ayrıştırır (`for` listesi, `case` deseni).
/// İşleçler sözcük sayılmaz; yönlendirme ya da boru varsa hata döner.
pub fn parse_words(text: &str) -> Result<Vec<Word>, &'static str> {
    let mut lx = Lexer { chars: text.chars().collect(), i: 0 };
    let mut out = Vec::new();
    for t in lx.tokens()? {
        match t {
            Tok::Word(w) => out.push(w),
            _ => return Err("burada işleç kullanılamaz"),
        }
    }
    Ok(out)
}

/// Bir satırı çalıştırılabilir listeye çevirir.
pub fn parse(line: &str) -> Result<List, &'static str> {
    let mut lx = Lexer { chars: line.chars().collect(), i: 0 };
    let toks = lx.tokens()?;
    let mut list = List::new();
    let mut conn = Connector::Always;
    let mut pipeline = Pipeline::default();
    let mut cmd = SimpleCommand::default();
    let mut it = toks.into_iter().peekable();

    fn finish_cmd(p: &mut Pipeline, c: &mut SimpleCommand) -> Result<(), &'static str> {
        if c.words.is_empty() && c.redirs.is_empty() {
            return Err("boş komut");
        }
        p.commands.push(core::mem::take(c));
        Ok(())
    }

    while let Some(t) = it.next() {
        match t {
            Tok::Word(w) => cmd.words.push(w),
            Tok::Redir(fd, op) => match it.next() {
                Some(Tok::Word(target)) => cmd.redirs.push(Redir { fd, op, target }),
                _ => return Err("yönlendirmeden sonra dosya adı bekleniyordu"),
            },
            Tok::Pipe => finish_cmd(&mut pipeline, &mut cmd)?,
            Tok::Semi | Tok::Amp | Tok::And | Tok::Or => {
                let empty = cmd.words.is_empty() && cmd.redirs.is_empty() && pipeline.commands.is_empty();
                if empty {
                    // `;` tek başına ya da satır sonundaki `;` serbesttir.
                    if matches!(t, Tok::Semi) {
                        continue;
                    }
                    return Err("beklenmeyen işleç");
                }
                finish_cmd(&mut pipeline, &mut cmd)?;
                if matches!(t, Tok::Amp) {
                    pipeline.background = true;
                }
                list.push((conn, core::mem::take(&mut pipeline)));
                conn = match t {
                    Tok::And => Connector::IfOk,
                    Tok::Or => Connector::IfFail,
                    _ => Connector::Always,
                };
                if matches!(t, Tok::And | Tok::Or) && it.peek().is_none() {
                    return Err("işleçten sonra komut bekleniyordu");
                }
            }
        }
    }
    if !cmd.words.is_empty() || !cmd.redirs.is_empty() {
        pipeline.commands.push(cmd);
    } else if !pipeline.commands.is_empty() {
        return Err("`|` sonrasında komut bekleniyordu");
    }
    if !pipeline.commands.is_empty() {
        list.push((conn, pipeline));
    }
    Ok(list)
}

/// `*` ve `?` desen eşleme (`\` ile kaçış).
pub fn glob_match(pat: &[char], s: &[char]) -> bool {
    let (mut p, mut i) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while i < s.len() {
        if p < pat.len() {
            match pat[p] {
                '*' => {
                    star = Some((p, i));
                    p += 1;
                    continue;
                }
                '?' => {
                    p += 1;
                    i += 1;
                    continue;
                }
                '\\' if p + 1 < pat.len() && pat[p + 1] == s[i] => {
                    p += 2;
                    i += 1;
                    continue;
                }
                c if c != '\\' && c == s[i] => {
                    p += 1;
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some((sp, si)) => {
                p = sp + 1;
                i = si + 1;
                star = Some((sp, si + 1));
            }
            None => return false,
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}
