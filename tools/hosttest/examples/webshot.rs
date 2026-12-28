//! Bir HTML dosyasını Larp'ın sayfa motoruyla ana makinede PNG'ye çizer:
//! `cargo run --release --target <ana makine> --example webshot -- sayfa.html çıktı.png [genişlik] [yükseklik] [yakınlaştırma]`
//!
//! Yükseklik 0 ise bütün sayfa çizilir. Göreli stil ve resim dosyaları
//! sayfanın dizininden okunur; ağ kullanılmaz.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use larp_hosttest::gfx::{Canvas, Rect};
use larp_hosttest::image::{self, Image};
use larp_hosttest::web::boxes::{self, Img};
use larp_hosttest::web::style::{self, Media, Source};
use larp_hosttest::svg;
use larp_hosttest::web::{charset, flow, form, html, paint, url::Url};
use larp_hosttest::webview::{Fonts, Pictures, View};

struct Files {
    base: Url,
    found: HashMap<String, Option<Picture>>,
    doc: Rc<html::Document>,
}

enum Picture {
    Bitmap(Rc<Image>),
    Vector(Rc<html::Document>, html::NodeId),
}

impl Files {
    fn load(&mut self, url: &str) {
        let vector = |doc: Rc<html::Document>| svg::root(&doc).map(|n| Picture::Vector(doc, n));
        let p = if let Some(n) = url.strip_prefix("svg:") {
            Some(Picture::Vector(self.doc.clone(), n.parse().unwrap()))
        } else {
            let data = match url.strip_prefix("data:") {
                Some(d) => larp_hosttest::web::url::parse_data(d).map(|d| d.1),
                None => local(&self.base, url).and_then(|p| std::fs::read(p).ok()),
            };
            data.and_then(|d| match image::decode(&d) {
                Ok(i) => Some(Picture::Bitmap(Rc::new(i))),
                Err(_) => vector(Rc::new(html::parse(&charset::decode(&d, None, true)))),
            })
        };
        self.found.insert(url.into(), p);
    }
}

impl Pictures for Files {
    fn size(&self, url: &str) -> Option<(f32, f32)> {
        Some(match self.found.get(url)?.as_ref()? {
            Picture::Bitmap(i) => (i.w as f32, i.h as f32),
            Picture::Vector(d, n) => svg::size(d, *n),
        })
    }
    fn get(&mut self, url: &str, w: i32, h: i32, s: &style::Style) -> Option<Rc<Image>> {
        Some(Rc::new(match self.found.get(url)?.as_ref()? {
            Picture::Bitmap(i) => i.scaled(w, h),
            Picture::Vector(d, n) => svg::render(d, *n, w, h, s.color, s.fill),
        }))
    }
}

fn local(base: &Url, href: &str) -> Option<String> {
    let u = base.join(href)?;
    (u.scheme == "file").then(|| u.path.clone())
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: f32| a.get(i).and_then(|s| s.parse().ok()).unwrap_or(d);
    let (w, h, zoom) = (num(2, 1000.0), num(3, 0.0), num(4, 1.0));
    let path = std::fs::canonicalize(&a[0]).unwrap();
    let base = Url::parse(&format!("file://{}", path.display())).unwrap();
    let data = std::fs::read(&path).unwrap();
    let text = charset::decode(&data, None, true);

    let t0 = Instant::now();
    let doc = Rc::new(html::parse(&text));
    let view = (w / zoom, if h > 0.0 { h / zoom } else { 700.0 });
    let media = Media { width: view.0, height: view.1 };
    let mut sheet = style::Sheet::default();
    for s in style::sources(&doc, &media) {
        match s {
            Source::Inline(css) => sheet.add(&css, &media),
            Source::Link(href) => {
                if let Some(css) = local(&base, &href).and_then(|p| std::fs::read_to_string(p).ok()) {
                    sheet.add(&css, &media);
                }
            }
        }
    }
    let t1 = Instant::now();
    let styles = style::compute(&doc, &style::user_agent(&media), &sheet, media);
    let t2 = Instant::now();
    let fields = form::collect(&doc);
    let mut files = Files { base: base.clone(), found: HashMap::new(), doc: doc.clone() };
    let input = |f: &dyn Fn(&str) -> Img| boxes::build(&boxes::Input { doc: &doc, styles: &styles, base: &base, fields: &fields, image: f });
    let backgrounds = styles.nodes.iter().flatten().chain(styles.before.values()).chain(styles.after.values()).flat_map(|s| s.layers.iter()).filter_map(|l| if let style::Picture::Url(u) = &l.picture { Some(u.clone()) } else { None });
    for p in input(&|_| Img::Loading).pictures.into_iter().chain(backgrounds) {
        files.load(&p);
    }
    let tree = input(&|u| files.size(u).map_or(Img::Failed, |s| Img::Size(s.0, s.1)));
    let t3 = Instant::now();
    let fonts = Fonts { zoom };
    let flow = flow::Flow::new(&fonts, &fields, view, tree.blocks);
    let root = flow.run(&tree.root);
    let t4 = Instant::now();
    let page = paint::paint(&doc, &root, view);
    let t5 = Instant::now();
    let height = if h > 0.0 { h } else { (page.height * zoom).max(700.0) };
    let mut c = Canvas::new(w as i32, height as i32, 0);
    let v = View { page: &page, zoom, area: Rect::new(0, 0, w as i32, height as i32), scroll: (0.0, 0.0), layers: &|l| (0.0, page.layers[l].sticky.map_or(0.0, |s| -s.shift(0.0, view.1))), fields: &fields, focus: None, field_scroll: &|_| 0, selection: None, marks: &[], mark: 0, base: 0 };
    v.paint(&mut c, &mut files);
    let t6 = Instant::now();
    eprintln!("ayrıştırma {:?}, stil {:?}, kutular {:?}, yerleşim {:?}, liste {:?}, çizim {:?}; {} kutu, {} çizim, {}×{}", t1 - t0, t2 - t1, t3 - t2, t4 - t3, t5 - t4, t6 - t5, tree.blocks, page.draws.len(), page.width, page.height);
    let r = c.bounds();
    std::fs::write(&a[1], image::encode_png(&Image::from_canvas(&c, r))).unwrap();
}
