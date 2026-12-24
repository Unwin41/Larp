//! Yüklenmiş belge: içerik türünü belirleme, ayrıştırma ve yerleştirme.

use alloc::collections::BTreeMap;

use gui::image::{self, Image};
use larp::web::css::Sheet;
use larp::web::form::{self, Field};
use larp::web::html::{self, Document};
use larp::web::layout::{self, Options, Page};
use larp::web::{charset, url::Url};
use larp::{String, ToString, Vec, format, fs};

/// Gövdesi olan her kaynak (ağ, dosya, iç sayfa) buna çevrilir.
pub struct Raw {
    pub url: Url,
    pub content_type: String,
    pub body: Vec<u8>,
    /// Bilgi sayfasında gösterilecek ayrıntılar
    pub info: Vec<(String, String)>,
}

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

pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '&' => o.push_str("&amp;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
    }
    o
}

/// Dosya adından içerik türü
pub fn type_by_name(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" | "xhtml" => "text/html",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "bmp" => "image/bmp",
        _ => "",
    }
}

/// Bildirilmemiş ya da genel bir türü içeriğe bakarak belirler.
fn sniff(declared: &str, data: &[u8]) -> String {
    let bare = declared.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !matches!(bare.as_str(), "" | "application/octet-stream" | "unknown/unknown" | "*/*") {
        return bare;
    }
    let ty = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if data.starts_with(b"BM") && data.len() > 54 {
        "image/bmp"
    } else {
        let head = &data[..data.len().min(1024)];
        let start = String::from_utf8_lossy(head).trim_start_matches('\u{feff}').trim_start().to_ascii_lowercase();
        if ["<!doctype html", "<html", "<head", "<body", "<title", "<!--"].iter().any(|p| start.starts_with(p)) {
            "text/html"
        } else if head.iter().any(|&b| b == 0 || b < 9) {
            "application/octet-stream"
        } else {
            "text/plain"
        }
    };
    ty.to_string()
}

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
                    let note = format!("{} × {} piksel, {} KB", img.w, img.h, raw.body.len().div_ceil(1024));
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
                let note = format!("<p>[Sayfa {secs} saniye sonra şuraya yönlendiriyor: <a href=\"{0}\">{0}</a>]</p>", escape(&to.to_string()));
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

/// `file:` adresini okur; dizinler için liste üretir.
pub fn read_file(url: &Url) -> Result<Raw, String> {
    let path = url.file_path();
    let err = |e: larp::Error| format!("{path}: {e}");
    if fs::is_dir(&path) {
        let mut entries = fs::read_dir(&path).map_err(err)?;
        entries.retain(|e| e.name != "." && e.name != "..");
        entries.sort_by(|a, b| b.is_dir().cmp(&a.is_dir()).then_with(|| a.name.cmp(&b.name)));
        let mut h = format!("<title>{0}</title><h1>{0}</h1><table>", escape(&path));
        let mut row = |full: &str, name: &str, size: &str| {
            let href = Url::from_user(full).map(|u| u.to_string()).unwrap_or_default();
            h.push_str(&format!("<tr><td><a href=\"{}\">{}</a><td align=right>{size}", escape(&href), escape(name)));
        };
        if path != "/" {
            row(&fs::join(&path, ".."), "../", "");
        }
        for e in &entries {
            let full = fs::join(&path, &e.name);
            if e.is_dir() {
                row(&full, &format!("{}/", e.name), "dizin");
            } else {
                row(&full, &e.name, &fs::metadata(&full).map(|m| format!("{} bayt", m.size)).unwrap_or_default());
            }
        }
        h.push_str("</table>");
        return Ok(Raw { url: url.clone(), content_type: "text/html; charset=utf-8".to_string(), body: h.into_bytes(), info: Vec::new() });
    }
    let size = fs::metadata(&path).map_err(err)?.size;
    if size > 32 << 20 {
        return Err(format!("{path}: dosya çok büyük"));
    }
    let body = fs::read(&path).map_err(err)?;
    Ok(Raw { url: url.clone(), content_type: type_by_name(&path).to_string(), body, info: Vec::new() })
}
