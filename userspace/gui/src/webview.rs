//! Web sayfası çizici: [`larp::web::paint::Page`] çizim listesini tuvale
//! aktarır. Zemin, kenarlık, köşe yuvarlama, gölge, renk geçişi, resim,
//! yazı ve form alanları burada piksele dönüşür.

use larp::dil;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use larp::web::flow::Metrics;
use larp::web::form::{Field, FieldKind};
use larp::web::paint::{self, Draw, Item, Map, Page};
use larp::web::style::{self, BgSize, Fit, Len, LenKind, Line, Picture};

use crate::gfx::{Canvas, Rect, Style, mix};
use crate::image::Image;
use crate::text::{Family, Type};
use crate::ttf::floor;

fn round(v: f32) -> i32 {
    floor(v + 0.5) as i32
}

/// Hesaplanmış stilin yazı tipi
pub fn type_of(s: &style::Style, zoom: f32) -> Type {
    let family = match s.family {
        style::Family::Sans => Family::Sans,
        style::Family::Serif => Family::Serif,
        style::Family::Mono => Family::Mono,
        style::Family::Ui => Family::Ui,
    };
    let style = match (s.bold(), s.italic) {
        (false, false) => Style::Regular,
        (true, false) => Style::Bold,
        (false, true) => Style::Italic,
        (true, true) => Style::BoldItalic,
    };
    Type { web: s.web, weight: s.weight, ..Type::new(family, style, (s.font_size * zoom).clamp(1.0, 400.0)) }
}

/// Yerleşimin yazı ölçüleri; yakınlaştırılmış boyutta ölçülür ki satır
/// bölünmeleri çizilen yazıyla aynı olsun.
pub struct Fonts {
    pub zoom: f32,
}

impl Metrics for Fonts {
    fn width(&self, s: &style::Style, text: &str) -> f32 {
        type_of(s, self.zoom).width(text) / self.zoom
    }
    fn vertical(&self, s: &style::Style) -> (f32, f32, f32) {
        let (a, d, g) = type_of(s, self.zoom).metrics();
        (a / self.zoom, d / self.zoom, g / self.zoom)
    }
}

/// Sayfadaki resimlerin kaynağı
pub trait Pictures {
    /// Doğal boyut (CSS pikseli)
    fn size(&self, url: &str) -> Option<(f32, f32)>;
    /// İstenen piksel boyutuna ölçeklenmiş resim; stil satır içi SVG'nin rengi için
    fn get(&mut self, url: &str, w: i32, h: i32, style: &style::Style) -> Option<Rc<Image>>;
}

/// Düzenlenen form alanındaki imleç ve seçim (bayt konumları)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caret {
    pub field: usize,
    pub at: usize,
    pub anchor: usize,
    pub on: bool,
}

/// Yazıdaki konum: (çizim sırası, bayt)
pub type Point = (usize, usize);

pub struct View<'a> {
    pub page: &'a Page,
    pub zoom: f32,
    /// Sayfanın göründüğü alan
    pub area: Rect,
    /// Sayfa kaydırması (CSS pikseli)
    pub scroll: (f32, f32),
    /// Katman kaydırması
    pub layers: &'a dyn Fn(usize) -> (f32, f32),
    pub fields: &'a [Field],
    pub focus: Option<Caret>,
    /// Metin alanlarının dikey kaydırması (piksel)
    pub field_scroll: &'a dyn Fn(usize) -> i32,
    pub selection: Option<(Point, Point)>,
    /// Bulunan metinler; ikinci değer etkin olanın sırası
    pub marks: &'a [(Point, Point)],
    pub mark: usize,
    /// Koordinatların ölçüldüğü katman: 0 ya da çizilen dönüşüm katmanı
    pub base: usize,
}

const SELECT: u32 = 0x3a7bd5;
const FIELD_ACCENT: u32 = 0x1a63d8;

/// Canlandırılan katmanların çizim ölçekleri
const STEPS: [f32; 5] = [0.5, 1.0, 1.5, 2.5, 4.0];

impl View<'_> {
    /// Belge noktasının ekrandaki yeri
    fn at(&self, layer: usize) -> (f32, f32) {
        let m = self.page.map_to(layer, self.base, self.layers).0;
        let (lx, ly) = (-m[4], -m[5]);
        let (sx, sy) = if self.base == 0 && self.page.is_fixed(layer) { (0.0, 0.0) } else { self.scroll };
        (self.area.x as f32 - (sx + lx) * self.zoom, self.area.y as f32 - (sy + ly) * self.zoom)
    }

    /// Katman içeriğinin ekran pikseline dönüşümü
    pub fn map(&self, layer: usize) -> Map {
        let m = self.page.map_to(layer, self.base, self.layers);
        let (sx, sy) = if self.base == 0 && self.page.is_fixed(layer) { (0.0, 0.0) } else { self.scroll };
        let z = self.zoom;
        Map([z, 0.0, 0.0, z, self.area.x as f32 - sx * z, self.area.y as f32 - sy * z]).after(&m)
    }

    /// CSS dikdörtgeni → piksele oturtulmuş ekran dikdörtgeni
    pub fn rect(&self, r: &paint::Rect, layer: usize) -> Rect {
        if self.page.turned(layer, self.base) != self.base {
            let b = self.map(layer).bound(r);
            let (x, y) = (floor(b.x) as i32, floor(b.y) as i32);
            return Rect::new(x, y, libm::ceilf(b.right()) as i32 - x, libm::ceilf(b.bottom()) as i32 - y);
        }
        let (ox, oy) = self.at(layer);
        let z = self.zoom;
        // Sayfa kaydıkça kutuların boyu değişmesin diye önce belge içinde yuvarlanır
        let (x0, y0, x1, y1) = (round(r.x * z), round(r.y * z), round(r.right() * z), round(r.bottom() * z));
        Rect::new(x0 + round(ox), y0 + round(oy), x1 - x0, y1 - y0)
    }

    pub fn clip(&self, layer: usize) -> Rect {
        let mut c = self.area;
        let mut l = layer;
        while l != self.base && l != 0 {
            let y = &self.page.layers[l];
            if let Some(r) = &y.clip {
                c = c.intersect(&self.rect(r, y.parent));
            }
            l = y.parent;
        }
        c
    }

    pub fn paint(&self, c: &mut Canvas, pics: &mut dyn Pictures) {
        let old = c.clip;
        let area = self.area.intersect(&old);
        c.clip = area;
        c.fill(area, 0xffffff);
        if let Some(s) = &self.page.canvas {
            let (w, h) = (self.page.width.max(self.area.w as f32 / self.zoom), self.page.height.max(self.area.h as f32 / self.zoom));
            let r = self.rect(&paint::Rect::new(0.0, 0.0, w, h), 0);
            background(c, r, r, &[0.0; 4], s, 255, self.zoom, pics);
        }
        self.draws(c, 0, self.page.draws.len(), area, pics);
        c.clip = old;
    }

    /// Gölge ve taşan yazı için pay
    pub fn slack(&self, d: &Draw) -> i32 {
        match &d.item {
            Item::Box { style, .. } if style.blur > 0.0 => (style.blur * 3.0 * self.zoom) as i32 + 80,
            Item::Box { style, .. } if !style.shadows.is_empty() || style.outline.used() > 0.0 => (80.0 * self.zoom) as i32,
            Item::Marker { .. } => 120,
            _ => (8.0 * self.zoom) as i32 + 4,
        }
    }

    /// Çizim listesinin bir bölümü
    fn draws(&self, c: &mut Canvas, from: usize, to: usize, area: Rect, pics: &mut dyn Pictures) {
        let mut layer = (usize::MAX, area);
        // Yuvarlak köşeli kırpma: katmana girerken köşeler saklanır, çıkarken geri konur
        let mut open: Vec<(usize, Corners)> = Vec::new();
        let mut next = from;
        while next < to {
            let i = next;
            let d = &self.page.draws[i];
            next += 1;
            let turn = self.page.turned(d.layer, self.base);
            let mut host = d.layer;
            if turn != self.base {
                // Aynı dönüşümün ardışık çizimleri birlikte; dıştaki kırpmalar en dış
                // dönüşümün üst katmanından
                while next < to && self.page.turned(self.page.draws[next].layer, self.base) == turn {
                    next += 1;
                }
                loop {
                    let t = self.page.turned(host, self.base);
                    if t == self.base {
                        break;
                    }
                    host = self.page.layers[t].parent;
                }
            }
            if layer.0 != host {
                layer = (host, self.clip(host).intersect(&area));
                let mut chain = Vec::new();
                let mut l = host;
                while l != self.base && l != 0 {
                    if self.page.layers[l].round.is_some() {
                        chain.push(l);
                    }
                    l = self.page.layers[l].parent;
                }
                chain.reverse();
                let same = open.iter().zip(&chain).take_while(|(a, b)| a.0 == **b).count();
                while open.len() > same {
                    open.pop().unwrap().1.restore(c);
                }
                for &l in &chain[same..] {
                    let y = &self.page.layers[l];
                    let (Some(s), Some(r)) = (&y.round, &y.clip) else { continue };
                    let r = self.rect(r, y.parent);
                    let e = s.edges();
                    let rad = radii(s, r, self.zoom).map(|v| (v - e[0].max(e[3]) * self.zoom).max(0.0));
                    c.clip = area;
                    open.push((l, Corners::save(c, r, rad)));
                }
            }
            if turn != self.base {
                if !layer.1.is_empty() {
                    c.clip = layer.1;
                    self.turned(c, i, next, turn, pics);
                }
                continue;
            }
            if layer.1.is_empty() || d.alpha <= 0.0 {
                continue;
            }
            let r = self.rect(&d.r, d.layer);
            if !r.inset(-self.slack(d)).intersects(&layer.1) {
                continue;
            }
            c.clip = layer.1;
            self.item(c, i, d, r, pics);
        }
        while let Some((_, k)) = open.pop() {
            k.restore(c);
        }
    }

    /// Dönüşüm katmanının çizimleri. Yalnızca büyüten ve kaydıran dönüşümde
    /// doğrudan, ötekilerde ayrı bir yüzeyde çizilip eğilerek aktarılır.
    fn turned(&self, c: &mut Canvas, from: usize, to: usize, turn: usize, pics: &mut dyn Pictures) {
        let m = self.map(turn);
        let Some(back) = m.inverse() else { return };
        let v = &m.0;
        let k = libm::hypotf(v[0], v[1]).max(libm::hypotf(v[2], v[3])).clamp(self.zoom * 0.1, self.zoom * 6.0);
        // Büyüyüp küçülürken içerik her karede yeni ölçekte hazırlanmasın
        let k = if self.page.layers[turn].lift.is_some() { STEPS.iter().map(|s| s * self.zoom).find(|s| *s >= k - 1e-3).unwrap_or(k) } else { k };
        let sub = |k: f32, area: Rect, scroll: (f32, f32)| View { zoom: k, area, scroll, base: turn, ..*self };
        // İçeriğin kendi düzlemindeki sınırı, `k` ölçeğinde
        let flat = sub(k, Rect::new(-(1 << 20), -(1 << 20), 1 << 21, 1 << 21), (0.0, 0.0));
        let mut all = Rect::new(0, 0, 0, 0);
        for d in &self.page.draws[from..to] {
            if d.alpha > 0.0 && !matches!(d.item, Item::Ghost) {
                let r = flat.rect(&d.r, d.layer).offset(1 << 20, 1 << 20);
                all = all.union(&r.inset(-flat.slack(d)).intersect(&flat.clip(d.layer).offset(1 << 20, 1 << 20)));
            }
        }
        // Yalnızca ekranda görünen bölümü
        let q = c.clip;
        let seen = back.bound(&paint::Rect::new(q.x as f32 - 1.0, q.y as f32 - 1.0, q.w as f32 + 2.0, q.h as f32 + 2.0));
        let near = |v: f32| (v * k).clamp(-1e6, 1e6);
        let (sx, sy) = (floor(near(seen.x)) as i32, floor(near(seen.y)) as i32);
        let all = all.intersect(&Rect::new(sx - 1, sy - 1, near(seen.right()) as i32 - sx + 3, near(seen.bottom()) as i32 - sy + 3));
        if all.is_empty() {
            return;
        }
        let at = (all.x as f32 / k, all.y as f32 / k);
        let same = |a: f32, b: f32| (a / k - b).abs() < 1e-3;
        if same(v[0], 1.0) && same(v[1], 0.0) && same(v[2], 0.0) && same(v[3], 1.0) {
            let area = all.offset(round(v[4]), round(v[5]));
            let old = c.clip;
            c.clip = old.intersect(&area);
            sub(k, area, at).draws(c, from, to, c.clip, pics);
            c.clip = old;
            return;
        }
        if all.area() > 8 << 20 {
            return;
        }
        // Saydamlık, siyah ve beyaz zemine çizilmiş iki kopyanın farkından bulunur
        let [dark, light] = [0u32, 0xffffff].map(|bg| {
            let mut t = Canvas::new(all.w, all.h, bg);
            let area = t.bounds();
            sub(k, area, at).draws(&mut t, from, to, area, pics);
            t
        });
        let px = |x: i32, y: i32| -> [i32; 4] {
            if x < 0 || y < 0 || x >= all.w || y >= all.h {
                return [0; 4];
            }
            let i = (y * all.w + x) as usize;
            let (d, l) = (dark.px[i], light.px[i]);
            let ch = |p: u32, s: u32| (p >> s & 0xff) as i32;
            [255 - (ch(l, 8) - ch(d, 8)).clamp(0, 255), ch(d, 16), ch(d, 8), ch(d, 0)]
        };
        let b = m.bound(&paint::Rect::new(at.0, at.1, all.w as f32 / k, all.h as f32 / k));
        let b = Rect::new(floor(b.x) as i32 - 1, floor(b.y) as i32 - 1, b.w as i32 + 3, b.h as i32 + 3).intersect(&c.clip);
        let r = back.0.map(|v| v * k);
        for y in b.y..b.bottom() {
            let row = (y * c.w) as usize;
            for x in b.x..b.right() {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let u = ((r[0] * fx + r[2] * fy + r[4] - all.x as f32 - 0.5) * 256.0) as i32;
                let w = ((r[1] * fx + r[3] * fy + r[5] - all.y as f32 - 0.5) * 256.0) as i32;
                let (ux, uy, tx, ty) = (u >> 8, w >> 8, u & 255, w & 255);
                if ux < -1 || uy < -1 || ux >= all.w || uy >= all.h {
                    continue;
                }
                let q = [px(ux, uy), px(ux + 1, uy), px(ux, uy + 1), px(ux + 1, uy + 1)];
                let mut o = [0i32; 4];
                for (n, o) in o.iter_mut().enumerate() {
                    let (a, b) = (q[0][n] * (256 - tx) + q[1][n] * tx, q[2][n] * (256 - tx) + q[3][n] * tx);
                    *o = (a * (256 - ty) + b * ty + 32768) >> 16;
                }
                if o[0] == 0 && o[1] | o[2] | o[3] == 0 {
                    continue;
                }
                let p = &mut c.px[row + x as usize];
                let mixed = |s: u32, v: i32| (v + (*p >> s & 0xff) as i32 * (255 - o[0]) / 255).clamp(0, 255) as u32;
                *p = mixed(16, o[1]) << 16 | mixed(8, o[2]) << 8 | mixed(0, o[3]) | *p & 0xff00_0000;
            }
        }
    }

    fn item(&self, c: &mut Canvas, i: usize, d: &Draw, r: Rect, pics: &mut dyn Pictures) {
        let alpha = ((d.alpha * self.page.fade(d.layer)).clamp(0.0, 1.0) * 255.0) as u32;
        if alpha == 0 {
            return;
        }
        let z = self.zoom;
        let (ox, oy) = self.at(d.layer);
        match &d.item {
            Item::Box { style: s, sides } => boxed(c, r, s, *sides, alpha, z, pics),
            Item::Text { base, text, style: s, deco, extra, ink } => {
                let t = type_of(s, z);
                let y = round(base * z) + round(oy);
                let x = d.r.x * z + floor(ox + 0.5);
                let (letter, space) = (s.letter * z, (s.word + extra) * z);
                let (asc, desc, _) = t.metrics();
                let (top, bot) = (y - asc as i32, y + desc as i32);
                let span = |a: usize, b: usize| {
                    let off = |n: usize| if n == 0 { 0.0 } else if n >= text.len() { d.r.w * z } else { type_width(&t, &text[..n], letter, space) };
                    let (x0, x1) = (round(x + off(a)), round(x + off(b)));
                    Rect::new(x0, top, x1 - x0, bot - top)
                };
                for (n, (from, to)) in self.marks.iter().enumerate() {
                    if let Some((a, b)) = within(i, text.len(), *from, *to) {
                        c.fill(span(a, b), if n == self.mark { 0xff9632 } else { 0xffe066 });
                    }
                }
                let sel = self.selection.and_then(|(a, b)| within(i, text.len(), a, b));
                if let Some((a, b)) = sel {
                    c.blend(span(a, b), SELECT, 90);
                }
                let thick = round(s.font_size * z * 0.07).max(1);
                let line = |c: &mut Canvas, y: i32, col: u32| c.blend(Rect::new(round(x), y, round(x + d.r.w * z) - round(x), thick), col & 0xffffff, alpha * (col >> 24) / 255);
                if let Some(col) = deco.under {
                    line(c, y + round(s.font_size * z * 0.11).max(1), col);
                }
                if let Some(col) = deco.over {
                    line(c, top, col);
                }
                if let Some(ink) = ink {
                    let pad = round(s.font_size * z * 0.2) + 1;
                    let end = round(x + d.r.w * z);
                    let area = Rect::new(round(x) - pad, top, end - round(x) + 2 * pad, bot - top).intersect(&c.clip);
                    if !area.is_empty() {
                        // Zemin boyanır, sonra yazının dışında kalan yer geri konur
                        let mut cover = Canvas::new(area.w, area.h, 0);
                        t.draw(&mut cover, x - area.x as f32, y - area.y, text, 0xffffff, 255, letter, space);
                        let at = |c: &Canvas, y: i32| ((area.y + y) * c.w + area.x) as usize;
                        let old: Vec<u32> = (0..area.h).flat_map(|y| c.px[at(c, y)..][..area.w as usize].iter().copied()).collect();
                        let clip = c.clip;
                        c.clip = area;
                        let b = self.rect(&ink.r, d.layer);
                        background(c, b, b, &[0.0; 4], &ink.style, alpha, z, pics);
                        c.clip = clip;
                        for y in 0..area.h {
                            let row = at(c, y);
                            for x in 0..area.w {
                                let k = (y * area.w + x) as usize;
                                let p = &mut c.px[row + x as usize];
                                *p = mix(old[k], *p, cover.px[k] & 0xff);
                            }
                        }
                    }
                }
                let col = s.ink.unwrap_or(s.color);
                t.draw(c, x, y, text, col, alpha * (col >> 24) / 255, letter, space);
                if let Some(col) = deco.strike {
                    line(c, y - round(s.font_size * z * 0.27), col);
                }
            }
            Item::Marker { base, text, style: s } => {
                let t = type_of(s, z);
                let y = round(base * z) + round(oy);
                let right = d.r.x * z + ox;
                let size = s.font_size * z;
                let a = alpha * (s.color >> 24) / 255;
                let dot = round(size * 0.31).max(3);
                let bx = Rect::new(round(right - size * 0.5) - dot, y - round(size * 0.33) - dot / 2, dot, dot);
                match text.as_str() {
                    "•" => shape(c, bx, [dot as f32 / 2.0; 4], None, a, &|_, _| s.color | 0xff00_0000),
                    "◦" => shape(c, bx, [dot as f32 / 2.0; 4], Some((bx.inset(1), [dot as f32 / 2.0 - 1.0; 4])), a, &|_, _| s.color | 0xff00_0000),
                    "▪" => c.blend(bx, s.color & 0xffffff, a),
                    _ => {
                        let w = t.width(text) + t.width(" ");
                        t.draw(c, right - w, y, text, s.color, a, 0.0, 0.0);
                    }
                }
            }
            Item::Image { url, loaded, style: s } => self.image(c, r, url, *loaded, s, alpha, pics),
            Item::Ghost => {}
            Item::Gauge { value, style: s } => {
                let own = radii(s, r, z);
                let rad = if s.plain || own != [0.0; 4] { own } else { [r.h as f32 / 2.0; 4] };
                let tint = s.tint.or(s.accent).unwrap_or(0xff00_0000 | FIELD_ACCENT);
                if s.bg >> 24 == 0 {
                    shape(c, r, rad, None, alpha, &|_, _| 0xffe6e6e6);
                }
                let w = round(r.w as f32 * value.clamp(0.0, 1.0));
                let old = c.clip;
                c.clip = old.intersect(&Rect::new(r.x, r.y, w, r.h));
                shape(c, r, rad, None, alpha, &|_, _| tint);
                c.clip = old;
            }
            Item::Field { index, style: s } => {
                if let Some(f) = self.fields.get(*index as usize) {
                    self.field(c, r, *index as usize, f, s, alpha);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn image(&self, c: &mut Canvas, r: Rect, url: &str, loaded: bool, s: &style::Style, alpha: u32, pics: &mut dyn Pictures) {
        let Some((nw, nh)) = pics.size(url).filter(|_| loaded && r.w > 0 && r.h > 0) else {
            return;
        };
        let (bw, bh) = (r.w as f32, r.h as f32);
        let k = (bw / nw).min(bh / nh);
        let (w, h) = match s.fit {
            Fit::Fill => (bw, bh),
            Fit::Contain => (nw * k, nh * k),
            Fit::Cover => {
                let k = (bw / nw).max(bh / nh);
                (nw * k, nh * k)
            }
            Fit::None => (nw * self.zoom, nh * self.zoom),
            Fit::ScaleDown => {
                let k = k.min(self.zoom);
                (nw * k, nh * k)
            }
        };
        let pos = |l: Len, room: f32| l.px * self.zoom + l.pct * room;
        let x = r.x + round(pos(s.fit_pos.0, bw - w));
        let y = r.y + round(pos(s.fit_pos.1, bh - h));
        let Some(img) = pics.get(url, round(w).max(1), round(h).max(1), s) else { return };
        let old = c.clip;
        c.clip = old.intersect(&r);
        // Köşe yarıçapı kenarlık kutusuna göredir; içerik için kenar payı düşülür
        let e = s.edges();
        let rad = radii(s, r, self.zoom).map(|v| (v - e[0].max(e[3]) * self.zoom).max(0.0));
        texture(c, r, rad, &img, x, y, (false, false), alpha);
        c.clip = old;
    }

    fn field(&self, c: &mut Canvas, r: Rect, i: usize, f: &Field, s: &style::Style, alpha: u32) {
        let z = self.zoom;
        let t = type_of(s, z);
        let (asc, desc, _) = t.metrics();
        let fg = if f.disabled { mix(s.color & 0xffffff, 0xffffff, 120) } else { s.color & 0xffffff };
        let focus = self.focus.filter(|x| x.field == i);
        let old = c.clip;
        match f.kind {
            // Görünümünü sayfa veriyor
            FieldKind::Checkbox | FieldKind::Radio if s.plain => {}
            FieldKind::Checkbox | FieldKind::Radio => {
                let radio = f.kind == FieldKind::Radio;
                let rad = [if radio { r.w as f32 / 2.0 } else { 2.5 * z }; 4];
                let tint = 0xff00_0000 | if f.disabled { 0xb0b0b0 } else { s.accent.unwrap_or(FIELD_ACCENT) & 0xffffff };
                let inner = |k: i32| Some((r.inset(k), rad.map(|v| (v - k as f32).max(0.0))));
                let line = (z as i32).max(1);
                if f.checked && !radio {
                    shape(c, r, rad, None, alpha, &|_, _| tint);
                    let p = |x: f32, y: f32| (r.x * 4 + (x * r.w as f32 * 4.0) as i32, r.y * 4 + (y * r.h as f32 * 4.0) as i32);
                    let (a, b, d) = (p(0.22, 0.52), p(0.42, 0.72), p(0.79, 0.28));
                    let w = (7.0 * z) as i32;
                    c.line_q(a.0, a.1, b.0, b.1, w, 0xffffff);
                    c.line_q(b.0, b.1, d.0, d.1, w, 0xffffff);
                } else {
                    shape(c, r, rad, None, alpha, &|_, _| 0xffffffff);
                    shape(c, r, rad, inner(line), alpha, &|_, _| if f.checked { tint } else { 0xff767676 });
                    if f.checked {
                        let k = round(r.w as f32 * 0.25);
                        let q = r.inset(k);
                        shape(c, q, [q.w as f32 / 2.0; 4], None, alpha, &|_, _| tint);
                    }
                }
                if focus.is_some() {
                    let o = r.inset(-2);
                    shape(c, o, rad.map(|v| v + 2.0), Some((o.inset(1), rad.map(|v| v + 1.0))), alpha, &|_, _| 0xff00_0000 | FIELD_ACCENT);
                }
            }
            FieldKind::Select { multiple } => {
                c.clip = old.intersect(&r);
                let line = (asc + desc) as i32 + (2.0 * z) as i32;
                if multiple {
                    let top = r.y - (self.field_scroll)(i);
                    for (n, o) in f.choices.iter().enumerate() {
                        let row = Rect::new(r.x, top + n as i32 * line, r.w, line);
                        if o.selected {
                            c.blend(row, SELECT, 70);
                        }
                        t.draw(c, row.x as f32 + 3.0, row.y + asc as i32, &o.label, fg, alpha, 0.0, 0.0);
                    }
                } else {
                    let base = r.y + (r.h - (asc + desc) as i32) / 2 + asc as i32;
                    let label = f.choices.iter().rev().find(|o| o.selected).or(f.choices.first()).map_or("", |o| o.label.trim());
                    c.clip = old.intersect(&Rect::new(r.x, r.y, r.w - if s.plain { 0 } else { round(16.0 * z) }, r.h));
                    t.draw(c, r.x as f32 + 2.0, base, label, fg, alpha, 0.0, 0.0);
                    c.clip = old;
                    if s.plain {
                        return;
                    }
                    let (cx, cy, k) = (r.right() * 4 - round(32.0 * z), (r.y * 2 + r.h) * 2, round(14.0 * z));
                    c.line_q(cx - k, cy - k / 2, cx, cy + k / 2, round(5.0 * z), fg);
                    c.line_q(cx, cy + k / 2, cx + k, cy - k / 2, round(5.0 * z), fg);
                }
            }
            FieldKind::File => {
                let b = Rect::new(r.x, r.y, round(t.width(dil!("Dosya seç", "Choose file")) + 20.0 * z), r.h);
                shape(c, b, [3.0; 4], None, alpha, &|_, _| 0xffefefef);
                shape(c, b, [3.0; 4], Some((b.inset(1), [2.0; 4])), alpha, &|_, _| 0xff767676);
                let base = r.y + (r.h - (asc + desc) as i32) / 2 + asc as i32;
                t.draw(c, b.x as f32 + 10.0 * z, base, dil!("Dosya seç", "Choose file"), 0, alpha, 0.0, 0.0);
                let name = if f.value.is_empty() { dil!("Dosya seçilmedi", "No file chosen") } else { f.value.rsplit('/').next().unwrap_or("") };
                c.clip = old.intersect(&r);
                t.draw(c, b.right() as f32 + 6.0 * z, base, name, fg, alpha, 0.0, 0.0);
            }
            _ => {
                c.clip = old.intersect(&r);
                let area = f.kind == FieldKind::TextArea;
                let shown = shown_text(f);
                if shown.is_empty() && !f.placeholder.is_empty() {
                    let base = if area { r.y + asc as i32 } else { r.y + (r.h - (asc + desc) as i32) / 2 + asc as i32 };
                    t.draw(c, r.x as f32, base, &f.placeholder, s.tint.unwrap_or(0x757575), s.tint.map_or(alpha, |t| alpha * (t >> 24) / 255), 0.0, 0.0);
                }
                let lay = EditLayout::new(f, s, r.w, r.h, z);
                let (dx, dy) = lay.scroll(focus.map(|k| lay.map(f, k.at)), r.w, r.h, (self.field_scroll)(i));
                for l in &lay.lines {
                    let y = r.y + l.y - dy;
                    if y > r.bottom() || y + lay.line_h < r.y {
                        continue;
                    }
                    let text = &shown[l.from..l.to];
                    if let Some(k) = focus.filter(|k| k.at != k.anchor) {
                        let (a, b) = (lay.map(f, k.at.min(k.anchor)), lay.map(f, k.at.max(k.anchor)));
                        let (a, b) = (a.max(l.from), b.min(l.to));
                        if a < b {
                            let x0 = t.width(&shown[l.from..a]);
                            let x1 = t.width(&shown[l.from..b]);
                            c.fill(Rect::new(r.x + round(x0) - dx, y, round(x1) - round(x0), lay.line_h), 0xb4d5fe);
                        }
                    }
                    t.draw(c, (r.x - dx) as f32, y + lay.base, text, fg, alpha, 0.0, 0.0);
                }
                if let Some(k) = focus.filter(|k| k.on) {
                    let (x, y) = lay.caret(f, k.at);
                    c.fill(Rect::new(r.x + x - dx, r.y + y - dy, (z as i32).max(1), lay.line_h), fg);
                }
            }
        }
        c.clip = old;
    }
}

/// Alanda görünen metin (parola noktaları)
pub fn shown_text(f: &Field) -> String {
    if f.kind == FieldKind::Password { f.value.chars().map(|_| '•').collect() } else { f.value.clone() }
}

pub struct EditLine {
    pub from: usize,
    pub to: usize,
    pub y: i32,
}

/// Düzenlenen alandaki satırların yerleşimi (çizim, imleç ve fare için ortak)
pub struct EditLayout {
    pub lines: Vec<EditLine>,
    pub line_h: i32,
    base: i32,
    kind: Type,
    shown: String,
    password: bool,
}

impl EditLayout {
    pub fn new(f: &Field, s: &style::Style, w: i32, h: i32, zoom: f32) -> EditLayout {
        let kind = type_of(s, zoom);
        let (a, d, _) = kind.metrics();
        let line_h = (a + d) as i32;
        let shown = shown_text(f);
        let mut lines = Vec::new();
        if f.kind == FieldKind::TextArea {
            let step = match s.line_height {
                style::LineHeight::Px(p) => round(p * zoom),
                style::LineHeight::Times(k) => round(k * kind.px),
                _ => line_h,
            };
            let mut from = 0;
            for part in shown.split('\n') {
                let end = from + part.len();
                // Sözcük sınırlarından böl
                let mut at = from;
                loop {
                    let rest = &shown[at..end];
                    if rest.is_empty() || kind.width(rest) <= w as f32 {
                        lines.push((at, end));
                        break;
                    }
                    let mut cut = kind.index_at(rest, w as f32, 0.0, 0.0).max(1);
                    while !rest.is_char_boundary(cut) {
                        cut += 1;
                    }
                    if let Some(sp) = rest[..cut].rfind(' ').filter(|p| *p > 0) {
                        cut = sp + 1;
                    }
                    lines.push((at, at + cut));
                    at += cut;
                }
                from = end + 1;
            }
            let lines = lines.into_iter().enumerate().map(|(i, (from, to))| EditLine { from, to, y: i as i32 * step }).collect();
            return EditLayout { lines, line_h: step.max(line_h), base: (step - line_h) / 2 + a as i32, kind, shown, password: false };
        }
        lines.push((0, shown.len()));
        let y = (h - line_h) / 2;
        EditLayout { lines: lines.into_iter().map(|(from, to)| EditLine { from, to, y }).collect(), line_h, base: a as i32, kind, password: f.kind == FieldKind::Password, shown }
    }

    /// Değerdeki bayt konumu → görünen metindeki konum
    pub fn map(&self, f: &Field, at: usize) -> usize {
        if self.password { f.value[..at].chars().count() * '•'.len_utf8() } else { at }
    }

    pub fn line_of(&self, f: &Field, at: usize) -> usize {
        let at = self.map(f, at);
        self.lines.iter().rposition(|l| l.from <= at).unwrap_or(0)
    }

    pub fn caret(&self, f: &Field, at: usize) -> (i32, i32) {
        let l = &self.lines[self.line_of(f, at)];
        let at = self.map(f, at).min(l.to);
        (round(self.kind.width(&self.shown[l.from..at])), l.y)
    }

    /// Alan içi noktaya (kaydırma eklenmiş) en yakın bayt konumu
    pub fn index(&self, f: &Field, x: i32, y: i32) -> usize {
        let l = self.lines.iter().rev().find(|l| l.y <= y).unwrap_or(&self.lines[0]);
        let mut i = l.from + self.kind.index_at(&self.shown[l.from..l.to], x as f32, 0.0, 0.0);
        // Bölünen satırın sonu sonraki satırın başıdır
        if i == l.to && i > l.from && self.lines.iter().any(|n| n.from == i) {
            i -= self.shown[..i].chars().next_back().map_or(0, char::len_utf8);
        }
        if self.password {
            let n = i / '•'.len_utf8();
            return f.value.char_indices().nth(n).map_or(f.value.len(), |c| c.0);
        }
        i
    }

    pub fn height(&self) -> i32 {
        self.lines.last().map_or(0, |l| l.y + self.line_h)
    }

    /// İmleci görünür tutan yatay kayma ve dikey kayma; `caret` görünen metindeki
    /// konumdur ([`EditLayout::map`])
    pub fn scroll(&self, caret: Option<usize>, w: i32, h: i32, dy: i32) -> (i32, i32) {
        if self.lines.len() > 1 || self.lines[0].y == 0 && self.line_h < h / 2 {
            return (0, dy.clamp(0, (self.height() - h).max(0)));
        }
        let Some(at) = caret else { return (0, 0) };
        let x = round(self.kind.width(self.shown.get(..at).unwrap_or(&self.shown)));
        ((x - w + 2).max(0), 0)
    }
}

/// Harf ve boşluk eklemeli genişlik
fn type_width(t: &Type, s: &str, letter: f32, space: f32) -> f32 {
    t.width(s) + letter * s.chars().count() as f32 + space * s.matches([' ', '\u{a0}']).count() as f32
}

/// `i` numaralı yazının [a, b) aralığıyla kesişimi
fn within(i: usize, len: usize, a: Point, b: Point) -> Option<(usize, usize)> {
    if i < a.0 || i > b.0 {
        return None;
    }
    let from = if i == a.0 { a.1.min(len) } else { 0 };
    let to = if i == b.0 { b.1.min(len) } else { len };
    (from < to).then_some((from, to))
}

// ─────────────────────────────── Şekiller ───────────────────────────────

/// Köşe yarıçapları (sol üst, sağ üst, sağ alt, sol alt), piksel
fn radii(s: &style::Style, r: Rect, zoom: f32) -> [f32; 4] {
    let side = (r.w.min(r.h) as f32).max(0.0);
    let mut v = s.radius.map(|l| if l.kind == LenKind::Fixed { (l.px * zoom + l.pct * side).max(0.0) } else { 0.0 });
    // Komşu köşeler kenara sığacak kadar küçülür
    let k = [(0, 1, r.w), (1, 2, r.h), (2, 3, r.w), (3, 0, r.h)].iter().fold(1f32, |k, (a, b, l)| if v[*a] + v[*b] > 0.0 { k.min(*l as f32 / (v[*a] + v[*b])) } else { k });
    if k < 1.0 {
        v = v.map(|x| x * k);
    }
    v
}

/// Pikselin yuvarlak köşeli dikdörtgendeki kaplaması (0..1)
#[inline]
fn coverage(x: i32, y: i32, r: &Rect, rad: &[f32; 4]) -> f32 {
    if !r.contains(x, y) {
        return 0.0;
    }
    let (dx, dy) = ((x - r.x) as f32 + 0.5, (y - r.y) as f32 + 0.5);
    let (w, h) = (r.w as f32, r.h as f32);
    // En yakın köşe ve ona olan uzaklıklar
    let (v, px, py) = match (dx * 2.0 < w, dy * 2.0 < h) {
        (true, true) => (rad[0], dx, dy),
        (false, true) => (rad[1], w - dx, dy),
        (false, false) => (rad[2], w - dx, h - dy),
        (true, false) => (rad[3], dx, h - dy),
    };
    let (ex, ey) = (v - px, v - py);
    if ex <= 0.0 || ey <= 0.0 {
        return 1.0;
    }
    (v - libm::sqrtf(ex * ex + ey * ey) + 0.5).clamp(0.0, 1.0)
}

/// Yuvarlak köşeli alanı (isteğe bağlı iç boşlukla) piksel renk işleviyle boyar.
fn shape(c: &mut Canvas, r: Rect, rad: [f32; 4], hole: Option<(Rect, [f32; 4])>, alpha: u32, color: &dyn Fn(i32, i32) -> u32) {
    let b = r.intersect(&c.clip);
    if b.is_empty() || alpha == 0 {
        return;
    }
    let max = |a: f32, b: f32| libm::ceilf(a.max(b)) as i32;
    let (top, bottom) = (r.y + max(rad[0], rad[1]), r.bottom() - max(rad[2], rad[3]));
    let (left, right) = (r.x + max(rad[0], rad[3]), r.right() - max(rad[1], rad[2]));
    for y in b.y..b.bottom() {
        let straight = y >= top && y < bottom;
        // Deliğin tamamen boş orta bölümü atlanır
        let skip = hole.as_ref().filter(|(h, v)| y >= h.y + max(v[0], v[1]) && y < h.bottom() - max(v[2], v[3])).map(|(h, _)| (h.x, h.right())).filter(|s| s.0 < s.1);
        let mut x = b.x;
        while x < b.right() {
            if let Some((a, e)) = skip
                && x >= a
                && x < e
            {
                x = e;
                continue;
            }
            let mut v = if straight || x >= left && x < right { 1.0 } else { coverage(x, y, &r, &rad) };
            if skip.is_none()
                && let Some((h, hr)) = &hole
            {
                v -= coverage(x, y, h, hr);
            }
            if v > 0.003 {
                let p = color(x, y);
                let a = (p >> 24) * alpha / 255;
                let a = if v >= 0.999 { a } else { (a as f32 * v + 0.5) as u32 };
                put(c, x, y, p, a);
            }
            x += 1;
        }
    }
}

#[inline]
fn put(c: &mut Canvas, x: i32, y: i32, p: u32, a: u32) {
    let d = &mut c.px[(y * c.w + x) as usize];
    *d = if a >= 255 { p & 0xffffff } else if a == 0 { *d } else { mix(*d, p & 0xffffff, a) };
}

/// Yuvarlak köşeli alanın köşelerinin altındaki pikseller
struct Corners {
    r: Rect,
    rad: [f32; 4],
    /// (x, y, önceki renk)
    px: Vec<(i32, i32, u32)>,
}

impl Corners {
    fn save(c: &Canvas, r: Rect, rad: [f32; 4]) -> Corners {
        let k = rad.map(|v| libm::ceilf(v) as i32);
        let boxes = [Rect::new(r.x, r.y, k[0], k[0]), Rect::new(r.right() - k[1], r.y, k[1], k[1]), Rect::new(r.right() - k[2], r.bottom() - k[2], k[2], k[2]), Rect::new(r.x, r.bottom() - k[3], k[3], k[3])];
        let mut px = Vec::new();
        for b in boxes {
            let b = b.intersect(&c.clip);
            for y in b.y..b.bottom() {
                for x in b.x..b.right() {
                    if coverage(x, y, &r, &rad) < 1.0 {
                        px.push((x, y, c.px[(y * c.w + x) as usize]));
                    }
                }
            }
        }
        Corners { r, rad, px }
    }

    fn restore(self, c: &mut Canvas) {
        for (x, y, old) in self.px {
            let d = &mut c.px[(y * c.w + x) as usize];
            *d = mix(old, *d, (coverage(x, y, &self.r, &self.rad) * 255.0) as u32);
        }
    }
}

/// Tek renk dolgu; yuvarlak köşe yoksa hızlı yol
fn fill(c: &mut Canvas, r: Rect, rad: [f32; 4], color: u32, alpha: u32) {
    let a = (color >> 24) * alpha / 255;
    if a == 0 {
        return;
    }
    if rad == [0.0; 4] {
        return c.blend(r, color & 0xffffff, a);
    }
    // Köşesiz orta bant hızlı, üst ve alt bantlar piksel piksel
    let top = libm::ceilf(rad[0].max(rad[1])) as i32;
    let bot = libm::ceilf(rad[2].max(rad[3])) as i32;
    if r.h > top + bot {
        c.blend(Rect::new(r.x, r.y + top, r.w, r.h - top - bot), color & 0xffffff, a);
        let old = c.clip;
        for band in [Rect::new(r.x, r.y, r.w, top), Rect::new(r.x, r.bottom() - bot, r.w, bot)] {
            c.clip = old.intersect(&band);
            shape(c, r, rad, None, alpha, &|_, _| color);
        }
        c.clip = old;
    } else {
        shape(c, r, rad, None, alpha, &|_, _| color);
    }
}

/// Resmi `r` içine, (x, y) konumundan başlayarak (gerekirse yineleyerek) döşer.
#[allow(clippy::too_many_arguments)]
fn texture(c: &mut Canvas, r: Rect, rad: [f32; 4], img: &Image, x: i32, y: i32, repeat: (bool, bool), alpha: u32) {
    if img.w <= 0 || img.h <= 0 {
        return;
    }
    let old = c.clip;
    let mut b = r;
    if !repeat.0 {
        b = b.intersect(&Rect::new(x, b.y, img.w, b.h));
    }
    if !repeat.1 {
        b = b.intersect(&Rect::new(b.x, y, b.w, img.h));
    }
    c.clip = old.intersect(&b);
    if rad == [0.0; 4] && repeat == (false, false) && alpha >= 255 {
        c.image(img, x, y);
    } else {
        shape(c, r, rad, None, alpha, &|px, py| img.px[((py - y).rem_euclid(img.h) * img.w + (px - x).rem_euclid(img.w)) as usize]);
    }
    c.clip = old;
}

fn boxed(c: &mut Canvas, r: Rect, s: &style::Style, sides: (bool, bool), alpha: u32, zoom: f32, pics: &mut dyn Pictures) {
    let mut rad = radii(s, r, zoom);
    if !sides.0 {
        (rad[0], rad[3]) = (0.0, 0.0);
    }
    if !sides.1 {
        (rad[1], rad[2]) = (0.0, 0.0);
    }
    for sh in s.shadows.iter().rev().filter(|s| !s.inset) {
        shadow(c, r, &rad, sh, s.color, alpha, zoom);
    }
    let e = s.edges();
    // 1 pikselin altındaki kenarlık kaybolmasın
    let px = |v: f32| if v <= 0.0 { 0 } else { (floor(v * zoom + 0.01) as i32).max(1) };
    let mut w = e.map(px);
    if !sides.0 {
        w[3] = 0;
    }
    if !sides.1 {
        w[1] = 0;
    }
    let inner = Rect::new(r.x + w[3], r.y + w[0], r.w - w[1] - w[3], r.h - w[0] - w[2]);
    if s.blur * zoom >= 0.5 {
        return blurred(c, r, &rad, s, alpha, zoom);
    }
    // Yazıya kırpılan zemini yazının kendisi boyar
    if (s.bg >> 24 != 0 || !s.layers.is_empty()) && !s.bg_text {
        background(c, r, inner, &rad, s, alpha, zoom, pics);
    }
    for sh in s.shadows.iter().rev().filter(|s| s.inset) {
        inset_shadow(c, inner, &rad.map(|v| (v - w[0].max(w[3]) as f32).max(0.0)), sh, s.color, alpha, zoom);
    }
    if w != [0; 4] {
        border(c, r, inner, &rad, w, s, alpha);
    }
    let o = px(s.outline.used());
    if o > 0 {
        let out = r.inset(-o);
        let col = s.outline.color.unwrap_or(s.color);
        shape(c, out, [0.0; 4], Some((r, [0.0; 4])), alpha, &|_, _| col);
    }
}

/// `filter: blur()`: kutunun zeminini küçük bir resimde üç kez ortalayarak
/// (Gauss'a yakın) bulanıklaştırır, büyüterek boyar.
fn blurred(c: &mut Canvas, r: Rect, rad: &[f32; 4], s: &style::Style, alpha: u32, zoom: f32) {
    let sigma = s.blur * zoom;
    // Büyük kutuda da en çok birkaç yüz piksellik resim
    let k = ((sigma / 4.0) as i32).max(r.w.max(r.h) / 1024).max(1);
    let pad = (sigma * 3.0) as i32 + k;
    let area = r.inset(-pad);
    if r.is_empty() || area.intersect(&c.clip).is_empty() {
        return;
    }
    let grad = s.layers.iter().find(|l| !matches!(l.picture, Picture::None | Picture::Url(_))).map(|l| Gradient::new(&l.picture, r.w as f32, r.h as f32, zoom));
    let (w, h) = ((area.w / k + 2) as usize, (area.h / k + 2) as usize);
    // Alfa ile çarpılmış kanallar: a, r, g, b
    let mut px = alloc::vec![[0f32; 4]; w * h];
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = (area.x + x as i32 * k + k / 2, area.y + y as i32 * k + k / 2);
            let cov = coverage(sx, sy, &r, rad);
            if cov <= 0.0 {
                continue;
            }
            let split = |p: u32| {
                let a = (p >> 24) as f32 / 255.0;
                [a, (p >> 16 & 0xff) as f32 * a, (p >> 8 & 0xff) as f32 * a, (p & 0xff) as f32 * a]
            };
            let (under, top) = (split(s.bg), grad.as_ref().map_or([0.0; 4], |g| split(g.at((sx - r.x) as f32, (sy - r.y) as f32))));
            px[y * w + x] = core::array::from_fn(|i| (top[i] + under[i] * (1.0 - top[0])) * cov);
        }
    }
    // Üç kutu süzgeci: genişlik ≈ σ·1,88
    let half = ((sigma / k as f32 * 1.88 - 1.0) / 2.0 + 0.5).max(0.0) as usize;
    let mut line = Vec::new();
    for _ in 0..3 {
        for y in 0..h {
            smooth(&mut px, y * w, 1, w, half, &mut line);
        }
        for x in 0..w {
            smooth(&mut px, x, w, h, half, &mut line);
        }
    }
    let b = area.intersect(&c.clip);
    for y in b.y..b.bottom() {
        let fy = ((y - area.y) as f32 + 0.5) / k as f32 - 0.5;
        let y0 = fy.max(0.0) as usize;
        let ty = (fy - y0 as f32).max(0.0);
        for x in b.x..b.right() {
            let fx = ((x - area.x) as f32 + 0.5) / k as f32 - 0.5;
            let x0 = fx.max(0.0) as usize;
            let tx = (fx - x0 as f32).max(0.0);
            let at = |x: usize, y: usize| &px[y.min(h - 1) * w + x.min(w - 1)];
            let (p, q, u, v) = (at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1));
            let m: [f32; 4] = core::array::from_fn(|i| (p[i] * (1.0 - tx) + q[i] * tx) * (1.0 - ty) + (u[i] * (1.0 - tx) + v[i] * tx) * ty);
            if m[0] > 0.002 {
                let ch = |v: f32| (v / m[0] + 0.5).min(255.0) as u32;
                put(c, x, y, ch(m[1]) << 16 | ch(m[2]) << 8 | ch(m[3]), (m[0] * alpha as f32 + 0.5) as u32);
            }
        }
    }
}

/// Bir satırın ya da sütunun kayan ortalaması (dışarısı saydam)
fn smooth(px: &mut [[f32; 4]], from: usize, step: usize, n: usize, half: usize, line: &mut Vec<[f32; 4]>) {
    line.clear();
    line.extend((0..n).map(|i| px[from + i * step]));
    let mut sum = [0f32; 4];
    let add = |sum: &mut [f32; 4], v: &[f32; 4], k: f32| (0..4).for_each(|i| sum[i] += v[i] * k);
    line.iter().take(half).for_each(|v| add(&mut sum, v, 1.0));
    let len = (2 * half + 1) as f32;
    for i in 0..n {
        if let Some(v) = line.get(i + half) {
            add(&mut sum, v, 1.0);
        }
        px[from + i * step] = sum.map(|v| (v / len).max(0.0));
        if i >= half {
            add(&mut sum, &line[i - half], -1.0);
        }
    }
}

fn border(c: &mut Canvas, r: Rect, inner: Rect, rad: &[f32; 4], w: [i32; 4], s: &style::Style, alpha: u32) {
    let color = |i: usize| -> u32 {
        let e = &s.border[i];
        let col = e.color.unwrap_or(s.color);
        let dark = |c: u32| (c & 0xff00_0000) | mix(c & 0xffffff, 0, 85);
        match e.line {
            Line::Inset if i == 0 || i == 3 => dark(col),
            Line::Outset if i == 1 || i == 2 => dark(col),
            _ => col,
        }
    };
    let cols: [u32; 4] = core::array::from_fn(color);
    let round_corners = *rad != [0.0; 4];
    let plain = |i: usize| w[i] == 0 || matches!(s.border[i].line, Line::Solid | Line::Inset | Line::Outset);
    let uniform = (0..4).filter(|i| w[*i] > 0).all(|i| cols[i] == cols[(0..4).find(|j| w[*j] > 0).unwrap()]);
    let hole = (!inner.is_empty()).then(|| {
        let k = |v: f32, a: i32, b: i32| (v - a.max(b) as f32).max(0.0);
        (inner, [k(rad[0], w[0], w[3]), k(rad[1], w[0], w[1]), k(rad[2], w[2], w[1]), k(rad[3], w[2], w[3])])
    });
    if (0..4).all(plain) && uniform {
        let col = cols[(0..4).find(|j| w[*j] > 0).unwrap()];
        if round_corners {
            return shape(c, r, *rad, hole, alpha, &|_, _| col);
        }
        let a = (col >> 24) * alpha / 255;
        c.blend(Rect::new(r.x, r.y, r.w, w[0]), col & 0xffffff, a);
        c.blend(Rect::new(r.x, r.bottom() - w[2], r.w, w[2]), col & 0xffffff, a);
        c.blend(Rect::new(r.x, r.y + w[0], w[3], r.h - w[0] - w[2]), col & 0xffffff, a);
        c.blend(Rect::new(r.right() - w[1], r.y + w[0], w[1], r.h - w[0] - w[2]), col & 0xffffff, a);
        return;
    }
    // Köşelerde kenarlar çapraz birleşir; kesik, noktalı ve çift çizgiler pikselin
    // kenar boyunca konumundan bulunur
    shape(c, r, *rad, hole, alpha, &|x, y| {
        let d = [y - r.y, r.right() - 1 - x, r.bottom() - 1 - y, x - r.x];
        let mut side = 4;
        let mut best = f32::MAX;
        for i in 0..4 {
            if w[i] > 0 {
                let v = (d[i] as f32 + 0.5) / w[i] as f32;
                if v < best {
                    (side, best) = (i, v);
                }
            }
        }
        if side == 4 {
            return 0;
        }
        let along = if side % 2 == 0 { x - r.x } else { y - r.y };
        let len = if side % 2 == 0 { r.w } else { r.h };
        let on = match s.border[side].line {
            Line::Dashed | Line::Dotted => {
                let dash = if s.border[side].line == Line::Dashed { if w[side] < 3 { 3 * w[side] } else { 2 * w[side] } } else { w[side] };
                // Çizgi sayısı kenara tam sığacak biçimde ayarlanır
                let n = ((len + dash) / (2 * dash)).max(1);
                let period = (len + dash) as f32 / n as f32;
                let p = along as f32 - floor(along as f32 / period) * period;
                p < dash as f32
            }
            Line::Double if w[side] >= 3 => {
                let t = (w[side] + 1) / 3;
                d[side] < t || d[side] >= w[side] - t
            }
            _ => true,
        };
        if on { cols[side] } else { 0 }
    });
}

fn shadow(c: &mut Canvas, r: Rect, rad: &[f32; 4], s: &style::Shadow, fallback: u32, alpha: u32, zoom: f32) {
    let col = s.color.unwrap_or(fallback);
    let spread = round(s.spread * zoom);
    let blur = (s.blur * zoom).max(0.0);
    let b = Rect::new(r.x + round(s.x * zoom) - spread, r.y + round(s.y * zoom) - spread, r.w + 2 * spread, r.h + 2 * spread);
    if b.is_empty() {
        return;
    }
    let area = b.inset(-(blur as i32)).intersect(&c.clip);
    let a = (col >> 24) * alpha / 255;
    let (hw, hh) = (b.w as f32 / 2.0, b.h as f32 / 2.0);
    let v = (rad.iter().fold(0f32, |a, b| a.max(*b)) + blur * 0.35 + spread as f32).max(0.0).min(hw.min(hh));
    let (cx, cy) = (b.x as f32 + hw, b.y as f32 + hh);
    for y in area.y..area.bottom() {
        let mut x = area.x;
        while x < area.right() {
            // Kutunun altı boyanmaz (saydam kutuda da gölge görünmez)
            let under = coverage(x, y, &r, rad);
            if under >= 1.0 {
                let inside = r.w as f32 - rad[0].max(rad[1]).max(rad[2]).max(rad[3]) * 2.0;
                if inside > 4.0 && x > r.x + 1 && (x as f32) < r.x as f32 + r.w as f32 - 2.0 && y > r.y + rad[0].max(rad[1]) as i32 && y < r.bottom() - rad[2].max(rad[3]) as i32 - 1 {
                    x = r.right() - 1;
                    continue;
                }
                x += 1;
                continue;
            }
            let (qx, qy) = (libm::fabsf(x as f32 + 0.5 - cx) - hw + v, libm::fabsf(y as f32 + 0.5 - cy) - hh + v);
            let (mx, my) = (qx.max(0.0), qy.max(0.0));
            let d = libm::sqrtf(mx * mx + my * my) + qx.max(qy).min(0.0) - v;
            let t = if blur < 1.0 { (0.5 - d).clamp(0.0, 1.0) } else {
                let t = ((blur - d) / (2.0 * blur)).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            } * (1.0 - under);
            if t > 0.004 {
                put(c, x, y, col, (a as f32 * t) as u32);
            }
            x += 1;
        }
    }
}

fn inset_shadow(c: &mut Canvas, r: Rect, rad: &[f32; 4], s: &style::Shadow, fallback: u32, alpha: u32, zoom: f32) {
    let col = s.color.unwrap_or(fallback);
    let blur = (s.blur * zoom).max(0.0);
    let spread = s.spread * zoom;
    // Yayılma kutuyu bütünüyle kaplıyorsa düz dolgudur
    if spread * 2.0 >= r.w.min(r.h) as f32 {
        return fill(c, r, *rad, col, alpha);
    }
    let (x0, y0) = (r.x as f32 + s.x * zoom + spread, r.y as f32 + s.y * zoom + spread);
    let (x1, y1) = (r.right() as f32 + s.x * zoom - spread, r.bottom() as f32 + s.y * zoom - spread);
    shape(c, r, *rad, None, alpha, &|x, y| {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        // Aydınlık alanın kenarına uzaklık (içeride +)
        let d = (px - x0).min(x1 - px).min(py - y0).min(y1 - py);
        let t = if blur < 1.0 { (0.5 - d).clamp(0.0, 1.0) } else {
            let t = ((blur - d) / (2.0 * blur)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        (((col >> 24) as f32 * t) as u32) << 24 | col & 0xffffff
    });
}

#[allow(clippy::too_many_arguments)]
fn background(c: &mut Canvas, r: Rect, inner: Rect, rad: &[f32; 4], s: &style::Style, alpha: u32, zoom: f32, pics: &mut dyn Pictures) {
    fill(c, r, *rad, s.bg, alpha);
    // Son katman en alttadır
    for l in s.layers.iter().rev() {
        let (aw, ah) = (inner.w as f32, inner.h as f32);
        if aw <= 0.0 || ah <= 0.0 {
            continue;
        }
        let natural = match &l.picture {
            Picture::None => continue,
            Picture::Url(u) => match pics.size(u) {
                Some((w, h)) if w > 0.0 && h > 0.0 => Some((w * zoom, h * zoom)),
                _ => continue,
            },
            _ => None,
        };
        let len = |v: &Len, base: f32| if v.is_auto() { None } else { Some(v.px * zoom + v.pct * base) };
        let (nw, nh) = natural.unwrap_or((aw, ah));
        let (w, h) = match &l.size {
            BgSize::Cover => {
                let k = (aw / nw).max(ah / nh);
                (nw * k, nh * k)
            }
            BgSize::Contain => {
                let k = (aw / nw).min(ah / nh);
                (nw * k, nh * k)
            }
            BgSize::Size(x, y) => match (len(x, aw), len(y, ah)) {
                (Some(x), Some(y)) => (x, y),
                (Some(x), None) => (x, if natural.is_some() { nh * x / nw } else { ah }),
                (None, Some(y)) => (if natural.is_some() { nw * y / nh } else { aw }, y),
                (None, None) => (nw, nh),
            },
        };
        let (w, h) = (round(w).max(1), round(h).max(1));
        let x = inner.x + round(l.pos.0.px * zoom + l.pos.0.pct * (aw - w as f32));
        let y = inner.y + round(l.pos.1.px * zoom + l.pos.1.pct * (ah - h as f32));
        match &l.picture {
            Picture::Url(u) => {
                if let Some(img) = pics.get(u, w, h, s) {
                    texture(c, r, *rad, &img, x, y, l.repeat, alpha);
                }
            }
            p => {
                let g = Gradient::new(p, w as f32, h as f32, zoom);
                let old = c.clip;
                let mut b = r;
                if !l.repeat.0 {
                    b = b.intersect(&Rect::new(x, r.y, w, r.h));
                }
                if !l.repeat.1 {
                    b = b.intersect(&Rect::new(r.x, y, r.w, h));
                }
                c.clip = old.intersect(&b);
                shape(c, r, *rad, None, alpha, &|px, py| g.at((px - x).rem_euclid(w) as f32 + 0.5, (py - y).rem_euclid(h) as f32 + 0.5));
                c.clip = old;
            }
        }
    }
}

// ─────────────────────────────── Renk geçişi ───────────────────────────────

struct Gradient {
    table: Vec<u32>,
    /// Doğrusal: t = x·a + y·b + c. Işınsal: merkez (a, b), yarıçaplar (c, d)
    k: [f32; 4],
    radial: bool,
    repeat: bool,
    /// Yinelenen geçişte durakların [ilk, son] aralığı
    span: (f32, f32),
}

impl Gradient {
    fn new(p: &Picture, w: f32, h: f32, zoom: f32) -> Gradient {
        let (stops, repeat, k, len, radial) = match p {
            Picture::Linear { angle, corner, stops, repeat } => {
                let a = match corner {
                    // Köşeye giden geçişte orta çizgi öteki iki köşeden geçer
                    Some((x, y)) => libm::atan2f(x * h, -y * w),
                    None => angle * core::f32::consts::PI / 180.0,
                };
                let (sx, sy) = (libm::sinf(a), -libm::cosf(a));
                let len = (libm::fabsf(w * sx) + libm::fabsf(h * sy)).max(0.01);
                (stops, *repeat, [sx / len, sy / len, 0.5 - (w * sx + h * sy) / 2.0 / len, 0.0], len, false)
            }
            Picture::Radial { circle, at, stops, repeat } => {
                let (cx, cy) = (at.0.px * zoom + at.0.pct * w, at.1.px * zoom + at.1.pct * h);
                let (dx, dy) = (cx.max(w - cx).max(0.5), cy.max(h - cy).max(0.5));
                // En uzak köşe
                let (rx, ry) = if *circle {
                    let v = libm::sqrtf(dx * dx + dy * dy);
                    (v, v)
                } else {
                    (dx * core::f32::consts::SQRT_2, dy * core::f32::consts::SQRT_2)
                };
                (stops, *repeat, [cx, cy, rx, ry], rx, true)
            }
            _ => return Gradient { table: alloc::vec![0; 257], k: [0.0; 4], radial: false, repeat: false, span: (0.0, 1.0) },
        };
        // Durak yerleri: boş olanlar komşuları arasında eşit aralıklı
        let mut at: Vec<Option<f32>> = stops.iter().map(|s| s.at.map(|l| l.px * zoom / len + l.pct)).collect();
        let n = at.len();
        if n > 0 {
            at[0] = at[0].or(Some(0.0));
            at[n - 1] = at[n - 1].or(Some(1.0));
        }
        let mut pos = alloc::vec![0f32; n];
        let mut i = 0;
        while i < n {
            if let Some(v) = at[i] {
                pos[i] = if i > 0 { v.max(pos[i - 1]) } else { v };
                i += 1;
                continue;
            }
            let end = (i..n).find(|j| at[*j].is_some()).unwrap_or(n - 1);
            let (a, b) = (pos[i - 1], at[end].unwrap_or(1.0).max(pos[i - 1]));
            for j in i..end {
                pos[j] = a + (b - a) * (j + 1 - i) as f32 / (end + 1 - i) as f32;
            }
            i = end;
        }
        let span = if repeat && n > 1 && pos[n - 1] > pos[0] { (pos[0], pos[n - 1]) } else { (0.0, 1.0) };
        let mut table = Vec::with_capacity(257);
        let mut j = 0;
        for i in 0..=256 {
            let t = span.0 + (span.1 - span.0) * i as f32 / 256.0;
            while j + 1 < n && pos[j + 1] <= t {
                j += 1;
            }
            table.push(if n == 0 {
                0
            } else if t <= pos[0] {
                stops[0].color
            } else if j + 1 >= n {
                stops[n - 1].color
            } else {
                let k = ((t - pos[j]) / (pos[j + 1] - pos[j]).max(1e-6)).clamp(0.0, 1.0);
                blend_argb(stops[j].color, stops[j + 1].color, k)
            });
        }
        Gradient { table, k, radial, repeat, span }
    }

    #[inline]
    fn at(&self, x: f32, y: f32) -> u32 {
        let t = if self.radial {
            let (dx, dy) = ((x - self.k[0]) / self.k[2], (y - self.k[1]) / self.k[3]);
            libm::sqrtf(dx * dx + dy * dy)
        } else {
            x * self.k[0] + y * self.k[1] + self.k[2]
        };
        let mut t = (t - self.span.0) / (self.span.1 - self.span.0);
        if self.repeat {
            t -= floor(t);
        }
        self.table[(t.clamp(0.0, 1.0) * 256.0) as usize]
    }
}

/// Öndençarpılmış alfa ile ara renk
fn blend_argb(a: u32, b: u32, k: f32) -> u32 {
    let ch = |v: u32, s: u32| (v >> s & 0xff) as f32;
    let (aa, ba) = (ch(a, 24), ch(b, 24));
    let alpha = aa + (ba - aa) * k;
    if alpha <= 0.0 {
        return 0;
    }
    let mix = |s: u32| (((ch(a, s) * aa * (1.0 - k) + ch(b, s) * ba * k) / alpha + 0.5) as u32).min(255) << s;
    ((alpha + 0.5) as u32) << 24 | mix(16) | mix(8) | mix(0)
}

/// Yazı öğesinde, sol kenarından `x` piksel uzaktaki noktaya en yakın bayt konumu
pub fn text_index(d: &Draw, x: f32, zoom: f32) -> usize {
    match &d.item {
        Item::Text { text, style: s, extra, .. } => type_of(s, zoom).index_at(text, x, s.letter * zoom, (s.word + extra) * zoom),
        _ => 0,
    }
}
