//! Metin görünümünü etkileyen küçük bir CSS alt kümesi.
//!
//! Yalnızca belgenin içindeki `<style>` blokları ve `style` öznitelikleri
//! okunur. Seçiciler: etiket, `.sınıf`, `#kimlik`, `[öznitelik]`, `*` ve
//! bunların bileşimi; torun (boşluk) ve çocuk (`>`) birleştiricileri. Sözde
//! sınıflı (`:hover`) ve kardeş seçicili kurallar atlanır.

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::html::{Document, NodeId};

const MAX_RULES: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    None,
    Block,
    Inline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    None,
    Upper,
    Lower,
}

/// Bir öğeye uygulanan özellikler; None: belirtilmemiş
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Props {
    pub display: Option<Display>,
    pub hidden: Option<bool>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub align: Option<Align>,
    /// Boşluklar korunur (white-space: pre…)
    pub pre: Option<bool>,
    /// Some(None): öntanımlı renge dön
    pub color: Option<Option<u32>>,
    pub case: Option<Case>,
    /// Liste imi yok
    pub no_marker: Option<bool>,
}

impl Props {
    /// `o`'daki belirtilmiş özellikler üstün gelir.
    pub fn apply(&mut self, o: &Props) {
        macro_rules! over { ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* } }
        over!(display, hidden, bold, italic, underline, strike, align, pre, color, case, no_marker);
    }
}

/// `#rgb`, `#rrggbb`, `rgb(...)` ve temel renk adları
pub fn parse_color(v: &str) -> Option<u32> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(h) = v.strip_prefix('#') {
        let n = u32::from_str_radix(h, 16).ok()?;
        return match h.len() {
            3 | 4 => {
                let n = if h.len() == 4 { n >> 4 } else { n };
                let (r, g, b) = (n >> 8 & 15, n >> 4 & 15, n & 15);
                Some((r * 17) << 16 | (g * 17) << 8 | b * 17)
            }
            6 => Some(n),
            8 => Some(n >> 8),
            _ => None,
        };
    }
    if let Some(args) = v.strip_prefix("rgba(").or_else(|| v.strip_prefix("rgb(")) {
        let mut it = args.trim_end_matches(')').split([',', ' ', '/']).filter(|s| !s.is_empty()).map(|s| match s.strip_suffix('%') {
            Some(p) => p.parse::<f32>().ok().map(|p| (p * 2.55) as u32),
            None => s.parse::<f32>().ok().map(|p| p as u32),
        });
        let mut c = || it.next().flatten().map(|c| c.min(255));
        return Some(c()? << 16 | c()? << 8 | c()?);
    }
    Some(match v.as_str() {
        "black" => 0x000000,
        "white" => 0xffffff,
        "red" => 0xff0000,
        "green" => 0x008000,
        "lime" => 0x00ff00,
        "blue" => 0x0000ff,
        "navy" => 0x000080,
        "yellow" => 0xffff00,
        "orange" => 0xffa500,
        "purple" => 0x800080,
        "magenta" | "fuchsia" => 0xff00ff,
        "cyan" | "aqua" => 0x00ffff,
        "teal" => 0x008080,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "gray" | "grey" => 0x808080,
        "silver" => 0xc0c0c0,
        "brown" => 0xa52a2a,
        "crimson" => 0xdc143c,
        "darkred" => 0x8b0000,
        "darkgreen" => 0x006400,
        "darkblue" => 0x00008b,
        "tomato" => 0xff6347,
        "gold" => 0xffd700,
        "pink" => 0xffc0cb,
        _ => return None,
    })
}

/// Koyu zeminde okunacak renk: griler öntanımlı renge döner, koyular açılır.
pub fn readable(rgb: u32) -> Option<u32> {
    let (mut r, mut g, mut b) = (rgb >> 16 & 255, rgb >> 8 & 255, rgb & 255);
    if r.max(g).max(b) - r.min(g).min(b) < 40 {
        return None;
    }
    while r * 30 + g * 59 + b * 11 < 125 * 100 {
        let lift = |c: u32| (c + (255 - c) / 8 + 1).min(255);
        (r, g, b) = (lift(r), lift(g), lift(b));
    }
    Some(r << 16 | g << 8 | b)
}

/// Bildirimleri ayrıştırır: (olağan, `!important`)
pub fn parse_declarations(s: &str) -> (Props, Props) {
    let (mut normal, mut important) = (Props::default(), Props::default());
    for d in s.split(';') {
        let Some((name, value)) = d.split_once(':') else { continue };
        let value = value.trim().to_ascii_lowercase();
        let (value, p) = match value.strip_suffix("!important") {
            Some(v) => (v.trim_end().to_string(), &mut important),
            None => (value, &mut normal),
        };
        let v = value.as_str();
        match name.trim().to_ascii_lowercase().as_str() {
            "display" => {
                p.display = match v {
                    "none" => Some(Display::None),
                    "block" | "flex" | "grid" | "list-item" | "flow-root" => Some(Display::Block),
                    "inline" | "inline-block" | "inline-flex" | "inline-grid" | "contents" => Some(Display::Inline),
                    _ => continue,
                }
            }
            "visibility" => p.hidden = Some(matches!(v, "hidden" | "collapse")),
            "font-weight" => p.bold = Some(matches!(v, "bold" | "bolder") || v.parse::<u32>().is_ok_and(|n| n >= 600)),
            "font-style" => p.italic = Some(matches!(v, "italic" | "oblique")),
            "text-decoration" | "text-decoration-line" => {
                p.underline = Some(v.contains("underline"));
                p.strike = Some(v.contains("line-through"));
            }
            "text-align" => {
                p.align = match v {
                    "center" => Some(Align::Center),
                    "right" | "end" => Some(Align::Right),
                    "left" | "start" | "justify" => Some(Align::Left),
                    _ => continue,
                }
            }
            "white-space" => p.pre = Some(matches!(v, "pre" | "pre-wrap" | "break-spaces")),
            "color" => {
                if matches!(v, "inherit" | "currentcolor") {
                    continue;
                }
                p.color = Some(parse_color(v).and_then(readable));
            }
            "text-transform" => {
                p.case = Some(match v {
                    "uppercase" => Case::Upper,
                    "lowercase" => Case::Lower,
                    _ => Case::None,
                })
            }
            "list-style" | "list-style-type" => p.no_marker = Some(v.split(' ').any(|w| w == "none")),
            _ => {}
        }
    }
    (normal, important)
}

#[derive(Debug, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    /// (ad, işleç, değer); işleç 0: yalnızca varlık
    attrs: Vec<(String, u8, String)>,
}

impl Compound {
    fn matches(&self, doc: &Document, n: NodeId) -> bool {
        if self.tag.as_ref().is_some_and(|t| t != doc.tag(n)) || self.id.as_ref().is_some_and(|i| doc.attr(n, "id") != Some(i)) {
            return false;
        }
        if !self.classes.is_empty() {
            let Some(cl) = doc.attr(n, "class") else { return false };
            if !self.classes.iter().all(|c| cl.split_ascii_whitespace().any(|x| x == c)) {
                return false;
            }
        }
        self.attrs.iter().all(|(k, op, v)| {
            doc.attr(n, k).is_some_and(|a| match op {
                0 => true,
                b'^' => !v.is_empty() && a.starts_with(v.as_str()),
                b'$' => !v.is_empty() && a.ends_with(v.as_str()),
                b'*' => !v.is_empty() && a.contains(v.as_str()),
                b'~' => a.split_ascii_whitespace().any(|x| x == v),
                b'|' => a == v || a.strip_prefix(v.as_str()).is_some_and(|r| r.starts_with('-')),
                _ => a == v,
            })
        })
    }
}

/// Bileşikler sağdan sola; `child[i]`: i ile i+1 arasında `>` var
#[derive(Debug, Default)]
struct Selector {
    parts: Vec<Compound>,
    child: Vec<bool>,
}

impl Selector {
    fn specificity(&self) -> u32 {
        self.parts.iter().map(|c| c.id.is_some() as u32 * 10_000 + (c.classes.len() + c.attrs.len()) as u32 * 100 + c.tag.is_some() as u32).sum()
    }

    fn matches(&self, doc: &Document, n: NodeId) -> bool {
        self.parts[0].matches(doc, n) && self.ancestors(doc, n, 1)
    }

    fn ancestors(&self, doc: &Document, mut n: NodeId, i: usize) -> bool {
        if i == self.parts.len() {
            return true;
        }
        while n != 0 {
            n = doc.nodes[n].parent;
            if self.parts[i].matches(doc, n) && self.ancestors(doc, n, i + 1) {
                return true;
            }
            if self.child[i - 1] {
                return false;
            }
        }
        false
    }
}

fn parse_selector(s: &str) -> Option<Selector> {
    let b = s.trim().as_bytes();
    let s = s.trim();
    let mut parts = Vec::new();
    let mut child = Vec::new();
    let mut cur = Compound::default();
    let mut any = false;
    let mut i = 0;
    let ident = |from: usize| -> usize { b[from..].iter().position(|&c| !(c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_') || c >= 0x80)).map(|n| from + n).unwrap_or(b.len()) };
    while i < b.len() {
        match b[i] {
            b'*' => {
                any = true;
                i += 1;
            }
            b'.' | b'#' => {
                let e = ident(i + 1);
                if e == i + 1 {
                    return None;
                }
                let name = s[i + 1..e].to_string();
                if b[i] == b'.' { cur.classes.push(name) } else { cur.id = Some(name) }
                any = true;
                i = e;
            }
            b'[' => {
                let e = s[i..].find(']')? + i;
                let body = &s[i + 1..e];
                let (k, op, v) = match body.find('=') {
                    None => (body, 0, ""),
                    Some(p) => {
                        let op = body[..p].bytes().last().filter(|c| b"^$*~|".contains(c)).unwrap_or(b'=');
                        (&body[..p - (op != b'=') as usize], op, body[p + 1..].trim_matches(['"', '\'', ' ']))
                    }
                };
                cur.attrs.push((k.trim().to_ascii_lowercase(), op, v.to_string()));
                any = true;
                i = e + 1;
            }
            c if c == b'>' || c.is_ascii_whitespace() => {
                let e = b[i..].iter().position(|c| *c != b'>' && !c.is_ascii_whitespace()).map(|n| i + n)?;
                if !any {
                    return None;
                }
                parts.push(core::mem::take(&mut cur));
                child.push(b[i..e].contains(&b'>'));
                any = false;
                i = e;
            }
            _ => {
                let e = ident(i);
                // ':', '+', '~' ve ötekiler desteklenmez: kural hiç uygulanmaz
                if e == i || any {
                    return None;
                }
                cur.tag = Some(s[i..e].to_ascii_lowercase());
                any = true;
                i = e;
            }
        }
    }
    if !any {
        return None;
    }
    parts.push(cur);
    parts.reverse();
    child.reverse();
    Some(Selector { parts, child })
}

struct Rule {
    sel: Selector,
    spec: u32,
    normal: Props,
    important: Props,
}

/// Belgenin stil kuralları, en sağdaki bileşiğe göre dizinlenmiş
#[derive(Default)]
pub struct Sheet {
    rules: Vec<Rule>,
    /// "#kimlik", ".sınıf" ya da "etiket" → kural numaraları ("*": genel)
    index: BTreeMap<String, Vec<usize>>,
}

/// `@media` koşulu bu genişlikte (piksel) doğru mu
fn media_matches(q: &str, viewport: u32) -> bool {
    q.to_ascii_lowercase().split(',').any(|q| {
        q.split(" and ").all(|c| {
            let c = c.trim().trim_start_matches("only ").trim();
            if matches!(c, "" | "all" | "screen") {
                return true;
            }
            let Some((k, v)) = c.trim_matches(['(', ')']).split_once(':') else { return false };
            let v = v.trim();
            let end = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
            let px = v[..end].parse::<f32>().map(|n| if v[end..].starts_with("em") || v[end..].starts_with("rem") { n * 16.0 } else { n } as u32);
            match (k.trim(), px) {
                ("min-width", Ok(n)) => viewport >= n,
                ("max-width", Ok(n)) => viewport <= n,
                ("prefers-color-scheme", _) => v == "dark",
                ("prefers-reduced-motion", _) => v == "reduce",
                _ => false,
            }
        })
    })
}

/// `s[open]` `{` iken eşleşen `}`'nin yeri
fn block_end(s: &str, open: usize) -> usize {
    let b = s.as_bytes();
    let mut depth = 0usize;
    let mut quote = 0u8;
    for (i, &c) in b.iter().enumerate().skip(open) {
        if quote != 0 {
            if c == quote || c == b'\n' {
                quote = 0;
            }
            continue;
        }
        match c {
            b'"' | b'\'' => quote = c,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    s.len()
}

impl Sheet {
    /// Belgedeki bütün `<style>` blokları
    pub fn from_document(doc: &Document, viewport: u32) -> Sheet {
        let mut sheet = Sheet::default();
        for n in 0..doc.nodes.len() {
            if doc.tag(n) == "style" && doc.attr(n, "media").is_none_or(|m| media_matches(m, viewport)) {
                for &c in doc.children(n) {
                    if let super::html::Kind::Text(t) = &doc.nodes[c].kind {
                        sheet.add(t, viewport);
                    }
                }
            }
        }
        sheet
    }

    pub fn add(&mut self, css: &str, viewport: u32) {
        // Yorumları at
        let mut clean = String::with_capacity(css.len());
        let mut rest = css;
        while let Some(i) = rest.find("/*") {
            clean.push_str(&rest[..i]);
            clean.push(' ');
            rest = rest[i + 2..].find("*/").map(|e| &rest[i + 2 + e + 2..]).unwrap_or("");
        }
        clean.push_str(rest);
        self.block(&clean.replace("<!--", " ").replace("-->", " "), viewport, 0);
    }

    fn block(&mut self, s: &str, viewport: u32, depth: usize) {
        let mut pos = 0;
        while pos < s.len() && self.rules.len() < MAX_RULES {
            let Some(i) = s[pos..].find(['{', ';', '}']).map(|i| pos + i) else { break };
            let prelude = s[pos..i].trim();
            if s.as_bytes()[i] != b'{' {
                pos = i + 1; // @import, @charset ya da artık ayraç
                continue;
            }
            let end = block_end(s, i);
            let body = &s[i + 1..end];
            if let Some(at) = prelude.strip_prefix('@') {
                let enter = match at.split_once(|c: char| c.is_ascii_whitespace() || c == '(') {
                    Some((name, _)) if name.eq_ignore_ascii_case("media") => media_matches(&at[5..], viewport),
                    Some((name, _)) => name.eq_ignore_ascii_case("layer"),
                    None => at.eq_ignore_ascii_case("layer"),
                };
                if enter && depth < 8 {
                    self.block(body, viewport, depth + 1);
                }
            } else {
                let (normal, important) = parse_declarations(body);
                if normal != Props::default() || important != Props::default() {
                    for sel in prelude.split(',').filter_map(parse_selector) {
                        self.push(Rule { spec: sel.specificity(), sel, normal, important });
                    }
                }
            }
            pos = end + 1;
        }
    }

    fn push(&mut self, r: Rule) {
        let c = &r.sel.parts[0];
        let key = if let Some(i) = &c.id {
            alloc::format!("#{i}")
        } else if let Some(cl) = c.classes.first() {
            alloc::format!(".{cl}")
        } else {
            c.tag.clone().unwrap_or_else(|| "*".to_string())
        };
        self.index.entry(key).or_default().push(self.rules.len());
        self.rules.push(r);
    }

    /// Öğeye uygulanan özellikler (`style` özniteliği dahil)
    pub fn props(&self, doc: &Document, n: NodeId) -> Props {
        let mut hits: Vec<usize> = Vec::new();
        if !self.rules.is_empty() {
            let mut look = |k: &str| {
                if let Some(v) = self.index.get(k) {
                    hits.extend(v.iter().copied().filter(|&r| self.rules[r].sel.matches(doc, n)));
                }
            };
            look("*");
            look(doc.tag(n));
            if let Some(id) = doc.attr(n, "id") {
                look(&alloc::format!("#{id}"));
            }
            for c in doc.attr(n, "class").unwrap_or("").split_ascii_whitespace() {
                look(&alloc::format!(".{c}"));
            }
            hits.sort_by_key(|&r| (self.rules[r].spec, r));
        }
        let inline = doc.attr(n, "style").map(parse_declarations);
        let mut p = Props::default();
        hits.iter().for_each(|&r| p.apply(&self.rules[r].normal));
        if let Some((n, _)) = &inline {
            p.apply(n);
        }
        hits.iter().for_each(|&r| p.apply(&self.rules[r].important));
        if let Some((_, i)) = &inline {
            p.apply(i);
        }
        p
    }
}
