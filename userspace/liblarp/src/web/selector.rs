//! CSS seçicileri: ayrıştırma ve belge ağacında eşleştirme.
//!
//! Etiket, `*`, `.sınıf`, `#kimlik`, `[öznitelik]`; torun, `>`, `+`, `~`
//! birleştiricileri; yapısal sözde sınıflar (`:first-child`, `:nth-child()`…),
//! `:not()`, `:is()`, `:where()`, `:has()` ve `::before`/`::after`. `:hover`,
//! `:focus` gibi durumlar belgenin `states` alanından okunur; tanınmayan
//! seçiciler kuralıyla atılır.
//!

use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub use super::html::HTML;
use super::html::{Document, Kind, NONE, NodeId};

pub fn tag(doc: &Document, n: NodeId) -> &str {
    doc.tag(n)
}

pub fn attr<'a>(doc: &'a Document, n: NodeId, name: &str) -> Option<&'a str> {
    doc.attr(n, name)
}

fn parent(doc: &Document, n: NodeId) -> Option<NodeId> {
    let p = doc.nodes[n].parent;
    (p != NONE && matches!(doc.nodes[p].kind, Kind::Element { .. })).then_some(p)
}

/// Öğelerin kardeşleri arasındaki sırası (1'den) ve sondan sırası
#[derive(Default)]
pub struct Order {
    pub first: Vec<u32>,
    pub last: Vec<u32>,
}

impl Order {
    pub fn new(doc: &Document) -> Order {
        let n = doc.nodes.len();
        let mut o = Order { first: alloc::vec![0; n], last: alloc::vec![0; n] };
        for p in 0..n {
            let els = || doc.children(p).iter().copied().filter(|&c| !doc.tag(c).is_empty());
            let total = els().count();
            for (i, c) in els().enumerate() {
                o.first[c] = i as u32 + 1;
                o.last[c] = (total - i) as u32;
            }
        }
        o
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Join {
    Descendant,
    Child,
    Next,
    Later,
}

#[derive(Debug)]
enum Pseudo {
    Root,
    /// an+b; sondan mı; aynı etiketliler arasında mı
    Nth { a: i32, b: i32, last: bool, of_type: bool },
    Only { of_type: bool },
    Empty,
    Link,
    Checked,
    Disabled,
    Enabled,
    Hover,
    Active,
    Focus,
    FocusWithin,
    FocusVisible,
    Target,
    /// Boş ve yer tutucusu görünen alan
    PlaceholderShown,
    Required(bool),
    ReadOnly(bool),
    /// Hiç doğru olmayan durumlar
    Never,
    Not(Vec<Selector>),
    Is(Vec<Selector>, bool),
    /// (öğeyle ilişki, aranan)
    Has(Vec<(Join, Selector)>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Generated {
    Before,
    After,
    Placeholder,
    /// İlerleme çubuğunun dolu bölümü
    Bar,
    /// `::details-content`
    Details,
}

#[derive(Debug, Default)]
pub struct Compound {
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
    /// (ad, işleç, değer, harf boyu önemsiz); işleç 0: yalnızca varlık
    attrs: Vec<(String, u8, String, bool)>,
    pseudos: Vec<Pseudo>,
}

/// Bileşikler sağdan sola; `join[i]`: i ile i+1 arasındaki birleştirici
#[derive(Debug, Default)]
pub struct Selector {
    pub parts: Vec<Compound>,
    join: Vec<Join>,
    pub generated: Option<Generated>,
}

/// Eşleştirmenin gereksindiği belge bilgisi
#[derive(Clone, Copy)]
pub struct Tree<'a> {
    pub doc: &'a Document,
    pub order: &'a Order,
}

impl Tree<'_> {
    /// Aynı etiketli kardeşler arasındaki sıra
    fn type_index(&self, n: NodeId, last: bool) -> u32 {
        let Some(p) = parent(self.doc, n) else { return 1 };
        let (tag, kids) = (self.doc.tag(n), self.doc.children(p));
        let Some(at) = kids.iter().position(|&c| c == n) else { return 1 };
        let same = |s: &[NodeId]| s.iter().filter(|&&c| self.doc.tag(c) == tag && self.order.first[c] > 0).count() as u32;
        1 + if last { same(&kids[at + 1..]) } else { same(&kids[..at]) }
    }

    fn index(&self, n: NodeId, last: bool, of_type: bool) -> u32 {
        if self.order.first[n] == 0 {
            1
        } else if of_type {
            self.type_index(n, last)
        } else if last {
            self.order.last[n]
        } else {
            self.order.first[n]
        }
    }

    /// `:has()`: öğeyle verilen ilişkideki bir öğe seçiciye uyuyor mu
    fn has(self, n: NodeId, j: Join, s: &Selector) -> bool {
        // Tek parçalı seçicide ilişki kesin denetlenir; uzun seçicide alt ağaca bakılır
        let single = s.parts.len() == 1;
        let is = |c: NodeId| !self.doc.tag(c).is_empty() && s.matches(self, c);
        let siblings = || {
            let kids = parent(self.doc, n).map_or(&[][..], |p| self.doc.children(p));
            let at = kids.iter().position(|&c| c == n).map_or(kids.len(), |p| p + 1);
            kids[at..].iter().copied().filter(|&c| !self.doc.tag(c).is_empty())
        };
        let deep = |root: NodeId| {
            let mut stack: Vec<NodeId> = self.doc.children(root).to_vec();
            let mut budget = 5000;
            while let Some(c) = stack.pop() {
                if is(c) {
                    return true;
                }
                budget -= 1;
                if budget == 0 {
                    return false;
                }
                stack.extend_from_slice(self.doc.children(c));
            }
            false
        };
        match j {
            Join::Descendant => deep(n),
            Join::Child if single => self.doc.children(n).iter().any(|&c| is(c)),
            Join::Child => deep(n),
            Join::Next if single => siblings().next().is_some_and(is),
            Join::Next => siblings().next().is_some_and(deep),
            Join::Later if single => siblings().any(is),
            Join::Later => siblings().any(deep),
        }
    }

    /// Önceki öğe kardeş
    fn previous(&self, n: NodeId) -> Option<NodeId> {
        if self.order.first[n] <= 1 {
            return None;
        }
        let kids = self.doc.children(self.doc.nodes[n].parent);
        let at = kids.iter().position(|&c| c == n)?;
        kids[..at].iter().rev().copied().find(|&c| !self.doc.tag(c).is_empty())
    }
}

impl Pseudo {
    /// Öğeye bağlı bir etkileşim durumu mu
    fn is_state(&self) -> bool {
        matches!(self, Pseudo::Hover | Pseudo::Active | Pseudo::Focus | Pseudo::FocusWithin | Pseudo::FocusVisible | Pseudo::Target)
    }

    fn inner(&self) -> impl Iterator<Item = &Selector> {
        let (l, h) = match self {
            Pseudo::Not(l) | Pseudo::Is(l, _) => (&l[..], &[][..]),
            Pseudo::Has(l) => (&[][..], &l[..]),
            _ => (&[][..], &[][..]),
        };
        l.iter().chain(h.iter().map(|s| &s.1))
    }

    fn matches(&self, t: Tree, n: NodeId) -> bool {
        match self {
            Pseudo::Root => n == HTML,
            Pseudo::Nth { a, b, last, of_type } => {
                let d = t.index(n, *last, *of_type) as i32 - b;
                if *a == 0 { d == 0 } else { d % a == 0 && d / a >= 0 }
            }
            Pseudo::Only { of_type } => t.index(n, false, *of_type) == 1 && t.index(n, true, *of_type) == 1,
            Pseudo::Empty => t.doc.children(n).iter().all(|&c| match &t.doc.nodes[c].kind {
                Kind::Text(s) => s.is_empty(),
                Kind::Comment(_) => true,
                _ => false,
            }),
            Pseudo::Link => matches!(tag(t.doc, n), "a" | "area") && attr(t.doc, n, "href").is_some(),
            Pseudo::Checked => matches!(tag(t.doc, n), "input" | "option") && t.doc.is_checked(n),
            Pseudo::Disabled => attr(t.doc, n, "disabled").is_some(),
            Pseudo::Enabled => matches!(tag(t.doc, n), "input" | "button" | "select" | "textarea") && attr(t.doc, n, "disabled").is_none(),
            Pseudo::Hover => t.doc.within(n, t.doc.states.hover),
            Pseudo::Active => t.doc.within(n, t.doc.states.active),
            Pseudo::Focus => n == t.doc.states.focus,
            Pseudo::FocusWithin => t.doc.within(n, t.doc.states.focus),
            Pseudo::FocusVisible => n == t.doc.states.focus && t.doc.states.ring,
            Pseudo::Target => n == t.doc.states.target,
            Pseudo::PlaceholderShown => matches!(tag(t.doc, n), "input" | "textarea") && attr(t.doc, n, "placeholder").is_some() && t.doc.value_is_empty(n),
            Pseudo::Required(on) => matches!(tag(t.doc, n), "input" | "select" | "textarea") && attr(t.doc, n, "required").is_some() == *on,
            Pseudo::ReadOnly(on) => {
                let edits = attr(t.doc, n, "readonly").is_none() && attr(t.doc, n, "disabled").is_none();
                (matches!(tag(t.doc, n), "input" | "textarea") && edits) != *on
            }
            Pseudo::Never => false,
            Pseudo::Not(l) => !l.iter().any(|s| s.matches(t, n)),
            Pseudo::Is(l, _) => l.iter().any(|s| s.matches(t, n)),
            Pseudo::Has(l) => l.iter().any(|(j, s)| t.has(n, *j, s)),
        }
    }

    fn specificity(&self) -> u32 {
        let most = |l: &[Selector]| l.iter().map(|s| s.specificity()).max().unwrap_or(0);
        match self {
            Pseudo::Not(l) | Pseudo::Is(l, true) => most(l),
            Pseudo::Is(_, false) => 0,
            Pseudo::Has(l) => l.iter().map(|s| s.1.specificity()).max().unwrap_or(0),
            _ => 100,
        }
    }
}

impl Compound {
    fn is_empty(&self) -> bool {
        self.tag.is_none() && self.id.is_none() && self.classes.is_empty() && self.attrs.is_empty() && self.pseudos.is_empty()
    }

    fn matches(&self, t: Tree, n: NodeId) -> bool {
        self.plain(t, n) && self.pseudos.iter().all(|p| p.matches(t, n))
    }

    /// `n`nin durumu değişince bu bileşiğin sonucu değişebilir mi
    fn reacts(&self, t: Tree, n: NodeId) -> bool {
        self.pseudos.iter().any(|p| (p.is_state() || !matches!(p, Pseudo::Has(_)) && p.inner().any(|s| s.has_state())) && self.plain(t, n) || p.inner().any(|s| (s.parts.len() > 1 || matches!(p, Pseudo::Has(_))) && s.reacts(t, n)))
    }

    /// Sözde sınıflar dışındaki koşullar
    fn plain(&self, t: Tree, n: NodeId) -> bool {
        let doc = t.doc;
        if self.tag.as_ref().is_some_and(|x| x != tag(doc, n)) || self.id.as_ref().is_some_and(|i| attr(doc, n, "id") != Some(i)) {
            return false;
        }
        if !self.classes.is_empty() {
            let Some(cl) = attr(doc, n, "class") else { return false };
            if !self.classes.iter().all(|c| cl.split_ascii_whitespace().any(|x| x == c)) {
                return false;
            }
        }
        self.attrs.iter().all(|(k, op, v, fold)| {
            attr(doc, n, k).is_some_and(|a| {
                let (la, lv);
                let (a, v) = if *fold {
                    (la, lv) = (a.to_ascii_lowercase(), v.to_ascii_lowercase());
                    (la.as_str(), lv.as_str())
                } else {
                    (a, v.as_str())
                };
                match op {
                    0 => true,
                    b'^' => !v.is_empty() && a.starts_with(v),
                    b'$' => !v.is_empty() && a.ends_with(v),
                    b'*' => !v.is_empty() && a.contains(v),
                    b'~' => a.split_ascii_whitespace().any(|x| x == v),
                    b'|' => a == v || a.strip_prefix(v).is_some_and(|r| r.starts_with('-')),
                    _ => a == v,
                }
            })
        })
    }

    fn specificity(&self) -> u32 {
        self.id.is_some() as u32 * 10_000
            + (self.classes.len() + self.attrs.len()) as u32 * 100
            + self.tag.is_some() as u32
            + self.pseudos.iter().map(|p| p.specificity()).sum::<u32>()
    }

    /// Kuralı bulmak için en seçici anahtar: `#kimlik`, `.sınıf`, etiket ya da `*`
    pub fn key(&self) -> String {
        if let Some(i) = &self.id {
            alloc::format!("#{i}")
        } else if let Some(c) = self.classes.first() {
            alloc::format!(".{c}")
        } else {
            self.tag.clone().unwrap_or_else(|| "*".to_string())
        }
    }
}

impl Selector {
    /// Etkileşim durumlarına bakıyor mu
    pub fn has_state(&self) -> bool {
        self.parts.iter().flat_map(|c| &c.pseudos).any(|p| p.is_state() || p.inner().any(|s| s.has_state()))
    }

    /// `n`nin durumu değişince seçicinin sonucu değişebilir mi
    pub fn reacts(&self, t: Tree, n: NodeId) -> bool {
        self.parts.iter().any(|c| c.reacts(t, n))
    }

    /// Eşleştirmesi kardeş sırası ([`Order`]) gerektirmiyor mu
    pub fn is_simple(&self) -> bool {
        self.parts.iter().all(|c| c.pseudos.is_empty()) && self.join.iter().all(|j| matches!(j, Join::Descendant | Join::Child))
    }

    pub fn specificity(&self) -> u32 {
        self.parts.iter().map(|c| c.specificity()).sum::<u32>() + self.generated.is_some() as u32
    }

    /// Öğe eşleşiyor mu (`::before`/`::after` ayrıca denetlenmeli)
    pub fn matches(&self, t: Tree, n: NodeId) -> bool {
        self.parts[0].matches(t, n) && self.rest(t, n, 1)
    }

    fn rest(&self, t: Tree, n: NodeId, i: usize) -> bool {
        if i == self.parts.len() {
            return true;
        }
        let j = self.join[i - 1];
        let step = |n: NodeId| match j {
            Join::Descendant | Join::Child => parent(t.doc, n),
            Join::Next | Join::Later => t.previous(n),
        };
        let mut n = n;
        while let Some(p) = step(n) {
            n = p;
            if self.parts[i].matches(t, n) && self.rest(t, n, i + 1) {
                return true;
            }
            if matches!(j, Join::Child | Join::Next) {
                break;
            }
        }
        false
    }
}

/// `sep`'e göre böler; parantez, köşeli ayraç ve tırnak içindekiler sayılmaz.
pub fn split_top(s: &str, sep: u8) -> Vec<&str> {
    let b = s.as_bytes();
    let (mut out, mut from, mut depth, mut quote, mut i) = (Vec::new(), 0, 0i32, 0u8, 0);
    while i < b.len() {
        let c = b[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if matches!(c, b'"' | b'\'') {
            quote = c;
        } else if c == sep && depth == 0 {
            out.push(&s[from..i]);
            from = i + 1;
        } else if matches!(c, b'(' | b'[') {
            depth += 1;
        } else if matches!(c, b')' | b']') {
            depth = (depth - 1).max(0);
        }
        i += 1;
    }
    out.push(&s[from..]);
    out
}

/// Virgüllü seçici listesi; tanınmayanlar atlanır.
pub fn parse_list(s: &str) -> Vec<Selector> {
    split_top(s, b',').into_iter().filter_map(parse).collect()
}

/// Betikler için: tanınmayan tek seçici bile listeyi geçersiz kılar.
pub fn parse_strict(s: &str) -> Option<Vec<Selector>> {
    split_top(s, b',').into_iter().map(parse).collect()
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
    depth: usize,
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_') || c >= 0x80
}

impl Parser<'_> {
    fn peek(&self) -> u8 {
        self.s.as_bytes().get(self.i).copied().unwrap_or(0)
    }

    /// Kaçışları çözülmüş ad; yoksa None
    fn ident(&mut self) -> Option<String> {
        let b = self.s.as_bytes();
        let mut out = String::new();
        loop {
            let from = self.i;
            while self.i < b.len() && is_ident(b[self.i]) {
                self.i += 1;
            }
            out.push_str(&self.s[from..self.i]);
            if self.peek() != b'\\' {
                break;
            }
            self.i += 1;
            let rest = &self.s[self.i..];
            let hex = rest.bytes().take(6).take_while(|c| c.is_ascii_hexdigit()).count();
            if hex > 0 {
                out.push(u32::from_str_radix(&rest[..hex], 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'));
                self.i += hex;
                if self.peek().is_ascii_whitespace() {
                    self.i += 1;
                }
            } else {
                let c = rest.chars().next()?;
                out.push(c);
                self.i += c.len_utf8();
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// `(`…`)` içeriği
    fn args(&mut self) -> Option<String> {
        if self.peek() != b'(' {
            return None;
        }
        let from = self.i + 1;
        let mut depth = 0;
        for (k, c) in self.s.bytes().enumerate().skip(self.i) {
            match c {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        self.i = k + 1;
                        return Some(self.s[from..k].to_string());
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn attr(&mut self) -> Option<(String, u8, String, bool)> {
        // Kapanan ayraç tırnak içinde olabilir
        let b = self.s.as_bytes();
        let from = self.i + 1;
        let mut quote = 0u8;
        let mut e = from;
        while e < b.len() && (quote != 0 || b[e] != b']') {
            if quote != 0 {
                if b[e] == quote {
                    quote = 0;
                }
            } else if matches!(b[e], b'"' | b'\'') {
                quote = b[e];
            }
            e += 1;
        }
        let body = self.s.get(from..e).filter(|_| e < b.len())?;
        self.i = e + 1;
        let Some(p) = body.find('=') else { return Some((body.trim().to_ascii_lowercase(), 0, String::new(), false)) };
        let op = body[..p].bytes().last().filter(|c| b"^$*~|".contains(c)).unwrap_or(b'=');
        let name = body[..p - (op != b'=') as usize].trim().to_ascii_lowercase();
        let v = body[p + 1..].trim();
        let q = v.bytes().next().filter(|c| matches!(c, b'"' | b'\''));
        let (value, flag) = match q {
            Some(q) => v[1..].find(q as char).map(|e| (&v[1..1 + e], v[e + 2..].trim()))?,
            None => v.split_once(' ').map(|(a, f)| (a, f.trim())).unwrap_or((v, "")),
        };
        let fold = flag.eq_ignore_ascii_case("i") || name == "type";
        Some((name, op, value.replace('\\', ""), fold))
    }

    fn pseudo(&mut self) -> Option<Result<Pseudo, Generated>> {
        self.i += 1;
        let element = self.peek() == b':';
        self.i += element as usize;
        let name = self.ident()?.to_ascii_lowercase();
        match name.as_str() {
            "before" => return Some(Err(Generated::Before)),
            "after" => return Some(Err(Generated::After)),
            "placeholder" | "-webkit-input-placeholder" | "-moz-placeholder" => return Some(Err(Generated::Placeholder)),
            "-webkit-progress-value" | "-moz-progress-bar" => return Some(Err(Generated::Bar)),
            "details-content" => return Some(Err(Generated::Details)),
            _ if element => return None,
            _ => {}
        }
        let nth = |a, b, last, of_type| Pseudo::Nth { a, b, last, of_type };
        Some(Ok(match name.as_str() {
            "root" => Pseudo::Root,
            "first-child" => nth(0, 1, false, false),
            "last-child" => nth(0, 1, true, false),
            "first-of-type" => nth(0, 1, false, true),
            "last-of-type" => nth(0, 1, true, true),
            "only-child" => Pseudo::Only { of_type: false },
            "only-of-type" => Pseudo::Only { of_type: true },
            "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                let (a, b) = parse_nth(&self.args()?)?;
                nth(a, b, name.contains("last"), name.contains("type"))
            }
            "empty" => Pseudo::Empty,
            "link" | "any-link" => Pseudo::Link,
            "checked" | "default" => Pseudo::Checked,
            "disabled" => Pseudo::Disabled,
            "enabled" => Pseudo::Enabled,
            "hover" => Pseudo::Hover,
            "active" => Pseudo::Active,
            "focus" => Pseudo::Focus,
            "focus-within" => Pseudo::FocusWithin,
            "focus-visible" | "-moz-focusring" => Pseudo::FocusVisible,
            "target" => Pseudo::Target,
            "placeholder-shown" => Pseudo::PlaceholderShown,
            "required" => Pseudo::Required(true),
            "optional" => Pseudo::Required(false),
            "read-only" => Pseudo::ReadOnly(true),
            "read-write" => Pseudo::ReadOnly(false),
            "visited" | "target-within" | "fullscreen" | "modal" | "popover-open" | "playing" | "invalid" | "user-invalid" | "indeterminate"
            | "autofill" | "-webkit-autofill" => Pseudo::Never,
            "not" | "is" | "where" | "matches" | "-webkit-any" | "-moz-any" => {
                let a = self.args()?;
                if self.depth > 6 {
                    return None;
                }
                let l: Vec<Selector> = split_top(&a, b',').into_iter().filter_map(|s| parse_at(s, self.depth + 1)).filter(|s| s.generated.is_none()).collect();
                if name == "not" {
                    // Anlaşılmayan bir koşulun değili de bilinmez
                    if l.len() != split_top(&a, b',').len() {
                        return None;
                    }
                    Pseudo::Not(l)
                } else {
                    Pseudo::Is(l, name != "where")
                }
            }
            "has" => {
                let a = self.args()?;
                if self.depth > 2 {
                    return None;
                }
                let one = |s: &str| {
                    let s = s.trim();
                    let (j, s) = match s.bytes().next()? {
                        b'>' => (Join::Child, &s[1..]),
                        b'+' => (Join::Next, &s[1..]),
                        b'~' => (Join::Later, &s[1..]),
                        _ => (Join::Descendant, s),
                    };
                    parse_at(s, self.depth + 1).filter(|s| s.generated.is_none()).map(|s| (j, s))
                };
                Pseudo::Has(split_top(&a, b',').into_iter().filter_map(one).collect())
            }
            _ => return None,
        }))
    }
}

/// `2n+1`, `odd`, `-n + 3`, `4`
fn parse_nth(s: &str) -> Option<(i32, i32)> {
    let s: String = s.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    match s.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let num = |s: &str| s.strip_prefix('+').unwrap_or(s).parse::<i32>().ok().filter(|n| n.abs() < 1_000_000);
    let Some((a, b)) = s.split_once('n') else { return Some((0, num(&s)?)) };
    let a = match a {
        "" | "+" => 1,
        "-" => -1,
        a => num(a)?,
    };
    Some((a, if b.is_empty() { 0 } else { num(b)? }))
}

pub fn parse(s: &str) -> Option<Selector> {
    parse_at(s, 0)
}

fn parse_at(s: &str, depth: usize) -> Option<Selector> {
    let s = s.trim();
    let mut p = Parser { s, i: 0, depth };
    let mut sel = Selector::default();
    let mut cur = Compound::default();
    let mut any = false;
    while p.i < s.len() {
        let c = p.peek();
        if sel.generated.is_some() {
            return None; // ::before'dan sonra bir şey gelemez
        }
        match c {
            b'*' => p.i += 1,
            b'.' => {
                p.i += 1;
                cur.classes.push(p.ident()?);
            }
            b'#' => {
                p.i += 1;
                cur.id = Some(p.ident()?);
            }
            b'[' => cur.attrs.push(p.attr()?),
            b':' => match p.pseudo()? {
                Ok(x) => cur.pseudos.push(x),
                Err(g) => sel.generated = Some(g),
            },
            _ if c.is_ascii_whitespace() || matches!(c, b'>' | b'+' | b'~') => {
                let mut join = Join::Descendant;
                while p.peek().is_ascii_whitespace() || matches!(p.peek(), b'>' | b'+' | b'~') {
                    let j = match p.peek() {
                        b'>' => Join::Child,
                        b'+' => Join::Next,
                        b'~' => Join::Later,
                        _ => Join::Descendant,
                    };
                    if j != Join::Descendant {
                        if join != Join::Descendant {
                            return None;
                        }
                        join = j;
                    }
                    p.i += 1;
                }
                if !any || p.i >= s.len() {
                    return None;
                }
                sel.parts.push(core::mem::take(&mut cur));
                sel.join.push(join);
                any = false;
                continue;
            }
            _ => {
                if any {
                    return None;
                }
                cur.tag = Some(p.ident()?.to_ascii_lowercase());
            }
        }
        any = true;
    }
    if !any {
        return None;
    }
    // `:root` ile `html` aynı öğedir
    if cur.is_empty() || cur.tag.as_deref() == Some("*") {
        cur.tag = None;
    }
    sel.parts.push(cur);
    sel.parts.reverse();
    sel.join.reverse();
    Some(sel)
}
