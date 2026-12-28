//! Grafik tarayıcının stil motoru: stil sayfaları, basamaklama (cascade),
//! kalıtım, değişkenler (`var()`), `calc()`, ortam sorguları ve her öğenin
//! hesaplanmış [`Style`]'ı.
//!
//! Uzunluklar piksele çevrilir; yüzdeler yerleşimde çözülmek üzere [`Len`]
//! içinde taşınır.

use alloc::borrow::Cow;
use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::motion::{self, Ease, Frames, Motion, Motions, Raw};
use super::css::{Align, Case};
use super::html::{Document, Kind, NodeId};
use super::fonts::{self, Names};
use super::selector::{self, Generated, HTML, Order, Selector, Tree, split_top};
use super::{color, num};

// ───────────────────────────── Uzunluklar ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LenKind {
    Auto,
    Fixed,
    MinContent,
    MaxContent,
    FitContent,
}

/// `px + %pct`, istenirse alt/üst sınırlı (`min()`, `max()`, `clamp()`)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Len {
    pub kind: LenKind,
    pub px: f32,
    /// 1.0 = %100
    pub pct: f32,
    pub lo: f32,
    pub hi: f32,
}

impl Len {
    pub const AUTO: Len = Len { kind: LenKind::Auto, ..Len::px(0.0) };
    pub const ZERO: Len = Len::px(0.0);

    pub const fn px(v: f32) -> Len {
        Len { kind: LenKind::Fixed, px: v, pct: 0.0, lo: f32::MIN, hi: f32::MAX }
    }

    pub const fn pct(v: f32) -> Len {
        Len { pct: v, ..Len::px(0.0) }
    }

    pub fn is_auto(&self) -> bool {
        self.kind == LenKind::Auto
    }

    /// Yüzde `base`'e göre çözülür; auto, içerik ölçüleri ve tabansız yüzdeler None
    pub fn get(&self, base: Option<f32>) -> Option<f32> {
        if self.kind != LenKind::Fixed {
            return None;
        }
        let p = if self.pct != 0.0 { self.pct * base? } else { 0.0 };
        Some((self.px + p).min(self.hi).max(self.lo))
    }

    /// auto → 0
    pub fn or0(&self, base: f32) -> f32 {
        self.get(Some(base)).unwrap_or(0.0)
    }
}

/// Göreli birimlerin tabanı
#[derive(Debug, Clone, Copy)]
pub struct Units {
    pub em: f32,
    pub rem: f32,
    pub vw: f32,
    pub vh: f32,
}

#[derive(Clone, Copy)]
enum Val {
    Num(f32),
    Len(Len),
}

fn dimension(s: &str, u: &Units) -> Option<Val> {
    let b = s.as_bytes();
    let mut e = b.iter().position(|c| !(c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'+' | b'e'))).unwrap_or(b.len());
    // "2em": e bir üs değil birimin başı
    if let Some(p) = s[..e].find('e')
        && !b.get(p + 1).is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+') && b.get(p + 2).is_some_and(|c| c.is_ascii_digit()))
    {
        e = p;
    }
    let n = num::parse(&s[..e])?;
    let px = |k: f32| Some(Val::Len(Len::px(num::clamp(n * k, -1.0e7, 1.0e7))));
    match &s[e..] {
        "" => Some(Val::Num(n)),
        "%" => Some(Val::Len(Len::pct(n / 100.0))),
        "px" => px(1.0),
        "em" => px(u.em),
        "rem" => px(u.rem),
        "ex" | "ch" => px(u.em * 0.5),
        "lh" => px(u.em * 1.2),
        "pt" => px(4.0 / 3.0),
        "pc" => px(16.0),
        "in" => px(96.0),
        "cm" => px(96.0 / 2.54),
        "mm" => px(96.0 / 25.4),
        "q" => px(96.0 / 101.6),
        "vw" | "svw" | "lvw" | "dvw" | "vi" | "cqw" | "cqi" => px(u.vw / 100.0),
        "vh" | "svh" | "lvh" | "dvh" | "vb" | "cqh" | "cqb" => px(u.vh / 100.0),
        "vmin" => px(u.vw.min(u.vh) / 100.0),
        "vmax" => px(u.vw.max(u.vh) / 100.0),
        _ => None,
    }
}

/// `calc()` ve benzerleri: özyinelemeli iniş
struct Calc<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
    u: &'a Units,
    depth: usize,
}

impl Calc<'_> {
    fn ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn sum(&mut self) -> Option<Val> {
        let mut a = self.product()?;
        loop {
            self.ws();
            let op = match self.s.get(self.i) {
                Some(c @ (b'+' | b'-')) => *c,
                _ => return Some(a),
            };
            self.i += 1;
            let b = self.product()?;
            let k = if op == b'-' { -1.0 } else { 1.0 };
            a = match (a, b) {
                (Val::Num(x), Val::Num(y)) => Val::Num(x + k * y),
                (Val::Len(x), Val::Len(y)) => Val::Len(add(x, scale(y, k))),
                // 0 + 10px
                (Val::Num(x), Val::Len(y)) if x == 0.0 => Val::Len(scale(y, k)),
                (Val::Len(x), Val::Num(y)) if y == 0.0 => Val::Len(x),
                _ => return None,
            };
        }
    }

    fn product(&mut self) -> Option<Val> {
        let mut a = self.atom()?;
        loop {
            self.ws();
            let op = match self.s.get(self.i) {
                Some(c @ (b'*' | b'/')) => *c,
                _ => return Some(a),
            };
            self.i += 1;
            let b = self.atom()?;
            a = match (a, b, op) {
                (Val::Num(x), Val::Num(y), b'*') => Val::Num(x * y),
                (Val::Len(x), Val::Num(y), b'*') | (Val::Num(y), Val::Len(x), b'*') => Val::Len(scale(x, y)),
                (Val::Num(x), Val::Num(y), _) if y != 0.0 => Val::Num(x / y),
                (Val::Len(x), Val::Num(y), _) if y != 0.0 => Val::Len(scale(x, 1.0 / y)),
                _ => return None,
            };
        }
    }

    fn atom(&mut self) -> Option<Val> {
        self.ws();
        let from = self.i;
        self.depth += 1;
        if self.depth > 24 {
            return None;
        }
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'-') {
            self.i += 1;
        }
        let name = &self.src[from..self.i];
        if self.s.get(self.i) == Some(&b'(') {
            self.i += 1;
            let mut args = alloc::vec![self.sum()?];
            loop {
                self.ws();
                match self.s.get(self.i) {
                    Some(b',') => {
                        self.i += 1;
                        args.push(self.sum()?);
                    }
                    Some(b')') => {
                        self.i += 1;
                        break;
                    }
                    _ => return None,
                }
            }
            self.depth -= 1;
            return function(name, &args);
        }
        self.i = from;
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'%') || matches!(c, b'-' | b'+') && (self.i == from || self.s[self.i - 1] == b'e' && self.s.get(self.i + 1).is_some_and(|d| d.is_ascii_digit()))) {
            self.i += 1;
        }
        self.depth -= 1;
        match &self.src[from..self.i] {
            "pi" => Some(Val::Num(core::f32::consts::PI)),
            "infinity" => Some(Val::Num(1.0e7)),
            s => dimension(s, self.u),
        }
    }
}

fn scale(a: Len, k: f32) -> Len {
    let (lo, hi) = if k < 0.0 { (a.hi, a.lo) } else { (a.lo, a.hi) };
    let lim = |v: f32| if v == f32::MIN || v == f32::MAX { if k < 0.0 { -v } else { v } } else { v * k };
    Len { kind: a.kind, px: a.px * k, pct: a.pct * k, lo: lim(lo), hi: lim(hi) }
}

fn add(a: Len, b: Len) -> Len {
    // Sınırlar ancak öteki taraf düz pikselse kesin taşınabilir
    let shift = |v: f32, d: f32| if v == f32::MIN || v == f32::MAX { v } else { v + d };
    let (l, d) = if b.pct == 0.0 { (a, b.px) } else { (b, a.px) };
    Len { kind: LenKind::Fixed, px: a.px + b.px, pct: a.pct + b.pct, lo: shift(l.lo, d), hi: shift(l.hi, d) }
}

fn function(name: &str, a: &[Val]) -> Option<Val> {
    if let Some(n) = a.iter().map(|v| if let Val::Num(n) = v { Some(*n) } else { None }).collect::<Option<Vec<f32>>>() {
        return Some(Val::Num(match name {
            "" | "calc" | "-webkit-calc" => n[0],
            "min" => n.iter().copied().fold(f32::MAX, f32::min),
            "max" => n.iter().copied().fold(f32::MIN, f32::max),
            "clamp" if n.len() == 3 => n[1].min(n[2]).max(n[0]),
            "abs" => n[0].max(-n[0]),
            _ => return None,
        }));
    }
    let l = a.iter().map(|v| match v {
        Val::Len(l) => Some(*l),
        Val::Num(0.0) => Some(Len::ZERO),
        Val::Num(_) => None,
    });
    let l: Vec<Len> = l.collect::<Option<_>>()?;
    let bound = |a: Len, b: Len, max: bool| -> Len {
        if a.pct == 0.0 && b.pct == 0.0 {
            let (x, y) = (a.get(None).unwrap_or(0.0), b.get(None).unwrap_or(0.0));
            return Len::px(if max { x.max(y) } else { x.min(y) });
        }
        // Yüzdeli taraf değişken, öteki sınır
        let (v, l) = if a.pct != 0.0 { (a, b.px) } else { (b, a.px) };
        if max { Len { lo: v.lo.max(l), ..v } } else { Len { hi: v.hi.min(l), ..v } }
    };
    Some(Val::Len(match name {
        "" | "calc" | "-webkit-calc" => l[0],
        "min" => l[1..].iter().fold(l[0], |a, b| bound(a, *b, false)),
        "max" => l[1..].iter().fold(l[0], |a, b| bound(a, *b, true)),
        "clamp" if l.len() == 3 => bound(bound(l[1], l[2], false), l[0], true),
        _ => return None,
    }))
}

fn value(s: &str, u: &Units) -> Option<Val> {
    let s = s.trim();
    if s.contains('(') {
        let mut c = Calc { s: s.as_bytes(), src: s, i: 0, u, depth: 0 };
        let v = c.sum()?;
        c.ws();
        return (c.i == s.len()).then_some(v);
    }
    dimension(s, u)
}

/// Uzunluk ya da yüzde (birimsiz yalnızca 0)
fn length(s: &str, u: &Units) -> Option<Len> {
    match value(s, u)? {
        Val::Len(l) => Some(l),
        Val::Num(0.0) => Some(Len::ZERO),
        Val::Num(_) => None,
    }
}

fn size(s: &str, u: &Units) -> Option<Len> {
    let kind = match s {
        "auto" | "none" | "normal" => LenKind::Auto,
        "min-content" | "-webkit-min-content" => LenKind::MinContent,
        "max-content" | "-webkit-max-content" | "intrinsic" => LenKind::MaxContent,
        "fit-content" | "-moz-fit-content" | "-webkit-fit-content" => LenKind::FitContent,
        "-webkit-fill-available" | "stretch" => return Some(Len::pct(1.0)),
        s if s.starts_with("fit-content(") => LenKind::FitContent,
        _ => return length(s, u),
    };
    Some(Len { kind, ..Len::ZERO })
}

fn number(s: &str, u: &Units) -> Option<f32> {
    match value(s, u)? {
        Val::Num(n) => Some(n),
        Val::Len(_) => None,
    }
}

// ───────────────────────────── Hesaplanmış stil ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    None,
    Contents,
    Inline,
    InlineBlock,
    Block,
    FlowRoot,
    ListItem,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    InlineTable,
    /// Gövde, başlık, altlık
    RowGroup,
    HeadGroup,
    FootGroup,
    Row,
    Cell,
    Caption,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Float {
    None,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    Sans,
    Serif,
    Mono,
    /// Larp arayüzünün yazı tipi
    Ui,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    None,
    Solid,
    Dashed,
    Dotted,
    Double,
    /// inset, groove: üst/sol koyu
    Inset,
    Outset,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    Normal,
    Times(f32),
    Px(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VAlign {
    Baseline,
    Sub,
    Super,
    Top,
    Middle,
    Bottom,
    TextTop,
    TextBottom,
    Shift(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Normal,
    Nowrap,
    Pre,
    PreWrap,
    PreLine,
}

impl Space {
    pub fn keeps(self) -> bool {
        matches!(self, Space::Pre | Space::PreWrap)
    }
    pub fn wraps(self) -> bool {
        !matches!(self, Space::Nowrap | Space::Pre)
    }
}

/// Kutu hizalaması (justify-*, align-*)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// self için: kaptan al
    Auto,
    Normal,
    Start,
    Center,
    End,
    Stretch,
    Baseline,
    Between,
    Around,
    Evenly,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub width: f32,
    pub line: Line,
    /// None: yazı rengi
    pub color: Option<u32>,
}

impl Edge {
    const NONE: Edge = Edge { width: 3.0, line: Line::None, color: None };

    pub fn used(&self) -> f32 {
        if self.line == Line::None { 0.0 } else { self.width }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub color: u32,
    pub at: Option<Len>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Picture {
    None,
    Url(String),
    /// Açı: derece, 0 yukarı, saat yönü; `corner`: köşeye doğru (x, y yönü)
    Linear { angle: f32, corner: Option<(f32, f32)>, stops: Vec<Stop>, repeat: bool },
    Radial { circle: bool, at: (Len, Len), stops: Vec<Stop>, repeat: bool },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BgSize {
    Cover,
    Contain,
    Size(Len, Len),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub picture: Picture,
    pub pos: (Len, Len),
    pub size: BgSize,
    pub repeat: (bool, bool),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Option<u32>,
    /// Kutunun içine düşen gölge
    pub inset: bool,
}

/// Izgara izi: en az, en çok
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Track {
    Size(Len),
    /// minmax(en az, en çok)
    MinMax(Len, Len),
    /// (en az, kesir)
    Fr(Len, f32),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tracks {
    pub list: Vec<Track>,
    /// repeat(auto-fill/auto-fit, …): (eklenme yeri, izler, boş izler daraltılsın mı)
    pub auto: Option<(usize, Vec<Track>, bool)>,
    /// (çizgi adı, 0'dan çizgi sırası)
    pub names: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum GridLine {
    #[default]
    Auto,
    Line(i32),
    Span(usize),
    Name(String),
}

/// Izgara özellikleri (çoğu öğede öntanımlı kalır)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Grid {
    pub cols: Tracks,
    pub rows: Tracks,
    pub auto_cols: Vec<Track>,
    pub auto_rows: Vec<Track>,
    pub flow_col: bool,
    /// Satır satır alan adları
    pub areas: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    None,
    Disc,
    Circle,
    Square,
    /// '1', 'a', 'A', 'i', 'I'
    Number(char),
    /// Başında sıfır olan sayı
    Zero,
    Open,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    // Kalıtılanlar
    pub color: u32,
    pub family: Family,
    /// Sayfanın yazı tipi ([`fonts::get`]); 0: yok. `family` yedeğidir.
    pub web: u16,
    pub font_size: f32,
    /// Yazı tipi yalnızca `monospace`: göreli boyutlar 13/16 oranında küçüktür
    pub small_mono: bool,
    pub weight: u16,
    pub italic: bool,
    pub line_height: LineHeight,
    pub letter: f32,
    pub word: f32,
    pub align: Align,
    /// `<center>`, align=center: blok çocuklar da hizalanır
    pub align_blocks: bool,
    pub justify: bool,
    pub indent: Len,
    pub case: Case,
    pub space: Space,
    /// Taşan sözcük her yerden bölünebilir
    pub break_word: bool,
    pub break_all: bool,
    pub hidden: bool,
    pub marker: Marker,
    pub marker_inside: bool,
    pub collapse: bool,
    pub spacing: (f32, f32),
    pub caption_bottom: bool,
    pub empty_hide: bool,
    /// Pencere olayları: none ise tıklama alttakine geçer
    pub inert: bool,
    /// SVG dolgu rengi (sayfa kurallarından)
    pub fill: Option<u32>,
    /// Form denetimlerinin vurgu rengi
    pub accent: Option<u32>,
    /// `-webkit-text-fill-color`: yazının rengi (`color`'dan ayrıysa)
    pub ink: Option<u32>,
    pub vars: Rc<BTreeMap<String, String>>,

    // Kalıtılmayanlar
    pub display: Display,
    pub position: Position,
    pub float: Float,
    pub clear: (bool, bool),
    pub inset: [Len; 4],
    pub z: Option<i32>,
    pub width: Len,
    pub height: Len,
    pub min_w: Len,
    pub min_h: Len,
    pub max_w: Len,
    pub max_h: Len,
    pub border_box: bool,
    pub aspect: Option<f32>,
    /// Üst, sağ, alt, sol
    pub margin: [Len; 4],
    pub padding: [Len; 4],
    pub border: [Edge; 4],
    /// Sol üst, sağ üst, sağ alt, sol alt
    pub radius: [Len; 4],
    pub outline: Edge,
    pub bg: u32,
    pub layers: Rc<Vec<Layer>>,
    pub shadows: Rc<Vec<Shadow>>,
    /// `::placeholder` yazısının ya da ilerleme çubuğunun dolu bölümünün rengi
    pub tint: Option<u32>,
    /// `appearance: none`: onay kutusu ve listenin hazır görünümü çizilmez
    pub plain: bool,
    pub opacity: f32,
    pub clip_x: bool,
    pub clip_y: bool,
    /// overflow: auto/scroll
    pub scroll_x: bool,
    pub scroll_y: bool,
    pub ellipsis: bool,
    pub line_clamp: Option<usize>,
    /// Bu öğenin çizdiği (kalıtılmaz ama satır içi torunlara yayılır)
    pub underline: bool,
    pub strike: bool,
    pub overline: bool,
    pub deco_color: Option<u32>,
    pub valign: VAlign,
    pub fit: Fit,
    pub fit_pos: (Len, Len),
    /// Resim büyütülürken pikseller yumuşatılmaz
    pub pixelated: bool,
    /// Kutuyu yalnızca kaydıran dönüşüm
    pub shift: (Len, Len),
    /// Döndüren, büyüten ya da eğen dönüşüm
    pub turn: Option<Rc<Turn>>,
    pub origin: (Len, Len),
    /// `transform`, `translate`, `rotate`, `scale`: birleşimleri `shift` ve `turn`dür
    pub moves: Option<Rc<Moves>>,
    /// Geçiş ve animasyon tanımları
    pub motion: Option<Rc<Motion>>,
    /// Dönüşümü ya da saydamlığı canlandırılıyor: kendi katmanında çizilir
    pub lifted: Option<motion::Key>,
    /// Çizilmeyecek hâle getiren dönüşüm (scale(0) gibi) ya da maske
    pub vanish: bool,
    pub masked: bool,
    /// `filter: blur()`: yalnızca kutunun zeminine uygulanır
    pub blur: f32,
    /// `background-clip: text`: zemin yalnızca yazının içinde görünür
    pub bg_text: bool,

    pub flex_col: bool,
    pub reverse: bool,
    pub wrap: bool,
    pub wrap_reverse: bool,
    pub grow: f32,
    pub shrink: f32,
    pub basis: Len,
    pub order: i32,
    pub gap: (Len, Len),
    pub justify_content: Place,
    pub align_content: Place,
    pub align_items: Place,
    pub align_self: Place,
    pub justify_items: Place,
    pub justify_self: Place,
    pub grid: Rc<Grid>,
    /// Satır başı, sütun başı, satır sonu, sütun sonu
    pub area: Rc<[GridLine; 4]>,
    pub columns: Option<usize>,
    pub fixed_table: bool,
    /// ::before/::after içeriği
    pub content: Option<String>,
    /// `counter-reset`, `counter-increment`, `counter-set` (ad, değer)
    pub counters: Option<Rc<[Vec<(String, i32)>; 3]>>,
    /// `content-visibility: visible` (yalnızca `::details-content` için)
    pub reveal: bool,
    /// Kapalı `<details>`: doğrudan içindeki metin gizlidir
    pub shut: bool,
}

/// Dönüşüm: doğrusal bölüm ile öteleme. Öteleme kutunun boyutuna bağlı
/// olabilir (`translate(-50%)`): sabit + genişlik katı + yükseklik katı.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub m: [f32; 4],
    pub t: (f32, f32),
    pub w: (f32, f32),
    pub h: (f32, f32),
}

impl Turn {
    pub const ID: Turn = Turn { m: [1.0, 0.0, 0.0, 1.0], t: (0.0, 0.0), w: (0.0, 0.0), h: (0.0, 0.0) };

    fn vector(&self, x: f32, y: f32) -> (f32, f32) {
        (self.m[0] * x + self.m[2] * y, self.m[1] * x + self.m[3] * y)
    }

    /// Ardına öteleme ekler
    pub fn slide(&mut self, x: Len, y: Len) {
        let add = |a: (f32, f32), b: (f32, f32)| (a.0 + b.0, a.1 + b.1);
        self.t = add(self.t, self.vector(x.px, y.px));
        self.w = add(self.w, self.vector(x.pct, 0.0));
        self.h = add(self.h, self.vector(0.0, y.pct));
    }

    /// Ardına başka bir dönüşüm ekler
    pub fn join(&mut self, o: &Turn) {
        let add = |a: (f32, f32), b: (f32, f32)| (a.0 + b.0, a.1 + b.1);
        self.t = add(self.t, self.vector(o.t.0, o.t.1));
        self.w = add(self.w, self.vector(o.w.0, o.w.1));
        self.h = add(self.h, self.vector(o.h.0, o.h.1));
        self.apply(o.m);
    }

    /// Ardına doğrusal dönüşüm ekler
    pub fn apply(&mut self, o: [f32; 4]) {
        let (x, y) = (self.vector(o[0], o[1]), self.vector(o[2], o[3]));
        self.m = [x.0, x.1, y.0, y.1];
    }

    /// Kutunun boyutuna göre öteleme
    pub fn offset(&self, w: f32, h: f32) -> (f32, f32) {
        (self.t.0 + self.w.0 * w + self.h.0 * h, self.t.1 + self.w.1 * w + self.h.1 * h)
    }
}

/// `transform` işlevi; açılar radyan
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Slide(Len, Len),
    Scale(f32, f32),
    Spin(f32),
    /// Yatay ya da dikey eksende dönüş: derinlik olmadığından yalnızca daralma
    Tilt(bool, f32),
    Skew(f32, f32),
    Flat(Turn),
}

impl Op {
    fn add(&self, m: &mut Turn) {
        let tan = |a: f32| num::sin(a) / num::cos(a);
        match self {
            Op::Slide(x, y) => m.slide(*x, *y),
            Op::Scale(x, y) => m.apply([*x, 0.0, 0.0, *y]),
            Op::Spin(a) => m.apply([num::cos(*a), num::sin(*a), -num::sin(*a), num::cos(*a)]),
            Op::Tilt(true, a) => m.apply([1.0, 0.0, 0.0, num::cos(*a)]),
            Op::Tilt(false, a) => m.apply([num::cos(*a), 0.0, 0.0, 1.0]),
            Op::Skew(x, y) => m.apply([1.0, tan(*y), tan(*x), 1.0]),
            Op::Flat(t) => m.join(t),
        }
    }

    /// Bütün işlevlerin birleşimi
    pub fn flat(l: &[Op]) -> Op {
        let mut m = Turn::ID;
        l.iter().for_each(|o| o.add(&mut m));
        Op::Flat(m)
    }

    /// Aynı türün etkisiz değeri
    pub fn still(&self) -> Op {
        match self {
            Op::Slide(..) => Op::Slide(Len::ZERO, Len::ZERO),
            Op::Scale(..) => Op::Scale(1.0, 1.0),
            Op::Spin(_) => Op::Spin(0.0),
            Op::Tilt(x, _) => Op::Tilt(*x, 0.0),
            Op::Skew(..) => Op::Skew(0.0, 0.0),
            Op::Flat(_) => Op::Flat(Turn::ID),
        }
    }

    /// Aynı türden iki işlevin arası
    pub fn mix(&self, o: &Op, t: f32) -> Option<Op> {
        let f = |a: f32, b: f32| a + (b - a) * t;
        let len = |a: &Len, b: &Len| Len { px: f(a.px, b.px), pct: f(a.pct, b.pct), ..Len::ZERO };
        let two = |a: (f32, f32), b: (f32, f32)| (f(a.0, b.0), f(a.1, b.1));
        Some(match (self, o) {
            (Op::Slide(a, b), Op::Slide(c, d)) => Op::Slide(len(a, c), len(b, d)),
            (Op::Scale(a, b), Op::Scale(c, d)) => Op::Scale(f(*a, *c), f(*b, *d)),
            (Op::Spin(a), Op::Spin(b)) => Op::Spin(f(*a, *b)),
            (Op::Tilt(x, a), Op::Tilt(y, b)) if x == y => Op::Tilt(*x, f(*a, *b)),
            (Op::Skew(a, b), Op::Skew(c, d)) => Op::Skew(f(*a, *c), f(*b, *d)),
            (Op::Flat(a), Op::Flat(b)) => Op::Flat(Turn { m: core::array::from_fn(|i| f(a.m[i], b.m[i])), t: two(a.t, b.t), w: two(a.w, b.w), h: two(a.h, b.h) }),
            _ => return None,
        })
    }
}

/// Dönüşüm özelliklerinin ayrı ayrı değerleri
#[derive(Debug, Clone, PartialEq)]
pub struct Moves {
    pub translate: (Len, Len),
    pub rotate: f32,
    pub scale: (f32, f32),
    pub transform: Vec<Op>,
}

impl Default for Moves {
    fn default() -> Moves {
        Moves { translate: (Len::ZERO, Len::ZERO), rotate: 0.0, scale: (1.0, 1.0), transform: Vec::new() }
    }
}

impl Styles {
    /// Canlandırılan öğenin yeni stilini yazar.
    pub fn put(&mut self, (n, part): motion::Key, s: Rc<Style>) {
        match part {
            0 => self.nodes[n] = Some(s),
            1 => drop(self.before.insert(n, s)),
            _ => drop(self.after.insert(n, s)),
        }
    }
}

impl Style {
    fn moves_mut(&mut self) -> &mut Moves {
        Rc::make_mut(self.moves.get_or_insert_with(Rc::default))
    }

    fn motion_mut(&mut self) -> &mut Motion {
        Rc::make_mut(self.motion.get_or_insert_with(Rc::default))
    }

    /// Dönüşüm özelliklerini birleştirir.
    pub fn settle(&mut self) {
        (self.shift, self.turn) = ((Len::ZERO, Len::ZERO), None);
        let none = Moves::default();
        let p = match &self.moves {
            Some(p) => &**p,
            None if self.lifted.is_some() => &none,
            None => return,
        };
        let mut m = Turn::ID;
        m.slide(p.translate.0, p.translate.1);
        if p.rotate != 0.0 {
            let (s, c) = (num::sin(p.rotate), num::cos(p.rotate));
            m.apply([c, s, -s, c]);
        }
        m.apply([p.scale.0, 0.0, 0.0, p.scale.1]);
        p.transform.iter().for_each(|o| o.add(&mut m));
        if m.m == Turn::ID.m && self.lifted.is_none() {
            self.shift = (Len { pct: m.w.0, ..Len::px(m.t.0) }, Len { pct: m.h.1, ..Len::px(m.t.1) });
        } else {
            self.turn = Some(Rc::new(m));
        }
    }

    /// Dönüşümü var mı
    pub fn moved(&self) -> bool {
        self.turn.is_some() || self.shift != (Len::ZERO, Len::ZERO)
    }

    pub fn initial() -> Style {
        const Z: Len = Len::ZERO;
        const A: Len = Len::AUTO;
        Style {
            color: 0xff00_0000,
            family: Family::Serif,
            web: 0,
            font_size: 16.0,
            small_mono: false,
            weight: 400,
            italic: false,
            line_height: LineHeight::Normal,
            letter: 0.0,
            word: 0.0,
            align: Align::Left,
            align_blocks: false,
            justify: false,
            indent: Z,
            case: Case::None,
            space: Space::Normal,
            break_word: false,
            break_all: false,
            hidden: false,
            marker: Marker::Disc,
            marker_inside: false,
            collapse: false,
            spacing: (0.0, 0.0),
            caption_bottom: false,
            empty_hide: false,
            inert: false,
            vars: Rc::default(),
            display: Display::Inline,
            position: Position::Static,
            float: Float::None,
            clear: (false, false),
            inset: [A; 4],
            z: None,
            width: A,
            height: A,
            min_w: A,
            min_h: A,
            max_w: A,
            max_h: A,
            border_box: false,
            aspect: None,
            margin: [Z; 4],
            padding: [Z; 4],
            border: [Edge::NONE; 4],
            radius: [Z; 4],
            outline: Edge::NONE,
            bg: 0,
            layers: Rc::default(),
            shadows: Rc::new(Vec::new()),
            tint: None,
            plain: false,
            accent: None,
            ink: None,
            fill: None,
            opacity: 1.0,
            clip_x: false,
            clip_y: false,
            scroll_x: false,
            scroll_y: false,
            ellipsis: false,
            line_clamp: None,
            underline: false,
            strike: false,
            overline: false,
            deco_color: None,
            valign: VAlign::Baseline,
            fit: Fit::Fill,
            fit_pos: (Len::pct(0.5), Len::pct(0.5)),
            pixelated: false,
            shift: (Z, Z),
            turn: None,
            origin: (Len::pct(0.5), Len::pct(0.5)),
            moves: None,
            motion: None,
            lifted: None,
            vanish: false,
            masked: false,
            blur: 0.0,
            bg_text: false,
            flex_col: false,
            reverse: false,
            wrap: false,
            wrap_reverse: false,
            grow: 0.0,
            shrink: 1.0,
            basis: A,
            order: 0,
            gap: (Z, Z),
            justify_content: Place::Normal,
            align_content: Place::Normal,
            align_items: Place::Normal,
            align_self: Place::Auto,
            justify_items: Place::Normal,
            justify_self: Place::Auto,
            grid: Rc::default(),
            area: Rc::default(),
            columns: None,
            fixed_table: false,
            content: None,
            counters: None,
            reveal: false,
            shut: false,
        }
    }

    /// Kalıtılan özellikleri `self`'ten, ötekileri başlangıç değerinden alır.
    pub fn child(&self) -> Style {
        Style {
            color: self.color,
            family: self.family,
            font_size: self.font_size,
            small_mono: self.small_mono,
            web: self.web,
            weight: self.weight,
            italic: self.italic,
            line_height: self.line_height,
            letter: self.letter,
            word: self.word,
            align: self.align,
            align_blocks: self.align_blocks,
            justify: self.justify,
            indent: self.indent,
            case: self.case,
            space: self.space,
            break_word: self.break_word,
            break_all: self.break_all,
            hidden: self.hidden,
            marker: self.marker,
            marker_inside: self.marker_inside,
            collapse: self.collapse,
            spacing: self.spacing,
            caption_bottom: self.caption_bottom,
            empty_hide: self.empty_hide,
            inert: self.inert,
            accent: self.accent,
            ink: self.ink,
            fill: self.fill,
            vars: self.vars.clone(),
            ..Style::initial()
        }
    }

    pub fn bold(&self) -> bool {
        self.weight >= 600
    }

    pub fn is_out_of_flow(&self) -> bool {
        matches!(self.position, Position::Absolute | Position::Fixed)
    }

    pub fn is_positioned(&self) -> bool {
        self.position != Position::Static
    }

    /// Kenarlık genişlikleri
    pub fn edges(&self) -> [f32; 4] {
        self.border.map(|e| e.used())
    }
}

// ───────────────────────────── Bildirimler ─────────────────────────────

/// Tanınan özellikler (sıralı)
static PROPS: &[&str] = &[
    "-webkit-box-orient", "-webkit-line-clamp", "-webkit-mask", "-webkit-mask-image", "-webkit-text-fill-color", "accent-color", "align-content", "align-items", "align-self",
    "all", "animation", "animation-delay", "animation-direction", "animation-duration", "animation-fill-mode", "animation-iteration-count", "animation-name",
    "animation-play-state", "animation-timing-function", "appearance", "aspect-ratio", "background", "background-clip", "background-color", "background-image",
    "background-position", "background-position-x", "background-position-y", "background-repeat", "background-size", "border", "border-block", "border-bottom",
    "border-bottom-color", "border-bottom-left-radius", "border-bottom-right-radius", "border-bottom-style", "border-bottom-width", "border-collapse", "border-color",
    "border-inline", "border-left", "border-left-color", "border-left-style", "border-left-width", "border-radius", "border-right", "border-right-color", "border-right-style",
    "border-right-width", "border-spacing", "border-style", "border-top", "border-top-color", "border-top-left-radius", "border-top-right-radius", "border-top-style",
    "border-top-width", "border-width", "bottom", "box-shadow", "box-sizing", "caption-side", "clear", "clip", "clip-path", "color", "column-count", "column-gap", "columns",
    "content", "content-visibility", "counter-increment", "counter-reset", "counter-set", "display", "empty-cells", "fill", "filter", "flex", "flex-basis", "flex-direction",
    "flex-flow", "flex-grow", "flex-shrink", "flex-wrap", "float", "font", "font-family", "font-size", "font-style", "font-weight", "gap", "grid", "grid-area",
    "grid-auto-columns", "grid-auto-flow", "grid-auto-rows", "grid-column", "grid-column-end", "grid-column-gap", "grid-column-start", "grid-gap", "grid-row", "grid-row-end",
    "grid-row-gap", "grid-row-start", "grid-template", "grid-template-areas", "grid-template-columns", "grid-template-rows", "height", "image-rendering", "inset", "inset-block",
    "inset-inline", "justify-content", "justify-items", "justify-self", "left", "letter-spacing", "line-clamp", "line-height", "list-style", "list-style-position",
    "list-style-type", "margin", "margin-block", "margin-bottom", "margin-inline", "margin-left", "margin-right", "margin-top", "mask", "mask-image", "max-height", "max-width",
    "min-height", "min-width", "object-fit", "object-position", "opacity", "order", "outline", "outline-color", "outline-style", "outline-width", "overflow", "overflow-wrap",
    "overflow-x", "overflow-y", "padding", "padding-block", "padding-bottom", "padding-inline", "padding-left", "padding-right", "padding-top", "place-content", "place-items",
    "place-self", "pointer-events", "position", "right", "rotate", "row-gap", "scale", "table-layout", "text-align", "text-decoration", "text-decoration-color",
    "text-decoration-line", "text-indent", "text-overflow", "text-transform", "top", "transform", "transform-origin", "transition", "transition-behavior", "transition-delay",
    "transition-duration", "transition-property", "transition-timing-function", "translate", "vertical-align", "visibility", "white-space", "width", "word-break", "word-spacing",
    "word-wrap", "z-index",
];

/// Mantıksal adlar (soldan sağa, yukarıdan aşağıya yazı) → fiziksel
fn physical(name: &str) -> &str {
    match name {
        n if n.starts_with("-webkit-transition") || n.starts_with("-webkit-animation") => &n[8..],
        "margin-inline-start" => "margin-left",
        "margin-inline-end" => "margin-right",
        "margin-block-start" => "margin-top",
        "margin-block-end" => "margin-bottom",
        "padding-inline-start" => "padding-left",
        "padding-inline-end" => "padding-right",
        "padding-block-start" => "padding-top",
        "padding-block-end" => "padding-bottom",
        "inset-inline-start" => "left",
        "inset-inline-end" => "right",
        "inset-block-start" => "top",
        "inset-block-end" => "bottom",
        "border-inline-start" => "border-left",
        "border-inline-end" => "border-right",
        "border-block-start" => "border-top",
        "border-block-end" => "border-bottom",
        "border-inline-start-width" => "border-left-width",
        "border-inline-end-width" => "border-right-width",
        "border-inline-start-color" => "border-left-color",
        "border-inline-end-color" => "border-right-color",
        "border-start-start-radius" => "border-top-left-radius",
        "border-start-end-radius" => "border-top-right-radius",
        "border-end-start-radius" => "border-bottom-left-radius",
        "border-end-end-radius" => "border-bottom-right-radius",
        "inline-size" => "width",
        "block-size" => "height",
        "min-inline-size" => "min-width",
        "max-inline-size" => "max-width",
        "min-block-size" => "min-height",
        "max-block-size" => "max-height",
        "-webkit-box-shadow" => "box-shadow",
        "-webkit-appearance" | "-moz-appearance" => "appearance",
        "-webkit-box-sizing" | "-moz-box-sizing" => "box-sizing",
        "-webkit-background-clip" => "background-clip",
        "-webkit-transform" => "transform",
        "-webkit-transform-origin" => "transform-origin",
        "-webkit-border-radius" => "border-radius",
        "-webkit-flex" => "flex",
        "-webkit-box-align" => "align-items",
        n => n,
    }
}

#[derive(Debug)]
pub(super) struct Decl {
    /// `PROPS` ya da `--değişken`
    pub(super) name: Cow<'static, str>,
    value: String,
    /// Küçük harfli değer (aynıysa boş)
    lower: String,
    important: bool,
}

impl Decl {
    fn low(&self) -> &str {
        if self.lower.is_empty() { &self.value } else { &self.lower }
    }
}

fn declaration(s: &str) -> Option<Decl> {
    let (name, value) = s.split_once(':')?;
    let name = name.trim();
    let (mut value, mut important) = (value.trim(), false);
    if let Some(i) = value.rfind('!')
        && value[i + 1..].trim().eq_ignore_ascii_case("important")
    {
        (value, important) = (value[..i].trim_end(), true);
    }
    if name.starts_with("--") {
        return Some(Decl { name: Cow::Owned(name.to_owned()), value: value.to_owned(), lower: String::new(), important });
    }
    let name = name.to_ascii_lowercase();
    let i = PROPS.binary_search(&physical(&name)).ok()?;
    if value.is_empty() {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    Some(Decl { name: Cow::Borrowed(PROPS[i]), lower: if lower == value { String::new() } else { lower }, value: value.to_owned(), important })
}

pub struct Rule {
    sel: Selector,
    /// (katman, özgüllük); belge sırası dizideki yerdir
    rank: (u32, u32),
    decls: Rc<Vec<Decl>>,
}

/// Görünüm alanı: ortam sorguları ve vw/vh için
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Media {
    pub width: f32,
    pub height: f32,
}

/// Kural listesi, en sağdaki bileşiğin anahtarıyla dizinlenmiş
#[derive(Default)]
pub struct Sheet {
    rules: Vec<Rule>,
    index: BTreeMap<String, Vec<u32>>,
    /// `:hover` gibi durumlara bakan kurallar
    live: Vec<u32>,
    layers: Vec<String>,
    /// `@import` adresleri
    pub imports: Vec<String>,
    /// `@keyframes`
    frames: BTreeMap<String, Frames>,
    /// `@font-face`
    faces: Vec<(String, fonts::Face)>,
    pub fonts: Names,
}

const MAX_RULES: usize = 60_000;
const MAX_FACES: usize = 2000;

fn strip_comments(s: &str) -> Cow<'_, str> {
    if !s.contains("/*") {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        rest = rest[i + 2..].find("*/").map(|e| &rest[i + 2 + e + 2..]).unwrap_or("");
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// `from`'dan sonra tırnak ve parantez dışındaki ilk `{`, `}` ya da `;`
fn next_mark(b: &[u8], from: usize) -> Option<usize> {
    let (mut quote, mut depth, mut i) = (0u8, 0i32, from);
    while i < b.len() {
        let c = b[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if quote != 0 {
            if c == quote || c == b'\n' {
                quote = 0;
            }
        } else {
            match c {
                b'"' | b'\'' => quote = c,
                b'(' => depth += 1,
                b')' => depth = (depth - 1).max(0),
                b'{' | b'}' => return Some(i),
                b';' if depth == 0 => return Some(i),
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// `b[open]` `{` iken eşleşen `}`
fn block_end(b: &[u8], open: usize) -> usize {
    let (mut depth, mut i) = (0, open);
    while let Some(m) = next_mark(b, i) {
        match b[m] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return m;
                }
            }
            _ => {}
        }
        i = m + 1;
    }
    b.len()
}

/// `url(...)` ya da tırnaklı metin
pub(super) fn url_of(v: &str) -> Option<String> {
    let v = v.trim();
    let inner = if v.len() >= 5 && v[..v.len().min(4)].eq_ignore_ascii_case("url(") { v[4..].strip_suffix(')').unwrap_or(&v[4..]).trim() } else { v };
    let u = unquote(inner);
    (!u.is_empty() && (inner.len() != v.len() || inner.starts_with(['"', '\'']))).then_some(u)
}

/// Tırnakları ve kaçışları çözer.
fn unquote(s: &str) -> String {
    let s = s.trim();
    let inner = match s.as_bytes() {
        [q @ (b'"' | b'\''), .., e] if q == e => &s[1..s.len() - 1],
        _ => s,
    };
    if !inner.contains('\\') {
        return inner.to_owned();
    }
    let mut out = String::new();
    let mut it = inner.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut code = 0u32;
        let mut n = 0;
        while n < 6
            && let Some(d) = it.peek().and_then(|c| c.to_digit(16))
        {
            code = code * 16 + d;
            n += 1;
            it.next();
        }
        if n > 0 {
            it.next_if(|c| c.is_whitespace());
            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
        } else if let Some(c) = it.next().filter(|c| *c != '\n') {
            out.push(c);
        }
    }
    out
}

/// Ortam sorgusu listesi (`screen and (min-width: 600px), print`)
pub fn media_matches(q: &str, m: &Media) -> bool {
    let q = q.to_ascii_lowercase();
    q.trim().is_empty() || split_top(&q, b',').into_iter().any(|q| condition(q.trim(), &|c| feature(c, m)).unwrap_or(false))
}

/// `and`/`or`/`not` ve parantezlerle birleşen koşul; yaprakları `leaf` değerlendirir.
fn condition(s: &str, leaf: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
    let s = s.trim();
    if let Some(r) = s.strip_prefix("not ").or_else(|| s.strip_prefix("not(").map(|_| &s[3..])) {
        return condition(r, leaf).map(|v| !v);
    }
    let s = s.strip_prefix("only ").unwrap_or(s);
    // Üst düzeydeki " and " / " or "
    for (word, all) in [(" or ", false), (" and ", true)] {
        let (mut depth, mut parts, mut from) = (0i32, Vec::new(), 0);
        for (i, c) in s.bytes().enumerate() {
            match c {
                b'(' => depth += 1,
                b')' => depth -= 1,
                b' ' if depth == 0 && i >= from && s[i..].starts_with(word) => {
                    parts.push(&s[from..i]);
                    from = i + word.len();
                }
                _ => {}
            }
        }
        if !parts.is_empty() {
            parts.push(&s[from..]);
            let v = parts.iter().map(|p| condition(p, leaf));
            return if all { v.collect::<Option<Vec<_>>>().map(|v| v.iter().all(|b| *b)) } else { Some(v.flatten().any(|b| b)) };
        }
    }
    if let Some(inner) = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        if inner.trim_start().starts_with('(') || inner.trim_start().starts_with("not") {
            return condition(inner, leaf);
        }
        return leaf(inner.trim());
    }
    leaf(s)
}

fn feature(c: &str, m: &Media) -> Option<bool> {
    let u = Units { em: 16.0, rem: 16.0, vw: m.width, vh: m.height };
    let px = |s: &str| length(s.trim(), &u).map(|l| l.px);
    let dim = |s: &str| match s.trim() {
        "width" | "device-width" => Some(m.width),
        "height" | "device-height" => Some(m.height),
        _ => None,
    };
    // Aralık yazımı: 400px <= width < 900px
    if c.contains(['<', '>']) {
        let mut parts = Vec::new();
        let mut ops = Vec::new();
        let mut from = 0;
        for (i, ch) in c.char_indices() {
            if matches!(ch, '<' | '>') {
                parts.push(&c[from..i]);
                let eq = c[i + 1..].starts_with('=');
                ops.push((ch, eq));
                from = i + 1 + eq as usize;
            }
        }
        parts.push(&c[from..]);
        let v = parts.iter().map(|p| dim(p).or_else(|| px(p))).collect::<Option<Vec<f32>>>()?;
        return Some(ops.iter().enumerate().all(|(i, (op, eq))| {
            let (a, b) = (v[i], v[i + 1]);
            *eq && a == b || if *op == '<' { a < b } else { a > b }
        }));
    }
    let Some((k, v)) = c.split_once(':') else {
        return Some(matches!(c, "all" | "screen" | "" | "color" | "hover" | "width" | "height" | "grid" | "any-hover"));
    };
    let v = v.trim();
    let ratio = |v: &str| v.split_once('/').and_then(|(a, b)| Some(num::parse(a)? / num::parse(b)?));
    Some(match k.trim() {
        "min-width" | "min-device-width" => m.width >= px(v)?,
        "max-width" | "max-device-width" => m.width <= px(v)?,
        "min-height" | "min-device-height" => m.height >= px(v)?,
        "max-height" | "max-device-height" => m.height <= px(v)?,
        "width" => m.width == px(v)?,
        "orientation" => (v == "landscape") == (m.width > m.height),
        "min-aspect-ratio" => m.width / m.height >= ratio(v)?,
        "max-aspect-ratio" => m.width / m.height <= ratio(v)?,
        "prefers-color-scheme" => v == "light",
        "prefers-reduced-motion" => v == "reduce",
        "prefers-contrast" | "forced-colors" | "inverted-colors" => matches!(v, "no-preference" | "none"),
        "hover" | "any-hover" => v == "hover",
        "pointer" | "any-pointer" => v == "fine",
        "scripting" => v == "none",
        "min-resolution" | "min--moz-device-pixel-ratio" | "-webkit-min-device-pixel-ratio" => num::parse(v.trim_end_matches(|c: char| c.is_ascii_alphabetic())).is_some_and(|n| n <= if v.ends_with("dpi") { 96.0 } else { 1.0 }),
        "max-resolution" | "-webkit-max-device-pixel-ratio" => num::parse(v.trim_end_matches(|c: char| c.is_ascii_alphabetic())).is_some_and(|n| n >= if v.ends_with("dpi") { 96.0 } else { 1.0 }),
        _ => return None,
    })
}

pub fn supports_query(q: &str) -> bool {
    condition(&q.to_ascii_lowercase(), &|c| {
        if let Some(s) = c.strip_prefix("selector(") {
            return Some(selector::parse(s.trim_end_matches(')')).is_some());
        }
        let Some((k, v)) = c.split_once(':') else { return Some(false) };
        let k = k.trim();
        Some(k.starts_with("--") || PROPS.binary_search(&physical(k)).is_ok() && !v.contains("subgrid"))
    })
    .unwrap_or(false)
}

/// Kural bloğunun bağlamı
#[derive(Clone)]
struct Scope {
    /// İç içe kurallarda üst seçici
    parent: Option<String>,
    layer: String,
    depth: usize,
}

impl Sheet {
    pub fn parse(css: &str, media: &Media) -> Sheet {
        let mut s = Sheet::default();
        s.add(css, media);
        s
    }

    pub fn add(&mut self, css: &str, media: &Media) {
        let clean = strip_comments(css);
        let clean = if clean.contains("<!--") { Cow::Owned(clean.replace("<!--", " ").replace("-->", " ")) } else { clean };
        let n = self.faces.len();
        self.block(&clean, media, &Scope { parent: None, layer: String::new(), depth: 0 });
        let new: alloc::collections::BTreeSet<String> = self.faces[n..].iter().map(|f| f.0.to_ascii_lowercase()).collect();
        for name in new {
            let mine = || self.faces.iter().filter(|f| f.0.eq_ignore_ascii_case(&name));
            let Some((shown, _)) = mine().next() else { continue };
            let id = fonts::intern(fonts::Set { name: shown.clone(), faces: mine().map(|f| f.1.clone()).collect() });
            self.fonts.insert(name, id);
        }
    }

    /// Katmanın sırası; katmansız kurallar hepsinden üstündür
    fn layer(&mut self, name: &str) -> u32 {
        if name.is_empty() {
            return u32::MAX;
        }
        if let Some(i) = self.layers.iter().position(|l| l == name) {
            return i as u32;
        }
        self.layers.push(name.to_owned());
        self.layers.len() as u32 - 1
    }

    fn block(&mut self, s: &str, media: &Media, sc: &Scope) {
        let b = s.as_bytes();
        let mut pos = 0;
        let mut own = Vec::new();
        while pos < s.len() && self.rules.len() < MAX_RULES {
            let Some(i) = next_mark(b, pos) else {
                own.extend(declaration(&s[pos..]).filter(|_| sc.parent.is_some()));
                break;
            };
            let prelude = s[pos..i].trim();
            if b[i] != b'{' {
                pos = i + 1;
                if let Some(at) = prelude.strip_prefix('@') {
                    self.statement(at, media, sc);
                } else if sc.parent.is_some() {
                    own.extend(declaration(prelude));
                }
                continue;
            }
            let end = block_end(b, i);
            let body = &s[(i + 1).min(end)..end];
            pos = end + 1;
            if sc.depth > 10 {
                continue;
            }
            if let Some(at) = prelude.strip_prefix('@') {
                let cut = at.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(at.len());
                let (name, args) = (at[..cut].to_ascii_lowercase(), at[cut..].trim());
                let mut inner = Scope { depth: sc.depth + 1, ..sc.clone() };
                let enter = match name.as_str() {
                    "media" => media_matches(args, media),
                    "supports" => supports_query(args),
                    "layer" => {
                        let anon = alloc::format!("#{}", self.layers.len());
                        let own = if args.is_empty() { &anon } else { args };
                        inner.layer = if sc.layer.is_empty() { own.to_owned() } else { alloc::format!("{}.{own}", sc.layer) };
                        self.layer(&inner.layer);
                        true
                    }
                    "keyframes" | "-webkit-keyframes" | "-moz-keyframes" => {
                        self.keyframes(args, body);
                        false
                    }
                    "font-face" => {
                        self.faces.extend(fonts::parse(body).filter(|_| self.faces.len() < MAX_FACES));
                        false
                    }
                    "scope" | "starting-style" | "container" => false,
                    _ => false,
                };
                if enter {
                    self.block(body, media, &inner);
                }
            } else {
                let sel = match &sc.parent {
                    None => prelude.to_owned(),
                    Some(p) => split_top(prelude, b',').iter().map(|n| if n.contains('&') { n.replace('&', &alloc::format!(":is({p})")) } else { alloc::format!(":is({p}) {}", n.trim()) }).collect::<Vec<_>>().join(","),
                };
                self.block(body, media, &Scope { parent: Some(sel), layer: sc.layer.clone(), depth: sc.depth + 1 });
            }
        }
        if let Some(p) = sc.parent.as_ref().filter(|_| !own.is_empty()) {
            let layer = self.layer(&sc.layer);
            let decls = Rc::new(own);
            for sel in selector::parse_list(p) {
                let i = self.rules.len() as u32;
                self.index.entry(sel.parts[0].key()).or_default().push(i);
                if sel.has_state() {
                    self.live.push(i);
                }
                self.rules.push(Rule { rank: (layer, sel.specificity()), sel, decls: decls.clone() });
            }
        }
    }

    fn keyframes(&mut self, name: &str, body: &str) {
        let name = name.trim_matches(|c| matches!(c, '"' | '\''));
        let mut out: Vec<Raw> = Vec::new();
        let mut rest = body;
        while let Some(i) = rest.find('{') {
            let end = block_end(rest.as_bytes(), i);
            let decls = || split_top(&rest[(i + 1).min(end)..end], b';').into_iter().filter_map(declaration).filter(|d| !d.important).collect::<Vec<Decl>>();
            for at in rest[..i].split(',') {
                let at = match at.trim().to_ascii_lowercase().as_str() {
                    "from" => 0.0,
                    "to" => 1.0,
                    p => match p.strip_suffix('%').and_then(num::parse) {
                        Some(v) if (0.0..=100.0).contains(&v) => v / 100.0,
                        _ => continue,
                    },
                };
                let decls = decls();
                let ease = decls.iter().find(|d| d.name == "animation-timing-function").and_then(|d| Ease::parse(d.low()));
                out.push(Raw { at, ease, decls });
            }
            rest = rest.get(end + 1..).unwrap_or("");
        }
        out.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.frames.insert(name.to_owned(), Rc::new(out));
    }

    fn statement(&mut self, at: &str, media: &Media, sc: &Scope) {
        if let Some(r) = at.strip_prefix("import") {
            let r = r.trim();
            let cut = split_top(r, b' ');
            if let Some(u) = cut.first().and_then(|u| url_of(u)) {
                let rest = r[cut[0].len()..].trim();
                let rest = rest.split_whitespace().filter(|w| !w.starts_with("layer") && !w.starts_with("supports(")).collect::<Vec<_>>().join(" ");
                if media_matches(&rest, media) {
                    self.imports.push(u);
                }
            }
        } else if let Some(r) = at.strip_prefix("layer") {
            for l in r.split(',').map(str::trim).filter(|l| !l.is_empty()) {
                let l = if sc.layer.is_empty() { l.to_owned() } else { alloc::format!("{}.{l}", sc.layer) };
                self.layer(&l);
            }
        }
    }

    /// Öğelerden birinin etkileşim durumu değişince stiller değişebilir mi
    pub fn reacts(&self, doc: &Document, nodes: &[NodeId]) -> bool {
        if self.live.is_empty() || nodes.is_empty() {
            return false;
        }
        // Sıra bilgisi yalnızca yapısal sözde sınıflar için; burada bakılmaz
        let order = selector::Order::default();
        let t = Tree { doc, order: &order };
        self.live.iter().any(|&r| nodes.iter().any(|&n| self.rules[r as usize].sel.reacts(t, n)))
    }

    /// Fareye ya da odağa bakan kuralı var mı
    pub fn senses(&self) -> bool {
        !self.live.is_empty()
    }

    fn collect(&self, t: Tree, n: NodeId, generated: Option<Generated>, out: &mut Vec<u32>) {
        if self.rules.is_empty() {
            return;
        }
        let mut look = |k: &str| {
            if let Some(v) = self.index.get(k) {
                out.extend(v.iter().copied().filter(|&r| {
                    let s = &self.rules[r as usize].sel;
                    s.generated == generated && s.matches(t, n)
                }));
            }
        };
        look("*");
        look(selector::tag(t.doc, n));
        let mut key = String::new();
        if let Some(id) = selector::attr(t.doc, n, "id") {
            key.push('#');
            key.push_str(id);
            look(&key);
        }
        let classes = selector::attr(t.doc, n, "class").unwrap_or("");
        for (i, c) in classes.split_ascii_whitespace().enumerate() {
            // class="a a": kural bir kez uygulanır
            if classes.split_ascii_whitespace().take(i).any(|p| p == c) {
                continue;
            }
            key.clear();
            key.push('.');
            key.push_str(c);
            look(&key);
        }
        out.sort_by_key(|&r| (self.rules[r as usize].rank, r));
    }
}

/// Belgedeki stil kaynakları, belge sırasında
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Inline(String),
    /// `<link rel=stylesheet href>` (çözülmemiş adres)
    Link(String),
}

pub fn sources(doc: &Document, media: &Media) -> Vec<Source> {
    let mut out = Vec::new();
    for n in doc.descendants(HTML) {
        let ok = || doc.attr(n, "media").is_none_or(|m| media_matches(m, media));
        match doc.tag(n) {
            "style" if ok() && doc.attr(n, "disabled").is_none() => {
                let text = doc.children(n).iter().map(|&c| if let Kind::Text(t) = &doc.nodes[c].kind { t.as_str() } else { "" });
                out.push(Source::Inline(text.chain(doc.rules.get(&n).map(|s| s.as_str())).collect()));
            }
            "link" if ok() && !(doc.scripted && doc.attr(n, "disabled").is_some()) => {
                let rel = doc.attr(n, "rel").unwrap_or("").to_ascii_lowercase();
                let sheet = rel.split_ascii_whitespace().any(|r| r == "stylesheet") && !rel.contains("alternate");
                // rel=preload as=style: betikle etkinleşir
                let preload = !doc.scripted && rel == "preload" && doc.attr(n, "as").is_some_and(|a| a.eq_ignore_ascii_case("style")) && doc.attr(n, "onload").is_some();
                if (sheet || preload)
                    && let Some(h) = doc.attr(n, "href").filter(|h| !h.trim().is_empty())
                {
                    out.push(Source::Link(h.to_owned()));
                }
            }
            _ => {}
        }
    }
    out.extend(doc.rules.get(&super::html::DOCUMENT).map(|r| Source::Inline(r.clone())));
    out
}

// ───────────────────────────── Değer ayrıştırıcılar ─────────────────────────────

/// Boşlukla ayrılmış üst düzey parçalar
fn words(s: &str) -> Vec<&str> {
    if !s.contains(['(', '"', '\'', '[']) {
        return s.split_ascii_whitespace().collect();
    }
    split_top(s, b' ').into_iter().map(str::trim).filter(|w| !w.is_empty()).collect()
}

fn four<T: Copy>(v: &[T]) -> Option<[T; 4]> {
    Some(match v {
        [a] => [*a; 4],
        [a, b] => [*a, *b, *a, *b],
        [a, b, c] => [*a, *b, *c, *b],
        [a, b, c, d] => [*a, *b, *c, *d],
        _ => return None,
    })
}

/// `currentcolor` → Some(None)
fn color_of(s: &str) -> Option<Option<u32>> {
    if s == "currentcolor" { Some(None) } else { color::parse(s).map(Some) }
}

fn line_style(s: &str) -> Option<Line> {
    Some(match s {
        "none" | "hidden" => Line::None,
        "solid" => Line::Solid,
        "dashed" => Line::Dashed,
        "dotted" => Line::Dotted,
        "double" => Line::Double,
        "inset" | "groove" => Line::Inset,
        "outset" | "ridge" => Line::Outset,
        _ => return None,
    })
}

fn line_width(s: &str, u: &Units) -> Option<f32> {
    match s {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => length(s, u).filter(|l| l.pct == 0.0 && l.px >= 0.0).map(|l| if l.px > 0.0 && l.px < 1.0 { 1.0 } else { num::floor(l.px) }),
    }
}

fn edge(s: &str, u: &Units) -> Option<Edge> {
    let mut e = Edge::NONE;
    for w in words(s) {
        if let Some(l) = line_style(w) {
            e.line = l;
        } else if let Some(x) = line_width(w, u) {
            e.width = x;
        } else {
            e.color = color_of(w)?;
        }
    }
    Some(e)
}

/// Adları tanınan ilk yazı ailesi
///
/// Sayfanın tanımladığı bir ad ondan önce gelirse numarası da döner.
fn family(v: &str, names: &Names) -> (Option<Family>, u16) {
    let mut web = 0;
    for f in split_top(v, b',') {
        let f = f.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
        if let Some(&id) = names.get(&f) {
            web = if web == 0 { id } else { web };
            continue;
        }
        let has = |l: &[&str]| l.iter().any(|w| f.contains(w));
        if f == "instrument sans" {
            return (Some(Family::Ui), web);
        }
        if has(&["mono", "code", "courier", "consol", "menlo", "typewriter", "hack"]) {
            return (Some(Family::Mono), web);
        }
        if has(&["sans", "arial", "helvetica", "verdana", "tahoma", "segoe", "roboto", "system-ui", "-apple-system", "blinkmac", "ubuntu", "cantarell", "inter", "calibri", "trebuchet", "geneva", "lato", "montserrat", "poppins", "impact", "nunito", "raleway", "oswald", "cursive", "fantasy", "emoji", "gill", "futura", "avenir", "gotham", "grotesk", "geist"]) {
            return (Some(Family::Sans), web);
        }
        if has(&["serif", "times", "georgia", "garamond", "palatino", "cambria", "merriweather", "playfair", "lora", "baskerville", "charter", "book", "didot", "libertin", "century"]) {
            return (Some(Family::Serif), web);
        }
    }
    (None, web)
}

fn corner(s: &str) -> Option<(f32, f32)> {
    let (mut x, mut y) = (0.0, 0.0);
    for w in s.split_ascii_whitespace() {
        match w {
            "left" => x = -1.0,
            "right" => x = 1.0,
            "top" => y = -1.0,
            "bottom" => y = 1.0,
            _ => return None,
        }
    }
    Some((x, y))
}

fn stops(parts: &[&str], u: &Units) -> Option<Vec<Stop>> {
    let mut out: Vec<Stop> = Vec::new();
    for p in parts {
        let w = words(p);
        let Some(c) = w.iter().find_map(|w| color::parse(w)) else {
            // Yalnızca konum: renk geçiş ipucu, atlanır
            continue;
        };
        let at: Vec<Len> = w.iter().filter_map(|w| length(w, u)).collect();
        if at.is_empty() {
            out.push(Stop { color: c, at: None });
        }
        out.extend(at.into_iter().map(|a| Stop { color: c, at: Some(a) }));
    }
    match out.len() {
        0 => None,
        1 => {
            out.push(out[0].clone());
            Some(out)
        }
        _ => Some(out),
    }
}

/// Resim değeri; `raw` özgün, `low` küçük harfli (aynı uzunlukta)
fn picture(raw: &str, low: &str, u: &Units) -> Option<Picture> {
    if low == "none" {
        return Some(Picture::None);
    }
    if low.starts_with("url(") {
        return url_of(raw).map(Picture::Url);
    }
    let (name, args) = low.strip_suffix(')')?.split_once('(')?;
    let name = name.strip_prefix("-webkit-").unwrap_or(name);
    let repeat = name.starts_with("repeating-");
    let parts = split_top(args, b',');
    let first = parts[0].trim();
    match name.strip_prefix("repeating-").unwrap_or(name) {
        "image-set" => {
            let w = words(first);
            url_of(w.first()?).map(Picture::Url)
        }
        "linear-gradient" => {
            let deg = ["deg", "turn", "rad", "grad"].iter().any(|x| first.ends_with(x)).then(|| angle(first)).flatten();
            let (a, c, rest) = if let Some(d) = deg {
                (d, None, &parts[1..])
            } else if let Some(to) = first.strip_prefix("to ") {
                let (x, y) = corner(to)?;
                let a = if x == 0.0 { if y < 0.0 { 0.0 } else { 180.0 } } else { x * 90.0 };
                (a, (x != 0.0 && y != 0.0).then_some((x, y)), &parts[1..])
            } else {
                (180.0, None, &parts[..])
            };
            Some(Picture::Linear { angle: a, corner: c, stops: stops(rest, u)?, repeat })
        }
        "radial-gradient" => {
            let shape = first.contains("circle") || first.contains("ellipse") || first.contains("at ") || first.contains("-corner") || first.contains("-side");
            let at = first.split_once("at ").and_then(|(_, p)| position(p, u)).unwrap_or((Len::pct(0.5), Len::pct(0.5)));
            Some(Picture::Radial { circle: first.contains("circle"), at, stops: stops(if shape { &parts[1..] } else { &parts[..] }, u)?, repeat })
        }
        // Konik geçiş: ortalama bir düz renk yerine doğrusal
        "conic-gradient" => Some(Picture::Linear { angle: 135.0, corner: None, stops: stops(&parts, u)?.into_iter().map(|s| Stop { at: None, ..s }).collect(), repeat: false }),
        _ => None,
    }
}

fn angle(s: &str) -> Option<f32> {
    for (unit, k) in [("deg", 1.0), ("grad", 0.9), ("rad", 57.295_78), ("turn", 360.0)] {
        if let Some(n) = s.strip_suffix(unit) {
            return num::parse(n).map(|v| v * k);
        }
    }
    None
}

fn position(s: &str, u: &Units) -> Option<(Len, Len)> {
    let w = words(s);
    let mut x = None;
    let mut y = None;
    let mut i = 0;
    while i < w.len() {
        // `right 10px`: kenardan uzaklık
        let off = |far: bool| -> (Len, usize) {
            match w.get(i + 1).filter(|_| w.len() > 2).and_then(|v| length(v, u)) {
                Some(l) if far => (add(Len::pct(1.0), scale(l, -1.0)), 1),
                Some(l) => (l, 1),
                None => (Len::pct(far as u8 as f32), 0),
            }
        };
        match w[i] {
            "left" | "right" => {
                let (l, n) = off(w[i] == "right");
                x = Some(l);
                i += n;
            }
            "top" | "bottom" => {
                let (l, n) = off(w[i] == "bottom");
                y = Some(l);
                i += n;
            }
            "center" => {
                if x.is_none() && (i == 0 && !w.get(1).is_some_and(|n| matches!(*n, "left" | "right"))) {
                    x = Some(Len::pct(0.5));
                } else {
                    y = y.or(Some(Len::pct(0.5)));
                }
            }
            v => {
                let l = length(v, u)?;
                if x.is_none() && i == 0 { x = Some(l) } else { y = Some(l) }
            }
        }
        i += 1;
    }
    (!w.is_empty()).then(|| (x.unwrap_or(Len::pct(0.5)), y.unwrap_or(Len::pct(0.5))))
}

fn bg_size(s: &str, u: &Units) -> Option<BgSize> {
    Some(match s {
        "cover" => BgSize::Cover,
        "contain" => BgSize::Contain,
        _ => {
            let w = words(s);
            BgSize::Size(size(w.first()?, u)?, w.get(1).map_or(Some(Len::AUTO), |v| size(v, u))?)
        }
    })
}

fn bg_repeat(w: &str) -> Option<(bool, bool)> {
    Some(match w {
        "repeat" | "round" | "space" => (true, true),
        "no-repeat" => (false, false),
        "repeat-x" => (true, false),
        "repeat-y" => (false, true),
        _ => return None,
    })
}

const LAYER: Layer = Layer { picture: Picture::None, pos: (Len::ZERO, Len::ZERO), size: BgSize::Size(Len::AUTO, Len::AUTO), repeat: (true, true) };

/// `background` kısayolu: (katmanlar, renk)
fn background(raw: &str, low: &str, u: &Units) -> Option<(Vec<Layer>, u32)> {
    let mut out = Vec::new();
    let mut bg = 0;
    let (raws, lows) = (split_top(raw, b','), split_top(low, b','));
    for (raw, low) in raws.iter().zip(&lows) {
        let mut l = LAYER.clone();
        let (mut pos, mut sz, mut slash) = (String::new(), String::new(), false);
        // Eğik çizgi boşluksuz da yazılabilir
        let low = split_top(low, b'/').join(" / ");
        let raw = split_top(raw, b'/').join(" / ");
        for (r, w) in words(&raw).into_iter().zip(words(&low)) {
            if w == "/" {
                slash = true;
            } else if let Some(p) = picture(r, w, u) {
                l.picture = p;
            } else if let Some(x) = bg_repeat(w) {
                l.repeat = x;
            } else if let Some(c) = color::parse(w) {
                bg = c;
            } else if matches!(w, "scroll" | "fixed" | "local" | "border-box" | "padding-box" | "content-box" | "text" | "currentcolor") {
            } else {
                let to = if slash { &mut sz } else { &mut pos };
                to.push_str(w);
                to.push(' ');
            }
        }
        if !pos.is_empty() {
            l.pos = position(pos.trim(), u)?;
        }
        if !sz.is_empty() {
            l.size = bg_size(sz.trim(), u)?;
        }
        if l.picture != Picture::None {
            out.push(l);
        }
    }
    Some((out, bg))
}

fn shadows(s: &str, u: &Units) -> Option<Vec<Shadow>> {
    let mut out = Vec::new();
    for s in split_top(s, b',') {
        let (mut n, mut color, mut inset) = (Vec::new(), None, false);
        for w in words(s) {
            match length(w, u) {
                Some(l) => n.push(l.px),
                None if w == "inset" => inset = true,
                None => color = color_of(w)?,
            }
        }
        if n.len() < 2 {
            return None;
        }
        let g = |i: usize| n.get(i).copied().unwrap_or(0.0);
        if color.is_none_or(|c| c >> 24 != 0) {
            out.push(Shadow { x: g(0), y: g(1), blur: g(2).max(0.0), spread: g(3), color, inset });
        }
    }
    Some(out)
}

fn place(s: &str) -> Option<Place> {
    let s = s.strip_prefix("safe ").or(s.strip_prefix("unsafe ")).unwrap_or(s);
    Some(match s {
        "auto" => Place::Auto,
        "normal" => Place::Normal,
        "flex-start" | "start" | "left" | "self-start" => Place::Start,
        "center" | "anchor-center" => Place::Center,
        "flex-end" | "end" | "right" | "self-end" => Place::End,
        "stretch" => Place::Stretch,
        "baseline" | "first baseline" | "last baseline" => Place::Baseline,
        "space-between" => Place::Between,
        "space-around" => Place::Around,
        "space-evenly" => Place::Evenly,
        _ => return None,
    })
}

fn track(s: &str, u: &Units) -> Option<Track> {
    if let Some(f) = s.strip_suffix("fr").and_then(num::parse) {
        return Some(Track::Fr(Len::AUTO, f));
    }
    if let Some(a) = s.strip_prefix("minmax(").and_then(|s| s.strip_suffix(')')) {
        let p = split_top(a, b',');
        let (lo, hi) = (p.first()?.trim(), p.get(1)?.trim());
        let lo = size(lo, u)?;
        return Some(match hi.strip_suffix("fr").and_then(num::parse) {
            Some(f) => Track::Fr(lo, f),
            None => Track::MinMax(lo, size(hi, u)?),
        });
    }
    size(s, u).map(Track::Size)
}

fn tracks(s: &str, u: &Units) -> Option<Tracks> {
    let mut t = Tracks::default();
    if matches!(s, "none" | "subgrid" | "auto") && s != "auto" {
        return Some(t);
    }
    let names = |t: &mut Tracks, w: &str| {
        for n in w.trim_matches(['[', ']']).split_ascii_whitespace() {
            t.names.push((n.to_owned(), t.list.len()));
        }
    };
    for w in words(s) {
        if w.starts_with('[') {
            names(&mut t, w);
        } else if let Some(a) = w.strip_prefix("repeat(").and_then(|s| s.strip_suffix(')')) {
            let (n, list) = a.split_once(',')?;
            let list = words(list);
            let izler = list.iter().filter(|w| !w.starts_with('[')).map(|w| track(w, u)).collect::<Option<Vec<_>>>()?;
            match n.trim() {
                "auto-fill" => t.auto = Some((t.list.len(), izler, false)),
                "auto-fit" => t.auto = Some((t.list.len(), izler, true)),
                n => {
                    for _ in 0..number(n, u)?.clamp(1.0, 200.0) as usize {
                        for w in &list {
                            if w.starts_with('[') {
                                names(&mut t, w);
                            } else {
                                t.list.push(track(w, u)?);
                            }
                        }
                    }
                }
            }
        } else {
            t.list.push(track(w, u)?);
        }
    }
    (t.list.len() < 1000).then_some(t)
}

fn grid_line(s: &str, u: &Units) -> GridLine {
    let s = s.trim();
    if s == "auto" || s.is_empty() {
        GridLine::Auto
    } else if let Some(n) = s.strip_prefix("span ") {
        GridLine::Span(number(n, u).unwrap_or(1.0).clamp(1.0, 200.0) as usize)
    } else if let Some(n) = number(s, u) {
        GridLine::Line(num::clamp(n, -200.0, 200.0) as i32)
    } else {
        GridLine::Name(s.to_owned())
    }
}

fn marker(w: &str) -> Option<Marker> {
    Some(match w {
        "none" => Marker::None,
        "disc" => Marker::Disc,
        "circle" => Marker::Circle,
        "square" => Marker::Square,
        "decimal" => Marker::Number('1'),
        "decimal-leading-zero" => Marker::Zero,
        "lower-alpha" | "lower-latin" => Marker::Number('a'),
        "upper-alpha" | "upper-latin" => Marker::Number('A'),
        "lower-roman" => Marker::Number('i'),
        "upper-roman" => Marker::Number('I'),
        "disclosure-open" => Marker::Open,
        "disclosure-closed" => Marker::Closed,
        _ => return None,
    })
}

/// `content` içindeki sayacın yeri: AÇ ad ARA biçim ARA ayraç KAPA; bütün
/// stiller hesaplanınca [`count`] değerini yazar
const COUNTER_OPEN: char = '\u{e000}';
const COUNTER_SEP: char = '\u{e001}';
const COUNTER_CLOSE: char = '\u{e002}';

/// `content` parçaları; tırnaklı metinler boşluksuz da ayrılır
fn pieces(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for w in words(s) {
        let (mut from, mut quote, mut depth, mut skip) = (0, 0u8, 0i32, false);
        for (i, c) in w.bytes().enumerate() {
            match c {
                _ if skip => skip = false,
                b'\\' => skip = true,
                _ if quote != 0 => {
                    if c == quote {
                        quote = 0;
                        if depth == 0 {
                            out.push(&w[from..=i]);
                            from = i + 1;
                        }
                    }
                }
                b'"' | b'\'' => {
                    if depth == 0 && i > from {
                        out.push(&w[from..i]);
                        from = i;
                    }
                    quote = c;
                }
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        out.push(&w[from..=i]);
                        from = i + 1;
                    }
                }
                _ => {}
            }
        }
        if from < w.len() {
            out.push(&w[from..]);
        }
    }
    out
}

/// Sayaçları belge sırasında yürütüp `content` metinlerine yazar.
struct Counting<'a> {
    doc: &'a Document,
    /// (ad, tanımlandığı derinlik, değer)
    live: Vec<(String, usize, i32)>,
}

impl Counting<'_> {
    fn apply(&mut self, s: &Style, depth: usize) {
        let Some(c) = &s.counters else { return };
        for (name, v) in &c[0] {
            self.live.retain(|(n, d, _)| !(n == name && *d == depth));
            self.live.push((name.clone(), depth, *v));
        }
        for (k, list) in [(1, &c[1]), (2, &c[2])] {
            for (name, v) in list {
                match self.live.iter_mut().rev().find(|l| l.0 == *name) {
                    Some(l) => l.2 = if k == 1 { l.2.saturating_add(*v) } else { *v },
                    None => self.live.push((name.clone(), depth, *v)),
                }
            }
        }
    }

    fn fill(&self, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(i) = rest.find(COUNTER_OPEN) {
            out.push_str(&rest[..i]);
            let body = &rest[i + COUNTER_OPEN.len_utf8()..];
            let end = body.find(COUNTER_CLOSE).unwrap_or(body.len());
            let mut parts = body[..end].split(COUNTER_SEP);
            let (name, kind, sep) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next());
            let show = |v: i32| match marker(kind).unwrap_or(Marker::Number('1')) {
                Marker::Number(k) => super::layout::number(v as i64, k),
                Marker::Zero => alloc::format!("{v:02}"),
                Marker::Disc => String::from("•"),
                Marker::Circle => String::from("◦"),
                Marker::Square => String::from("▪"),
                _ => String::new(),
            };
            let all: Vec<String> = self.live.iter().filter(|l| l.0 == name).map(|l| show(l.2)).collect();
            match (sep, all.last()) {
                (Some(sep), Some(_)) => out.push_str(&all.join(sep)),
                (None, Some(v)) => out.push_str(v),
                (_, None) => out.push_str(&show(0)),
            }
            rest = body[end..].strip_prefix(COUNTER_CLOSE).unwrap_or("");
        }
        out.push_str(rest);
        out
    }

    fn pseudo(&mut self, map: &mut BTreeMap<NodeId, Rc<Style>>, n: NodeId, depth: usize) {
        let Some(s) = map.get_mut(&n) else { return };
        self.apply(s, depth);
        if let Some(t) = s.content.as_ref().filter(|t| t.contains(COUNTER_OPEN)) {
            let t = self.fill(t);
            Rc::make_mut(s).content = Some(t);
        }
    }

    fn walk(&mut self, n: NodeId, out: &mut Styles, depth: usize) {
        let Some(s) = out.nodes[n].clone().filter(|s| s.display != Display::None) else { return };
        self.apply(&s, depth);
        self.pseudo(&mut out.before, n, depth + 1);
        for &c in self.doc.children(n) {
            self.walk(c, out, depth + 1);
        }
        self.pseudo(&mut out.after, n, depth + 1);
        // Çocukların tanımladığı sayaçların kapsamı biter
        self.live.retain(|l| l.1 <= depth);
    }
}

/// `content` değeri: metinler, `attr()` ve sayaçlar; tanınmayan parçalar boş sayılır
fn content(raw: &str, doc: &Document, n: NodeId) -> Option<String> {
    let raw = raw.trim();
    let l = raw.to_ascii_lowercase();
    if matches!(l.as_str(), "none" | "normal") {
        return None;
    }
    // Simge yazı tiplerinin özel alan karakterleri çizilemez
    let plain = |s: &str| s.chars().filter(|c| !matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{10ffff}')).collect::<String>();
    let mut out = String::new();
    for w in pieces(split_top(raw, b'/')[0]) {
        if w.starts_with(['"', '\'']) {
            out.push_str(&plain(&unquote(w)));
        } else if let Some(a) = w.strip_prefix("attr(").and_then(|a| a.strip_suffix(')')) {
            out.push_str(&plain(selector::attr(doc, n, &a.trim().to_ascii_lowercase()).unwrap_or("")));
        } else if let Some((all, a)) = w.strip_prefix("counter(").map(|a| (false, a)).or(w.strip_prefix("counters(").map(|a| (true, a))) {
            let a: Vec<&str> = split_top(a.strip_suffix(')').unwrap_or(a), b',').into_iter().map(str::trim).collect();
            let sep = if all { a.get(1).map(|s| plain(&unquote(s))) } else { None };
            out.push(COUNTER_OPEN);
            out.push_str(a[0]);
            out.push(COUNTER_SEP);
            out.push_str(a.get(1 + all as usize).unwrap_or(&""));
            if let Some(s) = sep {
                out.push(COUNTER_SEP);
                out.push_str(&s);
            }
            out.push(COUNTER_CLOSE);
        } else if w == "open-quote" {
            out.push('“');
        } else if w == "close-quote" {
            out.push('”');
        }
    }
    Some(out)
}

/// `var(--x, yedek)` yerine değerini koyar; bulunamazsa None.
fn substitute(v: &str, vars: &BTreeMap<String, String>, depth: usize) -> Option<String> {
    if depth > 12 || v.len() > 20_000 {
        return None;
    }
    let mut out = String::with_capacity(v.len());
    let mut rest = v;
    while let Some(i) = rest.find("var(") {
        out.push_str(&rest[..i]);
        let body = &rest[i + 4..];
        let mut level = 1;
        let end = body.bytes().position(|c| {
            level += (c == b'(') as i32 - (c == b')') as i32;
            level == 0
        })?;
        let inner = &body[..end];
        let (name, fallback) = match inner.find(',') {
            Some(c) => (inner[..c].trim(), Some(&inner[c + 1..])),
            None => (inner.trim(), None),
        };
        let own = vars.get(name).filter(|v| v.as_str() != "initial").and_then(|v| if v.contains("var(") { substitute(v, vars, depth + 1) } else { Some(v.clone()) });
        out.push_str(&match own {
            Some(v) => v,
            None => substitute(fallback?, vars, depth + 1)?,
        });
        rest = &body[end + 1..];
        if out.len() > 20_000 {
            return None;
        }
    }
    out.push_str(rest);
    Some(out)
}

// ───────────────────────────── Uygulama ─────────────────────────────

/// Bir özelliği bir stilden ötekine kopyalar (`inherit`, `initial`).
fn copy(s: &mut Style, name: &str, from: &Style) {
    macro_rules! c { ($($f:ident),*) => {{ $( s.$f = from.$f.clone(); )*}} }
    match name {
        "color" => c!(color),
        "font" => c!(family, web, small_mono, font_size, weight, italic, line_height),
        "font-family" => c!(family, web, small_mono),
        "font-size" => c!(font_size),
        "font-weight" => c!(weight),
        "font-style" => c!(italic),
        "line-height" => c!(line_height),
        "letter-spacing" => c!(letter),
        "word-spacing" => c!(word),
        "text-align" => c!(align, align_blocks, justify),
        "text-indent" => c!(indent),
        "text-transform" => c!(case),
        "white-space" => c!(space),
        "overflow-wrap" | "word-wrap" => c!(break_word),
        "word-break" => c!(break_all),
        "visibility" => c!(hidden),
        "list-style" => c!(marker, marker_inside),
        "list-style-type" => c!(marker),
        "list-style-position" => c!(marker_inside),
        "border-collapse" => c!(collapse),
        "border-spacing" => c!(spacing),
        "pointer-events" => c!(inert),
        "display" => c!(display),
        "position" => c!(position),
        "float" => c!(float),
        "width" => c!(width),
        "height" => c!(height),
        "min-width" => c!(min_w),
        "min-height" => c!(min_h),
        "max-width" => c!(max_w),
        "max-height" => c!(max_h),
        "box-sizing" => c!(border_box),
        "margin" => c!(margin),
        "padding" => c!(padding),
        "border" | "border-width" | "border-style" => c!(border),
        "border-color" => {
            for i in 0..4 {
                s.border[i].color = from.border[i].color;
            }
        }
        "border-radius" => c!(radius),
        "border-top-left-radius" => s.radius[0] = from.radius[0],
        "border-top-right-radius" => s.radius[1] = from.radius[1],
        "border-bottom-right-radius" => s.radius[2] = from.radius[2],
        "border-bottom-left-radius" => s.radius[3] = from.radius[3],
        "outline" => c!(outline),
        "background" => c!(bg, layers, bg_text),
        "background-clip" => c!(bg_text),
        "-webkit-text-fill-color" => c!(ink),
        "background-color" => c!(bg),
        "background-image" => c!(layers),
        "text-decoration" | "text-decoration-line" => c!(underline, strike, overline, deco_color),
        "vertical-align" => c!(valign),
        "opacity" => c!(opacity),
        "filter" => c!(blur),
        "z-index" => c!(z),
        "box-shadow" => c!(shadows),
        "accent-color" => c!(accent),
        "fill" => c!(fill),
        n if n.starts_with("transition") || n.starts_with("animation") => c!(motion),
        "transform" | "translate" | "rotate" | "scale" => c!(moves),
        "transform-origin" => c!(origin),
        "overflow" => c!(clip_x, clip_y, scroll_x, scroll_y),
        "flex" => c!(grow, shrink, basis),
        "object-fit" => c!(fit),
        "image-rendering" => c!(pixelated),
        "all" => {
            let (vars, display) = (s.vars.clone(), s.display);
            *s = from.clone();
            s.vars = vars;
            s.display = display;
        }
        _ => {
            for (i, side) in SIDES.iter().enumerate() {
                match name.split_once('-') {
                    Some(("margin", x)) if x == *side => s.margin[i] = from.margin[i],
                    Some(("padding", x)) if x == *side => s.padding[i] = from.padding[i],
                    Some(("border", x)) if x == *side => s.border[i] = from.border[i],
                    _ if name == *side => s.inset[i] = from.inset[i],
                    _ => {}
                }
            }
        }
    }
}

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

fn inherited(name: &str) -> bool {
    matches!(
        name,
        "accent-color" | "fill" | "-webkit-text-fill-color" | "color" | "font" | "font-family" | "font-size" | "font-weight" | "font-style" | "line-height" | "letter-spacing" | "word-spacing" | "text-align" | "text-indent" | "text-transform" | "white-space" | "overflow-wrap" | "word-wrap" | "word-break"
            | "visibility" | "list-style" | "list-style-type" | "list-style-position" | "border-collapse" | "border-spacing" | "caption-side" | "empty-cells" | "pointer-events"
    )
}

fn font_size(v: &str, parent: f32, u: &Units) -> Option<f32> {
    Some(match v {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        "smaller" => parent / 1.2,
        "larger" => parent * 1.2,
        _ => length(v, &Units { em: parent, ..*u })?.get(Some(parent)).filter(|v| *v >= 0.0)?,
    })
}

fn weight(v: &str, parent: u16) -> Option<u16> {
    Some(match v {
        "normal" => 400,
        "bold" => 700,
        "bolder" => if parent < 350 { 400 } else if parent < 550 { 700 } else { 900 },
        "lighter" => if parent < 550 { 100 } else if parent < 750 { 400 } else { 700 },
        _ => num::parse(v).filter(|n| (1.0..=1000.0).contains(n))? as u16,
    })
}

fn line_height(v: &str, u: &Units) -> Option<LineHeight> {
    if v == "normal" {
        return Some(LineHeight::Normal);
    }
    match value(v, u)? {
        Val::Num(n) if n >= 0.0 => Some(LineHeight::Times(n)),
        Val::Len(l) => l.get(Some(u.em)).filter(|v| *v >= 0.0).map(LineHeight::Px),
        _ => None,
    }
}

/// `font` kısayolu
fn font(s: &mut Style, v: &str, parent: &Style, u: &Units, names: &Names) -> Option<()> {
    let slashed = split_top(v, b'/').join(" / ");
    let w = words(&slashed);
    let mut f = Style { weight: 400, italic: false, line_height: LineHeight::Normal, ..parent.child() };
    let mut i = 0;
    loop {
        let x = *w.get(i)?;
        if let Some(px) = font_size(x, parent.font_size, u) {
            // Sayısal kalınlık (700) uzunluk değildir: length() birimsiz sayıyı reddeder
            f.font_size = px;
            break;
        }
        if matches!(x, "italic" | "oblique") {
            f.italic = true;
        } else if let Some(n) = weight(x, parent.weight).filter(|_| x != "normal") {
            f.weight = n;
        }
        i += 1;
    }
    i += 1;
    if w.get(i) == Some(&"/") {
        f.line_height = line_height(w.get(i + 1)?, &Units { em: f.font_size, ..*u })?;
        i += 2;
    }
    let fam = w.get(i..).filter(|w| !w.is_empty())?.join(" ");
    let (f2, web) = family(&fam, names);
    (s.family, s.web) = (f2.unwrap_or(parent.family), web);
    (s.font_size, s.weight, s.italic, s.line_height) = (f.font_size, f.weight, f.italic, f.line_height);
    Some(())
}

/// `font` kısaltması tek başına (canvas): aile, boyut, kalınlık, eğiklik
pub fn font_of(v: &str, parent: &Style, m: &Media, names: &Names) -> Option<Style> {
    let mut s = parent.child();
    let u = Units { em: parent.font_size, rem: 16.0, vw: m.width, vh: m.height };
    font(&mut s, &v.trim().to_ascii_lowercase(), parent, &u, names)?;
    Some(s)
}

/// Öğenin çevresi
struct Env<'a> {
    parent: &'a Style,
    units: Units,
    doc: &'a Document,
    node: NodeId,
    fonts: &'a Names,
}

fn direction(w: &str) -> Option<u8> {
    ["normal", "reverse", "alternate", "alternate-reverse"].iter().position(|x| *x == w).map(|i| [0, 1, 2, 3][i])
}

fn filling(w: &str) -> Option<(bool, bool)> {
    Some(match w {
        "none" => (false, false),
        "forwards" => (false, true),
        "backwards" => (true, false),
        "both" => (true, true),
        _ => return None,
    })
}

impl Env<'_> {
    /// Bildirimi uygular; değer geçersizse stil değişmez (None).
    fn set(&self, s: &mut Style, name: &str, raw: &str, v: &str) -> Option<()> {
        let u = &self.units;
        let v = v.trim();
        match v {
            "inherit" => {
                copy(s, name, self.parent);
                return Some(());
            }
            "initial" | "unset" | "revert" | "revert-layer" => {
                if v == "initial" || !inherited(name) {
                    copy(s, name, &Style::initial());
                } else {
                    copy(s, name, self.parent);
                }
                return Some(());
            }
            _ => {}
        }
        // Kenar adları: margin-top, border-left-color, top…
        if let Some((group, side)) = name.split_once('-').or(Some(("inset", name)))
            && let Some(i) = SIDES.iter().position(|x| side == *x || side.strip_prefix(x).is_some_and(|r| r.starts_with('-') && group == "border" && !r.ends_with("radius")))
        {
            match (group, side.rsplit('-').next()?) {
                ("margin", _) => s.margin[i] = size(v, u)?,
                ("padding", _) => s.padding[i] = length(v, u)?,
                ("inset", _) => s.inset[i] = size(v, u)?,
                ("border", "width") => s.border[i].width = line_width(v, u)?,
                ("border", "style") => s.border[i].line = line_style(v)?,
                ("border", "color") => s.border[i].color = color_of(v)?,
                ("border", _) => s.border[i] = edge(v, u)?,
                _ => return None,
            }
            return Some(());
        }
        let sides = |f: &dyn Fn(&str, &Units) -> Option<Len>| four(&words(v).into_iter().map(|w| f(w, u)).collect::<Option<Vec<_>>>()?);
        let pair = |f: &dyn Fn(&str, &Units) -> Option<Len>| -> Option<(Len, Len)> {
            let w = words(v);
            let a = f(w.first()?, u)?;
            Some((a, w.get(1).map_or(Some(a), |b| f(b, u))?))
        };
        let places = || -> Option<(Place, Place)> {
            let a = place(v).map(|p| (p, p));
            a.or_else(|| v.split_once(' ').and_then(|(a, b)| Some((place(a)?, place(b.trim())?))))
        };
        match name {
            "color" => s.color = match color_of(v)? {
                Some(c) => c,
                None => self.parent.color,
            },
            "font" => {
                font(s, v, self.parent, u, self.fonts)?;
                s.small_mono = v.ends_with(" monospace") && !v.contains(',');
            }
            "font-family" => {
                let (f, web) = family(v, self.fonts);
                (s.family, s.web) = (f.unwrap_or(s.family), web);
                s.small_mono = v.trim() == "monospace";
            }
            "font-size" => s.font_size = font_size(v, self.parent.font_size, u)?.min(2000.0),
            "font-weight" => s.weight = weight(v, self.parent.weight)?,
            "font-style" => s.italic = v.starts_with("italic") || v.starts_with("oblique"),
            "line-height" => s.line_height = line_height(v, u)?,
            "letter-spacing" => s.letter = if v == "normal" { 0.0 } else { length(v, u)?.px },
            "word-spacing" => s.word = if v == "normal" { 0.0 } else { length(v, u)?.px },
            "text-align" => {
                s.justify = v == "justify";
                s.align_blocks = v.starts_with("-webkit-") || v.starts_with("-moz-");
                s.align = match v.trim_start_matches("-webkit-").trim_start_matches("-moz-") {
                    "center" => Align::Center,
                    "right" | "end" => Align::Right,
                    "left" | "start" | "justify" => Align::Left,
                    "match-parent" => self.parent.align,
                    _ => return None,
                };
            }
            "text-indent" => s.indent = length(words(v).first()?, u)?,
            "text-transform" => s.case = match v {
                "uppercase" => Case::Upper,
                "lowercase" => Case::Lower,
                "capitalize" => Case::Title,
                _ => Case::None,
            },
            "white-space" => s.space = match v {
                "normal" => Space::Normal,
                "nowrap" => Space::Nowrap,
                "pre" => Space::Pre,
                "pre-wrap" | "break-spaces" => Space::PreWrap,
                "pre-line" => Space::PreLine,
                _ => return None,
            },
            "overflow-wrap" | "word-wrap" => s.break_word = v != "normal",
            "word-break" => {
                s.break_all = v == "break-all";
                s.break_word |= v == "break-word";
            }
            "visibility" => s.hidden = v != "visible",
            "pointer-events" => s.inert = v == "none",
            "list-style" => {
                for w in words(v) {
                    match w {
                        "inside" => s.marker_inside = true,
                        "outside" => s.marker_inside = false,
                        w if w.starts_with("url(") => {}
                        w => s.marker = marker(w).unwrap_or(Marker::Disc),
                    }
                }
            }
            "list-style-type" => s.marker = marker(v).unwrap_or(if v.starts_with(['"', '\'']) { Marker::None } else { Marker::Disc }),
            "list-style-position" => s.marker_inside = v == "inside",
            "border-collapse" => s.collapse = v == "collapse",
            "border-spacing" => {
                let (x, y) = pair(&length)?;
                s.spacing = (x.px, y.px);
            }
            "caption-side" => s.caption_bottom = v == "bottom",
            "empty-cells" => s.empty_hide = v == "hide",
            "display" => s.display = match v {
                "none" => Display::None,
                "contents" => Display::Contents,
                "inline" | "ruby" => Display::Inline,
                "inline-block" => Display::InlineBlock,
                "block" | "-webkit-box" => Display::Block,
                "flow-root" => Display::FlowRoot,
                "list-item" => Display::ListItem,
                "flex" | "-webkit-flex" => Display::Flex,
                "inline-flex" | "-webkit-inline-box" => Display::InlineFlex,
                "grid" => Display::Grid,
                "inline-grid" => Display::InlineGrid,
                "table" => Display::Table,
                "inline-table" => Display::InlineTable,
                "table-row-group" => Display::RowGroup,
                "table-header-group" => Display::HeadGroup,
                "table-footer-group" => Display::FootGroup,
                "table-row" => Display::Row,
                "table-cell" => Display::Cell,
                "table-caption" => Display::Caption,
                "table-column" | "table-column-group" => Display::None,
                _ => return None,
            },
            "position" => s.position = match v {
                "static" => Position::Static,
                "relative" => Position::Relative,
                "absolute" => Position::Absolute,
                "fixed" => Position::Fixed,
                "sticky" | "-webkit-sticky" => Position::Sticky,
                _ => return None,
            },
            "float" => s.float = match v {
                "left" | "inline-start" => Float::Left,
                "right" | "inline-end" => Float::Right,
                "none" => Float::None,
                _ => return None,
            },
            "clear" => s.clear = match v {
                "left" => (true, false),
                "right" => (false, true),
                "both" => (true, true),
                _ => (false, false),
            },
            "inset" => s.inset = sides(&size)?,
            "inset-inline" => (s.inset[3], s.inset[1]) = pair(&size)?,
            "inset-block" => (s.inset[0], s.inset[2]) = pair(&size)?,
            "z-index" => s.z = if v == "auto" { None } else { Some(num::clamp(number(v, u)?, -1.0e6, 1.0e6) as i32) },
            "width" => s.width = size(v, u)?,
            "height" => s.height = size(v, u)?,
            "min-width" => s.min_w = size(v, u)?,
            "min-height" => s.min_h = size(v, u)?,
            "max-width" => s.max_w = size(v, u)?,
            "max-height" => s.max_h = size(v, u)?,
            "box-sizing" => s.border_box = v == "border-box",
            "aspect-ratio" => s.aspect = {
                let v = v.trim_start_matches("auto").trim();
                match v.split_once('/') {
                    Some((a, b)) => Some(num::parse(a)? / num::parse(b)?),
                    None if v.is_empty() => None,
                    None => Some(number(v, u)?),
                }
                .filter(|r| *r > 0.0 && r.is_finite())
            },
            "margin" => s.margin = sides(&size)?,
            "margin-inline" => (s.margin[3], s.margin[1]) = pair(&size)?,
            "margin-block" => (s.margin[0], s.margin[2]) = pair(&size)?,
            "padding" => s.padding = sides(&length)?,
            "padding-inline" => (s.padding[3], s.padding[1]) = pair(&length)?,
            "padding-block" => (s.padding[0], s.padding[2]) = pair(&length)?,
            "border" => s.border = [edge(v, u)?; 4],
            "border-block" => (s.border[0], s.border[2]) = (edge(v, u)?, edge(v, u)?),
            "border-inline" => (s.border[1], s.border[3]) = (edge(v, u)?, edge(v, u)?),
            "border-width" => {
                let w = four(&words(v).into_iter().map(|w| line_width(w, u)).collect::<Option<Vec<_>>>()?)?;
                (0..4).for_each(|i| s.border[i].width = w[i]);
            }
            "border-style" => {
                let w = four(&words(v).into_iter().map(line_style).collect::<Option<Vec<_>>>()?)?;
                (0..4).for_each(|i| s.border[i].line = w[i]);
            }
            "border-color" => {
                let w = four(&words(v).into_iter().map(color_of).collect::<Option<Vec<_>>>()?)?;
                (0..4).for_each(|i| s.border[i].color = w[i]);
            }
            "border-radius" => {
                let v = split_top(v, b'/')[0];
                s.radius = four(&words(v).into_iter().map(|w| length(w, u)).collect::<Option<Vec<_>>>()?)?;
            }
            "border-top-left-radius" => s.radius[0] = length(words(v).first()?, u)?,
            "border-top-right-radius" => s.radius[1] = length(words(v).first()?, u)?,
            "border-bottom-right-radius" => s.radius[2] = length(words(v).first()?, u)?,
            "border-bottom-left-radius" => s.radius[3] = length(words(v).first()?, u)?,
            "outline" => s.outline = edge(v, u)?,
            "outline-width" => s.outline.width = line_width(v, u)?,
            "outline-style" => s.outline.line = line_style(v)?,
            "outline-color" => s.outline.color = color_of(v)?,
            "background" => {
                let (l, c) = background(raw, v, u)?;
                s.bg = c;
                s.layers = Rc::new(l);
                s.bg_text = words(v).contains(&"text");
            }
            "background-clip" => s.bg_text = split_top(v, b',').iter().any(|w| w.trim() == "text"),
            "-webkit-text-fill-color" => s.ink = color_of(v)?,
            "background-color" => s.bg = color_of(v)?.unwrap_or(s.color),
            "background-image" => {
                let old = s.layers.first().cloned().unwrap_or(LAYER);
                let l = split_top(raw, b',').into_iter().zip(split_top(v, b',')).map(|(r, l)| picture(r.trim(), l.trim(), u)).collect::<Option<Vec<_>>>()?;
                s.layers = Rc::new(l.into_iter().map(|picture| Layer { picture, ..old.clone() }).collect());
            }
            "background-position" | "background-size" | "background-repeat" | "background-position-x" | "background-position-y" => {
                let l = Rc::make_mut(&mut s.layers);
                if l.is_empty() {
                    // background-image sonra gelebilir
                    l.push(LAYER.clone());
                }
                let list = split_top(v, b',');
                for (i, l) in l.iter_mut().enumerate() {
                    let v = list[i % list.len()].trim();
                    match name {
                        "background-position" => l.pos = position(v, u)?,
                        "background-position-x" => l.pos.0 = position(v, u)?.0,
                        "background-position-y" => l.pos.1 = if matches!(v, "top" | "bottom") { position(v, u)?.1 } else { position(v, u)?.0 },
                        "background-size" => l.size = bg_size(v, u)?,
                        _ => {
                            let w = words(v);
                            l.repeat = match w[..] {
                                [a] => bg_repeat(a)?,
                                [a, b] => (bg_repeat(a)?.0, bg_repeat(b)?.1),
                                _ => return None,
                            };
                        }
                    }
                }
            }
            "mask" | "mask-image" | "-webkit-mask" | "-webkit-mask-image" => s.masked = !v.starts_with("none") && v.contains("url("),
            "box-shadow" => s.shadows = Rc::new(if v == "none" { Vec::new() } else { shadows(v, u)? }),
            "fill" => s.fill = if v == "currentcolor" { Some(s.color) } else if v == "none" { Some(0) } else { Some(color_of(v)??) },
            "accent-color" => s.accent = if v == "auto" { None } else { color_of(v)? },
            "appearance" => s.plain = v == "none",
            // Yalnızca bulanıklık; ötekiler rengi değiştirir ama okunurluğu bozmaz
            "filter" => {
                s.blur = words(v).iter().find_map(|w| w.strip_prefix("blur(")?.strip_suffix(')')).and_then(|w| length(w.trim(), u)).map_or(0.0, |l| l.px.clamp(0.0, 400.0));
            }
            "opacity" => s.opacity = num::clamp(match value(v, u)? {
                Val::Num(n) => n,
                Val::Len(l) => l.pct,
            }, 0.0, 1.0),
            "overflow" | "overflow-x" | "overflow-y" => {
                let w = words(v);
                let (x, y) = (*w.first()?, *w.get(1).or(w.first())?);
                let one = |w: &str| (w != "visible", matches!(w, "auto" | "scroll" | "overlay"));
                if name != "overflow-y" {
                    (s.clip_x, s.scroll_x) = one(x);
                }
                if name != "overflow-x" {
                    (s.clip_y, s.scroll_y) = one(y);
                }
            }
            // Yalnızca ekran okuyucuya seslenen öğeler böyle gizlenir
            "clip" | "clip-path" => {
                let z = v.replace([' ', ','], "");
                s.vanish = z.contains("inset(50%)") || z.contains("inset(100%)") || z.contains("rect(0000)") || z.contains("rect(0px0px0px0px)") || z.contains("rect(1px1px1px1px)") || z.contains("polygon(0px0px0px0px)") || z.contains("circle(0)");
            }
            "text-overflow" => s.ellipsis = v.contains("ellipsis"),
            "-webkit-line-clamp" | "line-clamp" => s.line_clamp = number(v, u).filter(|n| *n >= 1.0).map(|n| n as usize),
            "-webkit-box-orient" => {}
            "text-decoration" | "text-decoration-line" => {
                let w = words(v);
                (s.underline, s.strike, s.overline) = (w.contains(&"underline"), w.contains(&"line-through"), w.contains(&"overline"));
                if name == "text-decoration" {
                    s.deco_color = w.iter().find_map(|w| color::parse(w));
                }
            }
            "text-decoration-color" => s.deco_color = color_of(v)?,
            "vertical-align" => s.valign = match v {
                "baseline" => VAlign::Baseline,
                "sub" => VAlign::Sub,
                "super" => VAlign::Super,
                "top" => VAlign::Top,
                "middle" => VAlign::Middle,
                "bottom" => VAlign::Bottom,
                "text-top" => VAlign::TextTop,
                "text-bottom" => VAlign::TextBottom,
                _ => VAlign::Shift(length(v, u)?.get(Some(s.font_size * 1.2))?),
            },
            "object-fit" => s.fit = match v {
                "fill" => Fit::Fill,
                "contain" => Fit::Contain,
                "cover" => Fit::Cover,
                "none" => Fit::None,
                "scale-down" => Fit::ScaleDown,
                _ => return None,
            },
            "image-rendering" => s.pixelated = matches!(v, "pixelated" | "crisp-edges" | "-moz-crisp-edges" | "optimize-contrast"),
            "object-position" => s.fit_pos = position(v, u)?,
            "transform" => {
                let mut m: Vec<Op> = Vec::new();
                for f in words(&v.replace(')', ") ")) {
                    let Some((n, a)) = f.strip_suffix(')').and_then(|f| f.split_once('(')) else { continue };
                    let a: Vec<&str> = split_top(a, b',').into_iter().map(str::trim).collect();
                    let len = |i: usize| a.get(i).and_then(|v| length(v, u)).unwrap_or(Len::ZERO);
                    let num = |i: usize, or: f32| a.get(i).and_then(|v| v.strip_suffix('%').map_or_else(|| number(v, u), |v| number(v, u).map(|v| v / 100.0))).unwrap_or(or);
                    let turn = |i: usize| a.get(i).and_then(|v| angle(v)).unwrap_or(0.0).to_radians();
                    m.push(match n {
                        "translate" | "translate3d" => Op::Slide(len(0), len(1)),
                        "translatex" => Op::Slide(len(0), Len::ZERO),
                        "translatey" => Op::Slide(Len::ZERO, len(0)),
                        "scale" => Op::Scale(num(0, 1.0), num(1, num(0, 1.0))),
                        "scale3d" => Op::Scale(num(0, 1.0), num(1, 1.0)),
                        "scalex" => Op::Scale(num(0, 1.0), 1.0),
                        "scaley" => Op::Scale(1.0, num(0, 1.0)),
                        "rotate" | "rotatez" => Op::Spin(turn(0)),
                        "rotatex" => Op::Tilt(true, turn(0)),
                        "rotatey" => Op::Tilt(false, turn(0)),
                        "rotate3d" if num(2, 0.0) != 0.0 => Op::Spin(turn(3) * num(2, 1.0).signum()),
                        "rotate3d" => Op::Tilt(num(0, 0.0) != 0.0, turn(3)),
                        "skew" => Op::Skew(turn(0), turn(1)),
                        "skewx" => Op::Skew(turn(0), 0.0),
                        "skewy" => Op::Skew(0.0, turn(0)),
                        "matrix" | "matrix3d" => {
                            let at = if n == "matrix" { [0, 1, 2, 3, 4, 5] } else { [0, 1, 4, 5, 12, 13] };
                            let v = at.map(|i| num(i, 0.0));
                            Op::Flat(Turn { m: [v[0], v[1], v[2], v[3]], t: (v[4], v[5]), ..Turn::ID })
                        }
                        _ => continue,
                    });
                }
                s.moves_mut().transform = m;
            }
            "transition" | "animation" => {
                let own = |s: &mut Style| {
                    let m = s.motion_mut();
                    if name == "transition" {
                        (m.props, m.times, m.waits, m.eases) = Default::default();
                    } else {
                        (m.names, m.play_times, m.play_waits, m.play_eases) = Default::default();
                        (m.counts, m.flips, m.fills, m.paused) = Default::default();
                    }
                };
                own(s);
                for (part, raw) in split_top(v, b',').into_iter().zip(split_top(raw.trim(), b',')) {
                    let (mut id, mut times, mut ease, mut count, mut flip, mut fill, mut paused) = (None, [None; 2], Ease::EASE, 1.0, 0, (false, false), false);
                    for (w, r) in words(part).into_iter().zip(words(raw)) {
                        if let Some(t) = motion::time(w) {
                            if times[0].is_none() { times[0] = Some(t) } else { times[1] = Some(t) }
                        } else if let Some(e) = Ease::parse(w) {
                            ease = e;
                        } else if name == "animation" && (w == "infinite" || number(w, u).is_some()) {
                            count = number(w, u).unwrap_or(f32::INFINITY);
                        } else if name == "animation" && (direction(w).is_some() || filling(w).is_some_and(|_| w != "none") || matches!(w, "running" | "paused")) {
                            flip = direction(w).unwrap_or(flip);
                            fill = filling(w).unwrap_or(fill);
                            paused |= w == "paused";
                        } else if !matches!(w, "allow-discrete" | "normal") {
                            id = Some(if name == "animation" { r.trim_matches(|c| matches!(c, '"' | '\'')).to_owned() } else { w.to_owned() });
                        }
                    }
                    let m = s.motion_mut();
                    let (t, d) = (times[0].unwrap_or(0.0), times[1].unwrap_or(0.0));
                    if name == "transition" {
                        m.props.push(id.unwrap_or_else(|| "all".to_owned()));
                        (m.times.push(t), m.waits.push(d), m.eases.push(ease));
                    } else if let Some(id) = id {
                        m.names.push(id);
                        (m.play_times.push(t), m.play_waits.push(d), m.play_eases.push(ease), m.counts.push(count));
                        (m.flips.push(flip), m.fills.push(fill), m.paused.push(paused));
                    }
                }
                let m = s.motion_mut();
                if name == "animation" {
                    m.names.iter_mut().filter(|n| *n == "none").for_each(String::clear);
                }
                if *m == Motion::default() || m.names.iter().all(String::is_empty) && m.times.iter().chain(&m.waits).all(|t| *t <= 0.0) {
                    s.motion = None;
                }
            }
            n if n.starts_with("transition-") || n.starts_with("animation-") => {
                let l = || split_top(v, b',').into_iter().map(str::trim);
                let times = || l().map(motion::time).collect::<Option<Vec<f32>>>();
                let eases = || l().map(Ease::parse).collect::<Option<Vec<Ease>>>();
                let m = s.motion_mut();
                match n {
                    "transition-property" => m.props = l().map(str::to_owned).collect(),
                    "transition-duration" => m.times = times()?,
                    "transition-delay" => m.waits = times()?,
                    "transition-timing-function" => m.eases = eases()?,
                    "animation-name" => m.names = split_top(raw.trim(), b',').into_iter().map(|n| n.trim().trim_matches(|c| matches!(c, '"' | '\'')).to_owned()).map(|n| if n == "none" { String::new() } else { n }).collect(),
                    "animation-duration" => m.play_times = times()?,
                    "animation-delay" => m.play_waits = times()?,
                    "animation-timing-function" => m.play_eases = eases()?,
                    "animation-iteration-count" => m.counts = l().map(|w| if w == "infinite" { Some(f32::INFINITY) } else { number(w, u) }).collect::<Option<_>>()?,
                    "animation-direction" => m.flips = l().map(direction).collect::<Option<_>>()?,
                    "animation-fill-mode" => m.fills = l().map(filling).collect::<Option<_>>()?,
                    "animation-play-state" => m.paused = l().map(|w| w == "paused").collect(),
                    _ => {}
                }
            }
            "transform-origin" => {
                let w: Vec<&str> = words(v).into_iter().take(2).collect();
                s.origin = position(&w.join(" "), u)?;
            }
            "rotate" => {
                let a = words(v).iter().find_map(|w| angle(w)).unwrap_or(0.0).to_radians();
                s.moves_mut().rotate = a;
            }
            "scale" => {
                let w: Vec<f32> = words(v).iter().filter_map(|w| w.strip_suffix('%').map_or_else(|| number(w, u), |v| number(v, u).map(|v| v / 100.0))).collect();
                let x = w.first().copied().unwrap_or(1.0);
                s.moves_mut().scale = (x, w.get(1).copied().unwrap_or(x));
            }
            "translate" => {
                let w = words(v);
                s.moves_mut().translate = (length(w.first()?, u).unwrap_or(Len::ZERO), w.get(1).and_then(|w| length(w, u)).unwrap_or(Len::ZERO));
            }
            "flex-direction" => {
                s.flex_col = v.starts_with("column");
                s.reverse = v.ends_with("-reverse");
            }
            "flex-wrap" => {
                s.wrap = v != "nowrap";
                s.wrap_reverse = v == "wrap-reverse";
            }
            "flex-flow" => {
                for w in words(v) {
                    self.set(s, if w.contains("wrap") { "flex-wrap" } else { "flex-direction" }, w, w)?;
                }
            }
            "flex-grow" => s.grow = number(v, u)?.max(0.0),
            "flex-shrink" => s.shrink = number(v, u)?.max(0.0),
            "flex-basis" => s.basis = if v == "content" { Len { kind: LenKind::MaxContent, ..Len::ZERO } } else { size(v, u)? },
            "flex" => {
                (s.grow, s.shrink, s.basis) = match v {
                    "none" => (0.0, 0.0, Len::AUTO),
                    "auto" => (1.0, 1.0, Len::AUTO),
                    _ => {
                        let (mut g, mut k, mut b, mut n) = (1.0, 1.0, Len::pct(0.0), 0);
                        for w in words(v) {
                            match number(w, u) {
                                Some(x) if n == 0 => (g, n) = (x, 1),
                                Some(x) if n == 1 => (k, n) = (x, 2),
                                _ => b = size(w, u)?,
                            }
                        }
                        (g.max(0.0), k.max(0.0), b)
                    }
                }
            }
            "order" => s.order = number(v, u)? as i32,
            "gap" | "grid-gap" => s.gap = pair(&size)?,
            "row-gap" | "grid-row-gap" => s.gap.0 = size(v, u)?,
            "column-gap" | "grid-column-gap" => s.gap.1 = size(v, u)?,
            "justify-content" => s.justify_content = place(v)?,
            "align-content" => s.align_content = place(v)?,
            "align-items" => s.align_items = place(v)?,
            "align-self" => s.align_self = place(v)?,
            "justify-items" => s.justify_items = place(v.trim_start_matches("legacy").trim())?,
            "justify-self" => s.justify_self = place(v)?,
            "place-content" => (s.align_content, s.justify_content) = places()?,
            "place-items" => (s.align_items, s.justify_items) = places()?,
            "place-self" => (s.align_self, s.justify_self) = places()?,
            "grid-template-columns" => Rc::make_mut(&mut s.grid).cols = tracks(v, u)?,
            "grid-template-rows" => Rc::make_mut(&mut s.grid).rows = tracks(v, u)?,
            "grid-auto-columns" => Rc::make_mut(&mut s.grid).auto_cols = words(v).iter().map(|w| track(w, u)).collect::<Option<_>>()?,
            "grid-auto-rows" => Rc::make_mut(&mut s.grid).auto_rows = words(v).iter().map(|w| track(w, u)).collect::<Option<_>>()?,
            "grid-auto-flow" => Rc::make_mut(&mut s.grid).flow_col = v.contains("column"),
            "grid-template-areas" => {
                let rows = if v == "none" { Vec::new() } else { v.split(['"', '\'']).skip(1).step_by(2).map(|r| r.split_ascii_whitespace().map(String::from).collect()).collect() };
                Rc::make_mut(&mut s.grid).areas = rows;
            }
            "grid-template" | "grid" => {
                if v == "none" {
                    s.grid = Rc::default();
                } else if v.contains(['"', '\'']) {
                    // "a b" 40px "c d" 1fr / 1fr 2fr
                    let p = split_top(v, b'/');
                    let g = Rc::make_mut(&mut s.grid);
                    if let Some(c) = p.get(1) {
                        g.cols = tracks(c.trim(), u)?;
                    }
                    (g.areas, g.rows) = (Vec::new(), Tracks::default());
                    for w in words(p[0]) {
                        if w.starts_with(['"', '\'']) {
                            g.areas.push(w.trim_matches(['"', '\'']).split_ascii_whitespace().map(String::from).collect());
                            g.rows.list.push(Track::Size(Len::AUTO));
                        } else if let (Some(t), Some(l)) = (track(w, u), g.rows.list.last_mut()) {
                            *l = t;
                        }
                    }
                } else {
                    let p = split_top(v, b'/');
                    let g = Rc::make_mut(&mut s.grid);
                    g.rows = tracks(p[0].trim(), u).unwrap_or_default();
                    g.cols = tracks(p.get(1)?.trim(), u)?;
                }
            }
            "grid-area" => {
                let p = split_top(v, b'/');
                let l = |i: usize| p.get(i).map(|s| grid_line(s, u));
                let a = l(0)?;
                let same = |g: &GridLine| if let GridLine::Name(_) = g { g.clone() } else { GridLine::Auto };
                let b = l(1).unwrap_or_else(|| same(&a));
                let c = l(2).unwrap_or_else(|| same(&a));
                let d = l(3).unwrap_or_else(|| same(&b));
                s.area = Rc::new([a, b, c, d]);
            }
            "grid-row" | "grid-column" => {
                let i = (name == "grid-column") as usize;
                let p = split_top(v, b'/');
                let a = grid_line(p[0], u);
                let b = p.get(1).map(|s| grid_line(s, u)).unwrap_or(if let GridLine::Name(_) = a { a.clone() } else { GridLine::Auto });
                let g = Rc::make_mut(&mut s.area);
                (g[i], g[i + 2]) = (a, b);
            }
            "grid-row-start" => Rc::make_mut(&mut s.area)[0] = grid_line(v, u),
            "grid-column-start" => Rc::make_mut(&mut s.area)[1] = grid_line(v, u),
            "grid-row-end" => Rc::make_mut(&mut s.area)[2] = grid_line(v, u),
            "grid-column-end" => Rc::make_mut(&mut s.area)[3] = grid_line(v, u),
            "column-count" | "columns" => s.columns = words(v).iter().find_map(|w| number(w, u)).filter(|n| *n >= 1.0).map(|n| n.min(50.0) as usize),
            "table-layout" => s.fixed_table = v == "fixed",
            "content" => s.content = content(raw, self.doc, self.node),
            "content-visibility" => s.reveal = v == "visible",
            "counter-reset" | "counter-increment" | "counter-set" => {
                let k = ["counter-reset", "counter-increment", "counter-set"].iter().position(|p| *p == name)?;
                let mut list: Vec<(String, i32)> = Vec::new();
                for w in words(raw).into_iter().filter(|w| *w != "none") {
                    match (num::parse(w), list.last_mut()) {
                        (Some(n), Some(l)) => l.1 = n as i32,
                        _ => list.push((w.to_owned(), (k == 1) as i32)),
                    }
                }
                let mut all = s.counters.as_ref().map_or_else(Default::default, |c| (**c).clone());
                all[k] = list;
                s.counters = Some(Rc::new(all));
            }
            _ => return None,
        }
        Some(())
    }

    fn apply(&self, s: &mut Style, name: &str, raw: &str, low: &str) {
        if raw.contains("var(") {
            if let Some(v) = substitute(raw, &s.vars, 0) {
                let v = v.trim();
                let l = v.to_ascii_lowercase();
                if !v.is_empty() {
                    let _ = self.set(s, name, v, &l);
                }
            }
        } else {
            let _ = self.set(s, name, raw, low);
        }
    }
}

// ───────────────────────────── Basamaklama ─────────────────────────────

/// Eski HTML öznitelikleri → bildirimler
fn hints(doc: &Document, n: NodeId, out: &mut Vec<Decl>) {
    let tag = selector::tag(doc, n);
    let attr = |k: &str| selector::attr(doc, n, k).map(str::trim).filter(|v| !v.is_empty());
    let mut add = |name: &'static str, value: String| out.push(Decl { name: Cow::Borrowed(name), lower: value.to_ascii_lowercase(), value, important: false });
    let dim = |v: &str| -> Option<String> {
        let e = v.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(v.len());
        num::parse(&v[..e]).map(|n| alloc::format!("{n}{}", if v[e..].starts_with('%') { "%" } else { "px" }))
    };
    let hex = |v: &str| if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) { alloc::format!("#{v}") } else { v.to_owned() };
    let table = matches!(tag, "table" | "td" | "th" | "tr" | "thead" | "tbody" | "tfoot");
    if (table || matches!(tag, "body"))
        && let Some(c) = attr("bgcolor")
    {
        add("background-color", hex(c));
    }
    if (table || tag == "body")
        && let Some(b) = attr("background")
    {
        add("background-image", alloc::format!("url(\"{b}\")"));
    }
    if matches!(tag, "table" | "td" | "th" | "col" | "colgroup" | "img" | "iframe" | "video" | "canvas" | "object" | "embed" | "hr" | "pre" | "input") {
        if let Some(w) = attr("width").and_then(dim).filter(|_| tag != "input" || attr("type").is_some_and(|t| t.eq_ignore_ascii_case("image"))) {
            add("width", w);
        }
        if let Some(h) = attr("height").and_then(dim).filter(|_| !matches!(tag, "hr" | "pre" | "input")) {
            add("height", h);
        }
    }
    if tag == "tr"
        && let Some(h) = attr("height").and_then(dim)
    {
        add("height", h);
    }
    if matches!(tag, "img" | "video" | "iframe" | "object") {
        for (k, a, b) in [("hspace", "margin-left", "margin-right"), ("vspace", "margin-top", "margin-bottom")] {
            if let Some(v) = attr(k).and_then(dim) {
                add(a, v.clone());
                add(b, v);
            }
        }
        if let Some(b) = attr("border").and_then(dim).filter(|_| tag == "img") {
            add("border", alloc::format!("{b} solid"));
        }
    }
    if let Some(a) = attr("align").map(|a| a.to_ascii_lowercase()) {
        match (tag, a.as_str()) {
            ("img" | "iframe" | "object" | "table", "left" | "right") => add("float", a),
            ("table", "center") => {
                add("margin-left", "auto".into());
                add("margin-right", "auto".into());
            }
            ("img" | "input", "middle" | "absmiddle") => add("vertical-align", "middle".into()),
            ("img" | "input", "top" | "bottom") => add("vertical-align", a),
            ("hr", "left") => add("margin-left", "0".into()),
            ("hr", "right") => add("margin-right", "0".into()),
            ("caption", "bottom") => add("caption-side", a),
            ("div" | "td" | "th" | "tr" | "thead" | "tbody" | "tfoot", "center" | "middle") => add("text-align", "-webkit-center".into()),
            ("div" | "td" | "th" | "tr", "right" | "left") => add("text-align", alloc::format!("-webkit-{a}")),
            ("p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "legend" | "caption", "center" | "left" | "right" | "justify") => add("text-align", a),
            _ => {}
        }
    }
    if table
        && let Some(v) = attr("valign")
    {
        add("vertical-align", v.to_ascii_lowercase());
    }
    if matches!(tag, "td" | "th") {
        if attr("nowrap").is_some() || selector::attr(doc, n, "nowrap").is_some() {
            add("white-space", "nowrap".into());
        }
        // Tablonun cellpadding ve border değerleri hücrelere uygulanır
        let mut p = doc.nodes[n].parent;
        while p != 0 && doc.tag(p) != "table" {
            p = doc.nodes[p].parent;
        }
        if let Some(v) = doc.attr(p, "cellpadding").and_then(dim) {
            add("padding", v);
        }
        if doc.attr(p, "border").is_some_and(|b| b.trim() != "0") {
            add("border", "1px inset #808080".into());
        }
    }
    if tag == "table" {
        if let Some(v) = attr("cellspacing").and_then(dim) {
            add("border-spacing", v);
        }
        if let Some(b) = selector::attr(doc, n, "border").filter(|b| b.trim() != "0") {
            add("border", alloc::format!("{} outset #808080", dim(b).unwrap_or("1px".into())));
        }
    }
    if tag == "font" {
        if let Some(c) = attr("color") {
            add("color", hex(c));
        }
        if let Some(f) = attr("face") {
            add("font-family", f.to_owned());
        }
        if let Some(z) = attr("size") {
            let k = z.trim_start_matches(['+', '-']).parse::<i32>().unwrap_or(3);
            let k = if z.starts_with('+') { 3 + k } else if z.starts_with('-') { 3 - k } else { k };
            add("font-size", ["x-small", "small", "medium", "large", "x-large", "xx-large", "xxx-large"][(k.clamp(1, 7) - 1) as usize].to_owned());
        }
    }
    if tag == "body" {
        if let Some(c) = attr("text") {
            add("color", hex(c));
        }
        for (k, a, b) in [("marginwidth", "margin-left", "margin-right"), ("marginheight", "margin-top", "margin-bottom"), ("leftmargin", "margin-left", "margin-right"), ("topmargin", "margin-top", "margin-bottom")] {
            if let Some(v) = attr(k).and_then(dim) {
                add(a, v.clone());
                add(b, v);
            }
        }
    }
    if tag == "a"
        && let Some(c) = selector::attr(doc, 0, "link").filter(|_| attr("href").is_some())
    {
        add("color", hex(c));
    }
    if tag == "br"
        && let Some(c) = attr("clear")
    {
        add("clear", if c.eq_ignore_ascii_case("all") { "both".into() } else { c.to_ascii_lowercase() });
    }
    if matches!(tag, "ol" | "ul" | "li")
        && let Some(t) = attr("type")
    {
        let t = match t {
            "1" => "decimal",
            "a" => "lower-alpha",
            "A" => "upper-alpha",
            "i" => "lower-roman",
            "I" => "upper-roman",
            t => t,
        };
        add("list-style-type", t.to_ascii_lowercase());
    }
    if tag == "hr" {
        if let Some(c) = attr("color") {
            add("border-color", hex(c));
        }
        if let Some(v) = attr("size").and_then(dim) {
            add("height", v);
        }
    }
    if tag == "textarea" && selector::attr(doc, n, "wrap").is_some_and(|w| w.eq_ignore_ascii_case("off")) {
        add("white-space", "pre".into());
    }
}

/// Değer bu değişkene `var()` ile başvuruyor mu
fn mentions(v: &str, name: &str) -> bool {
    v.match_indices("var(").any(|(i, _)| v[i + 4..].trim_start().strip_prefix(name).is_some_and(|r| r.trim_start().starts_with([')', ','])))
}

/// Stil metnindeki göreli `url(…)` ve `@import` adreslerini stil dosyasının
/// adresine göre tam adrese çevirir.
pub fn absolute_urls(css: &str, base: &super::url::Url) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("url(") {
        out.push_str(&rest[..i + 4]);
        rest = &rest[i + 4..];
        let t = rest.trim_start();
        let (body, len) = match t.bytes().next() {
            Some(q @ (b'"' | b'\'')) => match t[1..].find(q as char) {
                Some(e) => (&t[1..1 + e], rest.len() - t.len() + e + 2),
                None => break,
            },
            _ => match t.find(')') {
                Some(e) => (t[..e].trim_end(), rest.len() - t.len() + e),
                None => break,
            },
        };
        match base.join(body).filter(|_| !body.starts_with("data:") && !body.starts_with('#') && !body.contains('\\')) {
            Some(u) => {
                out.push('"');
                out.push_str(&u.to_string().replace('"', "%22"));
                out.push('"');
            }
            None => out.push_str(&rest[..len]),
        }
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

/// Bütün öğelerin hesaplanmış stilleri
pub struct Styles {
    pub html: Rc<Style>,
    pub nodes: Vec<Option<Rc<Style>>>,
    pub before: BTreeMap<NodeId, Rc<Style>>,
    pub after: BTreeMap<NodeId, Rc<Style>>,
}

/// Betiğin verdiği karelerin (`0% { opacity: 0 } …`) çözülmüş hâli
pub fn keyframes(css: &str) -> Frames {
    let mut s = Sheet::default();
    s.keyframes("k", css);
    s.frames.remove("k").unwrap_or_default()
}

struct Cascade<'a> {
    motions: Option<&'a mut Motions>,
    tree: Tree<'a>,
    ua: &'a Sheet,
    author: &'a Sheet,
    media: Media,
    rem: f32,
    /// (ebeveyn stil, tarayıcı kuralları, sayfa kuralları) → stil
    cache: BTreeMap<(usize, Vec<u32>, Vec<u32>), Rc<Style>>,
    ua_hits: Vec<u32>,
    hits: Vec<u32>,
}

impl Cascade<'_> {
    /// Geçiş ve animasyonların o anki görünümü
    fn moving(&mut self, n: NodeId, part: u8, parent: &Rc<Style>, s: Rc<Style>) -> Rc<Style> {
        let Some(m) = self.motions.take() else { return s };
        let env = Env { parent, units: Units { em: s.font_size, rem: self.rem, vw: self.media.width, vh: self.media.height }, doc: self.tree.doc, node: n, fonts: &self.author.fonts };
        let find = |name: &str| self.author.frames.get(name).cloned();
        let build = |r: &Raw| {
            let mut k = (*s).clone();
            for d in r.decls.iter().filter(|d| !d.name.starts_with("--")) {
                env.apply(&mut k, &d.name, &d.value, d.low());
            }
            Rc::new(k)
        };
        let out = m.step((n, part), &s, &find, &build);
        self.motions = Some(m);
        out
    }

    fn compute(&mut self, n: NodeId, parent: &Rc<Style>, generated: Option<Generated>) -> Option<Rc<Style>> {
        let doc = self.tree.doc;
        self.ua_hits.clear();
        self.hits.clear();
        self.ua.collect(self.tree, n, generated, &mut self.ua_hits);
        self.author.collect(self.tree, n, generated, &mut self.hits);
        if generated.is_some() && self.ua_hits.is_empty() && self.hits.is_empty() {
            return None;
        }
        let mut hint = Vec::new();
        let mut inline = Vec::new();
        if generated.is_none() {
            hints(doc, n, &mut hint);
            if let Some(s) = selector::attr(doc, n, "style") {
                inline.extend(split_top(&strip_comments(s), b';').into_iter().filter_map(declaration));
            }
        }
        // Aynı ebeveyn ve aynı kurallar: aynı stil (liste, tablo satırları…)
        let shared = generated.is_none() && hint.is_empty() && inline.is_empty();
        let key = (Rc::as_ptr(parent) as usize, self.ua_hits.clone(), self.hits.clone());
        if shared && let Some(s) = self.cache.get(&key) {
            return Some(s.clone());
        }
        let ua = self.ua_hits.iter().flat_map(|&r| self.ua.rules[r as usize].decls.iter());
        let author = || self.hits.iter().flat_map(|&r| self.author.rules[r as usize].decls.iter());
        let list: Vec<&Decl> = ua
            .chain(hint.iter())
            .chain(author().filter(|d| !d.important))
            .chain(inline.iter().filter(|d| !d.important))
            .chain(author().filter(|d| d.important))
            .chain(inline.iter().filter(|d| d.important))
            .collect();

        let mut s = parent.child();
        // Değişkenler önce: yalnızca gerçekten değişen varsa kopyalanır
        for d in list.iter().filter(|d| d.name.starts_with("--")) {
            if s.vars.get(&*d.name) == Some(&d.value) {
                continue;
            }
            match d.value.as_str() {
                "inherit" | "unset" => {}
                // Kendine başvuran değer (--x: var(--x)) ebeveyndekiyle çözülür
                v if mentions(v, &d.name) => {
                    if let Some(v) = substitute(v, &parent.vars, 0) {
                        Rc::make_mut(&mut s.vars).insert(d.name.to_string(), v);
                    }
                }
                v => {
                    let v = v.to_owned();
                    Rc::make_mut(&mut s.vars).insert(d.name.to_string(), v);
                }
            }
        }
        let units = Units { em: parent.font_size, rem: self.rem, vw: self.media.width, vh: self.media.height };
        let mut env = Env { parent, units, doc, node: n, fonts: &self.author.fonts };
        // Yazı boyutu em'in tabanıdır, renk currentcolor'ın
        let early = |d: &Decl| matches!(&*d.name, "font-size" | "font" | "font-family" | "color");
        let mut fixed = false;
        for d in list.iter().filter(|d| early(d)) {
            env.apply(&mut s, &d.name, &d.value, d.low());
            if matches!(&*d.name, "font-size" | "font") {
                let v = if d.low().contains("var(") { substitute(d.low(), &s.vars, 0).unwrap_or_default() } else { d.low().to_owned() };
                fixed = v.bytes().any(|b| b.is_ascii_digit()) && ["px", "rem", "pt", "vw", "vh", "cm", "in", "pc"].iter().any(|u| v.contains(u));
            }
        }
        if s.small_mono != parent.small_mono && !fixed {
            s.font_size *= if s.small_mono { 0.8125 } else { 1.0 / 0.8125 };
        }
        env.units.em = s.font_size;
        for d in list.iter().filter(|d| !early(d) && !d.name.starts_with("--")) {
            env.apply(&mut s, &d.name, &d.value, d.low());
        }
        self.fix(&mut s, n, generated);
        let s = Rc::new(s);
        if shared {
            self.cache.insert(key, s.clone());
        }
        Some(s)
    }

    /// Birbirine bağlı özellikler
    fn fix(&self, s: &mut Style, n: NodeId, generated: Option<Generated>) {
        s.settle();
        // Biri kırpılıyorsa öteki eksen de görünür kalamaz (auto olur)
        if s.clip_x != s.clip_y {
            (s.scroll_x, s.scroll_y) = (s.scroll_x || !s.clip_x, s.scroll_y || !s.clip_y);
            (s.clip_x, s.clip_y) = (true, true);
        }
        if s.is_out_of_flow() {
            s.float = Float::None;
        }
        if s.float != Float::None || s.is_out_of_flow() || n == HTML || n == 0 && generated.is_none() {
            s.display = blockify(s.display);
        }
        if n == HTML || n == 0 && generated.is_none() {
            // Betikle açılan sayfalar (body { visibility: hidden; opacity: 0 }) yine de görünsün
            s.hidden = false;
            s.opacity = 1.0;
            s.vanish = false;
            if s.display == Display::None {
                s.display = Display::Block;
            }
        }
    }

    fn walk(&mut self, n: NodeId, parent: &Rc<Style>, out: &mut Styles, depth: usize) {
        let doc = self.tree.doc;
        if doc.tag(n).is_empty() || depth > 260 {
            return;
        }
        let Some(s) = self.compute(n, parent, None) else { return };
        let mut s = self.moving(n, 0, parent, s);
        if s.display != Display::None {
            for (g, map) in [(Generated::Before, &mut out.before), (Generated::After, &mut out.after)] {
                if let Some(p) = self.compute(n, &s, Some(g)).filter(|p| p.content.is_some() && p.display != Display::None) {
                    let part = if g == Generated::Before { 1 } else { 2 };
                    let p = self.moving(n, part, &s, p);
                    map.insert(n, p);
                }
            }
            // Boş alan yazısı ve ilerleme çubuğu öğenin kendi stilinde taşınır
            let part = match doc.tag(n) {
                "input" | "textarea" => Some(Generated::Placeholder),
                "progress" | "meter" => Some(Generated::Bar),
                _ => None,
            };
            if let Some(g) = part
                && let Some(p) = self.compute(n, &s, Some(g))
            {
                let c = if g == Generated::Bar { p.bg } else { p.color };
                if c >> 24 != 0 {
                    Rc::make_mut(&mut s).tint = Some(c);
                }
            }
            if doc.tag(n) != "svg" {
                // Kapalı <details>: özet dışındakiler sayfanın kuralları ne derse desin gizlidir
                let shut = doc.tag(n) == "details" && doc.attr(n, "open").is_none() && !self.compute(n, &s, Some(Generated::Details)).is_some_and(|p| p.reveal);
                if shut {
                    Rc::make_mut(&mut s).shut = true;
                }
                let summary = doc.children(n).iter().copied().find(|&c| doc.tag(c) == "summary");
                for &c in doc.children(n) {
                    if shut && Some(c) != summary {
                        continue;
                    }
                    self.walk(c, &s, out, depth + 1);
                }
            }
        }
        out.nodes[n] = Some(s);
    }
}

pub fn blockify(d: Display) -> Display {
    match d {
        Display::Inline | Display::InlineBlock | Display::RowGroup | Display::HeadGroup | Display::FootGroup | Display::Row | Display::Cell | Display::Caption => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        Display::InlineTable => Display::Table,
        d => d,
    }
}

/// Tarayıcının kendi stil sayfası
pub fn user_agent(media: &Media) -> Sheet {
    Sheet::parse(include_str!("ua.css"), media)
}

/// Belgenin bütün stillerini hesaplar. `zoom`: 1.0 = %100 (kök yazı boyutu değil,
/// görünüm alanı ayrıca bölünmelidir).
pub fn compute(doc: &Document, ua: &Sheet, author: &Sheet, media: Media) -> Styles {
    compute_at(doc, ua, author, media, None)
}

/// [`compute`]; `motions` verilirse geçiş ve animasyonlar da işler.
pub fn compute_at(doc: &Document, ua: &Sheet, author: &Sheet, media: Media, motions: Option<&mut Motions>) -> Styles {
    let order = Order::new(doc);
    let mut c = Cascade { motions, tree: Tree { doc, order: &order }, ua, author, media, rem: 16.0, cache: BTreeMap::new(), ua_hits: Vec::new(), hits: Vec::new() };
    let root = Rc::new(Style::initial());
    let html = c.compute(HTML, &root, None).unwrap_or(root);
    c.rem = html.font_size;
    let mut out = Styles { html: html.clone(), nodes: alloc::vec![None; doc.nodes.len()], before: BTreeMap::new(), after: BTreeMap::new() };
    c.walk(0, &html, &mut out, 0);
    if let Some(m) = c.motions.take() {
        m.sweep();
    }
    if out.before.values().chain(out.after.values()).any(|s| s.content.as_ref().is_some_and(|t| t.contains(COUNTER_OPEN))) {
        Counting { doc, live: Vec::new() }.walk(0, &mut out, 0);
    }
    out
}

#[cfg(test)]
pub fn property_list_is_sorted() -> bool {
    PROPS.is_sorted()
}
