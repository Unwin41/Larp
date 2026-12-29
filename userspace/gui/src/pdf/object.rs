//! PDF nesneleri, sözcük çözücü ve dosya yapısı (çapraz başvuru tabloları,
//! nesne akışları, bozuk dosyaların taranarak onarılması).

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::crypt::Crypt;
use super::filter;

#[derive(Clone, Debug, Default)]
pub enum Obj {
    #[default]
    Null,
    Bool(bool),
    Num(f64),
    Str(Rc<[u8]>),
    Name(Rc<str>),
    Arr(Rc<Vec<Obj>>),
    Dict(Rc<Dict>),
    Stream(Rc<Stream>),
    Ref(u32, u16),
}

#[derive(Debug, Default)]
pub struct Dict(pub Vec<(Rc<str>, Obj)>);

#[derive(Debug)]
pub struct Stream {
    pub dict: Rc<Dict>,
    pub body: Body,
    /// Nesne numarası (önbellek ve şifre anahtarı için); gövde içi resimlerde 0
    pub id: (u32, u16),
}

#[derive(Debug)]
pub enum Body {
    /// Dosyadaki yeri
    At(usize, usize),
    Own(Vec<u8>),
}

impl Dict {
    pub fn get(&self, key: &str) -> &Obj {
        self.0.iter().find(|(k, _)| &**k == key).map_or(&Obj::Null, |(_, v)| v)
    }
    pub fn has(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| &**k == key)
    }
}

impl Obj {
    pub fn num(&self) -> Option<f32> {
        if let Obj::Num(v) = self { Some(*v as f32) } else { None }
    }
    pub fn int(&self) -> Option<i64> {
        if let Obj::Num(v) = self { Some(*v as i64) } else { None }
    }
    pub fn name(&self) -> Option<&str> {
        if let Obj::Name(s) = self { Some(s) } else { None }
    }
    pub fn is_name(&self, s: &str) -> bool {
        self.name() == Some(s)
    }
    pub fn bool(&self) -> Option<bool> {
        if let Obj::Bool(b) = self { Some(*b) } else { None }
    }
    pub fn str(&self) -> Option<&[u8]> {
        if let Obj::Str(s) = self { Some(s) } else { None }
    }
    pub fn arr(&self) -> &[Obj] {
        if let Obj::Arr(a) = self { a } else { &[] }
    }
    /// Sözlük; akışlarda akışın sözlüğü
    pub fn dict(&self) -> Option<&Rc<Dict>> {
        match self {
            Obj::Dict(d) => Some(d),
            Obj::Stream(s) => Some(&s.dict),
            _ => None,
        }
    }
    pub fn stream(&self) -> Option<&Rc<Stream>> {
        if let Obj::Stream(s) = self { Some(s) } else { None }
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Obj::Null)
    }
}

// ─────────────────────────────── Sözcükler ───────────────────────────────

pub enum Tok {
    End,
    Num(f64),
    Str(Vec<u8>),
    Name(Rc<str>),
    Open,
    Close,
    DictOpen,
    DictClose,
    /// Anahtar sözcük ya da işleç
    Word(usize, usize),
}

pub struct Lexer<'a> {
    pub d: &'a [u8],
    pub p: usize,
}

pub fn is_space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delim(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|v| v as u8)
}

/// Bayt dizisi UTF-8 değilse her bayt bir karakter olur
fn to_name(b: &[u8]) -> Rc<str> {
    match core::str::from_utf8(b) {
        Ok(s) => s.into(),
        Err(_) => b.iter().map(|c| *c as char).collect::<String>().into(),
    }
}

impl<'a> Lexer<'a> {
    pub fn new(d: &'a [u8], p: usize) -> Lexer<'a> {
        Lexer { d, p }
    }

    fn at(&self, i: usize) -> u8 {
        self.d.get(self.p + i).copied().unwrap_or(0)
    }

    pub fn skip(&mut self) {
        while let Some(&c) = self.d.get(self.p) {
            if is_space(c) {
                self.p += 1;
            } else if c == b'%' {
                while self.p < self.d.len() && !matches!(self.d[self.p], b'\r' | b'\n') {
                    self.p += 1;
                }
            } else {
                break;
            }
        }
    }

    pub fn token(&mut self) -> Tok {
        self.skip();
        let Some(&c) = self.d.get(self.p) else { return Tok::End };
        let start = self.p;
        self.p += 1;
        match c {
            b'[' => Tok::Open,
            b']' => Tok::Close,
            b'(' => Tok::Str(self.string()),
            b'<' if self.at(0) == b'<' => {
                self.p += 1;
                Tok::DictOpen
            }
            b'<' => {
                let mut v = Vec::new();
                let mut half = None;
                while let Some(&c) = self.d.get(self.p) {
                    self.p += 1;
                    if c == b'>' {
                        break;
                    }
                    if let Some(h) = hex(c) {
                        match half.take() {
                            Some(a) => v.push(a << 4 | h),
                            None => half = Some(h),
                        }
                    }
                }
                if let Some(a) = half {
                    v.push(a << 4);
                }
                Tok::Str(v)
            }
            b'>' if self.at(0) == b'>' => {
                self.p += 1;
                Tok::DictClose
            }
            b'/' => {
                let mut v = Vec::new();
                while let Some(&c) = self.d.get(self.p) {
                    if is_space(c) || is_delim(c) {
                        break;
                    }
                    self.p += 1;
                    if c == b'#'
                        && let (Some(a), Some(b)) = (hex(self.at(0)), hex(self.at(1)))
                    {
                        v.push(a << 4 | b);
                        self.p += 2;
                    } else {
                        v.push(c);
                    }
                }
                Tok::Name(to_name(&v))
            }
            b'0'..=b'9' | b'+' | b'-' | b'.' => {
                self.p = start;
                match self.number() {
                    Some(v) => Tok::Num(v),
                    None => {
                        self.p = start + 1;
                        self.word(start)
                    }
                }
            }
            b')' | b'>' | b'{' | b'}' => Tok::Word(start, self.p),
            _ => self.word(start),
        }
    }

    fn word(&mut self, start: usize) -> Tok {
        while let Some(&c) = self.d.get(self.p) {
            if is_space(c) || is_delim(c) {
                break;
            }
            self.p += 1;
        }
        Tok::Word(start, self.p)
    }

    /// `-.5`, `4.`, `--3` ve `1.2-3` gibi bozuk yazımlar da kabul edilir.
    fn number(&mut self) -> Option<f64> {
        let mut neg = false;
        while matches!(self.at(0), b'+' | b'-') {
            neg |= self.at(0) == b'-';
            self.p += 1;
        }
        let (mut v, mut any) = (0f64, false);
        while self.at(0).is_ascii_digit() {
            v = v * 10.0 + (self.at(0) - b'0') as f64;
            self.p += 1;
            any = true;
        }
        if self.at(0) == b'.' {
            self.p += 1;
            let mut k = 0.1;
            // Birkaç üretici sayının ortasına eksi koyar; gerisi atılır
            while self.at(0).is_ascii_digit() || self.at(0) == b'-' {
                if self.at(0) == b'-' {
                    self.p += 1;
                    while self.at(0).is_ascii_digit() {
                        self.p += 1;
                    }
                    break;
                }
                v += (self.at(0) - b'0') as f64 * k;
                k /= 10.0;
                self.p += 1;
            }
            any = true;
        }
        any.then_some(if neg { -v } else { v })
    }

    fn string(&mut self) -> Vec<u8> {
        let mut v = Vec::new();
        let mut depth = 1;
        while let Some(&c) = self.d.get(self.p) {
            self.p += 1;
            match c {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                b'\r' => {
                    if self.at(0) == b'\n' {
                        self.p += 1;
                    }
                    v.push(b'\n');
                    continue;
                }
                b'\\' => {
                    let e = self.at(0);
                    self.p += 1;
                    match e {
                        b'n' => v.push(b'\n'),
                        b'r' => v.push(b'\r'),
                        b't' => v.push(b'\t'),
                        b'b' => v.push(8),
                        b'f' => v.push(12),
                        b'\r' => {
                            if self.at(0) == b'\n' {
                                self.p += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut n = (e - b'0') as u32;
                            for _ in 0..2 {
                                if !matches!(self.at(0), b'0'..=b'7') {
                                    break;
                                }
                                n = n * 8 + (self.at(0) - b'0') as u32;
                                self.p += 1;
                            }
                            v.push(n as u8);
                        }
                        e => v.push(e),
                    }
                    continue;
                }
                _ => {}
            }
            v.push(c);
        }
        v
    }

    /// Sıradaki nesne. Kapanış ya da tanınmayan sözcükte `Err(sözcük)`.
    pub fn object(&mut self, refs: bool, depth: u32) -> Result<Obj, Tok> {
        let t = self.token();
        self.build(t, refs, depth)
    }

    pub fn build(&mut self, t: Tok, refs: bool, depth: u32) -> Result<Obj, Tok> {
        Ok(match t {
            Tok::Num(v) => {
                if refs && v >= 0.0 && libm::floor(v) == v && v < 1e9 {
                    let back = self.p;
                    if let Tok::Num(g) = self.token()
                        && (0.0..65536.0).contains(&g)
                    {
                        self.skip();
                        if self.at(0) == b'R' && (self.p + 1 >= self.d.len() || is_space(self.at(1)) || is_delim(self.at(1))) {
                            self.p += 1;
                            return Ok(Obj::Ref(v as u32, g as u16));
                        }
                    }
                    self.p = back;
                }
                Obj::Num(v)
            }
            Tok::Str(s) => Obj::Str(s.into()),
            Tok::Name(n) => Obj::Name(n),
            Tok::Open => {
                let mut v = Vec::new();
                loop {
                    if depth > 60 {
                        return Err(Tok::End);
                    }
                    match self.object(refs, depth + 1) {
                        Ok(o) => v.push(o),
                        Err(Tok::Close | Tok::End) => break,
                        // Kapanmamış dizi: `endobj` ya da sözlüğün sonu
                        Err(Tok::DictClose) => {
                            self.p -= 2;
                            break;
                        }
                        Err(Tok::Word(a, b)) if &self.d[a..b] == b"endobj" => {
                            self.p = a;
                            break;
                        }
                        Err(_) => {}
                    }
                }
                Obj::Arr(Rc::new(v))
            }
            Tok::DictOpen => {
                let mut v: Vec<(Rc<str>, Obj)> = Vec::new();
                loop {
                    if depth > 60 {
                        return Err(Tok::End);
                    }
                    match self.token() {
                        Tok::Name(k) => match self.object(refs, depth + 1) {
                            Ok(o) => {
                                if !v.iter().any(|(n, _)| *n == k) {
                                    v.push((k, o));
                                }
                            }
                            Err(Tok::DictClose | Tok::End) => break,
                            Err(_) => {}
                        },
                        Tok::DictClose | Tok::End => break,
                        Tok::Word(a, b) if matches!(&self.d[a..b], b"endobj" | b"stream" | b"endstream") => {
                            self.p = a;
                            break;
                        }
                        _ => {}
                    }
                }
                Obj::Dict(Rc::new(Dict(v)))
            }
            Tok::Word(a, b) => match &self.d[a..b] {
                b"true" => Obj::Bool(true),
                b"false" => Obj::Bool(false),
                b"null" => Obj::Null,
                _ => return Err(Tok::Word(a, b)),
            },
            t => return Err(t),
        })
    }
}

// ─────────────────────────────── Dosya ───────────────────────────────

#[derive(Clone, Copy, Debug)]
enum Entry {
    Free,
    At(usize),
    /// Nesne akışı ve içindeki sıra
    In(u32, u32),
}

/// Nesne akışının açılmış hali: veri ve (numara, yer)
type Packed = Rc<(Vec<u8>, Vec<(u32, usize)>)>;

pub struct File {
    pub data: Vec<u8>,
    xref: RefCell<BTreeMap<u32, Entry>>,
    cache: RefCell<BTreeMap<u32, Obj>>,
    packed: RefCell<BTreeMap<u32, Option<Packed>>>,
    busy: RefCell<Vec<u32>>,
    rebuilt: core::cell::Cell<bool>,
    pub trailer: Rc<Dict>,
    pub crypt: Option<Crypt>,
}

pub fn find(d: &[u8], what: &[u8], from: usize) -> Option<usize> {
    if from >= d.len() {
        return None;
    }
    let first = *what.first()?;
    let mut p = from;
    while p + what.len() <= d.len() {
        match d[p..].iter().position(|c| *c == first) {
            Some(k) => p += k,
            None => return None,
        }
        if d[p..].starts_with(what) {
            return Some(p);
        }
        p += 1;
    }
    None
}

fn rfind(d: &[u8], what: &[u8]) -> Option<usize> {
    (0..d.len().saturating_sub(what.len() - 1)).rev().find(|&i| d[i..].starts_with(what))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Fail {
    /// PDF değil ya da kökü bulunamadı
    Broken,
    /// Parola gerekiyor (ya da verilen yanlış)
    Password,
    /// Tanınmayan şifreleme
    Locked,
}

impl File {
    pub fn open(mut data: Vec<u8>, password: &[u8]) -> Result<File, Fail> {
        // Yerler, başlığın önündeki çöp atıldıktan sonra sayılır
        let head = find(&data[..data.len().min(2048)], b"%PDF-", 0);
        if let Some(p @ 1..) = head {
            data.drain(..p);
        }
        let mut f = File {
            data,
            xref: Default::default(),
            cache: Default::default(),
            packed: Default::default(),
            busy: Default::default(),
            rebuilt: core::cell::Cell::new(false),
            trailer: Rc::new(Dict::default()),
            crypt: None,
        };
        let ok = f.read_xref().is_some() && f.unlock(password)? && f.rooted();
        if !ok {
            f.crypt = None;
            f.rebuild();
            f.unlock(password)?;
            if !f.rooted() {
                return Err(Fail::Broken);
            }
        }
        Ok(f)
    }

    fn rooted(&self) -> bool {
        let root = self.of(&self.trailer, "Root");
        root.dict().is_some_and(|r| self.of(r, "Pages").dict().is_some())
    }

    fn unlock(&mut self, password: &[u8]) -> Result<bool, Fail> {
        let e = self.of(&self.trailer, "Encrypt");
        let Some(e) = e.dict() else { return Ok(true) };
        let id = self.of(&self.trailer, "ID");
        let id = id.arr().first().map(|o| self.get(o));
        let id = id.as_ref().and_then(|o| o.str()).unwrap_or(&[]);
        let own = if let Obj::Ref(n, _) = self.trailer.get("Encrypt") { *n } else { 0 };
        let c = Crypt::new(self, e, id, password, own)?;
        self.crypt = Some(c);
        // Şifre sözlüğü dışında o ana dek okunanlar çözülmemişti
        self.cache.borrow_mut().clear();
        self.packed.borrow_mut().clear();
        Ok(true)
    }

    // ───────────── Çapraz başvuru ─────────────

    fn read_xref(&mut self) -> Option<()> {
        let tail = self.data.len().saturating_sub(2048);
        let at = tail + rfind(&self.data[tail..], b"startxref")?;
        let mut l = Lexer::new(&self.data, at + 9);
        let Tok::Num(first) = l.token() else { return None };
        let mut todo = alloc::vec![first as usize];
        let mut seen = Vec::new();
        let mut top: Option<Rc<Dict>> = None;
        while let Some(at) = todo.pop() {
            if seen.contains(&at) || at >= self.data.len() {
                continue;
            }
            seen.push(at);
            let d = self.section(at)?;
            // Önce karma dosyanın akışı, sonra eskiler
            if let Some(p) = d.get("Prev").int() {
                todo.push(p as usize);
            }
            if let Some(p) = d.get("XRefStm").int() {
                todo.push(p as usize);
            }
            top.get_or_insert(d);
        }
        self.trailer = top?;
        Some(())
    }

    fn add(&self, n: u32, e: Entry) {
        self.xref.borrow_mut().entry(n).or_insert(e);
    }

    fn section(&self, at: usize) -> Option<Rc<Dict>> {
        let mut l = Lexer::new(&self.data, at);
        l.skip();
        if !self.data[l.p..].starts_with(b"xref") {
            let (o, id) = self.object_at(l.p, false)?;
            let s = o.stream()?.clone();
            return self.xref_stream(&s, id);
        }
        l.p += 4;
        loop {
            match l.token() {
                Tok::Num(start) => {
                    let Tok::Num(count) = l.token() else { return None };
                    let mut start = start as u32;
                    for i in 0..count as u32 {
                        let (a, b) = (l.token(), l.token());
                        let (Tok::Num(a), Tok::Num(b)) = (a, b) else { return None };
                        let Tok::Word(x, y) = l.token() else { return None };
                        match &self.data[x..y] {
                            b"n" => self.add(start.checked_add(i)?, Entry::At(a as usize)),
                            b"f" => {
                                // Birkaç üretici ilk (boş) kaydı 1 diye numaralar
                                if i == 0 && start == 1 && b == 65535.0 {
                                    start = 0;
                                }
                                self.add(start.checked_add(i)?, Entry::Free);
                            }
                            _ => return None,
                        }
                    }
                }
                Tok::Word(a, b) if &self.data[a..b] == b"trailer" => {
                    let Ok(Obj::Dict(d)) = l.object(true, 0) else { return None };
                    return Some(d);
                }
                _ => return None,
            }
        }
    }

    fn xref_stream(&self, s: &Rc<Stream>, _id: u32) -> Option<Rc<Dict>> {
        let d = &s.dict;
        if !d.get("Type").is_name("XRef") {
            return None;
        }
        let w: Vec<usize> = d.get("W").arr().iter().map(|o| o.int().unwrap_or(0).clamp(0, 8) as usize).collect();
        let [a, b, c] = w[..] else { return None };
        if a + b + c == 0 {
            return None;
        }
        let v = filter::data(self, s, true);
        let index: Vec<i64> = d.get("Index").arr().iter().filter_map(Obj::int).collect();
        let index = if index.len() < 2 { alloc::vec![0, d.get("Size").int()?] } else { index };
        let mut rows = v.chunks_exact(a + b + c);
        for r in index.chunks_exact(2) {
            for n in 0..r[1].max(0) {
                let Some(r0) = rows.next() else { break };
                let f = |x: &[u8]| x.iter().fold(0u64, |v, b| v << 8 | *b as u64);
                let kind = if a == 0 { 1 } else { f(&r0[..a]) };
                let (x, y) = (f(&r0[a..a + b]), f(&r0[a + b..]));
                let Ok(n) = u32::try_from(r[0] + n) else { break };
                self.add(
                    n,
                    match kind {
                        0 => Entry::Free,
                        1 => Entry::At(x as usize),
                        2 => Entry::In(x as u32, y as u32),
                        _ => continue,
                    },
                );
            }
        }
        Some(d.clone())
    }

    /// Tablo kullanılamıyor: dosyadaki bütün `N G obj` başlıkları aranır.
    fn rebuild(&mut self) {
        self.rebuilt.set(true);
        let table = self.scan();
        *self.xref.borrow_mut() = table;
        self.cache.borrow_mut().clear();
        self.packed.borrow_mut().clear();
        // Son fragmanlar öncekileri ezer: sondan başa bak
        let mut best: Option<Rc<Dict>> = None;
        let mut p = 0;
        let mut keys: Vec<(Rc<str>, Obj)> = Vec::new();
        while let Some(at) = find(&self.data, b"trailer", p) {
            p = at + 7;
            if let Ok(Obj::Dict(d)) = Lexer::new(&self.data, p).object(true, 0) {
                for (k, v) in &d.0 {
                    if matches!(&**k, "Encrypt" | "ID" | "Info") {
                        keys.retain(|x| x.0 != *k);
                        keys.push((k.clone(), v.clone()));
                    }
                }
                if self.of(&d, "Root").dict().is_some_and(|r| self.of(r, "Pages").dict().is_some()) {
                    best = Some(d);
                }
            }
        }
        let numbers: Vec<u32> = self.xref.borrow().keys().copied().collect();
        let mut inside = Vec::new();
        let mut root = None;
        for n in &numbers {
            let o = self.load(*n);
            let Some(d) = o.dict() else { continue };
            match d.get("Type").name() {
                Some("XRef") if best.is_none() || d.has("Encrypt") => {
                    for (k, v) in &d.0 {
                        if matches!(&**k, "Encrypt" | "ID" | "Info" | "Root") {
                            keys.retain(|x| x.0 != *k);
                            keys.push((k.clone(), v.clone()));
                        }
                    }
                }
                Some("ObjStm") => inside.push(*n),
                Some("Catalog") => root = Some(Obj::Ref(*n, 0)),
                _ => {}
            }
        }
        if let Some(d) = best {
            for (k, v) in &d.0 {
                if !keys.iter().any(|x| x.0 == *k) {
                    keys.push((k.clone(), v.clone()));
                }
            }
        }
        self.trailer = Rc::new(Dict(keys.clone()));
        // Nesne akışlarının içi: şifreliyse önce anahtar gerekir
        if !inside.is_empty() {
            if keys.iter().any(|k| &*k.0 == "Encrypt") {
                let _ = self.unlock(b"");
            }
            for s in inside {
                if let Some(p) = self.unpack(s) {
                    for (i, (n, _)) in p.1.iter().enumerate() {
                        // Doğrudan duran nesne daha yenidir
                        self.add(*n, Entry::In(s, i as u32));
                        if root.is_none() && self.load(*n).dict().is_some_and(|d| d.get("Type").is_name("Catalog")) {
                            root = Some(Obj::Ref(*n, 0));
                        }
                    }
                }
            }
        }
        let good = self.of(&self.trailer, "Root").dict().is_some_and(|r| r.has("Pages"));
        if !good && let Some(r) = root {
            keys.retain(|k| &*k.0 != "Root");
            keys.push(("Root".into(), r));
            self.trailer = Rc::new(Dict(keys));
        }
        self.crypt = None;
        self.cache.borrow_mut().clear();
        self.packed.borrow_mut().clear();
    }

    fn scan(&self) -> BTreeMap<u32, Entry> {
        let d = &self.data[..];
        let mut out = BTreeMap::new();
        let mut p = 0;
        while let Some(at) = find(d, b"obj", p) {
            p = at + 3;
            if at == 0 || d[at - 1] == b'd' || d.get(at + 3).is_some_and(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            // Geriye doğru: kuşak, boşluk, numara
            let back = |mut i: usize| {
                while i > 0 && is_space(d[i - 1]) {
                    i -= 1;
                }
                let end = i;
                while i > 0 && d[i - 1].is_ascii_digit() && end - i < 10 {
                    i -= 1;
                }
                let v = d[i..end].iter().fold(0u64, |v, c| v * 10 + (c - b'0') as u64);
                (end > i).then_some((v, i))
            };
            if let Some((_, i)) = back(at)
                && let Some((n, i)) = back(i)
                && n < 10_000_000
            {
                out.insert(n as u32, Entry::At(i));
            }
        }
        out
    }

    // ───────────── Nesneler ─────────────

    /// `at`taki `N G obj` nesnesi ve numarası
    fn object_at(&self, at: usize, secret: bool) -> Option<(Obj, u32)> {
        let mut l = Lexer::new(&self.data, at);
        let (Tok::Num(n), Tok::Num(g), Tok::Word(a, b)) = (l.token(), l.token(), l.token()) else { return None };
        let w = &self.data[a..b];
        if !w.starts_with(b"obj") {
            return None;
        }
        l.p = a + 3;
        let (n, g) = (n as u32, g as u16);
        let mut o = l.object(true, 0).unwrap_or_default();
        let crypt = if secret { self.crypt.as_ref().filter(|c| c.own != n) } else { None };
        if let Some(c) = crypt {
            o = c.object(&o, (n, g));
        }
        if let Obj::Dict(d) = &o {
            l.skip();
            if self.data[l.p..].starts_with(b"stream") {
                let mut p = l.p + 6;
                if self.data.get(p) == Some(&b'\r') {
                    p += 1;
                    if self.data.get(p) == Some(&b'\n') {
                        p += 1;
                    }
                } else if self.data.get(p) == Some(&b'\n') {
                    p += 1;
                }
                let len = self.stream_len(d, p);
                return Some((Obj::Stream(Rc::new(Stream { dict: d.clone(), body: Body::At(p, len), id: (n, g) })), n));
            }
        }
        Some((o, n))
    }

    fn stream_len(&self, d: &Dict, p: usize) -> usize {
        let ends = |e: usize| {
            let mut l = Lexer::new(&self.data, e);
            while self.data.get(l.p).is_some_and(|c| is_space(*c)) {
                l.p += 1;
            }
            self.data[l.p..].starts_with(b"endstream") || self.data[l.p..].starts_with(b"endobj")
        };
        if let Some(n) = self.of(d, "Length").int()
            && let Some(e) = p.checked_add(n.max(0) as usize)
            && e <= self.data.len()
            && ends(e)
        {
            return e - p;
        }
        // Uzunluk yanlış: sonu aranır
        let e = find(&self.data, b"endstream", p).or_else(|| find(&self.data, b"endobj", p)).unwrap_or(self.data.len());
        let mut e = e.max(p);
        if e > p && self.data[e - 1] == b'\n' {
            e -= 1;
        }
        if e > p && self.data[e - 1] == b'\r' {
            e -= 1;
        }
        e - p
    }

    fn unpack(&self, n: u32) -> Option<Packed> {
        if let Some(p) = self.packed.borrow().get(&n) {
            return p.clone();
        }
        let made = (|| {
            let o = self.load(n);
            let s = o.stream()?;
            let v = filter::data(self, s, true);
            let first = self.of(&s.dict, "First").int()? as usize;
            let count = self.of(&s.dict, "N").int()?.clamp(0, 1 << 20);
            let mut l = Lexer::new(&v, 0);
            let mut at = Vec::new();
            for _ in 0..count {
                let (Tok::Num(n), Tok::Num(o)) = (l.token(), l.token()) else { break };
                at.push((n as u32, first.saturating_add(o as usize)));
            }
            Some(Rc::new((v, at)))
        })();
        self.packed.borrow_mut().insert(n, made.clone());
        made
    }

    fn load(&self, n: u32) -> Obj {
        if let Some(o) = self.cache.borrow().get(&n) {
            return o.clone();
        }
        if self.busy.borrow().contains(&n) || self.busy.borrow().len() > 40 {
            return Obj::Null;
        }
        self.busy.borrow_mut().push(n);
        let e = self.xref.borrow().get(&n).copied();
        let mut o = match e {
            Some(Entry::At(at)) => self.object_at(at, true).filter(|x| x.1 == n).map(|x| x.0),
            Some(Entry::In(s, i)) if s != n => self.unpack(s).and_then(|p| {
                let k = p.1.get(i as usize).filter(|k| k.0 == n).or_else(|| p.1.iter().find(|k| k.0 == n))?;
                Lexer::new(&p.0, k.1).object(true, 0).ok()
            }),
            Some(Entry::Free) => Some(Obj::Null),
            _ => None,
        };
        // Tablo yanlış yeri gösteriyor: dosya bir kez taranıp düzeltilir
        if o.is_none() && !self.rebuilt.get() {
            self.rebuilt.set(true);
            let found = self.scan();
            let mut x = self.xref.borrow_mut();
            for (k, v) in found {
                let wrong = match x.get(&k) {
                    Some(Entry::At(at)) => {
                        let mut l = Lexer::new(&self.data, *at);
                        !matches!(l.token(), Tok::Num(v) if v == k as f64)
                    }
                    Some(Entry::In(..)) => false,
                    Some(Entry::Free) | None => true,
                };
                if wrong {
                    x.insert(k, v);
                }
            }
            drop(x);
            let e = self.xref.borrow().get(&n).copied();
            if let Some(Entry::At(at)) = e {
                o = self.object_at(at, true).filter(|x| x.1 == n).map(|x| x.0);
            }
        }
        self.busy.borrow_mut().pop();
        let o = o.unwrap_or_default();
        self.cache.borrow_mut().insert(n, o.clone());
        o
    }

    /// Başvuruysa gösterdiği nesne
    pub fn get(&self, o: &Obj) -> Obj {
        let mut o = o.clone();
        for _ in 0..32 {
            match o {
                Obj::Ref(n, _) => o = self.load(n),
                _ => return o,
            }
        }
        Obj::Null
    }

    /// Sözlüğün `key` değeri, başvurusu çözülmüş
    pub fn of(&self, d: &Dict, key: &str) -> Obj {
        self.get(d.get(key))
    }

    pub fn nums(&self, o: &Obj) -> Vec<f32> {
        self.get(o).arr().iter().map(|v| self.get(v).num().unwrap_or(0.0)).collect()
    }

    /// Akışın ham baytları (şifresi çözülmüş)
    pub fn raw(&self, s: &Stream) -> Vec<u8> {
        match &s.body {
            Body::Own(v) => v.clone(),
            Body::At(p, n) => {
                let d = &self.data[*p..*p + *n];
                match &self.crypt {
                    Some(c) if s.id.0 != 0 && !s.dict.get("Type").is_name("XRef") => c.stream(self, s, d),
                    _ => d.to_vec(),
                }
            }
        }
    }

    /// Bellekte biriken nesneleri bırakır.
    pub fn trim(&self) {
        if self.cache.borrow().len() > 20_000 {
            self.cache.borrow_mut().clear();
        }
        if self.packed.borrow().len() > 64 {
            self.packed.borrow_mut().clear();
        }
    }
}
