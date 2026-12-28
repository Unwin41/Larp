//! /bin/gez — metin tabanlı web tarayıcısı.
//!
//!   gez [ADRES | DOSYA | -]       tam ekran gezinme
//!   gez -d [-b] [-w N] ADRES      sayfayı düz metin olarak yaz
//!
//! HTML ayrıştırma ve yerleşim `larp::web`de, ağ `larp::webnet`te, belge türleri
//! `doc.rs`de, çizim `view.rs`dedir. Tuşlar için `gez:yardim` (h tuşu).

#![no_std]
#![no_main]

extern crate alloc;

mod doc;
mod pages;
mod view;

use larp::dil;
use alloc::collections::BTreeSet;

use doc::{Doc, Images, View};
use larp::process::Command;
use larp::term::{self, Key, Screen, Term};
use larp::web::form::{self, FieldKind};
use larp::web::url::{Url, percent_decode};
use larp::webnet::{Fail, Net, Raw, Request, address, bookmarks, escape, load, save_bookmarks};
use larp::{String, ToString, Vec, cli, env, eprintln, format, fs, io, print, time, tty, users};
use view::{Painter, Scaled};

larp::main!(main);

/// Bellekte tutulan sayfa; daha eskileri geri dönünce yeniden yüklenir
const KEEP_DOCS: usize = 12;
/// Geniş ekranda okunaklı satır boyu (w tuşu tam genişliğe geçer)
const READ_WIDTH: usize = 110;
/// Bir sayfa için yüklenecek en çok resim
const MAX_IMAGES: usize = 40;

/// Sayfada seçilebilen şey
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Link(u32),
    Field(u32),
}

struct Entry {
    url: Url,
    title: String,
    body: Option<(String, Vec<u8>)>,
    doc: Option<Doc>,
    top: usize,
    sel: Option<Target>,
}

struct Browser {
    term: Term,
    screen: Screen,
    net: Net,
    hist: Vec<Entry>,
    pos: usize,
    view: View,
    images: Images,
    scaled: Scaled,
    visited: BTreeSet<String>,
    /// Oturumda açılan sayfalar (adres, başlık)
    log: Vec<(String, String)>,
    search: String,
    message: String,
    size: (usize, usize),
}

/// Alt satır iletisi (Term dışından da çağrılır)
fn status(size: (usize, usize), msg: &str) {
    let m: String = msg.chars().filter(|c| !c.is_control()).take(size.0.saturating_sub(2)).collect();
    term::write(&format!("\x1b[{};1H\x1b[0;30;47m {m}\x1b[K\x1b[0m", size.1));
}

impl Browser {
    fn cur(&mut self) -> &mut Entry {
        &mut self.hist[self.pos]
    }

    fn doc(&self) -> &Doc {
        self.hist[self.pos].doc.as_ref().unwrap()
    }

    fn doc_mut(&mut self) -> &mut Doc {
        self.hist[self.pos].doc.as_mut().unwrap()
    }

    fn height(&self) -> usize {
        self.size.1.saturating_sub(2).max(1)
    }

    fn relayout(&mut self) {
        let w = if self.view.wide { self.size.0 } else { self.size.0.min(READ_WIDTH) };
        let Some(d) = self.hist[self.pos].doc.as_mut() else { return };
        d.layout(w, &self.view, &self.images);
    }

    /// Yeniden yerleştirir ama okunan yeri korur.
    fn relayout_keep(&mut self) {
        let e = &self.hist[self.pos];
        let old = e.doc.as_ref().map(|d| d.page.lines.len()).unwrap_or(0).max(1);
        let top = e.top;
        let sel_row = self.selected_line();
        self.relayout();
        let new = self.doc().page.lines.len();
        let row = self.selected_line();
        self.cur().top = match (sel_row, row) {
            // Seçim ekrandaysa aynı ekran satırında kalsın
            (Some(a), Some(b)) if a >= top => b.saturating_sub(a - top),
            _ => top * new / old,
        };
        self.screen.invalidate();
    }

    // ───────────────────────────── Yükleme ─────────────────────────────

    /// İç sayfa ya da yüklenen kaynak. `from`: bağlantının bulunduğu sayfa.
    fn resolve(&mut self, req: Request, from: Option<&Url>) -> Result<Option<Raw>, Fail> {
        let url = &req.url;
        let internal = from.is_none_or(|f| f.scheme == "gez");
        if url.scheme == "file" && !internal && from.is_some_and(|f| f.scheme != "file") {
            return Err(dil!("web sayfaları yerel dosyalara bağlanamaz; adresi g ile yazabilirsiniz", "web pages cannot link to local files; you can type the address with g").to_string().into());
        }
        if url.scheme == "gez" {
            if !internal {
                return Err(dil!("web sayfaları gez'in iç sayfalarını açamaz", "web pages cannot open gez's internal pages").to_string().into());
            }
            let (name, arg) = match &url.query {
                Some(q) => (url.path.clone(), q.clone()),
                None => url.path.split_once('?').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((url.path.clone(), String::new())),
            };
            return Ok(Some(match name.as_str() {
                "yardim" => pages::help(),
                "yerimleri" => pages::bookmark_page(),
                "gecmis" => pages::history(self.log.iter().map(|(u, t)| (u.as_str(), t.as_str()))),
                "sil" => {
                    let mut v = bookmarks();
                    if let Some(i) = arg.parse::<usize>().ok().filter(|&i| i < v.len()) {
                        v.remove(i);
                        save_bookmarks(&v)?;
                        self.message = dil!("yer imi silindi", "bookmark deleted").to_string();
                    }
                    pages::bookmark_page()
                }
                _ => pages::start(),
            }));
        }
        if !url.is_http() && !matches!(url.scheme.as_str(), "file" | "data") {
            return Err(dil!(format!("desteklenmeyen adres türü: {url}" => "unsupported address type: {url}")).into());
        }
        let size = self.size;
        load(&mut self.net, req, Default::default(), &|m| status(size, m)).map(Some)
    }

    /// Sayfayı yükleyip geçmişe ekler (`replace` ise geçerli girdinin yerine).
    fn open(&mut self, req: Request, from: Option<Url>, replace: bool) {
        let mut req = req;
        let mut from = from;
        let body = req.body.clone();
        for hop in 0..6 {
            // Başlangıç sayfasındaki adres kutusu
            if req.url.scheme == "gez" && req.url.path == "git" && from.as_ref().is_none_or(|f| f.scheme == "gez") {
                let q = req.url.query.take().unwrap_or_default().replace('+', " ");
                let q = String::from_utf8_lossy(&percent_decode(q.strip_prefix("q=").unwrap_or(&q))).into_owned();
                let Some(u) = address(&q) else { return };
                req.url = u;
                from = None;
            }
            let url = req.url.clone();
            let raw = match self.resolve(Request { url: url.clone(), body: req.body.take() }, from.as_ref()) {
                Ok(Some(r)) => r,
                Ok(None) => return,
                Err(Fail::Cancelled) => {
                    self.message = dil!("durduruldu", "stopped").to_string();
                    return;
                }
                // Hiç sayfa yokken ve ağ hatasında hata sayfası; yoksa ileti yeter
                Err(Fail::Message(m)) if url.is_http() || self.hist.is_empty() => pages::error(&url, &m),
                Err(Fail::Message(m)) => {
                    self.message = m;
                    return;
                }
            };
            let fragment = raw.url.fragment.clone().or(url.fragment.clone());
            match Doc::load(raw, &mut self.images) {
                Ok(d) => {
                    if let Some(to) = d.redirect.clone().filter(|_| hop < 5) {
                        from = Some(d.url.clone());
                        req = Request { url: to, body: None };
                        continue;
                    }
                    self.show(d, body.filter(|_| hop == 0), fragment, replace);
                }
                Err(raw) => {
                    if self.hist.is_empty() {
                        self.open(Request { url: Url::parse("gez:baslangic").unwrap(), body: None }, None, false);
                    }
                    let kind = raw.content_type.split(';').next().unwrap_or("").to_string();
                    self.save(&raw.url, &raw.body, &dil!(format!("{} gösterilemiyor" => "cannot display {}", if kind.is_empty() { dil!("bu dosya", "this file") } else { &kind })));
                }
            }
            return;
        }
        self.message = dil!("çok fazla yönlendirme", "too many redirects").to_string();
    }

    fn show(&mut self, d: Doc, body: Option<(String, Vec<u8>)>, fragment: Option<String>, replace: bool) {
        let mut url = d.url.clone();
        url.fragment = fragment;
        if url.scheme != "gez" {
            self.visited.insert(url.without_fragment().to_string());
            let s = url.to_string();
            self.log.retain(|(u, _)| *u != s);
            self.log.push((s, d.title.clone()));
        }
        let entry = Entry { title: d.title.clone(), url: url.clone(), body, doc: Some(d), top: 0, sel: None };
        if replace && !self.hist.is_empty() {
            let (top, sel) = (self.cur().top, self.cur().sel);
            *self.cur() = Entry { top, sel, ..entry };
        } else {
            self.hist.truncate(self.pos + 1);
            self.hist.push(entry);
            self.pos = self.hist.len() - 1;
        }
        self.trim();
        self.search.clear();
        if self.view.images {
            self.load_images();
        }
        self.relayout();
        if let Some(f) = &url.fragment
            && !replace
        {
            self.goto_anchor(f);
        }
        self.screen.invalidate();
    }

    /// Geçmişte uzakta kalan belgeleri bellekten atar.
    fn trim(&mut self) {
        let pos = self.pos;
        for (i, e) in self.hist.iter_mut().enumerate() {
            // Yeniden üretilemeyenler (POST sonucu, iç sayfa) tutulur
            if i.abs_diff(pos) > KEEP_DOCS && e.body.is_none() && e.url.scheme != "gez" {
                e.doc = None;
            }
        }
        if self.images.len() > 300 {
            self.images.clear();
            self.scaled.clear();
        }
    }

    fn goto_anchor(&mut self, f: &str) {
        let name = String::from_utf8_lossy(&percent_decode(f)).into_owned();
        let p = &self.doc().page;
        match p.anchor(&name).or_else(|| p.anchor(f)) {
            Some(l) => {
                self.cur().top = l;
                self.cur().sel = None;
            }
            None if f.is_empty() || f == "top" => self.cur().top = 0,
            None => self.message = dil!(format!("sayfada #{name} yok" => "no #{name} on this page")),
        }
    }

    fn follow(&mut self, url: Url) {
        let e = &self.hist[self.pos];
        if e.body.is_none() && url.fragment.is_some() && url.same_document(&e.url) && e.doc.is_some() {
            // Aynı sayfada başka yer: yeniden yüklemeden, ama geri dönülebilir
            let raw = Raw { url: url.clone(), content_type: self.doc().content_type.clone(), body: self.doc().source.clone(), info: self.doc().info.clone() };
            let f = url.fragment.clone();
            if let Ok(d) = Doc::load(raw, &mut self.images) {
                self.show(d, None, f, false);
            }
            return;
        }
        let from = self.doc().url.clone();
        self.open(Request { url, body: None }, Some(from), false);
    }

    fn travel(&mut self, to: usize) {
        self.pos = to;
        if self.hist[to].doc.is_none() {
            let url = self.hist[to].url.clone();
            // Daha önce açılmış girdi: yazılmış adres gibi güvenilir
            self.open(Request { url, body: None }, None, true);
        }
        if self.hist[to].doc.is_none() {
            // Durduruldu: boş girdide kalınamaz
            let url = self.hist[to].url.clone();
            if let Ok(d) = Doc::load(pages::error(&url, dil!("yükleme durduruldu", "loading stopped")), &mut self.images) {
                self.hist[to].doc = Some(d);
            }
        }
        self.search.clear();
        self.relayout();
        self.screen.invalidate();
    }

    fn reload(&mut self) {
        let e = &self.hist[self.pos];
        let req = Request { url: e.url.clone(), body: e.body.clone() };
        if req.body.is_some() && !self.confirm(dil!("Form verisi yeniden gönderilsin mi?", "Send the form data again?")) {
            return;
        }
        // Yenilenen sayfanın resimleri de yenilensin
        for u in self.doc().page.picture_urls.clone() {
            self.images.remove(&u);
        }
        self.scaled.clear();
        self.open(req, None, true);
    }

    fn load_images(&mut self) {
        // Adresleri öğrenmek için bir kez yerleştir
        self.relayout();
        let page = self.doc().url.clone();
        let want: Vec<String> = self.doc().page.picture_urls.iter().filter(|u| !self.images.contains_key(*u)).take(MAX_IMAGES).cloned().collect();
        let n = want.len();
        let size = self.size;
        for (i, u) in want.into_iter().enumerate() {
            let Some(url) = Url::parse(&u) else { continue };
            // Yerel dosya yalnızca yerel sayfadan
            if !(url.is_http() || url.scheme == "data" || url.scheme == "file" && page.scheme == "file") {
                continue;
            }
            let img = match load(&mut self.net, Request { url, body: None }, Default::default(), &|m| status(size, &dil!(format!("resim {}/{n}  {m}" => "image {}/{n}  {m}", i + 1)))) {
                Ok(r) => gui::image::decode(&r.body).ok(),
                Err(Fail::Cancelled) => {
                    self.message = dil!("resimler durduruldu", "images stopped").to_string();
                    break;
                }
                Err(_) => None,
            };
            self.images.insert(u, img.map(doc::shrink));
        }
    }

    // ───────────────────────────── Seçim ─────────────────────────────

    /// Seçilebilen öğeler, ekran sırasında: (satır, öğe)
    fn targets(&self) -> Vec<(usize, Target)> {
        let mut out: Vec<(usize, Target)> = Vec::new();
        let p = &self.doc().page;
        let mut seen_links = larp::vec![false; p.links.len()];
        let mut seen_fields = larp::vec![false; self.doc().fields.len()];
        for (i, l) in p.lines.iter().enumerate() {
            for s in &l.spans {
                let (t, seen) = match (s.field, s.link) {
                    (Some(f), _) => (Target::Field(f), &mut seen_fields[f as usize]),
                    (None, Some(k)) => (Target::Link(k), &mut seen_links[k as usize]),
                    _ => continue,
                };
                if !core::mem::replace(seen, true) {
                    out.push((i, t));
                }
            }
        }
        out
    }

    fn selected_line(&self) -> Option<usize> {
        let sel = self.hist[self.pos].sel?;
        self.hist[self.pos].doc.as_ref()?;
        self.targets().iter().find(|t| t.1 == sel).map(|t| t.0)
    }

    fn step(&mut self, down: bool, anywhere: bool) {
        let t = self.targets();
        let (h, top) = (self.height(), self.cur().top);
        let sel = self.cur().sel;
        let at = t.iter().position(|x| Some(x.1) == sel).filter(|&i| (top..top + h).contains(&t[i].0));
        let next = match (at, down) {
            (Some(i), true) => t.get(i + 1),
            (Some(i), false) => i.checked_sub(1).and_then(|i| t.get(i)),
            (None, true) => t.iter().find(|x| x.0 >= top),
            (None, false) => t.iter().rev().find(|x| x.0 < top + h),
        }
        .copied();
        match next {
            Some((l, x)) if (top..top + h).contains(&l) => self.cur().sel = Some(x),
            Some((l, x)) if anywhere => {
                self.cur().sel = Some(x);
                self.cur().top = l.saturating_sub(h / 2);
            }
            _ if anywhere => self.message = if down { dil!("sonraki bağlantı yok", "no next link") } else { dil!("önceki bağlantı yok", "no previous link") }.to_string(),
            _ if down => {
                self.cur().top += 1;
                // Kaydırınca görünen yeni satırdaki öğe
                if let Some((_, x)) = next.filter(|n| n.0 < top + 1 + h) {
                    self.cur().sel = Some(x);
                }
            }
            _ => {
                self.cur().top = top.saturating_sub(1);
                if let Some((_, x)) = next.filter(|n| n.0 + 1 >= top && top > 0) {
                    self.cur().sel = Some(x);
                }
            }
        }
    }

    fn activate(&mut self) {
        match self.cur().sel {
            None => self.message = dil!("seçili bağlantı yok (Tab ile seçin)", "no link selected (select with Tab)").to_string(),
            Some(Target::Link(i)) => match self.doc().page.links.get(i as usize).cloned().flatten() {
                Some(u) => self.follow(u),
                None => self.message = dil!("bağlantının adresi geçersiz", "the link's address is invalid").to_string(),
            },
            Some(Target::Field(i)) => self.field(i as usize),
        }
    }

    // ───────────────────────────── Formlar ─────────────────────────────

    fn field(&mut self, i: usize) {
        let f = self.doc().fields[i].clone();
        if f.disabled {
            self.message = dil!("bu alan kapalı", "this field is disabled").to_string();
            return;
        }
        match f.kind {
            FieldKind::Checkbox => self.doc_mut().fields[i].checked = !f.checked,
            FieldKind::Radio => form::select_radio(&mut self.doc_mut().fields, i),
            FieldKind::Reset => form::reset(&mut self.doc_mut().fields, f.form),
            FieldKind::Submit => return self.submit(f.form, Some(i)),
            FieldKind::Button => {
                self.message = dil!("bu düğme JavaScript ister", "this button needs JavaScript").to_string();
                return;
            }
            FieldKind::File => {
                self.message = dil!("dosya gönderme desteklenmiyor", "uploading files is not supported").to_string();
                return;
            }
            FieldKind::Select { multiple } => {
                let labels: Vec<String> = f.choices.iter().map(|c| format!("{}{}{}", if multiple { if c.selected { "[x] " } else { "[ ] " } } else { "" }, c.label, if c.disabled { dil!("  (kapalı)", "  (disabled)") } else { "" })).collect();
                let cur = f.choices.iter().position(|c| c.selected).unwrap_or(0);
                if let Some(k) = self.choose(&f.name, &labels, cur).filter(|&k| !f.choices[k].disabled) {
                    for (j, c) in self.doc_mut().fields[i].choices.iter_mut().enumerate() {
                        c.selected = if multiple { c.selected != (j == k) } else { j == k };
                    }
                }
            }
            _ if f.readonly => {
                self.message = dil!("bu alan salt okunur", "this field is read-only").to_string();
                return;
            }
            FieldKind::TextArea => match self.edit_text(&f.value) {
                Ok(v) => self.doc_mut().fields[i].set_text(&v),
                Err(e) => self.message = e,
            },
            _ => {
                let label = if !f.placeholder.is_empty() { f.placeholder.clone() } else if !f.name.is_empty() { f.name.clone() } else { dil!("değer", "value").to_string() };
                let Some(v) = self.prompt(&format!("{label}: "), &f.value, f.kind == FieldKind::Password) else { return };
                self.doc_mut().fields[i].set_text(&v);
                // Tek alanlı formlarda (arama kutusu) Enter gönderir
                let quiet = |k: FieldKind| matches!(k, FieldKind::Hidden | FieldKind::Submit | FieldKind::Reset | FieldKind::Button);
                let alone = f.form.is_some() && self.doc().fields.iter().filter(|x| x.form == f.form && !quiet(x.kind)).count() == 1;
                if alone {
                    return self.submit(f.form, None);
                }
                self.relayout_keep();
                return self.step(true, true);
            }
        }
        self.relayout_keep();
    }

    fn submit(&mut self, form: Option<usize>, button: Option<usize>) {
        let Some(id) = form else {
            self.message = dil!("düğme bir forma bağlı değil", "the button does not belong to a form").to_string();
            return;
        };
        let page = self.hist[self.pos].url.clone();
        let d = self.doc();
        let Some(s) = form::submit(&d.tree, &d.fields, id, button, &d.base, &page) else {
            self.message = dil!("formun adresi geçersiz", "the form's address is invalid").to_string();
            return;
        };
        let secret = d.fields.iter().any(|f| f.form == form && f.kind == FieldKind::Password && !f.value.is_empty());
        if secret && s.url.scheme != "https" && !self.confirm(dil!("Parola ŞİFRESİZ gönderilecek. Sürdürülsün mü?", "The password will be sent UNENCRYPTED. Continue?")) {
            return;
        }
        self.open(Request { url: s.url, body: s.body }, Some(page), false);
    }

    /// Çok satırlı metni /bin/edit ile düzenletir.
    fn edit_text(&mut self, text: &str) -> Result<String, String> {
        let path = format!("/tmp/.gez-metin-{}", larp::process::getpid());
        users::write_private(&path, text.as_bytes()).map_err(|e| format!("{path}: {e}"))?;
        let r = Command::new("/bin/edit").arg(&path).status();
        let out = fs::read_to_string(&path);
        let _ = fs::remove(&path);
        // edit ekranı ve terminal modunu eski hâline getirip çıkar
        let _ = tty::set_raw(false);
        term::write("\x1b[?1049h\x1b[H\x1b[2J");
        self.screen.invalidate();
        r.map_err(|e| format!("edit: {e}"))?;
        let mut out = out.map_err(|e| format!("{path}: {e}"))?;
        if out.ends_with('\n') && !text.ends_with('\n') {
            out.pop();
        }
        Ok(out)
    }

    // ───────────────────────── Alt satır girişi ─────────────────────────

    fn prompt(&mut self, label: &str, initial: &str, masked: bool) -> Option<String> {
        let (cols, rows) = self.size;
        let label: String = label.chars().filter(|c| !c.is_control()).take(cols / 2).collect();
        let mut v: Vec<char> = initial.chars().collect();
        let mut at = v.len();
        let r = loop {
            let room = cols.saturating_sub(label.chars().count() + 2).max(1);
            let from = (at + 1).saturating_sub(room);
            let shown: String = v[from..].iter().take(room).map(|&c| if masked { '*' } else { c }).collect();
            term::write(&format!("\x1b[{rows};1H\x1b[0;1m{label}\x1b[0m{shown}\x1b[K\x1b[{rows};{}H\x1b[?25h", label.chars().count() + at - from + 1));
            match self.term.read_key(None) {
                None | Some(Key::Esc) | Some(Key::Ctrl('c')) => break None,
                Some(Key::Enter) => break Some(v.iter().collect()),
                Some(Key::Char(c)) if !c.is_control() => {
                    v.insert(at, c);
                    at += 1;
                }
                Some(Key::Backspace) if at > 0 => {
                    at -= 1;
                    v.remove(at);
                }
                Some(Key::Delete) if at < v.len() => {
                    v.remove(at);
                }
                Some(Key::Left) => at = at.saturating_sub(1),
                Some(Key::Right) => at = (at + 1).min(v.len()),
                Some(Key::Home) | Some(Key::Ctrl('a')) => at = 0,
                Some(Key::End) | Some(Key::Ctrl('e')) => at = v.len(),
                Some(Key::Ctrl('u')) => {
                    v.drain(..at);
                    at = 0;
                }
                _ => {}
            }
        };
        term::write("\x1b[?25l");
        self.screen.invalidate();
        r
    }

    fn confirm(&mut self, q: &str) -> bool {
        self.prompt(&dil!(format!("{q} (e/h) " => "{q} (y/n) ")), "", false).is_some_and(|a| matches!(a.trim(), "e" | "E" | "y" | "Y") || larp::cli::is_yes(&a))
    }

    /// Tam ekran liste; seçilen satır
    fn choose(&mut self, title: &str, items: &[String], start: usize) -> Option<usize> {
        let mut at = start.min(items.len().checked_sub(1)?);
        self.screen.invalidate();
        let r = loop {
            let (cols, h) = (self.size.0, self.height());
            let top = at.saturating_sub(h / 2).min(items.len().saturating_sub(h));
            let clip = |s: &str| -> String { s.chars().filter(|c| !c.is_control()).take(cols.saturating_sub(4)).collect() };
            let mut out = larp::vec![format!("\x1b[1m {}", clip(title))];
            out.extend((top..top + h).map(|i| items.get(i).map(|s| if i == at { format!("\x1b[7m > {} ", clip(s)) } else { format!("   {}", clip(s)) }).unwrap_or_default()));
            out.push(dil!("\x1b[90m ↑↓ seç, Enter tamam, Esc vazgeç", "\x1b[90m ↑↓ select, Enter accept, Esc cancel").to_string());
            self.screen.draw(&out, None);
            match self.term.read_key(None) {
                None | Some(Key::Esc) | Some(Key::Char('q')) | Some(Key::Ctrl('c')) => break None,
                Some(Key::Enter) | Some(Key::Char(' ')) => break Some(at),
                Some(Key::Up) => at = at.saturating_sub(1),
                Some(Key::Down) => at = (at + 1).min(items.len() - 1),
                Some(Key::PageUp) => at = at.saturating_sub(h),
                Some(Key::PageDown) => at = (at + h).min(items.len() - 1),
                Some(Key::Home) => at = 0,
                Some(Key::End) => at = items.len() - 1,
                // Harfle atlama
                Some(Key::Char(c)) => {
                    let first = |i: &usize| items[*i].trim_start_matches("[ ] ").trim_start_matches("[x] ").chars().next().map(view::fold) == Some(view::fold(c));
                    at = (at + 1..items.len()).chain(0..=at).find(first).unwrap_or(at);
                }
                _ => {}
            }
        };
        self.screen.invalidate();
        r
    }

    fn save(&mut self, url: &Url, data: &[u8], why: &str) {
        let home = env::var("HOME").unwrap_or_else(|| "/tmp".to_string());
        let label = if why.is_empty() { dil!("Kaydet: ", "Save: ").to_string() } else { dil!(format!("{why}. Kaydet: " => "{why}. Save: ")) };
        let Some(p) = self.prompt(&label, &fs::join(&home, &url.file_name()), false).filter(|p| !p.trim().is_empty()) else {
            self.message = dil!("kaydedilmedi", "not saved").to_string();
            return;
        };
        let p = p.trim();
        if fs::is_dir(p) {
            self.message = dil!(format!("{p} bir dizin" => "{p} is a directory"));
            return;
        }
        if fs::exists(p) && !self.confirm(&dil!(format!("{p} var. Üzerine yazılsın mı?" => "{p} exists. Overwrite it?"))) {
            self.message = dil!("kaydedilmedi", "not saved").to_string();
            return;
        }
        self.message = match fs::write(p, data) {
            Ok(()) => dil!(format!("{p} kaydedildi ({} bayt)" => "{p} saved ({} bytes)", data.len())),
            Err(e) => format!("{p}: {e}"),
        };
    }

    fn save_link(&mut self) {
        let Some(Target::Link(i)) = self.cur().sel else {
            self.message = dil!("seçili bağlantı yok (sayfayı kaydetmek için S)", "no link selected (S to save the page)").to_string();
            return;
        };
        let Some(u) = self.doc().page.links[i as usize].clone() else { return };
        let from = self.doc().url.clone();
        if u.scheme == "gez" {
            self.message = dil!("iç sayfalar kaydedilemez", "internal pages cannot be saved").to_string();
            return;
        }
        match self.resolve(Request { url: u, body: None }, Some(&from)) {
            Ok(Some(r)) => self.save(&r.url, &r.body, ""),
            Ok(None) => {}
            Err(Fail::Cancelled) => self.message = dil!("durduruldu", "stopped").to_string(),
            Err(Fail::Message(m)) => self.message = m,
        }
    }

    // ───────────────────────────── Arama ─────────────────────────────

    fn find(&mut self, forward: bool, include_top: bool) {
        let top = self.cur().top;
        let hits: Vec<usize> = self.doc().page.lines.iter().enumerate().filter(|(_, l)| !view::matches(&l.text(), &self.search).is_empty()).map(|(i, _)| i).collect();
        // Sayfa sonuna dayanmış ekranda da ilerleyebilmek için son bulunan satır üstte tutulur
        let next = if forward { hits.iter().find(|&&i| i > top || include_top && i == top).or(hits.first()) } else { hits.iter().rev().find(|&&i| i < top).or(hits.last()) };
        match next {
            Some(&i) => {
                self.cur().top = i;
                self.message = dil!(format!("{}/{} satır: {}" => "{}/{} lines: {}", hits.iter().position(|&x| x == i).unwrap_or(0) + 1, hits.len(), self.search));
            }
            None => self.message = dil!(format!("bulunamadı: {}" => "not found: {}", self.search)),
        }
    }

    // ───────────────────────────── Çizim ─────────────────────────────

    fn draw(&mut self) {
        let (cols, _) = self.size;
        let h = self.height();
        let max_top = self.doc().page.lines.len().saturating_sub(if self.search.is_empty() { h } else { 1 });
        let e = &mut self.hist[self.pos];
        e.top = e.top.min(max_top);
        let (top, sel) = (e.top, e.sel);
        let d = e.doc.as_ref().unwrap();
        let clip = |s: &str, w: usize| -> String {
            let s: String = s.chars().filter(|c| !c.is_control()).collect();
            if s.chars().count() <= w { s } else { s.chars().take(w.saturating_sub(1)).chain(['…']).collect() }
        };
        let mut out = Vec::with_capacity(h + 2);
        // Başlık: sayfa adı solda, sunucu ve güvenlik sağda
        let site = match d.url.scheme.as_str() {
            "https" => format!("● {} ", d.url.authority()),
            "http" => dil!(format!("○ şifresiz {} " => "○ unencrypted {} ", d.url.authority())),
            s => format!("{s}: "),
        };
        let site = clip(&site, cols / 2);
        let sw = site.chars().count();
        let title = clip(&d.title, cols.saturating_sub(sw + 2));
        let pad = cols.saturating_sub(title.chars().count() + sw + 1);
        out.push(format!("\x1b[0;1;48;2;38;44;66m {title}{}\x1b[0;{};48;2;38;44;66m{site}", " ".repeat(pad), if d.is_secure() { "92" } else { "93" }));
        let painter = Painter { page: &d.page, images: &self.images, visited: &self.visited, selected: sel, search: &self.search };
        for i in top..top + h {
            out.push(d.page.lines.get(i).map(|l| painter.line(l, &mut self.scaled)).unwrap_or_default());
        }
        let n = d.page.lines.len();
        let left = if !self.message.is_empty() {
            self.message.clone()
        } else {
            match sel {
                Some(Target::Link(i)) => d.page.links.get(i as usize).and_then(|u| u.as_ref()).map(|u| u.to_string()).unwrap_or_default(),
                Some(Target::Field(i)) => match d.fields[i as usize].kind {
                    FieldKind::Submit => dil!("Enter: formu gönder", "Enter: submit the form"),
                    FieldKind::Checkbox | FieldKind::Radio => dil!("Enter: değiştir", "Enter: toggle"),
                    FieldKind::Select { .. } => dil!("Enter: seç", "Enter: select"),
                    _ => dil!("Enter: düzenle", "Enter: edit"),
                }
                .to_string(),
                None => dil!("g: adrese git  Tab: bağlantı seç  h: yardım  q: çık", "g: go to address  Tab: select link  h: help  q: quit").to_string(),
            }
        };
        let right = if n <= h { dil!("tümü ", "all ").to_string() } else { dil!(format!("%{} " => "{}% ", ((top + h) * 100 / n).min(100))) };
        let left = clip(&left, cols.saturating_sub(right.chars().count() + 2));
        let pad = cols.saturating_sub(left.chars().count() + right.chars().count() + 1);
        out.push(format!("\x1b[0;30;47m {left}{}{right}", " ".repeat(pad)));
        self.screen.draw(&out, None);
    }

    fn internal(&mut self, raw: Raw) {
        if let Ok(d) = Doc::load(raw, &mut self.images) {
            self.show(d, None, None, false);
        }
    }

    /// Bir tuşu işler; false: çık.
    fn key(&mut self, k: Key) -> bool {
        let h = self.height();
        self.message.clear();
        match k {
            Key::Char('q') | Key::Char('Q') | Key::Ctrl('c') => return false,
            Key::Down => self.step(true, false),
            Key::Up => self.step(false, false),
            Key::Tab => self.step(true, true),
            Key::Char('p') => self.step(false, true),
            Key::Enter | Key::Right => self.activate(),
            Key::Left | Key::Backspace => {
                if self.pos > 0 {
                    self.travel(self.pos - 1);
                } else {
                    self.message = dil!("geçmişin başındasınız", "you are at the start of the history").to_string();
                }
            }
            Key::Char('o') => {
                if self.pos + 1 < self.hist.len() {
                    self.travel(self.pos + 1);
                } else {
                    self.message = dil!("ileride sayfa yok", "no page ahead").to_string();
                }
            }
            Key::Char('j') => self.cur().top += 1,
            Key::Char('k') => self.cur().top = self.cur().top.saturating_sub(1),
            Key::Char(' ') | Key::PageDown => self.cur().top += h,
            Key::Char('b') | Key::PageUp => self.cur().top = self.cur().top.saturating_sub(h),
            Key::Home => self.cur().top = 0,
            Key::End => self.cur().top = usize::MAX / 2,
            Key::Char(c @ ('g' | 'e')) => {
                let u = if c == 'e' { self.cur().url.to_string() } else { String::new() };
                if let Some(u) = self.prompt(dil!("Adres ya da arama: ", "Address or search: "), &u, false).and_then(|s| address(&s)) {
                    self.open(Request { url: u, body: None }, None, false);
                }
            }
            Key::Char(c @ '0'..='9') => {
                if let Some(n) = self.prompt(dil!("Bağlantı no: ", "Link no: "), &c.to_string(), false).and_then(|s| s.trim().parse::<usize>().ok()) {
                    match n.checked_sub(1).and_then(|i| self.doc().page.links.get(i)).cloned() {
                        Some(Some(u)) => self.follow(u),
                        _ => self.message = dil!(format!("{n} numaralı bağlantı yok" => "there is no link number {n}")),
                    }
                }
            }
            Key::Char('r') => self.reload(),
            Key::Char('/') => {
                if let Some(s) = self.prompt("/", "", false) {
                    self.search = s;
                    if !self.search.is_empty() {
                        self.find(true, true);
                    }
                }
            }
            Key::Char('n') | Key::Char('N') => {
                if self.search.is_empty() {
                    self.message = dil!("önce / ile arayın", "search with / first").to_string();
                } else {
                    self.find(k == Key::Char('n'), false);
                }
            }
            Key::Esc => self.search.clear(),
            Key::Char('a') => {
                let (u, t) = (self.cur().url.to_string(), self.cur().title.clone());
                let mut v = bookmarks();
                self.message = if v.iter().any(|b| b.0 == u) {
                    dil!("bu sayfa zaten yer imlerinde", "this page is already bookmarked").to_string()
                } else if u.starts_with("gez:") {
                    dil!("iç sayfalar yer imi olamaz", "internal pages cannot be bookmarked").to_string()
                } else {
                    v.push((u, t));
                    save_bookmarks(&v).map(|_| dil!("yer imi eklendi (y: yer imleri)", "bookmark added (y: bookmarks)").to_string()).unwrap_or_else(|e| e)
                };
            }
            Key::Char('y') => self.internal(pages::bookmark_page()),
            Key::Char('t') => self.internal(pages::history(self.log.iter().map(|(u, t)| (u.as_str(), t.as_str())))),
            Key::Char('l') => self.internal(pages::links(self.doc())),
            Key::Char('i') => self.internal(pages::info(self.doc())),
            Key::Char('h') | Key::Char('?') | Key::F(1) => self.internal(pages::help()),
            Key::Char('v') => {
                let d = self.doc();
                let label = larp::web::charset::from_content_type(&d.content_type).map(|s| s.to_string());
                let src = larp::web::charset::decode(&d.source, label.as_deref(), true);
                let html = dil!(format!("<title>Kaynak: {}</title><pre>\n{}</pre>" => "<title>Source: {}</title><pre>\n{}</pre>", escape(&d.title), escape(&src)));
                self.internal(Raw { url: Url::parse("gez:kaynak").unwrap(), content_type: "text/html; charset=utf-8".to_string(), body: html.into_bytes(), info: Vec::new() });
            }
            Key::Char('s') => self.save_link(),
            Key::Char('S') => {
                let (u, data) = (self.cur().url.clone(), self.doc().source.clone());
                self.save(&u, &data, "");
            }
            Key::Char('m') => {
                self.view.images = !self.view.images;
                if self.view.images {
                    self.load_images();
                }
                self.relayout_keep();
                if self.message.is_empty() {
                    self.message = if self.view.images { dil!("resimler açık", "images on") } else { dil!("resimler kapalı", "images off") }.to_string();
                }
            }
            Key::Char('#') => {
                self.view.numbers = !self.view.numbers;
                self.relayout_keep();
            }
            Key::Char('w') => {
                self.view.wide = !self.view.wide;
                self.relayout_keep();
            }
            Key::Char('c') => {
                self.view.styles = !self.view.styles;
                self.relayout_keep();
                self.message = if self.view.styles { dil!("sayfa stilleri açık", "page styles on") } else { dil!("sayfa stilleri kapalı", "page styles off") }.to_string();
            }
            _ => {}
        }
        true
    }

    fn run(&mut self) {
        let mut eof = 0;
        loop {
            let size = self.term.size();
            if size != self.size {
                self.size = size;
                self.relayout_keep();
            }
            self.draw();
            // Pencere boyutu değişimini fark etmek için saniyede bir uyan
            let start = time::uptime_ms();
            match self.term.read_key(Some(1000)) {
                Some(k) => {
                    eof = 0;
                    if !self.key(k) {
                        return;
                    }
                }
                // Süre dolmadan None: giriş kapandı
                None if time::uptime_ms() - start < 500 => {
                    eof += 1;
                    if eof > 3 {
                        return;
                    }
                }
                None => {}
            }
        }
    }
}

/// `-`: standart girişteki HTML
fn from_stdin() -> Raw {
    let body = cli::read_input(None).unwrap_or_else(|e| cli::fail(dil!(format!("standart giriş: {e}" => "standard input: {e}"))));
    let dir = env::current_dir().unwrap_or_default();
    let url = Url::from_user(&fs::join(&dir, "-")).unwrap();
    Raw { url, content_type: "text/html".to_string(), body, info: Vec::new() }
}

/// Sayfayı düz metin olarak yazar.
fn dump(mut net: Net, target: Option<Url>, view: View, width: usize, list: bool, source: bool) -> i32 {
    let mut images = Images::new();
    let mut raw = match target {
        None => from_stdin(),
        Some(u) => match load(&mut net, Request { url: u, body: None }, Default::default(), &|_| {}) {
            Ok(r) => r,
            Err(Fail::Message(m)) => cli::fail(m),
            Err(Fail::Cancelled) => return 130,
        },
    };
    let mut hops = 0;
    let (d, code) = loop {
        let bad = raw.info.iter().any(|(k, v)| k == dil!("Durum", "Status") && !v.starts_with('2'));
        if bad {
            dil!(eprintln!("gez: sunucu yanıtı: {}" => "gez: server response: {}", raw.info[0].1));
        }
        if raw.info.iter().any(|(k, _)| k == dil!("Uyarı", "Warning")) {
            dil!(eprintln!("gez: yanıt yarıda kesildi, sayfa eksik" => "gez: the response was cut short, the page is incomplete"));
        }
        if source {
            let _ = io::write_bytes(1, &raw.body);
            net.close();
            return bad as i32;
        }
        let local = raw.url.scheme == "file";
        match Doc::load(raw, &mut images) {
            Ok(d) => match d.redirect.clone().filter(|u| hops < 5 && (u.is_http() || local && u.scheme == "file")) {
                Some(u) => {
                    hops += 1;
                    raw = match load(&mut net, Request { url: u, body: None }, Default::default(), &|_| {}) {
                        Ok(r) => r,
                        Err(Fail::Message(m)) => cli::fail(m),
                        Err(Fail::Cancelled) => return 130,
                    };
                }
                None => break (d, bad as i32),
            },
            Err(r) => cli::fail(dil!(format!("{} metin olarak gösterilemiyor ({}); indirmek için fetch kullanın" => "{} cannot be shown as text ({}); use fetch to download it", r.url, r.content_type))),
        }
    };
    net.close();
    let mut d = d;
    d.layout(width, &view, &images);
    print!("{}", d.page.to_text(list));
    code
}

fn main() -> i32 {
    let a = cli::parse("wcx");
    if a.help_requested() || a.free.len() > 1 {
        cli::usage(
            dil!("[-d [-b] [-w SÜTUN] | -k | -m | -s] [-c KÖKLER.pem] [-x VEKİL] [ADRES | DOSYA | DİZİN | -]\n  Metin tabanlı web tarayıcısı; tuşlar için içindeyken h.\n  -d  sayfayı düz metin olarak yaz ve çık (çıktı terminal değilse kendiliğinden)\n  -b  -d ile: bağlantıları numarala, adreslerini sonda listele\n  -k  -d ile: HTML kaynağını yaz\n  -w  -d ile: satır genişliği\n  -m  resimleri göster\n  -s  sayfaların kendi stillerini uygulama\n  -c  ek güvenilen kök sertifikalar (PEM)\n  -x  vekil sunucu (http://ad:port); verilmezse https_proxy / http_proxy\n  --guvensiz  sertifikaları denetleme (yalnızca deneme için)", "[-d [-b] [-w COLUMNS] | -k | -m | -s] [-c ROOTS.pem] [-x PROXY] [ADDRESS | FILE | DIRECTORY | -]\n  Text-mode web browser; press h inside for the keys.\n  -d  print the page as plain text and exit (automatic if the output is not a terminal)\n  -b  with -d: number the links and list their addresses at the end\n  -k  with -d: print the HTML source\n  -w  with -d: line width\n  -m  show images\n  -s  ignore the pages' own styles\n  -c  extra trusted root certificates (PEM)\n  -x  proxy server (http://name:port); https_proxy / http_proxy if not given\n  --guvensiz  do not verify certificates (for testing only)"),
        );
        return if a.help_requested() { 0 } else { 2 };
    }
    let arg = a.free.first().copied();
    let stdin = arg == Some("-");
    let text = a.has('d') || a.has('b') || a.has('k') || !tty::is_tty(1) || !tty::is_tty(0);
    let insecure = a.has_long("guvensiz");
    let net = Net::new(!text, insecure, a.value('c'), a.value('x').map(String::from));
    let target = arg.filter(|_| !stdin).and_then(address);
    let view = View { styles: !a.has('s'), numbers: a.has('b'), images: a.has('m'), wide: false };
    if text {
        if target.is_none() && !stdin {
            cli::fail(dil!("adres gerekli", "address required"));
        }
        let auto = if tty::is_tty(1) { tty::size().0 } else { 80 };
        return dump(net, target, View { images: false, ..view }, a.num('w', auto as i64).clamp(1, 1000) as usize, a.has('b'), a.has('k'));
    }
    let term = Term::new(true);
    let size = term.size();
    let mut b = Browser {
        term,
        screen: Screen::new(),
        net,
        hist: Vec::new(),
        pos: 0,
        view,
        images: Images::new(),
        scaled: Scaled::default(),
        visited: BTreeSet::new(),
        log: Vec::new(),
        search: String::new(),
        message: String::new(),
        size,
    };
    let url = target.unwrap_or_else(|| Url::parse("gez:baslangic").unwrap());
    b.open(Request { url, body: None }, None, false);
    if b.hist.is_empty() {
        // Durduruldu ya da kaydedildi: başlangıç sayfasıyla sür
        let m = core::mem::take(&mut b.message);
        b.open(Request { url: Url::parse("gez:baslangic").unwrap(), body: None }, None, false);
        b.message = m;
    }
    b.run();
    b.net.close();
    0
}
