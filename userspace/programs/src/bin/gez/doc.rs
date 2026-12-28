//! Yüklenmiş belge: içerik türünü belirleme, ayrıştırma ve yerleştirme.

use larp::dil;
use alloc::collections::BTreeMap;

use gui::image::{self, Image};
use larp::web::css::Sheet;
use larp::web::form::{self, Field};
use larp::web::html::{self, Document};
use larp::web::layout::{self, Options, Page};
use larp::web::{charset, url::Url};
use larp::webnet::{Raw, escape, sniff};
use larp::{String, ToString, Vec, format};

pub struct Doc {
    pub url: Url,
    pub base: Url,
    pub title: String,
    pub tree: Document,
    sheet: Sheet,
    sheet_width: usize,
    pub fields: Vec<Field>,
    pub source: Vec<u8>,
    pub content_type: String,
    pub info: Vec<(String, String)>,
    /// Hemen (0 sn) yönlendiren sayfa
    pub redirect: Option<Url>,
    pub page: Page,
}

pub type Images = BTreeMap<String, Option<Image>>;

/// Terminalde gösterilemeyecek kadar büyük resmi küçültür (bellek için).
pub fn shrink(i: Image) -> Image {
    if i.w > 1024 { i.scaled(1024, (i.h * 1024 / i.w).max(1)) } else { i }
}

impl Doc {
    /// Gösterilemeyen türlerde `Err(raw)` döner (kaydetmek için).
    pub fn load(raw: Raw, images: &mut Images) -> Result<Doc, Raw> {
        let ty = sniff(&raw.content_type, &raw.body);
        let label = charset::from_content_type(&raw.content_type);
        let html = matches!(ty.as_str(), "text/html" | "application/xhtml+xml");
        let text = ty.starts_with("text/") || ty.ends_with("+xml") && ty != "image/svg+xml" || ty.ends_with("+json") || matches!(ty.as_str(), "application/json" | "application/xml" | "application/javascript" | "application/x-sh" | "image/svg+xml");
        let src = if html {
            charset::decode(&raw.body, label, true)
        } else if text {
            format!("<pre>\n{}</pre>", escape(&charset::decode(&raw.body, label, false)))
        } else if ty.starts_with("image/") {
            match image::decode(&raw.body) {
                Ok(img) => {
                    let note = dil!(format!("{} × {} piksel, {} KB" => "{} × {} pixels, {} KB", img.w, img.h, raw.body.len().div_ceil(1024)));
                    let u = raw.url.without_fragment().to_string();
                    let s = format!("<title>{}</title><img src=\"{}\"><p>{note}</p>", escape(&raw.url.file_name()), escape(&u));
                    images.insert(u, Some(shrink(img)));
                    s
                }
                Err(_) => return Err(raw),
            }
        } else {
            return Err(raw);
        };
        let mut tree = html::parse(&src);
        let base = tree.base_href().and_then(|h| raw.url.join(h)).filter(|b| b.is_http() || b.scheme == raw.url.scheme).unwrap_or_else(|| raw.url.clone());
        let mut redirect = None;
        if let Some((secs, to)) = tree.refresh().filter(|_| html)
            && let Some(to) = base.join(&to)
            && !to.same_document(&raw.url)
        {
            if secs == 0 {
                redirect = Some(to);
            } else {
                // Bekleyen yönlendirme kendiliğinden izlenmez, sayfanın başında bağlantı olur
                let note = dil!(format!("<p>[Sayfa {secs} saniye sonra şuraya yönlendiriyor: <a href=\"{0}\">{0}</a>]</p>" => "<p>[In {secs} seconds the page redirects to: <a href=\"{0}\">{0}</a>]</p>", escape(&to.to_string())));
                tree = html::parse(&(note + &src));
            }
        }
        let title = tree.title().unwrap_or_else(|| if raw.url.scheme == "file" { raw.url.file_path() } else { raw.url.to_string() });
        Ok(Doc {
            fields: form::collect(&tree),
            sheet: Sheet::default(),
            sheet_width: 0,
            title,
            base,
            tree,
            redirect,
            url: raw.url,
            source: raw.body,
            content_type: if raw.content_type.is_empty() { ty } else { raw.content_type },
            info: raw.info,
            page: Page::default(),
        })
    }

    pub fn layout(&mut self, width: usize, view: &View, images: &Images) {
        if view.styles && self.sheet_width != width {
            // Ortam sorguları için bir hücre 8 piksel sayılır
            self.sheet = Sheet::from_document(&self.tree, width as u32 * 8);
            self.sheet_width = width;
        }
        // Resmin kendi sayfası, resimler kapalıyken de resmi gösterir
        let own = self.url.without_fragment().to_string();
        let size = |u: &str| if view.images || u == own { images.get(u).and_then(|i| i.as_ref()).map(|i| (i.w as usize, i.h as usize)) } else { None };
        self.page = layout::layout(&self.tree, &self.sheet, &Options { width, base: &self.base, fields: &self.fields, styles: view.styles, numbers: view.numbers, picture_size: &size });
    }

    pub fn is_secure(&self) -> bool {
        self.url.scheme == "https"
    }
}

/// Görünüm ayarları
pub struct View {
    pub styles: bool,
    pub numbers: bool,
    pub images: bool,
    /// Satırlar ekranın tamamını kullansın
    pub wide: bool,
}
