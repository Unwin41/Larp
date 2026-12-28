//! Pencerenin çizimi: sekmeler, araç çubuğu, sayfa, durum balonu.

use alloc::collections::BTreeSet;

use gui::gfx::{Canvas, Font, Rect, Style, mix};
use gui::icons::{self, Icon};
use gui::text::{Family, Type};
use gui::theme::*;
use gui::webview::View;
use gui::widgets::ScrollBar;
use larp::dil;
use larp::web::html::{NONE, NodeId};
use larp::web::motion::Key;
use larp::web::paint::{Draw, Item};
use larp::web::style::Picture;
use larp::{String, ToString, Vec, format, time};

use crate::sayfa::{Doc, Pic, Shown};
use crate::{BAR_H, Browser, FIND_H, Modal, SCHEME, TABS_H};

/// Çerçevedeki tıklanabilir yerler
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Spot {
    Tab(usize),
    CloseTab(usize),
    NewTab,
    Back,
    Forward,
    Reload,
    Home,
    Star,
    Menu,
    FindPrev,
    FindNext,
    FindClose,
}

/// Tuvaldeki son sayfa görüntüsü; yalnızca kaydırıldıysa taşınır
#[derive(Clone, Copy)]
pub struct Painted {
    doc: u64,
    scroll: (i32, i32),
    area: Rect,
    /// Sayfanın üstüne bir şey çizilmişti
    covered: bool,
}

const TOOL: i32 = 34;

/// Simge yazı tipinden tek karakteri dikdörtgene ortalar.
fn glyph(c: &mut Canvas, r: Rect, s: &str, px: f32, color: u32) {
    let t = Type::new(Family::Symbols, Style::Regular, px);
    let o = t.outline(s);
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in o.iter().flatten() {
        (x0, y0, x1, y1) = (x0.min(*x), y0.min(*y), x1.max(*x), y1.max(*y));
    }
    if x1 < x0 {
        return;
    }
    let x = r.x as f32 + (r.w as f32 - (x1 - x0)) / 2.0 - x0;
    let y = r.y as f32 + (r.h as f32 - (y1 - y0)) / 2.0 - y0;
    t.draw(c, x, (y + 0.5) as i32, s, color, 255, 0.0, 0.0);
}

/// Yükseklikle orantılı, sığmazsa kısalan başlık
fn fit(c: &mut Canvas, r: Rect, s: &str, color: u32, font: Font) {
    c.text_fit(r.x, r.y + (r.h - font.height()) / 2, s, color, font, r.w);
}

impl Browser {
    // ───────────────────────────── Yerler ─────────────────────────────

    fn tab_rect(&self, i: usize) -> Rect {
        let n = self.tabs.len() as i32;
        let w = ((self.w - 8 - TOOL) / n.max(1)).clamp(40, 220);
        Rect::new(6 + i as i32 * w, 5, w - 3, TABS_H - 5)
    }

    fn close_rect(&self, i: usize) -> Rect {
        let r = self.tab_rect(i);
        Rect::new(r.right() - 25, r.y + (r.h - 20) / 2, 20, 20)
    }

    fn spot_rect(&self, s: Spot) -> Rect {
        let y = TABS_H + (BAR_H - TOOL) / 2;
        let left = |i: i32| Rect::new(6 + i * (TOOL + 2), y, TOOL, TOOL);
        let fy = self.h - FIND_H + 7;
        match s {
            Spot::Tab(i) => self.tab_rect(i),
            Spot::CloseTab(i) => self.close_rect(i),
            Spot::NewTab => {
                let r = self.tab_rect(self.tabs.len().saturating_sub(1));
                Rect::new(r.right() + 4, 5, 28, 28)
            }
            Spot::Back => left(0),
            Spot::Forward => left(1),
            Spot::Reload => left(2),
            Spot::Home => left(3),
            Spot::Star => Rect::new(self.w - 2 * TOOL - 8, y, TOOL, TOOL),
            Spot::Menu => Rect::new(self.w - TOOL - 6, y, TOOL, TOOL),
            Spot::FindPrev => Rect::new(self.find.rect.right() + 8, fy, 30, 30),
            Spot::FindNext => Rect::new(self.find.rect.right() + 40, fy, 30, 30),
            Spot::FindClose => Rect::new(self.w - 38, fy, 30, 30),
        }
    }

    pub fn spot(&self, x: i32, y: i32) -> Option<Spot> {
        const BAR: [Spot; 6] = [Spot::Back, Spot::Forward, Spot::Reload, Spot::Home, Spot::Star, Spot::Menu];
        const FIND: [Spot; 3] = [Spot::FindPrev, Spot::FindNext, Spot::FindClose];
        let at = |s: &Spot| self.spot_rect(*s).contains(x, y);
        if y < TABS_H {
            let i = (0..self.tabs.len()).find(|&i| self.tab_rect(i).contains(x, y));
            return match i {
                Some(i) if self.close_rect(i).contains(x, y) && self.closable(i) => Some(Spot::CloseTab(i)),
                Some(i) => Some(Spot::Tab(i)),
                None => Some(Spot::NewTab).filter(at),
            };
        }
        if y < TABS_H + BAR_H {
            return BAR.into_iter().find(at);
        }
        FIND.into_iter().filter(|_| self.finding).find(at)
    }

    /// Dar sekmede kapatma düğmesi yalnızca etkin olanda durur
    fn closable(&self, i: usize) -> bool {
        i == self.cur || self.tab_rect(i).w >= 90
    }

    fn place(&mut self) {
        let left = self.spot_rect(Spot::Home).right() + 8;
        let right = self.spot_rect(Spot::Star).x - 6;
        let y = TABS_H + (BAR_H - 32) / 2;
        self.addr.rect = Rect::new(left + 28, y, (right - left - 28).max(40), 32);
        self.find.rect = Rect::new(12, self.h - FIND_H + 6, 280.min(self.w - 220).max(60), 32);
        let a = self.area();
        self.bar.rect = Rect::new(a.right(), a.y, ScrollBar::W, a.h);
        let m = self.max_scroll(self.cur);
        self.bar.total = m.1 + a.h;
        self.bar.page = a.h;
        self.bar.pos = self.tab().entry().map_or(0, |e| e.scroll.1);
    }

    // ───────────────────────────── Sayfa ─────────────────────────────

    /// Etkin sayfanın görünümüyle çalışır.
    pub fn with_view<R>(&self, f: impl FnOnce(&View) -> R) -> Option<R> {
        let (d, e) = (self.doc()?, self.tab().entry()?);
        Some(view(d, self.zoomed(), self.area(), e.scroll, |v| f(v)))
    }

    /// Ekran noktasındaki öğe
    pub fn hit(&self, x: i32, y: i32) -> Option<&Draw> {
        let (d, z, a) = (self.doc()?, self.zoomed(), self.area());
        let s = self.tab().entry()?.scroll;
        let (sx, sy) = (s.0 as f32 / z, s.1 as f32 / z);
        let p = &d.page;
        // Pencereye sabit katmanlarda sayfa kaydırması geri alınır
        let scroll = |l: usize| {
            let (lx, ly) = layer_scroll(d, l, sy, a.h as f32 / z);
            if p.layers[l].fixed && !p.is_fixed(p.layers[l].parent) { (lx - sx, ly - sy) } else { (lx, ly) }
        };
        p.hit((x - a.x) as f32 / z + sx, (y - a.y) as f32 / z + sy, &scroll)
    }

    /// Sayfanın üstüne çizilen bir şey var mı
    fn covered(&self) -> bool {
        self.menu.open || !matches!(self.modal, Modal::None) || self.suggest.is_some() || !self.bubble().is_empty()
    }

    fn bubble(&self) -> &str {
        let t = self.tab();
        if !self.notice.0.is_empty() {
            &self.notice.0
        } else if !self.hint.is_empty() {
            &self.hint
        } else {
            &t.status
        }
    }

    fn draw_page(&mut self, c: &mut Canvas) {
        let (area, z) = (self.area(), self.zoomed());
        let waiting = self.waiting();
        let covered = self.covered();
        let tab = &self.tabs[self.cur];
        let (Some(d), Some(e)) = (tab.doc(), tab.entry()) else {
            c.fill(area, WIN_BG);
            self.painted = None;
            return;
        };
        if waiting {
            // Stil dosyaları gelmeden sayfa yarım yamalak görünmesin
            c.fill(area, if d.is_internal() { WIN_BG } else { WHITE });
            self.painted = None;
            return;
        }
        let now = Painted { doc: d.id, scroll: e.scroll, area, covered };
        let fixed = d.page.layers.iter().any(|l| l.fixed || l.sticky.is_some());
        let mut strip = area;
        if let Some(p) = self.painted
            && (p.doc, p.area) == (now.doc, now.area)
            && !p.covered
            && !fixed
            && p.scroll.0 == now.scroll.0
            && p.scroll.1 != now.scroll.1
            && self.scrolled_only
            && c.clip == c.bounds()
        {
            strip = shift(c, area, now.scroll.1 - p.scroll.1);
        }
        let old = c.clip;
        c.clip = old.intersect(&strip);
        let mut pics = Shown { store: &mut self.store, tree: &d.tree, id: d.id, surfaces: &d.surfaces };
        view(d, z, area, e.scroll, |v| {
            v.paint(c, &mut pics);
            // Klavyeyle odaklanan bağlantı
            if let Some(t) = d.focus {
                for x in d.page.draws.iter().filter(|x| x.target == Some(t) && !matches!(x.item, Item::Field { .. } | Item::Box { .. })) {
                    let r = v.rect(&x.r, x.layer).inset(-2);
                    if r.intersects(&c.clip) {
                        c.outline(r, 0x1a63d8);
                    }
                }
            }
        });
        c.clip = old;
        self.painted = Some(now);
    }

    // ───────────────────────────── Pencere ─────────────────────────────

    /// Üzerine çizilen `<canvas>`ların yerini yeniler; sayfanın kalanı durur.
    pub fn repaint(&mut self, nodes: &BTreeSet<NodeId>) {
        if self.dirty || nodes.is_empty() {
            return;
        }
        if self.covered() {
            self.dirty = true;
            return;
        }
        let (area, z) = (self.area(), self.zoomed());
        let tab = &self.tabs[self.cur];
        let (Some(d), Some(e)) = (tab.doc(), tab.entry()) else { return };
        let all = view(d, z, area, e.scroll, |v| {
            let each = nodes.iter().filter_map(|n| d.page.places.get(n)).map(|p| v.rect(&p.r, p.layer).intersect(&area));
            each.filter(|r| !r.is_empty()).reduce(|a, b| a.union(&b))
        });
        if let Some(r) = all {
            self.dirty_rect = Some(self.dirty_rect.map_or(r, |o| o.union(&r)));
        }
    }

    /// Canlandırılan öğelerin ekranda kapladığı alan
    pub fn lifted_area(&self, keys: &[Key]) -> Option<Rect> {
        let (area, z) = (self.area(), self.zoomed());
        let tab = &self.tabs[self.cur];
        let (d, e) = (tab.doc()?, tab.entry()?);
        // Rengi değişenlerin yazısı kendi katmanında değildir: kutusuna bakılır
        let nodes: Vec<_> = keys.iter().map(|k| k.0).collect();
        let mut hit = alloc::vec![None; d.page.layers.len()];
        view(d, z, area, e.scroll, |v| {
            let mine = |x: &&Draw| {
                let l = x.layer;
                *hit[l].get_or_insert_with(|| keys.iter().any(|k| d.page.lifted_by(l, *k))) || x.node != NONE && nodes.iter().any(|n| d.tree.within(x.node, *n))
            };
            let each = d.page.draws.iter().filter(mine).map(|x| v.rect(&x.r, x.layer).inset(-v.slack(x)).intersect(&v.clip(x.layer)).intersect(&area));
            each.filter(|r| !r.is_empty()).reduce(|a, b| a.union(&b))
        })
    }

    /// Bu resimlerin ekranda kapladığı alan
    pub fn picture_area(&self, urls: &[String]) -> Option<Rect> {
        let (area, z) = (self.area(), self.zoomed());
        let tab = &self.tabs[self.cur];
        let (d, e) = (tab.doc()?, tab.entry()?);
        let mine = |x: &&Draw| match &x.item {
            Item::Image { url, .. } => urls.contains(url),
            Item::Box { style, .. } => style.layers.iter().any(|l| matches!(&l.picture, Picture::Url(u) if urls.contains(u))),
            _ => false,
        };
        view(d, z, area, e.scroll, |v| {
            let each = d.page.draws.iter().filter(mine).map(|x| v.rect(&x.r, x.layer).inset(-v.slack(x)).intersect(&v.clip(x.layer)).intersect(&area));
            each.filter(|r| !r.is_empty()).reduce(|a, b| a.union(&b))
        })
    }

    /// Sayfanın bu bölümleri yeniden çizilsin.
    pub fn refresh(&mut self, parts: impl Iterator<Item = Rect>) {
        if self.covered() {
            self.dirty = true;
            return;
        }
        for r in parts {
            self.dirty_rect = Some(self.dirty_rect.map_or(r, |o| o.union(&r)));
        }
    }

    pub fn draw(&mut self, c: &mut Canvas, full: bool) -> Option<Rect> {
        self.place();
        let rect = self.dirty_rect.take();
        if !full && !self.dirty {
            // Yalnızca yanıp sönen imleç
            let r = rect?.intersect(&self.area());
            if self.covered() || r.is_empty() {
                return None;
            }
            c.set_clip(r);
            self.draw_page(c);
            c.reset_clip();
            return Some(r);
        }
        self.dirty = false;
        if full {
            self.painted = None;
        }
        self.scrolled_only = self.same_page();
        self.draw_page(c);
        self.bar_and_bubble(c);
        self.draw_tabs(c);
        self.draw_bar(c);
        if self.finding {
            self.draw_find(c);
        }
        if let Some(l) = &mut self.suggest {
            let a = self.addr.rect;
            let h = (l.items.len() as i32 * l.row_h + 8).min(self.h - a.bottom() - 10);
            let r = Rect::new(a.x, a.bottom() + 4, a.w, h);
            c.round_rect(r, 8, BORDER_ACTIVE);
            c.round_rect(r.inset(1), 7, SURFACE);
            l.set_rect(r.inset(4));
            l.paint(c);
        }
        self.menu.paint(c);
        let all = c.bounds();
        match &mut self.modal {
            Modal::None => {}
            Modal::Save(d, _) => d.paint(c, all),
            Modal::Ask(m, _) | Modal::Info(m) => m.paint(c, all),
            Modal::Pick(l, _) => {
                c.blend(all, BLACK, 110);
                let h = (l.items.len() as i32 * l.row_h).min(self.h - 80).max(l.row_h);
                let w = 420.min(self.w - 40);
                let r = Rect::new((self.w - w) / 2, (self.h - h) / 2, w, h);
                c.round_rect(r.inset(-7), 12, BORDER_ACTIVE);
                c.round_rect(r.inset(-6), 11, SURFACE);
                l.set_rect(r);
                l.paint(c);
            }
        }
        Some(all)
    }

    /// Son çizimden beri sayfada kaydırma dışında değişiklik yok mu. Seçim,
    /// arama ve alan durumu değişmiş olabileceği için özetleri karşılaştırılır.
    fn same_page(&mut self) -> bool {
        let Some(d) = self.doc() else { return false };
        let state = (d.selection, d.caret, d.focus, d.marks.len(), d.marks.get(d.mark), self.store.pictures.len());
        let fields: usize = d.fields.iter().map(|f| f.value.len() * 7 + f.checked as usize + f.choices.iter().position(|c| c.selected).unwrap_or(0)).sum();
        let edit = d.field_scroll.values().sum::<i32>();
        let now = format!("{state:?} {fields} {edit}");
        let same = now == self.page_state;
        self.page_state = now;
        same
    }

    fn bar_and_bubble(&mut self, c: &mut Canvas) {
        c.fill(self.bar.rect, WIN_BG);
        self.bar.paint(c);
        let s = self.bubble();
        if s.is_empty() {
            return;
        }
        let a = self.area();
        let f = Font::Small;
        let w = (f.width(s) + 20).min(a.w * 3 / 4);
        let r = Rect::new(a.x, a.bottom() - 24, w, 24);
        c.fill(r, BORDER_ACTIVE);
        c.fill(Rect::new(r.x, r.y + 1, r.w - 1, r.h - 1), SURFACE);
        fit(c, Rect::new(r.x + 8, r.y, r.w - 14, r.h), s, TEXT_DIM, f);
    }

    fn tool(&self, c: &mut Canvas, s: Spot, g: &str, px: f32, on: bool, color: u32) {
        let r = self.spot_rect(s);
        if on && self.hover == Some(s) {
            c.round_rect(r, 7, HOVER);
        }
        glyph(c, r, g, px, if on { color } else { BORDER_ACTIVE });
    }

    fn draw_tabs(&mut self, c: &mut Canvas) {
        c.fill(Rect::new(0, 0, self.w, TABS_H), TITLE_INACTIVE);
        for i in 0..self.tabs.len() {
            let r = self.tab_rect(i);
            let on = i == self.cur;
            let hover = matches!(self.hover, Some(Spot::Tab(k) | Spot::CloseTab(k)) if k == i);
            if on || hover {
                let bg = if on { SURFACE_2 } else { SURFACE };
                c.round_rect(r, 8, bg);
                // Etkin sekme araç çubuğuyla birleşir
                c.fill(Rect::new(r.x, r.bottom() - 8, r.w, 8), bg);
            }
            let t = &self.tabs[i];
            let ir = Rect::new(r.x + 9, r.y + (r.h - 16) / 2, 16, 16);
            let closable = self.closable(i);
            if r.w > 50 {
                let pic = t.doc().and_then(|d| d.icon.as_ref()).and_then(|u| self.store.pictures.get(u)).cloned().flatten();
                if t.load.is_some() {
                    let a = (time::uptime_ms() / 100 % 8) as usize;
                    const DOTS: [(i32, i32); 8] = [(0, -6), (4, -4), (6, 0), (4, 4), (0, 6), (-4, 4), (-6, 0), (-4, -4)];
                    for (k, (dx, dy)) in DOTS.iter().enumerate() {
                        let age = (a + 8 - k) % 8;
                        c.circle(ir.x + 8 + dx, ir.y + 8 + dy, 1, mix(ACCENT, SURFACE_2, (age * 32) as u32));
                    }
                } else if let Some(p) = pic {
                    let img = match &p {
                        Pic::Bitmap { img, .. } => img.scaled(16, 16),
                        Pic::Movie(m, ..) => m.first().scaled(16, 16),
                        Pic::Vector(d, n) => gui::svg::render(d, *n, 16, 16, TEXT, None),
                    };
                    c.image(&img, ir.x, ir.y);
                } else {
                    icons::draw(c, Icon::Globe, ir.x, ir.y, 16);
                }
                let right = if closable { self.close_rect(i).x } else { r.right() - 4 };
                fit(c, Rect::new(ir.right() + 8, r.y, right - ir.right() - 12, r.h), t.title(), if on { TEXT } else { TEXT_DIM }, Font::Regular);
            }
            if closable {
                let x = self.close_rect(i);
                let hot = self.hover == Some(Spot::CloseTab(i));
                if hot {
                    c.round_rect(x, 5, BORDER_ACTIVE);
                }
                glyph(c, x, "✕", 11.0, if hot { WHITE } else { MUTED });
            }
        }
        self.tool(c, Spot::NewTab, "+", 18.0, true, TEXT_DIM);
    }

    fn draw_bar(&mut self, c: &mut Canvas) {
        c.fill(Rect::new(0, TABS_H, self.w, BAR_H), SURFACE_2);
        c.hline(0, TABS_H + BAR_H - 1, self.w, BORDER_ACTIVE);
        let t = &self.tabs[self.cur];
        let loading = t.load.is_some();
        self.tool(c, Spot::Back, "←", 18.0, t.pos > 0, TEXT);
        self.tool(c, Spot::Forward, "→", 18.0, t.pos + 1 < t.hist.len(), TEXT);
        self.tool(c, Spot::Reload, if loading { "✕" } else { "⟳" }, if loading { 14.0 } else { 19.0 }, true, TEXT);
        self.tool(c, Spot::Home, "⌂", 21.0, true, TEXT);
        let url = t.entry().map(|e| &e.url);
        let marked = url.is_some_and(|u| {
            let s = u.to_string();
            self.marks.iter().any(|(m, _)| *m == s)
        });
        let can = url.is_some_and(|u| u.scheme != SCHEME);
        self.tool(c, Spot::Star, if marked { "★" } else { "☆" }, 19.0, can, if marked { YELLOW } else { TEXT_DIM });
        self.tool(c, Spot::Menu, "☰", 17.0, true, TEXT);
        // Bağlantının güvenliği
        let a = self.addr.rect;
        let ir = Rect::new(a.x - 25, a.y + 7, 18, 18);
        match t.url().map(|u| u.scheme.as_str()) {
            Some("https") => icons::draw(c, Icon::Lock, ir.x, ir.y, 18),
            Some("http") => glyph(c, ir, "⚠", 17.0, ORANGE),
            Some("file") => icons::draw(c, Icon::Folder, ir.x, ir.y, 18),
            _ => icons::draw(c, Icon::Globe, ir.x, ir.y, 18),
        }
        self.addr.paint(c);
        if loading {
            // Süresi bilinmeyen iş: gidip gelen çizgi
            let w = self.w / 4;
            let p = (time::uptime_ms() / 4 % (2 * self.w.max(1)) as u64) as i32;
            let x = if p < self.w { p } else { 2 * self.w - p } - w / 2;
            c.fill(Rect::new(x, TABS_H + BAR_H - 2, w, 2), ACCENT);
        }
    }

    fn draw_find(&mut self, c: &mut Canvas) {
        let top = self.h - FIND_H;
        c.fill(Rect::new(0, top, self.w, FIND_H), SURFACE_2);
        c.hline(0, top, self.w, BORDER_ACTIVE);
        self.find.paint(c);
        let (n, k) = self.doc().map_or((0, 0), |d| (d.marks.len(), d.mark));
        let some = n > 0;
        self.tool(c, Spot::FindPrev, "↑", 16.0, some, TEXT);
        self.tool(c, Spot::FindNext, "↓", 16.0, some, TEXT);
        self.tool(c, Spot::FindClose, "✕", 13.0, true, TEXT_DIM);
        let s = if some { format!("{} / {n}", k + 1) } else if self.find.text.is_empty() { larp::String::new() } else { dil!("bulunamadı", "not found").into() };
        let x = self.spot_rect(Spot::FindNext).right() + 12;
        fit(c, Rect::new(x, top, (self.w - 46 - x).max(0), FIND_H), &s, TEXT_DIM, Font::Regular);
    }
}

/// Katman içeriğinin kayması: kendi kaydırması ya da ekranda kalma payı
pub fn layer_scroll(d: &Doc, l: usize, page: f32, view: f32) -> (f32, f32) {
    let y = &d.page.layers[l];
    match &y.sticky {
        Some(s) => (0.0, -s.shift(page, view)),
        None => d.layer_scroll.get(&y.node).copied().unwrap_or((0.0, 0.0)),
    }
}

fn view<R>(d: &Doc, zoom: f32, area: Rect, scroll: (i32, i32), f: impl FnOnce(&View) -> R) -> R {
    let layers = |l: usize| layer_scroll(d, l, scroll.1 as f32 / zoom, area.h as f32 / zoom);
    let field_scroll = |i: usize| d.field_scroll.get(&i).copied().unwrap_or(0);
    f(&View {
        page: &d.page,
        zoom,
        area,
        scroll: (scroll.0 as f32 / zoom, scroll.1 as f32 / zoom),
        layers: &layers,
        fields: &d.fields,
        focus: d.caret,
        field_scroll: &field_scroll,
        selection: d.selection,
        marks: &d.marks,
        mark: d.mark,
        base: 0,
    })
}

/// Sayfa görüntüsünü `dy` piksel yukarı kaydırır; yeniden çizilecek şeridi döner.
fn shift(c: &mut Canvas, a: Rect, dy: i32) -> Rect {
    let a = a.intersect(&c.bounds());
    if dy.abs() >= a.h || a.is_empty() {
        return a;
    }
    let w = c.w as usize;
    let mut copy = |from: i32, to: i32| {
        let s = from as usize * w + a.x as usize;
        c.px.copy_within(s..s + a.w as usize, to as usize * w + a.x as usize);
    };
    if dy >= 0 {
        (a.y..a.bottom() - dy).for_each(|y| copy(y + dy, y));
        Rect::new(a.x, a.bottom() - dy, a.w, dy)
    } else {
        (a.y - dy..a.bottom()).rev().for_each(|y| copy(y + dy, y));
        Rect::new(a.x, a.y, a.w, -dy)
    }
}
