//! Belge ağacını sabit genişlikte biçimli metin satırlarına yerleştirir.
//!
//! Her karakter bir hücre sayılır (Larp konsolu gibi). Tablolar, en az/en çok
//! sütun genişlikleri önce ölçülerek yerleştirilir; sığmayan tablolar alt alta
//! yazılır. Sonuçtaki parçalar bağlantı, form alanı ve resim numaralarını taşır,
//! çizim ve gezinme bunları kullanır.

use crate::dil;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::css::{Align, Case, Display, Props, Sheet, parse_color, readable};
use super::form::{Field, FieldKind};
use super::html::{Document, Kind, NodeId, UNFORMAT};
use super::url::Url;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
    pub code: bool,
    pub mark: bool,
    /// 1–6: başlık düzeyi
    pub heading: u8,
    pub color: Option<u32>,
}

/// Aynı biçimli metin parçası
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    pub link: Option<u32>,
    pub field: Option<u32>,
    /// (resim numarası, resmin kaçıncı satırı); metin resim genişliğinde boşluktur
    pub picture: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Default)]
pub struct Line {
    pub spans: Vec<Span>,
    /// Bu satırda başlayan öğelerin kimlikleri (`#parça` hedefleri)
    pub anchors: Vec<String>,
}

impl Line {
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Picture {
    pub url: String,
    pub cols: usize,
    pub rows: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Page {
    pub lines: Vec<Line>,
    /// Bağlantı hedefleri; çözülemeyen adresler None
    pub links: Vec<Option<Url>>,
    pub pictures: Vec<Picture>,
    /// Belgedeki resimlerin adresleri (yüklenmemiş olanlar dahil)
    pub picture_urls: Vec<String>,
}

pub struct Options<'a> {
    pub width: usize,
    pub base: &'a Url,
    pub fields: &'a [Field],
    /// Belgenin kendi stilleri uygulansın mı
    pub styles: bool,
    /// Bağlantıların önüne `[numara]` yazılsın mı
    pub numbers: bool,
    /// Yüklenmiş resmin piksel boyutu; None: yerine alternatif metin yazılır
    pub picture_size: &'a dyn Fn(&str) -> Option<(usize, usize)>,
}

impl Page {
    /// Biçimsiz metin; `links` ise sonda bağlantı adresleri
    pub fn to_text(&self, links: bool) -> String {
        let mut out = String::new();
        for l in &self.lines {
            out.push_str(l.text().trim_end());
            out.push('\n');
        }
        if links && !self.links.is_empty() {
            out.push_str(dil!("\nBağlantılar:\n", "\nLinks:\n"));
            for (i, u) in self.links.iter().enumerate() {
                let u = u.as_ref().map(|u| u.to_string()).unwrap_or_else(|| dil!("(geçersiz adres)", "(invalid address)").to_string());
                out.push_str(&alloc::format!("{:>4}. {u}\n", i + 1));
            }
        }
        out
    }

    /// `#parça`'nın satırı
    pub fn anchor(&self, id: &str) -> Option<usize> {
        self.lines.iter().position(|l| l.anchors.iter().any(|a| a == id))
    }
}

/// Aktarılan biçim durumu
#[derive(Clone, Copy)]
struct Ctx {
    style: Style,
    link: Option<u32>,
    field: Option<u32>,
    align: Align,
    pre: bool,
    case: Case,
    hidden: bool,
}

struct Indent {
    text: String,
    marker: Option<String>,
}

/// Bir sütunun satır dizici durumu
struct Flow {
    width: usize,
    lines: Vec<Line>,
    indents: Vec<Indent>,
    /// Sonraki satırdan önce bırakılacak boş satır ve o satırların girinti düzeyi
    blank: usize,
    blank_depth: usize,
    anchors: Vec<String>,
    cur: Vec<Span>,
    cur_w: usize,
    word: Vec<Span>,
    word_w: usize,
    space: Option<Ctx>,
    align: Align,
    /// Yazılan görünür karakter sayısı (boş bağlantıları bulmak için)
    glyphs: usize,
}

fn append(spans: &mut Vec<Span>, text: &str, c: &Ctx) {
    if let Some(l) = spans.last_mut()
        && l.style == c.style
        && l.link == c.link
        && l.field == c.field
        && l.picture.is_none()
    {
        l.text.push_str(text);
        return;
    }
    spans.push(Span { text: text.to_string(), style: c.style, link: c.link, field: c.field, picture: None });
}

fn width(s: &str) -> usize {
    s.chars().count()
}

const DIM: Style = Style { bold: false, italic: false, underline: false, dim: true, code: false, mark: false, heading: 0, color: None };

fn plain(style: Style) -> Ctx {
    Ctx { style, link: None, field: None, align: Align::Left, pre: false, case: Case::None, hidden: false }
}

/// Karakterin satır dizicideki rolü
enum Glyph {
    Skip,
    Space,
    /// Görünmez bölme noktası
    Break,
    Char(char),
}

/// Denetim karakterleri (terminale kaçış dizisi sızdırmasın) ve genişliksiz
/// karakterler atılır, boşluk türleri birleştirilir.
fn classify(c: char) -> Glyph {
    match c {
        ' ' | '\t' | '\n' | '\r' | '\u{c}' => Glyph::Space,
        '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' => Glyph::Skip,
        '\u{a0}' | '\u{2007}' | '\u{202f}' => Glyph::Char('\u{a0}'),
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{205f}' | '\u{3000}' | '\u{1680}' => Glyph::Space,
        '\u{200b}' => Glyph::Break,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' => Glyph::Skip,
        // Birleşen imler, biçim seçiciler, özel alan (simge yazı tipleri), ten rengi
        '\u{300}'..='\u{36f}' | '\u{20d0}'..='\u{20ff}' | '\u{fe00}'..='\u{fe0f}' | '\u{e000}'..='\u{f8ff}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{e0000}'..='\u{10ffff}' => Glyph::Skip,
        c => Glyph::Char(c),
    }
}

/// Ayrık yazılmış Türkçe ve yaygın Latin harflerini birleştirir (NFC'nin küçük bölümü).
fn compose(base: char, mark: char) -> Option<char> {
    const T: &[(char, &str, &str)] = &[
        ('\u{306}', "gGaA", "ğĞăĂ"),
        ('\u{307}', "IzZ", "İżŻ"),
        ('\u{308}', "aAeEiIoOuU", "äÄëËïÏöÖüÜ"),
        ('\u{327}', "cCsS", "çÇşŞ"),
        ('\u{302}', "aAeEiIoOuU", "âÂêÊîÎôÔûÛ"),
        ('\u{301}', "aAeEiIoOuUcCnNsSyYzZ", "áÁéÉíÍóÓúÚćĆńŃśŚýÝźŹ"),
        ('\u{300}', "aAeEiIoOuU", "àÀèÈìÌòÒùÙ"),
        ('\u{303}', "aAnNoO", "ãÃñÑõÕ"),
        ('\u{30c}', "cCsSzZrReE", "čČšŠžŽřŘěĚ"),
        ('\u{30a}', "aAuU", "åÅůŮ"),
    ];
    let (_, from, to) = T.iter().find(|(m, _, _)| *m == mark)?;
    to.chars().nth(from.chars().position(|c| c == base)?)
}

/// Sözcük arası boşluk kullanmayan yazılar: her karakterden sonra bölünebilir
pub(super) fn is_cjk(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff60}' | '\u{20000}'..='\u{3ffff}')
}

impl Flow {
    fn new(width: usize) -> Flow {
        Flow {
            width: width.max(1),
            lines: Vec::new(),
            indents: Vec::new(),
            blank: 0,
            blank_depth: 0,
            anchors: Vec::new(),
            cur: Vec::new(),
            cur_w: 0,
            word: Vec::new(),
            word_w: 0,
            space: None,
            align: Align::Left,
            glyphs: 0,
        }
    }

    fn avail(&self) -> usize {
        self.width.saturating_sub(self.indents.iter().map(|i| width(&i.text)).sum()).max(1)
    }

    /// Girinti yalnızca sütun çok daralmayacaksa eklenir; eklenip eklenmediğini döner.
    fn indent(&mut self, text: &str, marker: Option<String>) -> bool {
        if self.avail() < width(text) + if marker.is_some() { 4 } else { 8 } {
            return false;
        }
        self.indents.push(Indent { text: text.to_string(), marker });
        true
    }

    fn unindent(&mut self) {
        self.end_line();
        self.indents.pop();
        self.blank_depth = self.blank_depth.min(self.indents.len());
    }

    fn prefix(&mut self, depth: usize, markers: bool) -> Vec<Span> {
        let mut v = Vec::new();
        for i in self.indents[..depth].iter_mut() {
            let t = if markers { i.marker.take() } else { None };
            append(&mut v, t.as_deref().unwrap_or(&i.text), &plain(DIM));
        }
        v
    }

    /// Hazır bir satırı girinti ve hizalamayla ekler.
    fn emit(&mut self, mut line: Line, w: usize, align: Align) {
        if !self.lines.is_empty() {
            for _ in 0..self.blank {
                let spans = self.prefix(self.blank_depth, false);
                self.lines.push(Line { spans, anchors: Vec::new() });
            }
        }
        self.blank = 0;
        let room = self.avail().saturating_sub(w);
        let mut spans = self.prefix(self.indents.len(), true);
        let pad = match align {
            Align::Left => 0,
            Align::Center => room / 2,
            Align::Right => room,
        };
        if pad > 0 && w > 0 {
            append(&mut spans, &" ".repeat(pad), &plain(Style::default()));
        }
        spans.append(&mut line.spans);
        let mut anchors = core::mem::take(&mut self.anchors);
        anchors.append(&mut line.anchors);
        self.lines.push(Line { spans, anchors });
    }

    fn break_line(&mut self) {
        let spans = core::mem::take(&mut self.cur);
        let w = core::mem::take(&mut self.cur_w);
        self.emit(Line { spans, anchors: Vec::new() }, w, self.align);
    }

    /// Bekleyen sözcüğü satıra yerleştirir.
    fn flush_word(&mut self) {
        if self.word_w == 0 {
            return;
        }
        let avail = self.avail();
        let sp = self.space.take().filter(|_| self.cur_w > 0);
        let gap = sp.is_some() as usize;
        if self.cur_w > 0 && self.cur_w + gap + self.word_w > avail {
            self.break_line();
        } else if let Some(mut c) = sp {
            // Boşluk, ancak iki yanındaki metin aynı bağlantı/biçimdeyse onu taşır
            let first = &self.word[0];
            if c.link != first.link || c.field != first.field || c.style != first.style {
                c = plain(Style::default());
            }
            append(&mut self.cur, " ", &c);
            self.cur_w += 1;
        }
        self.word_w = 0;
        for s in core::mem::take(&mut self.word) {
            let c = Ctx { link: s.link, field: s.field, ..plain(s.style) };
            for ch in s.text.chars() {
                if self.cur_w >= avail {
                    self.break_line();
                }
                append(&mut self.cur, ch.encode_utf8(&mut [0; 4]), &c);
                self.cur_w += 1;
            }
        }
    }

    /// Açık satır varsa bitirir.
    fn end_line(&mut self) {
        self.flush_word();
        self.space = None;
        if self.cur_w > 0 {
            self.break_line();
        }
    }

    /// `<br>`: satır boşsa boş satır bırakır.
    fn hard_break(&mut self) {
        self.flush_word();
        self.space = None;
        self.break_line();
    }

    fn margin(&mut self, n: usize) {
        self.end_line();
        // İm yazılmadan önceki kenar boşluğu imi metninden ayırırdı
        if n == 0 || self.indents.iter().any(|i| i.marker.is_some()) {
            return;
        }
        let depth = self.indents.len();
        self.blank_depth = if self.blank == 0 { depth } else { self.blank_depth.min(depth) };
        self.blank = self.blank.max(n);
    }

    /// CSS ile aralanmış, boşluksuz yazılmış ardışık bağlantı ve alanları ayırır.
    fn separate(&mut self, ctx: &Ctx) {
        let last = self.word.last().or(self.cur.last().filter(|_| self.space.is_none()));
        if !ctx.pre && last.is_some_and(|l| (l.link.is_some() && l.link != ctx.link) || (l.field.is_some() && l.field != ctx.field)) {
            self.flush_word();
            self.space = Some(plain(Style::default()));
        }
    }

    fn put(&mut self, c: char, ctx: &Ctx) {
        append(&mut self.word, c.encode_utf8(&mut [0; 4]), ctx);
        self.word_w += 1;
        self.glyphs += (c != ' ') as usize;
    }

    /// Bölünmeyen parça (form alanı, resim yeri); boşlukları korunur
    fn atom(&mut self, s: &str, ctx: &Ctx) {
        s.chars().for_each(|c| self.put(c, ctx));
    }

    fn text(&mut self, s: &str, ctx: &Ctx, turkish: bool) {
        if ctx.hidden {
            return;
        }
        self.align = ctx.align;
        let mut prev = ' ';
        for c in s.chars() {
            if ctx.pre {
                self.pre_char(c, ctx);
                continue;
            }
            match classify(c) {
                Glyph::Space => {
                    self.flush_word();
                    self.space = Some(*ctx);
                    prev = ' ';
                }
                Glyph::Break => self.flush_word(),
                Glyph::Skip => {
                    if let Some(l) = self.word.last_mut()
                        && let Some(b) = l.text.chars().last()
                        && let Some(j) = compose(b, c)
                    {
                        l.text.pop();
                        l.text.push(j);
                    }
                }
                Glyph::Char(c) => {
                    if is_cjk(c) {
                        self.flush_word();
                    }
                    match (ctx.case, c) {
                        (_, '\u{a0}') => self.put(' ', ctx),
                        (Case::Upper, 'i') if turkish => self.put('İ', ctx),
                        (Case::Lower, 'I') if turkish => self.put('ı', ctx),
                        (Case::Lower, 'İ') => self.put('i', ctx),
                        (Case::Upper, c) => c.to_uppercase().for_each(|c| self.put(c, ctx)),
                        (Case::Lower, c) => c.to_lowercase().for_each(|c| self.put(c, ctx)),
                        _ => self.put(c, ctx),
                    }
                    // Tireden sonra, uzun adreslerde bölüden sonra bölünebilir
                    if is_cjk(c) || c == '-' && prev.is_alphanumeric() || matches!(c, '/' | '?' | '&') && self.word_w > 24 {
                        self.flush_word();
                    }
                    prev = c;
                }
            }
        }
    }

    fn pre_char(&mut self, c: char, ctx: &Ctx) {
        self.flush_word();
        if self.space.take().is_some() && self.cur_w > 0 {
            append(&mut self.cur, " ", &plain(Style::default()));
            self.cur_w += 1;
        }
        let n = match c {
            '\n' => return self.break_line(),
            '\t' => 8 - self.cur_w % 8,
            ' ' | '\u{a0}' => 1,
            c => match classify(c) {
                Glyph::Char(c) => {
                    if self.cur_w >= self.avail() {
                        self.break_line();
                    }
                    append(&mut self.cur, c.encode_utf8(&mut [0; 4]), ctx);
                    self.cur_w += 1;
                    self.glyphs += 1;
                    return;
                }
                _ => return,
            },
        };
        for _ in 0..n {
            if self.cur_w >= self.avail() {
                self.break_line();
            }
            append(&mut self.cur, " ", ctx);
            self.cur_w += 1;
        }
    }

    fn finish(&mut self) -> Vec<Line> {
        self.end_line();
        if !self.anchors.is_empty() {
            let a = core::mem::take(&mut self.anchors);
            match self.lines.last_mut() {
                Some(l) => l.anchors.extend(a),
                None => self.lines.push(Line { spans: Vec::new(), anchors: a }),
            }
        }
        core::mem::take(&mut self.lines)
    }
}

/// En dar (en uzun sözcük) ve en geniş (bölünmemiş) ölçü
#[derive(Default)]
struct Measure {
    min: usize,
    max: usize,
    line: usize,
    word: usize,
    space: bool,
}

impl Measure {
    fn text(&mut self, s: &str, pre: bool) {
        for c in s.chars() {
            if pre && c == '\n' {
                self.newline();
                continue;
            }
            match classify(c) {
                Glyph::Space if !pre => {
                    self.word = 0;
                    self.space = true;
                }
                Glyph::Break => self.word = 0,
                Glyph::Space | Glyph::Char(_) => {
                    let cut = is_cjk(c) || pre && self.word >= 20;
                    self.atom(1);
                    if cut || c == '-' {
                        self.word = 0;
                    }
                }
                Glyph::Skip => {}
            }
        }
    }

    fn atom(&mut self, w: usize) {
        if core::mem::take(&mut self.space) && self.line > 0 {
            self.line += 1;
        }
        self.word += w;
        self.line += w;
        self.min = self.min.max(self.word);
        self.max = self.max.max(self.line);
    }

    fn newline(&mut self) {
        self.word = 0;
        self.line = 0;
        self.space = false;
    }

    /// Kendi satırında duran, girintili alt kutu
    fn child(&mut self, (min, max): (usize, usize), indent: usize) {
        self.newline();
        if max > 0 {
            self.min = self.min.max(min + indent);
            self.max = self.max.max(max + indent);
        }
    }
}

struct List {
    ordered: bool,
    next: i64,
    step: i64,
    kind: char,
    width: usize,
    marker: bool,
}

struct Cell {
    node: NodeId,
    row: usize,
    col: usize,
    colspan: usize,
    rowspan: usize,
    header: bool,
}

#[derive(Default)]
struct Grid {
    cells: Vec<Cell>,
    rows: usize,
    cols: usize,
    /// Baştaki başlık satırı sayısı
    head: usize,
    /// Tablo içinde ama satır dışında kalan öğeler (caption dahil)
    extra: Vec<NodeId>,
}

struct Layout<'a> {
    doc: &'a Document,
    sheet: &'a Sheet,
    opt: &'a Options<'a>,
    page: Page,
    fields: BTreeMap<NodeId, usize>,
    props: Vec<Option<Props>>,
    measured: BTreeMap<NodeId, (usize, usize)>,
    lists: Vec<List>,
    turkish: bool,
}

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "address" | "article" | "aside" | "blockquote" | "center" | "dd" | "details" | "dialog" | "dir" | "div" | "dl" | "dt" | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2"
            | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "legend" | "li" | "main" | "menu" | "nav" | "ol" | "optgroup" | "p" | "pre" | "listing" | "xmp" | "search" | "section" | "summary"
            | "ul" | "frameset" | "tr" | "caption"
    )
}

fn is_skipped(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "template" | "title" | "meta" | "link" | "base" | "param" | "source" | "track" | "datalist" | "noembed" | "noframes" | "area" | "svg" | "annotation" | "annotation-xml" | "col" | "colgroup")
}

fn roman(mut n: i64) -> String {
    const T: [(i64, &str); 13] = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
    let mut s = String::new();
    for (v, r) in T {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

pub(super) fn number(n: i64, kind: char) -> String {
    match kind {
        'a' | 'A' if n > 0 => {
            let (mut n, mut v) = (n, Vec::new());
            while n > 0 {
                n -= 1;
                v.push(kind as u8 + (n % 26) as u8);
                n /= 26;
            }
            v.iter().rev().map(|&b| b as char).collect()
        }
        'i' if (1..4000).contains(&n) => roman(n),
        'I' if (1..4000).contains(&n) => roman(n).to_ascii_uppercase(),
        _ => n.to_string(),
    }
}

fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Metni `w` sütuna sığdırır.
fn clip(s: &str, w: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if width(&s) <= w {
        return s;
    }
    let mut t: String = s.chars().take(w.saturating_sub(1)).collect();
    t.push('…');
    t
}

/// Belgeyi yerleştirir.
pub fn layout(doc: &Document, sheet: &Sheet, opt: &Options) -> Page {
    let mut l = Layout {
        doc,
        sheet,
        opt,
        page: Page::default(),
        fields: opt.fields.iter().enumerate().map(|(i, f)| (f.node, i)).collect(),
        props: alloc::vec![None; doc.nodes.len()],
        measured: BTreeMap::new(),
        lists: Vec::new(),
        turkish: doc.lang().is_none_or(|l| l.to_ascii_lowercase().starts_with("tr")),
    };
    let mut f = Flow::new(opt.width);
    let mut ctx = plain(Style::default());
    let p = l.props(0);
    l.apply(&mut ctx, &p);
    // Gövdenin display/visibility'si genellikle betikle açılır: yok sayılır
    ctx.hidden = false;
    l.children(0, &ctx, &mut f);
    let mut page = l.page;
    page.lines = f.finish();
    while page.lines.last().is_some_and(|l| l.anchors.is_empty() && l.spans.iter().all(|s| s.picture.is_none() && s.text.trim().is_empty())) {
        page.lines.pop();
    }
    page
}

impl Layout<'_> {
    fn props(&mut self, n: NodeId) -> Props {
        if let Some(p) = self.props[n] {
            return p;
        }
        let d = self.doc;
        let mut p = Props::default();
        if d.attr(n, "hidden").is_some_and(|v| v != "until-found") || d.tag(n) == "dialog" && d.attr(n, "open").is_none() {
            p.display = Some(Display::None);
        }
        match d.attr(n, "align").map(|a| a.to_ascii_lowercase()).as_deref() {
            Some("center" | "middle") => p.align = Some(Align::Center),
            Some("right") => p.align = Some(Align::Right),
            Some("left") => p.align = Some(Align::Left),
            _ => {}
        }
        if self.opt.styles {
            if d.tag(n) == "font" {
                p.color = d.attr(n, "color").map(|c| parse_color(c).and_then(readable));
            }
            p.apply(&self.sheet.props(d, n));
        }
        self.props[n] = Some(p);
        p
    }

    fn apply(&self, c: &mut Ctx, p: &Props) {
        c.style.bold = p.bold.unwrap_or(c.style.bold);
        c.style.italic = p.italic.unwrap_or(c.style.italic);
        c.style.underline = p.underline.unwrap_or(c.style.underline);
        c.style.dim = p.strike.unwrap_or(c.style.dim);
        c.style.color = p.color.unwrap_or(c.style.color);
        c.align = p.align.unwrap_or(c.align);
        c.pre = p.pre.unwrap_or(c.pre);
        c.case = p.case.unwrap_or(c.case);
        c.hidden = p.hidden.unwrap_or(c.hidden);
    }

    fn children(&mut self, n: NodeId, ctx: &Ctx, f: &mut Flow) {
        let doc = self.doc;
        for &c in doc.children(n) {
            self.node(c, ctx, f);
        }
    }

    fn node(&mut self, n: NodeId, ctx: &Ctx, f: &mut Flow) {
        let doc = self.doc;
        let tag = match &doc.nodes[n].kind {
            Kind::Text(t) => return f.text(t, ctx, self.turkish),
            Kind::Element { tag, .. } => tag.as_str(),
            _ => return,
        };
        if is_skipped(tag) {
            return;
        }
        let props = self.props(n);
        if props.display == Some(Display::None) {
            return;
        }
        let mut c = *ctx;
        inline_style(tag, doc.attr(n, "tag"), &mut c);
        self.apply(&mut c, &props);
        for id in [doc.attr(n, "id"), if tag == "a" { doc.attr(n, "name") } else { None }].into_iter().flatten() {
            if !id.is_empty() {
                // Açık satırda başlıyorsa o satıra bağlansın diye sözcükten önce eklenir
                f.anchors.push(id.to_string());
            }
        }
        let block = match props.display {
            Some(Display::Block) => true,
            Some(Display::Inline) => false,
            _ => is_block(tag),
        };
        match tag {
            "br" => return f.hard_break(),
            "wbr" => return f.flush_word(),
            "hr" => {
                f.margin(0);
                let line = Line { spans: alloc::vec![Span { text: "─".repeat(f.avail()), style: DIM, ..Span::default() }], anchors: Vec::new() };
                f.emit(line, 0, Align::Left);
                return;
            }
            "img" => return self.picture(n, &c, f),
            "input" | "button" | "select" | "textarea" => return self.field(n, &c, f),
            "iframe" | "frame" | "video" | "audio" | "embed" => return self.embedded(n, tag, &c, f),
            "progress" | "meter" => return self.gauge(n, &c, f),
            "table" => return self.table(n, &c, f),
            _ => {}
        }
        if !block {
            if matches!(tag, "li" | "div" | "p" | "dt" | "dd" | "section") {
                // Satır içine alınmış bloklar birbirine yapışmasın
                f.flush_word();
                f.space = f.space.or(Some(c));
            }
            return self.inline(n, tag, &mut c, f);
        }
        let heading = tag.strip_prefix('h').and_then(|h| h.parse::<u8>().ok()).filter(|h| (1..=6).contains(h));
        if let Some(h) = heading {
            f.margin(1);
            c.style.heading = h;
            let before = f.lines.len();
            self.children(n, &c, f);
            f.end_line();
            if h == 1 && f.lines.len() > before && !c.hidden {
                // Alt çizgi, başlığın son satırı kadar
                let last = f.lines.last().map(|l| l.text()).unwrap_or_default();
                let indent: usize = f.indents.iter().map(|i| width(&i.text)).sum();
                let body: String = last.chars().skip(indent).collect();
                let pad = body.chars().take_while(|c| *c == ' ').count();
                let w = width(body.trim());
                let spans = alloc::vec![Span { text: alloc::format!("{}{}", " ".repeat(pad), "═".repeat(w)), style: DIM, ..Span::default() }];
                f.emit(Line { spans, anchors: Vec::new() }, 0, Align::Left);
            }
            f.margin((h <= 2) as usize);
            return;
        }
        match tag {
            "p" | "figure" | "fieldset" | "dl" | "pre" | "listing" | "xmp" => {
                f.margin(1);
                self.children(n, &c, f);
                f.margin(1);
            }
            "blockquote" => {
                f.margin(1);
                let ok = f.indent("│ ", None);
                self.children(n, &c, f);
                if ok {
                    f.unindent();
                }
                f.margin(1);
            }
            "ul" | "ol" | "menu" | "dir" => self.list(n, tag, &props, &c, f),
            "li" => self.item(n, &props, &c, f),
            "dd" => {
                f.end_line();
                let ok = f.indent("    ", None);
                self.children(n, &c, f);
                f.end_line();
                if ok {
                    f.unindent();
                }
            }
            "summary" => {
                f.end_line();
                f.atom("▾ ", &c);
                self.children(n, &c, f);
                f.end_line();
            }
            _ => {
                f.end_line();
                self.inline(n, tag, &mut c, f);
                f.end_line();
            }
        }
    }

    /// Satır içi öğeler (ve `display: block` verilmiş olanlar)
    fn inline(&mut self, n: NodeId, tag: &str, c: &mut Ctx, f: &mut Flow) {
        let doc = self.doc;
        match tag {
            "a" => {
                let Some(href) = doc.attr(n, "href") else { return self.children(n, c, f) };
                if href.trim_start().get(..11).is_some_and(|p| p.eq_ignore_ascii_case("javascript:")) {
                    return self.children(n, c, f);
                }
                let id = self.link(href);
                c.link = Some(id);
                f.separate(c);
                if self.opt.numbers && !c.hidden {
                    f.text(&alloc::format!("[{}]", id + 1), c, false);
                }
                let before = f.glyphs;
                self.children(n, c, f);
                if f.glyphs == before && !c.hidden {
                    // Yalnızca simge ya da adsız resim: bir ad bul
                    let label = ["aria-label", "title"].iter().find_map(|a| doc.attr(n, a)).map(squeeze).filter(|s| !s.is_empty());
                    let label = label.or_else(|| self.svg_title(n)).or_else(|| {
                        let u = self.page.links[id as usize].as_ref()?;
                        let p = u.path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
                        Some(if p.is_empty() { u.host.clone() } else { p.to_string() })
                    });
                    if let Some(l) = label.filter(|l| !l.is_empty()) {
                        f.text(&alloc::format!("[{}]", clip(&l, 40)), c, false);
                    }
                }
            }
            "q" => {
                f.text("“", c, false);
                self.children(n, c, f);
                f.text("”", c, false);
            }
            "sup" => {
                let t = squeeze(&doc.text(n));
                let small: Option<String> = t.chars().map(|c| match c {
                    '1' => Some('¹'),
                    '2' => Some('²'),
                    '3' => Some('³'),
                    _ => None,
                }).collect();
                match small {
                    Some(s) if doc.children(n).iter().all(|&k| doc.tag(k).is_empty()) => f.text(&s, c, false),
                    _ => {
                        if t.starts_with(|c: char| c.is_alphanumeric()) && f.word_w > 0 {
                            f.text("^", c, false);
                        }
                        self.children(n, c, f);
                    }
                }
            }
            _ => self.children(n, c, f),
        }
    }

    fn svg_title(&self, n: NodeId) -> Option<String> {
        let svg = self.doc.find_from(n, "svg")?;
        let t = self.doc.attr(svg, "aria-label").map(squeeze).or_else(|| self.doc.find_from(svg, "title").map(|t| squeeze(&self.doc.text(t))))?;
        (!t.is_empty()).then_some(t)
    }

    fn link(&mut self, href: &str) -> u32 {
        self.page.links.push(self.opt.base.join(href));
        self.page.links.len() as u32 - 1
    }

    // ───────────────────────────── Listeler ─────────────────────────────

    fn list(&mut self, n: NodeId, tag: &str, props: &Props, c: &Ctx, f: &mut Flow) {
        let doc = self.doc;
        let nested = !self.lists.is_empty();
        f.margin(!nested as usize);
        let items = doc.children(n).iter().filter(|&&k| doc.tag(k) == "li").count() as i64;
        let num = |a: &str| doc.attr(n, a).and_then(|v| v.trim().parse::<i64>().ok()).filter(|v| v.abs() < 1_000_000_000);
        let rev = doc.attr(n, "reversed").is_some();
        let start = num("start").unwrap_or(if rev { items } else { 1 });
        let kind = doc.attr(n, "type").and_then(|t| t.chars().next()).unwrap_or('1');
        let step = if rev { -1 } else { 1 };
        let ordered = tag == "ol";
        let w = if ordered { (0..items.min(5000)).map(|i| width(&number(start + i * step, kind))).max().unwrap_or(1) + 2 } else { 2 };
        self.lists.push(List { ordered, next: start, step, kind, width: w, marker: props.no_marker != Some(true) });
        self.children(n, c, f);
        self.lists.pop();
        f.margin(!nested as usize);
    }

    fn item(&mut self, n: NodeId, props: &Props, c: &Ctx, f: &mut Flow) {
        f.end_line();
        let depth = self.lists.len();
        let value = self.doc.attr(n, "value").and_then(|v| v.trim().parse::<i64>().ok());
        let (marker, w) = match self.lists.last_mut() {
            Some(l) if l.ordered => {
                l.next = value.unwrap_or(l.next);
                let s = alloc::format!("{}. ", number(l.next, l.kind));
                l.next = l.next.saturating_add(l.step);
                let w = l.width.max(width(&s));
                (l.marker.then(|| alloc::format!("{s:>w$}")), w)
            }
            Some(l) if !l.marker => (None, 2),
            _ => (Some(["• ", "○ ", "▸ "][depth.saturating_sub(1).min(2)].to_string()), 2),
        };
        let marker = marker.filter(|_| props.no_marker != Some(true) && !c.hidden);
        // İmsiz üst düzey listeler (menüler) girintisizdir
        let indent = if marker.is_none() && depth <= 1 { 0 } else { w };
        let ok = indent > 0 && f.indent(&" ".repeat(indent), marker);
        self.children(n, c, f);
        f.end_line();
        if ok {
            f.unindent();
        }
    }

    // ───────────────────────── Resim, form, gömülü ─────────────────────────

    fn picture(&mut self, n: NodeId, c: &Ctx, f: &mut Flow) {
        if c.hidden {
            return;
        }
        let doc = self.doc;
        let num = |a: &str| doc.attr(n, a).and_then(|v| v.trim().trim_end_matches("px").parse::<usize>().ok());
        // İzleme pikselleri ve boşluk resimleri
        if num("width").is_some_and(|w| w <= 2) || num("height").is_some_and(|h| h <= 2) {
            return;
        }
        // Gecikmeli yüklenen resimlerin asıl adresi data-src'dedir
        let src = [doc.attr(n, "data-src"), doc.attr(n, "src")].into_iter().flatten().find(|s| !s.trim().is_empty());
        let url = src.and_then(|s| self.opt.base.join(s)).map(|u| u.to_string());
        if let Some(u) = &url {
            if !self.page.picture_urls.contains(u) {
                self.page.picture_urls.push(u.clone());
            }
            if let Some((pw, ph)) = (self.opt.picture_size)(u).filter(|(w, h)| *w > 0 && *h > 0) {
                let want = num("width").unwrap_or(pw).max(1);
                // Yarım bloklarla hücrede üst üste iki kare nokta var; resimler ayrıntı
                // seçilsin diye gerçek boyunun iki katı genişlikte (hücre = 4 piksel) çizilir
                let mut cols = want.div_ceil(4).clamp(1, f.avail());
                let mut rows = (cols * ph).div_ceil(pw * 2).max(1);
                if rows > 30 {
                    cols = (30 * 2 * pw / ph).clamp(1, cols);
                    rows = 30;
                }
                let idx = self.page.pictures.len() as u32;
                self.page.pictures.push(Picture { url: u.clone(), cols, rows });
                f.end_line();
                for r in 0..rows as u32 {
                    let spans = alloc::vec![Span { text: " ".repeat(cols), link: c.link, picture: Some((idx, r)), ..Span::default() }];
                    f.emit(Line { spans, anchors: Vec::new() }, cols, c.align);
                }
                f.glyphs += 1;
                return;
            }
        }
        let alt = doc.attr(n, "alt").map(squeeze);
        let label = match alt {
            Some(a) if !a.is_empty() => a,
            // Boş alt: süs resmi (bağlantıdaysa ad, bağlantı tarafından bulunur)
            Some(_) => return,
            None => {
                let name = url.as_deref().and_then(Url::parse).filter(|u| u.scheme != "data").map(|u| u.file_name()).unwrap_or_default();
                if name.is_empty() { "resim".to_string() } else { name }
            }
        };
        let mut c = *c;
        c.style.italic = true;
        f.text(&alloc::format!("[{label}]"), &c, false);
    }

    fn field(&mut self, n: NodeId, c: &Ctx, f: &mut Flow) {
        let Some(&i) = self.fields.get(&n) else { return };
        let fields = self.opt.fields;
        let fd = &fields[i];
        if fd.kind == FieldKind::Hidden || c.hidden {
            return;
        }
        if fd.kind == FieldKind::Button || fd.kind == FieldKind::Submit && fd.form.is_none() {
            // Yalnızca betikle çalışan düğme burada iş görmez: düz metin
            if !c.pre {
                f.flush_word();
                f.space = Some(plain(Style::default()));
            }
            let before = f.glyphs;
            self.children(n, c, f);
            if f.glyphs == before {
                f.text(&fd.placeholder, c, false);
            }
            if !c.pre {
                f.flush_word();
                f.space = Some(plain(Style::default()));
            }
            return;
        }
        f.align = c.align;
        let mut c = Ctx { field: Some(i as u32), link: None, ..*c };
        f.separate(&c);
        c.style.dim |= fd.disabled;
        // Satırın soluna yapışık etiketle arasına boşluk koymaz; uzun alan satır başına iner
        let room = f.avail().saturating_sub(4).max(1);
        match fd.kind {
            FieldKind::Checkbox => f.atom(if fd.checked { "[x]" } else { "[ ]" }, &c),
            FieldKind::Radio => f.atom(if fd.checked { "(•)" } else { "( )" }, &c),
            FieldKind::Submit | FieldKind::Reset | FieldKind::Button => {
                f.flush_word();
                f.atom(&alloc::format!("[ {} ]", clip(&fd.placeholder, room)), &c);
                f.flush_word();
            }
            FieldKind::Select { .. } => f.atom(&alloc::format!("[{} ▾]", clip(&fd.display(), room.min(50))), &c),
            FieldKind::File => f.atom(dil!("[dosya seçme desteklenmiyor]", "[choosing files is not supported]"), &c),
            _ => {
                let size = fd.size.min(room);
                let v = fd.display();
                let empty = v.is_empty();
                let first = v.lines().next().unwrap_or("");
                let shown = if v.lines().count() > 1 { alloc::format!("{} …", clip(first, size.saturating_sub(2))) } else { clip(if empty { &fd.placeholder } else { first }, size) };
                f.atom("[", &c);
                let mut inner = c;
                inner.style.dim |= empty;
                inner.style.underline = true;
                f.atom(&shown, &inner);
                f.atom(&"_".repeat(size.saturating_sub(width(&shown))), &Ctx { style: DIM, ..c });
                f.atom("]", &c);
            }
        }
    }

    fn embedded(&mut self, n: NodeId, tag: &str, c: &Ctx, f: &mut Flow) {
        let doc = self.doc;
        let own = doc.attr(n, "src").or_else(|| doc.attr(n, "data-src")).filter(|s| !s.trim().is_empty());
        let Some(src) = own.or_else(|| doc.find_from(n, "source").and_then(|s| doc.attr(s, "src"))) else { return };
        if src.starts_with("about:") || src.starts_with("javascript:") || c.hidden {
            return;
        }
        let kind = match tag {
            "video" => "video",
            "audio" => "ses",
            "embed" => dil!("gömülü", "embedded"),
            _ => dil!("çerçeve", "frame"),
        };
        let id = self.link(src);
        let name = ["title", "aria-label", "name"].iter().find_map(|a| doc.attr(n, a)).map(squeeze).filter(|s| !s.is_empty());
        let name = name.or_else(|| self.page.links[id as usize].as_ref().map(|u| if u.host.is_empty() { u.file_name() } else { u.host.clone() })).unwrap_or_default();
        f.end_line();
        f.text(&alloc::format!("[{kind}: {name}]"), &Ctx { link: Some(id), ..*c }, false);
        f.end_line();
    }

    fn gauge(&mut self, n: NodeId, c: &Ctx, f: &mut Flow) {
        let num = |a: &str| self.doc.attr(n, a).and_then(|v| v.trim().parse::<f32>().ok());
        let (min, max) = (num("min").unwrap_or(0.0), num("max").unwrap_or(1.0));
        let Some(v) = num("value").filter(|_| max > min) else { return self.children(n, c, f) };
        let r = ((v - min) / (max - min)).clamp(0.0, 1.0);
        let full = (r * 10.0 + 0.5) as usize;
        f.atom(&alloc::format!("[{}{}] %{}", "█".repeat(full), "░".repeat(10 - full), (r * 100.0 + 0.5) as u32), c);
    }

    // ───────────────────────────── Tablolar ─────────────────────────────

    /// Düğümün (en az, en çok) genişliği
    fn measure(&mut self, n: NodeId) -> (usize, usize) {
        if let Some(&m) = self.measured.get(&n) {
            return m;
        }
        let mut m = Measure::default();
        self.measure_children(n, false, &mut m);
        let r = (m.min, m.max);
        self.measured.insert(n, r);
        r
    }

    fn measure_children(&mut self, n: NodeId, pre: bool, m: &mut Measure) {
        let doc = self.doc;
        for &k in doc.children(n) {
            let tag = match &doc.nodes[k].kind {
                Kind::Text(t) => {
                    m.text(t, pre);
                    continue;
                }
                Kind::Element { tag, .. } => tag.as_str(),
                _ => continue,
            };
            if is_skipped(tag) {
                continue;
            }
            let p = self.props(k);
            if p.display == Some(Display::None) {
                continue;
            }
            let pre = p.pre.unwrap_or(pre || matches!(tag, "pre" | "listing" | "xmp"));
            match tag {
                "br" | "hr" => m.newline(),
                "img" => {
                    // Yüklü resim sütunu daraltabilir ama en az birkaç hücre ister
                    let loaded = doc.attr(k, "data-src").or(doc.attr(k, "src")).and_then(|s| self.opt.base.join(s)).and_then(|u| (self.opt.picture_size)(&u.to_string()));
                    match loaded {
                        Some((w, _)) => {
                            let w = w.div_ceil(4);
                            m.child((w.min(8), w.min(self.opt.width)), 0);
                        }
                        None => m.text(&alloc::format!("[{}]", doc.attr(k, "alt").unwrap_or("resim")), false),
                    }
                }
                "input" | "button" | "select" | "textarea" => {
                    if self.fields.contains_key(&k) {
                        let mut f = Flow::new(self.opt.width);
                        self.field(k, &plain(Style::default()), &mut f);
                        f.end_line();
                        m.atom(f.lines.iter().map(|l| width(&l.text())).max().unwrap_or(0));
                    }
                }
                "table" => {
                    let g = self.grid(k);
                    let (min, max) = self.columns(&g);
                    let live = max.iter().filter(|&&w| w > 0).count();
                    let gap = if self.is_data(k, &g) { 3 } else { 2 } * live.saturating_sub(1);
                    m.child((min.iter().copied().max().unwrap_or(0), max.iter().sum::<usize>() + gap), 0);
                }
                _ => {
                    let block = match p.display {
                        Some(Display::Block) => true,
                        Some(Display::Inline) => false,
                        _ => is_block(tag),
                    };
                    if block || pre {
                        let mut sub = Measure::default();
                        self.measure_children(k, pre, &mut sub);
                        let indent = match tag {
                            "li" | "blockquote" => 3,
                            "dd" => 4,
                            _ => 0,
                        };
                        m.child((sub.min, sub.max), indent);
                    } else {
                        self.measure_children(k, pre, m);
                    }
                }
            }
        }
    }

    fn grid(&mut self, table: NodeId) -> Grid {
        let mut rows: Vec<(NodeId, bool)> = Vec::new();
        let mut extra = Vec::new();
        self.collect_rows(table, false, &mut rows, &mut extra);
        let mut g = Grid { extra, ..Grid::default() };
        // Üstten uzanan hücrelerin kapladığı satır sayısı, sütun başına
        let mut busy: Vec<usize> = Vec::new();
        let doc = self.doc;
        let total = rows.len();
        let mut only_head = true;
        for (r, (tr, thead)) in rows.into_iter().enumerate() {
            let mut col = 0;
            let mut all_th = true;
            let mut any = false;
            for &k in doc.children(tr) {
                if !matches!(doc.tag(k), "td" | "th") || self.props(k).display == Some(Display::None) {
                    continue;
                }
                while busy.get(col).is_some_and(|&b| b > 0) {
                    col += 1;
                }
                if col >= 300 {
                    break;
                }
                let span = |a: &str, max: usize| doc.attr(k, a).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, max);
                let colspan = span("colspan", 100);
                let rowspan = if doc.attr(k, "rowspan") == Some("0") { total - r } else { span("rowspan", 1000).min(total - r) };
                if busy.len() < col + colspan {
                    busy.resize(col + colspan, 0);
                }
                busy[col..col + colspan].iter_mut().for_each(|b| *b = (*b).max(rowspan));
                let header = doc.tag(k) == "th";
                all_th &= header;
                any = true;
                g.cells.push(Cell { node: k, row: r, col, colspan, rowspan, header });
                col += colspan;
            }
            busy.iter_mut().for_each(|b| *b = b.saturating_sub(1));
            only_head &= any && (thead || all_th);
            if only_head {
                g.head = r + 1;
            }
        }
        g.rows = total;
        g.cols = busy.len();
        // Hiçbir satırda hücre başlamayan sondaki sütunlar (abartılı colspan)
        let used = g.cells.iter().map(|c| c.col + 1).max().unwrap_or(0);
        g.cols = g.cols.min(used.max(1));
        for c in g.cells.iter_mut() {
            c.colspan = c.colspan.min(g.cols - c.col);
        }
        g
    }

    /// Veri tablosu mu (çizgili), yoksa yalnızca yerleşim için mi kullanılmış
    fn is_data(&self, n: NodeId, g: &Grid) -> bool {
        let doc = self.doc;
        let bordered = doc.attr(n, "border").is_some_and(|b| b.trim() != "0") || g.cells.iter().any(|c| c.header);
        bordered && doc.find_from(n, "table").is_none() && !matches!(doc.attr(n, "role"), Some("presentation" | "none"))
    }

    fn collect_rows(&mut self, n: NodeId, thead: bool, rows: &mut Vec<(NodeId, bool)>, extra: &mut Vec<NodeId>) {
        let doc = self.doc;
        for &k in doc.children(n) {
            let tag = doc.tag(k);
            if tag.is_empty() {
                if let Kind::Text(t) = &doc.nodes[k].kind
                    && !t.trim().is_empty()
                {
                    extra.push(k);
                }
                continue;
            }
            if self.props(k).display == Some(Display::None) {
                continue;
            }
            match tag {
                "tr" => rows.push((k, thead)),
                "thead" => self.collect_rows(k, true, rows, extra),
                "tbody" | "tfoot" => self.collect_rows(k, false, rows, extra),
                "form" | UNFORMAT | "b" | "font" | "center" | "a" => self.collect_rows(k, thead, rows, extra),
                _ => extra.push(k),
            }
        }
    }

    /// Sütunların en az ve en çok genişlikleri
    fn columns(&mut self, g: &Grid) -> (Vec<usize>, Vec<usize>) {
        let (mut min, mut max) = (alloc::vec![0; g.cols], alloc::vec![0; g.cols]);
        for c in &g.cells {
            let (a, b) = self.measure(c.node);
            if c.colspan == 1 {
                min[c.col] = min[c.col].max(a);
                max[c.col] = max[c.col].max(b);
            }
        }
        for c in g.cells.iter().filter(|c| c.colspan > 1) {
            let (a, b) = self.measure(c.node);
            let spare = 2 * (c.colspan - 1);
            for (v, need) in [(&mut min, a), (&mut max, b)] {
                let have: usize = v[c.col..c.col + c.colspan].iter().sum();
                let lack = need.saturating_sub(have + spare);
                for i in 0..c.colspan {
                    v[c.col + i] += lack / c.colspan + (i < lack % c.colspan) as usize;
                }
            }
        }
        for i in 0..g.cols {
            max[i] = max[i].max(min[i]);
        }
        (min, max)
    }

    fn table(&mut self, n: NodeId, ctx: &Ctx, f: &mut Flow) {
        let doc = self.doc;
        let g = self.grid(n);
        let data = self.is_data(n, &g);
        // Tablo hizası hücrelere geçmez
        let own_align = self.props(n).align.unwrap_or(ctx.align);
        let mut c = *ctx;
        c.align = Align::Left;
        f.margin(data as usize);
        for &e in &g.extra {
            f.end_line();
            let mut c = c;
            if doc.tag(e) == "caption" {
                c.style.bold = true;
            }
            self.node(e, &c, f);
            f.end_line();
        }
        let (min, max) = self.columns(&g);
        let live: Vec<usize> = (0..g.cols).filter(|&i| max[i] > 0).collect();
        if live.len() <= 1 {
            for cell in &g.cells {
                self.cell(cell, &c, f);
            }
            f.margin(data as usize);
            return;
        }
        let gap = if data { 3 } else { 2 };
        let avail = f.avail().saturating_sub(gap * (live.len() - 1));
        let Some(w) = fit(&min, &max, avail, live.len()) else {
            return self.stacked(&g, data, &c, f);
        };
        // Sütun `a`dan `b`ye (dahil değil) kadar olan genişlik
        let span_w = |a: usize, b: usize| -> usize {
            let k = (a..b).filter(|&i| w[i] > 0).count();
            w[a..b].iter().sum::<usize>() + gap * k.saturating_sub(1)
        };
        let mut boxes: Vec<Vec<Line>> = Vec::with_capacity(g.cells.len());
        let mut height = alloc::vec![0usize; g.rows];
        for cell in &g.cells {
            let cw = span_w(cell.col, cell.col + cell.colspan);
            let mut sub = Flow::new(cw);
            let lists = core::mem::take(&mut self.lists);
            if cw > 0 {
                self.cell(cell, &c, &mut sub);
            }
            self.lists = lists;
            let lines = sub.finish();
            if cell.rowspan == 1 {
                height[cell.row] = height[cell.row].max(lines.len());
            }
            boxes.push(lines);
        }
        for (cell, b) in g.cells.iter().zip(&boxes).filter(|(c, _)| c.rowspan > 1) {
            let have: usize = height[cell.row..cell.row + cell.rowspan].iter().sum();
            height[cell.row + cell.rowspan - 1] += b.len().saturating_sub(have);
        }
        // Izgara: hangi hücre hangi yeri kaplıyor
        let mut owner: Vec<Option<usize>> = alloc::vec![None; g.rows * g.cols];
        for (i, cell) in g.cells.iter().enumerate() {
            for r in cell.row..cell.row + cell.rowspan {
                for k in cell.col..cell.col + cell.colspan {
                    owner[r * g.cols + k].get_or_insert(i);
                }
            }
        }
        let total = span_w(0, g.cols);
        let spans_rows = g.cells.iter().any(|c| c.rowspan > 1);
        let ruled = data && !spans_rows && height.iter().skip(g.head).any(|&h| h > 1);
        let line_ctx = plain(DIM);
        let mut offset: Vec<usize> = alloc::vec![0; g.cells.len()];
        for r in 0..g.rows {
            for k in 0..height[r] {
                let mut line = Line::default();
                let mut col = 0;
                let mut first = true;
                while col < g.cols {
                    let o = owner[r * g.cols + col];
                    let end = match o {
                        Some(i) => g.cells[i].col + g.cells[i].colspan,
                        None => col + 1,
                    }
                    .max(col + 1);
                    let cw = span_w(col, end);
                    if cw > 0 {
                        if !first {
                            append(&mut line.spans, if data { " │ " } else { "  " }, &line_ctx);
                        }
                        first = false;
                        let mut used = 0;
                        if let Some(i) = o
                            && let Some(l) = boxes[i].get_mut(offset[i] + k)
                        {
                            used = l.spans.iter().map(|s| width(&s.text)).sum();
                            line.spans.append(&mut l.spans);
                            line.anchors.append(&mut l.anchors);
                        }
                        append(&mut line.spans, &" ".repeat(cw.saturating_sub(used)), &plain(Style::default()));
                    }
                    col = end;
                }
                f.emit(line, total, own_align);
            }
            for (i, c) in g.cells.iter().enumerate() {
                if (c.row..c.row + c.rowspan).contains(&r) {
                    offset[i] += height[r];
                }
            }
            let head_end = r + 1 == g.head;
            if data && r + 1 < g.rows && height[r] > 0 && (head_end || ruled && r >= g.head) {
                let s: Vec<String> = live.iter().map(|&i| "─".repeat(w[i])).collect();
                let spans = alloc::vec![Span { text: s.join("─┼─"), style: DIM, ..Span::default() }];
                f.emit(Line { spans, anchors: Vec::new() }, total, own_align);
            }
        }
        f.margin(data as usize);
    }

    fn cell(&mut self, cell: &Cell, ctx: &Ctx, f: &mut Flow) {
        let mut c = *ctx;
        c.style.bold |= cell.header;
        let doc = self.doc;
        if let Some(id) = doc.attr(cell.node, "id") {
            f.anchors.push(id.to_string());
        }
        let p = self.props(cell.node);
        // Hizayı satırdan da alabilir
        let row = self.props(doc.nodes[cell.node].parent);
        c.align = row.align.unwrap_or(c.align);
        self.apply(&mut c, &p);
        f.end_line();
        self.children(cell.node, &c, f);
        f.end_line();
    }

    /// Sığmayan tablo: hücreler alt alta; veri tablolarında sütun başlığıyla
    fn stacked(&mut self, g: &Grid, data: bool, c: &Ctx, f: &mut Flow) {
        let doc = self.doc;
        let heads: Vec<String> = (0..g.cols)
            .map(|k| g.cells.iter().find(|c| g.head > 0 && c.row == g.head - 1 && c.col <= k && k < c.col + c.colspan).map(|c| squeeze(&doc.text(c.node))).unwrap_or_default())
            .collect();
        let labelled = data && g.head > 0 && g.head < g.rows;
        let mut row = usize::MAX;
        for cell in &g.cells {
            if labelled && cell.row < g.head || self.measure(cell.node).1 == 0 {
                continue;
            }
            if cell.row != row && data {
                f.margin(1);
            }
            row = cell.row;
            f.end_line();
            if labelled && !cell.header && !heads[cell.col].is_empty() {
                let mut h = *c;
                h.style.bold = true;
                f.text(&alloc::format!("{}: ", clip(&heads[cell.col], 40)), &h, false);
                let mut cc = *c;
                let p = self.props(cell.node);
                self.apply(&mut cc, &p);
                cc.align = Align::Left;
                self.children(cell.node, &cc, f);
                f.end_line();
            } else {
                self.cell(cell, c, f);
            }
        }
        f.margin(data as usize);
    }
}

/// Sütun genişliklerini `avail`'e sığdırır; okunaksız kalacaksa None.
fn fit(min: &[usize], max: &[usize], avail: usize, live: usize) -> Option<Vec<usize>> {
    let (smin, smax): (usize, usize) = (min.iter().sum(), max.iter().sum());
    if smax <= avail {
        return Some(max.to_vec());
    }
    if smin <= avail {
        // Kalan yeri, isteyen sütunlara istekleriyle orantılı dağıt
        let (extra, want) = (avail - smin, smax - smin);
        let mut w: Vec<usize> = min.iter().zip(max).map(|(&a, &b)| a + (b - a) * extra / want).collect();
        let mut left = avail - w.iter().sum::<usize>();
        for (w, m) in w.iter_mut().zip(max) {
            if left > 0 && *w < *m {
                *w += 1;
                left -= 1;
            }
        }
        return Some(w);
    }
    // En geniş sütunların uzun sözcükleri bölünür; en az 10 hücre kalmalı
    if avail / live < 6 {
        return None;
    }
    let cap = (1..=avail).rev().find(|&c| min.iter().map(|&m| m.min(c)).sum::<usize>() <= avail)?;
    (cap >= 10).then(|| min.iter().map(|&m| m.min(cap)).collect())
}

/// Etiketin öntanımlı biçimi
fn inline_style(tag: &str, off: Option<&str>, c: &mut Ctx) {
    let s = &mut c.style;
    match tag {
        "b" | "strong" | "dt" | "legend" | "summary" => s.bold = true,
        "i" | "em" | "cite" | "var" | "dfn" | "address" | "figcaption" => s.italic = true,
        "u" | "ins" => s.underline = true,
        "s" | "strike" | "del" => s.dim = true,
        "code" | "tt" | "samp" | "kbd" => s.code = true,
        "mark" => s.mark = true,
        "center" => c.align = Align::Center,
        "pre" | "listing" | "xmp" => {
            s.code = true;
            c.pre = true;
        }
        UNFORMAT => match off.unwrap_or("") {
            "b" | "strong" => s.bold = false,
            "i" | "em" => s.italic = false,
            "u" => s.underline = false,
            "s" | "strike" => s.dim = false,
            "code" | "tt" => s.code = false,
            "font" => s.color = None,
            "a" => c.link = None,
            _ => {}
        },
        _ => {}
    }
}
