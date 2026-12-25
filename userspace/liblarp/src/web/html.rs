//! HTML ayrıştırıcı: sözcükleyici ve hoşgörülü ağaç kurucu.
//!
//! WHATWG algoritmasının bütünü değildir ama gerçek sayfalarda sonucu belirleyen
//! kuralları uygular: örtük kapanan etiketler (p, li, td, option…), düz metin
//! öğeleri (script, style, textarea, title), adlı ve sayısal karakterler, blok
//! sınırını aşan biçim öğelerinin (b, i, a…) yeniden açılması ve kapatılması.
//! Hangi girdi gelirse gelsin bir ağaç üretir; hata döndürmez.

use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// En derin iç içelik: aşan öğeler son düzeye eklenir (özyinelemeli gezmeyi sınırlar).
const MAX_DEPTH: usize = 200;
/// En çok düğüm (kötü niyetli sayfalar belleği doldurmasın)
const MAX_NODES: usize = 600_000;
/// Yeniden açılacak biçim öğesi sayısı sınırı
const MAX_REOPEN: usize = 12;

/// Kapanmamış ama kapanış etiketi görülmüş biçim öğesinin etkisini geri alan
/// yapay öğe; `tag` özniteliği hangi öğe olduğunu söyler.
pub const UNFORMAT: &str = "#off";

pub type NodeId = usize;

#[derive(Debug, Clone)]
pub enum Kind {
    Text(String),
    Element { tag: String, attrs: Vec<(String, String)> },
}

#[derive(Debug, Clone)]
pub struct Node {
    pub parent: NodeId,
    pub children: Vec<NodeId>,
    pub kind: Kind,
}

pub type Attrs = Vec<(String, String)>;

/// Belge ağacı; 0 numaralı düğüm köktür (etiketi `html`).
#[derive(Debug, Clone)]
pub struct Document {
    pub nodes: Vec<Node>,
    /// `<html>` ve `<body>` etiketlerinin kendi öznitelikleri (0 numaralı düğümde birleşiktir)
    pub html: Attrs,
    pub body: Attrs,
}

impl Document {
    pub fn tag(&self, n: NodeId) -> &str {
        match &self.nodes[n].kind {
            Kind::Element { tag, .. } => tag,
            Kind::Text(_) => "",
        }
    }

    pub fn attr(&self, n: NodeId, name: &str) -> Option<&str> {
        match &self.nodes[n].kind {
            Kind::Element { attrs, .. } => attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str()),
            Kind::Text(_) => None,
        }
    }

    pub fn children(&self, n: NodeId) -> &[NodeId] {
        &self.nodes[n].children
    }

    /// Belge sırasında ilk `tag` öğesi (`<svg>` içleri atlanır)
    pub fn find(&self, tag: &str) -> Option<NodeId> {
        self.find_from(0, tag)
    }

    pub fn find_from(&self, n: NodeId, tag: &str) -> Option<NodeId> {
        for &c in self.children(n) {
            let t = self.tag(c);
            if t == tag {
                return Some(c);
            }
            if t != "svg"
                && let Some(f) = self.find_from(c, tag)
            {
                return Some(f);
            }
        }
        None
    }

    /// Alt ağaçtaki tüm metin
    pub fn text(&self, n: NodeId) -> String {
        let mut s = String::new();
        self.collect_text(n, &mut s);
        s
    }

    fn collect_text(&self, n: NodeId, out: &mut String) {
        match &self.nodes[n].kind {
            Kind::Text(t) => out.push_str(t),
            Kind::Element { tag, .. } if tag == "script" || tag == "style" => {}
            Kind::Element { .. } => self.children(n).iter().for_each(|&c| self.collect_text(c, out)),
        }
    }

    /// Boşlukları sadeleştirilmiş başlık
    pub fn title(&self) -> Option<String> {
        let t = self.text(self.find("title")?);
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        (!t.is_empty()).then_some(t)
    }

    /// `<base href>` değeri
    pub fn base_href(&self) -> Option<&str> {
        self.attr(self.find("base")?, "href")
    }

    /// `<meta http-equiv=refresh>`: (saniye, hedef)
    pub fn refresh(&self) -> Option<(u32, String)> {
        (0..self.nodes.len()).find_map(|n| {
            if self.tag(n) != "meta" || !self.attr(n, "http-equiv")?.eq_ignore_ascii_case("refresh") {
                return None;
            }
            let c = self.attr(n, "content")?;
            let digits = c.trim_start();
            let end = digits.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(digits.len());
            let secs = digits[..end].parse().ok()?;
            let i = c.to_ascii_lowercase().find("url")?;
            let u = c[i + 3..].trim_start().strip_prefix('=')?.trim();
            let u = u.trim_matches(['"', '\'']);
            (!u.is_empty()).then(|| (secs, u.to_string()))
        })
    }
}

// ───────────────────────── Karakter başvuruları ─────────────────────────

/// `ad=KOD[,KOD]` satırları, bayt sırasında (tools/gen-entities.py)
static ENTITIES: &str = include_str!("entities.txt");

fn lookup(name: &str) -> Option<&'static str> {
    // Satırlar üzerinde ikili arama
    let b = ENTITIES.as_bytes();
    let (mut lo, mut hi) = (0, b.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        let start = b[lo..mid].iter().rposition(|&c| c == b'\n').map(|i| lo + i + 1).unwrap_or(lo);
        let end = b[start..].iter().position(|&c| c == b'\n').map(|i| start + i).unwrap_or(b.len());
        let (k, v) = ENTITIES[start..end].split_once('=')?;
        match k.as_bytes().cmp(name.as_bytes()) {
            core::cmp::Ordering::Equal => return Some(v),
            core::cmp::Ordering::Less => lo = end + 1,
            core::cmp::Ordering::Greater => hi = start,
        }
    }
    None
}

fn numeric(code: u32) -> char {
    // 0x80–0x9F: sayfalar Windows-1252 kastediyor
    const C1: [u32; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018, 0x2019, 0x201C,
        0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
    ];
    let code = if (0x80..0xA0).contains(&code) { C1[code as usize - 0x80] } else { code };
    if code == 0 { '\u{FFFD}' } else { char::from_u32(code).unwrap_or('\u{FFFD}') }
}

/// `&amp;`, `&#305;`, `&#x131;` gibi başvuruları çözer.
pub fn decode_entities(s: &str, in_attr: bool) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(num) = rest.strip_prefix('#') {
            let (digits, radix) = match num.strip_prefix(['x', 'X']) {
                Some(h) => (h, 16),
                None => (num, 10),
            };
            let len = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
            if len > 0 {
                out.push(numeric(u32::from_str_radix(&digits[..len], radix).unwrap_or(0)));
                rest = &digits[len..];
                rest = rest.strip_prefix(';').unwrap_or(rest);
                continue;
            }
        } else {
            let len = rest.bytes().take(40).take_while(|b| b.is_ascii_alphanumeric()).count();
            // Önce noktalı virgüllü tam ad, sonra en uzun eski ad
            let full = (rest.as_bytes().get(len) == Some(&b';')).then_some(len + 1);
            let hit = full.into_iter().chain((2..=len.min(8)).rev()).find_map(|l| lookup(&rest[..l]).map(|v| (l, v)));
            if let Some((l, v)) = hit {
                let next = rest.as_bytes().get(l).copied().unwrap_or(0);
                let literal = in_attr && !rest[..l].ends_with(';') && (next == b'=' || next.is_ascii_alphanumeric());
                if !literal {
                    out.extend(v.split(',').filter_map(|h| char::from_u32(u32::from_str_radix(h, 16).ok()?)));
                    rest = &rest[l..];
                    continue;
                }
            }
        }
        out.push('&');
    }
    out.push_str(rest);
    out
}

// ───────────────────────────── Sözcükleyici ─────────────────────────────

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Text(String),
    Start { tag: String, attrs: Vec<(String, String)>, self_closing: bool },
    End(String),
}

struct Tokenizer<'a> {
    s: &'a str,
    pos: usize,
    /// Metni ham okunacak açık öğe (script, title…)
    raw: Option<String>,
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

impl<'a> Tokenizer<'a> {
    /// `pos`'tan sonra ilk `pat`; yoksa belgenin sonu
    fn find(&self, pat: &str) -> usize {
        self.s[self.pos..].find(pat).map(|i| self.pos + i).unwrap_or(self.s.len())
    }

    fn skip_to(&mut self, pat: &str) {
        self.pos = (self.find(pat) + pat.len()).min(self.s.len());
    }

    fn next(&mut self) -> Option<Token> {
        if let Some(tag) = self.raw.take() {
            return Some(self.raw_text(&tag));
        }
        let b = self.s.as_bytes();
        loop {
            if self.pos >= b.len() {
                return None;
            }
            if b[self.pos] != b'<' {
                let end = self.find("<");
                let t = &self.s[self.pos..end];
                self.pos = end;
                return Some(Token::Text(decode_entities(t, false)));
            }
            let r = &self.s[self.pos..];
            let c = b.get(self.pos + 1).copied().unwrap_or(0);
            if r.starts_with("<!--") {
                self.pos += 4;
                // <!--> ve <!---> boş yorumdur
                if self.s[self.pos..].starts_with('>') || self.s[self.pos..].starts_with("->") {
                    self.skip_to(">");
                } else {
                    self.skip_to("-->");
                }
            } else if r.starts_with("<![CDATA[") {
                self.pos += 9;
                let end = self.find("]]>");
                let t = self.s[self.pos..end].to_owned();
                self.skip_to("]]>");
                return Some(Token::Text(t));
            } else if c == b'!' || c == b'?' {
                self.skip_to(">");
            } else if c == b'/' {
                if b.get(self.pos + 2).is_some_and(|c| c.is_ascii_alphabetic()) {
                    self.pos += 2;
                    let tag = self.name();
                    self.attrs(); // kapanış etiketinin öznitelikleri yok sayılır
                    return Some(Token::End(tag));
                }
                self.skip_to(">"); // </> ve </3 gibi bozuk kapanışlar
            } else if c.is_ascii_alphabetic() {
                self.pos += 1;
                let tag = self.name();
                let (attrs, self_closing) = self.attrs();
                return Some(Token::Start { tag, attrs, self_closing });
            } else {
                self.pos += 1;
                return Some(Token::Text("<".to_string()));
            }
        }
    }

    fn name(&mut self) -> String {
        let b = self.s.as_bytes();
        let start = self.pos;
        while self.pos < b.len() && !is_space(b[self.pos]) && !matches!(b[self.pos], b'/' | b'>') {
            self.pos += 1;
        }
        self.s[start..self.pos].to_ascii_lowercase()
    }

    /// Öznitelikleri ve `>`'yi okur; ikinci değer `/>` ile bitip bitmediği.
    fn attrs(&mut self) -> (Vec<(String, String)>, bool) {
        let b = self.s.as_bytes();
        let mut out: Vec<(String, String)> = Vec::new();
        let mut slash = false;
        while self.pos < b.len() {
            match b[self.pos] {
                b'>' => {
                    self.pos += 1;
                    return (out, slash);
                }
                b'/' => {
                    slash = true;
                    self.pos += 1;
                    continue;
                }
                c if is_space(c) => {
                    self.pos += 1;
                    continue;
                }
                _ => slash = false,
            }
            let start = self.pos;
            self.pos += 1; // baştaki '=' adın parçasıdır
            while self.pos < b.len() && !is_space(b[self.pos]) && !matches!(b[self.pos], b'=' | b'>' | b'/') {
                self.pos += 1;
            }
            // İlk bayt çok baytlı bir karakterin başı olabilir: döngü sonu her zaman ASCII sınırdadır
            let name = self.s[start..self.pos].to_ascii_lowercase();
            let mut p = self.pos;
            while p < b.len() && is_space(b[p]) {
                p += 1;
            }
            let mut value = String::new();
            if b.get(p) == Some(&b'=') {
                p += 1;
                while p < b.len() && is_space(b[p]) {
                    p += 1;
                }
                let raw = match b.get(p) {
                    Some(&q @ (b'"' | b'\'')) => {
                        let start = p + 1;
                        let end = b[start..].iter().position(|&c| c == q).map(|i| start + i).unwrap_or(b.len());
                        self.pos = (end + 1).min(b.len());
                        &self.s[start..end]
                    }
                    _ => {
                        let end = b[p..].iter().position(|&c| is_space(c) || c == b'>').map(|i| p + i).unwrap_or(b.len());
                        self.pos = end;
                        &self.s[p..end]
                    }
                };
                value = decode_entities(raw, true);
            }
            if out.len() < 256 && !out.iter().any(|(k, _)| *k == name) {
                out.push((name, value));
            }
        }
        (out, slash)
    }

    /// `</tag`'e kadar ham metin
    fn raw_text(&mut self, tag: &str) -> Token {
        let b = self.s.as_bytes();
        let mut p = self.pos;
        let end = loop {
            match b[p..].windows(2).position(|w| w == b"</") {
                None => break b.len(),
                Some(i) => {
                    let at = p + i;
                    let after = at + 2 + tag.len();
                    if b.get(at + 2..after).is_some_and(|n| n.eq_ignore_ascii_case(tag.as_bytes())) && b.get(after).is_none_or(|&c| is_space(c) || matches!(c, b'/' | b'>')) {
                        break at;
                    }
                    p = at + 2;
                }
            }
        };
        let t = &self.s[self.pos..end];
        self.pos = end;
        Token::Text(if matches!(tag, "title" | "textarea") { decode_entities(t, false) } else { t.to_owned() })
    }
}

// ───────────────────────────── Ağaç kurucu ─────────────────────────────

fn is_void(tag: &str) -> bool {
    matches!(tag, "area" | "base" | "basefont" | "bgsound" | "br" | "col" | "embed" | "frame" | "hr" | "img" | "image" | "input" | "keygen" | "link" | "meta" | "param" | "source" | "track" | "wbr")
}

fn is_raw(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "title" | "textarea")
}

/// Kapanışı blok sınırını aşabilen biçim öğeleri
fn is_formatting(tag: &str) -> bool {
    matches!(tag, "a" | "b" | "big" | "code" | "em" | "font" | "i" | "nobr" | "s" | "small" | "strike" | "strong" | "tt" | "u")
}

/// Açılışı, açık bir `<p>`'yi kapatan öğeler
fn closes_p(tag: &str) -> bool {
    matches!(
        tag,
        "address" | "article" | "aside" | "blockquote" | "center" | "details" | "dialog" | "dir" | "div" | "dl" | "dt" | "dd" | "li" | "fieldset" | "figcaption" | "figure" | "footer" | "form"
            | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "hr" | "main" | "menu" | "nav" | "ol" | "p" | "pre" | "listing" | "xmp" | "plaintext" | "search" | "section" | "summary" | "table" | "ul"
    )
}

/// Kapanış etiketleri bu öğelerin dışına taşamaz
fn is_scope(tag: &str) -> bool {
    matches!(tag, "html" | "table" | "td" | "th" | "caption" | "template" | "object" | "applet" | "marquee" | "svg" | "math")
}

fn is_heading(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

struct Builder {
    doc: Document,
    stack: Vec<NodeId>,
    /// Blok kapanınca açık kalan, sonraki içerikte yeniden açılacak biçim öğeleri
    reopen: Vec<(String, Attrs)>,
    /// Kapanış etiketi, içindeki bir blok açıkken gelen biçim öğeleri
    dead: Vec<NodeId>,
}

impl Builder {
    fn top(&self) -> NodeId {
        self.stack.last().copied().unwrap_or(0)
    }

    fn tag_at(&self, i: usize) -> &str {
        self.doc.tag(self.stack[i])
    }

    fn append(&mut self, kind: Kind) -> NodeId {
        let parent = self.top();
        let id = self.doc.nodes.len();
        self.doc.nodes.push(Node { parent, children: Vec::new(), kind });
        self.doc.nodes[parent].children.push(id);
        id
    }

    fn open(&mut self, tag: String, attrs: Attrs) {
        // Tablo parçalarında kalınmaz: metin hücrenin dışında kaybolurdu
        let table = matches!(self.tag_at(self.stack.len() - 1), "table" | "tbody" | "thead" | "tfoot" | "tr");
        let id = self.append(Kind::Element { tag, attrs });
        if self.stack.len() < MAX_DEPTH || table && self.stack.len() < MAX_DEPTH + 4 {
            self.stack.push(id);
        }
    }

    /// Yığını `len` öğeye indirir. `keep`: örtük kapanan biçim öğeleri yeniden açılsın.
    fn pop_to(&mut self, len: usize, keep: bool) {
        let len = len.max(1);
        if len >= self.stack.len() {
            return;
        }
        let gone = self.stack.split_off(len);
        for n in gone {
            if let Some(i) = self.dead.iter().position(|&d| d == n) {
                self.dead.remove(i);
                continue;
            }
            if keep
                && let Kind::Element { tag, attrs } = &self.doc.nodes[n].kind
                && is_formatting(tag)
                && self.reopen.len() < MAX_REOPEN
            {
                self.reopen.push((tag.clone(), attrs.clone()));
            }
        }
        // İçindeki blok kapanan ölü biçim öğesi artık gerçekten kapanabilir
        while self.stack.len() > 1 && self.dead.contains(&self.top()) {
            let n = self.stack.pop().unwrap();
            self.dead.retain(|&d| d != n);
        }
    }

    /// `tag`'in yığındaki yeri; `stop` doğru olan bir öğeye rastlanırsa None
    fn find_open(&self, tag: &str, stop: impl Fn(&str) -> bool) -> Option<usize> {
        for i in (1..self.stack.len()).rev() {
            let t = self.tag_at(i);
            if t == tag {
                return Some(i);
            }
            if stop(t) {
                return None;
            }
        }
        None
    }

    /// Satır içi içerik eklenmeden önce biçim durumunu düzeltir.
    fn reconstruct(&mut self) {
        for (tag, attrs) in core::mem::take(&mut self.reopen) {
            self.open(tag, attrs);
        }
        if self.dead.is_empty() {
            return;
        }
        for d in self.dead.clone() {
            let Some(at) = self.stack.iter().position(|&n| n == d) else { continue };
            let tag = self.doc.tag(d).to_string();
            let off = |b: &Self, i: usize| b.tag_at(i) == UNFORMAT && b.doc.attr(b.stack[i], "tag") == Some(tag.as_str());
            if !(at + 1..self.stack.len()).any(|i| off(self, i)) {
                self.open(UNFORMAT.to_string(), alloc::vec![("tag".to_string(), tag.clone())]);
            }
        }
    }

    fn text(&mut self, t: String) {
        if t.is_empty() {
            return;
        }
        let blank = t.bytes().all(is_space);
        if !blank {
            self.reconstruct();
        }
        // Ardışık metinler tek düğümde
        if let Some(&last) = self.doc.nodes[self.top()].children.last()
            && let Kind::Text(prev) = &mut self.doc.nodes[last].kind
        {
            prev.push_str(&t);
            return;
        }
        self.append(Kind::Text(t));
    }

    fn close_implied(&mut self, tag: &str) {
        let table_scope = |t: &str| matches!(t, "table" | "template" | "html");
        match tag {
            "li" => {
                if let Some(i) = self.find_open("li", |t| matches!(t, "ul" | "ol" | "menu" | "dir") || is_scope(t)) {
                    self.pop_to(i, true);
                }
            }
            "dt" | "dd" => {
                let stop = |t: &str| t == "dl" || is_scope(t);
                if let Some(i) = self.find_open("dt", stop).max(self.find_open("dd", stop)) {
                    self.pop_to(i, true);
                }
            }
            "option" | "optgroup" => {
                for t in ["option", "optgroup"].iter().take(if tag == "option" { 1 } else { 2 }) {
                    if let Some(i) = self.find_open(t, |t| t == "select" || is_scope(t)) {
                        self.pop_to(i, false);
                    }
                }
            }
            "td" | "th" | "tr" | "tbody" | "thead" | "tfoot" | "caption" | "colgroup" => {
                let close: &[&str] = match tag {
                    "td" | "th" => &["td", "th", "caption"],
                    "tr" => &["tr", "td", "th", "caption"],
                    _ => &["tbody", "thead", "tfoot", "tr", "td", "th", "caption", "colgroup"],
                };
                if let Some(i) = close.iter().filter_map(|t| self.find_open(t, table_scope)).min() {
                    self.pop_to(i, false);
                    self.reopen.clear();
                }
            }
            "rp" | "rt" => {
                if let Some(i) = self.find_open("rt", |t| t == "ruby" || is_scope(t)).max(self.find_open("rp", |t| t == "ruby" || is_scope(t))) {
                    self.pop_to(i, false);
                }
            }
            "a" | "button" | "nobr" => {
                self.reopen.retain(|(t, _)| t != tag);
                if self.find_open(tag, is_scope).is_some() {
                    self.end(tag);
                }
            }
            _ => {}
        }
        if closes_p(tag)
            && let Some(i) = self.find_open("p", |t| t == "button" || is_scope(t))
        {
            self.pop_to(i, true);
        }
        if is_heading(tag) && self.stack.len() > 1 && is_heading(self.doc.tag(self.top())) {
            self.pop_to(self.stack.len() - 1, true);
        }
    }

    fn start(&mut self, tag: String, attrs: Attrs, self_closing: bool) {
        match tag.as_str() {
            "html" | "body" => {
                // Kökte birleştir (id, class, style…)
                let own = if tag == "html" { &mut self.doc.html } else { &mut self.doc.body };
                let Kind::Element { attrs: root, .. } = &mut self.doc.nodes[0].kind else { return };
                for (k, v) in attrs {
                    if !own.iter().any(|(r, _)| *r == k) {
                        own.push((k.clone(), v.clone()));
                    }
                    if !root.iter().any(|(r, _)| *r == k) {
                        root.push((k, v));
                    }
                }
                return;
            }
            "head" => return,
            _ => {}
        }
        let foreign = (1..self.stack.len()).any(|i| matches!(self.tag_at(i), "svg" | "math"));
        if foreign && self_closing {
            self.append(Kind::Element { tag, attrs });
            return;
        }
        self.close_implied(&tag);
        if !closes_p(&tag) && !matches!(tag.as_str(), "td" | "th" | "tr" | "tbody" | "thead" | "tfoot" | "caption" | "colgroup" | "col" | "option" | "optgroup") {
            self.reconstruct();
        }
        // Yazılmamış tablo gövdesi ve satırı oluşturulur (seçiciler bunlara bakar)
        if matches!(tag.as_str(), "tr" | "td" | "th") && self.tag_at(self.stack.len() - 1) == "table" {
            self.open("tbody".to_string(), Vec::new());
        }
        if matches!(tag.as_str(), "td" | "th") && matches!(self.tag_at(self.stack.len() - 1), "tbody" | "thead" | "tfoot") {
            self.open("tr".to_string(), Vec::new());
        }
        if is_void(&tag) {
            let tag = if tag == "image" { "img".to_string() } else { tag };
            self.append(Kind::Element { tag, attrs });
        } else if (tag == "svg" || tag == "math") && self_closing {
            self.append(Kind::Element { tag, attrs });
        } else {
            self.open(tag, attrs);
        }
    }

    fn end(&mut self, tag: &str) {
        match tag {
            "html" | "body" | "head" => return,
            "br" => {
                self.append(Kind::Element { tag: "br".to_string(), attrs: Vec::new() });
                return;
            }
            "p" if self.find_open("p", |t| t == "button" || is_scope(t)).is_none() => {
                self.start("p".to_string(), Vec::new(), false);
            }
            _ => {}
        }
        if is_formatting(tag) {
            if let Some(i) = self.reopen.iter().rposition(|(t, _)| t == tag) {
                self.reopen.remove(i);
                return;
            }
            let Some(i) = self.find_live(tag) else { return };
            if (i + 1..self.stack.len()).any(|k| closes_p(self.tag_at(k))) {
                // İçinde blok açık: blok sürsün, biçim bitsin
                self.dead.push(self.stack[i]);
            } else {
                // Araya giren biçimler sürer: <b><i>x</b>y → y italik
                let inner: Vec<(String, Attrs)> = (i + 1..self.stack.len())
                    .filter_map(|k| match &self.doc.nodes[self.stack[k]].kind {
                        Kind::Element { tag, attrs } if is_formatting(tag) => Some((tag.clone(), attrs.clone())),
                        _ => None,
                    })
                    .collect();
                self.pop_to(i, false);
                self.reopen.extend(inner.into_iter().take(MAX_REOPEN));
            }
            return;
        }
        // Tablo parçaları yalnızca tabloda durur; ötekiler hücre dışına taşmaz
        let table_part = matches!(tag, "table" | "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" | "caption");
        let found = if is_heading(tag) {
            // </h2>, açık <h3>'ü de kapatır
            (1..self.stack.len()).rev().take_while(|&i| !is_scope(self.tag_at(i))).find(|&i| is_heading(self.tag_at(i)))
        } else if table_part {
            self.find_open(tag, |t| t == "table" && tag != "table")
        } else if closes_p(tag) {
            self.find_open(tag, is_scope)
        } else {
            // </span> gibi sıradan kapanışlar açık bir bloğu kapatamaz
            self.find_open(tag, |t| is_scope(t) || closes_p(t) || matches!(t, "tr" | "tbody" | "thead" | "tfoot"))
        };
        if let Some(i) = found {
            self.pop_to(i, !table_part);
            if table_part {
                self.reopen.clear();
            }
        }
    }

    /// Henüz kapatılmamış en içteki biçim öğesi
    fn find_live(&self, tag: &str) -> Option<usize> {
        for i in (1..self.stack.len()).rev() {
            let t = self.tag_at(i);
            if t == tag && !self.dead.contains(&self.stack[i]) {
                return Some(i);
            }
            if is_scope(t) {
                return None;
            }
        }
        None
    }
}

/// HTML metnini ağaca çevirir.
pub fn parse(src: &str) -> Document {
    let root = Node { parent: 0, children: Vec::new(), kind: Kind::Element { tag: "html".to_string(), attrs: Vec::new() } };
    let mut b = Builder { doc: Document { nodes: alloc::vec![root], html: Vec::new(), body: Vec::new() }, stack: alloc::vec![0], reopen: Vec::new(), dead: Vec::new() };
    let mut t = Tokenizer { s: src, pos: 0, raw: None };
    while let Some(tok) = t.next() {
        if b.doc.nodes.len() > MAX_NODES {
            break;
        }
        match tok {
            Token::Text(mut s) => {
                // <pre> ve <textarea>'nın ilk satır sonu sayılmaz
                let top = b.top();
                if matches!(b.doc.tag(top), "pre" | "listing" | "textarea") && b.doc.children(top).is_empty() {
                    if s.starts_with("\r\n") {
                        s.drain(..2);
                    } else if s.starts_with('\n') {
                        s.remove(0);
                    }
                }
                b.text(s);
            }
            Token::Start { tag, attrs, self_closing } => {
                let foreign = (1..b.stack.len()).any(|i| matches!(b.tag_at(i), "svg" | "math"));
                if is_raw(&tag) && !(foreign && (self_closing || tag == "title")) {
                    t.raw = Some(tag.clone());
                    // Derinlik sınırında da kapanış etiketi dengeli kalsın
                }
                b.start(tag, attrs, self_closing);
            }
            Token::End(tag) => b.end(&tag),
        }
    }
    b.doc
}
