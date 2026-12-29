//! Yüklenmiş sayfa: içerik türünü belirleme, stil ve resimleri toplama,
//! yerleştirme ve sayfanın görünüm durumu (odak, seçim, kaydırma).

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use core::cell::Cell;

use gui::image::Image;
use gui::svg;
use gui::webview::{Caret, Fonts, Pictures, Point};
use larp::web::boxes::{self, Img};
use larp::web::flow::Flow;
use larp::web::form::{self, Field};
use larp::web::motion::{Motions, Moved, Step};
use larp::web::html::{self, DOCUMENT, Document, NONE, NodeId};
use larp::web::paint::{self, Page};
use larp::web::style::{self, Media, Picture, Sheet, Source, Style, Styles};
use larp::web::{charset, url::Url};
use larp::webnet::{Raw, escape, sniff};
use larp::{String, ToString, Vec, format};

use crate::ag::{self, Loaded};
use crate::betik::{self, Script, Surfaces};

/// Ölçeklenmiş resim önbelleği (piksel)
const SCALED_MAX: usize = 12 << 20;
/// Resim belleği (piksel); aşılınca yalnızca açık sayfanınkiler kalır
const STORE_MAX: usize = 24 << 20;
const IMPORT_DEPTH: usize = 4;

#[derive(Clone)]
pub enum Pic {
    Bitmap { img: Rc<Image>, w: f32, h: f32 },
    Movie(Rc<Movie>, f32, f32),
    Vector(Rc<Document>, NodeId),
}

/// Oynayan resim (GIF, WebP)
pub struct Movie {
    frames: Vec<Rc<Image>>,
    /// Karelerin bitiş anları (ms, baştan)
    ends: Vec<f64>,
    loops: u32,
    born: f64,
    /// En son çizilen kare
    drawn: Cell<usize>,
}

impl Movie {
    fn new(a: gui::image::Animation) -> Movie {
        let mut t = 0.0;
        let timed = a.frames.into_iter().map(|(i, ms)| {
            t += ms as f64;
            (Rc::new(i), t)
        });
        let (frames, ends) = timed.unzip();
        Movie { frames, ends, loops: a.loops, born: clock(), drawn: Cell::new(0) }
    }

    /// Şimdiki kare ve değişmesine kalan süre (oynatma bittiyse yok)
    fn now(&self) -> (usize, Option<f64>) {
        let last = self.ends.len() - 1;
        let (t, total) = (clock() - self.born, self.ends[last]);
        if self.loops != 0 && t >= total * self.loops as f64 {
            return (last, None);
        }
        let t = t % total;
        let i = self.ends.partition_point(|e| *e <= t).min(last);
        (i, Some(self.ends[i] - t))
    }

    pub fn first(&self) -> &Rc<Image> {
        &self.frames[0]
    }

    fn px(&self) -> usize {
        self.frames.iter().map(|f| f.px.len()).sum()
    }
}

impl From<Loaded> for Option<Pic> {
    fn from(l: Loaded) -> Option<Pic> {
        match l {
            Loaded::Bitmap { img, w, h } => Some(Pic::Bitmap { img: Rc::new(img), w: w as f32, h: h as f32 }),
            Loaded::Movie(a, w, h) => Some(Pic::Movie(Rc::new(Movie::new(a)), w as f32, h as f32)),
            Loaded::Vector(d) => {
                let n = svg::root(&d)?;
                Some(Pic::Vector(Rc::new(d), n))
            }
        }
    }
}

/// Bütün sekmelerin ortak resim ve stil belleği. Değer `None`: yüklenemedi.
#[derive(Default)]
pub struct Store {
    pub pictures: BTreeMap<String, Option<Pic>>,
    /// Adresleri mutlaklaştırılmış stil metinleri
    pub sheets: BTreeMap<String, Option<Rc<str>>>,
    scaled: BTreeMap<(String, i32, i32, u32), Rc<Image>>,
    scaled_px: usize,
}

impl Store {
    pub fn forget_scaled(&mut self) {
        self.scaled.clear();
        self.scaled_px = 0;
    }

    /// Sayfanın içindeki SVG'ler değişmiş olabilir.
    pub fn forget_inline(&mut self, id: u64) {
        let p = format!("{id}/");
        self.scaled.retain(|k, _| !k.0.starts_with(&p));
    }

    /// Resmin doğal boyutu. Dış: bilinmiyor; iç `None`: yüklenemedi.
    pub fn size(&self, url: &str) -> Option<Option<(f32, f32)>> {
        self.pictures.get(url).map(|p| p.as_ref().map(natural))
    }

    /// Betiğin çizeceği resim ve doğal boyutu; SVG'ler doğal boyutunda çizilir
    pub fn bitmap(&mut self, url: &str) -> Option<(Rc<Image>, f32, f32)> {
        let p = self.pictures.get(url)?.clone()?;
        let (w, h) = natural(&p);
        let (d, n) = match p {
            Pic::Bitmap { img, .. } => return Some((img, w, h)),
            // Tuvale çizilen hareketli resmin ilk karesidir
            Pic::Movie(m, ..) => return Some((m.first().clone(), w, h)),
            Pic::Vector(d, n) => (d, n),
        };
        let size = ((w + 0.5) as i32, (h + 0.5) as i32);
        let key = (url.to_string(), size.0, size.1, 0);
        let img = self.scaled.entry(key).or_insert_with(|| Rc::new(svg::render(&d, n, size.0, size.1, 0xff00_0000, None)));
        Some((img.clone(), w, h))
    }

    /// Adreslerden oynayan resimlerin olduğu ve karesi değişmiş olanlar; en yakın değişmeye kalan süre
    pub fn playing(&self, urls: &[String]) -> (Vec<String>, Option<f64>) {
        let (mut due, mut next) = (Vec::new(), None::<f64>);
        for u in urls {
            let Some(Some(Pic::Movie(m, ..))) = self.pictures.get(u) else { continue };
            let (i, left) = m.now();
            if i != m.drawn.get() {
                due.push(u.clone());
            }
            next = left.map(|l| next.map_or(l, |n| n.min(l))).or(next);
        }
        (due, next)
    }

    /// Bellek sınırı aşıldıysa `keep` dışındaki resimleri atar.
    pub fn trim(&mut self, keep: &[String]) {
        let used: usize = self.pictures.values().flatten().map(|p| match p {
            Pic::Bitmap { img, .. } => img.px.len(),
            Pic::Movie(m, ..) => m.px(),
            Pic::Vector(..) => 0,
        }).sum();
        if used > STORE_MAX {
            self.pictures.retain(|u, _| keep.contains(u));
            self.forget_scaled();
        }
        if self.sheets.len() > 200 {
            self.sheets.clear();
        }
    }
}

/// Bir sayfanın gördüğü resimler (satır içi SVG'ler sayfanın kendisindedir)
pub struct Shown<'a> {
    pub store: &'a mut Store,
    pub tree: &'a Rc<Document>,
    pub id: u64,
    pub surfaces: &'a Surfaces,
}

fn find(store: &Store, tree: &Rc<Document>, url: &str) -> Option<Pic> {
    match url.strip_prefix("svg:") {
        Some(n) => Some(Pic::Vector(tree.clone(), n.parse().ok()?)),
        None => store.pictures.get(url)?.clone(),
    }
}

fn natural(p: &Pic) -> (f32, f32) {
    match p {
        Pic::Bitmap { w, h, .. } | Pic::Movie(_, w, h) => (*w, *h),
        Pic::Vector(d, n) => svg::size(d, *n),
    }
}

impl Shown<'_> {
    /// `<canvas>`ın pikselleri
    fn surface(&self, url: &str) -> Option<Rc<Image>> {
        self.surfaces.borrow().get(&url.strip_prefix("canvas:")?.parse::<NodeId>().ok()?).cloned()
    }
}

impl Pictures for Shown<'_> {
    fn size(&self, url: &str) -> Option<(f32, f32)> {
        if let Some(i) = self.surface(url) {
            return Some((i.w as f32, i.h as f32));
        }
        find(self.store, self.tree, url).map(|p| natural(&p))
    }

    fn get(&mut self, url: &str, w: i32, h: i32, s: &style::Style) -> Option<Rc<Image>> {
        if let Some(i) = self.surface(url) {
            // İçeriği sürekli değişir, saklanmaz
            return Some(match (i.w, i.h) == (w, h) {
                true => i,
                false if s.pixelated => Rc::new(i.scaled_sharp(w, h)),
                false => Rc::new(i.scaled(w, h)),
            });
        }
        let p = find(self.store, self.tree, url)?;
        if let Pic::Bitmap { img, .. } = &p
            && (img.w, img.h) == (w, h)
        {
            return Some(img.clone());
        }
        let inline = url.starts_with("svg:");
        let tint = match &p {
            Pic::Vector(..) => s.color ^ s.fill.unwrap_or(0).rotate_left(7),
            Pic::Bitmap { .. } => s.pixelated as u32,
            Pic::Movie(m, ..) => {
                let i = m.now().0;
                m.drawn.set(i);
                s.pixelated as u32 | (i as u32) << 1
            }
        };
        let key = (if inline { format!("{}/{url}", self.id) } else { url.to_string() }, w, h, tint);
        if let Some(i) = self.store.scaled.get(&key) {
            return Some(i.clone());
        }
        let i = Rc::new(match &p {
            Pic::Bitmap { img, .. } if s.pixelated => img.scaled_sharp(w, h),
            Pic::Bitmap { img, .. } => img.scaled(w, h),
            Pic::Movie(m, ..) if s.pixelated => m.frames[m.drawn.get()].scaled_sharp(w, h),
            Pic::Movie(m, ..) => m.frames[m.drawn.get()].scaled(w, h),
            Pic::Vector(d, n) => svg::render(d, *n, w, h, s.color, s.fill),
        });
        if self.store.scaled_px > SCALED_MAX {
            self.store.forget_scaled();
        }
        self.store.scaled_px += i.px.len();
        self.store.scaled.insert(key, i.clone());
        Some(i)
    }
}

/// Canlandırmaların saati (ms)
fn clock() -> f64 {
    larp::time::monotonic_ns() as f64 / 1e6
}

struct Parsed {
    view: (f32, f32),
    base: Url,
    sources: Vec<Source>,
    /// Gelmiş olan dış dosyaların sayısı
    ready: usize,
    ua: Sheet,
    own: Sheet,
}

pub struct Doc {
    pub id: u64,
    pub url: Url,
    pub base: Url,
    pub title: String,
    pub tree: Rc<Document>,
    pub fields: Vec<Field>,
    /// `<canvas>` yüzeyleri
    pub surfaces: Surfaces,
    pub source: Vec<u8>,
    pub content_type: String,
    pub info: Vec<(String, String)>,
    /// `<meta refresh>`: (saniye, hedef)
    pub refresh: Option<(u32, Url)>,
    pub icon: Option<String>,
    pub page: Page,
    pub links: Vec<Option<Url>>,
    /// Sayfanın istediği bütün resimler
    pub pictures: Vec<String>,
    /// Sayfanın istediği bütün stil dosyaları
    pub sheets: Vec<String>,
    styles: Option<Styles>,
    /// Ayrıştırılmış stil dosyaları ve kaynakları: belge değişse de aynıysa yeniden kullanılır
    sheet: Option<Parsed>,
    /// `:target` için aranmış çıpa
    pub targeted: Option<String>,
    pub motions: Motions,
    media: (f32, f32),
    /// Sayfanın betikleri (varsa)
    pub script: Option<alloc::boxed::Box<Script>>,
    /// Betikler çalışır: `<noscript>` gizlenir
    scripting: bool,
    /// Betiklere en son bildirilen odak
    pub told: Option<NodeId>,
    /// En az bir kez yerleştirildi
    pub laid: bool,

    // Görünüm durumu
    pub caret: Option<Caret>,
    /// Klavyeyle odaklanan bağlantı ya da alan
    pub focus: Option<boxes::Target>,
    pub field_scroll: BTreeMap<usize, i32>,
    pub layer_scroll: BTreeMap<NodeId, (f32, f32)>,
    pub selection: Option<(Point, Point)>,
    pub marks: Vec<(Point, Point)>,
    pub mark: usize,
}

pub fn empty_page() -> Page {
    Page { width: 0.0, height: 0.0, draws: Vec::new(), layers: alloc::vec![Default::default()], canvas: None, places: BTreeMap::new() }
}

const PICTURE_CSS: &str = "<style>html{background:#16171b}body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center}img{max-width:100%}</style>";

impl Doc {
    /// Gösterilemeyen türlerde `Err(raw)` döner (kaydetmek için).
    pub fn load(id: u64, raw: Raw, store: &mut Store, scripts: bool) -> Result<Doc, Raw> {
        let ty = sniff(&raw.content_type, &raw.body);
        let label = charset::from_content_type(&raw.content_type);
        let html = matches!(ty.as_str(), "text/html" | "application/xhtml+xml");
        let text = ty != "image/svg+xml" && (ty.starts_with("text/") || ty.ends_with("+xml") || ty.ends_with("+json")) || matches!(ty.as_str(), "application/json" | "application/xml" | "application/javascript" | "application/x-sh");
        let src = if html {
            charset::decode(&raw.body, label, true)
        } else if text {
            format!("<title>{}</title><style>pre{{white-space:pre-wrap;overflow-wrap:anywhere}}</style><pre>\n{}</pre>", escape(&raw.url.file_name()), escape(&charset::decode(&raw.body, label, false)))
        } else if ty.starts_with("image/") {
            let Some(p) = ag::decode(&raw.body).and_then(Option::<Pic>::from) else { return Err(raw) };
            let (w, h) = natural(&p);
            let u = raw.url.without_fragment().to_string();
            let s = format!("<title>{} ({w} × {h})</title>{PICTURE_CSS}<img src=\"{}\">", escape(&raw.url.file_name()), escape(&u));
            store.pictures.insert(u, Some(p));
            s
        } else {
            return Err(raw);
        };
        let scripts = scripts && html && raw.url.scheme != crate::SCHEME;
        let tree = html::parse_with(&src, html::Options { scripting: scripts, ..Default::default() });
        let base = tree.base_href().and_then(|h| raw.url.join(h)).filter(|b| b.is_http() || b.scheme == raw.url.scheme).unwrap_or_else(|| raw.url.clone());
        let refresh = tree.refresh().filter(|_| html).and_then(|(s, to)| Some((s, base.join(&to)?))).filter(|(_, to)| !to.same_document(&raw.url));
        let title = tree.title().unwrap_or_else(|| if raw.url.scheme == "file" { raw.url.file_path() } else { raw.url.to_string() });
        let icon = (0..tree.nodes.len())
            .find(|&n| tree.tag(n) == "link" && tree.attr(n, "rel").is_some_and(|r| r.split_ascii_whitespace().any(|r| r.eq_ignore_ascii_case("icon"))) && tree.attr(n, "href").is_some_and(|h| !h.contains(".ico")))
            .and_then(|n| base.join(tree.attr(n, "href")?))
            .map(|u| u.to_string());
        Ok(Doc {
            id,
            fields: form::collect(&tree),
            title,
            base,
            tree: Rc::new(tree),
            refresh,
            icon,
            url: raw.url,
            source: raw.body,
            content_type: if raw.content_type.is_empty() { ty } else { raw.content_type },
            info: raw.info,
            page: empty_page(),
            links: Vec::new(),
            pictures: Vec::new(),
            sheets: Vec::new(),
            styles: None,
            sheet: None,
            targeted: None,
            motions: Motions::default(),
            media: (0.0, 0.0),
            script: None,
            surfaces: Default::default(),
            scripting: scripts,
            told: None,
            laid: false,
            caret: None,
            focus: None,
            field_scroll: BTreeMap::new(),
            layer_scroll: BTreeMap::new(),
            selection: None,
            marks: Vec::new(),
            mark: 0,
        })
    }

    /// Stiller yeniden hesaplansın (yeni stil dosyası, değişen belge).
    pub fn restyle(&mut self) {
        self.styles = None;
    }

    /// Canlandırmaları şimdiye getirir. `Some(false)`: yalnızca çizim değişti,
    /// `Some(true)`: yeniden yerleştirilmeli
    pub fn advance(&mut self) -> Option<bool> {
        let (moved, place) = match self.motions.advance(clock()) {
            Step::Idle => return None,
            Step::Full => {
                self.restyle();
                return Some(true);
            }
            Step::Draw(m) => (m, false),
            Step::Patch(m) => (m, true),
        };
        let Some(styles) = &mut self.styles else { return Some(true) };
        let mut all = moved;
        for i in 0..all.len() {
            let (n, part) = all[i].key;
            let (old, new) = (all[i].old.color, all[i].new.color);
            styles.put(all[i].key, all[i].new.clone());
            if part != 0 || old == new {
                continue;
            }
            // Yazı rengini kalıtanlar da onunla değişir
            for k in self.tree.descendants(n) {
                let own = styles.nodes[k].clone().map(|s| ((k, 0), s));
                let extra = [(1, &styles.before), (2, &styles.after)].into_iter().filter_map(|(p, m)| m.get(&k).map(|s| ((k, p), s.clone())));
                let kids: Vec<_> = own.into_iter().chain(extra).filter(|(key, s)| key.0 != n && s.color == old).collect();
                for (key, old) in kids {
                    let mut s = (*old).clone();
                    s.color = new;
                    let new = Rc::new(s);
                    styles.put(key, new.clone());
                    all.push(Moved { key, old, new });
                }
            }
        }
        Some(place || !self.page.restyle(&all))
    }

    /// Etkileşim durumlarını yazar; görünüm değişebilecekse `true`
    pub fn set_states(&mut self, new: html::States) -> bool {
        let old = self.tree.states;
        if old == new {
            return false;
        }
        // Zincirlerin yalnızca birinde olan öğelerin durumu değişmiştir
        let mut nodes: Vec<NodeId> = Vec::new();
        for (a, b) in [(old.hover, new.hover), (old.active, new.active), (old.focus, new.focus)] {
            for (x, y) in [(a, b), (b, a)] {
                let mut n = x;
                while n < self.tree.nodes.len() && !self.tree.within(n, y) {
                    nodes.push(n);
                    n = self.tree.nodes[n].parent;
                }
            }
        }
        // Odağın, halkanın ve çıpanın kendisi içinde olunan zincirde de değişmiş olabilir
        if (old.focus, old.ring, old.target) != (new.focus, new.ring, new.target) {
            nodes.extend([old.focus, new.focus, old.target, new.target].into_iter().filter(|n| *n < self.tree.nodes.len()));
        }
        let hit = self.sheet.as_ref().is_some_and(|p| p.own.reacts(&self.tree, &nodes) || p.ua.reacts(&self.tree, &nodes));
        self.tree_mut().states = new;
        if hit {
            self.restyle();
        }
        hit
    }

    /// Çıpanın gösterdiği öğe
    pub fn target(&self) -> NodeId {
        let f = self.url.fragment.as_deref().filter(|f| !f.is_empty());
        f.and_then(|f| self.tree.descendants(DOCUMENT).find(|&n| self.tree.attr(n, "id") == Some(f))).unwrap_or(NONE)
    }

    /// Bir stil metnini, önce onun `@import` ettiklerini ekleyerek katar.
    fn add_sheet(sheet: &mut Sheet, wanted: &mut Vec<String>, css: &str, base: &Url, media: &Media, store: &Store, depth: usize) {
        if css.contains("@import") && depth < IMPORT_DEPTH {
            for i in Sheet::parse(css, media).imports {
                if let Some(u) = base.join(&i) {
                    Self::link_sheet(sheet, wanted, u, media, store, depth + 1);
                }
            }
        }
        if css.contains("@font-face") {
            sheet.add(&style::absolute_urls(css, base), media);
        } else {
            sheet.add(css, media);
        }
    }

    /// Sayfanın `@font-face` aileleri
    pub fn font_names(&self) -> larp::web::fonts::Names {
        self.sheet.as_ref().map(|s| s.own.fonts.clone()).unwrap_or_default()
    }

    fn link_sheet(sheet: &mut Sheet, wanted: &mut Vec<String>, u: Url, media: &Media, store: &Store, depth: usize) {
        let key = u.without_fragment().to_string();
        if let Some(Some(css)) = store.sheets.get(&key) {
            Self::add_sheet(sheet, wanted, css, &u, media, store, depth);
        }
        if !wanted.contains(&key) {
            wanted.push(key);
        }
    }

    /// Betik çalıştırmak gerekiyor mu
    pub fn needs_script(&self) -> bool {
        betik::needed(&self.tree)
    }

    pub fn tree_mut(&mut self) -> &mut Document {
        Rc::make_mut(&mut self.tree)
    }

    /// Alanlardaki değerleri ağaca yazar; `:checked` kuralları ve betikler oradan okur.
    pub fn store_fields(&mut self) {
        form::store(Rc::make_mut(&mut self.tree), &self.fields);
    }

    pub fn style(&self, n: NodeId) -> Option<Rc<Style>> {
        self.styles.as_ref()?.nodes.get(n)?.clone()
    }

    pub fn pseudo(&self, n: NodeId, after: bool) -> Option<Rc<Style>> {
        let s = self.styles.as_ref()?;
        if after { s.after.get(&n) } else { s.before.get(&n) }.cloned()
    }

    pub fn field_of(&self, n: NodeId) -> Option<usize> {
        self.fields.iter().position(|f| f.node == n)
    }

    /// Düğümün içinde bulunduğu bağlantı
    fn link_of(&self, mut n: NodeId) -> Option<NodeId> {
        while n != NONE {
            if matches!(self.tree.tag(n), "a" | "area") {
                return Some(n);
            }
            n = self.tree.nodes[n].parent;
        }
        None
    }

    /// Tarayıcının odakladığı öğe
    pub fn focus_node(&self) -> Option<NodeId> {
        match self.focus? {
            t @ boxes::Target::Link(_) => self.page.draws.iter().find(|d| d.target == Some(t)).and_then(|d| self.link_of(d.node)),
            boxes::Target::Field(i) => self.fields.get(i as usize).map(|f| f.node),
            boxes::Target::Toggle(_) => None,
        }
    }

    /// Bağlantı düğümünün çizimdeki hedefi
    pub fn link_target(&self, n: NodeId) -> Option<boxes::Target> {
        self.page.draws.iter().filter(|d| matches!(d.target, Some(boxes::Target::Link(_)))).find(|d| self.link_of(d.node) == Some(n))?.target
    }

    /// Ağaç ya da alan değerleri değişti: alanlar yeniden toplanır, imleç ve
    /// kaydırmalar öğeleriyle birlikte taşınır.
    pub fn recollect(&mut self) {
        let node = |i: usize| self.fields.get(i).map(|f| f.node);
        let caret = self.caret.and_then(|c| Some((node(c.field)?, c)));
        let focus = if let Some(boxes::Target::Field(i)) = self.focus { Some(node(i as usize)) } else { None };
        let scrolls: Vec<(NodeId, i32)> = self.field_scroll.iter().filter_map(|(i, y)| Some((node(*i)?, *y))).collect();
        self.fields = form::collect(&self.tree);
        self.caret = caret.and_then(|(n, mut c)| {
            c.field = self.field_of(n)?;
            let v = &self.fields[c.field].value;
            let fit = |mut at: usize| {
                at = at.min(v.len());
                while !v.is_char_boundary(at) {
                    at -= 1;
                }
                at
            };
            (c.at, c.anchor) = (fit(c.at), fit(c.anchor));
            self.fields[c.field].is_editable_text().then_some(c)
        });
        if let Some(n) = focus {
            self.focus = n.and_then(|n| self.field_of(n)).map(|i| boxes::Target::Field(i as u32));
        }
        self.field_scroll = scrolls.into_iter().filter_map(|(n, y)| Some((self.field_of(n)?, y))).collect();
    }

    /// Belge aynı kalırken adresi değişti; göreli bağlantılar da değiştiyse `true`
    pub fn move_to(&mut self, url: Url) -> bool {
        let base = self.tree.base_href().and_then(|h| url.join(h)).unwrap_or_else(|| url.clone());
        let moved = !base.same_document(&self.base);
        self.base = base;
        self.url = url;
        moved
    }

    /// Bekleyen stil dosyası var mı
    pub fn waits_for_sheets(&self, store: &Store) -> bool {
        self.sheets.iter().any(|u| !store.sheets.contains_key(u))
    }

    /// Sayfayı `view` (CSS pikseli) genişliğinde yerleştirir.
    pub fn layout(&mut self, view: (f32, f32), zoom: f32, store: &Store) {
        let media = Media { width: view.0, height: view.1 };
        if self.styles.is_none() || self.media != view {
            let sources = style::sources(&self.tree, &media);
            let ready = |l: &[String]| l.iter().filter(|u| store.sheets.contains_key(*u)).count();
            let fresh = self.sheet.as_ref().is_some_and(|p| p.view == view && p.base == self.base && p.sources == sources && p.ready == ready(&self.sheets));
            if !fresh {
                let mut own = Sheet::default();
                if self.scripting {
                    own.add("noscript{display:none!important}", &media);
                }
                let mut wanted = Vec::new();
                for s in &sources {
                    match s {
                        Source::Inline(css) => Self::add_sheet(&mut own, &mut wanted, css, &self.base, &media, store, 0),
                        Source::Link(h) => {
                            if let Some(u) = self.base.join(h) {
                                Self::link_sheet(&mut own, &mut wanted, u, &media, store, 0);
                            }
                        }
                    }
                }
                self.motions.quiet = true;
                self.sheet = Some(Parsed { view, base: self.base.clone(), sources, ready: ready(&wanted), ua: style::user_agent(&media), own });
                self.sheets = wanted;
            }
            let Some(p) = &self.sheet else { return };
            let senses = p.own.senses() || p.ua.senses();
            if self.tree.senses != senses {
                Rc::make_mut(&mut self.tree).senses = senses;
            }
            self.motions.now = clock();
            self.styles = Some(style::compute_at(&self.tree, &p.ua, &p.own, media, Some(&mut self.motions)));
            self.media = view;
        }
        // Bağlantı odağı ve yazı seçimi yeni yerleşimde aynı öğelerde kalsın
        let link = self.focus.filter(|f| matches!(f, boxes::Target::Link(_))).map(|_| self.focus_node());
        let words = |p: &Page, i: usize| if let Some(paint::Item::Text { text, .. }) = p.draws.get(i).map(|d| &d.item) { Some(text.clone()) } else { None };
        let chosen = self.selection.map(|s| (s, words(&self.page, s.0.0), words(&self.page, s.1.0)));
        let Some(styles) = &self.styles else { return };
        let size = |u: &str| match u.starts_with("svg:") || store.pictures.contains_key(u) {
            true => find(store, &self.tree, u).map_or(Img::Failed, |p| {
                let (w, h) = natural(&p);
                Img::Size(w, h)
            }),
            false => Img::Loading,
        };
        let tree = boxes::build(&boxes::Input { doc: &self.tree, styles, base: &self.base, fields: &self.fields, image: &size });
        let fonts = Fonts { zoom };
        let root = Flow::new(&fonts, &self.fields, view, tree.blocks).run(&tree.root);
        self.page = paint::paint(&self.tree, &root, view);
        self.links = tree.links;
        self.pictures = tree.pictures;
        let all = styles.nodes.iter().flatten().chain(styles.before.values()).chain(styles.after.values()).chain(core::iter::once(&styles.html));
        for s in all {
            for l in s.layers.iter() {
                if let Picture::Url(u) = &l.picture
                    && !self.pictures.contains(u)
                {
                    self.pictures.push(u.clone());
                }
            }
        }
        self.selection = chosen.filter(|(s, a, b)| a.is_some() && words(&self.page, s.0.0) == *a && words(&self.page, s.1.0) == *b).map(|c| c.0);
        if let Some(n) = link {
            self.focus = n.and_then(|n| self.link_target(n));
        }
        self.laid = true;
        self.marks.clear();
    }

    /// `<details>` düğümünü açar ya da kapar.
    pub fn toggle(&mut self, n: NodeId) {
        let tree = self.tree_mut();
        if let html::Kind::Element { attrs, .. } = &mut tree.nodes[n].kind {
            match attrs.iter().position(|(k, _)| k == "open") {
                Some(i) => drop(attrs.remove(i)),
                None => attrs.push(("open".to_string(), String::new())),
            }
        }
        self.restyle();
    }

    /// Çıpanın sayfadaki yüksekliği
    pub fn anchor(&self, name: &str) -> Option<f32> {
        let t = &self.tree;
        let n = t.descendants(DOCUMENT).find(|&n| t.attr(n, "id") == Some(name)).or_else(|| t.descendants(DOCUMENT).find(|&n| t.tag(n) == "a" && t.attr(n, "name") == Some(name)))?;
        // Kutusu olmayan boş çıpa: sonraki kutulu düğüm
        self.page.places.get(&n).or_else(|| self.page.places.range(n..).next().map(|p| p.1)).map(|p| p.r.y)
    }

    pub fn is_internal(&self) -> bool {
        self.url.scheme == crate::SCHEME
    }
}
