//! Kutu ağacını piksel konumlarına yerleştirir: blok akışı ve kenar boşluğu
//! birleşmesi, satır kutuları, yüzen kutular, tablolar, esnek kutu, ızgara ve
//! konumlandırılmış öğeler.
//!
//! Her kutunun sonucu konumdan bağımsız bir [`Frag`]'dır (çocukların yeri
//! ebeveynin kenarlık kutusuna göredir); böylece esnek kutu ve tabloların
//! gereksindiği yinelenen ölçümler önbellekten karşılanır. Çizim listesi
//! [`super::paint`] modülünde üretilir.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell as Slot, RefCell};

use super::boxes::{Block, Content, Deco, Inl, Table, Target};
use super::css::Align;
use super::form::{Field, FieldKind};
use super::html::NodeId;
use super::num;
use super::style::{Display, Float, GridLine, Len, LenKind, LineHeight, Place, Position, Space, Style, Track, VAlign};

/// Yazı ölçüleri: çizen taraf sağlar
pub trait Metrics {
    /// Metnin genişliği (harf aralığı hariç)
    fn width(&self, s: &Style, text: &str) -> f32;
    /// (taban çizgisinin üstü, altı, satır boşluğu), piksel
    fn vertical(&self, s: &Style) -> (f32, f32, f32);
}

/// Bir satırdaki çizilecek parça; konumlar kutunun kenarlık kutusuna göre
pub enum Run {
    Text { x: f32, base: f32, w: f32, text: String, style: Rc<Style>, node: NodeId, deco: Deco, target: Option<Target>, /** Boşluk başına ek genişlik (iki yana yaslama) */ extra: f32 },
    /// Satır içi öğenin zemini ve kenarlığı
    Box { x: f32, y: f32, w: f32, h: f32, style: Rc<Style>, node: NodeId, target: Option<Target>, left: bool, right: bool },
    /// Liste imi; `x` sağ kenarıdır
    Marker { x: f32, base: f32, text: String, style: Rc<Style> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Flow,
    Float,
    /// Satırdaki kutu
    Atom,
    Positioned,
}

pub struct Kid<'a> {
    pub x: f32,
    pub y: f32,
    pub frag: Rc<Frag<'a>>,
    pub layer: Layer,
}

/// Akış dışı kutunun durağan konumu
#[derive(Clone, Copy)]
struct Pending<'a> {
    x: f32,
    y: f32,
    block: &'a Block,
}

#[derive(Clone, Copy, Default, Debug)]
struct Margin {
    pos: f32,
    neg: f32,
}

impl Margin {
    fn of(v: f32) -> Margin {
        Margin { pos: v.max(0.0), neg: v.min(0.0) }
    }
    fn join(self, o: Margin) -> Margin {
        Margin { pos: self.pos.max(o.pos), neg: self.neg.min(o.neg) }
    }
    fn sum(self) -> f32 {
        self.pos + self.neg
    }
}

pub struct Frag<'a> {
    pub w: f32,
    pub h: f32,
    pub block: &'a Block,
    /// Zemin ve kenarlık çizilsin mi (tablo sarmalayıcısında hayır)
    pub paint: bool,
    pub kids: Vec<Kid<'a>>,
    pub runs: Vec<Run>,
    /// İlk ve son satırın taban çizgisi
    pub first: Option<f32>,
    pub last: Option<f32>,
    /// Üst, sağ, alt, sol: kenarlık + iç boşluk
    pub pad: [f32; 4],
    /// Tablo satırlarının zeminleri: (y, yükseklik, x, genişlik, stil)
    pub bands: Vec<(f32, f32, f32, f32, Rc<Style>)>,
    pending: Vec<Pending<'a>>,
    bottom: Margin,
    /// Yüksekliği yok: üst ve alt kenar boşlukları birleşir
    through: bool,
}

/// Yüzen kutular; koordinatlar biçimlendirme bağlamının kökünde
#[derive(Default)]
struct Floats {
    /// (sol, üst, sağ, alt, solda mı)
    list: Vec<(f32, f32, f32, f32, bool)>,
}

impl Floats {
    /// `y`..`y+h` şeridinde yüzenlerden kalan aralık
    fn range(&self, y: f32, h: f32, lo: f32, hi: f32) -> (f32, f32) {
        let (mut l, mut r) = (lo, hi);
        for f in &self.list {
            if f.1 < y + h.max(0.01) && f.3 > y {
                if f.4 { l = l.max(f.2) } else { r = r.min(f.0) }
            }
        }
        (l, r)
    }

    /// `y`'den sonra bir yüzenin bittiği ilk yer
    fn next_edge(&self, y: f32) -> Option<f32> {
        self.list.iter().map(|f| f.3).filter(|b| *b > y + 0.01).reduce(f32::min)
    }

    fn below(&self, y: f32, (l, r): (bool, bool)) -> f32 {
        self.list.iter().filter(|f| if f.4 { l } else { r }).map(|f| f.3).fold(y, f32::max)
    }

    /// `w` genişliğinin sığdığı ilk yer
    fn fit(&self, mut y: f32, w: f32, h: f32, lo: f32, hi: f32) -> (f32, f32, f32) {
        loop {
            let (l, r) = self.range(y, h, lo, hi);
            if r - l >= w - 0.01 || (l, r) == (lo, hi) {
                return (y, l, r);
            }
            match self.next_edge(y) {
                Some(n) => y = n,
                None => return (y, l, r),
            }
        }
    }

    fn place(&mut self, left: bool, w: f32, h: f32, y: f32, lo: f32, hi: f32) -> (f32, f32) {
        // Sonra gelen yüzen öncekinden yukarıda olamaz
        let y = self.list.iter().map(|f| f.1).fold(y, f32::max);
        let (y, l, r) = self.fit(y, w, 0.0, lo, hi);
        let x = if left { l } else { r - w };
        if w > 0.0 && h > 0.0 {
            self.list.push((x, y, x + w, y + h, left));
        }
        (x, y)
    }

    fn bottom(&self) -> f32 {
        self.list.iter().map(|f| f.3).fold(0.0, f32::max)
    }
}

/// Kutunun ölçü isteği
#[derive(Clone, Copy)]
struct Ask {
    /// Kenarlık kutusu genişliği
    w: f32,
    /// Zorlanan kenarlık kutusu yüksekliği
    h: Option<f32>,
    /// Kapsayan kutu
    cw: f32,
    ch: Option<f32>,
}

struct Shared<'f> {
    floats: &'f mut Floats,
    /// Kutunun kenarlık kutusunun kökteki yeri
    x: f32,
    y: f32,
}

/// İçeriğin yerleşimi; konumlar içerik kutusuna göre
#[derive(Default)]
struct Body<'a> {
    h: f32,
    kids: Vec<Kid<'a>>,
    runs: Vec<Run>,
    first: Option<f32>,
    last: Option<f32>,
    pending: Vec<Pending<'a>>,
    bottom: Margin,
    empty: bool,
    bands: Vec<(f32, f32, f32, f32, Rc<Style>)>,
}

type Key = (usize, u32, u32, u32);

pub struct Flow<'a> {
    pub fonts: &'a dyn Metrics,
    pub fields: &'a [Field],
    pub viewport: (f32, f32),
    cache: RefCell<BTreeMap<Key, Rc<Frag<'a>>>>,
    intrinsic: Vec<Slot<Option<(f32, f32)>>>,
    depth: Slot<usize>,
}

fn is_table(b: &Block) -> bool {
    matches!(b.content, Content::Table(_))
}

/// Yeni blok biçimlendirme bağlamı kurar mı
fn is_root(b: &Block) -> bool {
    let s = &b.style;
    !matches!(b.content, Content::Blocks(_) | Content::Inline(_))
        || s.clip_x
        || s.float != Float::None
        || s.is_out_of_flow()
        || !matches!(s.display, Display::Block | Display::ListItem)
        || b.center
}

fn is_replaced(b: &Block) -> bool {
    matches!(b.content, Content::Image { .. } | Content::Field | Content::Gauge(_))
}

impl<'a> Flow<'a> {
    pub fn new(fonts: &'a dyn Metrics, fields: &'a [Field], viewport: (f32, f32), blocks: usize) -> Flow<'a> {
        Flow { fonts, fields, viewport, cache: RefCell::default(), intrinsic: (0..blocks).map(|_| Slot::new(None)).collect(), depth: Slot::new(0) }
    }

    /// Kökü görünüm alanına yerleştirir.
    pub fn run(&self, root: &'a Block) -> Rc<Frag<'a>> {
        let (w, h) = self.viewport;
        self.block(root, Ask { w, h: None, cw: w, ch: Some(h) }, None)
    }

    fn text_width(&self, s: &Style, t: &str) -> f32 {
        let w = self.fonts.width(s, t);
        if s.letter != 0.0 { w + s.letter * t.chars().count() as f32 } else { w }
    }

    fn line_height(&self, s: &Style) -> f32 {
        match s.line_height {
            LineHeight::Px(p) => p,
            LineHeight::Times(k) => k * s.font_size,
            LineHeight::Normal => {
                let (a, d, g) = self.fonts.vertical(s);
                a + d + g
            }
        }
    }

    /// Kenarlık + iç boşluk
    fn pad(&self, s: &Style, cw: f32) -> [f32; 4] {
        let e = s.edges();
        core::array::from_fn(|i| e[i] + s.padding[i].or0(cw).max(0.0))
    }

    // ───────────────────────────── Ölçüler ─────────────────────────────

    /// Genişlik özelliğini kenarlık kutusuna çevirir; auto → None
    fn outer(&self, b: &'a Block, l: Len, base: Option<f32>, pad: f32) -> Option<f32> {
        let v = match l.kind {
            LenKind::Fixed => l.get(base)?,
            LenKind::MinContent => return Some(self.sizes(b).0),
            LenKind::MaxContent => return Some(self.sizes(b).1),
            LenKind::FitContent => {
                let (min, max) = self.sizes(b);
                return Some(base.map_or(max, |a| max.min(a).max(min)));
            }
            LenKind::Auto => return None,
        };
        Some(if b.style.border_box && !is_table(b) { v.max(pad) } else { v.max(0.0) + pad })
    }

    fn clamp_w(&self, b: &'a Block, w: f32, base: Option<f32>, pad: f32) -> f32 {
        let hi = self.outer(b, b.style.max_w, base, pad).unwrap_or(f32::MAX);
        let lo = self.outer(b, b.style.min_w, base, pad).unwrap_or(pad);
        w.min(hi).max(lo)
    }

    /// Akıştaki kutunun genişliği. `fill`: auto ise bütün satırı kaplar.
    fn width(&self, b: &'a Block, cw: f32, avail: f32, fill: bool) -> f32 {
        let s = &b.style;
        let p = self.pad(s, cw);
        let pad = p[1] + p[3];
        if is_replaced(b) {
            return self.replaced(b, cw, None).0;
        }
        let w = self.outer(b, s.width, Some(cw), pad).unwrap_or_else(|| {
            let room = avail - s.margin[1].or0(cw) - s.margin[3].or0(cw);
            if fill && !is_table(b) {
                return room.max(pad);
            }
            if let (Some(r), Some(h)) = (s.aspect, s.height.get(None)) {
                return h * r;
            }
            let (min, max) = self.sizes(b);
            max.min(room).max(min)
        });
        let w = if is_table(b) { w.max(self.sizes(b).0) } else { w };
        self.clamp_w(b, w, Some(cw), pad)
    }

    /// Resim ve form alanlarının kenarlık kutusu boyutu
    fn replaced(&self, b: &'a Block, cw: f32, ch: Option<f32>) -> (f32, f32) {
        let s = &b.style;
        let p = self.pad(s, cw);
        let (ph, pv) = (p[1] + p[3], p[0] + p[2]);
        let (nat, ratio) = match &b.content {
            Content::Image { natural, .. } => (natural.unwrap_or((0.0, 0.0)), natural.filter(|n| n.0 > 0.0 && n.1 > 0.0).map(|n| n.0 / n.1)),
            Content::Field => (self.field_size(b), None),
            _ => ((160.0, 16.0), None),
        };
        let ratio = s.aspect.or(ratio);
        let inner = |v: Option<f32>, pad: f32| v.map(|v| if s.border_box { (v - pad).max(0.0) } else { v.max(0.0) });
        let kind = |l: Len, n: f32| if matches!(l.kind, LenKind::Auto | LenKind::Fixed) { None } else { Some(n) };
        let w = inner(s.width.get(Some(cw)), ph).or(kind(s.width, nat.0));
        let h = inner(s.height.get(ch), pv).or(kind(s.height, nat.1));
        let (min_w, max_w) = (inner(s.min_w.get(Some(cw)), ph).unwrap_or(0.0), inner(s.max_w.get(Some(cw)), ph).unwrap_or(f32::MAX));
        let (min_h, max_h) = (inner(s.min_h.get(ch), pv).unwrap_or(0.0), inner(s.max_h.get(ch), pv).unwrap_or(f32::MAX));
        let (mut rw, mut rh) = match (w, h) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => {
                let w = w.min(max_w).max(min_w);
                (w, ratio.map_or(nat.1, |r| w / r))
            }
            (None, Some(h)) => {
                let h = h.min(max_h).max(min_h);
                (ratio.map_or(nat.0, |r| h * r), h)
            }
            (None, None) => {
                // Oranı koruyarak sınırlara sığdır
                let (mut w, mut h) = nat;
                if let Some(r) = ratio {
                    if h <= 0.0 && w > 0.0 {
                        h = w / r;
                    }
                    if w > max_w {
                        (w, h) = (max_w, max_w / r);
                    }
                    if h > max_h {
                        (w, h) = (max_h * r, max_h);
                    }
                    if w < min_w {
                        (w, h) = (min_w, min_w / r);
                    }
                    if h < min_h {
                        (w, h) = (min_h * r, min_h);
                    }
                }
                (w, h)
            }
        };
        rw = rw.min(max_w).max(min_w);
        rh = rh.min(max_h).max(min_h);
        (rw + ph, rh + pv)
    }

    /// Form alanının içerik boyutu
    fn field_size(&self, b: &'a Block) -> (f32, f32) {
        let Some(Target::Field(i)) = b.target else { return (0.0, 0.0) };
        let f = &self.fields[i as usize];
        let s = &b.style;
        let line = self.line_height(s);
        let ch = self.text_width(s, "0");
        match f.kind {
            FieldKind::Checkbox | FieldKind::Radio => (13.0, 13.0),
            FieldKind::TextArea => (f.size as f32 * ch + 15.0, f.rows as f32 * line),
            FieldKind::Select { multiple } => {
                let w = f.choices.iter().map(|c| self.text_width(s, &c.label)).fold(10.0, f32::max);
                (w + 18.0, if multiple { line * 4.0 } else { line + 2.0 })
            }
            FieldKind::File => (240.0, line + 6.0),
            _ => (f.cols.map_or(20.0, |c| c as f32) * ch * 1.19, line),
        }
    }

    /// En dar ve en geniş (bölünmeden) kenarlık kutusu genişliği
    fn sizes(&self, b: &'a Block) -> (f32, f32) {
        if let Some(v) = self.intrinsic[b.id].get() {
            return v;
        }
        if self.depth.get() > 200 {
            return (0.0, 0.0);
        }
        self.depth.set(self.depth.get() + 1);
        let s = &b.style;
        let p = self.pad(s, 0.0);
        let pad = p[1] + p[3];
        let fixed = |l: Len| if l.kind == LenKind::Fixed { self.outer(b, l, None, pad) } else { None };
        let v = if is_replaced(b) {
            let w = self.replaced(b, 0.0, None).0;
            // Yüzde genişlikli resim daralabilir
            let max = if s.width.pct != 0.0 || s.max_w.pct != 0.0 {
                match &b.content {
                    Content::Image { natural: Some((w, _)), .. } => s.width.get(None).map_or(*w, |v| v.min(*w)) + pad,
                    Content::Field => self.field_size(b).0 + pad,
                    _ => w,
                }
            } else {
                w
            };
            (if max != w { pad } else { w }, max)
        } else if let Some(w) = fixed(s.width).filter(|_| !is_table(b)) {
            (w, w)
        } else {
            let (min, max) = self.content_sizes(b);
            let w = fixed(s.width).unwrap_or(0.0);
            ((min + pad).max(w), if w > 0.0 { w.max(min + pad) } else { max + pad })
        };
        let hi = fixed(s.max_w).unwrap_or(f32::MAX);
        let lo = fixed(s.min_w).unwrap_or(0.0);
        let v = (v.0.min(hi).max(lo), v.1.min(hi).max(lo));
        self.depth.set(self.depth.get() - 1);
        self.intrinsic[b.id].set(Some(v));
        v
    }

    /// Kenar boşluğu dahil ölçü
    fn outer_sizes(&self, b: &'a Block) -> (f32, f32) {
        let (min, max) = self.sizes(b);
        let m = b.style.margin[1].or0(0.0) + b.style.margin[3].or0(0.0);
        (min + m, max + m)
    }

    /// Izgara öğesi: kaydırılabilen ya da `min-width: 0` olan kutu sütununu
    /// içeriği kadar geniş tutmaz
    fn cell_sizes(&self, b: &'a Block) -> (f32, f32) {
        let v = self.outer_sizes(b);
        let s = &b.style;
        let free = if s.min_w.is_auto() { s.clip_x } else { s.min_w == Len::ZERO };
        if !free || !s.width.is_auto() {
            return v;
        }
        let p = self.pad(s, 0.0);
        (v.0.min(p[1] + p[3] + s.margin[1].or0(0.0) + s.margin[3].or0(0.0)), v.1)
    }

    fn content_sizes(&self, b: &'a Block) -> (f32, f32) {
        let s = &b.style;
        match &b.content {
            Content::Blocks(kids) => {
                let (mut min, mut max, mut row) = (0f32, 0f32, 0f32);
                for k in kids.iter().filter(|k| !k.style.is_out_of_flow()) {
                    let (a, b) = self.outer_sizes(k);
                    min = min.max(a);
                    if k.style.float != Float::None {
                        if k.style.clear != (false, false) {
                            row = 0.0;
                        }
                        row += b;
                        max = max.max(row);
                    } else {
                        // Yeni bağlam kuran blok yüzenlerin yanında durur
                        max = max.max(if is_root(k) { row + b } else { b });
                        row = 0.0;
                    }
                }
                (min, max)
            }
            Content::Inline(items) => self.inline_sizes(items),
            Content::Flex(kids) => {
                let kids = || kids.iter().filter(|k| !k.style.is_out_of_flow());
                let gap = s.gap.1.or0(0.0) * kids().count().saturating_sub(1) as f32;
                let col = s.flex_col;
                let (mut min, mut max) = (0f32, 0f32);
                for k in kids() {
                    let (mut a, mut b) = self.outer_sizes(k);
                    if !col && let Some(l) = k.style.basis.get(None).filter(|v| *v > 0.0 && k.style.basis.pct == 0.0) {
                        b = b.max(l);
                        a = a.min(b);
                    }
                    if !col && k.style.shrink == 0.0 && k.style.basis.get(None).is_none_or(|v| v > 0.0) {
                        a = b;
                    }
                    (min, max) = if col {
                        (min.max(a), max.max(b))
                    } else if s.wrap {
                        (min.max(a), max + b)
                    } else {
                        (min + a, max + b)
                    };
                }
                if col { (min, max) } else { (if s.wrap { min } else { min + gap }, max + gap) }
            }
            Content::Grid(kids) => {
                let g = self.grid_place(b, kids, None);
                let gap = s.gap.1.or0(0.0) * g.cols.len().saturating_sub(1) as f32;
                let col = |t: &Track, i: usize, max: bool| -> f32 {
                    // Alt sınırı uzunlukla verilen sütun içeriği kadar dar tutulmaz
                    if !max && let Track::Fr(l, _) | Track::MinMax(l, _) = t && let Some(v) = l.get(None).filter(|_| l.pct == 0.0) {
                        return v;
                    }
                    let own = g.items.iter().filter(|p| p.col == i && p.cols == 1).map(|p| self.cell_sizes(p.block)).fold(0.0, |a: f32, v| a.max(if max { v.1 } else { v.0 }));
                    match t {
                        Track::Size(l) if l.kind == LenKind::Fixed && l.pct == 0.0 => l.px,
                        Track::MinMax(l, h) => own.min(h.get(None).unwrap_or(f32::MAX)).max(l.get(None).unwrap_or(0.0)),
                        Track::Fr(l, _) => own.max(l.get(None).unwrap_or(0.0)),
                        _ => own,
                    }
                };
                let sum = |max| g.cols.iter().enumerate().map(|(i, t)| col(t, i, max)).sum::<f32>() + gap;
                let wide = |max| g.items.iter().filter(|p| p.cols > 1).map(|p| self.outer_sizes(p.block)).fold(0.0, |a: f32, v| a.max(if max { v.1 } else { v.0 }));
                (sum(false).max(wide(false)), sum(true).max(wide(true)))
            }
            Content::Table(t) => {
                let c = self.table_columns(b, t);
                let gap = self.table_gap(b).0 * (t.cols as f32 + if s.collapse { -1.0 } else { 1.0 }).max(0.0);
                let cap = t.captions.iter().map(|c| self.outer_sizes(c).0).fold(0.0, f32::max);
                let (min, max) = c.iter().fold((gap, gap), |a, c| (a.0 + c.min, a.1 + c.max.max(c.min)));
                (min.max(cap), max.max(cap))
            }
            _ => (0.0, 0.0),
        }
    }

    // ───────────────────────────── Blok ─────────────────────────────

    fn block(&self, b: &'a Block, ask: Ask, shared: Option<Shared>) -> Rc<Frag<'a>> {
        let own = is_root(b) || shared.is_none();
        let bits = |v: Option<f32>| v.map_or(u32::MAX, f32::to_bits);
        let key = (b.id, ask.w.to_bits(), bits(ask.h), bits(ask.ch));
        if own && let Some(f) = self.cache.borrow().get(&key) {
            return f.clone();
        }
        let f = Rc::new(self.build(b, ask, shared.filter(|_| !own)));
        if own {
            self.cache.borrow_mut().insert(key, f.clone());
        }
        f
    }

    /// İçerik kutusunun belirli yüksekliği (yüzdelerin tabanı)
    fn definite(&self, b: &'a Block, ask: &Ask, pad: f32) -> Option<f32> {
        if let Some(h) = ask.h {
            return Some((h - pad).max(0.0));
        }
        let s = &b.style;
        let own = |l: Len| l.get(ask.ch).map(|v| if s.border_box { v - pad } else { v }.max(0.0));
        let h = own(s.height).or_else(|| s.aspect.map(|r| (ask.w / r - pad).max(0.0)))?;
        Some(h.min(own(s.max_h).unwrap_or(f32::MAX)).max(own(s.min_h).unwrap_or(0.0)))
    }

    fn build(&self, b: &'a Block, ask: Ask, mut shared: Option<Shared>) -> Frag<'a> {
        let s = &b.style;
        let pad = self.pad(s, ask.cw);
        let (ph, pv) = (pad[1] + pad[3], pad[0] + pad[2]);
        let w = (ask.w - ph).max(0.0);
        let hdef = self.definite(b, &ask, pv);
        let root = shared.is_none();
        let mut local = Floats::default();
        let depth = self.depth.get();
        self.depth.set(depth + 1);
        let mut body = if depth > 220 {
            Body::default()
        } else if is_replaced(b) {
            let h = self.replaced(b, ask.cw, ask.ch).1 - pv;
            let base = matches!(b.content, Content::Field).then(|| self.field_baseline(b, ask.h.map_or(h, |x| x - pv)));
            Body { h, first: base, last: base, ..Body::default() }
        } else {
            match &b.content {
                Content::Blocks(kids) => {
                    let (fl, x, y) = match &mut shared {
                        Some(s) => (&mut *s.floats, s.x, s.y),
                        None => (&mut local, 0.0, 0.0),
                    };
                    let top = !root && pad[0] == 0.0;
                    let mut o = self.flow(kids, s, w, hdef, fl, x + pad[3], y + pad[0], top);
                    let open = !root && pad[2] == 0.0 && s.height.is_auto() && ask.h.is_none();
                    if !open {
                        // Son çocuğun alt boşluğu kutunun içinde kalır
                        o.h = (o.h + o.bottom.sum()).max(0.0);
                        o.bottom = Margin::default();
                    }
                    o
                }
                Content::Inline(items) => {
                    let (fl, x, y) = match &mut shared {
                        Some(s) => (&mut *s.floats, s.x, s.y),
                        None => (&mut local, 0.0, 0.0),
                    };
                    self.inline(items, s, w, hdef, fl, x + pad[3], y + pad[0])
                }
                Content::Flex(kids) => self.flex(b, kids, w, hdef, &ask, pv),
                Content::Grid(kids) => self.grid(b, kids, w, hdef),
                Content::Table(t) => self.table(b, t, w, hdef),
                _ => Body::default(),
            }
        };
        self.depth.set(depth);
        if root {
            // Biçimlendirme bağlamı yüzenlerini içine alır
            body.h = body.h.max(local.bottom() - pad[0]);
        }
        let natural = body.h;
        let mut h = match hdef {
            Some(d) => d,
            None => {
                let own = |l: Len| l.get(ask.ch).map(|v| if s.border_box { v - pv } else { v }.max(0.0));
                natural.min(own(s.max_h).unwrap_or(f32::MAX)).max(own(s.min_h).unwrap_or(0.0))
            }
        };
        if is_table(b) || s.display == Display::Cell {
            h = h.max(natural);
        }
        // Hücre ve düğme içeriğinin dikey hizası
        let dy = if h > natural {
            match s.valign {
                _ if b.center => (h - natural) / 2.0,
                VAlign::Middle if s.display == Display::Cell => (h - natural) / 2.0,
                VAlign::Bottom if s.display == Display::Cell => h - natural,
                _ => 0.0,
            }
        } else {
            0.0
        };
        let (dx, dy) = (pad[3], pad[0] + num::floor(dy));
        body.kids.iter_mut().for_each(|k| (k.x, k.y) = (k.x + dx, k.y + dy));
        body.pending.iter_mut().for_each(|p| (p.x, p.y) = (p.x + dx, p.y + dy));
        body.bands.iter_mut().for_each(|p| (p.0, p.2) = (p.0 + dy, p.2 + dx));
        for r in &mut body.runs {
            match r {
                Run::Text { x, base, .. } | Run::Marker { x, base, .. } => (*x, *base) = (*x + dx, *base + dy),
                Run::Box { x, y, .. } => (*x, *y) = (*x + dx, *y + dy),
            }
        }
        let first = body.first.map(|v| v + dy);
        if let Some(m) = &b.marker {
            let base = first.unwrap_or_else(|| pad[0] + self.fonts.vertical(s).0);
            body.runs.push(Run::Marker { x: 0.0, base, text: m.clone(), style: s.clone() });
            // Boş maddenin de bir satırı vardır
            if h == 0.0 {
                h = self.line_height(s);
            }
        }
        let through = !root && h == 0.0 && pv == 0.0 && body.empty;
        let mut bottom = body.bottom;
        if !root {
            bottom = bottom.join(Margin::of(s.margin[2].or0(ask.cw)));
        }
        let mut f = Frag { w: ask.w, h: h + pv, block: b, paint: true, kids: body.kids, runs: body.runs, first, last: body.last.map(|v| v + dy), pad, bands: body.bands, pending: body.pending, bottom, through };
        if let Content::Table(t) = &b.content
            && !t.captions.is_empty()
        {
            f = self.captions(b, t, f);
        }
        if s.is_positioned() || b.node == super::selector::HTML || s.shift != (Len::ZERO, Len::ZERO) {
            self.resolve(&mut f, b.node == super::selector::HTML);
        }
        f
    }

    fn field_baseline(&self, b: &Block, h: f32) -> f32 {
        let Some(Target::Field(i)) = b.target else { return h };
        match self.fields[i as usize].kind {
            FieldKind::Checkbox | FieldKind::Radio => h,
            FieldKind::TextArea => h + 2.0,
            _ => {
                let (a, d, _) = self.fonts.vertical(&b.style);
                (h - a - d) / 2.0 + a
            }
        }
    }

    /// İlk çocuklarla birleşmiş üst kenar boşluğu
    fn top_margin(&self, b: &'a Block, cw: f32, depth: usize) -> Margin {
        let s = &b.style;
        let m = Margin::of(s.margin[0].or0(cw));
        if is_root(b) || s.edges()[0] > 0.0 || s.padding[0].or0(cw) > 0.0 || depth > 60 {
            return m;
        }
        let Content::Blocks(kids) = &b.content else { return m };
        let mut m = m;
        for k in kids.iter().filter(|k| k.style.float == Float::None && !k.style.is_out_of_flow()) {
            if k.style.clear != (false, false) {
                break;
            }
            m = m.join(self.top_margin(k, cw, depth + 1));
            // İçi boş kutunun üstü ve altı da birleşir
            if !is_empty(k) {
                break;
            }
            m = m.join(Margin::of(k.style.margin[2].or0(cw)));
        }
        m
    }

    /// Blok akışı. `(ox, oy)`: içerik kutusunun yüzenler kökündeki yeri;
    /// `top`: ilk çocuğun üst boşluğu ebeveyne geçti.
    #[allow(clippy::too_many_arguments)]
    fn flow(&self, kids: &'a [Block], st: &Style, w: f32, ch: Option<f32>, floats: &mut Floats, ox: f32, oy: f32, top: bool) -> Body<'a> {
        let mut o = Body { empty: true, ..Body::default() };
        let (mut y, mut m, mut at_top) = (0f32, Margin::default(), top);
        for k in kids {
            let s = &k.style;
            if s.is_out_of_flow() {
                o.pending.push(Pending { x: 0.0, y: y + if at_top { 0.0 } else { m.sum() }, block: k });
                continue;
            }
            if s.float != Float::None {
                let from = y + if at_top { 0.0 } else { m.sum() };
                self.float(k, w, ch, floats, ox, oy, from, &mut o);
                continue;
            }
            let mt = self.top_margin(k, w, 0);
            let joined = m.join(mt);
            let mut ky = if at_top { y } else { y + joined.sum() };
            let mut cleared = false;
            if s.clear != (false, false) {
                let c = floats.below(oy + ky, s.clear) - oy;
                if c > ky {
                    ky = c;
                    cleared = true;
                }
            }
            let (ml, mr) = (s.margin[3].get(Some(w)), s.margin[1].get(Some(w)));
            let (mut x, mut bw);
            if is_root(k) || is_replaced(k) {
                // Yüzenlerle örtüşemez: yanına sığmıyorsa altına iner
                let need = {
                    let p = self.pad(s, w);
                    let spec = self.outer(k, s.width, Some(w), p[1] + p[3]);
                    if is_table(k) || is_replaced(k) { self.width(k, w, w, false) } else { self.clamp_w(k, spec.unwrap_or(0.0), Some(w), p[1] + p[3]).max(if spec.is_none() { self.sizes(k).0.min(w) } else { 0.0 }) }
                };
                let (fy, l, r) = floats.fit(oy + ky, need, 0.0, ox, ox + w);
                if (l, r) != (ox, ox + w) || fy != oy + ky {
                    ky = fy - oy;
                    let (dl, dr) = (l - ox, ox + w - r);
                    // Kenar boşluğu yüzenin altına girebilir
                    let (el, er) = (dl.max(ml.unwrap_or(0.0)), dr.max(mr.unwrap_or(0.0)));
                    bw = self.width(k, w, w, true);
                    if s.width.is_auto() && !is_replaced(k) {
                        bw = if is_table(k) { bw.min((w - el - er).max(self.sizes(k).0)) } else { self.clamp_w(k, (w - el - er).max(0.0), Some(w), 0.0) };
                    }
                    x = el + if ml.is_none() { ((w - el - er - bw) / if mr.is_none() { 2.0 } else { 1.0 }).max(0.0) } else { 0.0 };
                } else {
                    bw = self.width(k, w, w, true);
                    x = self.auto_x(ml, mr, w, bw, st);
                }
            } else {
                bw = self.width(k, w, w, true);
                x = self.auto_x(ml, mr, w, bw, st);
            }
            x = num::round(x * 64.0) / 64.0;
            bw = bw.max(0.0);
            let f = self.block(k, Ask { w: bw, h: None, cw: w, ch }, Some(Shared { floats, x: ox + x, y: oy + ky }));
            if f.through && !cleared {
                m = joined.join(f.bottom);
            } else {
                y = ky + f.h;
                m = f.bottom;
                at_top = false;
                o.empty = false;
            }
            if is_root(k) {
                m = Margin::of(s.margin[2].or0(w));
            }
            if o.first.is_none() {
                o.first = f.first.map(|b| b + ky);
            }
            o.last = f.last.map(|b| b + ky).or(o.last);
            self.put(&mut o, k, f, x, ky, w, ch, Layer::Flow);
        }
        o.h = y;
        o.bottom = m;
        o
    }

    fn auto_x(&self, ml: Option<f32>, mr: Option<f32>, w: f32, bw: f32, st: &Style) -> f32 {
        let room = w - bw;
        match (ml, mr) {
            (None, None) => (room / 2.0).max(0.0),
            (None, Some(r)) => (room - r).max(0.0),
            (Some(l), None) => l,
            (Some(l), Some(r)) if st.align_blocks => match st.align {
                Align::Center => l + ((room - l - r) / 2.0).max(0.0),
                Align::Right => (room - r).max(l),
                Align::Left => l,
            },
            (Some(l), Some(_)) => l,
        }
    }

    /// Kutuyu göreli konum ve dönüşüm kaymasıyla ekler.
    #[allow(clippy::too_many_arguments)]
    fn put(&self, o: &mut Body<'a>, b: &'a Block, frag: Rc<Frag<'a>>, x: f32, y: f32, cw: f32, ch: Option<f32>, layer: Layer) {
        let s = &b.style;
        let (mut dx, mut dy) = (s.shift.0.or0(frag.w), s.shift.1.or0(frag.h));
        if s.position == Position::Relative {
            dx += s.inset[3].get(Some(cw)).or_else(|| s.inset[1].get(Some(cw)).map(|v| -v)).unwrap_or(0.0);
            dy += s.inset[0].get(ch).or_else(|| s.inset[2].get(ch).map(|v| -v)).unwrap_or(0.0);
        }
        let layer = if s.is_positioned() || s.shift != (Len::ZERO, Len::ZERO) || s.z.is_some() && layer == Layer::Flow { Layer::Positioned } else { layer };
        let (x, y) = (x + dx, y + dy);
        o.pending.extend(frag.pending.iter().map(|p| Pending { x: p.x + x, y: p.y + y, block: p.block }));
        o.kids.push(Kid { x, y, frag, layer });
    }

    #[allow(clippy::too_many_arguments)]
    fn float(&self, k: &'a Block, w: f32, ch: Option<f32>, floats: &mut Floats, ox: f32, oy: f32, from: f32, o: &mut Body<'a>) {
        let s = &k.style;
        let m: [f32; 4] = core::array::from_fn(|i| s.margin[i].or0(w));
        let bw = self.width(k, w, w, false);
        let f = self.block(k, Ask { w: bw, h: None, cw: w, ch }, None);
        let y = floats.below(oy + from, s.clear);
        let (x, y) = floats.place(s.float == Float::Left, bw + m[1] + m[3], f.h + m[0] + m[2], y, ox, ox + w);
        self.put(o, k, f, x - ox + m[3], y - oy + m[0], w, ch, Layer::Float);
    }

    // ───────────────────────────── Konumlandırma ─────────────────────────────

    /// Bekleyen akış dışı kutuları bu kutunun iç boşluk alanına yerleştirir.
    fn resolve(&self, f: &mut Frag<'a>, root: bool) {
        let mut i = 0;
        let e = f.block.style.edges();
        while i < f.pending.len() {
            let p = f.pending[i];
            if p.block.style.position == Position::Fixed && !root {
                i += 1;
                continue;
            }
            f.pending.swap_remove(i);
            let (ax, ay, aw, ah) = if root { (0.0, 0.0, self.viewport.0, self.viewport.1) } else { (e[3], e[0], f.w - e[1] - e[3], f.h - e[0] - e[2]) };
            let k = self.absolute(p.block, aw, ah, p.x - ax, p.y - ay);
            let (x, y) = (k.x + ax, k.y + ay);
            f.pending.extend(k.frag.pending.iter().map(|q| Pending { x: q.x + x, y: q.y + y, block: q.block }));
            f.kids.push(Kid { x, y, ..k });
        }
    }

    fn absolute(&self, b: &'a Block, cw: f32, ch: f32, sx: f32, sy: f32) -> Kid<'a> {
        let s = &b.style;
        let pos = |i: usize, base: f32| s.inset[i].get(Some(base));
        let (t, r, bt, l) = (pos(0, ch), pos(1, cw), pos(2, ch), pos(3, cw));
        let m = |i: usize| s.margin[i].get(Some(cw));
        let (ml, mr) = (m(3).unwrap_or(0.0), m(1).unwrap_or(0.0));
        let (mt, mb) = (m(0).unwrap_or(0.0), m(2).unwrap_or(0.0));
        let pad = self.pad(s, cw);
        let ph = pad[1] + pad[3];
        let auto = s.width.is_auto() && !is_replaced(b);
        let w = match (l, r) {
            (Some(l), Some(r)) if auto && !is_table(b) => self.clamp_w(b, (cw - l - r - ml - mr).max(0.0), Some(cw), ph),
            _ => {
                let room = cw - l.or(r).unwrap_or(if r.is_none() { sx.max(0.0) } else { 0.0 });
                self.width(b, cw, room, false)
            }
        };
        let forced = match (t, bt) {
            (Some(t), Some(x)) if s.height.is_auto() && s.aspect.is_none() && !is_replaced(b) => Some({
                let v = (ch - t - x - mt - mb).max(0.0);
                let own = |l: Len| l.get(Some(ch)).map(|v| if s.border_box { v } else { v + pad[0] + pad[2] });
                v.min(own(s.max_h).unwrap_or(f32::MAX)).max(own(s.min_h).unwrap_or(0.0))
            }),
            _ => None,
        };
        let f = self.block(b, Ask { w, h: forced, cw, ch: Some(ch) }, None);
        let x = match (l, r) {
            (Some(l), Some(r)) => {
                let room = cw - l - r - w;
                l + match (m(3), m(1)) {
                    (None, None) => (room / 2.0).max(0.0),
                    (None, Some(mr)) => room - mr,
                    (Some(ml), _) => ml,
                }
            }
            (Some(l), None) => l + ml,
            (None, Some(r)) => cw - r - w - mr,
            (None, None) => sx + ml,
        };
        let y = match (t, bt) {
            (Some(t), Some(x)) => {
                let room = ch - t - x - f.h;
                t + match (m(0), m(2)) {
                    (None, None) => (room / 2.0).max(0.0),
                    (None, Some(mb)) => room - mb,
                    (Some(mt), _) => mt,
                }
            }
            (Some(t), None) => t + mt,
            (None, Some(x)) => ch - x - f.h - mb,
            (None, None) => sy + mt,
        };
        Kid { x: x + s.shift.0.or0(f.w), y: y + s.shift.1.or0(f.h), frag: f, layer: Layer::Positioned }
    }

    // ───────────────────────────── Esnek kutu ─────────────────────────────

    fn flex(&self, b: &'a Block, kids: &'a [Block], w: f32, hdef: Option<f32>, ask: &Ask, pv: f32) -> Body<'a> {
        let s = &b.style;
        let mut o = Body::default();
        let mut items: Vec<Item<'a>> = Vec::new();
        for k in kids {
            if k.style.is_out_of_flow() {
                continue;
            }
            items.push(Item { block: k, main: 0.0, base: 0.0, min: 0.0, max: f32::MAX, cross: 0.0, m: core::array::from_fn(|i| k.style.margin[i].or0(w)), auto: core::array::from_fn(|i| k.style.margin[i].is_auto()), frozen: false });
        }
        items.sort_by_key(|i| i.block.style.order);
        let align = |k: &Block| match k.style.align_self {
            Place::Auto => s.align_items,
            p => p,
        };
        let stretches = |k: &Block| matches!(align(k), Place::Normal | Place::Stretch);
        let col = s.flex_col;
        let (gap_row, gap_col) = (s.gap.0.get(hdef).unwrap_or(0.0), s.gap.1.or0(w));
        let gap = if col { gap_row } else { gap_col };

        if !col {
            for i in &mut items {
                let k = i.block;
                let ks = &k.style;
                let p = self.pad(ks, w);
                let ph = p[1] + p[3];
                let spec = if ks.basis.is_auto() { ks.width } else { ks.basis };
                i.base = if is_replaced(k) && spec.is_auto() {
                    self.replaced(k, w, hdef).0
                } else {
                    self.outer(k, spec, Some(w), ph).unwrap_or_else(|| match (ks.aspect, ks.height.get(hdef)) {
                        (Some(r), Some(h)) => h * r,
                        _ => self.sizes(k).1,
                    })
                };
                i.max = self.outer(k, ks.max_w, Some(w), ph).unwrap_or(f32::MAX);
                i.min = self.outer(k, ks.min_w, Some(w), ph).unwrap_or_else(|| {
                    // İçeriğinden küçülmez; kırpılan kutular küçülebilir
                    if ks.clip_x {
                        return ph;
                    }
                    let min = self.sizes(k).0;
                    self.outer(k, ks.width, Some(w), ph).map_or(min, |v| min.min(v))
                }).min(i.max);
            }
            let lines = split_lines(&items, w, gap, s.wrap);
            let single = lines.len() <= 1;
            let mut y = 0.0;
            let mut placed: Vec<(usize, usize, f32, f32)> = Vec::new();
            for (from, to) in lines {
                let line = &mut items[from..to];
                resolve_flex(line, w - gap * (line.len() as f32 - 1.0), false);
                let mut above = 0f32;
                let mut below = 0f32;
                let mut cross = 0f32;
                for i in line.iter_mut() {
                    let f = self.block(i.block, Ask { w: i.main, h: None, cw: w, ch: hdef }, None);
                    i.cross = f.h;
                    if align(i.block) == Place::Baseline {
                        let bl = f.first.unwrap_or(f.h) + i.m[0];
                        above = above.max(bl);
                        below = below.max(f.h + i.m[0] + i.m[2] - bl);
                    } else {
                        cross = cross.max(f.h + i.m[0] + i.m[2]);
                    }
                }
                cross = cross.max(above + below);
                if single {
                    if let Some(h) = hdef {
                        cross = h;
                    } else {
                        let own = |l: Len| l.get(ask.ch).map(|v| if s.border_box { v - pv } else { v }.max(0.0));
                        cross = cross.min(own(s.max_h).unwrap_or(f32::MAX)).max(own(s.min_h).unwrap_or(0.0));
                    }
                }
                placed.push((from, to, y, cross));
                y += cross + gap_row;
            }
            let total = (y - gap_row).max(0.0);
            // Satırların kaba dağılımı
            let free = hdef.map_or(0.0, |h| h - total);
            let n = placed.len() as f32;
            let (mut lead, mut between, mut grow) = (0.0, 0.0, 0.0);
            if !single && free > 0.0 {
                match s.align_content {
                    Place::Normal | Place::Stretch => grow = free / n,
                    p => (lead, between) = distribute(p, free, placed.len()),
                }
            }
            let count = placed.len();
            for (li, (from, to, y, cross)) in placed.into_iter().enumerate() {
                let y = if s.wrap_reverse { total - y - cross } else { y } + lead + (between + grow) * li as f32;
                let cross = cross + grow;
                let line = &items[from..to];
                let used: f32 = line.iter().map(|i| i.main + i.m[1] + i.m[3]).sum::<f32>() + gap * (line.len() as f32 - 1.0);
                let free = w - used;
                let autos = line.iter().map(|i| i.auto[1] as usize + i.auto[3] as usize).sum::<usize>();
                let share = if autos > 0 && free > 0.0 { free / autos as f32 } else { 0.0 };
                let (mut x, step) = if autos > 0 { (0.0, 0.0) } else { distribute(s.justify_content, free, line.len()) };
                let above = line.iter().filter(|i| align(i.block) == Place::Baseline).map(|i| i.m[0] + self.block(i.block, Ask { w: i.main, h: None, cw: w, ch: hdef }, None).first.unwrap_or(i.cross)).fold(0.0, f32::max);
                for i in line {
                    let k = i.block;
                    let ks = &k.style;
                    let fill = stretches(k) && ks.height.is_auto() && !i.auto[0] && !i.auto[2] && !(is_replaced(k) && ks.aspect.is_some());
                    let h = fill.then(|| {
                        let p = self.pad(ks, w);
                        let own = |l: Len| l.get(hdef).map(|v| if ks.border_box { v } else { v + p[0] + p[2] });
                        (cross - i.m[0] - i.m[2]).min(own(ks.max_h).unwrap_or(f32::MAX)).max(own(ks.min_h).unwrap_or(0.0)).max(0.0)
                    });
                    let f = self.block(k, Ask { w: i.main, h, cw: w, ch: hdef }, None);
                    x += i.m[3] + if i.auto[3] { share } else { 0.0 };
                    let room = cross - f.h - i.m[0] - i.m[2];
                    let dy = match (i.auto[0], i.auto[2]) {
                        (true, true) => room.max(0.0) / 2.0,
                        (true, false) => room,
                        (false, true) => 0.0,
                        _ => match align(k) {
                            Place::Center => room / 2.0,
                            Place::End => room,
                            Place::Baseline => above - i.m[0] - f.first.unwrap_or(f.h),
                            _ => 0.0,
                        },
                    };
                    let (fx, fw) = if s.reverse { (w - x - i.main, i.main) } else { (x, i.main) };
                    x += fw + i.m[1] + if i.auto[1] { share } else { 0.0 } + gap + step;
                    let fy = y + i.m[0] + dy;
                    if o.first.is_none() {
                        o.first = f.first.map(|b| b + fy);
                    }
                    if li + 1 == count && o.last.is_none() {
                        o.last = f.first.map(|b| b + fy);
                    }
                    self.put(&mut o, k, f, fx, fy, w, hdef, Layer::Flow);
                }
            }
            o.h = total;
        } else {
            let mut used = 0.0;
            let widths: Vec<f32> = items
                .iter()
                .map(|i| {
                    let fill = stretches(i.block) && !i.auto[1] && !i.auto[3];
                    self.width(i.block, w, w, fill)
                })
                .collect();
            let natural: Vec<Rc<Frag>> = items.iter().zip(&widths).map(|(i, bw)| self.block(i.block, Ask { w: *bw, h: None, cw: w, ch: hdef }, None)).collect();
            for (i, f) in items.iter_mut().zip(&natural) {
                let ks = &i.block.style;
                let p = self.pad(ks, w);
                let pv = p[0] + p[2];
                let own = |l: Len| l.get(hdef).map(|v| if ks.border_box { v.max(pv) } else { v + pv });
                i.base = if ks.basis.is_auto() { f.h } else { own(ks.basis).unwrap_or(f.h) };
                i.max = own(ks.max_h).unwrap_or(f32::MAX);
                // Kırpılmayan içerik kutusunun altına taşmasın
                i.min = own(ks.min_h).unwrap_or(if ks.clip_y { pv } else { own(ks.height).map_or(f.h, |h| h.min(f.h)) }).min(i.max);
                used += i.base.max(i.min).min(i.max) + i.m[0] + i.m[2];
            }
            let gaps = gap * (items.len() as f32 - 1.0).max(0.0);
            let own = |l: Len| l.get(ask.ch).map(|v| if s.border_box { v - pv } else { v }.max(0.0));
            let main = hdef.unwrap_or_else(|| (used + gaps).min(own(s.max_h).unwrap_or(f32::MAX)).max(own(s.min_h).unwrap_or(0.0)));
            resolve_flex(&mut items, main - gaps, true);
            let used: f32 = items.iter().map(|i| i.main + i.m[0] + i.m[2]).sum::<f32>() + gaps;
            let free = main - used;
            let autos = items.iter().map(|i| i.auto[0] as usize + i.auto[2] as usize).sum::<usize>();
            let share = if autos > 0 && free > 0.0 { free / autos as f32 } else { 0.0 };
            let (mut y, step) = if autos > 0 { (0.0, 0.0) } else { distribute(s.justify_content, free, items.len()) };
            for ((i, bw), nat) in items.iter().zip(widths).zip(natural) {
                let k = i.block;
                let f = if num::round(i.main * 8.0) == num::round(nat.h * 8.0) { nat } else { self.block(k, Ask { w: bw, h: Some(i.main), cw: w, ch: hdef }, None) };
                y += i.m[0] + if i.auto[0] { share } else { 0.0 };
                let room = w - bw - i.m[1] - i.m[3];
                let dx = match (i.auto[3], i.auto[1]) {
                    (true, true) => room.max(0.0) / 2.0,
                    (true, false) => room,
                    (false, true) => 0.0,
                    _ => match align(k) {
                        Place::Center => room / 2.0,
                        Place::End => room,
                        _ => 0.0,
                    },
                };
                let fy = if s.reverse { main - y - i.main } else { y };
                y += i.main + i.m[2] + if i.auto[2] { share } else { 0.0 } + gap + step;
                if o.first.is_none() {
                    o.first = f.first.map(|b| b + fy);
                }
                o.last = f.last.map(|b| b + fy).or(o.last);
                self.put(&mut o, k, f, i.m[3] + dx, fy, w, hdef, Layer::Flow);
            }
            o.h = main.max(if hdef.is_none() { used } else { 0.0 });
        }
        // Akış dışı çocukların durağan yeri hizalamaya uyar
        for k in kids.iter().filter(|k| k.style.is_out_of_flow()) {
            let center = |p: Place| p == Place::Center;
            let (cx, cy) = if col { (center(align(k)), center(s.justify_content)) } else { (center(s.justify_content), center(align(k))) };
            let end = !col && s.justify_content == Place::End;
            let (kw, kh) = if cx || cy || end {
                let kw = self.width(k, w, w, false);
                (kw, self.block(k, Ask { w: kw, h: None, cw: w, ch: hdef }, None).h)
            } else {
                (0.0, 0.0)
            };
            let h = hdef.unwrap_or(o.h);
            o.pending.push(Pending { x: if cx { (w - kw) / 2.0 } else if end { w - kw } else { 0.0 }, y: if cy { (h - kh) / 2.0 } else { 0.0 }, block: k });
        }
        o
    }

    // ───────────────────────────── Izgara ─────────────────────────────

    /// Öğeleri ızgara hücrelerine dağıtır. `w`: auto-fill için genişlik
    fn grid_place(&self, b: &Block, kids: &'a [Block], w: Option<f32>) -> Placement<'a> {
        let s = &b.style;
        let g = &s.grid;
        let mut cols = g.cols.list.clone();
        let mut names = g.cols.names.clone();
        let mut fit = None;
        if let Some((at, list, collapse)) = &g.cols.auto {
            let gap = s.gap.1.or0(w.unwrap_or(0.0));
            let size = |t: &Track| match t {
                Track::Size(l) => l.get(w).unwrap_or(0.0),
                Track::MinMax(lo, hi) => lo.get(w).or(hi.get(w)).unwrap_or(0.0),
                Track::Fr(lo, _) => lo.get(w).unwrap_or(0.0),
            };
            let unit: f32 = list.iter().map(|t| size(t).max(1.0) + gap).sum();
            let fixed: f32 = cols.iter().map(|t| size(t) + gap).sum();
            let n = w.map_or(1, |w| num::clamp(num::floor((w + gap - fixed) / unit + 0.001), 1.0, 500.0) as usize);
            for i in 0..n {
                for (j, t) in list.iter().enumerate() {
                    cols.insert(at + i * list.len() + j, *t);
                }
            }
            names.iter_mut().filter(|x| x.1 > *at).for_each(|x| x.1 += n * list.len());
            if *collapse {
                fit = Some((*at, at + n * list.len()));
            }
        }
        for r in &g.areas {
            while cols.len() < r.len() {
                cols.push(g.auto_cols.first().copied().unwrap_or(Track::Size(Len::AUTO)));
            }
        }
        let mut rows = g.rows.list.clone();
        while rows.len() < g.areas.len() {
            rows.push(g.auto_rows.first().copied().unwrap_or(Track::Size(Len::AUTO)));
        }
        let area = |name: &str, col: bool, end: bool| -> Option<i32> {
            let (mut lo, mut hi) = (usize::MAX, 0);
            for (r, row) in g.areas.iter().enumerate() {
                for (c, n) in row.iter().enumerate() {
                    if n == name {
                        let i = if col { c } else { r };
                        lo = lo.min(i);
                        hi = hi.max(i + 1);
                    }
                }
            }
            (hi > 0).then_some(if end { hi } else { lo } as i32)
        };
        // Çizgi → 0'dan çizgi numarası; Err: aralık (span)
        let line = |l: &GridLine, col: bool, end: bool| -> Result<Option<i32>, usize> {
            let (n, names) = if col { (cols.len(), &names) } else { (rows.len(), &g.rows.names) };
            match l {
                GridLine::Auto => Ok(None),
                GridLine::Line(v) if *v > 0 => Ok(Some(v - 1)),
                GridLine::Line(v) if *v < 0 => Ok(Some((n as i32 + 1 + v).max(0))),
                GridLine::Line(_) => Ok(None),
                GridLine::Span(n) => Err(*n),
                GridLine::Name(name) => {
                    let base = name.strip_suffix("-start").map(|b| (b, false)).or(name.strip_suffix("-end").map(|b| (b, true)));
                    Ok(names.iter().find(|x| x.0 == *name).map(|x| x.1 as i32).or_else(|| area(name, col, end)).or_else(|| base.and_then(|(b, e)| area(b, col, e))))
                }
            }
        };
        let resolve = |a: &GridLine, b: &GridLine, col: bool| -> (Option<usize>, usize) {
            match (line(a, col, false), line(b, col, true)) {
                (Ok(Some(x)), Ok(Some(y))) if x != y => (Some(x.min(y).max(0) as usize), x.abs_diff(y) as usize),
                (Ok(Some(x)), Err(n)) => (Some(x.max(0) as usize), n),
                (Ok(Some(x)), _) => (Some(x.max(0) as usize), 1),
                (Err(n), Ok(Some(y))) => (Some((y - n as i32).max(0) as usize), n),
                (Ok(None), Ok(Some(y))) => (Some((y - 1).max(0) as usize), 1),
                (Err(n), _) | (_, Err(n)) => (None, n),
                _ => (None, 1),
            }
        };
        let mut order: Vec<&'a Block> = kids.iter().filter(|k| !k.style.is_out_of_flow()).collect();
        order.sort_by_key(|k| k.style.order);
        let by_col = g.flow_col;
        let mut items: Vec<Placed<'a>> = Vec::new();
        let mut busy: Vec<Vec<bool>> = Vec::new(); // [ikincil][birincil]
        let wanted: Vec<_> = order.iter().map(|k| (resolve(&k.style.area[1], &k.style.area[3], true), resolve(&k.style.area[0], &k.style.area[2], false))).collect();
        // Birincil eksendeki iz sayısı (satır akışında sütunlar)
        let mut n = if by_col { rows.len() } else { cols.len() }.max(1);
        for ((c, cn), (r, rn)) in &wanted {
            n = n.max(if by_col { r.unwrap_or(0) + rn } else { c.unwrap_or(0) + cn });
        }
        let free = |busy: &Vec<Vec<bool>>, a: usize, an: usize, b: usize, bn: usize| (b..b + bn).all(|y| busy.get(y).is_none_or(|r| r[a..a + an].iter().all(|v| !v)));
        let mark = |busy: &mut Vec<Vec<bool>>, a: usize, an: usize, b: usize, bn: usize| {
            while busy.len() < b + bn {
                busy.push(alloc::vec![false; n]);
            }
            busy[b..b + bn].iter_mut().for_each(|r| r[a..a + an].fill(true));
        };
        let limit = 20_000usize;
        let mut spots: Vec<Option<(usize, usize)>> = alloc::vec![None; order.len()];
        // Önce yeri tümüyle belli olanlar, sonra ikincil ekseni belli olanlar, sonra ötekiler
        for pass in 0..3 {
            let (mut ca, mut cb) = (0usize, 0usize);
            for (i, (c, r)) in wanted.iter().enumerate() {
                let ((a, an), (bb, bn)) = if by_col { (*r, *c) } else { (*c, *r) };
                let an = an.min(n);
                let kind = match (a, bb) {
                    (Some(_), Some(_)) => 0,
                    (None, Some(_)) => 1,
                    _ => 2,
                };
                if kind != pass || spots[i].is_some() {
                    continue;
                }
                let spot = match (a, bb) {
                    (Some(a), Some(b)) => (a.min(n - an), b.min(limit)),
                    (None, Some(b)) => ((0..=n - an).find(|&a| free(&busy, a, an, b, bn)).unwrap_or(0), b.min(limit)),
                    (Some(a), None) => {
                        let a = a.min(n - an);
                        if a < ca {
                            cb += 1;
                        }
                        while !free(&busy, a, an, cb, bn) {
                            cb += 1;
                        }
                        ca = a + an;
                        (a, cb)
                    }
                    (None, None) => {
                        loop {
                            if ca + an > n {
                                ca = 0;
                                cb += 1;
                            }
                            if free(&busy, ca, an, cb, bn) {
                                break;
                            }
                            ca += 1;
                        }
                        let s = (ca, cb);
                        ca += an;
                        s
                    }
                };
                mark(&mut busy, spot.0, an, spot.1, bn);
                spots[i] = Some(spot);
            }
        }
        for (i, k) in order.iter().enumerate() {
            let ((_, cn), (_, rn)) = wanted[i];
            let (a, b) = spots[i].unwrap_or((0, 0));
            let (col, row, cols, rows) = if by_col { (b, a, cn, rn.min(n)) } else { (a, b, cn.min(n), rn) };
            items.push(Placed { block: k, col, row, cols, rows });
        }
        let (nc, nr) = items.iter().fold((cols.len(), rows.len()), |a, p| (a.0.max(p.col + p.cols), a.1.max(p.row + p.rows)));
        let extra = |list: &mut Vec<Track>, auto: &[Track], n: usize| {
            let from = list.len();
            for i in from..n {
                list.push(if auto.is_empty() { Track::Size(Len::AUTO) } else { auto[(i - from) % auto.len()] });
            }
        };
        extra(&mut cols, &g.auto_cols, nc);
        extra(&mut rows, &g.auto_rows, nr);
        // auto-fit: boş izler daralır
        let hollow = fit.map(|(a, b)| (a..b).filter(|c| !items.iter().any(|p| (p.col..p.col + p.cols).contains(c))).collect()).unwrap_or_default();
        Placement { cols, rows, items, hollow }
    }

    /// İz boyutları. `own(i, en geniş mi)`: tek izlik öğelerin katkısı
    #[allow(clippy::type_complexity)]
    fn tracks(&self, list: &[Track], room: Option<f32>, gap: f32, stretch: bool, spans: &[(usize, usize, f32, f32)], hollow: &[usize]) -> Vec<f32> {
        let n = list.len();
        let mut base = alloc::vec![0f32; n];
        let mut limit = alloc::vec![0f32; n];
        for (i, t) in list.iter().enumerate() {
            if hollow.contains(&i) {
                continue;
            }
            let one = |max: bool| spans.iter().filter(|s| s.0 == i && s.1 == 1).map(|s| if max { s.3 } else { s.2 }).fold(0.0, f32::max);
            let size = |l: Len, max: bool| -> f32 {
                match l.kind {
                    LenKind::Fixed => l.get(room).unwrap_or_else(|| one(max)),
                    LenKind::MinContent => one(false),
                    LenKind::MaxContent => one(true),
                    _ => one(max),
                }
            };
            (base[i], limit[i]) = match t {
                Track::Size(l) => {
                    let lo = if l.is_auto() || l.kind == LenKind::FitContent { one(false) } else { size(*l, true) };
                    (lo, size(*l, true).max(lo))
                }
                Track::MinMax(lo, hi) => {
                    let a = size(*lo, false);
                    (a, size(*hi, true).max(a))
                }
                Track::Fr(lo, _) => {
                    let a = size(*lo, false);
                    (a, a)
                }
            };
        }
        // Birden çok ize yayılan öğelerin eksiği esnek/auto izlere dağıtılır
        for &(at, span, min, max) in spans.iter().filter(|s| s.1 > 1) {
            let r = at..(at + span).min(n);
            let gaps = gap * (span as f32 - 1.0);
            let soft: Vec<usize> = r.clone().filter(|&i| matches!(list[i], Track::Fr(..)) || matches!(list[i], Track::Size(l) if l.kind != LenKind::Fixed) || matches!(list[i], Track::MinMax(_, h) if h.kind != LenKind::Fixed)).collect();
            if soft.is_empty() {
                continue;
            }
            let need = min - gaps - r.clone().map(|i| base[i]).sum::<f32>();
            if need > 0.0 {
                soft.iter().for_each(|&i| base[i] += need / soft.len() as f32);
            }
            let need = max - gaps - r.map(|i| limit[i].max(base[i])).sum::<f32>();
            for &i in &soft {
                limit[i] = limit[i].max(base[i]) + if matches!(list[i], Track::Fr(..)) { 0.0 } else { need.max(0.0) / soft.len() as f32 };
            }
        }
        let gaps = gap * (n - hollow.len().min(n)).saturating_sub(1) as f32;
        let Some(room) = room else {
            // Belirsiz alan: izler en geniş hâline büyür, kesirler içeriğe göre
            let unit = (0..n).filter_map(|i| if let Track::Fr(_, f) = list[i] { Some(base[i] / f.max(1.0)) } else { None }).fold(0.0, f32::max);
            return (0..n).map(|i| if let Track::Fr(_, f) = list[i] { (unit * f).max(base[i]) } else { limit[i].max(base[i]) }).collect();
        };
        // Sabit olmayan izler sınırına dek eşit büyür
        let mut free = room - gaps - base.iter().sum::<f32>();
        for _ in 0..n {
            let open: Vec<usize> = (0..n).filter(|&i| limit[i] > base[i] + 0.01).collect();
            if free <= 0.01 || open.is_empty() {
                break;
            }
            let step = open.iter().map(|&i| limit[i] - base[i]).fold(free / open.len() as f32, f32::min);
            open.iter().for_each(|&i| base[i] += step);
            free -= step * open.len() as f32;
        }
        let fr: Vec<(usize, f32)> = (0..n).filter(|i| !hollow.contains(i)).filter_map(|i| if let Track::Fr(_, f) = list[i] { Some((i, f)) } else { None }).collect();
        if !fr.is_empty() {
            // İçeriği payından büyük olan kesirler sabitlenir
            let mut pool = room - gaps - (0..n).filter(|i| !fr.iter().any(|f| f.0 == *i)).map(|i| base[i]).sum::<f32>();
            let mut live = fr;
            loop {
                let sum: f32 = live.iter().map(|f| f.1).sum::<f32>().max(1.0);
                let unit = pool.max(0.0) / sum;
                match live.iter().position(|(i, f)| base[*i] > unit * f + 0.01) {
                    Some(p) => {
                        pool -= base[live[p].0];
                        live.remove(p);
                        if live.is_empty() {
                            break;
                        }
                    }
                    None => {
                        live.iter().for_each(|(i, f)| base[*i] = unit * f);
                        break;
                    }
                }
            }
        } else if stretch && free > 0.01 {
            let auto: Vec<usize> = (0..n).filter(|&i| !hollow.contains(&i) && (matches!(list[i], Track::Size(l) if l.is_auto()) || matches!(list[i], Track::MinMax(_, h) if h.is_auto()))).collect();
            auto.iter().for_each(|&i| base[i] += free / auto.len() as f32);
        }
        base
    }

    fn grid(&self, b: &'a Block, kids: &'a [Block], w: f32, hdef: Option<f32>) -> Body<'a> {
        let s = &b.style;
        let mut o = Body::default();
        let g = self.grid_place(b, kids, Some(w));
        let (gr, gc) = (s.gap.0.get(hdef).unwrap_or(0.0), s.gap.1.or0(w));
        let spans: Vec<_> = g.items.iter().map(|p| { let (a, z) = self.cell_sizes(p.block); (p.col, p.cols, a, z) }).collect();
        let stretch = matches!(s.justify_content, Place::Normal | Place::Stretch);
        let cw = self.tracks(&g.cols, Some(w), gc, stretch, &spans, &g.hollow);
        let offsets = |sizes: &[f32], gap: f32, hollow: &[usize], lead: f32, step: f32| -> Vec<f32> {
            let mut v = Vec::with_capacity(sizes.len() + 1);
            let mut x = lead;
            for (i, s) in sizes.iter().enumerate() {
                v.push(x);
                x += s + if hollow.contains(&i) { 0.0 } else { gap + step };
            }
            v
        };
        let live = cw.len() - g.hollow.len().min(cw.len());
        let used = cw.iter().sum::<f32>() + gc * live.saturating_sub(1) as f32;
        let (lead, step) = if stretch { (0.0, 0.0) } else { distribute(s.justify_content, w - used, live) };
        let xs = offsets(&cw, gc, &g.hollow, lead, step);
        let extent = |at: &[f32], size: &[f32], i: usize, n: usize| -> f32 {
            let e = i + n - 1;
            at[e] + size[e] - at[i]
        };
        let justify = |k: &Block| match k.style.justify_self {
            Place::Auto => s.justify_items,
            p => p,
        };
        let align = |k: &Block| match k.style.align_self {
            Place::Auto => s.align_items,
            p => p,
        };
        let mut widths = Vec::new();
        let mut spans = Vec::new();
        for p in &g.items {
            let k = p.block;
            let area = extent(&xs, &cw, p.col, p.cols);
            let fill = matches!(justify(k), Place::Normal | Place::Stretch) && !k.style.margin[1].is_auto() && !k.style.margin[3].is_auto() && !(is_replaced(k) && matches!(k.content, Content::Image { .. }));
            let kw = self.width(k, area, area, fill);
            let f = self.block(k, Ask { w: kw, h: None, cw: area, ch: None }, None);
            let h = f.h + k.style.margin[0].or0(area) + k.style.margin[2].or0(area);
            widths.push((kw, area));
            spans.push((p.row, p.rows, h, h));
        }
        let vstretch = matches!(s.align_content, Place::Normal | Place::Stretch);
        let rh = self.tracks(&g.rows, hdef, gr, vstretch, &spans, &[]);
        let used = rh.iter().sum::<f32>() + gr * rh.len().saturating_sub(1) as f32;
        let (lead, step) = match hdef {
            Some(h) if !vstretch => distribute(s.align_content, h - used, rh.len()),
            _ => (0.0, 0.0),
        };
        let ys = offsets(&rh, gr, &[], lead, step);
        for (p, (kw, area)) in g.items.iter().zip(widths) {
            let k = p.block;
            let ks = &k.style;
            let m: [Option<f32>; 4] = core::array::from_fn(|i| ks.margin[i].get(Some(area)));
            let mv = |i: usize| m[i].unwrap_or(0.0);
            let rowh = extent(&ys, &rh, p.row, p.rows);
            let fill = matches!(align(k), Place::Normal | Place::Stretch) && ks.height.is_auto() && m[0].is_some() && m[2].is_some() && !is_replaced(k) && ks.aspect.is_none();
            let h = fill.then(|| {
                let pd = self.pad(ks, area);
                let own = |l: Len| l.get(Some(rowh)).map(|v| if ks.border_box { v } else { v + pd[0] + pd[2] });
                (rowh - mv(0) - mv(2)).min(own(ks.max_h).unwrap_or(f32::MAX)).max(own(ks.min_h).unwrap_or(0.0)).max(0.0)
            });
            let f = self.block(k, Ask { w: kw, h, cw: area, ch: Some(rowh) }, None);
            let off = |room: f32, a: Option<f32>, b: Option<f32>, p: Place| match (a, b) {
                (None, None) => (room / 2.0).max(0.0),
                (None, _) => room,
                (_, None) => 0.0,
                _ => match p {
                    Place::Center => room / 2.0,
                    Place::End => room,
                    _ => 0.0,
                },
            };
            let x = xs[p.col] + mv(3) + off(area - kw - mv(1) - mv(3), m[3], m[1], justify(k));
            let y = ys[p.row] + mv(0) + off(rowh - f.h - mv(0) - mv(2), m[0], m[2], align(k));
            if o.first.is_none() {
                o.first = f.first.map(|b| b + y);
            }
            o.last = f.last.map(|b| b + y).or(o.last);
            self.put(&mut o, k, f, x, y, area, Some(rowh), Layer::Flow);
        }
        o.h = used.max(0.0);
        o.pending.extend(kids.iter().filter(|k| k.style.is_out_of_flow()).map(|k| Pending { x: 0.0, y: 0.0, block: k }));
        o
    }

    // ───────────────────────────── Tablo ─────────────────────────────

    /// Hücre aralığı; birleşik kenarlıkta komşu kenarlıklar üst üste biner
    fn table_gap(&self, b: &'a Block) -> (f32, f32) {
        let s = &b.style;
        if !s.collapse {
            return s.spacing;
        }
        let Content::Table(t) = &b.content else { return (0.0, 0.0) };
        let e = t.cells.iter().map(|c| c.block.style.edges()).fold([0f32; 4], |a, e| core::array::from_fn(|i| a[i].max(e[i])));
        (-e[1].min(e[3]), -e[0].min(e[2]))
    }

    fn table_columns(&self, b: &'a Block, t: &'a Table) -> Vec<Col> {
        let mut cols = alloc::vec![Col::default(); t.cols];
        for (c, w) in cols.iter_mut().zip(&t.widths) {
            if w.pct > 0.0 { c.pct = w.pct } else if let Some(v) = w.get(None).filter(|v| *v > 0.0) { c.fixed = Some(v) }
        }
        let gap = self.table_gap(b).0;
        for cell in t.cells.iter().filter(|c| c.colspan == 1) {
            let c = &mut cols[cell.col];
            let (min, max) = self.sizes(&cell.block);
            let w = cell.block.style.width;
            let p = self.pad(&cell.block.style, 0.0);
            let nat = if w.is_auto() || w.pct > 0.0 { max } else { max.max(min) };
            // Sabit genişlik içeriğin en darından küçük olamaz
            let floor = if w.is_auto() || w.pct > 0.0 { min } else { self.content_sizes(&cell.block).0 + p[1] + p[3] };
            c.min = c.min.max(floor);
            c.max = c.max.max(nat).max(c.min);
            if w.pct > 0.0 {
                c.pct = c.pct.max(w.pct);
            } else if w.kind == LenKind::Fixed {
                c.fixed = Some(c.fixed.unwrap_or(0.0).max(max).max(c.min));
            }
        }
        for c in &mut cols {
            if let Some(f) = c.fixed {
                c.max = f.max(c.min);
            }
        }
        for cell in t.cells.iter().filter(|c| c.colspan > 1) {
            let (min, max) = self.sizes(&cell.block);
            let end = (cell.col + cell.colspan).min(t.cols);
            let r = &mut cols[cell.col..end];
            let gaps = gap * (r.len() as f32 - 1.0);
            let n = r.len() as f32;
            let flexible = r.iter().filter(|c| c.fixed.is_none()).count() as f32;
            let need = min - gaps - r.iter().map(|c| c.min).sum::<f32>();
            let total: f32 = r.iter().map(|c| c.max).sum();
            if need > 0.0 {
                r.iter_mut().for_each(|c| c.min += if total > 0.0 { need * c.max / total } else { need / n });
            }
            let need = max - gaps - r.iter().map(|c| c.max.max(c.min)).sum::<f32>();
            for c in r.iter_mut() {
                c.max = c.max.max(c.min);
                if need > 0.0 && (flexible == 0.0 || c.fixed.is_none()) {
                    c.max += if flexible > 0.0 { need / flexible } else { need / n };
                }
            }
        }
        cols
    }

    fn table(&self, b: &'a Block, t: &'a Table, w: f32, hdef: Option<f32>) -> Body<'a> {
        let s = &b.style;
        let mut o = Body::default();
        let (gx, gy) = self.table_gap(b);
        // Birleşik kenarlıkta dış kenarda boşluk yoktur
        let (ex, ey) = if s.collapse { (0.0, 0.0) } else { (gx, gy) };
        let room = w - gx * (t.cols as f32 - 1.0).max(0.0) - 2.0 * ex;
        let widths = if s.fixed_table && !s.width.is_auto() { self.fixed_columns(t, room, gx) } else { share_columns(&self.table_columns(b, t), room) };
        let mut xs = Vec::with_capacity(t.cols);
        let mut x = ex;
        for c in &widths {
            xs.push(x);
            x += c + gx;
        }
        let cell_w = |c: &super::boxes::Cell| -> f32 {
            let e = (c.col + c.colspan).min(t.cols);
            widths[c.col..e].iter().sum::<f32>() + gx * (e - c.col - 1) as f32
        };
        let lay = |c: &'a super::boxes::Cell, h: Option<f32>| self.block(&c.block, Ask { w: cell_w(c), h, cw: w, ch: None }, None);
        let mut rows: Vec<f32> = t.rows.iter().map(|r| r.style.height.get(hdef).unwrap_or(0.0)).collect();
        // Taban çizgisine hizalı hücreler
        let mut bases = alloc::vec![0f32; rows.len()];
        let aligned = |c: &super::boxes::Cell| c.block.style.valign == VAlign::Baseline;
        for c in &t.cells {
            let f = lay(c, None);
            if aligned(c) && let Some(b) = f.first {
                bases[c.row] = bases[c.row].max(b);
            }
        }
        for c in t.cells.iter().filter(|c| c.rowspan <= 1) {
            let f = lay(c, None);
            let drop = if aligned(c) { f.first.map_or(0.0, |b| bases[c.row] - b) } else { 0.0 };
            rows[c.row] = rows[c.row].max(f.h + drop);
        }
        for c in t.cells.iter().filter(|c| c.rowspan > 1) {
            let f = lay(c, None);
            let r = c.row..c.row + c.rowspan;
            let have = rows[r.clone()].iter().sum::<f32>() + gy * (c.rowspan as f32 - 1.0);
            if f.h > have {
                // Eksik son satıra eklenir
                rows[r.end - 1] += f.h - have;
            }
        }
        let n = rows.len() as f32;
        let total = rows.iter().sum::<f32>() + gy * (n - 1.0).max(0.0) + 2.0 * ey;
        if let Some(h) = hdef.filter(|h| *h > total && n > 0.0) {
            let sum = rows.iter().sum::<f32>();
            rows.iter_mut().for_each(|r| *r += (h - total) * if sum > 0.0 { *r / sum } else { 1.0 / n });
        }
        let mut ys = Vec::with_capacity(rows.len());
        let mut y = ey;
        for r in &rows {
            ys.push(y);
            y += r + gy;
        }
        for (i, r) in t.rows.iter().enumerate() {
            let paints = |s: &Style| s.bg >> 24 != 0 || !s.layers.is_empty() || s.edges() != [0.0; 4];
            for st in r.group.iter().chain(core::iter::once(&r.style)).filter(|s| paints(s)) {
                o.bands.push((ys[i], rows[i], ex, w - 2.0 * ex, st.clone()));
            }
        }
        for c in &t.cells {
            let e = c.row + c.rowspan - 1;
            let h = ys[e] + rows[e] - ys[c.row];
            let mut f = lay(c, Some(h));
            let drop = if aligned(c) { f.first.map_or(0.0, |b| bases[c.row] - b) } else { 0.0 };
            if drop > 0.01 {
                // İçeriği taban çizgisine indir; kutu satırı doldurmayı sürdürür
                let mut g = self.build(&c.block, Ask { w: cell_w(c), h: Some(h), cw: w, ch: None }, None);
                g.kids.iter_mut().for_each(|k| k.y += drop);
                g.pending.iter_mut().for_each(|k| k.y += drop);
                g.runs.iter_mut().for_each(|r| match r {
                    Run::Text { base, .. } | Run::Marker { base, .. } => *base += drop,
                    Run::Box { y, .. } => *y += drop,
                });
                g.first = g.first.map(|b| b + drop);
                f = Rc::new(g);
            }
            if c.row == 0 && o.first.is_none() {
                o.first = f.first.map(|b| b + ys[0]);
            }
            o.last = f.last.map(|b| b + ys[c.row]);
            self.put(&mut o, &c.block, f, xs[c.col], ys[c.row], w, None, Layer::Flow);
        }
        o.h = (y - gy + ey).max(0.0);
        if rows.is_empty() {
            o.h = 0.0;
        }
        o
    }

    fn fixed_columns(&self, t: &'a Table, room: f32, gx: f32) -> Vec<f32> {
        let mut w: Vec<Option<f32>> = (0..t.cols).map(|i| t.widths.get(i).and_then(|l| l.get(Some(room)))).collect();
        for c in t.cells.iter().filter(|c| c.row == 0) {
            let p = self.pad(&c.block.style, room);
            if let Some(v) = self.outer(&c.block, c.block.style.width, Some(room), p[1] + p[3]) {
                let e = (c.col + c.colspan).min(t.cols);
                let each = (v - gx * (e - c.col - 1) as f32) / (e - c.col) as f32;
                w[c.col..e].iter_mut().for_each(|x| *x = x.or(Some(each)));
            }
        }
        let used: f32 = w.iter().flatten().sum();
        let open = w.iter().filter(|x| x.is_none()).count();
        let (each, k) = if open > 0 { (((room - used) / open as f32).max(0.0), 1.0) } else { (0.0, if used > 0.0 { (room / used).max(1.0) } else { 1.0 }) };
        w.into_iter().map(|x| x.map_or(each, |v| v * k)).collect()
    }

    /// Tablo başlıklarını tabloyla aynı sarmalayıcıya alır.
    fn captions(&self, b: &'a Block, t: &'a Table, mut inner: Frag<'a>) -> Frag<'a> {
        let w = inner.w;
        let mut kids = Vec::new();
        let mut y = 0.0;
        let bottom = |c: &Block| c.style.caption_bottom;
        let mut add = |c: &'a Block, y: &mut f32| {
            let m: [f32; 4] = core::array::from_fn(|i| c.style.margin[i].or0(w));
            let cw = self.width(c, w, w, true);
            let f = self.block(c, Ask { w: cw, h: None, cw: w, ch: None }, None);
            let h = f.h;
            kids.push(Kid { x: m[3], y: *y + m[0], frag: f, layer: Layer::Flow });
            *y += h + m[0] + m[2];
        };
        t.captions.iter().filter(|c| !bottom(c)).for_each(|c| add(c, &mut y));
        let at = y;
        y += inner.h;
        t.captions.iter().filter(|c| bottom(c)).for_each(|c| add(c, &mut y));
        let pending = inner.pending.drain(..).map(|p| Pending { y: p.y + at, ..p }).collect();
        let (first, last) = (inner.first.map(|b| b + at), inner.last.map(|b| b + at));
        kids.push(Kid { x: 0.0, y: at, frag: Rc::new(inner), layer: Layer::Flow });
        Frag { w, h: y, block: b, paint: false, kids, runs: Vec::new(), first, last, pad: [0.0; 4], bands: Vec::new(), pending, bottom: Margin::default(), through: false }
    }

    // ───────────────────────────── Satır içi ─────────────────────────────

    /// Öğe akışını ölçülmüş parçalara böler.
    fn pieces(&self, items: &'a [Inl], cw: f32, atoms: bool) -> Vec<Piece<'a>> {
        let mut out: Vec<Piece<'a>> = Vec::new();
        // Satır başı ve ardışık boşluklar yutulur
        let mut spaced = true;
        for (i, it) in items.iter().enumerate() {
            match it {
                Inl::Text { style, text, .. } => self.words(i, style, text, &mut spaced, &mut out),
                Inl::Open { style, first, .. } => {
                    let p = self.pad(style, cw);
                    out.push(Piece { item: i, w: if *first { p[3] + style.margin[3].or0(cw) } else { 0.0 }, kind: Bit::Open });
                }
                Inl::Close { style, last } => {
                    let p = self.pad(style, cw);
                    out.push(Piece { item: i, w: if *last { p[1] + style.margin[1].or0(cw) } else { 0.0 }, kind: Bit::Close });
                }
                Inl::Atom(b) => {
                    spaced = false;
                    let m = b.style.margin[1].or0(cw) + b.style.margin[3].or0(cw);
                    let w = if atoms { self.width(b, cw, cw, false) + m } else { 0.0 };
                    out.push(Piece { item: i, w, kind: Bit::Atom(b) });
                }
                Inl::Float(b) => out.push(Piece { item: i, w: 0.0, kind: Bit::Float(b) }),
                Inl::Abs(b) => out.push(Piece { item: i, w: 0.0, kind: Bit::Abs(b) }),
                Inl::Br { .. } => {
                    spaced = true;
                    out.push(Piece { item: i, w: 0.0, kind: Bit::Break });
                }
            }
        }
        out
    }

    fn words(&self, item: usize, s: &Style, text: &'a str, spaced: &mut bool, out: &mut Vec<Piece<'a>>) {
        let keep = s.space.keeps();
        let wraps = s.space.wraps();
        let space = self.text_width(s, " ") + s.word;
        let mut from = 0;
        let mut column = 0usize;
        let push = |a: usize, b: usize, brk: bool, out: &mut Vec<Piece<'a>>| {
            if b > a {
                let t = &text[a..b];
                // Çizilmeyen karakterler (yumuşak tire, sıfır genişlikli boşluk) nadirdir
                let t = if t.is_ascii() || !t.contains(is_invisible) { Word::Slice(t) } else { Word::Own(t.chars().filter(|c| !is_invisible(*c)).collect()) };
                let w = self.text_width(s, t.as_str());
                out.push(Piece { item, w, kind: Bit::Word { text: t, brk: brk && wraps } });
            }
        };
        let mut it = text.char_indices().peekable();
        while let Some((i, c)) = it.next() {
            let e = i + c.len_utf8();
            match c {
                '\n' if keep || s.space == Space::PreLine => {
                    push(from, i, false, out);
                    out.push(Piece { item, w: 0.0, kind: Bit::Break });
                    from = e;
                    column = 0;
                    *spaced = !keep;
                }
                ' ' | '\t' | '\n' | '\r' | '\u{c}' => {
                    push(from, i, false, out);
                    from = e;
                    if keep {
                        if c == '\r' {
                            continue;
                        }
                        let n = if c == '\t' { 8 - column % 8 } else { 1 };
                        column += n;
                        // Ardışık korunan boşluklar tek parça
                        if let Some(Piece { item: pi, w, kind: Bit::Space { count, .. } }) = out.last_mut()
                            && *pi == item
                        {
                            *count += n;
                            *w += n as f32 * space;
                        } else {
                            out.push(Piece { item, w: n as f32 * space, kind: Bit::Space { count: n, keep, wraps } });
                        }
                    } else if !*spaced {
                        out.push(Piece { item, w: space, kind: Bit::Space { count: 1, keep, wraps } });
                    }
                    *spaced = true;
                    continue;
                }
                '\u{200b}' => {
                    push(from, i, true, out);
                    if from == i && let Some(Piece { kind: Bit::Word { brk, .. }, .. }) = out.last_mut() {
                        *brk = wraps;
                    }
                    from = e;
                    continue;
                }
                _ => {
                    column += 1;
                    let next = it.peek().map(|n| n.1);
                    let solid = next.is_some_and(|n| !n.is_whitespace());
                    let hyphen = matches!(c, '-' | '–' | '—' | '\u{ad}') && i > from && solid && next.is_some_and(|n| n.is_alphabetic() || c != '-' && n.is_alphanumeric());
                    // Her karakteri bölünebilen yazılar; kapanış noktalaması satır başına gelmez
                    let cjk = next.is_some_and(|n| (super::layout::is_cjk(c) || super::layout::is_cjk(n)) && !matches!(n, '、' | '。' | '，' | '）' | '」' | '』' | '？' | '！' | '：' | '；' | ')' | ',' | '.' | '”') && !matches!(c, '（' | '「' | '『' | '(' | '“'));
                    if hyphen || cjk {
                        push(from, e, true, out);
                        from = e;
                    }
                }
            }
            if !matches!(c, '\n') {
                *spaced = false;
            }
        }
        push(from, text.len(), false, out);
    }

    fn inline_sizes(&self, items: &'a [Inl]) -> (f32, f32) {
        let (mut min, mut max, mut word, mut line, mut trail, mut floats) = (0f32, 0f32, 0f32, 0f32, 0f32, 0f32);
        for p in self.pieces(items, 0.0, false) {
            match p.kind {
                Bit::Word { brk, ref text } => {
                    let Inl::Text { style, .. } = &items[p.item] else { continue };
                    let w = if style.break_all { text.as_str().chars().map(|c| self.text_width(style, c.encode_utf8(&mut [0; 4]))).fold(0.0, f32::max) } else { p.w };
                    word += w;
                    line += p.w;
                    trail = 0.0;
                    min = min.max(word);
                    if brk {
                        word = 0.0;
                    }
                }
                Bit::Space { wraps, .. } => {
                    line += p.w;
                    trail = p.w;
                    if wraps { word = 0.0 } else { word += p.w }
                }
                Bit::Open | Bit::Close => {
                    word += p.w;
                    line += p.w;
                    min = min.max(word);
                }
                Bit::Atom(b) => {
                    let (a, z) = self.outer_sizes(b);
                    word = 0.0;
                    min = min.max(a);
                    line += z;
                    trail = 0.0;
                }
                Bit::Float(b) => {
                    let (a, z) = self.outer_sizes(b);
                    min = min.max(a);
                    floats += z;
                }
                Bit::Break => {
                    max = max.max(line - trail);
                    (line, word, trail) = (0.0, 0.0, 0.0);
                }
                Bit::Abs(_) => {}
            }
        }
        max = max.max(line - trail) + floats;
        (min, max.max(min))
    }

    #[allow(clippy::too_many_arguments)]
    fn inline(&self, items: &'a [Inl], st: &Rc<Style>, w: f32, ch: Option<f32>, floats: &mut Floats, ox: f32, oy: f32) -> Body<'a> {
        let mut o = Body::default();
        let mut ps = self.pieces(items, w, true);
        o.empty = !ps.iter().any(|p| matches!(p.kind, Bit::Word { .. } | Bit::Atom(_) | Bit::Break) || matches!(p.kind, Bit::Open | Bit::Close) && p.w != 0.0 || matches!(p.kind, Bit::Space { keep: true, .. }));
        let strut = self.line_height(st);
        let mut open: Vec<Opened<'a>> = Vec::new();
        let (mut i, mut y, mut lines) = (0usize, 0f32, 0usize);
        let mut done = alloc::vec![false; ps.len()];
        let mut first_line = true;
        // Son satır sonu (<br>) içerik üretmez
        while i < ps.len() {
            if st.line_clamp.is_some_and(|n| lines >= n && st.clip_y) {
                self.ellipsis(&mut o.runs, st, w, true);
                break;
            }
            let indent = if first_line { st.indent.or0(w) } else { 0.0 };
            let (mut l, mut r) = floats.range(oy + y, strut, ox, ox + w);
            let mut cur = 0f32;
            let mut content = false;
            // (sonraki satırın başı, bu satırın sonu, genişlik)
            let mut brk: Option<(usize, usize)> = None;
            let mut j = i;
            let mut end = None;
            let mut hard = false;
            let mut later: Vec<&'a Block> = Vec::new();
            while j < ps.len() {
                let room = r - l - indent;
                match &ps[j].kind {
                    Bit::Space { keep, wraps, .. } => {
                        if !content && !*keep {
                            j += 1;
                            continue;
                        }
                        if *wraps {
                            if cur > room + 0.02 && brk.is_some() {
                                break;
                            }
                            brk = Some((j + 1, j));
                            if cur > room + 0.02 {
                                end = brk;
                                break;
                            }
                        }
                        cur += ps[j].w;
                        content = true;
                    }
                    Bit::Word { text, brk: b } => {
                        let pw = ps[j].w;
                        if cur + pw > room + 0.02 {
                            if let Some(b) = brk {
                                end = Some(b);
                                break;
                            }
                            let Inl::Text { style, .. } = &items[ps[j].item] else { break };
                            let narrowed = r - l < w - 0.02;
                            if narrowed && style.space.wraps() && (i..j).all(|k| !matches!(ps[k].kind, Bit::Word { .. } | Bit::Atom(_))) {
                                // Yüzenin yanına sığmıyor: altına in
                                if let Some(n) = floats.next_edge(oy + y) {
                                    y = n - oy;
                                    (l, r) = floats.range(oy + y, strut, ox, ox + w);
                                    continue;
                                }
                            }
                            if (style.break_word || style.break_all) && style.space.wraps() {
                                let t = text.as_str().to_owned_string();
                                let mut fit = 0;
                                let mut fw = 0.0;
                                for (k, c) in t.char_indices() {
                                    let e = k + c.len_utf8();
                                    let ww = self.text_width(style, &t[..e]);
                                    if cur + ww > room && fit > 0 {
                                        break;
                                    }
                                    (fit, fw) = (e, ww);
                                }
                                if fit < t.len() {
                                    let item = ps[j].item;
                                    let rest = t[fit..].to_owned_string();
                                    let rw = self.text_width(style, &rest);
                                    let b = *b;
                                    ps[j] = Piece { item, w: fw, kind: Bit::Word { text: Word::Own(t[..fit].to_owned_string()), brk: true } };
                                    ps.insert(j + 1, Piece { item, w: rw, kind: Bit::Word { text: Word::Own(rest), brk: b } });
                                    done.insert(j + 1, false);
                                    end = Some((j + 1, j + 1));
                                    break;
                                }
                            }
                        }
                        cur += pw;
                        content = true;
                        if *b {
                            brk = Some((j + 1, j + 1));
                        }
                    }
                    Bit::Atom(b) => {
                        let wraps = st.space.wraps();
                        if content && wraps && !matches!(ps[j - 1].kind, Bit::Open) {
                            brk = Some((j, j));
                        }
                        if cur + ps[j].w > room + 0.02 && wraps {
                            if let Some(b) = brk {
                                end = Some(b);
                                break;
                            }
                            if r - l < w - 0.02
                                && !content
                                && let Some(n) = floats.next_edge(oy + y)
                            {
                                y = n - oy;
                                (l, r) = floats.range(oy + y, strut, ox, ox + w);
                                continue;
                            }
                        }
                        // Yanında yüzen varsa kutunun bütün boyu sığmalı
                        if !floats.list.is_empty() && !content {
                            let h = self.block(b, Ask { w: ps[j].w - b.style.margin[1].or0(w) - b.style.margin[3].or0(w), h: None, cw: w, ch }, None).h;
                            let (ll, rr) = floats.range(oy + y, h, ox, ox + w);
                            if rr - ll < ps[j].w && rr - ll < w - 0.02 && let Some(n) = floats.next_edge(oy + y) {
                                y = n - oy;
                                (l, r) = floats.range(oy + y, strut, ox, ox + w);
                                continue;
                            }
                        }
                        cur += ps[j].w;
                        content = true;
                        if wraps && !matches!(ps.get(j + 1).map(|p| &p.kind), Some(Bit::Close | Bit::Space { .. }) | None) {
                            brk = Some((j + 1, j + 1));
                        }
                    }
                    Bit::Open | Bit::Close => {
                        cur += ps[j].w;
                        content |= ps[j].w > 0.0;
                    }
                    Bit::Float(b) => {
                        if !core::mem::replace(&mut done[j], true) {
                            let b: &'a Block = b;
                            let fw = self.width(b, w, w, false) + b.style.margin[1].or0(w) + b.style.margin[3].or0(w);
                            if cur + fw <= room + 0.02 || !content {
                                self.float(b, w, ch, floats, ox, oy, y, &mut o);
                                (l, r) = floats.range(oy + y, strut, ox, ox + w);
                            } else {
                                later.push(b);
                            }
                        }
                    }
                    Bit::Abs(_) => {}
                    Bit::Break => {
                        hard = true;
                        end = Some((j + 1, j));
                        break;
                    }
                }
                j += 1;
            }
            let (next, stop) = end.or(if j < ps.len() { brk } else { None }).unwrap_or((ps.len(), ps.len()));
            let last = next >= ps.len() || hard;
            let h = self.line(&ps[i..stop], items, st, l - ox + indent, y, r - l - indent, w, ch, last, &mut open, &mut o, hard);
            for b in later {
                self.float(b, w, ch, floats, ox, oy, y + h, &mut o);
            }
            y += h;
            lines += (h > 0.0) as usize;
            if content || hard {
                first_line = false;
            }
            i = next.max(i + (next == i) as usize);
        }
        o.h = y;
        o
    }

    /// Bir satırı dizer; yüksekliğini döner.
    #[allow(clippy::too_many_arguments)]
    fn line(&self, ps: &[Piece<'a>], items: &'a [Inl], st: &Rc<Style>, x0: f32, y: f32, room: f32, cw: f32, ch: Option<f32>, last: bool, open: &mut Vec<Opened<'a>>, o: &mut Body<'a>, hard: bool) -> f32 {
        // Baştaki ve sondaki boşluklar
        let mut from = 0;
        let is_space = |p: &Piece| matches!(p.kind, Bit::Space { keep: false, .. });
        let visible = |p: &Piece| matches!(p.kind, Bit::Word { .. } | Bit::Atom(_)) || matches!(p.kind, Bit::Space { keep: true, .. }) || matches!(p.kind, Bit::Open | Bit::Close) && p.w != 0.0;
        let any = ps.iter().any(visible);
        let end = ps.iter().rposition(visible).map_or(0, |e| e + 1);
        let start = ps.iter().position(visible).unwrap_or(0);
        while from < ps.len() && from < start && is_space(&ps[from]) {
            from += 1;
        }
        let shown = |k: usize, p: &Piece| !is_space(p) || k >= start && k < end;
        let width: f32 = ps.iter().enumerate().filter(|(k, p)| shown(*k, p)).map(|(_, p)| p.w).sum();
        let free = room - width;
        let mut x = x0
            + match st.align {
                Align::Left => 0.0,
                Align::Center => (free / 2.0).max(0.0),
                Align::Right => free.max(0.0),
            };
        let gaps: usize = if st.justify && !last && free > 0.0 { ps.iter().enumerate().filter(|(k, p)| *k > start && *k < end && is_space(p)).count() } else { 0 };
        let extra = if gaps > 0 { free / gaps as f32 } else { 0.0 };

        if !any && !hard {
            // Görünür içerik yok: yalnızca öğe açılış/kapanışları ve akış dışı kutular
            for p in ps {
                self.passive(p, items, x, y, open, o);
            }
            return 0.0;
        }
        // Dikey ölçüler: taban çizgisinin üstü ve altı
        let extents = |s: &Style| -> (f32, f32) {
            let (a, d, _) = self.fonts.vertical(s);
            let h = self.line_height(s);
            let above = a + num::floor((h - a - d) / 2.0);
            (above, h - above)
        };
        let (mut above, mut below) = extents(st);
        let mut tallest = 0f32; // üst/alt hizalı kutular
        let mut shifts: Vec<f32> = open.iter().map(|o| o.shift).collect();
        let mut styles: Vec<&Rc<Style>> = open.iter().map(|o| o.style).collect();
        let mut frags: Vec<Option<(Rc<Frag<'a>>, f32)>> = Vec::with_capacity(ps.len());
        let shift_of = |s: &Style, parent: &Style, base: f32| -> f32 {
            let (a, d, _) = self.fonts.vertical(parent);
            base + match s.valign {
                VAlign::Sub => parent.font_size * 0.2,
                VAlign::Super => -parent.font_size * 0.34,
                VAlign::Shift(v) => -v,
                VAlign::Middle => {
                    let (sa, sd, _) = self.fonts.vertical(s);
                    -parent.font_size * 0.25 + (sa - sd) / 2.0
                }
                VAlign::TextTop => self.fonts.vertical(s).0 - a,
                VAlign::TextBottom => d - self.fonts.vertical(s).1,
                _ => 0.0,
            }
        };
        for (k, p) in ps.iter().enumerate() {
            let mut frag = None;
            match &p.kind {
                Bit::Open => {
                    let Inl::Open { style, .. } = &items[p.item] else { continue };
                    let parent = styles.last().copied().unwrap_or(st);
                    shifts.push(shift_of(style, parent, shifts.last().copied().unwrap_or(0.0)));
                    styles.push(style);
                    if p.w > 0.0 {
                        let (a, d) = extents(style);
                        let s = shifts.last().unwrap();
                        above = above.max(a - s);
                        below = below.max(d + s);
                    }
                }
                Bit::Close => {
                    shifts.pop();
                    styles.pop();
                }
                Bit::Word { .. } | Bit::Space { .. } if shown(k, p) => {
                    if let Inl::Text { style, .. } = &items[p.item] {
                        let s = shifts.last().copied().unwrap_or(0.0);
                        let (a, d) = extents(style);
                        above = above.max(a - s);
                        below = below.max(d + s);
                    }
                }
                Bit::Atom(b) => {
                    let s = &b.style;
                    let m: [f32; 4] = core::array::from_fn(|i| s.margin[i].or0(cw));
                    let f = self.block(b, Ask { w: p.w - m[1] - m[3], h: None, cw, ch }, None);
                    let h = f.h + m[0] + m[2];
                    let base = shifts.last().copied().unwrap_or(0.0);
                    let parent = styles.last().copied().unwrap_or(st);
                    // Kutunun üst kenarının taban çizgisine uzaklığı
                    let up = match s.valign {
                        VAlign::Top | VAlign::Bottom => {
                            tallest = tallest.max(h);
                            f32::NAN
                        }
                        VAlign::Middle => h / 2.0 + parent.font_size * 0.25 - base,
                        VAlign::TextTop => self.fonts.vertical(parent).0 - base,
                        VAlign::TextBottom => h - self.fonts.vertical(parent).1 - base,
                        v => {
                            let own = if s.clip_y && !b.center || matches!(b.content, Content::Image { .. } | Content::Gauge(_)) { None } else { f.last };
                            let bl = own.map_or(h, |l| l + m[0]);
                            bl - base
                                + match v {
                                    VAlign::Sub => -parent.font_size * 0.2,
                                    VAlign::Super => parent.font_size * 0.34,
                                    VAlign::Shift(v) => v,
                                    _ => 0.0,
                                }
                        }
                    };
                    if !up.is_nan() {
                        above = above.max(up);
                        below = below.max(h - up);
                    }
                    frag = Some((f, up));
                }
                _ => {}
            }
            frags.push(frag);
        }
        let mut height = above + below;
        if tallest > height {
            below += tallest - height;
            height = tallest;
        }
        let base = y + above;
        let _ = below;
        let first_run = o.runs.len();
        // Satıra taşan açık öğeler
        for op in open.iter_mut() {
            op.x = x;
            op.slot = o.runs.len();
            op.first = false;
            o.runs.push(Run::Box { x, y: 0.0, w: -1.0, h: 0.0, style: op.style.clone(), node: op.node, target: op.target, left: false, right: false });
        }
        for (k, p) in ps.iter().enumerate() {
            match &p.kind {
                Bit::Word { text, .. } => {
                    self.add_text(o, items, p, text.as_str(), x, base + open.last().map_or(0.0, |o| o.shift), 0.0);
                    x += p.w;
                }
                Bit::Space { count, .. } if shown(k, p) => {
                    let blanks = if *count == 1 { String::from(" ") } else { " ".repeat(*count) };
                    let add = if is_space(p) && k > start { extra } else { 0.0 };
                    self.add_text(o, items, p, &blanks, x, base + open.last().map_or(0.0, |o| o.shift), add);
                    x += p.w + add;
                }
                Bit::Space { .. } => {}
                Bit::Atom(b) => {
                    let (f, up) = frags[k].take().unwrap();
                    let s = &b.style;
                    let (ml, mt) = (s.margin[3].or0(cw), s.margin[0].or0(cw));
                    let h = f.h + mt + s.margin[2].or0(cw);
                    let top = match s.valign {
                        VAlign::Top => y,
                        VAlign::Bottom => y + height - h,
                        _ => base - up,
                    };
                    self.put(o, b, f, x + ml, top + mt, cw, ch, Layer::Atom);
                    x += p.w;
                }
                Bit::Open => {
                    let Inl::Open { style, node, target, first } = &items[p.item] else { continue };
                    let parent = open.last().map_or(st, |o| o.style);
                    let shift = shift_of(style, parent, open.last().map_or(0.0, |o| o.shift));
                    let mx = if *first { style.margin[3].or0(cw) } else { 0.0 };
                    open.push(Opened { style, node: *node, target: *target, x: x + mx, slot: o.runs.len(), first: *first, shift });
                    o.runs.push(Run::Box { x: x + mx, y: 0.0, w: -1.0, h: 0.0, style: style.clone(), node: *node, target: *target, left: *first, right: false });
                    x += p.w;
                }
                Bit::Close => {
                    let Some(op) = open.pop() else { continue };
                    let Inl::Close { style, last } = &items[p.item] else { continue };
                    let right = if *last { style.margin[1].or0(cw) } else { 0.0 };
                    x += p.w;
                    self.close(o, &op, x - right, base, cw, *last);
                }
                Bit::Abs(b) => o.pending.push(Pending { x: if b.style.display == Display::Block && matches!(b.style.float, Float::None) && !any { 0.0 } else { x }, y, block: b }),
                Bit::Float(_) | Bit::Break => {}
            }
        }
        for op in open.iter() {
            self.close(o, op, x, base, cw, false);
        }
        // Boş kalan yer tutucular (zemini, kenarlığı olmayanlar) atılır
        let keep = |r: &Run| if let Run::Box { w, style, node, target, .. } = r { *w >= 0.0 && (draws(style) || *node != super::boxes::NONE || target.is_some()) } else { true };
        let mut k = 0;
        o.runs.retain(|r| {
            k += 1;
            k <= first_run || keep(r)
        });
        if st.ellipsis && st.clip_x && width > room + 0.5 {
            self.ellipsis(&mut o.runs, st, x0 + room, false);
        }
        o.first = o.first.or(Some(base));
        o.last = Some(base);
        height
    }

    /// Görünür içeriği olmayan satırdaki parçaların etkisi
    fn passive(&self, p: &Piece<'a>, items: &'a [Inl], x: f32, y: f32, open: &mut Vec<Opened<'a>>, o: &mut Body<'a>) {
        match &p.kind {
            Bit::Open => {
                if let Inl::Open { style, node, target, first } = &items[p.item] {
                    if *node != super::boxes::NONE {
                        // Boş çıpalar (<a id=x></a>) yerini korur
                        o.runs.push(Run::Box { x, y, w: 0.0, h: 0.0, style: style.clone(), node: *node, target: None, left: false, right: false });
                    }
                    open.push(Opened { style, node: *node, target: *target, x, slot: usize::MAX, first: *first, shift: 0.0 });
                }
            }
            Bit::Close => {
                open.pop();
            }
            Bit::Abs(b) => o.pending.push(Pending { x, y, block: b }),
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_text(&self, o: &mut Body<'a>, items: &'a [Inl], p: &Piece<'a>, t: &str, x: f32, base: f32, add: f32) {
        let Inl::Text { style, deco, target, node, .. } = &items[p.item] else { return };
        // Aynı öğenin art arda parçaları tek yazı olur
        if let Some(Run::Text { x: rx, base: rb, w, text, style: rs, node: rn, extra, target: rt, deco: rd }) = o.runs.last_mut()
            && Rc::ptr_eq(rs, style)
            && *rb == base
            && rt == target
            && rn == node
            && rd == deco
            && (*rx + *w - x).abs() < 0.05
            && (add == 0.0 && *extra == 0.0 || add == *extra || add == 0.0 && t != " " || *extra == 0.0 && !text.contains(' '))
        {
            text.push_str(t);
            *w += p.w + add;
            *extra = extra.max(add);
            return;
        }
        o.runs.push(Run::Text { x, base, w: p.w + add, text: String::from(t), style: style.clone(), node: *node, deco: *deco, target: *target, extra: add });
    }

    /// Satır içi öğenin bu satırdaki kutusunu tamamlar.
    fn close(&self, o: &mut Body<'a>, op: &Opened<'a>, x: f32, base: f32, cw: f32, end: bool) {
        let Some(Run::Box { y, w, h, right, left, .. }) = o.runs.get_mut(op.slot) else { return };
        let (a, d, _) = self.fonts.vertical(op.style);
        let p = self.pad(op.style, cw);
        *y = base + op.shift - a - p[0];
        *w = (x - op.x).max(0.0);
        *h = a + d + p[0] + p[2];
        *right = end;
        *left = op.first;
    }

    /// Taşan satırı "…" ile keser. `force`: sığsa da ekle (satır sınırı)
    fn ellipsis(&self, runs: &mut Vec<Run>, st: &Style, limit: f32, force: bool) {
        let dots = self.text_width(st, "…");
        let Some(line) = runs.iter().rev().find_map(|r| if let Run::Text { base, .. } = r { Some(*base) } else { None }) else { return };
        while let Some(i) = runs.iter().rposition(|r| matches!(r, Run::Text { base, .. } if *base == line)) {
            let Run::Text { x, w, text, style, .. } = &mut runs[i] else { return };
            if *x + dots > limit && *x > 0.0 {
                runs.remove(i);
                continue;
            }
            if *x + *w + if force { dots } else { 0.0 } > limit || force {
                while !text.is_empty() && *x + self.text_width(style, text) + dots > limit {
                    text.pop();
                }
                let t = text.trim_end().len();
                text.truncate(t);
                text.push('…');
                *w = self.text_width(style, text);
            }
            return;
        }
    }
}

/// Zemini, kenarlığı ya da gölgesi var mı
pub fn draws(s: &Style) -> bool {
    s.bg >> 24 != 0 || !s.layers.is_empty() || s.edges() != [0.0; 4] || !s.shadows.is_empty() || s.outline.used() > 0.0
}

/// Kenar boşlukları birbirine geçen boş blok
fn is_empty(b: &Block) -> bool {
    let s = &b.style;
    !is_root(b)
        && b.marker.is_none()
        && s.height.get(None).unwrap_or(0.0) == 0.0
        && s.min_h.get(None).unwrap_or(0.0) == 0.0
        && s.edges()[0] + s.edges()[2] == 0.0
        && s.padding[0].or0(0.0) + s.padding[2].or0(0.0) == 0.0
        && match &b.content {
            Content::Blocks(k) => k.iter().all(|k| k.style.float != Float::None || k.style.is_out_of_flow() || is_empty(k)),
            Content::Inline(i) => i.iter().all(|i| match i {
                Inl::Text { text, style, .. } => !style.space.keeps() && text.bytes().all(|b| b.is_ascii_whitespace()),
                Inl::Atom(_) | Inl::Br { .. } => false,
                _ => true,
            }),
            _ => false,
        }
}

fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fe00}'..='\u{fe0f}' | '\u{e000}'..='\u{f8ff}' | '\0'..='\u{8}' | '\u{b}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{e0000}'..='\u{10ffff}')
}

trait OwnedString {
    fn to_owned_string(&self) -> String;
}

impl OwnedString for str {
    fn to_owned_string(&self) -> String {
        String::from(self)
    }
}

enum Word<'a> {
    Slice(&'a str),
    Own(String),
}

impl Word<'_> {
    fn as_str(&self) -> &str {
        match self {
            Word::Slice(s) => s,
            Word::Own(s) => s,
        }
    }
}

enum Bit<'a> {
    Word { text: Word<'a>, brk: bool },
    Space { count: usize, keep: bool, wraps: bool },
    Open,
    Close,
    Atom(&'a Block),
    Float(&'a Block),
    Abs(&'a Block),
    Break,
}

struct Piece<'a> {
    item: usize,
    w: f32,
    kind: Bit<'a>,
}

/// Satır dizilirken açık olan satır içi öğe
struct Opened<'a> {
    style: &'a Rc<Style>,
    node: NodeId,
    target: Option<Target>,
    x: f32,
    /// `runs` içindeki yer tutucu
    slot: usize,
    first: bool,
    /// Taban çizgisi kayması (aşağı +)
    shift: f32,
}

struct Item<'a> {
    block: &'a Block,
    /// Ana eksendeki kenarlık kutusu
    main: f32,
    base: f32,
    min: f32,
    max: f32,
    cross: f32,
    m: [f32; 4],
    auto: [bool; 4],
    frozen: bool,
}

struct Placed<'a> {
    block: &'a Block,
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
}

struct Placement<'a> {
    cols: Vec<Track>,
    rows: Vec<Track>,
    items: Vec<Placed<'a>>,
    /// Daraltılan boş sütunlar
    hollow: Vec<usize>,
}

fn split_lines(items: &[Item], w: f32, gap: f32, wrap: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut from, mut used) = (0, 0.0);
    for (i, it) in items.iter().enumerate() {
        let size = it.base.min(it.max).max(it.min) + it.m[1] + it.m[3];
        if wrap && i > from && used + gap + size > w + 0.02 {
            out.push((from, i));
            (from, used) = (i, 0.0);
        }
        used += size + if i > from { gap } else { 0.0 };
    }
    if from < items.len() {
        out.push((from, items.len()));
    }
    out
}

/// Esnek uzunlukların çözümü (CSS Flexbox 9.7)
fn resolve_flex(items: &mut [Item], room: f32, col: bool) {
    let margins = |i: &Item| if col { i.m[0] + i.m[2] } else { i.m[1] + i.m[3] };
    let hypo: f32 = items.iter().map(|i| i.base.min(i.max).max(i.min) + margins(i)).sum();
    let grow = hypo < room;
    for i in items.iter_mut() {
        let h = i.base.min(i.max).max(i.min);
        let k = if grow { i.block.style.grow } else { i.block.style.shrink };
        i.main = h;
        i.frozen = k == 0.0 || if grow { i.base > h } else { i.base < h };
    }
    for _ in 0..items.len() + 1 {
        if items.iter().all(|i| i.frozen) {
            break;
        }
        let free = room - items.iter().map(|i| margins(i) + if i.frozen { i.main } else { i.base }).sum::<f32>();
        let live = || items.iter().filter(|i| !i.frozen);
        let factor: f32 = live().map(|i| if grow { i.block.style.grow } else { i.block.style.shrink * i.base }).sum();
        let sum: f32 = live().map(|i| if grow { i.block.style.grow } else { i.block.style.shrink }).sum();
        let free = if sum < 1.0 { free * sum } else { free };
        let mut violation = 0.0;
        for i in items.iter_mut().filter(|i| !i.frozen) {
            let k = if grow { i.block.style.grow } else { i.block.style.shrink * i.base };
            let t = if factor > 0.0 { i.base + free * k / factor } else { i.base };
            i.main = t.min(i.max).max(i.min);
            i.cross = i.main - t; // geçici: ihlal
            violation += i.cross;
        }
        for i in items.iter_mut().filter(|i| !i.frozen) {
            i.frozen = if violation.abs() < 0.001 { true } else if violation > 0.0 { i.cross > 0.0 } else { i.cross < 0.0 };
        }
    }
}

/// Boş alanın dağılımı: (baştaki boşluk, öğeler arası ek)
fn distribute(p: Place, free: f32, n: usize) -> (f32, f32) {
    let k = n as f32;
    match p {
        Place::Center => (free / 2.0, 0.0),
        Place::End => (free, 0.0),
        Place::Between if n > 1 && free > 0.0 => (0.0, free / (k - 1.0)),
        Place::Around if n > 0 && free > 0.0 => (free / k / 2.0, free / k),
        Place::Evenly if n > 0 && free > 0.0 => (free / (k + 1.0), free / (k + 1.0)),
        _ => (0.0, 0.0),
    }
}

#[derive(Clone, Copy, Default)]
struct Col {
    min: f32,
    max: f32,
    pct: f32,
    fixed: Option<f32>,
}

/// Otomatik tablo yerleşimi: sütunlara `room`'u paylaştırır.
fn share_columns(cols: &[Col], room: f32) -> Vec<f32> {
    let mut w: Vec<f32> = cols.iter().map(|c| c.min).collect();
    // Yüzdeli sütunlar
    let mut left = 1.0f32;
    for (i, c) in cols.iter().enumerate() {
        if c.pct > 0.0 {
            let p = c.pct.min(left);
            left -= p;
            w[i] = w[i].max(p * room);
        }
    }
    // Sabitler, sonra içerik: en dardan en genişe orantılı büyüme
    for pass in 0..2 {
        let free = room - w.iter().sum::<f32>();
        let want = |i: usize| -> f32 {
            let c = &cols[i];
            if c.pct == 0.0 && c.fixed.is_some() == (pass == 0) { (c.max - w[i]).max(0.0) } else { 0.0 }
        };
        let wants: Vec<f32> = (0..cols.len()).map(want).collect();
        let sum: f32 = wants.iter().sum();
        if free > 0.0 && sum > 0.0 {
            let k = (free / sum).min(1.0);
            w.iter_mut().zip(&wants).for_each(|(w, d)| *w += d * k);
        }
    }
    // Kalan: içerik sütunlarına en geniş hâlleriyle orantılı
    let free = room - w.iter().sum::<f32>();
    if free > 0.01 && !cols.is_empty() {
        let auto = cols.iter().any(|c| c.pct == 0.0 && c.fixed.is_none());
        let fixed = cols.iter().any(|c| c.pct == 0.0);
        let takes = |c: &Col| if auto { c.pct == 0.0 && c.fixed.is_none() } else { !fixed || c.pct == 0.0 };
        let sum: f32 = cols.iter().filter(|c| takes(c)).map(|c| c.max.max(1.0)).sum();
        w.iter_mut().zip(cols).filter(|(_, c)| takes(c)).for_each(|(w, c)| *w += free * c.max.max(1.0) / sum);
    }
    w
}
