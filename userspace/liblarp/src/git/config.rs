//! `.git/config` ve `~/.gitconfig`: okuma ve yerinde değiştirme.

use super::object::Res;
use super::os;
use crate::dil;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Anahtarlar `bölüm.alt.ad` biçiminde; bölüm ve ad küçük harf
#[derive(Default, Clone)]
pub struct Config {
    pub values: Vec<(String, String)>,
}

/// `bölüm.alt.ad` → kurallı hali
pub fn canonical(key: &str) -> Option<String> {
    let (section, rest) = key.split_once('.')?;
    let (sub, name) = rest.rsplit_once('.').map_or((None, rest), |(s, n)| (Some(s), n));
    let ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !ok(section) || !ok(name) || !name.as_bytes()[0].is_ascii_alphabetic() || sub.is_some_and(|s| s.contains('\n')) {
        return None;
    }
    let (s, n) = (section.to_ascii_lowercase(), name.to_ascii_lowercase());
    Some(match sub {
        Some(sub) => format!("{s}.{sub}.{n}"),
        None => format!("{s}.{n}"),
    })
}

/// `[bölüm "alt"]` → `bölüm.alt`
fn section(l: &str) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut sub: Option<String> = None;
    let mut quoted = false;
    let mut it = l.char_indices().skip(1);
    while let Some((i, c)) = it.next() {
        match (&mut sub, quoted, c) {
            (Some(s), true, '\\') => s.push(it.next()?.1),
            (_, true, '"') => quoted = false,
            (Some(s), true, c) => s.push(c),
            (None, _, '"') => {
                sub = Some(String::new());
                quoted = true;
            }
            (_, false, ']') => {
                let n = name.trim().to_ascii_lowercase();
                return Some((sub.map_or(n.clone(), |s| format!("{n}.{s}")), i + 1));
            }
            (None, _, c) => name.push(c),
            _ => {}
        }
    }
    None
}

fn value(raw: &str) -> String {
    let mut out = String::new();
    // Tırnak dışındaki sondaki boşluklar atılır
    let mut keep = 0;
    let mut quoted = false;
    let mut it = raw.trim_start().chars();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                quoted = !quoted;
                keep = out.len();
            }
            '#' | ';' if !quoted => break,
            '\\' => {
                match it.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('b') => out.push('\u{8}'),
                    Some(c) => out.push(c),
                    None => {}
                }
                keep = out.len();
            }
            c => {
                out.push(c);
                if quoted || !c.is_whitespace() {
                    keep = out.len();
                }
            }
        }
    }
    out.truncate(keep);
    out
}

/// Satırlar: (metindeki aralık, bölüm, ad ve değer)
struct Line {
    start: usize,
    end: usize,
    section: String,
    entry: Option<(String, String)>,
}

fn lines(text: &str) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut cur = String::new();
    let mut at = 0;
    while at < text.len() {
        let start = at;
        // Sondaki ters eğik çizgi satırı uzatır
        let mut logical = String::new();
        loop {
            let end = text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
            let l = text[at..end].trim_end_matches(['\n', '\r']);
            at = end;
            let slashes = l.len() - l.trim_end_matches('\\').len();
            if slashes % 2 == 1 && at < text.len() {
                logical.push_str(&l[..l.len() - 1]);
                continue;
            }
            logical.push_str(l);
            break;
        }
        let mut l = logical.trim();
        if l.starts_with('[')
            && let Some((s, n)) = section(l)
        {
            cur = s;
            out.push(Line { start, end: at, section: cur.clone(), entry: None });
            l = l[n..].trim();
        }
        if l.is_empty() || l.starts_with(['#', ';']) || cur.is_empty() {
            if out.last().is_none_or(|o| o.start != start) {
                out.push(Line { start, end: at, section: cur.clone(), entry: None });
            }
            continue;
        }
        let (k, v) = match l.split_once('=') {
            Some((k, v)) => (k.trim(), value(v)),
            None => (l, "true".into()),
        };
        out.push(Line { start, end: at, section: cur.clone(), entry: Some((k.to_ascii_lowercase(), v)) });
    }
    out
}

pub fn parse(text: &str) -> Vec<(String, String)> {
    lines(text).into_iter().filter_map(|l| l.entry.map(|(k, v)| (format!("{}.{k}", l.section), v))).collect()
}

fn quote(v: &str) -> String {
    let mut s = String::new();
    for c in v.chars() {
        match c {
            '"' | '\\' => s.extend(['\\', c]),
            '\n' => s.push_str("\\n"),
            '\t' => s.push_str("\\t"),
            c => s.push(c),
        }
    }
    if v.starts_with(' ') || v.ends_with(' ') || v.contains(['#', ';']) { format!("\"{s}\"") } else { s }
}

/// Metindeki değeri değiştirir; `None`: siler, `add`: aynı addan bir tane daha
pub fn edit(text: &str, key: &str, new: Option<&str>, add: bool) -> String {
    let (sec, name) = key.rsplit_once('.').unwrap_or((key, ""));
    let ls = lines(text);
    let hit = |l: &&Line| l.section == sec && l.entry.as_ref().is_some_and(|e| e.0 == name);
    let mut out = String::new();
    let Some(v) = new else {
        let gone: Vec<usize> = ls.iter().filter(hit).map(|l| l.start).collect();
        for l in &ls {
            if !(gone.contains(&l.start) && l.entry.is_some()) {
                out.push_str(&text[l.start..l.end]);
            }
        }
        return drop_empty(&out, sec);
    };
    let line = format!("\t{name} = {}\n", quote(v));
    if let Some(l) = ls.iter().rev().find(hit).filter(|_| !add) {
        return format!("{}{line}{}", &text[..l.start], &text[l.end..]);
    }
    if let Some(l) = ls.iter().rev().find(|l| l.section == sec) {
        let head = &text[..l.end];
        let nl = if head.ends_with('\n') { "" } else { "\n" };
        return format!("{head}{nl}{line}{}", &text[l.end..]);
    }
    out.push_str(text);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    let (s, sub) = sec.split_once('.').map_or((sec, None), |(s, b)| (s, Some(b)));
    match sub {
        Some(b) => out += &format!("[{s} \"{}\"]\n{line}", b.replace('\\', "\\\\").replace('"', "\\\"")),
        None => out += &format!("[{s}]\n{line}"),
    }
    out
}

/// İçinde hiçbir şey kalmayan bölümün başlığını siler.
fn drop_empty(text: &str, sec: &str) -> String {
    let ls = lines(text);
    if ls.iter().any(|l| l.section == sec && !text[l.start..l.end].trim_start().starts_with('[') && !text[l.start..l.end].trim().is_empty()) {
        return text.into();
    }
    ls.iter().filter(|l| l.section != sec).map(|l| &text[l.start..l.end]).collect()
}

/// Bölümü bütünüyle siler.
pub fn remove_section(text: &str, sec: &str) -> String {
    let ls = lines(text);
    let mut last = usize::MAX;
    let mut out = String::new();
    for l in ls.iter().filter(|l| l.section != sec) {
        if l.start != last {
            out.push_str(&text[l.start..l.end]);
            last = l.start;
        }
    }
    out
}

impl Config {
    pub fn load(files: &[String]) -> Config {
        let mut c = Config::default();
        for f in files {
            if let Ok(d) = os::read(f) {
                c.values.extend(parse(&String::from_utf8_lossy(&d)));
            }
        }
        // `git -c ad=değer`
        c.values.extend(super::cmd::extra_config());
        c
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.values.iter().filter(move |(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn bool(&self, key: &str, default: bool) -> bool {
        match self.get(key).map(|v| v.to_ascii_lowercase()).as_deref() {
            Some("true" | "yes" | "on" | "1") => true,
            Some("false" | "no" | "off" | "0" | "") => false,
            _ => default,
        }
    }
}

/// Dosyadaki tek bir değeri değiştirir.
pub fn set(file: &str, key: &str, new: Option<&str>, add: bool) -> Res<()> {
    let key = canonical(key).ok_or_else(|| dil!(format!("geçersiz ayar adı: {key}" => "invalid key: {key}")))?;
    let text = os::read(file).map(|d| String::from_utf8_lossy(&d).to_string()).unwrap_or_default();
    os::write(file, edit(&text, &key, new, add).as_bytes())
}
