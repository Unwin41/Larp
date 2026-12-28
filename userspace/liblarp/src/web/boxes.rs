//! Belge ağacı + stiller → kutu ağacı.
//!
//! Blok kapsayıcıların içeriği ya bütünüyle blok ya bütünüyle satır içidir:
//! karışık içerikte satır içi bölümler adsız bloklara alınır, içinde blok olan
//! satır içi öğeler bloğun iki yanında bölünür. Tablolarda eksik satır ve
//! hücreler tamamlanır. Yerleşim [`super::flow`] modülündedir.

use crate::dil;
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::css::Case;
use super::form::{Field, FieldKind};
use super::html::{Document, Kind, NodeId};
use super::style::{self, Display, Float, Marker, Style, Styles};
use super::url::Url;

/// Belgede karşılığı olmayan kutu
pub const NONE: NodeId = usize::MAX - 1;

/// Tıklanınca ne olacağı
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Bağlantı numarası
    Link(u32),
    /// Form alanı numarası
    Field(u32),
    /// `<summary>`: `<details>` düğümünü açar/kapar
    Toggle(NodeId),
}

/// Satır içi süsler: çizen öğeden torunlarına yayılır
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Deco {
    pub under: Option<u32>,
    pub over: Option<u32>,
    pub strike: Option<u32>,
}

#[derive(Clone, Copy)]
struct Ctx {
    target: Option<Target>,
    deco: Deco,
}

/// Satır içi öğe akışı
pub enum Inl {
    /// `first`: öğenin gerçek başı (bölünmüş devamı değil)
    Open { style: Rc<Style>, node: NodeId, target: Option<Target>, first: bool },
    Close { style: Rc<Style>, last: bool },
    /// `node`: yazıyı içeren öğe
    Text { style: Rc<Style>, text: String, deco: Deco, target: Option<Target>, node: NodeId },
    Atom(Block),
    Float(Block),
    Abs(Block),
    Br { style: Rc<Style> },
}

pub struct Cell {
    pub block: Block,
    pub row: usize,
    pub col: usize,
    pub rowspan: usize,
    pub colspan: usize,
}

pub struct Row {
    pub style: Rc<Style>,
    pub node: NodeId,
    /// Satır grubunun stili (zemin rengi için)
    pub group: Option<Rc<Style>>,
}

#[derive(Default)]
pub struct Table {
    pub captions: Vec<Block>,
    pub rows: Vec<Row>,
    pub cells: Vec<Cell>,
    pub cols: usize,
    /// `<col>` genişlikleri
    pub widths: Vec<style::Len>,
}

/// `<canvas>`ın çizim yüzeyi, piksel
pub fn canvas_size(doc: &Document, n: NodeId) -> (u32, u32) {
    let d = |k: &str, or: u32| {
        let v = doc.attr(n, k).unwrap_or("").trim();
        let digits = v.strip_prefix('+').unwrap_or(v);
        let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
        digits[..end].parse().unwrap_or(or)
    };
    (d("width", 300), d("height", 150))
}

/// Resmin yüklenme durumu
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Img {
    Loading,
    Failed,
    /// Doğal boyut (piksel)
    Size(f32, f32),
}

pub enum Content {
    Blocks(Vec<Block>),
    Inline(Vec<Inl>),
    Flex(Vec<Block>),
    Grid(Vec<Block>),
    Table(Box<Table>),
    Image { url: String, natural: Option<(f32, f32)>, loaded: bool },
    /// Metin kutusu, seçim listesi, onay kutusu…
    Field,
    /// 0..1
    Gauge(f32),
}

pub struct Block {
    pub id: usize,
    pub node: NodeId,
    pub style: Rc<Style>,
    pub target: Option<Target>,
    pub content: Content,
    /// Kutunun solundaki liste imi
    pub marker: Option<String>,
    /// Birleşik bir denetimin (düğme) içeriği dikeyde ortalanır
    pub center: bool,
}

pub struct Tree {
    pub root: Block,
    pub blocks: usize,
    pub links: Vec<Option<Url>>,
    /// Bütün resim adresleri (yüklenmemişler dahil)
    pub pictures: Vec<String>,
}

pub struct Input<'a> {
    pub doc: &'a Document,
    pub styles: &'a Styles,
    pub base: &'a Url,
    pub fields: &'a [Field],
    pub image: &'a dyn Fn(&str) -> Img,
}

/// Satır içi `<svg>` öğesinin resim adresi
pub fn svg_url(n: NodeId) -> String {
    alloc::format!("svg:{n}")
}

/// Bir blok kapsayıcının içeriğini toplar
#[derive(Default)]
struct Sink {
    blocks: Vec<Block>,
    run: Vec<Inl>,
    open: Vec<(Rc<Style>, NodeId, Option<Target>)>,
}

struct Builder<'a> {
    i: &'a Input<'a>,
    next: usize,
    links: Vec<Option<Url>>,
    pictures: Vec<String>,
    fields: BTreeMap<NodeId, u32>,
    /// (sıradaki numara, adım)
    lists: Vec<(i64, i64)>,
    turkish: bool,
    /// İçi işlenen öğe
    at: NodeId,
}

fn blank(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c))
}

/// Yer kaplamayan satır içi bölüm
fn is_blank_run(run: &[Inl]) -> bool {
    run.iter().all(|i| match i {
        Inl::Text { text, style, .. } => blank(text) && !style.space.keeps(),
        Inl::Float(_) | Inl::Abs(_) => true,
        Inl::Open { style, first, .. } => !*first || has_no_edges(style),
        Inl::Close { style, .. } => has_no_edges(style),
        _ => false,
    })
}

fn has_no_edges(s: &Style) -> bool {
    s.edges().iter().all(|e| *e == 0.0) && s.padding.iter().all(|p| p.or0(0.0) == 0.0)
}

impl Builder<'_> {
    fn block(&mut self, node: NodeId, style: Rc<Style>, target: Option<Target>, content: Content) -> Block {
        self.next += 1;
        Block { id: self.next - 1, node, style, target, content, marker: None, center: false }
    }

    fn anonymous(&mut self, parent: &Rc<Style>, target: Option<Target>, run: Vec<Inl>) -> Block {
        let s = Rc::new(Style { display: Display::Block, ..parent.child() });
        self.block(NONE, s, target, Content::Inline(run))
    }

    /// Biriken satır içi bölümü adsız bloğa çevirir.
    fn flush(&mut self, sink: &mut Sink, parent: &Rc<Style>, target: Option<Target>) {
        let run = core::mem::take(&mut sink.run);
        if is_blank_run(&run) {
            sink.blocks.extend(run.into_iter().filter_map(|i| if let Inl::Float(b) | Inl::Abs(b) = i { Some(b) } else { None }));
            return;
        }
        let b = self.anonymous(parent, target, run);
        sink.blocks.push(b);
    }

    fn push_block(&mut self, sink: &mut Sink, b: Block, parent: &Rc<Style>) {
        for (style, ..) in sink.open.iter().rev() {
            sink.run.push(Inl::Close { style: style.clone(), last: false });
        }
        self.flush(sink, parent, None);
        sink.blocks.push(b);
        for (style, node, target) in &sink.open {
            sink.run.push(Inl::Open { style: style.clone(), node: *node, target: *target, first: false });
        }
    }

    fn finish(&mut self, mut sink: Sink, parent: &Rc<Style>) -> Content {
        if sink.blocks.is_empty() {
            return Content::Inline(sink.run);
        }
        self.flush(&mut sink, parent, None);
        Content::Blocks(sink.blocks)
    }

    fn style(&self, n: NodeId) -> Option<Rc<Style>> {
        self.i.styles.nodes[n].clone()
    }

    fn deco(&self, s: &Style, mut d: Deco) -> Deco {
        let c = s.deco_color.unwrap_or(s.color);
        if s.underline {
            d.under = Some(c);
        }
        if s.strike {
            d.strike = Some(c);
        }
        if s.overline {
            d.over = Some(c);
        }
        d
    }

    /// Çocukların satır içi/blok içeriği
    fn children(&mut self, n: NodeId, style: &Rc<Style>, ctx: Ctx, parent: &Rc<Style>, sink: &mut Sink) {
        self.generated(n, false, ctx, parent, sink);
        let doc = self.i.doc;
        let up = core::mem::replace(&mut self.at, n);
        for &c in doc.children(n) {
            self.node(c, style, ctx, parent, sink);
        }
        self.at = up;
        self.generated(n, true, ctx, parent, sink);
    }

    /// ::before / ::after
    fn generated(&mut self, n: NodeId, after: bool, ctx: Ctx, parent: &Rc<Style>, sink: &mut Sink) {
        let map = if after { &self.i.styles.after } else { &self.i.styles.before };
        let Some(s) = map.get(&n).cloned() else { return };
        let text = s.content.clone().unwrap_or_default();
        let ctx = Ctx { deco: self.deco(&s, ctx.deco), ..ctx };
        if s.display == Display::Inline && s.float == Float::None && !s.is_out_of_flow() {
            sink.run.push(Inl::Open { style: s.clone(), node: NONE, target: ctx.target, first: true });
            self.text(&text, &s, ctx, sink);
            sink.run.push(Inl::Close { style: s, last: true });
            return;
        }
        let mut own = Sink::default();
        self.text(&text, &s, ctx, &mut own);
        let content = match style::blockify(s.display) {
            Display::Flex | Display::Grid => {
                let kids = if text.is_empty() { Vec::new() } else { alloc::vec![self.anonymous(&s, ctx.target, own.run)] };
                Content::Flex(kids)
            }
            _ => Content::Inline(own.run),
        };
        let b = self.block(NONE, s, ctx.target, content);
        self.place(b, parent, sink);
    }

    /// Hazır kutuyu görüntüsüne göre akışa koyar.
    fn place(&mut self, b: Block, parent: &Rc<Style>, sink: &mut Sink) {
        if b.style.is_out_of_flow() {
            sink.run.push(Inl::Abs(b));
        } else if b.style.float != Float::None {
            sink.run.push(Inl::Float(b));
        } else if matches!(b.style.display, Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable) {
            sink.run.push(Inl::Atom(b));
        } else {
            self.push_block(sink, b, parent);
        }
    }

    fn text(&mut self, t: &str, s: &Rc<Style>, ctx: Ctx, sink: &mut Sink) {
        if t.is_empty() {
            return;
        }
        let tr = self.turkish;
        let up = |c: char, out: &mut String| if tr && c == 'i' { out.push('İ') } else { out.extend(c.to_uppercase()) };
        let text = match s.case {
            Case::None => t.to_string(),
            Case::Upper => {
                let mut o = String::new();
                t.chars().for_each(|c| up(c, &mut o));
                o
            }
            Case::Lower => t.chars().flat_map(|c| if tr && c == 'I' { 'ı' } else if c == 'İ' { 'i' } else { c }.to_lowercase()).collect(),
            Case::Title => {
                let mut o = String::new();
                let mut start = true;
                for c in t.chars() {
                    if start && c.is_alphabetic() { up(c, &mut o) } else { o.push(c) }
                    start = !(c.is_alphanumeric() || matches!(c, '\'' | '’'));
                }
                o
            }
        };
        sink.run.push(Inl::Text { style: s.clone(), text, deco: ctx.deco, target: ctx.target, node: self.at });
    }

    fn link(&mut self, href: &str) -> Option<Target> {
        let h = href.trim_start();
        if h.get(..11).is_some_and(|p| p.eq_ignore_ascii_case("javascript:")) {
            return None;
        }
        let u = self.i.base.join(href);
        self.links.push(u);
        Some(Target::Link(self.links.len() as u32 - 1))
    }

    fn node(&mut self, n: NodeId, style: &Rc<Style>, ctx: Ctx, parent: &Rc<Style>, sink: &mut Sink) {
        let doc = self.i.doc;
        if let Kind::Text(t) = &doc.nodes[n].kind {
            if self.style(doc.nodes[n].parent).is_some_and(|p| p.shut) {
                return;
            }
            return self.text(t, style, ctx, sink);
        }
        let Some(s) = self.style(n).filter(|s| s.display != Display::None) else { return };
        let tag = doc.tag(n);
        if tag == "br" {
            if s.clear != (false, false) {
                // <br clear=all>: yüzenlerin altına in
                let b = self.block(NONE, Rc::new(Style { display: Display::Block, ..(*s).clone() }), None, Content::Blocks(Vec::new()));
                return self.push_block(sink, b, parent);
            }
            return sink.run.push(Inl::Br { style: s });
        }
        if tag == "wbr" {
            return self.text("\u{200b}", &s, ctx, sink);
        }
        let ctx = self.context(n, tag, &s, ctx);
        if s.display == Display::Contents {
            return self.children(n, &s, ctx, parent, sink);
        }
        let replaced = matches!(tag, "img" | "svg" | "input" | "textarea" | "select" | "button" | "progress" | "meter" | "video" | "iframe" | "canvas" | "audio" | "object" | "embed" | "math");
        if s.display == Display::Inline && !replaced && s.float == Float::None && !s.is_out_of_flow() {
            sink.run.push(Inl::Open { style: s.clone(), node: n, target: ctx.target, first: true });
            sink.open.push((s.clone(), n, ctx.target));
            self.children(n, &s, ctx, parent, sink);
            sink.open.pop();
            sink.run.push(Inl::Close { style: s, last: true });
            return;
        }
        let b = self.element(n, s, ctx);
        if let Some(b) = b {
            self.place(b, parent, sink);
        } else if let Some(alt) = doc.attr(n, "alt").filter(|a| !blank(a)) {
            // Yüklenemeyen, boyutsuz resim: alternatif metni
            let s = self.style(n).unwrap();
            self.text(alt, &s, ctx, sink);
        }
    }

    /// Öğenin bağlantı/alan ve süs bağlamı
    fn context(&mut self, n: NodeId, tag: &str, s: &Style, ctx: Ctx) -> Ctx {
        let doc = self.i.doc;
        // Süsler satır içi bloklara ve akış dışına yayılmaz
        let base = if s.float != Float::None || s.is_out_of_flow() || matches!(s.display, Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineTable) { Deco::default() } else { ctx.deco };
        let mut c = Ctx { target: ctx.target, deco: self.deco(s, base) };
        match tag {
            "a" => {
                if let Some(h) = doc.attr(n, "href") {
                    c.target = self.link(h);
                }
            }
            "label" => {
                let id = match doc.attr(n, "for") {
                    Some(id) => self.i.fields.iter().position(|f| doc.attr(f.node, "id") == Some(id)),
                    None => self.i.fields.iter().position(|f| f.kind != FieldKind::Hidden && inside(doc, f.node, n)),
                };
                c.target = id.map(|i| Target::Field(i as u32)).or(c.target);
            }
            "summary" => {
                let p = doc.nodes[n].parent;
                if doc.tag(p) == "details" {
                    c.target = Some(Target::Toggle(p));
                }
            }
            _ => {}
        }
        c
    }

    fn natural(&self, n: NodeId) -> Option<(f32, f32)> {
        let d = |k| self.i.doc.attr(n, k).and_then(|v| super::num::parse(v.trim().trim_end_matches("px"))).filter(|v| *v > 0.0);
        Some((d("width")?, d("height")?))
    }

    /// Resim öğesinin adresi: geç yüklenenlerde gerçek adres başka özniteliktedir
    fn picture_source(&self, n: NodeId) -> Option<String> {
        let doc = self.i.doc;
        let useful = |s: &&str| !s.trim().is_empty() && !(s.starts_with("data:image/gif") || s.starts_with("data:image/svg") && s.len() < 400);
        let src = doc.attr(n, "src").filter(useful);
        let set = |v: &str| {
            // En küçük, 800 pikselden geniş aday; yoksa sonuncusu
            let mut best: Option<(f32, &str)> = None;
            for c in v.split(", ").flat_map(|c| c.split(",\n")) {
                let mut w = c.split_whitespace();
                let Some(u) = w.next() else { continue };
                let size = w.next().and_then(|d| super::num::parse(d.trim_end_matches([',', 'w', 'x'])).map(|v| if d.contains('x') { v * 800.0 } else { v })).unwrap_or(800.0);
                if best.is_none_or(|(b, _)| if b < 800.0 { size > b } else { size >= 800.0 && size < b }) {
                    best = Some((size, u.trim_end_matches(',')));
                }
            }
            best.map(|b| b.1.to_string())
        };
        src.map(String::from)
            .or_else(|| ["data-src", "data-original", "data-lazy-src", "data-lazy"].iter().find_map(|a| doc.attr(n, a)).filter(useful).map(String::from))
            .or_else(|| ["srcset", "data-srcset"].iter().find_map(|a| doc.attr(n, a)).and_then(set))
            .or_else(|| {
                let p = doc.nodes[n].parent;
                let known = |c: NodeId| doc.attr(c, "type").is_none_or(|t| matches!(t, "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/svg+xml"));
                (doc.tag(p) == "picture").then(|| doc.children(p).iter().find(|&&c| doc.tag(c) == "source" && known(c)).and_then(|&c| set(doc.attr(c, "srcset")?)))?
            })
            .or_else(|| doc.attr(n, "src").filter(|s| !s.trim().is_empty()).map(String::from))
    }

    fn image(&mut self, n: NodeId, s: Rc<Style>, ctx: Ctx, url: String) -> Option<Block> {
        if !self.pictures.contains(&url) {
            self.pictures.push(url.clone());
        }
        let attrs = self.natural(n);
        let (natural, loaded) = match (self.i.image)(&url) {
            Img::Size(w, h) => (Some((w, h)), true),
            Img::Loading => (attrs, false),
            Img::Failed if attrs.is_none() && s.width.is_auto() && s.height.is_auto() => return None,
            Img::Failed => (attrs, false),
        };
        Some(self.block(n, s, ctx.target, Content::Image { url, natural, loaded }))
    }

    /// Kendi kutusu olan öğe; None: yerine alternatif metin konur
    fn element(&mut self, n: NodeId, s: Rc<Style>, ctx: Ctx) -> Option<Block> {
        let doc = self.i.doc;
        let tag = doc.tag(n);
        if let Some(&f) = self.fields.get(&n) {
            return Some(self.field(n, f, s, ctx));
        }
        match tag {
            "img" => {
                let src = self.picture_source(n)?;
                let url = self.i.base.join(&src)?.to_string();
                return self.image(n, s, ctx, url);
            }
            "svg" => return self.image(n, s, ctx, svg_url(n)),
            "canvas" if doc.scripted => {
                let natural = Some(canvas_size(doc, n)).map(|(w, h)| (w as f32, h as f32));
                return Some(self.block(n, s, ctx.target, Content::Image { url: format!("canvas:{n}"), natural, loaded: true }));
            }
            "video" => {
                if let Some(u) = doc.attr(n, "poster").and_then(|p| self.i.base.join(p)) {
                    let src = doc.attr(n, "src").or_else(|| doc.children(n).iter().find_map(|&c| doc.attr(c, "src")));
                    let target = ctx.target.or_else(|| self.link(src?));
                    return self.image(n, s, Ctx { target, ..ctx }, u.to_string());
                }
            }
            "progress" | "meter" => {
                let v = |k: &str, d: f32| doc.attr(n, k).and_then(super::num::parse).unwrap_or(d);
                let (min, max) = (v("min", 0.0), v("max", 1.0));
                let f = if max > min { (v("value", 0.0) - min) / (max - min) } else { 0.0 };
                return Some(self.block(n, s, ctx.target, Content::Gauge(super::num::clamp(f, 0.0, 1.0))));
            }
            _ => {}
        }
        if matches!(tag, "iframe" | "video" | "audio" | "embed" | "object") && doc.children(n).iter().all(|&c| doc.tag(c) == "source" || doc.tag(c) == "track" || doc.tag(c).is_empty()) {
            // Oynatılamayan gömülü içerik: bağlantı olarak
            let src = doc.attr(n, "src").or_else(|| doc.attr(n, "data")).or_else(|| doc.children(n).iter().find_map(|&c| doc.attr(c, "src"))).filter(|s| !blank(s) && !s.starts_with("about:"));
            let mut sink = Sink::default();
            if let Some(src) = src {
                let label = match tag {
                    "video" => "▶ Video",
                    "audio" => dil!("♪ Ses", "♪ Audio"),
                    _ => dil!("Gömülü sayfa", "Embedded page"),
                };
                let host = self.i.base.join(src).map(|u| if u.host.is_empty() { u.file_name() } else { u.host.clone() }).unwrap_or_default();
                let ctx = Ctx { target: self.link(src), deco: Deco { under: Some(0xff00_00ee), ..Deco::default() } };
                let ls = Rc::new(Style { color: 0xff00_00ee, ..s.child() });
                self.text(&alloc::format!("{label}: {host}"), &ls, ctx, &mut sink);
            }
            return Some(self.block(n, s, ctx.target, Content::Inline(sink.run)));
        }
        let list = matches!(tag, "ol" | "ul" | "menu" | "dir");
        if list {
            let num = |k: &str| doc.attr(n, k).and_then(|v| v.trim().parse::<i64>().ok()).filter(|v| v.abs() < 1 << 40);
            let step = if tag == "ol" && doc.attr(n, "reversed").is_some() { -1 } else { 1 };
            let count = || doc.children(n).iter().filter(|&&c| doc.tag(c) == "li").count() as i64;
            self.lists.push((num("start").unwrap_or_else(|| if step < 0 { count() } else { 1 }), step));
        }
        let b = match style::blockify(s.display) {
            Display::Flex | Display::Grid => {
                let items = self.items(n, &s, ctx);
                let c = if style::blockify(s.display) == Display::Flex { Content::Flex(items) } else { Content::Grid(items) };
                self.block(n, s, ctx.target, c)
            }
            Display::Table => {
                let t = self.table(n, &s, ctx);
                self.block(n, s, ctx.target, Content::Table(Box::new(t)))
            }
            // Tablosu olmayan satır ve hücreler (table { display: block }) adsız bir tablo olur
            _ if doc.children(n).iter().any(|&c| self.i.styles.nodes[c].as_ref().is_some_and(|s| matches!(s.display, Display::Row | Display::RowGroup | Display::HeadGroup | Display::FootGroup | Display::Cell))) => {
                let ts = Rc::new(Style { display: Display::Table, ..s.child() });
                let t = self.table(n, &ts, ctx);
                let t = self.block(NONE, ts, None, Content::Table(Box::new(t)));
                self.block(n, s, ctx.target, Content::Blocks(alloc::vec![t]))
            }
            _ => {
                let mut sink = Sink::default();
                let mut marker = None;
                if s.display == Display::ListItem {
                    let m = self.marker(n, &s);
                    if s.marker_inside {
                        if let Some(m) = m {
                            self.text(&(m + "\u{a0}"), &s, ctx, &mut sink);
                        }
                    } else {
                        marker = m;
                    }
                }
                self.children(n, &s, ctx, &s, &mut sink);
                let c = self.finish(sink, &s);
                let mut b = self.block(n, s, ctx.target, c);
                b.marker = marker;
                b
            }
        };
        if list {
            self.lists.pop();
        }
        Some(b)
    }

    fn marker(&mut self, n: NodeId, s: &Style) -> Option<String> {
        let own = self.i.doc.attr(n, "value").and_then(|v| v.trim().parse::<i64>().ok()).filter(|v| v.abs() < 1 << 40);
        let i = match self.lists.last_mut() {
            Some((next, step)) if self.i.doc.tag(n) != "summary" => {
                let v = own.unwrap_or(*next);
                *next = v + *step;
                v
            }
            _ => 1,
        };
        Some(match s.marker {
            Marker::None => return None,
            Marker::Disc => "•".into(),
            Marker::Circle => "◦".into(),
            Marker::Square => "▪".into(),
            Marker::Open => "▾".into(),
            Marker::Closed => "▸".into(),
            Marker::Number(k) => super::layout::number(i, k) + ".",
            Marker::Zero => alloc::format!("{i:02}."),
        })
    }

    /// Esnek kutu ve ızgara öğeleri
    fn items(&mut self, n: NodeId, s: &Rc<Style>, ctx: Ctx) -> Vec<Block> {
        let mut out = Vec::new();
        self.items_into(n, s, ctx, &mut out);
        out
    }

    fn items_into(&mut self, n: NodeId, s: &Rc<Style>, ctx: Ctx, out: &mut Vec<Block>) {
        let doc = self.i.doc;
        let mut run = Sink::default();
        let gen_item = |me: &mut Self, after: bool, out: &mut Vec<Block>| {
            let mut sink = Sink::default();
            me.generated(n, after, ctx, s, &mut sink);
            if sink.run.is_empty() {
                out.append(&mut sink.blocks);
                return;
            }
            // Satır içi sözde öğe de tek bir öğe olur
            match sink.run.pop() {
                Some(Inl::Abs(b) | Inl::Atom(b) | Inl::Float(b)) => out.push(b),
                Some(Inl::Close { style, .. }) => {
                    sink.run.remove(0);
                    let b = me.block(NONE, Rc::new(Style { display: Display::Block, ..(*style).clone() }), ctx.target, Content::Inline(sink.run));
                    out.push(b);
                }
                _ => {}
            }
        };
        gen_item(self, false, out);
        for &c in doc.children(n) {
            if let Kind::Text(t) = &doc.nodes[c].kind {
                // Öğeler arası boşluk, korunan (pre) boşlukta bile öğe oluşturmaz
                if !(run.run.is_empty() && blank(t)) {
                    self.text(t, s, ctx, &mut run);
                }
                continue;
            }
            let Some(cs) = self.style(c).filter(|s| s.display != Display::None) else { continue };
            self.flush(&mut run, s, ctx.target);
            out.append(&mut run.blocks);
            if cs.display == Display::Contents {
                let cc = self.context(c, doc.tag(c), &cs, ctx);
                self.items_into(c, &cs, cc, out);
                continue;
            }
            let d = style::blockify(cs.display);
            let cs = if d != cs.display || cs.float != Float::None { Rc::new(Style { display: d, float: Float::None, ..(*cs).clone() }) } else { cs };
            if doc.tag(c) == "br" {
                continue;
            }
            let cc = self.context(c, doc.tag(c), &cs, ctx);
            match self.element(c, cs.clone(), cc) {
                Some(b) => out.push(b),
                None => {
                    let mut own = Sink::default();
                    self.text(doc.attr(c, "alt").unwrap_or(""), &cs, cc, &mut own);
                    if !own.run.is_empty() {
                        let b = self.anonymous(s, cc.target, own.run);
                        out.push(b);
                    }
                }
            }
        }
        self.flush(&mut run, s, ctx.target);
        out.append(&mut run.blocks);
        gen_item(self, true, out);
    }

    fn field(&mut self, n: NodeId, f: u32, s: Rc<Style>, ctx: Ctx) -> Block {
        let doc = self.i.doc;
        let fd = &self.i.fields[f as usize];
        let target = Some(Target::Field(f));
        let ctx = Ctx { target, ..ctx };
        if !matches!(fd.kind, FieldKind::Submit | FieldKind::Reset | FieldKind::Button) {
            return self.block(n, s, target, Content::Field);
        }
        if doc.tag(n) == "input" {
            if let Some(src) = doc.attr(n, "src").filter(|_| doc.attr(n, "type").is_some_and(|t| t.eq_ignore_ascii_case("image")))
                && let Some(u) = self.i.base.join(src)
                && let Some(b) = self.image(n, s.clone(), ctx, u.to_string())
            {
                return b;
            }
            let mut sink = Sink::default();
            self.text(&fd.placeholder, &s, ctx, &mut sink);
            let mut b = self.block(n, s, target, Content::Inline(sink.run));
            b.center = true;
            return b;
        }
        let content = match style::blockify(s.display) {
            Display::Flex => Content::Flex(self.items(n, &s, ctx)),
            Display::Grid => Content::Grid(self.items(n, &s, ctx)),
            _ => {
                let mut sink = Sink::default();
                self.children(n, &s, ctx, &s, &mut sink);
                self.finish(sink, &s)
            }
        };
        let mut b = self.block(n, s, target, content);
        b.center = true;
        b
    }

    // ───────────────────────────── Tablo ─────────────────────────────

    fn table(&mut self, n: NodeId, s: &Rc<Style>, ctx: Ctx) -> Table {
        let mut t = Table::default();
        let mut foot = Vec::new();
        let mut head = Vec::new();
        let mut body = Vec::new();
        self.columns(n, &mut t);
        self.table_children(n, s, ctx, &mut t, &mut head, &mut body, &mut foot);
        // Izgaraya yerleştir: rowspan'lı hücreler alttaki satırlarda yer kaplar
        let mut busy: Vec<usize> = Vec::new();
        head.append(&mut body);
        head.append(&mut foot);
        for (r, (row, cells)) in head.into_iter().enumerate() {
            let mut col = 0;
            for (block, rowspan, colspan) in cells {
                while busy.get(col).is_some_and(|b| *b > r) {
                    col += 1;
                }
                if col >= 1000 {
                    break;
                }
                let end = col + colspan;
                if busy.len() < end {
                    busy.resize(end, 0);
                }
                for b in &mut busy[col..end] {
                    *b = (*b).max(r + rowspan);
                }
                t.cells.push(Cell { block, row: r, col, rowspan, colspan });
                col = end;
            }
            t.rows.push(row);
        }
        let rows = t.rows.len();
        for c in &mut t.cells {
            c.rowspan = c.rowspan.min(rows - c.row);
        }
        t.cols = busy.len();
        t
    }

    fn columns(&mut self, n: NodeId, t: &mut Table) {
        let doc = self.i.doc;
        for &c in doc.children(n) {
            match doc.tag(c) {
                "colgroup" if doc.children(c).iter().any(|&k| doc.tag(k) == "col") => self.columns(c, t),
                "col" | "colgroup" => {
                    let span = doc.attr(c, "span").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 200);
                    let w = self.style(c).map(|s| s.width).unwrap_or(style::Len::AUTO);
                    if t.widths.len() < 1000 {
                        t.widths.extend(core::iter::repeat_n(w, span));
                    }
                }
                _ => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn table_children(&mut self, n: NodeId, s: &Rc<Style>, ctx: Ctx, t: &mut Table, head: &mut Vec<RowOf>, body: &mut Vec<RowOf>, foot: &mut Vec<RowOf>) {
        let doc = self.i.doc;
        let mut loose: Vec<NodeId> = Vec::new();
        for &c in doc.children(n) {
            let display = self.style(c).map(|s| s.display);
            match display {
                Some(Display::Row | Display::RowGroup | Display::HeadGroup | Display::FootGroup | Display::Caption) => {
                    self.loose_row(&mut loose, s, ctx, body);
                }
                Some(Display::None) => continue,
                None if !matches!(&doc.nodes[c].kind, Kind::Text(x) if !blank(x)) => continue,
                _ => {
                    loose.push(c);
                    continue;
                }
            }
            let cs = self.style(c).unwrap();
            let cc = self.context(c, doc.tag(c), &cs, ctx);
            match cs.display {
                Display::Row => {
                    let cells = self.cells(c, &cs, cc);
                    body.push((Row { style: cs, node: c, group: None }, cells));
                }
                Display::Caption => {
                    if let Some(b) = self.element(c, Rc::new(Style { display: Display::Block, ..(*cs).clone() }), cc) {
                        t.captions.push(b);
                    }
                }
                d => {
                    let to: &mut Vec<RowOf> = match d {
                        Display::HeadGroup => head,
                        Display::FootGroup => foot,
                        _ => body,
                    };
                    let mut loose = Vec::new();
                    for &r in doc.children(c) {
                        let rs = self.style(r);
                        match rs.filter(|s| s.display == Display::Row) {
                            Some(rs) => {
                                self.loose_row(&mut loose, &cs, cc, to);
                                let rc = self.context(r, doc.tag(r), &rs, cc);
                                let cells = self.cells(r, &rs, rc);
                                to.push((Row { style: rs, node: r, group: Some(cs.clone()) }, cells));
                            }
                            None if self.style(r).is_some_and(|s| s.display == Display::None) => {}
                            None if matches!(&doc.nodes[r].kind, Kind::Text(x) if blank(x)) => {}
                            None => loose.push(r),
                        }
                    }
                    self.loose_row(&mut loose, &cs, cc, to);
                }
            }
        }
        self.loose_row(&mut loose, s, ctx, body);
    }

    /// Satır dışında kalan içerik adsız bir satır olur.
    fn loose_row(&mut self, nodes: &mut Vec<NodeId>, s: &Rc<Style>, ctx: Ctx, to: &mut Vec<RowOf>) {
        if nodes.is_empty() {
            return;
        }
        let nodes = core::mem::take(nodes);
        let rs = Rc::new(Style { display: Display::Row, ..s.child() });
        let cells = self.cells_of(&nodes, &rs, ctx);
        to.push((Row { style: rs, node: NONE, group: None }, cells));
    }

    fn cells(&mut self, n: NodeId, s: &Rc<Style>, ctx: Ctx) -> Vec<(Block, usize, usize)> {
        self.cells_of(self.i.doc.children(n), s, ctx)
    }

    fn cells_of(&mut self, nodes: &[NodeId], s: &Rc<Style>, ctx: Ctx) -> Vec<(Block, usize, usize)> {
        let doc = self.i.doc;
        let mut out = Vec::new();
        let mut sink = Sink::default();
        for &c in nodes {
            let cs = self.style(c);
            match cs.filter(|s| s.display == Display::Cell) {
                Some(cs) => {
                    self.loose_cell(&mut sink, s, &mut out);
                    let span = |k: &str, max: usize| doc.attr(c, k).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, max);
                    let rowspan = if doc.attr(c, "rowspan").is_some_and(|v| v.trim() == "0") { 65534 } else { span("rowspan", 65534) };
                    let cc = self.context(c, doc.tag(c), &cs, ctx);
                    if let Some(b) = self.element(c, cs, cc) {
                        out.push((b, rowspan, span("colspan", 1000)));
                    }
                }
                None => self.node(c, s, ctx, s, &mut sink),
            }
        }
        self.loose_cell(&mut sink, s, &mut out);
        out
    }

    fn loose_cell(&mut self, sink: &mut Sink, s: &Rc<Style>, out: &mut Vec<(Block, usize, usize)>) {
        let sink = core::mem::take(sink);
        if sink.blocks.is_empty() && is_blank_run(&sink.run) {
            return;
        }
        let cs = Rc::new(Style { display: Display::Cell, ..s.child() });
        let c = self.finish(sink, &cs);
        let b = self.block(NONE, cs, None, c);
        out.push((b, 1, 1));
    }
}

type RowOf = (Row, Vec<(Block, usize, usize)>);

fn inside(doc: &Document, mut n: NodeId, of: NodeId) -> bool {
    while n != 0 {
        n = doc.nodes[n].parent;
        if n == of {
            return true;
        }
    }
    false
}

pub fn build(i: &Input) -> Tree {
    let mut b = Builder {
        i,
        next: 0,
        links: Vec::new(),
        pictures: Vec::new(),
        fields: i.fields.iter().enumerate().map(|(k, f)| (f.node, k as u32)).collect(),
        lists: Vec::new(),
        turkish: i.doc.lang().is_none_or(|l| l.to_ascii_lowercase().starts_with("tr")),
        at: 0,
    };
    let ctx = Ctx { target: None, deco: Deco::default() };
    let body = i.styles.nodes[0].clone().and_then(|s| b.element(0, s, ctx));
    let root = b.block(super::selector::HTML, i.styles.html.clone(), None, Content::Blocks(body.into_iter().collect()));
    Tree { root, blocks: b.next, links: b.links, pictures: b.pictures }
}
