//! CSS geçişleri ve animasyonları. Basamaklama her öğenin varacağı stili
//! hesaplar; buradaki [`Motions`] o anda görünmesi gereken ara stili üretir.
//!
//! Her karede en ucuz yol seçilir: dönüşüm, saydamlık ve renkler çizim
//! listesinde değiştirilir ([`Step::Draw`]), boyutlarda sayfa yeniden
//! yerleştirilir ([`Step::Patch`]), kalıtılan özelliklerde basamaklama baştan
//! çalışır ([`Step::Full`]).

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::html::NodeId;
use super::num;
use super::style::{BgSize, Decl, Display, Edge, Len, LenKind, LineHeight, Moves, Op, Shadow, Style};

/// (öğe, 0: kendisi, 1: `::before`, 2: `::after`)
pub type Key = (NodeId, u8);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ease {
    Linear,
    Cubic([f32; 4]),
    /// Basamak sayısı; sıçrama başta mı
    Steps(f32, bool),
}

impl Ease {
    pub const EASE: Ease = Ease::Cubic([0.25, 0.1, 0.25, 1.0]);

    pub fn parse(s: &str) -> Option<Ease> {
        Some(match s {
            "linear" => Ease::Linear,
            "ease" => Ease::EASE,
            "ease-in" => Ease::Cubic([0.42, 0.0, 1.0, 1.0]),
            "ease-out" => Ease::Cubic([0.0, 0.0, 0.58, 1.0]),
            "ease-in-out" => Ease::Cubic([0.42, 0.0, 0.58, 1.0]),
            "step-start" => Ease::Steps(1.0, true),
            "step-end" => Ease::Steps(1.0, false),
            _ => {
                let (name, args) = s.strip_suffix(')')?.split_once('(')?;
                let a: Vec<&str> = args.split(',').map(str::trim).collect();
                match name {
                    "cubic-bezier" if a.len() == 4 => {
                        let mut v = [0.0; 4];
                        for (v, a) in v.iter_mut().zip(&a) {
                            *v = num::parse(a)?;
                        }
                        Ease::Cubic([v[0].clamp(0.0, 1.0), v[1], v[2].clamp(0.0, 1.0), v[3]])
                    }
                    "steps" => Ease::Steps(num::parse(a[0])?.max(1.0), matches!(a.get(1), Some(&("start" | "jump-start")))),
                    "linear" => Ease::Linear,
                    _ => return None,
                }
            }
        })
    }

    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::Steps(n, start) => (num::floor(t * n) + if start && t < 1.0 { 1.0 } else { 0.0 }).min(n) / n,
            Ease::Cubic([x1, y1, x2, y2]) => {
                let bez = |a: f32, b: f32, u: f32| ((1.0 - 3.0 * b + 3.0 * a) * u + (3.0 * b - 6.0 * a)) * u * u + 3.0 * a * u;
                let (mut lo, mut hi) = (0.0, 1.0);
                for _ in 0..18 {
                    let m = (lo + hi) / 2.0;
                    if bez(x1, x2, m) < t { lo = m } else { hi = m }
                }
                if t <= 0.0 || t >= 1.0 { t } else { bez(y1, y2, (lo + hi) / 2.0) }
            }
        }
    }
}

/// Öğenin `transition-*` ve `animation-*` değerleri; süreler ms
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Motion {
    pub props: Vec<String>,
    pub times: Vec<f32>,
    pub waits: Vec<f32>,
    pub eases: Vec<Ease>,
    pub names: Vec<String>,
    pub play_times: Vec<f32>,
    pub play_waits: Vec<f32>,
    pub play_eases: Vec<Ease>,
    pub counts: Vec<f32>,
    /// Bit 0: tersten başlar, bit 1: her turda yön değiştirir
    pub flips: Vec<u8>,
    /// (başlamadan önce, bittikten sonra)
    pub fills: Vec<(bool, bool)>,
    pub paused: Vec<bool>,
}

/// Kısa listeler başa sararak uzar
fn nth<T: Copy>(l: &[T], i: usize, or: T) -> T {
    if l.is_empty() { or } else { l[i % l.len()] }
}

impl Motion {
    fn change(&self, group: usize) -> Option<(f32, f32, Ease)> {
        let i = if self.props.is_empty() { 0 } else { self.props.iter().rposition(|p| covers(p, group))? };
        let (time, wait) = (nth(&self.times, i, 0.0).max(0.0), nth(&self.waits, i, 0.0));
        (time + wait > 0.0).then(|| (time, wait, nth(&self.eases, i, Ease::EASE)))
    }
}

/// `1.5s`, `200ms` → ms
pub fn time(s: &str) -> Option<f32> {
    match s.strip_suffix("ms") {
        Some(n) => num::parse(n),
        None => num::parse(s.strip_suffix('s')?).map(|v| v * 1000.0),
    }
}

// ───────────────────────────── Özellik kümeleri ─────────────────────────────

/// Birlikte canlandırılan özellikler ve olaylarda bildirilen adları
const GROUPS: [&str; 29] = [
    "opacity",
    "transform",
    "color",
    "background-color",
    "background-position",
    "border-color",
    "border-width",
    "border-radius",
    "box-shadow",
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "margin",
    "padding",
    "inset",
    "font-size",
    "letter-spacing",
    "line-height",
    "font-weight",
    "visibility",
    "outline",
    "filter",
    "fill",
    "flex",
    "gap",
    "background-image",
];
/// Kendi katmanında çizilmeyi gerektirenler
const LIFT: usize = 2;

/// Değişince gereken iş: 0 çizim, 1 yerleşim, 2 basamaklama
fn cost(g: usize) -> u8 {
    match g {
        0..=5 | 7 | 8 | 23 | 24 | 28 => 0,
        18..=22 | 25 => 2,
        _ => 1,
    }
}

/// Olayda bildirilecek özellik adı
fn label(g: usize, a: &Style, b: &Style) -> &'static str {
    let side = |x: &[Len; 4], y: &[Len; 4], n: [&'static str; 4]| (0..4).find(|&i| x[i] != y[i]).map_or(GROUPS[g], |i| n[i]);
    match g {
        15 => side(&a.margin, &b.margin, ["margin-top", "margin-right", "margin-bottom", "margin-left"]),
        16 => side(&a.padding, &b.padding, ["padding-top", "padding-right", "padding-bottom", "padding-left"]),
        17 => side(&a.inset, &b.inset, ["top", "right", "bottom", "left"]),
        _ => GROUPS[g],
    }
}

/// CSS özelliği kümeyi içeriyor mu
fn covers(p: &str, g: usize) -> bool {
    let p = p.strip_prefix("-webkit-").unwrap_or(p);
    match GROUPS[g] {
        _ if p == "all" => true,
        "transform" => matches!(p, "transform" | "translate" | "rotate" | "scale" | "transform-origin"),
        "color" => matches!(p, "color" | "text-fill-color"),
        n @ ("background-color" | "background-position" | "background-image") => p == n || p == "background" || n == "background-position" && p.starts_with("background-") && !matches!(p, "background-color" | "background-image"),
        "border-color" => p.starts_with("border") && !p.ends_with("width") && !p.ends_with("radius") && !p.ends_with("style"),
        "border-width" => p.starts_with("border") && !p.ends_with("color") && !p.ends_with("radius") && !p.ends_with("spacing"),
        "border-radius" => p.starts_with("border") && p.ends_with("radius"),
        "inset" => matches!(p, "top" | "right" | "bottom" | "left") || p.starts_with("inset"),
        "gap" => p.ends_with("gap"),
        n @ ("margin" | "padding" | "outline" | "flex") => p.strip_prefix(n).is_some_and(|r| r.is_empty() || r.starts_with('-')) && !matches!(p, "flex-direction" | "flex-wrap" | "flex-flow"),
        "font-size" | "font-weight" if p == "font" => true,
        n => p == n,
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Önceden çarpılmış saydamlıkla renk karışımı
fn tint(a: u32, b: u32, t: f32) -> u32 {
    let ch = |c: u32, s: u32| (c >> s & 0xff) as f32;
    let alpha = mix(ch(a, 24), ch(b, 24), t).clamp(0.0, 255.0);
    if alpha < 0.5 {
        return 0;
    }
    let one = |s: u32| (mix(ch(a, s) * ch(a, 24), ch(b, s) * ch(b, 24), t) / alpha + 0.5).clamp(0.0, 255.0) as u32;
    ((alpha + 0.5) as u32) << 24 | one(16) << 16 | one(8) << 8 | one(0)
}

fn len(a: &Len, b: &Len, t: f32) -> Option<Len> {
    if a == b {
        return Some(*b);
    }
    (a.kind == LenKind::Fixed && b.kind == LenKind::Fixed).then(|| Len { px: mix(a.px, b.px, t), pct: mix(a.pct, b.pct, t), ..*b })
}

fn lens<const N: usize>(a: &[Len; N], b: &[Len; N], t: f32) -> Option<[Len; N]> {
    let mut o = *b;
    for i in 0..N {
        o[i] = len(&a[i], &b[i], t)?;
    }
    Some(o)
}

fn shadows(a: &Style, b: &Style, t: f32) -> Option<Rc<Vec<Shadow>>> {
    let n = a.shadows.len().max(b.shadows.len());
    let at = |s: &Style, o: &Style, i: usize| s.shadows.get(i).map_or_else(|| Shadow { x: 0.0, y: 0.0, blur: 0.0, spread: 0.0, color: Some(0), inset: o.shadows[i].inset }, |h| Shadow { color: Some(h.color.unwrap_or(s.color)), ..*h });
    let mut v = Vec::new();
    for i in 0..n {
        let (x, y) = (at(a, b, i), at(b, a, i));
        if x.inset != y.inset {
            return None;
        }
        v.push(Shadow { x: mix(x.x, y.x, t), y: mix(x.y, y.y, t), blur: mix(x.blur, y.blur, t), spread: mix(x.spread, y.spread, t), color: Some(tint(x.color.unwrap_or(0), y.color.unwrap_or(0), t)), inset: x.inset });
    }
    Some(Rc::new(v))
}

fn moves(a: &Style, b: &Style, t: f32) -> Option<Rc<Moves>> {
    let none = Moves::default();
    let (x, y) = (a.moves.as_deref().unwrap_or(&none), b.moves.as_deref().unwrap_or(&none));
    let n = x.transform.len().max(y.transform.len());
    let mut ops = Vec::new();
    for i in 0..n {
        let (p, q) = (x.transform.get(i), y.transform.get(i));
        let op = match (p, q) {
            (Some(p), Some(q)) => p.mix(q, t),
            (Some(p), None) => p.still().mix(p, 1.0 - t),
            (None, Some(q)) => q.still().mix(q, t),
            _ => None,
        };
        match op {
            Some(o) => ops.push(o),
            // Farklı işlevler: sonuç matrisleri arasında
            None => {
                let (p, q) = (Op::flat(&x.transform), Op::flat(&y.transform));
                ops = p.mix(&q, t).into_iter().collect();
                break;
            }
        }
    }
    Some(Rc::new(Moves {
        translate: (len(&x.translate.0, &y.translate.0, t)?, len(&x.translate.1, &y.translate.1, t)?),
        rotate: mix(x.rotate, y.rotate, t),
        scale: (mix(x.scale.0, y.scale.0, t), mix(x.scale.1, y.scale.1, t)),
        transform: ops,
    }))
}

/// `g` kümesini `a` ile `b` arasındaki `t` değerine getirir. Ara değeri olmayan
/// özelliklerde yarıda öteki uca geçer ve `false` döner.
fn blend(g: usize, a: &Style, b: &Style, t: f32, o: &mut Style) -> bool {
    let near = if t < 0.5 { a } else { b };
    macro_rules! each {
        ($($f:ident = $e:expr),+) => {{
            let r = (|| Some(($($e,)+)))();
            match r {
                Some(($($f,)+)) => { $(o.$f = $f;)+ true }
                None => { $(o.$f = near.$f.clone();)+ false }
            }
        }};
    }
    let edge = |i: usize| (a.border[i].color.unwrap_or(a.color), b.border[i].color.unwrap_or(b.color));
    match g {
        0 => each!(opacity = Some(mix(a.opacity, b.opacity, t).clamp(0.0, 1.0))?),
        1 => each!(moves = Some(moves(a, b, t)?), origin = (len(&a.origin.0, &b.origin.0, t)?, len(&a.origin.1, &b.origin.1, t)?)),
        2 => {
            let ink = |s: &Style| s.ink.unwrap_or(s.color);
            if a.ink.is_some() || b.ink.is_some() {
                o.ink = Some(tint(ink(a), ink(b), t));
            }
            o.color = tint(a.color, b.color, t);
            true
        }
        3 => each!(bg = Some(tint(a.bg, b.bg, t))?),
        4 => {
            if a.layers.len() != b.layers.len() {
                o.layers = near.layers.clone();
                return false;
            }
            let mut v = (*o.layers).clone();
            for (i, l) in v.iter_mut().enumerate().take(a.layers.len()) {
                let (x, y) = (&a.layers[i], &b.layers[i]);
                if let (Some(p), Some(q)) = (len(&x.pos.0, &y.pos.0, t), len(&x.pos.1, &y.pos.1, t)) {
                    l.pos = (p, q);
                }
                if let (BgSize::Size(xw, xh), BgSize::Size(yw, yh)) = (&x.size, &y.size)
                    && let (Some(w), Some(h)) = (len(xw, yw, t), len(xh, yh, t))
                {
                    l.size = BgSize::Size(w, h);
                }
            }
            o.layers = Rc::new(v);
            true
        }
        5 => {
            for i in 0..4 {
                let (x, y) = edge(i);
                o.border[i].color = Some(tint(x, y, t));
            }
            true
        }
        6 => {
            for i in 0..4 {
                let line = if b.border[i].used() > 0.0 { b.border[i].line } else { a.border[i].line };
                o.border[i] = Edge { width: mix(a.border[i].used(), b.border[i].used(), t).max(0.0), line, color: o.border[i].color };
            }
            true
        }
        7 => each!(radius = lens(&a.radius, &b.radius, t)?),
        8 => each!(shadows = shadows(a, b, t)?),
        9 => each!(width = len(&a.width, &b.width, t)?),
        10 => each!(height = len(&a.height, &b.height, t)?),
        11 => each!(min_w = len(&a.min_w, &b.min_w, t)?),
        12 => each!(min_h = len(&a.min_h, &b.min_h, t)?),
        13 => each!(max_w = len(&a.max_w, &b.max_w, t)?),
        14 => each!(max_h = len(&a.max_h, &b.max_h, t)?),
        15 => each!(margin = lens(&a.margin, &b.margin, t)?),
        16 => each!(padding = lens(&a.padding, &b.padding, t)?),
        17 => each!(inset = lens(&a.inset, &b.inset, t)?),
        18 => each!(font_size = Some(mix(a.font_size, b.font_size, t).max(0.0))?),
        19 => each!(letter = Some(mix(a.letter, b.letter, t))?),
        20 => each!(line_height = match (a.line_height, b.line_height) {
            (LineHeight::Times(x), LineHeight::Times(y)) => LineHeight::Times(mix(x, y, t)),
            (LineHeight::Px(x), LineHeight::Px(y)) => LineHeight::Px(mix(x, y, t)),
            _ => None?,
        }),
        21 => each!(weight = Some(mix(a.weight as f32, b.weight as f32, t) as _)?),
        22 => {
            // İki uçtan biri görünürse arada görünür
            o.hidden = if t <= 0.0 { a.hidden } else if t >= 1.0 { b.hidden } else { a.hidden && b.hidden };
            true
        }
        23 => {
            let c = |s: &Style| s.outline.color.unwrap_or(s.color);
            let line = if b.outline.used() > 0.0 { b.outline.line } else { a.outline.line };
            o.outline = Edge { width: mix(a.outline.used(), b.outline.used(), t).max(0.0), line, color: Some(tint(c(a), c(b), t)) };
            true
        }
        24 => each!(blur = Some(mix(a.blur, b.blur, t).max(0.0))?),
        25 => each!(fill = match (a.fill, b.fill) {
            (Some(x), Some(y)) => Some(tint(x, y, t)),
            _ => None?,
        }),
        26 => each!(grow = Some(mix(a.grow, b.grow, t))?, shrink = Some(mix(a.shrink, b.shrink, t))?, basis = len(&a.basis, &b.basis, t)?),
        27 => each!(gap = (len(&a.gap.0, &b.gap.0, t)?, len(&a.gap.1, &b.gap.1, t)?)),
        _ => {
            if a.layers.len() != o.layers.len() || a.layers.iter().zip(b.layers.iter()).any(|(x, y)| x.picture != y.picture) {
                o.layers = near.layers.clone();
            }
            false
        }
    }
}

fn differs(g: usize, a: &Style, b: &Style) -> bool {
    match g {
        0 => a.opacity != b.opacity,
        1 => a.moves != b.moves || a.origin != b.origin,
        2 => a.color != b.color || a.ink != b.ink,
        3 => a.bg != b.bg,
        4 => a.layers.len() == b.layers.len() && a.layers.iter().zip(b.layers.iter()).any(|(x, y)| (x.pos, x.size) != (y.pos, y.size)),
        5 => (0..4).any(|i| a.border[i].color.unwrap_or(a.color) != b.border[i].color.unwrap_or(b.color)),
        6 => (0..4).any(|i| a.border[i].used() != b.border[i].used()),
        7 => a.radius != b.radius,
        8 => a.shadows != b.shadows,
        9 => a.width != b.width,
        10 => a.height != b.height,
        11 => a.min_w != b.min_w,
        12 => a.min_h != b.min_h,
        13 => a.max_w != b.max_w,
        14 => a.max_h != b.max_h,
        15 => a.margin != b.margin,
        16 => a.padding != b.padding,
        17 => a.inset != b.inset,
        18 => a.font_size != b.font_size,
        19 => a.letter != b.letter,
        20 => a.line_height != b.line_height,
        21 => a.weight != b.weight,
        22 => a.hidden != b.hidden,
        23 => a.outline != b.outline,
        24 => a.blur != b.blur,
        25 => a.fill != b.fill,
        26 => (a.grow, a.shrink, a.basis) != (b.grow, b.shrink, b.basis),
        27 => a.gap != b.gap,
        _ => false,
    }
}

// ───────────────────────────── Çalışanlar ─────────────────────────────

/// `@keyframes` karesi
#[derive(Debug)]
pub struct Raw {
    pub at: f32,
    pub ease: Option<Ease>,
    pub(super) decls: Vec<Decl>,
}

pub type Frames = Rc<Vec<Raw>>;

/// Karenin öğe üzerinde hesaplanmış stili
pub struct Frame {
    at: f32,
    ease: Option<Ease>,
    groups: Vec<usize>,
    style: Rc<Style>,
}

impl Raw {
    pub(super) fn frame(&self, style: Rc<Style>) -> Frame {
        let groups = (0..GROUPS.len()).filter(|g| self.decls.iter().any(|d| covers(&d.name, *g))).collect();
        Frame { at: self.at, ease: self.ease, groups, style }
    }
}

struct Change {
    group: usize,
    from: Rc<Style>,
    to: Rc<Style>,
    start: f64,
    wait: f32,
    time: f32,
    ease: Ease,
    told: bool,
}

/// Animasyonun zamanlaması
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub time: f32,
    pub wait: f32,
    /// Her kare aralığının ve bütün turun yumuşatması
    pub ease: Ease,
    pub whole: Ease,
    pub count: f32,
    pub flip: u8,
    pub fill: (bool, bool),
    pub paused: bool,
}

struct Play {
    /// Betiğin başlattığı animasyonun numarası; 0: stil sayfasından
    id: u64,
    name: String,
    raw: Frames,
    frames: Vec<Frame>,
    t: Timing,
    start: f64,
    /// Duraklatıldığında geçmiş süre
    held: Option<f64>,
    turn: f32,
    told: u8,
}

impl Play {
    fn elapsed(&self, now: f64) -> f32 {
        (self.held.unwrap_or(now - self.start)) as f32 - self.t.wait
    }

    fn total(&self) -> f32 {
        if self.t.time <= 0.0 { 0.0 } else { self.t.time * self.t.count }
    }

    fn pause(&mut self, on: bool, now: f64) {
        match (on, self.held) {
            (true, None) => self.held = Some(now - self.start),
            (false, Some(h)) => (self.start, self.held) = (now - h, None),
            _ => {}
        }
        self.t.paused = on;
    }

    /// Karelerdeki yer, 0..1; etkisi yoksa None
    fn progress(&self, now: f64) -> Option<f32> {
        let t = self.elapsed(now);
        let (turn, p) = if t < 0.0 {
            self.t.fill.0.then_some((0.0, 0.0))?
        } else if t >= self.total() {
            self.t.fill.1.then_some(())?;
            let n = num::floor(self.t.count);
            if n == self.t.count && n > 0.0 { (n - 1.0, 1.0) } else { (n, self.t.count - n) }
        } else {
            let n = num::floor(t / self.t.time);
            (n, t / self.t.time - n)
        };
        let back = (self.t.flip & 1 == 1) != (self.t.flip & 2 != 0 && turn as u32 % 2 == 1);
        Some(self.t.whole.at(if back { 1.0 - p } else { p }))
    }

    fn apply(&self, now: f64, base: &Rc<Style>, o: &mut Style, lifted: &mut bool) {
        let Some(p) = self.progress(now) else { return };
        for g in 0..GROUPS.len() {
            let has = |f: &&Frame| f.groups.contains(&g);
            if !self.frames.iter().any(|f| has(&f)) {
                continue;
            }
            *lifted |= g < LIFT;
            let a = self.frames.iter().rev().filter(has).find(|f| f.at <= p);
            let b = self.frames.iter().filter(has).find(|f| f.at > p);
            let (from, to) = (a.map_or(0.0, |f| f.at), b.map_or(1.0, |f| f.at));
            let t = if to > from { (p - from) / (to - from) } else { 1.0 };
            let t = a.and_then(|f| f.ease).unwrap_or(self.t.ease).at(t);
            let (a, b) = (a.map_or(base, |f| &f.style), if b.is_none() && a.is_some_and(|f| f.at >= 1.0) { &a.unwrap().style } else { b.map_or(base, |f| &f.style) });
            blend(g, a, b, t, o);
        }
    }
}

struct Entry {
    base: Rc<Style>,
    shown: Rc<Style>,
    changes: Vec<Change>,
    plays: Vec<Play>,
    seen: bool,
}

impl Entry {
    fn eval(&self, key: Key, now: f64) -> Rc<Style> {
        if self.changes.is_empty() && self.plays.is_empty() {
            return self.base.clone();
        }
        let mut s = (*self.base).clone();
        let mut lifted = false;
        for c in &self.changes {
            let t = (now - c.start) as f32 - c.wait;
            let p = if t <= 0.0 && c.wait > 0.0 { 0.0 } else if c.time <= 0.0 { 1.0 } else { c.ease.at(t / c.time) };
            blend(c.group, &c.from, &c.to, p, &mut s);
            lifted |= c.group < LIFT;
        }
        for p in &self.plays {
            p.apply(now, &self.base, &mut s, &mut lifted);
        }
        s.lifted = lifted.then_some(key);
        s.settle();
        Rc::new(s)
    }
}

/// Karenin yapılacak işi
pub enum Step {
    Idle,
    Draw(Vec<Moved>),
    Patch(Vec<Moved>),
    Full,
}

/// Canlandırılan öğenin önceki ve şimdiki görünümü
pub struct Moved {
    pub key: Key,
    pub old: Rc<Style>,
    pub new: Rc<Style>,
}

/// Betiklere bildirilecek olay
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    pub key: Key,
    pub kind: &'static str,
    pub name: String,
    /// Saniye
    pub elapsed: f32,
    pub id: u64,
}

/// Bir belgenin bütün geçiş ve animasyonları
#[derive(Default)]
pub struct Motions {
    /// Şimdiki zaman (ms)
    pub now: f64,
    /// Stil dosyaları değişti: farklar geçiş başlatmaz
    pub quiet: bool,
    live: BTreeMap<Key, Entry>,
    asked: Vec<(NodeId, Play)>,
    pub told: Vec<Told>,
    ids: u64,
}

impl Motions {
    /// Hiçbir şey canlandırılmıyor
    pub fn is_empty(&self) -> bool {
        self.live.is_empty() && self.asked.is_empty()
    }
}

impl Motions {
    /// Yeni hesaplanan stile göre geçiş ve animasyonları başlatır, sürdürür;
    /// gösterilecek stili döner. `find`: adı verilen `@keyframes`; `build`:
    /// karelerin bu öğedeki stilleri.
    pub(super) fn step(&mut self, key: Key, base: &Rc<Style>, find: &dyn Fn(&str) -> Option<Frames>, build: &dyn Fn(&Raw) -> Rc<Style>) -> Rc<Style> {
        let asked = key.1 == 0 && self.asked.iter().any(|a| a.0 == key.0);
        if base.motion.is_none() && !asked && !self.live.contains_key(&key) {
            return base.clone();
        }
        let now = self.now;
        let none = Motion::default();
        let motion = base.motion.as_deref().unwrap_or(&none);
        let fresh = !self.live.contains_key(&key);
        let e = self.live.entry(key).or_insert_with(|| Entry { base: base.clone(), shown: base.clone(), changes: Vec::new(), plays: Vec::new(), seen: true });
        e.seen = true;
        if !fresh && !Rc::ptr_eq(&e.base, base) {
            let shown = e.shown.clone();
            for g in 0..GROUPS.len() {
                if !differs(g, &e.base, base) {
                    continue;
                }
                e.changes.retain(|c| c.group != g);
                if self.quiet || base.display == Display::None || e.base.display == Display::None {
                    continue;
                }
                let Some((time, wait, ease)) = motion.change(g) else { continue };
                if blend(g, &shown, base, 0.5, &mut (**base).clone()) {
                    e.changes.push(Change { group: g, from: shown.clone(), to: base.clone(), start: now, wait, time, ease, told: false });
                }
            }
        }
        e.base = base.clone();
        let make = |raw: &Frames| -> Vec<Frame> { raw.iter().map(|r| r.frame(build(r))).collect() };
        let mut old = core::mem::take(&mut e.plays);
        for (i, name) in motion.names.iter().enumerate() {
            let Some(raw) = find(name) else { continue };
            let t = Timing {
                time: nth(&motion.play_times, i, 0.0).max(0.0),
                wait: nth(&motion.play_waits, i, 0.0),
                ease: nth(&motion.play_eases, i, Ease::EASE),
                whole: Ease::Linear,
                count: nth(&motion.counts, i, 1.0),
                flip: nth(&motion.flips, i, 0),
                fill: nth(&motion.fills, i, (false, false)),
                paused: nth(&motion.paused, i, false),
            };
            let mut p = match old.iter().position(|p| p.id == 0 && p.name == *name) {
                Some(k) => old.remove(k),
                None => Play { id: 0, name: name.clone(), raw: raw.clone(), frames: Vec::new(), t, start: now, held: None, turn: 0.0, told: 0 },
            };
            p.frames = make(&raw);
            p.t = Timing { paused: p.t.paused, ..t };
            p.pause(t.paused, now);
            e.plays.push(p);
        }
        // Betiğin başlattıkları sonra gelir, stil sayfasındakileri ezer
        old.retain(|p| p.id != 0);
        if asked {
            let (own, rest) = core::mem::take(&mut self.asked).into_iter().partition(|a| a.0 == key.0);
            self.asked = rest;
            old.extend(Vec::into_iter(own).map(|a| a.1));
        }
        for mut p in old {
            p.frames = make(&p.raw);
            e.plays.push(p);
        }
        e.shown = e.eval(key, now);
        e.shown.clone()
    }

    /// Basamaklama bitti: artık olmayan öğelerin kayıtları atılır.
    pub(super) fn sweep(&mut self) {
        self.live.retain(|_, e| core::mem::take(&mut e.seen) && (e.base.motion.is_some() || !e.changes.is_empty() || !e.plays.is_empty()));
        self.quiet = false;
    }

    /// Zamanı ilerletir: bitenleri kapatır, sıradaki karenin işini söyler.
    pub fn advance(&mut self, now: f64) -> Step {
        self.now = now;
        let (mut out, mut work) = (Vec::new(), 0);
        for (key, e) in &mut self.live {
            let mut on = false;
            let told = &mut self.told;
            let mut tell = |kind, name: &str, ms: f32, id| told.push(Told { key: *key, kind, name: name.to_string(), elapsed: ms.max(0.0) / 1000.0, id });
            let count = e.changes.len();
            for c in &mut e.changes {
                let t = (now - c.start) as f32 - c.wait;
                if t < 0.0 {
                    continue;
                }
                if !core::mem::replace(&mut c.told, true) {
                    tell("transitionstart", label(c.group, &c.from, &c.to), 0.0, 0);
                }
                on = true;
                // Görünürlük yalnızca uçlarda değişir
                work = work.max(if c.group == 22 { 0 } else { cost(c.group) });
                if t >= c.time {
                    tell("transitionend", label(c.group, &c.from, &c.to), c.time, 0);
                }
            }
            e.changes.retain(|c| (now - c.start) as f32 - c.wait < c.time);
            if e.changes.len() != count {
                work = 2;
            }
            for p in &mut e.plays {
                let t = p.elapsed(now);
                if t < 0.0 || p.told == 2 || p.held.is_some() && p.told != 0 {
                    continue;
                }
                if p.told == 0 {
                    p.told = 1;
                    tell("animationstart", &p.name, 0.0, p.id);
                }
                on = true;
                work = p.frames.iter().flat_map(|f| &f.groups).fold(work, |w, g| w.max(cost(*g)));
                if t >= p.total() {
                    p.told = 2;
                    work = 2;
                    tell("animationend", &p.name, p.total(), p.id);
                } else {
                    let n = num::floor(t / p.t.time);
                    if n != p.turn {
                        p.turn = n;
                        tell("animationiteration", &p.name, n * p.t.time, p.id);
                    }
                }
            }
            let count = e.plays.len();
            e.plays.retain(|p| p.told != 2 || p.id == 0 || p.t.fill.1);
            if e.plays.len() != count {
                work = 2;
            }
            if on && work < 2 {
                let new = e.eval(*key, now);
                out.push(Moved { key: *key, old: core::mem::replace(&mut e.shown, new.clone()), new });
            }
        }
        match () {
            _ if work == 2 => Step::Full,
            _ if out.is_empty() => Step::Idle,
            _ if work == 1 => Step::Patch(out),
            _ => Step::Draw(out),
        }
    }

    /// Şu an canlandırılan öğeler
    pub fn lifted(&self) -> Vec<Key> {
        self.live.iter().filter(|(_, e)| !e.changes.is_empty() || e.plays.iter().any(|p| p.told != 2 && p.held.is_none())).map(|(k, _)| *k).collect()
    }

    /// Sıradaki karenin kaç ms sonra gerektiği
    pub fn wake(&self) -> Option<f64> {
        let each = |start: f64, wait: f32| (start + wait as f64 - self.now).max(0.0);
        let a = self.live.values().flat_map(|e| &e.changes).map(|c| each(c.start, c.wait));
        let b = self.live.values().flat_map(|e| &e.plays).filter(|p| p.told != 2 && p.held.is_none() && !p.frames.is_empty()).map(|p| each(p.start, p.t.wait));
        a.chain(b).min_by(f64::total_cmp)
    }

    // Betiklerin animasyonları (`element.animate`)

    pub fn start(&mut self, n: NodeId, raw: Frames, t: Timing) -> u64 {
        self.ids += 1;
        let mut p = Play { id: self.ids, name: String::new(), raw, frames: Vec::new(), t: Timing { paused: false, ..t }, start: self.now, held: None, turn: 0.0, told: 0 };
        p.pause(t.paused, self.now);
        self.asked.push((n, p));
        self.ids
    }

    /// Süren bir animasyona işlem: 0 iptal, 1 duraklat, 2 sürdür, 3 bitir, 4 zamanı `v` ms yap
    pub fn control(&mut self, id: u64, op: u32, v: f64) {
        let now = self.now;
        if op == 0 {
            self.asked.retain(|a| a.1.id != id);
            self.live.values_mut().for_each(|e| e.plays.retain(|p| p.id != id));
            return;
        }
        let all = self.live.values_mut().flat_map(|e| &mut e.plays).chain(self.asked.iter_mut().map(|a| &mut a.1));
        for p in all.filter(|p| p.id == id) {
            match op {
                1 => p.pause(true, now),
                2 => {
                    if p.told == 2 {
                        (p.told, p.start) = (0, now);
                    }
                    p.pause(false, now);
                }
                _ => {
                    let to = if op == 3 { (p.t.wait + p.total()) as f64 } else { v };
                    if op == 4 && p.told == 2 {
                        p.told = 1;
                    }
                    if p.held.is_some() && op == 4 { p.held = Some(to) } else { (p.start, p.held) = (now - to, None) }
                }
            }
        }
    }

    /// Animasyonun geçmiş süresi (ms)
    pub fn time_of(&self, id: u64) -> Option<f64> {
        let mut all = self.live.values().flat_map(|e| &e.plays).chain(self.asked.iter().map(|a| &a.1));
        all.find(|p| p.id == id).map(|p| p.held.unwrap_or(self.now - p.start))
    }
}
