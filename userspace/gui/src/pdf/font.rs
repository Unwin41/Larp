//! PDF yazı tipleri: kodların gliflere, genişliklere ve metne çevrilmesi.
//! Gömülü olmayanların yerine Larp'ın kendi yazı tipleri geçer.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};

use super::filter;
use super::object::{Dict, File, Lexer, Obj, Stream, Tok};
use super::tablo;
use super::type1::Type1;
use crate::cff::Cff;
use crate::ttf::Face;

type Pt = (f32, f32);

enum Body {
    True(Face),
    Cff(Cff),
    Type1(Type1),
    /// Yerine geçen: yüz ve eğiklik
    Other(Rc<Face>, f32),
    /// Glifleri içerik akışı olan yazı tipi
    Three {
        procs: Rc<Dict>,
        m: [f32; 6],
        res: Option<Rc<Dict>>,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Pick {
    None,
    Id(u16),
    Name(Rc<str>),
}

pub struct Font {
    /// Belge içinde tekil numara (glif önbelleği için)
    pub id: u32,
    body: Body,
    /// Tek baytlık yazı tipi: 256 glif; birleşikte boş
    picks: Vec<Pick>,
    names: Vec<Option<Rc<str>>>,
    widths: Vec<f32>,
    unicode: Option<CMap>,
    cid: Option<Cid>,
    /// Gömülü tablodan glif → karakter; ilk gerektiğinde kurulur
    back: OnceCell<BTreeMap<u16, char>>,
}

/// Birleşik (Type0) yazı tipinin CID bölümü
struct Cid {
    cmap: Option<CMap>,
    /// Kodun kendisi Unicode'dur (`UniJIS-UTF16-H` gibi)
    plain: bool,
    widths: BTreeMap<u32, f32>,
    dw: f32,
    vertical: bool,
    /// (w1, vx, vy)
    down: BTreeMap<u32, [f32; 3]>,
    dw2: [f32; 2],
    to_gid: Option<Vec<u8>>,
    /// Gömülü değil ve kodlaması yok: kodlar yazı tipinin kendi glif numaralarıdır
    loose: bool,
    asian: bool,
    /// CFF'te CID → glif
    by_cid: Option<BTreeMap<u16, u16>>,
}

impl Cid {
    /// `ToUnicode` yoksa kodun metin karşılığı
    fn guess(&self, c: u32) -> Option<char> {
        if self.plain {
            return char::from_u32(c);
        }
        if !self.loose {
            return None;
        }
        // Adobe'nin Asya dizilerinde ASCII 1'den başlar
        if self.asian {
            return char::from_u32(c + 31).filter(|c| matches!(c, ' '..='~'));
        }
        // Özel bir glif eşlemesi varsa kodlar çoğu kez Unicode'dur
        if self.to_gid.is_some() {
            return char::from_u32(c);
        }
        // Yaygın TrueType yazı tiplerinde glifler Macintosh sırasındadır: 3 boşluk, 36 `A`
        unicode_of(tablo::MAC.split(' ').nth(mac_name(c)?)?)?.chars().next()
    }
}

/// Macintosh glif sırasındaki yerin MacRoman kodu
fn mac_name(i: u32) -> Option<usize> {
    match i {
        3..=97 => Some(i as usize + 29),
        98..=225 => Some(i as usize + 30),
        _ => None,
    }
}

pub struct Char {
    pub code: u32,
    /// Kodun bayt sayısı (sözcük aralığı yalnızca tek baytlık 32'ye uygulanır)
    pub bytes: usize,
    pub glyph: u32,
    /// İlerleme, 1.0 = em
    pub w: f32,
    /// Dikey yazımda harfin başlangıç kayması
    pub shift: Option<(f32, f32)>,
}

// ─────────────────────────────── CMap ───────────────────────────────

#[derive(Default, Debug)]
pub struct CMap {
    /// bayt sayısı, ilk, son
    spaces: Vec<(usize, u32, u32)>,
    /// ilk, son, CID
    cids: Vec<(u32, u32, u32)>,
    text: BTreeMap<u32, String>,
    vertical: bool,
}

fn code(s: &[u8]) -> u32 {
    s.iter().take(4).fold(0, |v, b| v << 8 | *b as u32)
}

pub fn utf16(s: &[u8]) -> String {
    char::decode_utf16(s.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]]))).map(|c| c.unwrap_or('\u{fffd}')).collect()
}

impl CMap {
    fn parse(f: &File, s: &Stream, depth: u32) -> CMap {
        let d = filter::data(f, s, false);
        let mut m = CMap::default();
        if let Obj::Stream(u) = f.of(&s.dict, "UseCMap")
            && depth < 4
        {
            m = CMap::parse(f, &u, depth + 1);
        }
        m.vertical = f.of(&s.dict, "WMode").int() == Some(1);
        let mut l = Lexer::new(&d, 0);
        let mut last: Vec<Obj> = Vec::new();
        loop {
            match l.object(false, 0) {
                Ok(o) => {
                    last.push(o);
                    if last.len() > 200 {
                        last.drain(..100);
                    }
                }
                Err(Tok::End) => break,
                Err(Tok::Word(a, b)) => {
                    match &d[a..b] {
                        b"begincodespacerange" => m.block(&mut l, 2, |m, v| {
                            if let [Obj::Str(a), Obj::Str(b)] = v {
                                m.spaces.push((a.len().clamp(1, 4), code(a), code(b)));
                            }
                        }),
                        b"begincidrange" => m.block(&mut l, 3, |m, v| {
                            if let [Obj::Str(a), Obj::Str(b), Obj::Num(c)] = v {
                                m.cids.push((code(a), code(b), *c as u32));
                            }
                        }),
                        b"begincidchar" => m.block(&mut l, 2, |m, v| {
                            if let [Obj::Str(a), Obj::Num(c)] = v {
                                m.cids.push((code(a), code(a), *c as u32));
                            }
                        }),
                        b"beginbfchar" => m.block(&mut l, 2, |m, v| {
                            if let [Obj::Str(a), Obj::Str(t)] = v {
                                m.text.insert(code(a), target(t, 0));
                            }
                        }),
                        b"beginbfrange" => m.block(&mut l, 3, |m, v| {
                            let [Obj::Str(a), Obj::Str(b), t] = v else { return };
                            let (a, b) = (code(a), code(b));
                            for (i, c) in (a..=b).take(65536).enumerate() {
                                match t {
                                    Obj::Str(t) => m.text.insert(c, target(t, i as u32)),
                                    Obj::Arr(v) => match v.get(i) {
                                        Some(Obj::Str(t)) => m.text.insert(c, target(t, 0)),
                                        _ => break,
                                    },
                                    _ => break,
                                };
                            }
                        }),
                        b"def" => {
                            if let [.., Obj::Name(n), Obj::Num(v)] = &last[..]
                                && &**n == "WMode"
                            {
                                m.vertical = *v == 1.0;
                            }
                        }
                        _ => {}
                    }
                    last.clear();
                }
                Err(_) => {}
            }
        }
        m.cids.sort_unstable();
        m
    }

    fn block(&mut self, l: &mut Lexer, n: usize, put: impl Fn(&mut CMap, &[Obj])) {
        let mut v = Vec::new();
        while let Ok(o) = l.object(false, 0) {
            v.push(o);
            if v.len() == n {
                put(self, &v);
                v.clear();
            }
        }
    }

    fn cid(&self, c: u32) -> Option<u32> {
        let i = self.cids.partition_point(|r| r.0 <= c);
        self.cids[..i].iter().rev().take(8).find(|r| c <= r.1).map(|r| r.2 + (c - r.0))
    }

    /// Sıradaki kod ve bayt sayısı
    fn next(&self, s: &[u8]) -> (u32, usize) {
        let mut v = 0;
        for n in 1..=s.len().min(4) {
            v = v << 8 | s[n - 1] as u32;
            // Her bayt kendi aralığında olmalı
            let fits = |r: &(usize, u32, u32)| r.0 == n && (0..n).all(|i| (r.1 >> (8 * i) & 255..=r.2 >> (8 * i) & 255).contains(&(v >> (8 * i) & 255)));
            if self.spaces.iter().any(fits) {
                return (v, n);
            }
        }
        let n = self.spaces.iter().map(|r| r.0).min().unwrap_or(1).min(s.len());
        (code(&s[..n]), n)
    }
}

/// ToUnicode hedefi: UTF-16BE; `add` son birime eklenir
fn target(t: &[u8], add: u32) -> String {
    if t.len() == 1 {
        return char::from_u32(t[0] as u32 + add).map(String::from).unwrap_or_default();
    }
    if add == 0 {
        return utf16(t);
    }
    let mut s = utf16(t);
    if let Some(c) = s.pop() {
        s.push(char::from_u32((c as u32).saturating_add(add)).unwrap_or('\u{fffd}'));
    }
    s
}

// ─────────────────────────────── Glif adları ───────────────────────────────

/// Glif adının Unicode karşılığı
pub fn unicode_of(name: &str) -> Option<String> {
    let mut out = String::new();
    // f_f_i.alt
    for part in name.split('.').next()?.split('_') {
        if let Some(u) = lookup(part) {
            out.extend(u.split(',').filter_map(|h| char::from_u32(u32::from_str_radix(h, 16).ok()?)));
            continue;
        }
        let hex = |s: &str| if s.len() >= 4 && s.bytes().all(|c| c.is_ascii_hexdigit()) { u32::from_str_radix(s, 16).ok() } else { None };
        let c = if let Some(r) = part.strip_prefix("uni") { hex(r.get(..4)?) } else { part.strip_prefix('u').and_then(hex) };
        out.push(char::from_u32(c?)?);
    }
    (!out.is_empty()).then_some(out)
}

/// Sıralı listede ikili arama (satır başlarına oturarak)
fn lookup(name: &str) -> Option<&'static str> {
    let d = tablo::NAMES;
    let b = d.as_bytes();
    let (mut lo, mut hi) = (0, b.len());
    while lo < hi {
        let mut s = (lo + hi) / 2;
        while s > lo && b[s - 1] != b'\n' {
            s -= 1;
        }
        let e = s + b[s..].iter().position(|c| *c == b'\n')?;
        let (n, u) = d[s..e].split_once(' ')?;
        match n.as_bytes().cmp(name.as_bytes()) {
            core::cmp::Ordering::Equal => return Some(u),
            core::cmp::Ordering::Less => lo = e + 1,
            core::cmp::Ordering::Greater => hi = s,
        }
    }
    None
}

fn table(s: &'static str) -> Vec<Option<Rc<str>>> {
    s.split(' ').map(|n| if n == "-" { None } else { Some(n.into()) }).collect()
}

// ─────────────────────────────── TrueType tabloları ───────────────────────────────

fn rd(d: &[u8], at: usize, n: usize) -> u32 {
    (0..n).fold(0, |v, i| v << 8 | at.checked_add(i).and_then(|i| d.get(i)).copied().unwrap_or(0) as u32)
}

fn find_table(d: &[u8], tag: &[u8; 4]) -> Option<usize> {
    (0..rd(d, 4, 2) as usize).map(|i| 12 + i * 16).find(|r| d.get(*r..*r + 4) == Some(tag)).map(|r| rd(d, r + 8, 4) as usize)
}

/// Karakter tabloları: (platform, kodlama, yer)
fn cmaps(d: &[u8]) -> Vec<(u32, u32, usize)> {
    let Some(t) = find_table(d, b"cmap") else { return Vec::new() };
    (0..rd(d, t + 2, 2) as usize).map(|i| t + 4 + i * 8).map(|r| (rd(d, r, 2), rd(d, r + 2, 2), t + rd(d, r + 4, 4) as usize)).collect()
}

/// Tablodaki her (karakter, glif) çifti
fn cmap_walk(d: &[u8], t: usize, mut f: impl FnMut(u32, u16)) {
    // Bozuk tablo sonsuza dek oyalamasın
    let mut left = 200_000u32;
    let mut span = |a: u32, b: u32| {
        for c in a..=b {
            if left == 0 {
                return;
            }
            left -= 1;
            let g = cmap_get(d, t, c);
            if g != 0 {
                f(c, g);
            }
        }
    };
    match rd(d, t, 2) {
        0 => span(0, 255),
        4 => {
            let n = rd(d, t + 6, 2) as usize / 2;
            for i in 0..n {
                span(rd(d, t + 16 + n * 2 + i * 2, 2), rd(d, t + 14 + i * 2, 2).min(0xfffe));
            }
        }
        6 => {
            let (a, n) = (rd(d, t + 6, 2), rd(d, t + 8, 2));
            span(a, a + n);
        }
        12 => {
            for i in 0..rd(d, t + 12, 4).min(20_000) as usize {
                let (a, b) = (rd(d, t + 16 + i * 12, 4), rd(d, t + 20 + i * 12, 4));
                if a <= b && b <= 0x10_ffff {
                    span(a, b);
                }
            }
        }
        _ => {}
    }
}

fn cmap_get(d: &[u8], t: usize, c: u32) -> u16 {
    match rd(d, t, 2) {
        0 if c < 256 => rd(d, t + 6 + c as usize, 1) as u16,
        4 if c < 65536 => {
            let n = rd(d, t + 6, 2) as usize / 2;
            for i in 0..n {
                let end = rd(d, t + 14 + i * 2, 2);
                if c > end {
                    continue;
                }
                let start = rd(d, t + 16 + n * 2 + i * 2, 2);
                if c < start {
                    return 0;
                }
                let delta = rd(d, t + 16 + n * 4 + i * 2, 2);
                let at = t + 16 + n * 6 + i * 2;
                let ro = rd(d, at, 2) as usize;
                if ro == 0 || ro == 0xffff {
                    return (c + delta) as u16;
                }
                let g = rd(d, at + ro + (c - start) as usize * 2, 2);
                return if g == 0 { 0 } else { (g + delta) as u16 };
            }
            0
        }
        6 => {
            let first = rd(d, t + 6, 2);
            if c >= first && c - first < rd(d, t + 8, 2) { rd(d, t + 10 + (c - first) as usize * 2, 2) as u16 } else { 0 }
        }
        12 => {
            for i in 0..rd(d, t + 12, 4).min(100_000) as usize {
                let r = t + 16 + i * 12;
                if (rd(d, r, 4)..=rd(d, r + 4, 4)).contains(&c) {
                    return (rd(d, r + 8, 4) + c - rd(d, r, 4)) as u16;
                }
            }
            0
        }
        _ => 0,
    }
}

/// `post` tablosundaki glif adları
fn post_names(d: &[u8]) -> BTreeMap<Vec<u8>, u16> {
    let mut out = BTreeMap::new();
    let Some(t) = find_table(d, b"post") else { return out };
    if rd(d, t, 4) != 0x20000 {
        return out;
    }
    let n = rd(d, t + 32, 2) as usize;
    let mut names = Vec::new();
    let mut p = t + 34 + n * 2;
    while names.len() < n && p < d.len() {
        let l = d[p] as usize;
        let Some(s) = d.get(p + 1..p + 1 + l) else { break };
        names.push(s);
        p += 1 + l;
    }
    let mac: Vec<&str> = tablo::MAC.split(' ').collect();
    for g in 0..n {
        // İlk 258 ad Macintosh sırasıdır
        let i = rd(d, t + 34 + g * 2, 2) as usize;
        let own = i.checked_sub(258).and_then(|i| names.get(i).copied());
        if let Some(s) = own.or_else(|| mac_name(i as u32).and_then(|n| mac.get(n)).map(|s| s.as_bytes())) {
            out.entry(s.to_vec()).or_insert(g as u16);
        }
    }
    out
}

// ─────────────────────────────── Yazı tipi ───────────────────────────────

/// Belgenin yüklediği yazı tipleri ve yerine geçen yüzler
#[derive(Default)]
pub struct Fonts {
    faces: RefCell<BTreeMap<&'static str, Option<Rc<Face>>>>,
    next: core::cell::Cell<u32>,
}

impl Fonts {
    fn face(&self, name: &'static str) -> Option<Rc<Face>> {
        self.faces.borrow_mut().entry(name).or_insert_with(|| larp::fs::read(&alloc::format!("/usr/share/fonts/{name}.ttf")).ok().and_then(Face::parse).map(Rc::new)).clone()
    }

    /// Ada ve özelliklere en yakın Larp yazı tipi
    fn stand_in(&self, base: &str, flags: i64, slanted: bool) -> Option<(Rc<Face>, f32)> {
        let n = base.to_lowercase();
        let any = |l: &[&str]| l.iter().any(|s| n.contains(s));
        let bold = any(&["bold", "black", "heavy", "demi"]) || flags & 1 << 18 != 0;
        let italic = slanted || flags & 64 != 0 || any(&["italic", "oblique", "slanted"]);
        if any(&["symbol", "dingbat", "wingding", "webding"]) {
            return Some((self.face("DejaVuSans")?, 0.0));
        }
        if flags & 1 != 0 || any(&["courier", "mono", "consol", "typewriter", "fixed", "cmtt"]) {
            let f = self.face(if bold { "LiberationMono-Bold" } else { "LiberationMono-Regular" })?;
            return Some((f, if italic { 0.2 } else { 0.0 }));
        }
        let sans = any(&["sans", "arial", "helvet", "verdana", "tahoma", "calibri", "segoe", "gothic"]);
        let serif =
            !sans && (flags & 2 != 0 || any(&["times", "serif", "roman", "georgia", "garamond", "palatino", "bookman", "century", "cambria", "minion", "song", "mincho", "cmr"]));
        let name = match (serif, bold, italic) {
            (false, false, false) => "LiberationSans-Regular",
            (false, true, false) => "LiberationSans-Bold",
            (false, false, true) => "LiberationSans-Italic",
            (false, true, true) => "LiberationSans-BoldItalic",
            (true, false, false) => "LiberationSerif-Regular",
            (true, true, false) => "LiberationSerif-Bold",
            (true, false, true) => "LiberationSerif-Italic",
            (true, true, true) => "LiberationSerif-BoldItalic",
        };
        Some((self.face(name)?, 0.0))
    }

    pub fn load(&self, f: &File, d: &Rc<Dict>) -> Option<Font> {
        let id = self.next.get();
        self.next.set(id + 1);
        let sub = f.of(d, "Subtype");
        let unicode = f.of(d, "ToUnicode").stream().map(|s| CMap::parse(f, s, 0)).filter(|m| !m.text.is_empty());
        match sub.name().unwrap_or("") {
            "Type0" => self.composite(f, d, id, unicode),
            "Type3" => three(f, d, id, unicode),
            k => self.simple(f, d, id, unicode, k),
        }
    }

    fn simple(&self, f: &File, d: &Rc<Dict>, id: u32, unicode: Option<CMap>, _kind: &str) -> Option<Font> {
        let base = f.of(d, "BaseFont");
        let base = base.name().unwrap_or("");
        let base = base.split_once('+').filter(|x| x.0.len() == 6).map_or(base, |x| x.1);
        let desc = f.of(d, "FontDescriptor");
        let desc = desc.dict().cloned().unwrap_or_default();
        let flags = f.of(&desc, "Flags").int().unwrap_or(0);
        let body = embedded(f, &desc);
        let lower = base.to_lowercase();
        let zapf = lower.contains("dingbats");
        let symbol = lower.starts_with("symbol") && !lower.contains("mt,") || lower == "symbolmt";
        // Taban kodlama
        let enc = f.of(d, "Encoding");
        let base_name = enc.name().map(String::from).or_else(|| enc.dict().and_then(|e| f.of(e, "BaseEncoding").name().map(String::from)));
        let named = base_name.as_deref().and_then(encoding);
        let mut names = match (named, &body) {
            (Some(t), _) if !(body.is_none() && (zapf || symbol)) => table(t),
            (_, Some(Body::Type1(t))) if !t.encoding.is_empty() => (0..=255u8).map(|c| t.encoding.get(&c).cloned()).collect(),
            (_, Some(Body::Cff(c))) if !c.cid => (0..256).map(|i| c.name(c.encoding[i] as usize).filter(|n| *n != ".notdef").map(Rc::from)).collect(),
            _ if zapf => table(tablo::ZAPF),
            _ if symbol => table(tablo::SYMBOL),
            (_, Some(Body::True(_))) => vec![None; 256],
            _ => table(tablo::STANDARD),
        };
        let mut diffs = false;
        if let Some(e) = enc.dict() {
            let mut c = 0usize;
            for o in f.of(e, "Differences").arr() {
                match f.get(o) {
                    Obj::Num(v) => c = v as usize,
                    Obj::Name(n) => {
                        if let Some(s) = names.get_mut(c) {
                            *s = if &*n == ".notdef" { None } else { Some(n) };
                            diffs = true;
                        }
                        c += 1;
                    }
                    _ => {}
                }
            }
        }
        let body = match body {
            Some(b) => b,
            None => {
                let slanted = f.of(&desc, "ItalicAngle").num().is_some_and(|a| a != 0.0);
                let (face, slant) = self.stand_in(base, flags, slanted)?;
                Body::Other(face, slant)
            }
        };
        let picks: Vec<Pick> = match &body {
            Body::True(face) => {
                let use_names = named.is_some() && (flags & 4 == 0 || diffs) || diffs;
                true_picks(face, &names, use_names, flags & 4 != 0, base_name.as_deref())
            }
            Body::Cff(c) => {
                let mut by: BTreeMap<&str, u16> = BTreeMap::new();
                if !c.cid {
                    for g in (0..c.glyphs()).rev() {
                        if let Some(n) = c.name(g) {
                            by.insert(n, g as u16);
                        }
                    }
                }
                (0..256)
                    .map(|i| {
                        let own = c.encoding[i];
                        match &names[i] {
                            _ if c.cid => Pick::Id(own.max(i as u16)),
                            Some(n) => match by.get(&**n).or_else(|| by.get(other_name(n)?)) {
                                Some(g) => Pick::Id(*g),
                                None if own != 0 && !diffs => Pick::Id(own),
                                None => Pick::None,
                            },
                            None if own != 0 => Pick::Id(own),
                            None => Pick::None,
                        }
                    })
                    .collect()
            }
            Body::Type1(t) => (0..256)
                .map(|i| match &names[i] {
                    Some(n) if t.has(n) => Pick::Name(n.clone()),
                    Some(n) => other_name(n).filter(|o| t.has(o)).map_or(Pick::None, |o| Pick::Name(o.into())),
                    None => Pick::None,
                })
                .collect(),
            Body::Other(face, _) => (0..256)
                .map(|i| {
                    let Some(n) = &names[i] else { return Pick::None };
                    let c = unicode_of(n).and_then(|s| s.chars().next()).or_else(|| unicode.as_ref()?.text.get(&(i as u32))?.chars().next());
                    c.map_or(Pick::None, |c| Pick::Id(stand_in_glyph(face, c)))
                })
                .collect(),
            Body::Three { .. } => return None,
        };
        // Genişlikler
        let first = f.of(d, "FirstChar").int().unwrap_or(0).clamp(0, 255) as usize;
        let given = f.nums(d.get("Widths"));
        let missing = f.of(&desc, "MissingWidth").num().unwrap_or(0.0);
        let widths = (0..256)
            .map(|i: usize| {
                if let Some(w) = i.checked_sub(first).and_then(|k| given.get(k)) {
                    return w / 1000.0;
                }
                if given.is_empty() {
                    if zapf || symbol {
                        let (table, w) = if zapf { (tablo::ZAPF, &tablo::ZAPF_W) } else { (tablo::SYMBOL, &tablo::SYMBOL_W) };
                        // Kodlama değiştirilmişse genişlik adından bulunur
                        let at = names[i].as_ref().and_then(|n| table.split(' ').position(|t| *t == **n)).unwrap_or(i);
                        return w[at] as f32 / 1000.0;
                    }
                    if let (Some(face), Pick::Id(g)) = (body.face(), &picks[i]) {
                        return face.advance(*g) / face.units();
                    }
                }
                missing / 1000.0
            })
            .collect();
        Some(Font { id, body, picks, names, widths, unicode, cid: None, back: OnceCell::new() })
    }

    fn composite(&self, f: &File, d: &Rc<Dict>, id: u32, unicode: Option<CMap>) -> Option<Font> {
        let list = f.of(d, "DescendantFonts");
        let sub = f.get(list.arr().first().unwrap_or(&list));
        let sub = sub.dict()?;
        let desc = f.of(sub, "FontDescriptor");
        let desc = desc.dict().cloned().unwrap_or_default();
        let enc = f.of(d, "Encoding");
        let name = enc.name().unwrap_or("");
        let mut plain = false;
        let cmap = match &enc {
            Obj::Stream(s) => {
                let mut m = CMap::parse(f, s, 0);
                if m.spaces.is_empty() {
                    m.spaces.push((2, 0, 0xffff));
                }
                Some(m)
            }
            _ if name.starts_with("Identity") || name.is_empty() => None,
            _ => {
                // Hazır CMap'lerin yalnızca kod uzunlukları bilinir
                let mut m = CMap::default();
                if name.contains("UCS2") || name.contains("UTF16") {
                    plain = true;
                    m.spaces.push((2, 0, 0xffff));
                } else if name.contains("RKSJ") {
                    m.spaces.extend([(1, 0, 0x80), (1, 0xa0, 0xdf), (2, 0x8100, 0x9fff), (2, 0xe000, 0xfcff)]);
                } else if name == "H" || name == "V" {
                    m.spaces.push((2, 0, 0xffff));
                } else {
                    m.spaces.extend([(1, 0, 0x80), (2, 0x8100, 0xfeff)]);
                }
                m.vertical = name.ends_with("-V") || name == "V";
                Some(m)
            }
        };
        let vertical = cmap.as_ref().map_or(name.ends_with("-V"), |m| m.vertical);
        let body = match embedded(f, &desc) {
            Some(b) => b,
            None => {
                let base = f.of(sub, "BaseFont");
                let slanted = f.of(&desc, "ItalicAngle").num().is_some_and(|a| a != 0.0);
                let (face, slant) = self.stand_in(base.name().unwrap_or(""), f.of(&desc, "Flags").int().unwrap_or(0), slanted)?;
                Body::Other(face, slant)
            }
        };
        let mut widths = BTreeMap::new();
        spread(f, sub.get("W"), 1, |c, v| {
            widths.insert(c, v[0] / 1000.0);
        });
        let mut down = BTreeMap::new();
        if vertical {
            spread(f, sub.get("W2"), 3, |c, v| {
                down.insert(c, [v[0] / 1000.0, v[1] / 1000.0, v[2] / 1000.0]);
            });
        }
        let dw2 = f.nums(sub.get("DW2"));
        let dw2 = if let [a, b, ..] = dw2[..] { [a / 1000.0, b / 1000.0] } else { [0.88, -1.0] };
        let to_gid = f.of(sub, "CIDToGIDMap").stream().map(|s| filter::data(f, s, false));
        let by_cid = match &body {
            Body::Cff(c) if c.cid => Some(c.charset.iter().enumerate().rev().map(|(g, c)| (*c, g as u16)).collect()),
            _ => None,
        };
        let dw = f.of(sub, "DW").num().unwrap_or(1000.0) / 1000.0;
        let info = f.of(sub, "CIDSystemInfo");
        let info = info.dict().map(|d| f.of(d, "Ordering")).unwrap_or_default();
        let asian = matches!(info.str(), Some(b"Japan1" | b"GB1" | b"CNS1" | b"Korea1" | b"KR"));
        let loose = cmap.is_none() && matches!(body, Body::Other(..));
        let cid = Cid { cmap, plain, loose, asian, widths, dw, vertical, down, dw2, to_gid, by_cid };
        Some(Font { id, body, picks: Vec::new(), names: Vec::new(), widths: Vec::new(), unicode, cid: Some(cid), back: OnceCell::new() })
    }
}

impl Body {
    fn face(&self) -> Option<&Face> {
        match self {
            Body::True(f) => Some(f),
            Body::Other(f, _) => Some(f),
            _ => None,
        }
    }
}

/// `[c [w…] c1 c2 w …]` dizisini açar; her girişte `n` değer vardır
fn spread(f: &File, o: &Obj, n: usize, mut put: impl FnMut(u32, &[f32])) {
    let a = f.get(o);
    let a = a.arr();
    let mut i = 0;
    while i + 1 < a.len() {
        let c = f.get(&a[i]).num().unwrap_or(0.0).max(0.0) as u32;
        let next = f.get(&a[i + 1]);
        if let Obj::Arr(v) = &next {
            let v: Vec<f32> = v.iter().map(|x| f.get(x).num().unwrap_or(0.0)).collect();
            for (k, w) in v.chunks_exact(n).enumerate() {
                put(c.saturating_add(k as u32), w);
            }
            i += 2;
        } else {
            let last = next.num().unwrap_or(0.0).max(0.0) as u32;
            let v: Vec<f32> = (0..n).map(|k| a.get(i + 2 + k).and_then(|x| f.get(x).num()).unwrap_or(0.0)).collect();
            for c in (c..=last).take(65536) {
                put(c, &v);
            }
            i += 2 + n;
        }
    }
}

fn embedded(f: &File, desc: &Dict) -> Option<Body> {
    for k in ["FontFile2", "FontFile3", "FontFile"] {
        let Obj::Stream(s) = f.of(desc, k) else { continue };
        let mut d = filter::data(f, &s, false);
        if d.len() < 16 {
            continue;
        }
        if d.starts_with(b"ttcf") {
            // Koleksiyonun ilk yazı tipi: dizini başa alınır, tablo yerleri zaten dosya başına göredir
            let at = rd(&d, 12, 4) as usize;
            let end = at + 12 + rd(&d, at + 4, 2) as usize * 16;
            if end > d.len() {
                continue;
            }
            d.copy_within(at..end, 0);
        }
        // Anahtara değil içeriğe bakılır: karıştıran üreticiler çoktur
        let b = match &d[..4] {
            b"OTTO" => Cff::parse(d).map(Body::Cff),
            [0, 1, 0, 0] | b"true" => {
                if find_table(&d, b"glyf").is_none() && find_table(&d, b"CFF ").is_some() {
                    Cff::parse(d).map(Body::Cff)
                } else {
                    Face::parse_loose(d).map(Body::True)
                }
            }
            [b'%', b'!', ..] | [0x80, 1, ..] => Type1::parse(d).map(Body::Type1),
            [1, 0, _, 1..=4] => Cff::parse(d).map(Body::Cff),
            _ if k == "FontFile" => Type1::parse(d).map(Body::Type1),
            _ if k == "FontFile3" => Cff::parse(d).map(Body::Cff),
            _ => Face::parse_loose(d).map(Body::True),
        };
        if b.is_some() {
            return b;
        }
    }
    None
}

/// Aynı harfin öteki adı
fn other_name(n: &str) -> Option<&'static str> {
    Some(match n {
        "nbspace" | "nonbreakingspace" => "space",
        "sfthyphen" | "softhyphen" => "hyphen",
        "increment" => "Delta",
        "Delta" => "increment",
        "Omega" => "Ohm",
        "Ohm" => "Omega",
        "mu" => "mu1",
        "mu1" => "mu",
        "middot" => "periodcentered",
        "periodcentered" => "middot",
        "overscore" => "macron",
        "macron" => "overscore",
        "Tcedilla" => "Tcommaaccent",
        "Tcommaaccent" => "Tcedilla",
        "tcedilla" => "tcommaaccent",
        "tcommaaccent" => "tcedilla",
        "fi" => "f_i",
        "fl" => "f_l",
        _ => return None,
    })
}

fn stand_in_glyph(face: &Face, c: char) -> u16 {
    let g = face.lookup_cmap(c as u32);
    if g != 0 {
        return g;
    }
    // Yakın karşılıklar
    face.lookup_cmap(match c {
        '\u{2126}' => 0x3a9,
        '\u{2206}' => 0x394,
        '\u{b5}' => 0x3bc,
        '\u{2215}' => 0x2f,
        '\u{2219}' => 0xb7,
        '\u{a0}' => 0x20,
        '\u{ad}' | '\u{2010}' | '\u{2011}' => 0x2d,
        '\u{f8e8}' | '\u{f6da}' => 0xae,
        '\u{f8e9}' | '\u{f6d9}' => 0xa9,
        '\u{f8ea}' | '\u{f6db}' => 0x2122,
        // Simge yazı tipi alanı
        c @ '\u{f000}'..='\u{f0ff}' => c as u32 - 0xf000,
        _ => return 0,
    })
}

fn true_picks(face: &Face, names: &[Option<Rc<str>>], use_names: bool, symbolic: bool, base: Option<&str>) -> Vec<Pick> {
    let d = face.bytes();
    let maps = cmaps(d);
    let get = |p, e| maps.iter().find(|m| m.0 == p && m.1 == e).map(|m| m.2);
    let uni = get(3, 10).or(get(3, 1)).or_else(|| maps.iter().find(|m| m.0 == 0).map(|m| m.2));
    let (sym, mac) = (get(3, 0), get(1, 0));
    let post = if use_names { post_names(d) } else { BTreeMap::new() };
    let mac_table: Vec<&str> = tablo::MAC.split(' ').collect();
    let win: Vec<&str> = tablo::WIN.split(' ').collect();
    let raw = |c: u32| -> u16 {
        let mut g = 0;
        if let Some(t) = sym {
            for hi in [0xf000, 0, 0xf100, 0xf200] {
                g = cmap_get(d, t, hi + c);
                if g != 0 {
                    return g;
                }
            }
        }
        if let Some(t) = mac {
            g = cmap_get(d, t, c);
        }
        if g == 0
            && let Some(t) = uni
        {
            let u = win.get(c as usize).and_then(|n| unicode_of(n)).and_then(|s| s.chars().next()).map_or(c, |c| c as u32);
            g = cmap_get(d, t, u);
            if g == 0 {
                g = cmap_get(d, t, 0xf000 + c);
            }
        }
        if g == 0 && maps.is_empty() && c < face.glyphs() as u32 {
            g = c as u16;
        }
        g
    };
    (0..256u32)
        .map(|c| {
            let mut g = 0;
            if symbolic && sym.is_some() && base.is_none() {
                g = raw(c);
            }
            if g == 0
                && use_names
                && let Some(n) = &names[c as usize]
            {
                let u = unicode_of(n).and_then(|s| s.chars().next());
                if let (Some(t), Some(u)) = (uni, u) {
                    g = cmap_get(d, t, u as u32);
                }
                if g == 0
                    && let Some(t) = mac
                    && let Some(m) = mac_table.iter().position(|x| *x == &**n)
                {
                    g = cmap_get(d, t, m as u32);
                }
                if g == 0 {
                    g = post.get(n.as_bytes()).copied().unwrap_or(0);
                }
                if g == 0
                    && let (Some(t), Some(u)) = (sym, u)
                {
                    g = cmap_get(d, t, u as u32);
                }
                // Anlamsız adlarda yazı tipinin kendi eşlemesi daha güvenilir
                if g == 0 && u.is_none() && sym.is_some() {
                    g = raw(c);
                }
                // `g12`, `glyph12`, `cid12` gibi adlar numarayı söyler
                if g == 0 {
                    let digits = n.trim_start_matches(|c: char| c.is_ascii_alphabetic());
                    if digits.len() < n.len() && u.is_none() {
                        g = digits.parse::<u16>().ok().filter(|v| *v < face.glyphs()).unwrap_or(0);
                    }
                }
            }
            if g == 0 && (!use_names || names[c as usize].is_none() || sym.is_some()) {
                g = raw(c);
            }
            if g == 0 { Pick::None } else { Pick::Id(g) }
        })
        .collect()
}

fn encoding(name: &str) -> Option<&'static str> {
    Some(match name {
        "WinAnsiEncoding" => tablo::WIN,
        "MacRomanEncoding" => tablo::MAC,
        "MacExpertEncoding" => tablo::EXPERT,
        "StandardEncoding" => tablo::STANDARD,
        _ => return None,
    })
}

fn three(f: &File, d: &Rc<Dict>, id: u32, unicode: Option<CMap>) -> Option<Font> {
    let procs = f.of(d, "CharProcs").dict()?.clone();
    let m = <[f32; 6]>::try_from(f.nums(d.get("FontMatrix"))).unwrap_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
    let mut names: Vec<Option<Rc<str>>> = vec![None; 256];
    let enc = f.of(d, "Encoding");
    if let Some(t) = enc.name().and_then(encoding) {
        names = table(t);
    }
    if let Some(e) = enc.dict() {
        if let Some(t) = f.of(e, "BaseEncoding").name().and_then(encoding) {
            names = table(t);
        }
        let mut c = 0usize;
        for o in f.of(e, "Differences").arr() {
            match f.get(o) {
                Obj::Num(v) => c = v as usize,
                Obj::Name(n) => {
                    if let Some(s) = names.get_mut(c) {
                        *s = Some(n);
                    }
                    c += 1;
                }
                _ => {}
            }
        }
    }
    let first = f.of(d, "FirstChar").int().unwrap_or(0).clamp(0, 255) as usize;
    let given = f.nums(d.get("Widths"));
    // Genişlikler glif uzayındadır
    let k = if m[0] != 0.0 { libm::fabsf(m[0]) } else { libm::fabsf(m[1]) };
    let widths = (0..256usize).map(|i| i.checked_sub(first).and_then(|k| given.get(k)).copied().unwrap_or(0.0) * k).collect();
    let res = f.of(d, "Resources").dict().cloned();
    Some(Font { id, body: Body::Three { procs, m, res }, picks: Vec::new(), names, widths, unicode, cid: None, back: OnceCell::new() })
}

impl Font {
    pub fn composite(&self) -> bool {
        self.cid.is_some()
    }

    pub fn vertical(&self) -> bool {
        self.cid.as_ref().is_some_and(|c| c.vertical)
    }

    /// Type 3 ise: glif akışları, matris, kaynaklar
    pub fn procs(&self) -> Option<(&Rc<Dict>, &[f32; 6], &Option<Rc<Dict>>)> {
        if let Body::Three { procs, m, res } = &self.body { Some((procs, m, res)) } else { None }
    }

    pub fn name(&self, c: u32) -> Option<&Rc<str>> {
        self.names.get(c as usize)?.as_ref()
    }

    pub fn decode(&self, s: &[u8]) -> Vec<Char> {
        let Some(cid) = &self.cid else {
            return s.iter().map(|&b| Char { code: b as u32, bytes: 1, glyph: b as u32, w: self.widths[b as usize], shift: None }).collect();
        };
        let mut out = Vec::new();
        let mut p = 0;
        while p < s.len() {
            let (c, n) = match &cid.cmap {
                None => (code(&s[p..(p + 2).min(s.len())]), 2.min(s.len() - p)),
                Some(m) => m.next(&s[p..]),
            };
            p += n.max(1);
            let id = match &cid.cmap {
                None => c,
                Some(m) => m.cid(c).unwrap_or(0),
            };
            let w = cid.widths.get(&id).copied().unwrap_or(cid.dw);
            let glyph = match &self.body {
                Body::Other(face, _) => {
                    let t = self.unicode.as_ref().and_then(|u| u.text.get(&c)?.chars().next()).or_else(|| cid.guess(c));
                    t.map_or(0, |c| stand_in_glyph(face, c)) as u32
                }
                Body::Cff(_) => cid.by_cid.as_ref().map_or(id, |m| m.get(&(id as u16)).copied().unwrap_or(0) as u32),
                _ => id,
            };
            let glyph = match &cid.to_gid {
                Some(m) if !matches!(self.body, Body::Other(..)) => m.get(id as usize * 2..id as usize * 2 + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as u32),
                _ => glyph,
            };
            let (w, shift) = if cid.vertical {
                let v = cid.down.get(&id).copied().unwrap_or([cid.dw2[1], w / 2.0, cid.dw2[0]]);
                (v[0], Some((v[1], v[2])))
            } else {
                (w, None)
            };
            out.push(Char { code: c, bytes: n, glyph, w, shift });
        }
        out
    }

    /// Kodun metin karşılığı
    pub fn text(&self, c: u32, glyph: u32) -> String {
        if let Some(t) = self.unicode.as_ref().and_then(|m| m.text.get(&c)) {
            return t.clone();
        }
        if let Some(cid) = &self.cid {
            return cid.guess(c).or_else(|| self.back(glyph as u16)).map(String::from).unwrap_or_default();
        }
        let three = matches!(self.body, Body::Three { .. });
        if let Some(n) = self.name(c) {
            // TeX'in resim yazılarında `a65` kodun kendisidir (Dingbats adı değil)
            let coded = three && n.strip_prefix('a').is_some_and(|r| r.parse() == Ok(c));
            if !coded && let Some(t) = unicode_of(n) {
                return t;
            }
        }
        if let Some(Pick::Id(g)) = self.picks.get(c as usize)
            && let Some(t) = self.back(*g)
        {
            return t.into();
        }
        // Kodlaması bilinmeyen: çoğunlukla Windows kodları
        if three || matches!(self.body, Body::True(_)) {
            return tablo::WIN.split(' ').nth(c as usize).and_then(unicode_of).unwrap_or_default();
        }
        String::new()
    }

    /// Gömülü yazı tipinin kendi tablosundan ya da adlarından glifin karakteri
    fn back(&self, g: u16) -> Option<char> {
        match &self.body {
            Body::True(face) if g != 0 => {
                let map = self.back.get_or_init(|| {
                    let d = face.bytes();
                    let maps = cmaps(d);
                    let pick = [(3, 10), (0, 4), (3, 1), (0, 3)].iter().find_map(|k| maps.iter().find(|m| (m.0, m.1) == *k)).or(maps.iter().find(|m| m.0 == 0));
                    let mut out = BTreeMap::new();
                    if let Some(m) = pick {
                        cmap_walk(d, m.2, |c, g| {
                            if let Some(c) = char::from_u32(c).filter(|c| !c.is_control() && !matches!(c, '\u{e000}'..='\u{f8ff}')) {
                                out.entry(g).or_insert(c);
                            }
                        });
                    }
                    out
                });
                map.get(&g).copied()
            }
            Body::Cff(c) if !c.cid => unicode_of(c.name(g as usize)?)?.chars().next(),
            _ => None,
        }
    }

    /// Glifin dış hatları (1.0 = em, y yukarı); `w`: belgenin söylediği genişlik
    pub fn outline(&self, glyph: u32, w: f32) -> Vec<Vec<Pt>> {
        let pick = if self.cid.is_some() { Pick::Id(glyph.min(65535) as u16) } else { self.picks.get(glyph as usize).cloned().unwrap_or(Pick::None) };
        match (&self.body, &pick) {
            (Body::True(face), Pick::Id(g)) => {
                let k = 1.0 / face.units();
                scaled(face.contours(*g), k, k, 0.0)
            }
            (Body::Other(face, slant), Pick::Id(g)) => {
                if *g == 0 {
                    return Vec::new();
                }
                let k = 1.0 / face.units();
                // Belgedeki yer daha darsa harf sıkıştırılır
                let own = face.advance(*g) * k;
                let fit = if w > 0.0 && own > w * 1.02 { (w / own).max(0.5) } else { 1.0 };
                scaled(face.contours(*g), k * fit, k, *slant)
            }
            (Body::Cff(c), Pick::Id(g)) => c.outline(*g as usize),
            (Body::Type1(t), Pick::Name(n)) => t.outline(n),
            (Body::Type1(t), Pick::Id(g)) => t.nth(*g as usize).map_or(Vec::new(), |n| t.outline(n)),
            (Body::Type1(t), _) => t.outline(".notdef"),
            _ => Vec::new(),
        }
    }
}

fn scaled(mut v: Vec<Vec<Pt>>, kx: f32, ky: f32, slant: f32) -> Vec<Vec<Pt>> {
    for p in v.iter_mut().flatten() {
        *p = (p.0 * kx + p.1 * ky * slant, p.1 * ky);
    }
    v
}
