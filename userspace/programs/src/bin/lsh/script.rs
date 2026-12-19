//! Betik dili: bileşik komutlar.
//!
//! Metin önce "deyimlere" bölünür: satır sonu ve `;` (tırnak, `$(...)` ve
//! yorum dışında) ayırıcıdır, `;;` ayrı bir deyim olarak kalır. Her deyimin
//! ilk sözcüğü anahtar sözcükse bileşik komut kurulur, değilse deyim olduğu
//! gibi `run_line`'a gider (boru hattı, `&&`, `||`, yönlendirme orada çözülür).
//!
//! ```text
//! if KOMUT; then ...; elif KOMUT; then ...; else ...; fi
//! while KOMUT; do ...; done        until KOMUT; do ...; done
//! for AD [in SÖZCÜK...]; do ...; done
//! case SÖZCÜK in DESEN|DESEN) ...;; *) ...;; esac
//! ad() { ...; }    function ad { ...; }    { ...; }
//! ```

use alloc::collections::VecDeque;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug)]
pub enum Node {
    /// Düz komut satırı (boru hattı, &&, || içerebilir)
    Line(String),
    /// (koşul, gövde) dalları ve isteğe bağlı `else`
    If(Vec<(Vec<Node>, Vec<Node>)>, Option<Vec<Node>>),
    /// `while` (until = false) ya da `until`
    Loop { until: bool, cond: Vec<Node>, body: Vec<Node> },
    /// `for AD in SÖZCÜKLER` (None: `"$@"`)
    For { var: String, words: Option<String>, body: Vec<Node> },
    /// `case SÖZCÜK in` ve (desenler, gövde) kolları
    Case { word: String, arms: Vec<(Vec<String>, Vec<Node>)> },
    /// İşlev tanımı
    Func(String, Rc<Vec<Node>>),
    /// `{ ...; }`
    Group(Vec<Node>),
}

#[derive(Debug)]
pub enum Error {
    /// Metin bitti ama bileşik komut kapanmadı (etkileşimli kipte devam satırı istenir)
    Incomplete,
    Syntax(String),
}

fn syntax(msg: &str) -> Error {
    Error::Syntax(String::from(msg))
}

const KEYWORDS: [&str; 15] =
    ["if", "then", "elif", "else", "fi", "while", "until", "do", "done", "for", "case", "esac", "{", "}", "function"];

/// `split` içindeki iç içe bağlamlar
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    /// Çift tırnak
    Dq,
    /// `$( ... )` (içindeki açık parantez sayısıyla)
    Sub(u32),
    /// Ters tırnak
    Bt,
}

/// Metni deyimlere böler.
fn split(text: &str) -> Result<VecDeque<String>, Error> {
    let c: Vec<char> = text.chars().collect();
    let mut out = VecDeque::new();
    let mut cur = String::new();
    let mut sq = false;
    let mut stack: Vec<Ctx> = Vec::new();
    let mut i = 0;
    fn push(out: &mut VecDeque<String>, cur: &mut String) {
        let t = cur.trim();
        if !t.is_empty() {
            out.push_back(String::from(t));
        }
        cur.clear();
    }
    while i < c.len() {
        let ch = c[i];
        if sq {
            cur.push(ch);
            sq = ch != '\'';
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < c.len() {
            if c[i + 1] != '\n' {
                cur.push(ch);
                cur.push(c[i + 1]);
            } // `\` + satır sonu: satır devamı
            i += 2;
            continue;
        }
        if ch == '$' && c.get(i + 1) == Some(&'(') && stack.last() != Some(&Ctx::Bt) {
            cur.push_str("$(");
            stack.push(Ctx::Sub(0));
            i += 2;
            continue;
        }
        let top = stack.last().copied();
        match (top, ch) {
            (Some(Ctx::Dq), '"') | (Some(Ctx::Bt), '`') => {
                stack.pop();
            }
            (Some(Ctx::Dq), '`') => stack.push(Ctx::Bt),
            (Some(Ctx::Dq | Ctx::Bt), _) => {}
            (_, '\'') => sq = true,
            (_, '"') => stack.push(Ctx::Dq),
            (_, '`') => stack.push(Ctx::Bt),
            (Some(Ctx::Sub(n)), '(') => *stack.last_mut().unwrap() = Ctx::Sub(n + 1),
            (Some(Ctx::Sub(0)), ')') => {
                stack.pop();
            }
            (Some(Ctx::Sub(n)), ')') => *stack.last_mut().unwrap() = Ctx::Sub(n - 1),
            (None, '#') if cur.chars().last().is_none_or(char::is_whitespace) => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            (None, ';' | '\n') => {
                push(&mut out, &mut cur);
                if ch == ';' && c.get(i + 1) == Some(&';') {
                    out.push_back(String::from(";;"));
                    i += 1;
                }
                i += 1;
                continue;
            }
            _ => {}
        }
        cur.push(ch);
        i += 1;
    }
    if sq || !stack.is_empty() {
        // Kapanmamış tırnak ya da parantez: etkileşimli kipte devam satırı
        return Err(Error::Incomplete);
    }
    push(&mut out, &mut cur);
    Ok(out)
}

/// İlk sözcüğü (tırnaklara uyarak) ve kalanı ayırır.
fn first_word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    let (mut sq, mut dq) = (false, false);
    for (i, ch) in s.char_indices() {
        match ch {
            '\'' if !dq => sq = !sq,
            '"' if !sq => dq = !dq,
            c if c.is_whitespace() && !sq && !dq => return (&s[..i], s[i..].trim_start()),
            _ => {}
        }
    }
    (s, "")
}

/// `ad()` ya da `ad ()` ile başlıyorsa (ad, kalan)
fn func_header(s: &str) -> Option<(&str, &str)> {
    let end = s.find('(')?;
    let name = s[..end].trim_end();
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    if name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let rest = s[end + 1..].trim_start().strip_prefix(')')?;
    Some((name, rest.trim_start()))
}

/// Tırnak dışındaki ilk `)` konumu (case deseni için)
fn pattern_end(s: &str) -> Option<usize> {
    let (mut sq, mut dq, mut esc) = (false, false, false);
    for (i, ch) in s.char_indices() {
        if esc {
            esc = false;
            continue;
        }
        match ch {
            '\\' => esc = true,
            '\'' if !dq => sq = !sq,
            '"' if !sq => dq = !dq,
            ')' if !sq && !dq => return Some(i),
            _ => {}
        }
    }
    None
}

struct Parser {
    segs: VecDeque<String>,
}

impl Parser {
    /// Sıradaki deyim; `then`/`do`/`else`/`{` sonrasında aynı deyimde komut
    /// varsa ayrılır (`then echo a` → `then`, `echo a`).
    fn next(&mut self) -> Option<String> {
        let s = self.segs.pop_front()?;
        let (w, rest) = first_word(&s);
        if matches!(w, "then" | "do" | "else" | "{") && !rest.is_empty() {
            let (w, rest) = (String::from(w), String::from(rest));
            self.segs.push_front(rest);
            return Some(w);
        }
        Some(s)
    }

    fn unget(&mut self, s: String) {
        self.segs.push_front(s);
    }

    /// Bitirici anahtar sözcüklerden birine kadar deyimleri okur; bitiriciyi döner.
    fn block(&mut self, ends: &[&str]) -> Result<(Vec<Node>, String), Error> {
        let mut nodes = Vec::new();
        loop {
            let Some(seg) = self.next() else {
                return if ends.is_empty() { Ok((nodes, String::new())) } else { Err(Error::Incomplete) };
            };
            let (w, rest) = first_word(&seg);
            if ends.contains(&w) {
                if !rest.is_empty() && w != "elif" {
                    return Err(Error::Syntax(alloc::format!("`{w}` sonrasında beklenmeyen: {rest}")));
                }
                if w == "elif" {
                    self.unget(String::from(rest));
                }
                return Ok((nodes, String::from(w)));
            }
            nodes.push(self.command(seg)?);
        }
    }

    fn command(&mut self, seg: String) -> Result<Node, Error> {
        let (w, rest) = first_word(&seg);
        let rest = String::from(rest);
        match w {
            "if" => {
                if rest.is_empty() {
                    return Err(syntax("`if` sonrasında komut bekleniyordu"));
                }
                self.unget(rest);
                let mut branches = Vec::new();
                loop {
                    let (cond, _) = self.block(&["then"])?;
                    let (body, end) = self.block(&["elif", "else", "fi"])?;
                    branches.push((cond, body));
                    match end.as_str() {
                        "elif" => continue,
                        "else" => {
                            let (e, _) = self.block(&["fi"])?;
                            return Ok(Node::If(branches, Some(e)));
                        }
                        _ => return Ok(Node::If(branches, None)),
                    }
                }
            }
            "while" | "until" => {
                if rest.is_empty() {
                    return Err(Error::Syntax(alloc::format!("`{w}` sonrasında komut bekleniyordu")));
                }
                self.unget(rest);
                let (cond, _) = self.block(&["do"])?;
                let (body, _) = self.block(&["done"])?;
                Ok(Node::Loop { until: w == "until", cond, body })
            }
            "for" => {
                let (var, after) = first_word(&rest);
                if var.is_empty() || !var.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    return Err(syntax("`for` sonrasında değişken adı bekleniyordu"));
                }
                let (kw, list) = first_word(after);
                let words = match kw {
                    "in" => Some(String::from(list)),
                    "" => None,
                    _ => return Err(syntax("`for AD` sonrasında `in` bekleniyordu")),
                };
                match self.next() {
                    Some(d) if d == "do" => {}
                    Some(_) => return Err(syntax("`for` için `do` bekleniyordu")),
                    None => return Err(Error::Incomplete),
                }
                let (body, _) = self.block(&["done"])?;
                Ok(Node::For { var: String::from(var), words, body })
            }
            "case" => {
                let (word, after) = first_word(&rest);
                let (kw, first) = first_word(after);
                if word.is_empty() {
                    return Err(syntax("`case` sonrasında sözcük bekleniyordu"));
                }
                if kw != "in" {
                    return Err(if kw.is_empty() && self.segs.is_empty() {
                        Error::Incomplete
                    } else {
                        syntax("`case SÖZCÜK` sonrasında `in` bekleniyordu")
                    });
                }
                if !first.is_empty() {
                    self.unget(String::from(first));
                }
                let mut arms = Vec::new();
                loop {
                    let Some(seg) = self.segs.pop_front() else { return Err(Error::Incomplete) };
                    if seg == "esac" {
                        break;
                    }
                    if seg == ";;" {
                        continue;
                    }
                    let s = seg.strip_prefix('(').unwrap_or(&seg);
                    let Some(end) = pattern_end(s) else {
                        return Err(Error::Syntax(alloc::format!("case deseni `)` ile bitmeli: {seg}")));
                    };
                    let pats: Vec<String> = s[..end].split('|').map(|p| String::from(p.trim())).collect();
                    let cmd = s[end + 1..].trim();
                    if !cmd.is_empty() {
                        self.unget(String::from(cmd));
                    }
                    let mut body = Vec::new();
                    loop {
                        let Some(seg) = self.next() else { return Err(Error::Incomplete) };
                        if seg == ";;" {
                            break;
                        }
                        if seg == "esac" {
                            self.unget(seg);
                            break;
                        }
                        body.push(self.command(seg)?);
                    }
                    arms.push((pats, body));
                }
                Ok(Node::Case { word: String::from(word), arms })
            }
            "{" => {
                let (body, _) = self.block(&["}"])?;
                Ok(Node::Group(body))
            }
            "function" => {
                let (name, after) = first_word(&rest);
                let after = after.strip_prefix("()").map(str::trim_start).unwrap_or(after);
                self.func(name, after)
            }
            "then" | "elif" | "else" | "fi" | "do" | "done" | "esac" | "}" | ";;" => {
                Err(Error::Syntax(alloc::format!("beklenmeyen `{w}`")))
            }
            _ => {
                if let Some((name, after)) = func_header(&seg) {
                    let (name, after) = (String::from(name), String::from(after));
                    return self.func(&name, &after);
                }
                // Sözdizimi hatası çalıştırmadan önce yakalanır (döngüde tekrar tekrar değil).
                crate::parse::parse(&seg).map_err(|e| Error::Syntax(String::from(e)))?;
                Ok(Node::Line(seg))
            }
        }
    }

    fn func(&mut self, name: &str, after: &str) -> Result<Node, Error> {
        if name.is_empty() || KEYWORDS.contains(&name) {
            return Err(syntax("geçersiz işlev adı"));
        }
        if !after.is_empty() {
            self.unget(String::from(after));
        }
        match self.next() {
            Some(b) if b == "{" => {}
            Some(_) => return Err(syntax("işlev gövdesi `{` ile başlamalı")),
            None => return Err(Error::Incomplete),
        }
        let (body, _) = self.block(&["}"])?;
        Ok(Node::Func(String::from(name), Rc::new(body)))
    }
}

/// Betik metnini ağaca çevirir.
pub fn parse(text: &str) -> Result<Vec<Node>, Error> {
    let mut p = Parser { segs: split(text)? };
    let (nodes, _) = p.block(&[])?;
    Ok(nodes)
}

impl Node {
    /// Düğümü yeniden betik metnine çevirir (alt kabuğa işlev aktarmak için).
    pub fn source(&self) -> String {
        fn block(nodes: &[Node]) -> String {
            let mut s = String::new();
            for n in nodes {
                s.push_str(&n.source());
                s.push('\n');
            }
            s
        }
        match self {
            Node::Line(l) => l.clone(),
            Node::Group(b) => alloc::format!("{{\n{}}}", block(b)),
            Node::Func(name, body) => alloc::format!("{name}() {{\n{}}}", block(body)),
            Node::If(branches, els) => {
                let mut s = String::new();
                for (i, (c, b)) in branches.iter().enumerate() {
                    s.push_str(if i == 0 { "if " } else { "elif " });
                    s.push_str(&block(c));
                    s.push_str("then\n");
                    s.push_str(&block(b));
                }
                if let Some(e) = els {
                    s.push_str("else\n");
                    s.push_str(&block(e));
                }
                s.push_str("fi");
                s
            }
            Node::Loop { until, cond, body } => {
                alloc::format!("{} {}do\n{}done", if *until { "until" } else { "while" }, block(cond), block(body))
            }
            Node::For { var, words, body } => match words {
                Some(w) => alloc::format!("for {var} in {w}\ndo\n{}done", block(body)),
                None => alloc::format!("for {var}\ndo\n{}done", block(body)),
            },
            Node::Case { word, arms } => {
                let mut s = alloc::format!("case {word} in\n");
                for (pats, body) in arms {
                    s.push_str(&pats.join("|"));
                    s.push_str(")\n");
                    s.push_str(&block(body));
                    s.push_str(";;\n");
                }
                s.push_str("esac");
                s
            }
        }
    }
}
