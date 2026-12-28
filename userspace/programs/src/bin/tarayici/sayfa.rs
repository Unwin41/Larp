//! Yüklenmiş sayfa: içerik türünü belirleme, stil ve resimleri toplama,
//! yerleştirme ve sayfanın görünüm durumu (odak, seçim, kaydırma).

use alloc::collections::BTreeMap;
use alloc::rc::Rc;

use gui::image::Image;
use gui::svg;
use gui::webview::{Caret, Fonts, Pictures, Point};
use larp::web::boxes::{self, Img};
use larp::web::flow::Flow;
use larp::web::form::{self, Field};
use larp::web::html::{self, Document, NodeId};
use larp::web::paint::{self, Page};
use larp::web::style::{self, Media, Picture, Sheet, Source, Styles};
use larp::web::{charset, url::Url};
use larp::webnet::{Raw, escape, sniff};
use larp::{String, ToString, Vec, format};

use crate::ag::{self, Loaded};

/// Ölçeklenmiş resim önbelleği (piksel)
const SCALED_MAX: usize = 12 << 20;
/// Resim belleği (piksel); aşılınca yalnızca açık sayfanınkiler kalır
const STORE_MAX: usize = 24 << 20;
const IMPORT_DEPTH: usize = 4;

#[derive(Clone)]
pub enum Pic {
    Bitmap { img: Rc<Image>, w: f32, h: f32 },
    Vector(Rc<Document>, NodeId),
}

impl From<Loaded> for Option<Pic> {
    fn from(l: Loaded) -> Option<Pic> {
        match l {
            Loaded::Bitmap { img, w, h } => Some(Pic::Bitmap { img: Rc::new(img), w: w as f32, h: h as f32 }),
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

    /// Bellek sınırı aşıldıysa `keep` dışındaki resimleri atar.
    pub fn trim(&mut self, keep: &[String]) {
        let used: usize = self.pictures.values().flatten().map(|p| if let Pic::Bitmap { img, .. } = p { img.px.len() } else { 0 }).sum();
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
}

fn find(store: &Store, tree: &Rc<Document>, url: &str) -> Option<Pic> {
    match url.strip_prefix("svg:") {
        Some(n) => Some(Pic::Vector(tree.clone(), n.parse().ok()?)),
        None => store.pictures.get(url)?.clone(),
    }
}

fn natural(p: &Pic) -> (f32, f32) {
    match p {
        Pic::Bitmap { w, h, .. } => (*w, *h),
        Pic::Vector(d, n) => svg::size(d, *n),
    }
}

impl Pictures for Shown<'_> {
    fn size(&self, url: &str) -> Option<(f32, f32)> {
        find(self.store, self.tree, url).map(|p| natural(&p))
    }

    fn get(&mut self, url: &str, w: i32, h: i32, s: &style::Style) -> Option<Rc<Image>> {
        let p = find(self.store, self.tree, url)?;
        if let Pic::Bitmap { img, .. } = &p
            && (img.w, img.h) == (w, h)
        {
            return Some(img.clone());
        }
        let inline = url.starts_with("svg:");
        let tint = if matches!(p, Pic::Vector(..)) { s.color ^ s.fill.unwrap_or(0).rotate_left(7) } else { 0 };
        let key = (if inline { format!("{}/{url}", self.id) } else { url.to_string() }, w, h, tint);
        if let Some(i) = self.store.scaled.get(&key) {
            return Some(i.clone());
        }
        let i = Rc::new(match &p {
            Pic::Bitmap { img, .. } => img.scaled(w, h),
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

pub struct Doc {
    pub id: u64,
    pub url: Url,
    pub base: Url,
    pub title: String,
    pub tree: Rc<Document>,
    pub fields: Vec<Field>,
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
    media: (f32, f32),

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

fn empty_page() -> Page {
    Page { width: 0.0, height: 0.0, draws: Vec::new(), layers: alloc::vec![Default::default()], canvas: None, places: BTreeMap::new() }
}

const PICTURE_CSS: &str = "<style>html{background:#16171b}body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center}img{max-width:100%}</style>";

impl Doc {
    /// Gösterilemeyen türlerde `Err(raw)` döner (kaydetmek için).
    pub fn load(id: u64, raw: Raw, store: &mut Store) -> Result<Doc, Raw> {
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
        let tree = html::parse(&src);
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
            media: (0.0, 0.0),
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

    /// Bir stil metnini, önce onun `@import` ettiklerini ekleyerek katar.
    fn add_sheet(sheet: &mut Sheet, wanted: &mut Vec<String>, css: &str, base: &Url, media: &Media, store: &Store, depth: usize) {
        if css.contains("@import") && depth < IMPORT_DEPTH {
            for i in Sheet::parse(css, media).imports {
                if let Some(u) = base.join(&i) {
                    Self::link_sheet(sheet, wanted, u, media, store, depth + 1);
                }
            }
        }
        sheet.add(css, media);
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

    /// Bekleyen stil dosyası var mı
    pub fn waits_for_sheets(&self, store: &Store) -> bool {
        self.sheets.iter().any(|u| !store.sheets.contains_key(u))
    }

    /// Sayfayı `view` (CSS pikseli) genişliğinde yerleştirir.
    pub fn layout(&mut self, view: (f32, f32), zoom: f32, store: &Store) {
        let media = Media { width: view.0, height: view.1 };
        if self.styles.is_none() || self.media != view {
            let mut sheet = Sheet::default();
            let mut wanted = Vec::new();
            for s in style::sources(&self.tree, &media) {
                match s {
                    Source::Inline(css) => Self::add_sheet(&mut sheet, &mut wanted, &css, &self.base, &media, store, 0),
                    Source::Link(h) => {
                        if let Some(u) = self.base.join(&h) {
                            Self::link_sheet(&mut sheet, &mut wanted, u, &media, store, 0);
                        }
                    }
                }
            }
            self.sheets = wanted;
            self.styles = Some(style::compute(&self.tree, &style::user_agent(&media), &sheet, media));
            self.media = view;
        }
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
        // Yeniden yerleşen yazıda eski konumlar geçersizdir
        self.selection = None;
        self.marks.clear();
    }

    /// `<details>` düğümünü açar ya da kapar.
    pub fn toggle(&mut self, n: NodeId) {
        let tree = Rc::make_mut(&mut self.tree);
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
        let n = (0..t.nodes.len()).find(|&n| t.attr(n, "id") == Some(name)).or_else(|| (0..t.nodes.len()).find(|&n| t.tag(n) == "a" && t.attr(n, "name") == Some(name)))?;
        // Kutusu olmayan boş çıpa: sonraki kutulu düğüm
        self.page.places.get(&n).or_else(|| self.page.places.range(n..).next().map(|p| p.1)).map(|p| p.r.y)
    }

    pub fn is_internal(&self) -> bool {
        self.url.scheme == crate::SCHEME
    }
}
