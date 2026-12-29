//! PDF belgeleri: sayfaların çizilmesi, metin, içindekiler ve bağlantılar.
//!
//! [`object`] dosyayı ve nesneleri, [`filter`] akış süzgeçlerini, [`font`]
//! yazı tiplerini, [`render`] sayfa içeriğini, [`text`] metin düzenini bilir.

mod color;
mod crypt;
mod fax;
pub mod filter;
mod font;
mod func;
mod jbig2;
mod jpx;
mod mq;
mod notes;
pub mod object;
mod picture;
mod render;
mod shade;
pub mod tablo;
pub mod text;
mod type1;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use font::{Font, Fonts};
pub use object::Fail;
use object::{Dict, File, Obj, Stream};
pub use render::Letter;
use render::{GlyphKey, Render, corners, rect};

use crate::image::Image;
use crate::svg::Matrix;
use crate::ttf::Bitmap;

pub struct Page {
    /// Nesne numarası (bağlantı hedefleri için)
    id: u32,
    dict: Rc<Dict>,
    res: Rc<Dict>,
    /// Görünen alan
    area: [f32; 4],
    rotate: i64,
    unit: f32,
    /// Saydam zeminde çizilmesi gerekiyor
    clear: core::cell::Cell<bool>,
}

pub struct Doc {
    pub file: File,
    pub pages: Vec<Page>,
    fonts: Fonts,
    loaded: RefCell<BTreeMap<u32, Option<Rc<Font>>>>,
    pub(self) glyphs: RefCell<BTreeMap<GlyphKey, Rc<Option<Bitmap>>>>,
    procs: RefCell<BTreeMap<u32, Rc<Vec<u8>>>>,
    hidden: BTreeSet<u32>,
    root: Rc<Dict>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Sayfa ve sayfadaki yer (üstten, nokta)
    Page(usize, f32),
    Web(String),
}

#[derive(Clone, Debug)]
pub struct Link {
    /// x0 y0 x1 y1, sayfa üstünden nokta olarak
    pub area: [f32; 4],
    pub to: Target,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub title: String,
    pub depth: usize,
    pub to: Option<Target>,
}

impl Doc {
    pub fn open(data: Vec<u8>, password: &[u8]) -> Result<Doc, Fail> {
        let file = File::open(data, password)?;
        let root = file.of(&file.trailer, "Root").dict().cloned().ok_or(Fail::Broken)?;
        let mut d = Doc {
            pages: Vec::new(),
            fonts: Fonts::default(),
            loaded: RefCell::default(),
            glyphs: RefCell::default(),
            procs: RefCell::default(),
            hidden: BTreeSet::new(),
            root,
            file,
        };
        d.layers();
        let mut seen = BTreeSet::new();
        d.walk(&d.root.get("Pages").clone(), &Dict::default(), 0, &mut seen);
        if d.pages.is_empty() {
            return Err(Fail::Broken);
        }
        Ok(d)
    }

    fn walk(&mut self, o: &Obj, up: &Dict, depth: u32, seen: &mut BTreeSet<u32>) {
        let id = if let Obj::Ref(n, _) = o { *n } else { 0 };
        if depth > 60 || id != 0 && !seen.insert(id) || self.pages.len() > 200_000 {
            return;
        }
        let node = self.file.get(o);
        let Some(d) = node.dict() else { return };
        // Üst düğümden gelen değerler
        let mut own = Dict(up.0.clone());
        for k in ["Resources", "MediaBox", "CropBox", "Rotate"] {
            if d.has(k) {
                own.0.retain(|x| &*x.0 != k);
                own.0.push((k.into(), d.get(k).clone()));
            }
        }
        let kids = self.file.of(d, "Kids");
        if matches!(kids, Obj::Arr(_)) && !self.file.of(d, "Type").is_name("Page") {
            for k in kids.arr() {
                self.walk(k, &own, depth + 1, seen);
            }
            return;
        }
        let f = &self.file;
        let media = rect(&f.nums(own.get("MediaBox"))).unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let crop = rect(&f.nums(own.get("CropBox"))).map(|c| [c[0].max(media[0]), c[1].max(media[1]), c[2].min(media[2]), c[3].min(media[3])]);
        let area = crop.filter(|c| c[2] > c[0] && c[3] > c[1]).unwrap_or(media);
        let rotate = f.of(&own, "Rotate").num().unwrap_or(0.0) as i64 / 90;
        let page = Page {
            id,
            dict: d.clone(),
            res: f.of(&own, "Resources").dict().cloned().unwrap_or_default(),
            area,
            rotate: rotate.rem_euclid(4),
            unit: f.of(d, "UserUnit").num().unwrap_or(1.0).clamp(0.01, 100.0),
            clear: core::cell::Cell::new(false),
        };
        self.pages.push(page);
    }

    /// Varsayılan görünümde kapalı katmanlar
    fn layers(&mut self) {
        let f = &self.file;
        let p = f.of(&self.root, "OCProperties");
        let Some(p) = p.dict() else { return };
        let d = f.of(p, "D");
        let Some(d) = d.dict() else { return };
        let ids = |o: Obj| -> Vec<u32> { o.arr().iter().filter_map(|o| if let Obj::Ref(n, _) = o { Some(*n) } else { None }).collect() };
        let mut hidden = BTreeSet::new();
        if f.of(d, "BaseState").is_name("OFF") {
            hidden.extend(ids(f.of(p, "OCGs")));
            for n in ids(f.of(d, "ON")) {
                hidden.remove(&n);
            }
        }
        hidden.extend(ids(f.of(d, "OFF")));
        self.hidden = hidden;
    }

    /// Katman (ya da katman üyeliği) görünür mü
    fn shown(&self, o: &Obj) -> bool {
        if let Obj::Ref(n, _) = o
            && self.hidden.contains(n)
        {
            return false;
        }
        let v = self.file.get(o);
        let Some(d) = v.dict() else { return true };
        if !self.file.of(d, "Type").is_name("OCMD") {
            return true;
        }
        let ve = self.file.of(d, "VE");
        if !ve.arr().is_empty() {
            return self.expr(&ve, 0);
        }
        let one;
        let list = self.file.of(d, "OCGs");
        let all: &[Obj] = if list.dict().is_some() {
            one = [d.get("OCGs").clone()];
            &one
        } else {
            list.arr()
        };
        if all.is_empty() {
            return true;
        }
        let on = |o: &Obj| !matches!(o, Obj::Ref(n, _) if self.hidden.contains(n));
        match self.file.of(d, "P").name() {
            Some("AllOn") => all.iter().all(on),
            Some("AnyOff") => !all.iter().all(on),
            Some("AllOff") => !all.iter().any(on),
            _ => all.iter().any(on),
        }
    }

    fn expr(&self, o: &Obj, depth: u32) -> bool {
        let v = self.file.get(o);
        let a = v.arr();
        if a.is_empty() || depth > 20 {
            return self.shown_group(o);
        }
        let mut rest = a[1..].iter().map(|x| self.expr(x, depth + 1));
        match self.file.get(&a[0]).name() {
            Some("Not") => !rest.next().unwrap_or(false),
            Some("Or") => rest.any(|x| x),
            _ => rest.all(|x| x),
        }
    }

    fn shown_group(&self, o: &Obj) -> bool {
        !matches!(o, Obj::Ref(n, _) if self.hidden.contains(n))
    }

    fn font(&self, o: &Obj) -> Option<Rc<Font>> {
        let load = || self.fonts.load(&self.file, self.file.get(o).dict()?).map(Rc::new);
        let Obj::Ref(n, _) = o else { return load() };
        if let Some(f) = self.loaded.borrow().get(n) {
            return f.clone();
        }
        let f = load();
        self.loaded.borrow_mut().insert(*n, f.clone());
        f
    }

    /// Type 3 glifinin çözülmüş akışı
    fn proc_data(&self, s: &Stream) -> Rc<Vec<u8>> {
        if let Some(d) = self.procs.borrow().get(&s.id.0).filter(|_| s.id.0 != 0) {
            return d.clone();
        }
        let d = Rc::new(filter::data(&self.file, s, false));
        let mut p = self.procs.borrow_mut();
        if p.len() > 2000 {
            p.clear();
        }
        p.insert(s.id.0, d.clone());
        d
    }

    /// Sayfanın nokta (1/72 inç) olarak boyu
    pub fn size(&self, i: usize) -> (f32, f32) {
        let p = &self.pages[i];
        let (w, h) = ((p.area[2] - p.area[0]) * p.unit, (p.area[3] - p.area[1]) * p.unit);
        if p.rotate % 2 == 1 { (h, w) } else { (w, h) }
    }

    /// Sayfa uzayından çıktıya (y aşağı)
    fn base(&self, i: usize, k: f32) -> Matrix {
        let p = &self.pages[i];
        let [x0, y0, x1, y1] = p.area;
        let k = k * p.unit;
        Matrix(match p.rotate {
            0 => [k, 0.0, 0.0, -k, -x0 * k, y1 * k],
            1 => [0.0, k, k, 0.0, -y0 * k, -x0 * k],
            2 => [-k, 0.0, 0.0, k, x1 * k, -y0 * k],
            _ => [0.0, -k, -k, 0.0, y1 * k, x1 * k],
        })
    }

    fn content(&self, p: &Page) -> Vec<u8> {
        let f = &self.file;
        match f.of(&p.dict, "Contents") {
            Obj::Stream(s) => filter::data(f, &s, false),
            Obj::Arr(a) => {
                let mut out = Vec::new();
                for o in a.iter() {
                    if let Obj::Stream(s) = f.get(o) {
                        out.extend(filter::data(f, &s, false));
                        out.push(b'\n');
                    }
                }
                out
            }
            _ => Vec::new(),
        }
    }

    /// Sayfayı `scale` piksel/nokta ölçeğinde çizer; `None`: iptal edildi.
    pub fn render(&self, i: usize, scale: f32, cancel: Option<&dyn Fn() -> bool>) -> Option<Image> {
        let (w, h) = self.size(i);
        let (w, h) = (((w * scale + 0.5) as i32).clamp(1, 20_000), ((h * scale + 0.5) as i32).clamp(1, 20_000));
        let p = &self.pages[i];
        let draw = |back: u32| {
            let mut r = Render::new(self, w, h, back, self.base(i, scale), true);
            r.cancel = cancel;
            r.run(&self.content(p), &p.res);
            if r.stopped {
                return (r.img, true, r.blends);
            }
            // Açıklamalar sayfadan kalan kırpma ve durumla değil baştan çizilir
            let mut n = Render::new(self, 0, 0, back, self.base(i, scale), true);
            n.cancel = cancel;
            n.img = r.img;
            self.notes(&mut n, p, self.base(i, scale));
            (n.img, n.stopped, r.blends || n.blends)
        };
        // Sayfa saydam bir gruptur, kâğıt en son gelir. Fark yalnızca kimi karışım
        // kiplerinde görülür; onlara rastlanan sayfa saydam zeminde baştan çizilir.
        let mut stopped = false;
        let mut img = None;
        if !p.clear.get() {
            let (page, stop, blends) = draw(0xffff_ffff);
            stopped = stop;
            p.clear.set(blends);
            img = (!blends).then_some(page);
        }
        let img = match img {
            Some(i) => i,
            None if stopped => return None,
            None => {
                let (mut page, stop, _) = draw(0);
                stopped = stop;
                for v in &mut page.px {
                    let a = *v >> 24;
                    let ch = |i: u32| (((*v >> i & 255) * a + 255 * (255 - a) + 127) / 255) << i;
                    *v = 0xff00_0000 | ch(16) | ch(8) | ch(0);
                }
                page
            }
        };
        self.file.trim();
        (!stopped).then_some(img)
    }

    /// Sayfadaki harfler, yazılış sırasıyla (1 birim = 1 nokta, y aşağı)
    pub fn letters(&self, i: usize) -> Vec<Letter> {
        let (w, h) = self.size(i);
        let p = &self.pages[i];
        let mut r = Render::new(self, w as i32, h as i32, 0, self.base(i, 1.0), false);
        r.letters = Some(Vec::new());
        r.run(&self.content(p), &p.res);
        self.notes(&mut r, p, self.base(i, 1.0));
        self.file.trim();
        r.letters.unwrap_or_default()
    }

    // ─────────────────────────────── Gezinme ───────────────────────────────

    pub fn links(&self, i: usize) -> Vec<Link> {
        let f = &self.file;
        let p = &self.pages[i];
        let base = self.base(i, 1.0);
        let mut out = Vec::new();
        for a in f.of(&p.dict, "Annots").arr() {
            let a = f.get(a);
            let Some(a) = a.dict() else { continue };
            if !f.of(a, "Subtype").is_name("Link") {
                continue;
            }
            if let (Some(r), Some(to)) = (rect(&f.nums(a.get("Rect"))), self.target(a)) {
                out.push(Link { area: corners(base, r), to });
            }
        }
        out
    }

    /// `Dest` ya da `A` girdisi
    fn target(&self, d: &Dict) -> Option<Target> {
        let f = &self.file;
        if d.has("Dest") {
            return self.dest(d.get("Dest"), 0);
        }
        let a = f.of(d, "A");
        let a = a.dict()?;
        match f.of(a, "S").name()? {
            "GoTo" => self.dest(a.get("D"), 0),
            "URI" => Some(Target::Web(string(f.of(a, "URI").str()?))),
            "Named" => {
                let last = self.pages.len() - 1;
                match f.of(a, "N").name()? {
                    "FirstPage" => Some(Target::Page(0, 0.0)),
                    "LastPage" => Some(Target::Page(last, 0.0)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn dest(&self, o: &Obj, depth: u32) -> Option<Target> {
        let f = &self.file;
        if depth > 4 {
            return None;
        }
        match f.get(o) {
            Obj::Arr(a) => {
                let i = match a.first()? {
                    Obj::Ref(n, _) => self.pages.iter().position(|p| p.id == *n)?,
                    o => o.int().filter(|v| (0..self.pages.len() as i64).contains(v))? as usize,
                };
                let num = |k: usize| a.get(k).and_then(|v| f.get(v).num());
                let at = match a.get(1).and_then(|o| o.name()) {
                    Some("XYZ") => num(3).map(|y| (num(2).unwrap_or(0.0), y)),
                    Some("FitH" | "FitBH") => num(2).map(|y| (0.0, y)),
                    Some("FitR") => num(5).map(|y| (num(2).unwrap_or(0.0), y)),
                    _ => None,
                };
                let y = at.map_or(0.0, |p| self.base(i, 1.0).at(p).1.clamp(0.0, self.size(i).1));
                Some(Target::Page(i, y))
            }
            Obj::Dict(d) => self.dest(d.get("D"), depth + 1),
            Obj::Name(n) => self.dest(f.of(&self.root, "Dests").dict()?.get(&n), depth + 1),
            Obj::Str(s) => {
                let names = f.of(&self.root, "Names");
                let tree = f.of(names.dict()?, "Dests");
                self.dest(&self.named(&tree, &s, 0)?, depth + 1)
            }
            _ => None,
        }
    }

    /// Ad ağacında arama
    fn named(&self, node: &Obj, key: &[u8], depth: u32) -> Option<Obj> {
        let f = &self.file;
        let d = node.dict()?;
        if depth > 30 {
            return None;
        }
        for c in f.of(d, "Names").arr().chunks_exact(2) {
            if f.get(&c[0]).str() == Some(key) {
                return Some(c[1].clone());
            }
        }
        for k in f.of(d, "Kids").arr() {
            let k = f.get(k);
            let lim = k.dict().map(|d| f.of(d, "Limits")).unwrap_or_default();
            if let [a, b] = lim.arr()
                && let (Obj::Str(a), Obj::Str(b)) = (f.get(a), f.get(b))
                && !(&*a <= key && key <= &*b)
            {
                continue;
            }
            if let Some(o) = self.named(&k, key, depth + 1) {
                return Some(o);
            }
        }
        None
    }

    /// İçindekiler
    pub fn outline(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        if let Some(d) = self.file.of(&self.root, "Outlines").dict() {
            self.entries(d.get("First"), 0, &mut out, &mut seen);
        }
        out
    }

    fn entries(&self, first: &Obj, depth: usize, out: &mut Vec<Entry>, seen: &mut BTreeSet<u32>) {
        let mut o = first.clone();
        while let Obj::Ref(n, _) = o {
            if !seen.insert(n) || out.len() > 20_000 {
                return;
            }
            let v = self.file.get(&o);
            let Some(d) = v.dict() else { return };
            let title = self.file.of(d, "Title");
            out.push(Entry { title: string(title.str().unwrap_or(b"")), depth, to: self.target(d) });
            if depth < 12 {
                self.entries(d.get("First"), depth + 1, out, seen);
            }
            o = d.get("Next").clone();
        }
    }

    /// Belge bilgisi: `Title`, `Author`, …
    pub fn info(&self, key: &str) -> Option<String> {
        let i = self.file.of(&self.file.trailer, "Info");
        let v = self.file.of(i.dict()?, key);
        Some(string(v.str()?)).filter(|s| !s.trim().is_empty())
    }
}

/// Metin dizisi: UTF-16, UTF-8 ya da PDFDocEncoding
pub fn string(s: &[u8]) -> String {
    if let Some(r) = s.strip_prefix(&[0xfe, 0xff]) {
        return font::utf16(r);
    }
    if let Some(r) = s.strip_prefix(&[0xff, 0xfe]) {
        let v: Vec<u8> = r.chunks_exact(2).flat_map(|c| [c[1], c[0]]).collect();
        return font::utf16(&v);
    }
    if let Some(r) = s.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(r).into_owned();
    }
    s.iter()
        .map(|b| match b {
            9 | 10 | 13 | 32..=126 => *b as char,
            b => char::from_u32(tablo::DOC[*b as usize] as u32).filter(|c| *c != '\0').unwrap_or('\u{fffd}'),
        })
        .collect()
}
