//! Yerleşmiş kutulardan çizim listesi: CSS boyama sırası (zeminler, yüzenler,
//! satır içi içerik, konumlandırılmış öğeler), kırpma katmanları ve tıklama
//! alanları.
//!
//! Koordinatlar belgenin sol üst köşesine göre CSS pikselidir. Çizen taraf
//! listeyi baştan sona çizer; [`Page::hit`] sondan başa arar.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use super::motion::{Key, Moved};
use super::boxes::{Content, Deco, NONE, Target};
use super::flow::{self, Frag, Layer as Kind, Run};
use super::html::{Document, NodeId};
use super::selector::HTML;
use super::style::{Len, LenKind, Position, Style};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
}

pub enum Item {
    /// Zemin, kenarlık, gölge; `sides`: sol/sağ kenarı var mı (bölünmüş satır içi öğe)
    Box { style: Rc<Style>, sides: (bool, bool) },
    Text { base: f32, text: String, style: Rc<Style>, deco: Deco, extra: f32, ink: Option<Rc<Ink>> },
    /// Liste imi; `r.right()` sağ kenarı
    Marker { base: f32, text: String, style: Rc<Style> },
    Image { url: String, loaded: bool, style: Rc<Style> },
    Field { index: u32, style: Rc<Style> },
    Gauge { value: f32, style: Rc<Style> },
    /// Görünmeyen kutu: yalnızca betikli sayfalarda, fare olayları için
    Ghost,
}

/// `background-clip: text`: yazının içini dolduran zemin ve kutusu
#[derive(Debug)]
pub struct Ink {
    pub r: Rect,
    pub style: Rc<Style>,
}

pub struct Draw {
    /// Kutuların kenarlık, resim ve alanların içerik dikdörtgeni
    pub r: Rect,
    pub layer: usize,
    /// 0..1
    pub alpha: f32,
    pub item: Item,
    pub target: Option<Target>,
    /// Fareyi geçirir (`pointer-events: none`)
    pub inert: bool,
    /// Ait olduğu öğe ya da [`NONE`]
    pub node: NodeId,
}

/// Düzlem dönüşümü: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Map(pub [f32; 6]);

impl Map {
    pub const ID: Map = Map([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn slide(x: f32, y: f32) -> Map {
        Map([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let m = &self.0;
        (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
    }

    /// Önce `o`, sonra `self`
    pub fn after(&self, o: &Map) -> Map {
        let (m, o) = (&self.0, &o.0);
        let (e, f) = self.at(o[4], o[5]);
        Map([m[0] * o[0] + m[2] * o[1], m[1] * o[0] + m[3] * o[1], m[0] * o[2] + m[2] * o[3], m[1] * o[2] + m[3] * o[3], e, f])
    }

    pub fn inverse(&self) -> Option<Map> {
        let m = &self.0;
        let k = m[0] * m[3] - m[1] * m[2];
        if k.abs() < 1e-9 || !k.is_finite() {
            return None;
        }
        Some(Map([m[3] / k, -m[1] / k, -m[2] / k, m[0] / k, (m[2] * m[5] - m[3] * m[4]) / k, (m[1] * m[4] - m[0] * m[5]) / k]))
    }

    /// Yalnızca kaydırıyor mu
    pub fn is_slide(&self) -> bool {
        self.0[..4] == [1.0, 0.0, 0.0, 1.0]
    }

    /// Dönüşen dikdörtgeni saran dikdörtgen
    pub fn bound(&self, r: &Rect) -> Rect {
        let p = [self.at(r.x, r.y), self.at(r.right(), r.y), self.at(r.x, r.bottom()), self.at(r.right(), r.bottom())];
        let (mut a, mut b) = (p[0], p[0]);
        for q in &p[1..] {
            a = (a.0.min(q.0), a.1.min(q.1));
            b = (b.0.max(q.0), b.1.max(q.1));
        }
        Rect::new(a.0, a.1, b.0 - a.0, b.1 - a.1)
    }
}

/// Öğenin sayfadaki yeri: bütün kutularını saran dikdörtgen ve katmanı
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub r: Rect,
    pub layer: usize,
}

/// Kırpma katmanı; 0 numara bütün belge
#[derive(Clone, Default)]
pub struct Layer {
    pub parent: usize,
    /// Kırpma dikdörtgeni (belge koordinatı, kaydırılmamış)
    pub clip: Option<Rect>,
    /// Kırpılan kutunun köşe yarıçapları için stili
    pub round: Option<Rc<Style>>,
    /// Pencereye sabit: sayfa kaydırması uygulanmaz
    pub fixed: bool,
    pub node: NodeId,
    /// Kaydırılabilir eksenler ve en büyük kaydırma
    pub scroll: (f32, f32),
    pub sticky: Option<Sticky>,
    /// İçeriğin üst katmana dönüşümü (`transform`)
    pub turn: Option<Map>,
    /// Canlandırılan öğenin katmanı: öğe ve kutusu
    pub lift: Option<(Key, Rect)>,
    /// Canlandırılan saydamlık; `Draw::alpha` ile çarpılır
    pub fade: Option<f32>,
    can: (bool, bool),
}

/// `position: sticky`: sayfa kaydıkça kapsayanının içinde görünür kalan kutu
#[derive(Clone, Copy, Debug)]
pub struct Sticky {
    pub top: Option<Len>,
    pub bottom: Option<Len>,
    /// Kutunun akıştaki yeri ve kapsayanının dikey sınırları
    pub y: (f32, f32),
    pub within: (f32, f32),
}

impl Sticky {
    /// Sayfa `scroll` kadar kaydırılmışken aşağı kayma
    pub fn shift(&self, scroll: f32, view: f32) -> f32 {
        let at = |l: Len| l.px + l.pct * view;
        let mut s = 0.0;
        if let Some(t) = self.top {
            s = (scroll + at(t) - self.y.0).min(self.within.1 - self.y.1).max(0.0);
        }
        if let Some(b) = self.bottom {
            let over = self.y.1 + s - (scroll + view - at(b));
            if over > 0.0 {
                s = (s - over).max((self.within.0 - self.y.0).min(0.0));
            }
        }
        s
    }
}

pub struct Page {
    pub width: f32,
    pub height: f32,
    pub draws: Vec<Draw>,
    pub layers: Vec<Layer>,
    /// Bütün sayfanın zemini
    pub canvas: Option<Rc<Style>>,
    /// Düğümlerin yeri (çıpalar ve betikler için)
    pub places: BTreeMap<NodeId, Place>,
}

impl Page {
    /// Noktadaki hedef. `scroll(katman)`: katmanın içeriğinin kayması
    pub fn hit(&self, x: f32, y: f32, scroll: &dyn Fn(usize) -> (f32, f32)) -> Option<&Draw> {
        self.draws.iter().rev().find(|d| {
            if d.inert {
                return false;
            }
            self.reaches(d, x, y, &|l| self.map(l, scroll))
        })
    }

    /// Nokta çizimin içinde mi; kırpılan yer tıklanamaz. `map(katman)`: içeriğin
    /// noktanın verildiği düzleme dönüşümü
    pub fn reaches(&self, d: &Draw, x: f32, y: f32, map: &dyn Fn(usize) -> Map) -> bool {
        let inside = |l: usize, r: &Rect| map(l).inverse().is_some_and(|m| {
            let p = m.at(x, y);
            r.contains(p.0, p.1)
        });
        if !inside(d.layer, &d.r) {
            return false;
        }
        let mut l = d.layer;
        while l != 0 {
            let c = &self.layers[l];
            if c.clip.is_some_and(|r| !inside(c.parent, &r)) {
                return false;
            }
            l = c.parent;
        }
        true
    }

    /// Katmanın içeriğinin belgeye dönüşümü: kaydırmalar ve `transform`lar
    /// (0: sayfa kaydırması hariç)
    pub fn map(&self, l: usize, scroll: &dyn Fn(usize) -> (f32, f32)) -> Map {
        self.map_to(l, 0, scroll)
    }

    /// `l`den üst katmanı `base`e dönüşüm
    pub fn map_to(&self, mut l: usize, base: usize, scroll: &dyn Fn(usize) -> (f32, f32)) -> Map {
        let mut m = Map::ID;
        while l != base && l != 0 {
            let s = scroll(l);
            m = Map::slide(-s.0, -s.1).after(&m);
            if let Some(t) = &self.layers[l].turn {
                m = t.after(&m);
            }
            l = self.layers[l].parent;
        }
        m
    }

    /// Katmanın canlandırılan saydamlığı
    pub fn fade(&self, mut l: usize) -> f32 {
        let mut a = 1.0;
        while l != 0 {
            a *= self.layers[l].fade.unwrap_or(1.0);
            l = self.layers[l].parent;
        }
        a
    }

    /// Canlandırılan öğeleri yeniden yerleştirmeden günceller; `false`: çizim
    /// listesinde bulunmayan var, yerleşim gerekiyor.
    pub fn restyle(&mut self, moved: &[Moved]) -> bool {
        let mut map: BTreeMap<*const Style, (usize, &Rc<Style>)> = BTreeMap::new();
        // Kutusu görünmeye başlayan öğe çizim listesinde henüz olmayabilir
        let boxed = |s: &Style| (s.bg, s.border, s.outline, s.radius, s.blur);
        let mut found: Vec<bool> = moved.iter().map(|m| boxed(&m.old) == boxed(&m.new) && m.old.shadows == m.new.shadows && m.old.layers == m.new.layers).collect();
        for (i, m) in moved.iter().enumerate() {
            map.insert(Rc::as_ptr(&m.old), (i, &m.new));
        }
        for l in &mut self.layers {
            if let Some((key, r)) = l.lift
                && let Some(m) = moved.iter().find(|m| m.key == key)
            {
                (l.turn, l.fade) = (turn(&m.new, &r), Some(m.new.opacity));
            }
            if let Some(s) = &mut l.round
                && let Some((_, n)) = map.get(&Rc::as_ptr(s))
            {
                *s = (*n).clone();
            }
        }
        let own = self.draws.iter_mut().filter_map(|d| match &mut d.item {
            Item::Box { style, .. } | Item::Text { style, .. } | Item::Marker { style, .. } | Item::Image { style, .. } | Item::Field { style, .. } | Item::Gauge { style, .. } => Some(style),
            Item::Ghost => None,
        });
        for s in own.chain(self.canvas.iter_mut()) {
            if let Some((i, n)) = map.get(&Rc::as_ptr(s)) {
                *s = (*n).clone();
                found[*i] = true;
            }
        }
        found.iter().all(|f| *f)
    }

    /// `l` katmanı bu öğenin katmanında ya da içinde mi
    pub fn lifted_by(&self, mut l: usize, key: Key) -> bool {
        while l != 0 {
            if self.layers[l].lift.is_some_and(|k| k.0 == key) {
                return true;
            }
            l = self.layers[l].parent;
        }
        false
    }

    /// Katmanı içeren, `base`in altındaki en yakın dönüşüm katmanı; yoksa `base`
    pub fn turned(&self, mut l: usize, base: usize) -> usize {
        while l != base && l != 0 {
            if self.layers[l].turn.is_some() {
                return l;
            }
            l = self.layers[l].parent;
        }
        base
    }

    pub fn is_fixed(&self, mut l: usize) -> bool {
        while l != 0 {
            if self.layers[l].fixed {
                return true;
            }
            l = self.layers[l].parent;
        }
        false
    }
}

#[derive(Clone, Copy)]
struct Cx {
    layer: usize,
    alpha: f32,
    /// `Painter::inks` sırası + 1; 0: yok
    ink: usize,
}

/// Bir yığın bağlamının boyama kovaları
#[derive(Default)]
struct Buckets {
    back: Vec<Draw>,
    floats: Vec<Draw>,
    front: Vec<Draw>,
}

type Later = Vec<(i32, Vec<Draw>)>;

struct Painter {
    inks: Vec<Rc<Ink>>,
    layers: Vec<Layer>,
    places: BTreeMap<NodeId, Place>,
    /// Görünmeyen kutular da listeye girer
    ghosts: bool,
    canvas: Option<(NodeId, Rc<Style>)>,
}

/// Çizim listesini üretir.
pub fn paint(doc: &Document, root: &Frag, viewport: (f32, f32)) -> Page {
    let mut p = Painter { inks: Vec::new(), layers: alloc::vec![Layer::default()], places: BTreeMap::new(), ghosts: doc.scripted || doc.senses, canvas: None };
    // Kökün zemini bütün tuvali kaplar; yoksa gövdeninki kullanılır
    let filled = |s: &Style| s.bg >> 24 != 0 || !s.layers.is_empty();
    if filled(&root.block.style) {
        p.canvas = Some((HTML, root.block.style.clone()));
    } else if let Some(b) = root.kids.iter().find(|k| k.frag.block.node == 0).filter(|k| filled(&k.frag.block.style)) {
        p.canvas = Some((0, b.frag.block.style.clone()));
    }
    let mut draws = Vec::new();
    p.stack(root, 0.0, 0.0, Cx { layer: 0, alpha: 1.0, ink: 0 }, &mut draws, None);
    let (mut w, mut h) = (root.w.max(viewport.0), root.h);
    let Painter { mut layers, places, canvas, .. } = p;
    // Kaydırma sınırları: katmandaki öğelerin en uzağı
    let mut far = alloc::vec![(0f32, 0f32); layers.len()];
    for d in &draws {
        let (mut l, mut q) = (d.layer, d.r);
        loop {
            let mut r = (q.right(), q.bottom());
            far[l] = (far[l].0.max(r.0), far[l].1.max(r.1));
            if l == 0 || layers[l].fixed {
                break;
            }
            if let Some(c) = layers[l].clip {
                r = (r.0.min(c.right()), r.1.min(c.bottom()));
                (q.w, q.h) = (r.0 - q.x, r.1 - q.y);
            }
            if let Some(t) = &layers[l].turn {
                q = t.bound(&q);
            }
            l = layers[l].parent;
        }
    }
    for (l, f) in layers.iter_mut().zip(&far).skip(1) {
        if let Some(c) = l.clip {
            let over = |on: bool, v: f32| if on && v > 1.0 { v } else { 0.0 };
            l.scroll = (over(l.can.0, f.0 - c.right()), over(l.can.1, f.1 - c.bottom()));
        }
    }
    let s = &root.block.style;
    if !s.clip_x {
        w = w.max(far[0].0);
    }
    h = h.max(far[0].1);
    Page { width: w, height: h, draws, layers, canvas: canvas.map(|c| c.1), places }
}

/// `transform`: `r` kutusunun kendi noktası çevresindeki dönüşümü
fn turn(s: &Style, r: &Rect) -> Option<Map> {
    let t = s.turn.as_ref()?;
    let (ox, oy) = (r.x + s.origin.0.or0(r.w), r.y + s.origin.1.or0(r.h));
    let (tx, ty) = t.offset(r.w, r.h);
    let m = Map([t.m[0], t.m[1], t.m[2], t.m[3], tx, ty]);
    Some(Map::slide(ox, oy).after(&m).after(&Map::slide(-ox, -oy)))
}

/// Kendi yığın bağlamını kurar mı
fn is_context(s: &Style) -> bool {
    s.z.is_some() || s.opacity < 1.0 || matches!(s.position, Position::Fixed | Position::Sticky) || s.moved()
}

impl Painter {
    fn cx(&self, f: &Frag, cx: Cx) -> Cx {
        let s = &f.block.style;
        if s.lifted.is_some() { cx } else { Cx { alpha: cx.alpha * s.opacity, ..cx } }
    }

    fn locate(&mut self, node: NodeId, r: Rect, layer: usize) {
        let p = self.places.entry(node).or_insert(Place { r, layer });
        if p.layer == layer {
            let (x, y) = (p.r.x.min(r.x), p.r.y.min(r.y));
            p.r = Rect::new(x, y, p.r.right().max(r.right()) - x, p.r.bottom().max(r.bottom()) - y);
        }
    }

    fn clipped(&self, mut l: usize) -> bool {
        while l != 0 {
            if self.layers[l].clip.is_some() || self.layers[l].fixed {
                return true;
            }
            l = self.layers[l].parent;
        }
        false
    }

    /// İçeriğin çizileceği katman
    fn inner(&mut self, f: &Frag, x: f32, y: f32, cx: Cx) -> Cx {
        let s = &f.block.style;
        if !f.paint || !(s.clip_x || s.clip_y) || matches!(f.block.node, HTML | 0) || matches!(f.block.content, Content::Image { .. } | Content::Field) {
            return cx;
        }
        let e = s.edges();
        let mut r = Rect::new(x + e[3], y + e[0], (f.w - e[1] - e[3]).max(0.0), (f.h - e[0] - e[2]).max(0.0));
        const FAR: f32 = 1e6;
        if !s.clip_x {
            (r.x, r.w) = (-FAR, 2.0 * FAR);
        }
        if !s.clip_y {
            (r.y, r.h) = (-FAR, 2.0 * FAR);
        }
        self.layers.push(Layer { parent: cx.layer, clip: Some(r), round: (s.clip_x && s.clip_y && s.radius.iter().any(|l| l.px > 0.0 || l.pct > 0.0)).then(|| s.clone()), fixed: false, node: f.block.node, scroll: (0.0, 0.0), sticky: None, turn: None, lift: None, fade: None, can: (s.scroll_x, s.scroll_y) });
        Cx { layer: self.layers.len() - 1, ..cx }
    }

    /// Bir (sözde) yığın bağlamını boyar. `outer` verilirse konumlandırılmış
    /// torunlar dıştaki bağlama bırakılır.
    fn stack(&mut self, f: &Frag, x: f32, y: f32, cx: Cx, out: &mut Vec<Draw>, outer: Option<&mut Later>) {
        let mut own = Later::new();
        let mut b = Buckets::default();
        let cx = self.cx(f, cx);
        self.own_box(f, x, y, cx, out);
        let icx = self.inner(f, x, y, cx);
        match outer {
            Some(o) => self.inside(f, x, y, icx, &mut b, o),
            None => self.inside(f, x, y, icx, &mut b, &mut own),
        }
        own.sort_by_key(|l| l.0);
        let split = own.partition_point(|l| l.0 < 0);
        let above = own.split_off(split);
        own.into_iter().for_each(|l| out.extend(l.1));
        out.append(&mut b.back);
        out.append(&mut b.floats);
        out.append(&mut b.front);
        above.into_iter().for_each(|l| out.extend(l.1));
    }

    fn own_box(&mut self, f: &Frag, x: f32, y: f32, cx: Cx, out: &mut Vec<Draw>) {
        let b = f.block;
        if b.node != NONE {
            self.locate(b.node, Rect::new(x, y, f.w, f.h), cx.layer);
        }
        let s = &b.style;
        let is_canvas = self.canvas.as_ref().is_some_and(|c| c.0 == b.node);
        if !f.paint || s.hidden || s.masked || s.vanish {
            return;
        }
        if flow::draws(s) || b.target.is_some() {
            let style = if is_canvas {
                // Zemini tuvale geçti
                let mut s = (**s).clone();
                s.bg = 0;
                s.layers = Rc::new(Vec::new());
                Rc::new(s)
            } else {
                s.clone()
            };
            out.push(Draw { r: Rect::new(x, y, f.w, f.h), layer: cx.layer, alpha: cx.alpha, inert: s.inert, target: b.target.filter(|_| !s.inert), item: Item::Box { style, sides: (true, true) }, node: b.node });
        } else if self.ghosts && b.node != NONE && !s.inert {
            out.push(Draw { r: Rect::new(x, y, f.w, f.h), layer: cx.layer, alpha: cx.alpha, inert: false, target: None, item: Item::Ghost, node: b.node });
        }
        for (by, bh, bx, bw, style) in &f.bands {
            out.push(Draw { r: Rect::new(x + bx, y + by, *bw, *bh), layer: cx.layer, alpha: cx.alpha, inert: true, target: None, item: Item::Box { style: style.clone(), sides: (true, true) }, node: b.node });
        }
    }

    /// Akıştaki kutunun içini kovalara dağıtır.
    fn inside(&mut self, f: &Frag, x: f32, y: f32, mut cx: Cx, b: &mut Buckets, later: &mut Later) {
        let s = &f.block.style;
        if s.bg_text {
            self.inks.push(Rc::new(Ink { r: Rect::new(x, y, f.w, f.h), style: s.clone() }));
            cx.ink = self.inks.len();
        }
        let around = cx.ink.checked_sub(1).map(|i| self.inks[i].clone());
        // Satır içi öğelerin yazı zeminleri
        let mut spans: Vec<Rc<Ink>> = Vec::new();
        let e = &f.pad;
        let content = Rect::new(x + e[3], y + e[0], (f.w - e[1] - e[3]).max(0.0), (f.h - e[0] - e[2]).max(0.0));
        let target = f.block.target.filter(|_| !s.inert);
        let own = f.block.node;
        let mut push = |r: Rect, item: Item, target: Option<Target>, inert: bool, node: NodeId| b.front.push(Draw { r, layer: cx.layer, alpha: cx.alpha, inert, target, item, node });
        if !s.hidden && f.paint {
            match (&f.block.content, f.block.target) {
                (Content::Image { url, loaded, .. }, _) => push(content, Item::Image { url: url.clone(), loaded: *loaded, style: s.clone() }, target, s.inert, own),
                (Content::Field, Some(Target::Field(index))) => push(content, Item::Field { index, style: s.clone() }, target, s.inert, own),
                (Content::Gauge(v), _) => push(content, Item::Gauge { value: *v, style: s.clone() }, target, s.inert, own),
                _ => {}
            }
        }
        for r in &f.runs {
            match r {
                Run::Text { x: rx, base, w, text, style, node, deco, target, extra } if !style.hidden => {
                    // Tıklama alanı satırın gövdesi kadar
                    let size = style.font_size;
                    let (mx, my) = (x + rx + w / 2.0, y + base - size * 0.3);
                    let ink = spans.iter().rev().find(|i| i.r.contains(mx, my)).or(around.as_ref()).cloned();
                    push(Rect::new(x + rx, y + base - size * 0.95, *w, size * 1.25), Item::Text { base: y + base, text: text.clone(), style: style.clone(), deco: *deco, extra: *extra, ink }, target.filter(|_| !style.inert), style.inert, *node);
                }
                Run::Box { x: rx, y: ry, w, h, style, node, target, left, right } => {
                    if *node != NONE {
                        self.locate(*node, Rect::new(x + rx, y + ry, *w, *h), cx.layer);
                    }
                    if style.bg_text {
                        spans.push(Rc::new(Ink { r: Rect::new(x + rx, y + ry, *w, *h), style: style.clone() }));
                    }
                    if !style.hidden && (flow::draws(style) || target.is_some()) {
                        push(Rect::new(x + rx, y + ry, *w, *h), Item::Box { style: style.clone(), sides: (*left, *right) }, target.filter(|_| !style.inert), style.inert, *node);
                    }
                }
                Run::Marker { x: rx, base, text, style } if !style.hidden => {
                    push(Rect::new(x + rx, y + base - style.font_size, 0.0, style.font_size), Item::Marker { base: y + base, text: text.clone(), style: style.clone() }, None, true, own);
                }
                _ => {}
            }
        }
        for k in &f.kids {
            let (kx, ky) = (x + k.x, y + k.y);
            let ks = &k.frag.block.style;
            // Tablo sarmalayıcısının içindeki asıl tablo aynı stili taşır
            let wrapped = !f.paint && core::ptr::eq(f.block, k.frag.block);
            if !wrapped && (k.layer == Kind::Positioned || is_context(ks)) {
                let at = later.len();
                later.push((ks.z.unwrap_or(0), Vec::new()));
                let mut draws = Vec::new();
                let mut kcx = cx;
                if ks.position == Position::Fixed {
                    self.layers.push(Layer { parent: 0, fixed: true, node: k.frag.block.node, ..Layer::default() });
                    kcx.layer = self.layers.len() - 1;
                }
                // Kendi kaydırması olan kutunun içindekiler yerinde kalır
                if ks.position == Position::Sticky && !self.clipped(cx.layer) {
                    let side = |l: Len| Some(l).filter(|l| l.kind == LenKind::Fixed);
                    let sticky = Sticky { top: side(ks.inset[0]), bottom: side(ks.inset[2]), y: (ky, ky + k.frag.h), within: (content.y, content.bottom()) };
                    self.layers.push(Layer { parent: cx.layer, node: k.frag.block.node, sticky: Some(sticky), ..Layer::default() });
                    kcx.layer = self.layers.len() - 1;
                }
                if ks.turn.is_some() {
                    let r = Rect::new(kx, ky, k.frag.w, k.frag.h);
                    let lift = ks.lifted.map(|key| (key, r));
                    self.layers.push(Layer { parent: kcx.layer, node: NONE, turn: turn(ks, &r), lift, fade: lift.map(|_| ks.opacity), ..Layer::default() });
                    kcx.layer = self.layers.len() - 1;
                }
                let outer = if is_context(ks) { None } else { Some(&mut *later) };
                self.stack(&k.frag, kx, ky, kcx, &mut draws, outer);
                later[at].1 = draws;
                continue;
            }
            match k.layer {
                Kind::Float => self.stack(&k.frag, kx, ky, cx, &mut b.floats, Some(later)),
                Kind::Atom => self.stack(&k.frag, kx, ky, cx, &mut b.front, Some(later)),
                _ => {
                    self.own_box(&k.frag, kx, ky, cx, &mut b.back);
                    let icx = self.inner(&k.frag, kx, ky, cx);
                    self.inside(&k.frag, kx, ky, icx, b, later);
                }
            }
        }
    }
}
