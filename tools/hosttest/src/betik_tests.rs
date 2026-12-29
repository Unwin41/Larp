//! Sayfa betikleri: tarayıcının `betik` modülü, bellekteki dosyalardan yüklenen
//! sayfalarla. Zaman benzetimlidir; `idle` zamanlayıcıları sonuna dek götürür.

use std::any::Any;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::image::Image;
use crate::web::boxes::{self, Img};
use crate::web::html::{self, Document, NodeId};
use crate::web::motion;
use crate::web::paint::{self, Page};
use crate::web::style::{self, Media, Source, Style, Styles};
use crate::web::{flow, form, url::Url};
use crate::webview::Fonts;

#[allow(unused_imports)]
#[path = "../../../userspace/programs/src/bin/tarayici/betik/mod.rs"]
mod betik;

use betik::{Answer, Ask, Clock, Command, Frames, Input, Place, Script, Setup, View, Wire, WireEvent, Work, WorkEvent};

const VIEW: (f32, f32) = (800.0, 600.0);

pub struct World {
    doc: Document,
    styles: Option<Styles>,
    fields: Vec<form::Field>,
    page: Page,
    scroll: (f32, f32),
    layers: BTreeMap<NodeId, (f32, f32)>,
    cookies: BTreeMap<String, String>,
    pictures: BTreeMap<String, Option<(f32, f32)>>,
    fonts: larp::web::fonts::Names,
    answers: Vec<Option<String>>,
    asked: Vec<(u32, String, String)>,
    surfaces: betik::Surfaces,
    motions: motion::Motions,
    frames: Frames,
    /// Worker'ın `importScripts`'i
    imports: BTreeMap<String, String>,
}

impl World {
    fn new(src: &str) -> World {
        let doc = html::parse_with(src, html::Options { scripting: true, ..Default::default() });
        let mut w = World {
            doc,
            styles: None,
            fields: Vec::new(),
            page: Page { width: 0.0, height: 0.0, draws: Vec::new(), layers: vec![Default::default()], canvas: None, places: BTreeMap::new() },
            scroll: (0.0, 0.0),
            layers: BTreeMap::new(),
            cookies: BTreeMap::new(),
            pictures: BTreeMap::new(),
            fonts: Default::default(),
            answers: Vec::new(),
            asked: Vec::new(),
            surfaces: Default::default(),
            motions: Default::default(),
            frames: Default::default(),
            imports: Default::default(),
        };
        w.layout();
        w
    }
}

impl View for World {
    fn tree(&self) -> &Document {
        &self.doc
    }
    fn tree_mut(&mut self) -> &mut Document {
        &mut self.doc
    }
    fn layout(&mut self) {
        let media = Media { width: VIEW.0, height: VIEW.1 };
        let mut sheet = style::Sheet::default();
        for s in style::sources(&self.doc, &media) {
            if let Source::Inline(css) = s {
                sheet.add(&css, &media);
            }
        }
        let styles = style::compute_at(&self.doc, &style::user_agent(&media), &sheet, media, Some(&mut self.motions));
        self.fields = form::collect(&self.doc);
        let base = Url::parse("http://ornek.com/").unwrap();
        let tree = boxes::build(&boxes::Input { doc: &self.doc, styles: &styles, base: &base, fields: &self.fields, image: &|_| Img::Size(40.0, 20.0) });
        let fonts = Fonts { zoom: 1.0 };
        let root = flow::Flow::new(&fonts, &self.fields, VIEW, tree.blocks).run(&tree.root);
        self.page = paint::paint(&self.doc, &root, VIEW);
        drop(root);
        self.styles = Some(styles);
        self.fonts = sheet.fonts.clone();
    }
    fn page(&self) -> &Page {
        &self.page
    }
    fn style(&self, n: NodeId) -> Option<Rc<Style>> {
        self.styles.as_ref()?.nodes.get(n)?.clone()
    }
    fn pseudo(&self, n: NodeId, after: bool) -> Option<Rc<Style>> {
        let s = self.styles.as_ref()?;
        if after { s.after.get(&n) } else { s.before.get(&n) }.cloned()
    }
    fn viewport(&self) -> (f32, f32) {
        VIEW
    }
    fn fonts(&self) -> larp::web::fonts::Names {
        self.fonts.clone()
    }
    fn zoom(&self) -> f32 {
        1.0
    }
    fn scroll(&self) -> (f32, f32) {
        self.scroll
    }
    fn set_scroll(&mut self, to: (f32, f32)) {
        self.scroll = (to.0.clamp(0.0, (self.page.width - VIEW.0).max(0.0)), to.1.clamp(0.0, (self.page.height - VIEW.1).max(0.0)));
    }
    fn map(&self, layer: usize) -> paint::Map {
        paint::Map::slide(-self.scroll.0, -self.scroll.1).after(&self.page.map(layer, &|_| (0.0, 0.0)))
    }
    fn layer_scroll(&self, n: NodeId) -> (f32, f32) {
        self.layers.get(&n).copied().unwrap_or_default()
    }
    fn set_layer_scroll(&mut self, n: NodeId, to: (f32, f32)) {
        self.layers.insert(n, to);
    }
    fn forget(&mut self, _gone: &[NodeId]) {}
    fn picture(&self, url: &str) -> Option<Option<(f32, f32)>> {
        self.pictures.get(url).copied()
    }
    fn bitmap(&mut self, url: &str) -> Option<(Rc<Image>, f32, f32)> {
        // Sınama resmi: sol yarısı kırmızı, sağ yarısı yarı saydam mavi
        let (w, h) = self.pictures.get(url).copied()??;
        let mut i = Image::new(w as i32, h as i32, 0xffff_0000);
        i.px.iter_mut().enumerate().filter(|(k, _)| *k as i32 % i.w >= i.w / 2).for_each(|(_, p)| *p = 0x8000_00ff);
        Some((Rc::new(i), w, h))
    }
    fn surfaces(&self) -> betik::Surfaces {
        self.surfaces.clone()
    }
    fn motions(&mut self) -> &mut motion::Motions {
        &mut self.motions
    }
    fn cookie(&self) -> String {
        self.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
    }
    fn set_cookie(&mut self, line: &str) {
        if let Some((k, v)) = line.split(';').next().and_then(|p| p.split_once('=')) {
            self.cookies.insert(k.trim().into(), v.trim().into());
        }
    }
    fn dialog(&mut self, kind: u32, text: &str, default: &str) -> Option<String> {
        self.asked.push((kind, text.into(), default.into()));
        if self.answers.is_empty() { None } else { self.answers.remove(0) }
    }
    fn frames(&self) -> Frames {
        self.frames.clone()
    }
    fn import(&mut self, url: &Url) -> Result<(String, String), String> {
        let u = url.to_string();
        self.imports.get(u.strip_prefix("http://ornek.com").unwrap_or("")).map(|t| (u.clone(), t.clone())).ok_or("404".into())
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

struct Time {
    real: std::time::Instant,
    skew: Cell<f64>,
    seed: Cell<u64>,
}

impl Clock for Time {
    fn now(&self) -> f64 {
        1_800_000_000_000.0 + self.uptime()
    }
    fn uptime(&self) -> f64 {
        1000.0 + self.real.elapsed().as_secs_f64() * 1000.0 + self.skew.get()
    }
    fn offset(&self, _utc: f64) -> f64 {
        180.0
    }
    fn random(&self) -> f64 {
        let s = self.seed.get().wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.seed.set(s);
        (s >> 11) as f64 / (1u64 << 53) as f64
    }
    fn locale(&self) -> &str {
        "tr-TR"
    }
}

pub struct Site {
    script: Script,
    view: Option<Box<dyn View>>,
    time: Rc<Time>,
    files: BTreeMap<String, String>,
    /// Tarayıcıya kalan komutlar
    pub out: Vec<Command>,
    pub asks: Vec<Ask>,
    show: bool,
    workers: BTreeMap<u64, Box<Site>>,
}

type Files<'a> = &'a [(&'a str, &'a str)];

impl Site {
    pub fn open(src: &str, files: Files) -> Site {
        let mut s = Self::make(src, files, Place { window: 1, ..Default::default() });
        s.idle();
        s
    }

    fn make(src: &str, files: Files, place: Place) -> Site {
        let time = Rc::new(Time { real: std::time::Instant::now(), skew: Cell::new(0.0), seed: Cell::new(7) });
        let url = Url::parse("http://ornek.com/dizin/sayfa.html?a=1#bir").unwrap();
        let setup = Setup {
            base: url.clone(),
            url,
            referrer: String::new(),
            agent: "Mozilla/5.0 (Larp x86_64) Larp/1".into(),
            charset: "UTF-8".into(),
            local: Default::default(),
            session: Default::default(),
            state: String::new(),
            history: 1,
            place,
        };
        let (script, view) = Script::new(time.clone(), setup, Box::new(World::new(src)));
        let files = files.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Site { script, view: Some(view), time, files, out: Vec::new(), asks: Vec::new(), show: std::env::var("GOSTER").is_ok(), workers: Default::default() }
    }

    pub fn enter<R>(&mut self, f: impl FnOnce(&mut Script) -> R) -> R {
        let now = self.time.uptime();
        self.world(|w| w.motions.now = now);
        let view = self.view.take().unwrap();
        let (view, r) = self.script.enter(view, true, f);
        self.view = Some(view);
        r
    }

    fn world(&mut self, f: impl FnOnce(&mut World)) {
        let mut w = self.view.take().unwrap().into_any().downcast::<World>().unwrap();
        f(&mut w);
        self.view = Some(w);
    }

    /// Bekleyen her şey bitene dek: betikler, istekler, zamanlayıcılar, kareler
    pub fn idle(&mut self) {
        for _ in 0..400 {
            self.enter(|s| s.pump(false, false));
            let list = std::mem::take(&mut self.script.state().out);
            let mut worked = false;
            for c in list {
                match c {
                    Command::Fetch(id, ask) => {
                        worked = true;
                        let r = self.serve(&ask);
                        self.asks.push(ask);
                        self.enter(|s| s.answer(id, r));
                    }
                    Command::Picture(u) => {
                        worked = true;
                        let size = (!u.contains("yok")).then_some((40.0, 20.0));
                        self.world(|w| _ = w.pictures.insert(u.clone(), size));
                        self.enter(|s| s.arrived(&u, size.is_some(), false));
                    }
                    Command::Work(id, Work::Open { url, text, module, name }) => {
                        worked = true;
                        let files: Vec<(&str, &str)> = self.files.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                        let mut w = Site::make("", &files, Place { name, stop: Some(Default::default()), ..Default::default() });
                        let imports = self.files.clone();
                        w.world(|v| v.imports = imports);
                        let text = text.or_else(|| larp::web::url::parse_data(&url.path).map(|d| String::from_utf8(d.1).unwrap()));
                        let text = text.or_else(|| self.files.get(&url.path).cloned()).unwrap();
                        let url = url.to_string();
                        if module { w.enter(|s| s.run_worker(&url, &format!("import({url:?})"))) } else { w.enter(|s| s.run_worker(&url, &text)) }
                        self.workers.insert(id, Box::new(w));
                    }
                    Command::Work(id, Work::Post(b)) => {
                        worked = true;
                        if let Some(w) = self.workers.get_mut(&id) {
                            w.enter(|s| s.mail(b));
                        }
                    }
                    Command::Work(id, Work::Stop) => _ = self.workers.remove(&id),
                    // Yankı sunucusu
                    Command::Wire(id, w) => {
                        worked = true;
                        let list = match w {
                            Wire::Open { protocols, .. } => vec![WireEvent::Open(protocols.last().cloned().unwrap_or_default())],
                            Wire::Text(t) => vec![WireEvent::Sent(t.len()), WireEvent::Text(format!("yankı {t}"))],
                            Wire::Data(d) => vec![WireEvent::Sent(d.len()), WireEvent::Data(d.into_iter().rev().collect())],
                            Wire::Close(code, reason) => vec![WireEvent::Closing, WireEvent::Close { code, reason, clean: true }],
                            Wire::Stream { last, .. } => ["\u{feff}: yorum\ndata: bir\nda", "ta: iki\r\n\r", "\nevent: özel\nid: 7\ndata:üç\n\ndata: yarım\n"]
                                .into_iter()
                                .map(|t| WireEvent::Text(t.into()))
                                .fold(vec![WireEvent::Open("http://ornek.com".into())], |mut v, t| {
                                    v.push(t);
                                    v
                                })
                                .into_iter()
                                .chain([WireEvent::Close { code: 0, reason: if last == "7" { "bitti".into() } else { String::new() }, clean: true }])
                                .collect(),
                        };
                        for e in list {
                            self.enter(|s| s.wire(id, e));
                        }
                    }
                    c => self.out.push(c),
                }
            }
            for id in self.workers.keys().copied().collect::<Vec<_>>() {
                let mut w = self.workers.remove(&id).unwrap();
                w.idle();
                let mut end = false;
                for c in std::mem::take(&mut w.out) {
                    worked = true;
                    match c {
                        Command::Reply(e) => {
                            end |= e == WorkEvent::End;
                            self.enter(|s| s.worked(id, e));
                        }
                        c => panic!("{c:?}"),
                    }
                }
                if !end {
                    self.workers.insert(id, w);
                }
            }
            if worked {
                continue;
            }
            if self.script.state().wants_frame {
                self.time.skew.set(self.time.skew.get() + 16.0);
                self.enter(|s| s.frame());
                continue;
            }
            // Geçiş ve animasyonların sıradaki karesi
            let mut wake = None;
            self.world(|w| wake = w.motions.wake());
            if let Some(ms) = wake.filter(|ms| *ms < self.script.next_timer().map_or(20_000.0, |t| t as f64)) {
                self.time.skew.set(self.time.skew.get() + ms.max(16.0));
                let (now, mut told) = (self.time.uptime(), Vec::new());
                self.world(|w| {
                    if !matches!(w.motions.advance(now), motion::Step::Idle) {
                        w.layout();
                    }
                    told = std::mem::take(&mut w.motions.told);
                });
                self.enter(|s| s.moved(&told));
                continue;
            }
            match self.script.next_timer() {
                Some(ms) if ms < 20_000 => {
                    self.time.skew.set(self.time.skew.get() + ms as f64 + 1.0);
                    self.enter(|s| s.run_timers());
                }
                _ => return,
            }
        }
    }

    fn serve(&self, ask: &Ask) -> Result<Answer, String> {
        if let Some(r) = betik::local(ask) {
            return r;
        }
        let url = ask.url.without_fragment().to_string();
        let path = url.strip_prefix("http://ornek.com").unwrap_or(&url).to_string();
        let head = |ty: &str| vec![("content-type".to_string(), ty.to_string()), ("x-ozel".to_string(), "42".to_string())];
        if path == "/yanki" {
            let body = format!("{} {}", ask.method, String::from_utf8_lossy(ask.body.as_deref().unwrap_or_default()));
            return Ok(Answer { status: 200, reason: "OK".into(), url: ask.url.clone(), headers: head("text/plain"), body: body.into_bytes() });
        }
        if path == "/yazi.ttf" {
            let body = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/data/fonts/DejaVuSans-Bold.ttf")).unwrap();
            return Ok(Answer { status: 200, reason: "OK".into(), url: ask.url.clone(), headers: head("font/ttf"), body });
        }
        Ok(match self.files.get(&path) {
            Some(t) => {
                let ty = if path.ends_with(".json") {
                    "application/json"
                } else if path.ends_with("js") {
                    "text/javascript"
                } else {
                    "text/html"
                };
                Answer { status: 200, reason: "OK".into(), url: ask.url.clone(), headers: head(ty), body: t.clone().into_bytes() }
            }
            None => Answer { status: 404, reason: "Not Found".into(), url: ask.url.clone(), headers: head("text/plain"), body: b"yok".to_vec() },
        })
    }

    pub fn eval(&mut self, code: &str) -> String {
        let r = self.enter(|s| s.eval(code));
        self.idle();
        r
    }

    pub fn log(&mut self) -> Vec<String> {
        let v: Vec<String> = std::mem::take(&mut self.script.state().log).into_iter().map(|(k, t)| if k == ' ' { t } else { format!("{k}{t}") }).collect();
        if self.show {
            println!("{}", v.join("\n"));
        }
        v
    }

    fn node(&mut self, sel: &str) -> NodeId {
        let id = self.eval(&format!("(() => {{ const e = document.querySelector({sel:?}); if (!e) throw Error('yok: {sel}'); e.setAttribute('isaret', ''); return 1 }})()"));
        assert_eq!(id, "1");
        let t = self.view.as_ref().unwrap().tree();
        let n = t.descendants(html::DOCUMENT).find(|&n| t.attr(n, "isaret").is_some()).unwrap();
        self.eval("document.querySelector('[isaret]').removeAttribute('isaret')");
        n
    }

    /// Tarayıcının yaptığı gibi: basma, bırakma, tıklama. Öntanımlı davranış kaldı mı?
    pub fn click(&mut self, sel: &str) -> bool {
        let n = self.node(sel);
        let i = Input { detail: 1.0, x: 5.0, y: 5.0, ..Default::default() };
        let r = self.enter(|s| {
            s.event("mousedown", Some(n), &Input { buttons: 1, ..i.clone() });
            s.event("mouseup", Some(n), &i);
            s.event("click", Some(n), &i)
        });
        self.idle();
        r
    }

    /// Alana yazar, `input` olaylarını dağıtır.
    pub fn write(&mut self, sel: &str, text: &str) {
        let n = self.node(sel);
        self.enter(|s| s.focused(Some(n)));
        for c in text.chars() {
            let data = c.to_string();
            let i = Input { key: data.clone(), key_code: c.to_ascii_uppercase() as u32, ..Default::default() };
            if self.enter(|s| s.event("keydown", Some(n), &i)) {
                self.world(|w| {
                    let old = w.doc.values.get(&n).cloned().unwrap_or_else(|| w.doc.attr(n, "value").unwrap_or("").to_string());
                    w.doc.values.insert(n, old + &data);
                });
                self.enter(|s| s.event("input", Some(n), &Input { data: Some(data), input_type: "insertText", ..Default::default() }));
            }
            self.enter(|s| s.event("keyup", Some(n), &i));
        }
        self.idle();
    }

    pub fn key(&mut self, sel: &str, key: &str, code: u32) -> bool {
        let n = self.node(sel);
        let i = Input { key: key.into(), code: key.into(), key_code: code, ..Default::default() };
        let r = self.enter(|s| s.event("keydown", Some(n), &i));
        self.enter(|s| s.event("keyup", Some(n), &i));
        self.idle();
        r
    }

    pub fn text(&mut self, sel: &str) -> String {
        self.eval(&format!("document.querySelector({sel:?})?.textContent ?? '(yok)'"))
    }
}

fn open(src: &str) -> Site {
    Site::open(&format!("<!doctype html><title>Deneme</title><style>body{{margin:0}}</style>{src}"), &[])
}

/// Betiğin `console.log` satırları
#[track_caller]
fn logs(src: &str, want: &[&str]) {
    let mut s = open(src);
    assert_eq!(s.log(), want);
}

#[test]
fn starts_clean() {
    logs("<p>a</p><script>console.log(1 + 1, document.title, typeof window)</script>", &["2 Deneme object"]);
}

#[test]
fn builds_and_changes_the_tree() {
    logs(
        r##"<div id=k class="a b"><p>bir</p>iki<!--not--></div><script>
        const k = document.getElementById("k");
        console.log(k.tagName, k.children.length, k.childNodes.length, k.childNodes[2].nodeType);
        const p = document.createElement("p");
        p.append("üç", document.createElement("b"));
        k.insertBefore(p, k.firstChild);
        console.log(k.innerHTML);
        p.remove();
        k.classList.add("c", "a"); k.classList.remove("b");
        console.log(k.className, k.classList.length, k.classList[1], [...k.classList].join("|"), k.classList.toggle("z"), k.classList.contains("z"));
        k.innerHTML = "<i>x</i><i>y</i>";
        console.log(k.querySelectorAll("i").length, k.lastElementChild.textContent, k.firstChild.nextSibling === k.lastChild);
        k.firstChild.replaceWith("a", "b");
        console.log(k.textContent, k.childNodes.length); k.normalize(); console.log(k.childNodes.length);
        k.dataset.fooBar = 5; console.log(k.getAttribute("data-foo-bar"), k.dataset.fooBar, "fooBar" in k.dataset, JSON.stringify(k.dataset));
        console.log(k instanceof HTMLDivElement, k instanceof HTMLElement, k instanceof Node, Object.prototype.toString.call(k), document.body instanceof HTMLBodyElement);
        try { k.appendChild(document.documentElement) } catch (e) { console.log(e.name, e instanceof DOMException, e.code) }
        try { k.querySelector("a[") } catch (e) { console.log(e.name) }
        k.outerHTML = "<u id=k>son</u>"; console.log(document.getElementById("k").tagName, window.k.textContent);
        const live = document.getElementsByTagName("u"); document.body.append(document.createElement("u")); console.log(live.length, live[1].tagName, live.item(5));
        const t = document.createElement("template"); t.innerHTML = "<tr><td>1</td></tr>"; console.log(t.content.firstChild.tagName, t.childNodes.length, t.content.cloneNode(true).textContent);
        const s = document.createElementNS("http://www.w3.org/2000/svg", "linearGradient"); console.log(s.tagName, s.namespaceURI.slice(-3), s instanceof SVGElement);
        </script>"##,
        &[
            "DIV 1 3 8",
            "<p>üç<b></b></p><p>bir</p>iki<!--not-->",
            "a c 2 c a|c true true",
            "2 y true",
            "aby 3",
            "2",
            "5 5 true {\"fooBar\":\"5\"}",
            "true true true [object HTMLDivElement] true",
            "HierarchyRequestError true 3",
            "SyntaxError",
            "U son",
            "2 U null",
            "TR 0 1",
            "linearGradient svg true",
        ],
    );
}

#[test]
fn dispatches_events() {
    let mut s = open(
        r##"<div id=d><button id=b onclick="console.log('öznitelik', this.id, event.type); return false">x</button><a id=a href="/git">a</a><input id=c type=checkbox><label id=l for=c>etiket</label></div><script>
        const d = document.getElementById("d"), b = document.getElementById("b");
        for (const [n, o] of [["window", window], ["document", document], ["d", d], ["b", b]]) {
          o.addEventListener("click", (e) => console.log("yakala", n, e.eventPhase), true);
          o.addEventListener("click", (e) => console.log("köpür", n, e.eventPhase, e.target.id, e.currentTarget === o), { once: n === "d" });
        }
        c.addEventListener("change", () => console.log("change", c.checked));
        </script>"##,
    );
    assert!(!s.click("#b"));
    let v = s.log();
    assert_eq!(
        v,
        [
            "yakala window 1",
            "yakala document 1",
            "yakala d 1",
            "yakala b 2",
            "öznitelik b click",
            "köpür b 2 b true",
            "köpür d 3 b true",
            "köpür document 3 b true",
            "köpür window 3 b true"
        ]
    );
    assert!(s.click("#a"));
    s.log();
    assert!(!s.click("#c"));
    assert!(s.log().contains(&"change true".to_string()));
    assert!(!s.click("#l"));
    assert!(s.log().contains(&"change false".to_string()));
    s.eval("b.onclick = null; d.addEventListener('click', e => e.stopPropagation()); 0");
    s.click("#b");
    assert_eq!(s.log(), ["yakala window 1", "yakala document 1", "yakala d 1", "yakala b 2", "köpür b 2 b true"]);
    assert_eq!(s.eval("b.dispatchEvent(new CustomEvent('ozel', {detail: 7, cancelable: true}))"), "true");
    assert_eq!(s.eval("(() => { let r; d.addEventListener('ozel', e => { r = e.detail; e.preventDefault() }); const ok = d.dispatchEvent(new CustomEvent('ozel', {detail: {a: 1}, cancelable: true})); return [ok, r] })()"), "[false, {a: 1}]");
    // Hata öteki dinleyicileri durdurmaz ve `error` olayına düşer
    s.log();
    s.eval("window.onerror = (m) => { console.log('onerror', m); return true }; const x = new EventTarget(); x.addEventListener('q', () => { throw new TypeError('bozuk') }); x.addEventListener('q', () => console.log('ikinci')); x.dispatchEvent(new Event('q')); 0");
    assert_eq!(s.log(), ["onerror Uncaught TypeError: bozuk", "ikinci"]);
}

#[test]
fn runs_scripts_in_order() {
    let mut s = Site::open(
        r##"<!doctype html><head><script>console.log("1", document.readyState, document.body && document.body.children.length)</script>
        <script src="/a.js" async></script><script src="b.js" defer onload="console.log('b yüklendi')"></script><script src="/yok.js" onerror="console.log('yok hata')"></script>
        <script type=module>import x, { y } from "/m.js"; console.log("modül", x, y, import.meta.url.split("?")[0]); const z = await import("./z.js"); console.log(z.default)</script>
        <script nomodule>console.log("eski")</script><script type="text/x-sablon">{{</script></head>
        <body><script>document.write("<p id=w>yazı</p><scr" + "ipt>console.log('yazılan', document.currentScript !== null)</scr" + "ipt>"); console.log("2", document.getElementById("w").textContent)
        document.addEventListener("DOMContentLoaded", () => console.log("DOMContentLoaded", document.readyState)); onload = () => console.log("load", document.readyState);
        const s = document.createElement("script"); s.src = "/ek.js"; s.onload = () => console.log("ek yüklendi"); document.head.append(s);
        const t = document.createElement("script"); t.textContent = "console.log('hemen')"; document.head.append(t); document.body.insertAdjacentHTML("beforeend", "<script>console.log('asla')</scr" + "ipt>")</script>"##,
        &[
            ("/a.js", "console.log('a')"),
            ("/dizin/b.js", "console.log('b')"),
            ("/m.js", "import { k } from './n.js'; export default k * 2; export const y = 'y'"),
            ("/n.js", "export const k = 21"),
            ("/dizin/z.js", "export default 'dinamik'"),
            ("/ek.js", "console.log('ek')"),
        ],
    );
    let v = s.log();
    let at = |t: &str| v.iter().position(|l| l == t).unwrap_or_else(|| panic!("{t} yok: {v:#?}"));
    assert!(at("yok hata") < at("yazılan true"), "{v:#?}");
    assert!(at("yazılan true") < at("2 yazı") && at("2 yazı") < at("b") || at("hemen") < at("b"));
    assert!(at("b") < at("b yüklendi") && at("b yüklendi") < at("modül 42 y http://ornek.com/dizin/sayfa.html"));
    assert!(at("modül 42 y http://ornek.com/dizin/sayfa.html") < at("DOMContentLoaded interactive"));
    assert!(at("ek") < at("ek yüklendi") && at("ek yüklendi") < at("load complete") && at("a") < at("load complete"));
    at("dinamik");
    assert!(!v.iter().any(|l| l == "asla" || l == "eski" || l.starts_with('!')), "{v:#?}");
}

#[test]
fn styles_and_measures() {
    logs(
        r##"<style>#k{width:200px;height:50px;padding:10px;border:1px solid red;color:rgb(1,2,3)} .buyuk{height:80px!important} @media (min-width:100px){#k{margin-top:7px}}</style><div id=k>a</div><div id=s style="height:40px;overflow:auto"><div style="height:200px"></div></div><script>
        const g = getComputedStyle(k); console.log(g.width, g.getPropertyValue("height"), g.color, g.display, g.marginTop, g["padding-left"]);
        const r = k.getBoundingClientRect(); console.log(r.width, r.height, r.top, r.bottom, k.offsetWidth, k.clientWidth, k.offsetTop);
        k.classList.add("buyuk"); console.log(k.offsetHeight);
        k.style.width = "100px"; k.style.setProperty("--renk", "mavi"); k.style.backgroundColor = "blue"; console.log(k.getAttribute("style"), k.offsetWidth, g.getPropertyValue("--renk"), g.backgroundColor);
        k.style.width = ""; k.style.cssText += "; opacity: .5"; console.log(k.style.length, k.style.opacity, k.style.width === "", k.style.cssText);
        console.log(s.scrollHeight, s.clientHeight, s.scrollTop); s.scrollTop = 50; console.log(s.scrollTop); s.scrollTop = 5000; console.log(s.scrollTop);
        console.log(innerWidth, innerHeight, matchMedia("(min-width: 500px)").matches, matchMedia("(max-width: 500px)").matches, CSS.supports("display", "grid"), CSS.supports("yok", "1"));
        const st = document.createElement("style"); document.head.append(st); st.sheet.insertRule("#k { height: 5px !important }", 0); st.sheet.insertRule("#k { padding: 0 !important }", 1); console.log(k.offsetHeight, st.sheet.cssRules.length, st.sheet.cssRules[0].selectorText); st.sheet.deleteRule(0); console.log(k.offsetHeight);
        k.hidden = true; k.style.display = "none"; console.log(k.offsetWidth, k.getClientRects().length, k.offsetParent);
        console.log(document.elementFromPoint(5, 5)?.id, document.documentElement.scrollHeight >= 600);
        </script>"##,
        &[
            "200px 50px rgb(1, 2, 3) block 7px 10px",
            "222 72 7 79 222 220 7",
            "102",
            "width: 100px; --renk: mavi; background-color: blue; 122 mavi rgb(0, 0, 255)",
            "3 .5 true --renk: mavi; background-color: blue; opacity: .5;",
            "200 40 0",
            "50",
            "160",
            "800 600 true false true false",
            "7 2 #k",
            "82",
            "0 0 null",
            " true",
        ],
    );
}

#[test]
fn timers_and_jobs() {
    logs(
        r##"<script>
        setTimeout((a, b) => console.log("t", a, b), 10, 1, 2); const i = setInterval(() => { console.log("i"); if (++n === 3) clearInterval(i) }, 5); let n = 0;
        Promise.resolve().then(() => console.log("söz")); queueMicrotask(() => console.log("mikro")); requestAnimationFrame((t) => console.log("kare", typeof t));
        clearTimeout(setTimeout(() => console.log("asla"), 1)); console.log("düz");
        const c = new MessageChannel(); c.port1.onmessage = (e) => console.log("ileti", e.data.x); c.port2.postMessage({ x: 9 });
        Promise.reject(new Error("tutulmadı")); requestIdleCallback((d) => console.log("boş", d.timeRemaining() > 0));
        </script>"##,
        &[
            "düz",
            "söz",
            "mikro",
            "!Uncaught (in promise) Error: tutulmadı\n    at http://ornek.com/dizin/sayfa.html?a=1#1:6",
            "kare number",
            "ileti 9",
            "boş true",
            "i",
            "t 1 2",
            "i",
            "i",
        ],
    );
}

#[test]
fn talks_to_the_network() {
    let mut s = Site::open(
        r##"<script>(async () => {
        const r = await fetch("/v.json"); console.log(r.ok, r.status, r.headers.get("X-Ozel"), r.url, r.type); console.log((await r.json()).a[1]);
        console.log(await (await fetch("/yanki", { method: "post", body: JSON.stringify({ x: 1 }), headers: { "Content-Type": "application/json" } })).text());
        console.log(await (await fetch("/yanki", { method: "POST", body: new URLSearchParams({ a: "ş ü", b: "&" }) })).text());
        const f = new FormData(); f.append("ad", "değer"); const t = await (await fetch("/yanki", { method: "POST", body: f })).text(); console.log(t.includes('name="ad"\r\n\r\ndeğer\r\n'));
        const y = await fetch("/yok"); console.log(y.ok, y.status, y.statusText, await y.text());
        try { await fetch("http://baska.com/x") } catch (e) { console.log(e.name, e.message) }
        const c = new AbortController(), p = fetch("/v.json", { signal: c.signal }); c.abort(); try { await p } catch (e) { console.log(e.name) }
        const x = new XMLHttpRequest(); x.open("GET", "/v.json"); x.responseType = "json"; x.onload = () => console.log("xhr", x.status, x.response.a.length, x.getResponseHeader("content-type")); x.onreadystatechange = () => console.log("durum", x.readyState); x.send();
        console.log(await (await fetch("data:text/plain;base64,bWVyaGFiYQ==")).text());
        const d = await new Response(new Blob(["bir", "iki"])).arrayBuffer(); console.log(d.byteLength, new TextDecoder().decode(d));
        const reader = new Response("akış").body.getReader(); const { value, done } = await reader.read(); console.log(value.length, done, (await reader.read()).done);
        })()</script>"##,
        &[("/v.json", r#"{"a":[1,2,3]}"#)],
    );
    let mut v = s.log();
    let (xhr, rest): (Vec<_>, Vec<_>) = v.drain(..).partition(|l| l.starts_with("xhr") || l.starts_with("durum"));
    assert_eq!(
        rest,
        [
            "true 200 42 http://ornek.com/v.json basic",
            "2",
            "POST {\"x\":1}",
            "POST a=%C5%9F+%C3%BC&b=%26",
            "true",
            "false 404 Not Found yok",
            "!fetch: cross-origin request to http://baska.com/x was blocked: the server does not allow http://ornek.com",
            "TypeError Failed to fetch",
            "AbortError",
            "merhaba",
            "6 biriki",
            "6 false true"
        ]
    );
    assert_eq!(xhr, ["durum 2", "durum 3", "durum 4", "xhr 200 3 application/json"]);
    let post = s.asks.iter().find(|a| a.method == "POST").unwrap();
    assert!(post.headers.iter().any(|h| h.0.eq_ignore_ascii_case("content-type") && h.1 == "application/json"));
    assert!(post.headers.iter().any(|h| h.0 == "Origin" && h.1 == "http://ornek.com"));
}

#[test]
fn forms_and_fields() {
    let mut s = open(
        r##"<form id=f action="/ara"><input id=q name=q required><input id=e type=email name=e value="x"><select id=s name=s><option>bir<option value=2 selected>iki</select><textarea id=t name=t>
ilk</textarea><input type=radio name=r value=1 id=r1><input type=radio name=r value=2 id=r2 checked><button id=g>Git</button></form><script>
        for (const y of ["keydown", "input", "change", "focus", "blur"]) q.addEventListener(y, (e) => console.log(y, q.value, e.data ?? e.key ?? ""));
        f.addEventListener("submit", (e) => { console.log("submit", e.submitter?.id, new URLSearchParams(new FormData(f)).toString()); if (q.value === "dur") e.preventDefault() });
        console.log(s.value, s.selectedIndex, s.options.length, t.value, f.elements.length, f.elements.q === q, f.q === q, f.action, q.form === f, r2.checked);
        </script>"##,
    );
    assert_eq!(s.log(), ["2 1 2 ilk 7 true true http://ornek.com/ara true true"]);
    s.write("#q", "a");
    assert_eq!(s.log(), ["focus  ", "keydown  a", "input a a"]);
    s.eval("q.value = 'dur'; r1.checked = true; s.value = 'bir'; 0");
    assert_eq!(
        s.eval("[r2.checked, s.selectedIndex, e.validity.typeMismatch, f.checkValidity(), e.validationMessage]"),
        "[false, 0, true, false, \"Lütfen istenen biçimde yazın\"]"
    );
    s.eval("e.value = 'a@b.c'; 0");
    s.log();
    // Düğmeye basmak formu doğrular ve `submit` dağıtır
    assert!(s.click("#g"));
    let (n, b) = (s.node("#f"), s.node("#g"));
    assert!(!s.enter(|x| x.event("submit", Some(n), &Input { related: Some(b), ..Default::default() })));
    assert_eq!(s.log(), ["submit g q=dur&e=a%40b.c&s=bir&t=ilk&r=1"]);
    s.eval("q.value = 'git'; f.requestSubmit(); 0");
    assert!(s.out.iter().any(|c| matches!(c, Command::Submit(x, None) if *x == n)), "{:?}", s.out);
    s.eval("f.reset(); 0");
    assert_eq!(s.eval("[q.value, r2.checked, s.value, t.value]"), "[\"\", true, \"2\", \"ilk\"]");
}

#[test]
fn storage_history_and_location() {
    let mut s = open("<script>console.log(location.href, location.pathname, location.hash, location.search, location.origin)</script>");
    assert_eq!(s.log(), ["http://ornek.com/dizin/sayfa.html?a=1#bir /dizin/sayfa.html #bir ?a=1 http://ornek.com"]);
    assert_eq!(s.eval("localStorage.a = 1; localStorage.setItem('b', 'iki'); [localStorage.length, localStorage.getItem('a'), localStorage.b, localStorage.yok, Object.keys(localStorage), 'a' in localStorage]"), "[2, \"1\", \"iki\", undefined, [\"a\", \"b\"], true]");
    assert_eq!(s.eval("try { localStorage.setItem('c', 'x'.repeat(6e6)) } catch (e) { e.name }"), "\"QuotaExceededError\"");
    assert_eq!(s.eval("document.cookie = 'k=1; path=/'; document.cookie = 'l=2'; document.cookie"), "\"k=1; l=2\"");
    assert_eq!(s.eval("history.pushState({ s: 1 }, '', '?b=2'); [location.search, history.state.s, history.length]"), "[\"?b=2\", 1, 2]");
    assert_eq!(s.eval("try { history.pushState(0, '', 'http://baska.com/') } catch (e) { e.name }"), "\"SecurityError\"");
    s.eval("addEventListener('popstate', (e) => console.log('pop', e.state)); 0");
    let u = Url::parse("http://ornek.com/dizin/sayfa.html?a=1").unwrap();
    s.enter(|x| x.popped(u, "{\"z\":3}".into(), false));
    assert_eq!(s.log(), ["pop {z: 3}"]);
    s.eval("location.href = 'baska.html'; 0");
    assert!(s.out.iter().any(|c| matches!(c, Command::Navigate { url, replace: false } if url.to_string() == "http://ornek.com/dizin/baska.html")), "{:?}", s.out);
    assert_eq!(
        s.eval("(() => { const u = new URL('../x?a=1&b=2#h', 'https://u.v:81/p/q/r'); u.searchParams.append('c', 'ş'); u.hash = ''; u.port = ''; return [u.href, u.host, u.searchParams.get('b'), URL.canParse('yok'), [...new URLSearchParams('?x=1&x=2')].length] })()"),
        "[\"https://u.v/p/x?a=1&b=2&c=%C5%9F\", \"u.v\", \"2\", false, 2]"
    );
}

#[test]
fn observers_and_custom_elements() {
    logs(
        r##"<x-saat ad=ilk></x-saat><div id=d></div><div id=uzak style="margin-top:2000px;height:10px">u</div><script>
        class Saat extends HTMLElement { static observedAttributes = ["ad"]; #k = 3; constructor() { super(); console.log("kur", this.getAttribute("ad")) } connectedCallback() { console.log("bağlandı", this.isConnected, this.#k); this.innerHTML = "<b>s</b>" } disconnectedCallback() { console.log("koptu") } attributeChangedCallback(a, e, y) { console.log("öznitelik", a, e, y) } }
        customElements.define("x-saat", Saat); const x = document.querySelector("x-saat"); console.log(x instanceof Saat, x.firstChild.tagName);
        x.setAttribute("ad", "iki"); x.setAttribute("öteki", 1); x.remove(); const y = new Saat(); console.log(y.localName); d.append(y); d.innerHTML = "<x-saat ad=üç></x-saat>";
        const e = d; new MutationObserver((l) => console.log(l.map((r) => r.type + ":" + (r.attributeName ?? r.addedNodes.length)).join())).observe(d, { childList: true, attributes: true, subtree: true });
        e.append("metin"); e.id = "e"; e.firstChild.title = "t"; e.firstChild.firstChild.append("m");
        new ResizeObserver((l) => console.log("boyut", l[0].contentRect.width)).observe(e);
        const io = new IntersectionObserver((l) => l.forEach((e) => console.log("görünür", e.target.id, e.isIntersecting))); io.observe(uzak); io.observe(e);
        setTimeout(() => { scrollTo(0, 2000); console.log(scrollY > 1000); requestAnimationFrame(() => 0) }, 50);
        </script>"##,
        &[
            "kur ilk",
            "öznitelik ad null ilk",
            "bağlandı true 3",
            "true B",
            "öznitelik ad ilk iki",
            "koptu",
            "kur null",
            "x-saat",
            "bağlandı true 3",
            "koptu",
            "kur üç",
            "öznitelik ad null üç",
            "bağlandı true 3",
            "childList:1,attributes:id,attributes:title,childList:1",
            "boyut 800",
            "görünür uzak false",
            "görünür e true",
            "true",
            "görünür uzak true",
            "görünür e false",
        ],
    );
}

#[test]
fn dialogs_console_and_misc() {
    let mut s = open("<p id=p>a<br>b</p><div style=display:none>gizli</div>");
    s.world(|w| w.answers = vec![None, Some(String::new()), Some("ad".into())]);
    assert_eq!(s.eval("[alert('u'), confirm('o'), prompt('s', 'v'), confirm('x')]"), "[undefined, true, \"ad\", false]");
    s.eval("console.log('%s: %d%%', 'x', 4.7, {a: [1, 'b']}, null); console.warn('dikkat'); console.error(new Map([[1, {}]])); console.group('g'); console.log('iç'); console.groupEnd(); 0");
    assert_eq!(s.log(), ["x: 4% {a: [1, \"b\"]} null", "?dikkat", "!Map(1) {1 => {}}", "g", "  iç"]);
    assert_eq!(s.eval("[p.innerText, document.body.innerText.trim(), btoa('merhaba'), atob('w7w='), structuredClone(new Map([[1, new Date(0)]])).get(1).getTime(), crypto.randomUUID().length]"), "[\"a\\nb\", \"a\\nb\", \"bWVyaGFiYQ==\", \"Ã¼\", 0, 36]");
    assert_eq!(s.eval("[new DOMParser().parseFromString('<title>t</title><p class=x>y', 'text/html').querySelector('.x').textContent, new XMLSerializer().serializeToString(p), navigator.language, navigator.userAgent.includes('Larp')]"), "[\"y\", \"<p id=\\\"p\\\">a<br>b</p>\", \"tr-TR\", true]");
    assert_eq!(
        s.eval("(() => { const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT), v = []; while (w.nextNode()) v.push(w.currentNode.data); return v })()"),
        "[\"a\", \"b\", \"gizli\"]"
    );
    assert_eq!(s.eval("(() => { const r = document.createRange(); r.selectNodeContents(p); r.setStart(p.firstChild, 1); return [r.toString(), r.collapsed, r.cloneContents().childNodes.length] })()"), "[\"b\", false, 3]");
}

#[test]
fn stops_endless_scripts() {
    let mut s = open("<script>setTimeout(() => console.log('sonraki'), 0)</script><button id=b onclick='for(;;);'>x</button>");
    s.log();
    s.click("#b");
    assert!(s.log().iter().any(|l| l.contains("durduruldu")));
    assert_eq!(s.eval("1 + 1"), "2");
}

#[test]
fn frees_dropped_nodes() {
    let mut s = open("<div id=d></div><script>var tut = document.createElement('p'); tut.innerHTML = '<b>kal</b>'; tut.firstChild.ozel = 5; tut = tut.firstChild;</script>");
    for _ in 0..20 {
        s.eval("for (let i = 0; i < 3000; i++) { const e = document.createElement('i'); e.append('x'); if (i % 100 === 0) { d.textContent = ''; d.append(e) } } 0");
    }
    let n = s.view.as_ref().unwrap().tree().nodes.len();
    assert!(n < 40_000, "{n} düğüm");
    assert_eq!(s.eval("[tut.ozel, tut.parentNode.outerHTML]"), "[5, \"<p><b>kal</b></p>\"]");
}

/// Yayımlanmış kitaplıklar. Depoda yer almazlar: npm paketlerinin açıldığı dizin
/// `LARP_NPM` ile verilir (`<ad>-<sürüm>/package/…`), yoksa sınama atlanır.
fn library(paths: &[&str], src: &str) -> Option<Site> {
    let root = std::env::var("LARP_NPM").ok()?;
    let read = |p: &str| std::fs::read_to_string(format!("{root}/{p}")).unwrap_or_else(|e| panic!("{p}: {e}"));
    let names: Vec<String> = (0..paths.len()).map(|i| format!("/k{i}.js")).collect();
    let texts: Vec<String> = paths.iter().map(|p| read(p)).collect();
    let mut files: Vec<(&str, &str)> = names.iter().zip(&texts).map(|(a, b)| (a.as_str(), b.as_str())).collect();
    files.extend([("/v.json", r#"{"a":[1,2,3]}"#), ("/parca.html", "<b id=yeni hx-get='/parca2.html' hx-trigger=click>parça</b>"), ("/parca2.html", "<u>iki</u>")]);
    let tags: String = names.iter().map(|n| format!("<script src={n}></script>")).collect();
    Some(Site::open(&format!("<!doctype html><title>k</title>{tags}{src}"), &files))
}

const REACT: &str = r##"<div id=kok></div><script>
const { useState, useEffect, useRef, createElement: h } = React;
function Is({ ad, sil }) { useEffect(() => { console.log("geldi", ad); return () => console.log("gitti", ad) }, []); return h("li", { className: "is" }, ad, h("button", { onClick: sil, className: "sil" }, "x")) }
function App() {
  const [l, setL] = useState(["bir"]), [t, setT] = useState(""), r = useRef();
  return h("form", { onSubmit: (e) => { e.preventDefault(); setL([...l, t]); setT("") } },
    h("input", { id: "t", ref: r, value: t, onChange: (e) => setT(e.target.value.toUpperCase()) }), h("p", { style: { color: t ? "red" : "blue", marginTop: 4 } }, `${l.length} iş`),
    h("ul", null, l.map((x) => h(Is, { key: x, ad: x, sil: () => setL(l.filter((y) => y !== x)) }))), h("button", { id: "ekle" }, "Ekle"));
}
ReactDOM.createRoot(document.getElementById("kok")).render(h(App));
</script>"##;

fn todo(mut s: Site) {
    assert_eq!(s.log(), ["geldi bir"]);
    assert_eq!(s.text("p"), "\"1 iş\"");
    s.write("#t", "iki");
    assert_eq!(s.eval("[document.querySelector('#t').value, document.querySelector('p').style.color]"), "[\"IKI\", \"red\"]");
    s.click("#ekle");
    let (f, b) = (s.node("form"), s.node("#ekle"));
    assert!(!s.enter(|x| x.event("submit", Some(f), &Input { related: Some(b), ..Default::default() })));
    s.idle();
    assert_eq!(s.log(), ["geldi IKI"]);
    assert_eq!(s.eval("[document.querySelector('ul').textContent, document.querySelector('#t').value]"), "[\"birxIKIx\", \"\"]");
    s.click(".sil");
    assert_eq!(s.log(), ["gitti bir"]);
    assert_eq!(s.text("ul"), "\"IKIx\"");
}

#[test]
fn runs_react() {
    let kit = |k| ["react-18.3.1/package/umd/react.K.js", "react-dom-18.3.1/package/umd/react-dom.K.js"].map(|p: &str| p.replace("K", k));
    for k in ["production.min", "development"] {
        let p = kit(k);
        if let Some(s) = library(&[&p[0], &p[1]], REACT) {
            s.script.state().log.retain(|l| !l.1.contains("React DevTools"));
            todo(s);
        }
    }
}

#[test]
fn runs_vue() {
    for k in ["vue.global.prod.js", "vue.global.js"] {
        let src = r##"<div id=app><p :class="{ var: n > 1 }">{{ n }} / {{ iki }}</p><button @click="n++">+</button><input v-model.trim="ad"><i v-if="ad">Merhaba {{ ad }}</i><li v-for="(x, i) in l" :key="x">{{ i }}{{ x }}</li><Sayi :v="n" @bit="l.push('z')"></Sayi></div><script>
        const Sayi = { props: ["v"], emits: ["bit"], template: `<em @click="$emit('bit')"><slot>s</slot>{{ v * 10 }}</em>`, mounted() { console.log("bağlandı", this.$el.tagName) } };
        Vue.createApp({ components: { Sayi }, data: () => ({ n: 1, ad: "", l: ["a", "b"] }), computed: { iki() { return this.n * 2 } }, watch: { n(y, e) { console.log("n", e, y) } } }).mount("#app");
        </script>"##;
        let Some(mut s) = library(&[&format!("vue-3.4.38/package/dist/{k}")], src) else { return };
        s.script.state().log.retain(|l| !l.1.contains("development build"));
        assert_eq!(s.log(), ["bağlandı EM"]);
        assert_eq!(s.eval("app.innerText.replace(/\\s+/g, ' ')"), "\"1 / 2 + 0a 1b s10\"");
        s.click("button");
        s.write("input", "Ali");
        s.click("em");
        assert_eq!(s.log(), ["n 1 2"]);
        assert_eq!(
            s.eval("[app.querySelector('p').className, app.querySelector('i').textContent, app.querySelectorAll('li').length, app.querySelector('em').textContent]"),
            "[\"var\", \"Merhaba Ali\", 3, \"s20\"]"
        );
    }
}

#[test]
fn runs_jquery() {
    let src = r##"<ul id=l><li>a<li class=s>b</ul><div id=k style="width:50px">x</div><input id=i value=v><script>
    $(function () {
      console.log($("#l li").length, $("li.s").text(), $("li:first").text(), $("li:not(.s)").length, $("#k").width(), $("#i").val(), $("#l > li:eq(1)").index());
      $("#l").append($("<li>", { text: "c", class: "yeni", click: () => console.log("yeni tık") })).on("click", "li", function (e) { console.log("vekil", $(this).text(), e.type) });
      $("#k").css({ color: "red", width: 80 }).addClass("z").attr("data-x", 5).data("y", { q: 1 }); console.log($("#k").css("color"), $("#k").outerWidth(), $("#k").data("x"), $("#k").data("y").q, $("#k").hasClass("z"));
      $.getJSON("/v.json").done((d, s, x) => console.log("json", d.a.length, s, x.status)); $.ajax({ url: "/yanki", method: "POST", data: { a: 1, b: ["x", "y"] } }).then((t) => console.log(t)); $.get("/yok").fail((x) => console.log("hata", x.status));
      $("#k").fadeOut(100, () => console.log("söndü", $("#k").is(":visible"))); $("#k").load("/parca.html", () => console.log("load", $("#yeni").text()));
      $("<div><script>console.log('betikli ek')</scr" + "ipt></div>").appendTo("body");
    });</script>"##;
    let Some(mut s) = library(&["jquery-3.7.1/package/dist/jquery.min.js"], src) else { return };
    let v = s.log();
    for want in ["2 b a 1 50 v 1", "rgb(255, 0, 0) 80 5 1 true", "json 3 success 200", "POST a=1&b%5B%5D=x&b%5B%5D=y", "hata 404", "söndü false", "load parça", "betikli ek"] {
        assert!(v.iter().any(|l| l == want), "{want} yok: {v:#?}");
    }
    s.click(".yeni");
    assert_eq!(s.log(), ["yeni tık", "vekil c click"]);
}

#[test]
fn runs_small_frameworks() {
    let src = r##"<div id=kok></div><script>const { h, render } = preact, { useState } = preactHooks; function S() { const [n, s] = useState(0); return h("button", { onClick: () => s(n + 1), class: n > 0 ? "a" : null }, "n=", n) } render(h(S), kok)</script>"##;
    if let Some(mut s) = library(&["preact-10.24.0/package/dist/preact.umd.js", "preact-10.24.0/package/hooks/dist/hooks.umd.js"], src) {
        s.click("button");
        s.click("button");
        assert_eq!(s.eval("kok.innerHTML"), "\"<button class=\\\"a\\\">n=2</button>\"");
        assert!(s.log().is_empty());
    }
    let src = r##"<div x-data="{ acik: false, ad: 'x', l: [1, 2] }"><button @click="acik = !acik; l.push(3)">b</button><p x-show="acik" x-text="ad + l.length"></p><input x-model="ad"><template x-for="i in l"><li x-text="i * 2"></li></template></div>"##;
    if let Some(mut s) = library(&["alpinejs-3.14.1/package/dist/cdn.min.js"], src) {
        assert_eq!(s.log(), Vec::<String>::new());
        assert_eq!(s.eval("[document.querySelector('p').style.display, document.querySelectorAll('li').length]"), "[\"none\", 2]");
        s.click("button");
        s.write("input", "y");
        assert_eq!(
            s.eval("[document.querySelector('p').style.display, document.querySelector('p').textContent, [...document.querySelectorAll('li')].map(x => x.textContent).join()]"),
            "[\"\", \"xy3\", \"2,4,6\"]"
        );
    }
    let src = r##"<button hx-get="/parca.html" hx-target="#h">al</button><div id=h></div><form hx-post="/yanki" hx-swap=outerHTML><input name=a value=5></form>"##;
    if let Some(mut s) = library(&["htmx.org-1.9.12/package/dist/htmx.min.js"], src) {
        s.click("button");
        assert_eq!(s.text("#h"), "\"parça\"");
        s.click("#yeni");
        assert_eq!(s.eval("h.innerHTML.includes('<u>iki</u>')"), "true");
        let f = s.node("form");
        assert!(!s.enter(|x| x.event("submit", Some(f), &Input::default())));
        s.idle();
        assert_eq!(s.eval("document.body.textContent.includes('POST a=5')"), "true");
        assert!(s.log().is_empty());
    }
}

#[test]
fn runs_d3() {
    let src = r##"<div id=g></div><script>const v = [3, 7, 5], y = d3.scaleLinear([0, 7], [0, 70]), s = d3.select("#g").append("svg").attr("width", 100).attr("height", 70);
    s.selectAll("rect").data(v).join("rect").attr("x", (d, i) => i * 20).attr("height", y).attr("fill", "teal").on("click", (e, d) => console.log("d", d)); s.append("g").call(d3.axisBottom(d3.scaleLinear([0, 1], [0, 50])).ticks(2));
    console.log(s.selectAll("rect").size(), s.select("rect").attr("height"), g.querySelector("svg").namespaceURI, g.querySelectorAll(".tick text").length); s.selectAll("rect").transition().duration(50).attr("height", 1).on("end", (d, i) => i === 2 && console.log("bitti", s.select("rect").attr("height")))</script>"##;
    let Some(mut s) = library(&["d3-7.9.0/package/dist/d3.min.js"], src) else { return };
    assert_eq!(s.log(), ["3 30 http://www.w3.org/2000/svg 3", "bitti 1"]);
    s.click("rect");
    assert_eq!(s.log(), ["d 3"]);
}

#[test]
fn draws_on_canvas() {
    let mut s = Site::open(
        r##"<canvas id=c width=40 height=30>yedek</canvas><canvas id=d></canvas><script>
        const c = document.getElementById("c"), x = c.getContext("2d");
        const px = (a, b, k = x) => [...k.getImageData(a, b, 1, 1).data].join();
        console.log(x === c.getContext("2d"), c.getContext("webgl"), x.canvas === c, c.offsetWidth, c.offsetHeight, document.getElementById("d").width, String(x));
        x.fillStyle = "red"; x.fillRect(0, 0, 10, 10); x.fillStyle = "rgba(0,0,255,.5)"; x.fillRect(5, 5, 10, 10);
        console.log(px(1, 1), px(6, 6), px(12, 12), px(20, 20), x.fillStyle);
        x.clearRect(0, 0, 40, 30); console.log(px(1, 1)); x.fillStyle = "yok"; console.log(x.fillStyle);
        x.save(); x.translate(20, 15); x.rotate(Math.PI / 2); x.scale(2, 1); x.fillStyle = "#0f0"; x.fillRect(0, 0, 5, 3); x.restore();
        console.log(px(19, 16), px(18, 24), px(16, 20), px(21, 16), x.fillStyle, x.getTransform().isIdentity);
        x.reset(); x.beginPath(); x.arc(20, 15, 10, 0, Math.PI * 2); x.fill(); console.log(px(20, 15), px(11, 6), px(11, 15), x.isPointInPath(20, 15), x.isPointInPath(11, 6));
        x.reset(); x.lineWidth = 4; x.strokeStyle = "blue"; x.moveTo(0, 10); x.lineTo(40, 10); x.stroke(); console.log(px(5, 8), px(5, 11), px(5, 12));
        x.reset(); const g = x.createLinearGradient(0, 0, 40, 0); g.addColorStop(0, "black"); g.addColorStop(1, "white"); x.fillStyle = g; x.fillRect(0, 0, 40, 30);
        const v = x.getImageData(0, 5, 40, 1).data; console.log(v[0] < 8, v[4 * 39] > 247, Math.abs(v[4 * 20] - 129) < 4, x.fillStyle === g);
        x.reset(); x.beginPath(); x.rect(5, 5, 10, 10); x.clip(); x.fillRect(0, 0, 40, 30); console.log(px(4, 4), px(6, 6), px(16, 6));
        x.reset(); x.fillStyle = "red"; x.fillRect(0, 0, 20, 20); x.globalCompositeOperation = "destination-out"; x.fillRect(10, 0, 10, 20); console.log(px(5, 5), px(15, 5));
        x.globalCompositeOperation = "copy"; x.fillStyle = "lime"; x.fillRect(0, 0, 5, 5); console.log(px(2, 2), px(8, 8), x.globalCompositeOperation); x.globalCompositeOperation = "olmaz"; console.log(x.globalCompositeOperation);
        x.reset(); x.shadowColor = "black"; x.shadowOffsetX = 10; x.fillStyle = "red"; x.fillRect(0, 0, 5, 5); console.log(px(2, 2), px(12, 2), px(7, 2));
        x.reset(); const e = document.createElement("canvas"); e.width = e.height = 4; const y = e.getContext("2d"); y.fillStyle = "#123456"; y.fillRect(0, 0, 2, 4);
        x.drawImage(e, 10, 10); x.imageSmoothingEnabled = false; x.drawImage(e, 0, 0, 2, 2, 20, 0, 8, 8); console.log(px(10, 10), px(12, 10), px(27, 7), px(28, 7));
        x.fillStyle = x.createPattern(e, "repeat"); x.fillRect(0, 20, 40, 10); console.log(px(4, 24), px(6, 24));
        const d = x.createImageData(2, 2); d.data.set([1, 2, 3, 255, 4, 5, 6, 128]); x.putImageData(d, 30, 0); console.log(px(30, 0), px(31, 0), px(30, 1), d.width, d.data.length);
        x.reset(); x.font = "bold 20px Arial, sans-serif"; const m = x.measureText("Larp"); console.log(x.font, m.width > 30 && m.width < 60, m.actualBoundingBoxAscent > 10, new Set(["left", "center"].map((a) => { x.textAlign = a; return x.measureText("Larp").actualBoundingBoxLeft | 0; })).size);
        x.textAlign = "left"; x.fillText("■", 0, 25); let dolu = 0; for (const [i, b] of x.getImageData(0, 0, 40, 30).data.entries()) if (i % 4 === 3 && b > 128) dolu++; console.log(dolu > 60);
        x.reset(); const p = new Path2D("M0 0h10v10h-10z"), q = new Path2D(); q.addPath(p, new DOMMatrix([1, 0, 0, 1, 20, 0])); x.fill(q); console.log(px(5, 5), px(25, 5), x.isPointInPath(p, 5, 5));
        console.log(c.toDataURL().slice(0, 30)); c.width = 40; console.log(px(25, 5), x.fillStyle);
        c.setAttribute("width", "50"); console.log(c.width, c.offsetWidth); c.toBlob((b) => console.log("blob", b.type, b.size > 50));
        const o = new OffscreenCanvas(3, 3); o.getContext("2d").fillRect(0, 0, 3, 3); x.drawImage(o.transferToImageBitmap(), 0, 0); console.log(px(1, 1), px(3, 3));
        for (const f of [() => x.getImageData(0, 0, 0, 1), () => x.arc(0, 0, -1, 0, 1), () => g.addColorStop(2, "red"), () => g.addColorStop(0, "olmaz"), () => x.drawImage({}, 0, 0), () => new CanvasRenderingContext2D()]) try { f(); console.log("hata yok"); } catch (h) { console.log(h.name); }
        for (const u of ["/yerli.png", "http://baska.com/r.png"]) { const i = new Image(); i.src = u; i.onload = () => { x.reset(); x.drawImage(i, 0, 0); try { console.log(px(1, 1), px(30, 1)); } catch (h) { console.log(h.name); } }; }
        </script>"##,
        &[],
    );
    let clear = "0,0,0,0";
    let want = [
        "true null true 40 30 300 [object CanvasRenderingContext2D]",
        "255,0,0,255 127,0,128,255 0,0,255,128 0,0,0,0 rgba(0, 0, 255, 0.5)",
        clear,
        "rgba(0, 0, 255, 0.5)",
        "0,255,0,255 0,255,0,255 0,0,0,0 0,0,0,0 rgba(0, 0, 255, 0.5) true",
        "0,0,0,255 0,0,0,0 0,0,0,255 true false",
        "0,0,255,255 0,0,255,255 0,0,0,0",
        "true true true true",
        "0,0,0,0 0,0,0,255 0,0,0,0",
        "255,0,0,255 0,0,0,0",
        "0,255,0,255 0,0,0,0 copy",
        "copy",
        "255,0,0,255 0,0,0,255 0,0,0,0",
        "18,52,86,255 0,0,0,0 18,52,86,255 0,0,0,0",
        "18,52,86,255 0,0,0,0",
        "1,2,3,255 4,5,6,128 0,0,0,0 2 16",
        "bold 20px Arial, sans-serif true true 2",
        "true",
        "0,0,0,0 0,0,0,255 true",
        "data:image/png;base64,iVBORw0K",
        "0,0,0,0 #000000",
        "50 50",
        "0,0,0,255 0,0,0,0",
        "IndexSizeError",
        "IndexSizeError",
        "IndexSizeError",
        "SyntaxError",
        "TypeError",
        "TypeError",
        "255,0,0,255 0,0,255,128",
        "SecurityError",
        "blob image/png true",
    ];
    let log = s.log();
    for (g, w) in log.iter().zip(want) {
        assert_eq!(g, w, "{log:#?}");
    }
    assert_eq!(log.len(), want.len(), "{log:#?}");
}

#[test]
fn moves() {
    let mut s = Site::open(
        "<style>#a{transition:width 2s linear,opacity 1s;width:100px;height:10px}#a.g{width:200px;opacity:0}@keyframes k{from{margin-left:0}to{margin-left:50px}}#b{animation:k .9s 2 forwards;height:5px}</style><div id=a></div><div id=b></div><div id=c>c</div>
        <script>
        const L = (...v) => console.log(...v), a = document.getElementById('a'), b = document.getElementById('b'), c = document.getElementById('c');
        for (const t of ['transitionstart', 'transitionend', 'animationstart', 'animationiteration', 'animationend']) document.addEventListener(t, (e) => L(t, e.target.id, e.propertyName ?? e.animationName, e.elapsedTime.toFixed(2)));
        const w = () => parseFloat(getComputedStyle(a).width);
        L(w());
        a.className = 'g';
        L(w());
        setTimeout(() => L(w() > 110 && w() < 190), 1000);
        setTimeout(() => {
            L(w(), getComputedStyle(a).opacity, getComputedStyle(b).marginLeft);
            const m = c.animate([{ opacity: 0, transform: 'translateX(0)' }, { opacity: 1, transform: 'translateX(100px)' }], { duration: 2000, fill: 'forwards', easing: 'linear' });
            L(m.playState, c.getAnimations().length, document.getAnimations().length);
            m.onfinish = (e) => L('bitti', e.type, m.playState, m.currentTime, c.getBoundingClientRect().x > 100);
            setTimeout(() => { const o = +getComputedStyle(c).opacity; L(o > .2 && o < .9); m.pause(); const t = m.currentTime; setTimeout(() => { L(m.playState, Math.abs(m.currentTime - t) < 100); m.play(); }, 3000); }, 1000);
            m.finished.then(() => setTimeout(() => { m.cancel(); L(m.playState, getComputedStyle(c).opacity);
                const n = c.animate({ width: ['10px', '20px'] }, 500); n.cancel(); n.finished.catch(() => { });
                const h = document.createElement('div'); h.animate({ opacity: [0, 1] }, 300).finished.then(() => L('kopuk bitti'));
            }, 50));
        }, 4000);
        </script>",
        &[],
    );
    let l = s.log();
    let want = [
        "100",
        "100",
        "transitionstart a opacity 0.00",
        "transitionstart a width 0.00",
        "animationstart b k 0.00",
        "true",
        "animationiteration b k 0.90",
        "transitionend a opacity 1.00",
        "transitionend a width 2.00",
        "animationend b k 1.80",
        "200 0 50px",
        "running 1 1",
        "true",
        "paused true",
        "bitti finish finished 2000 true",
        "idle 1",
        "kopuk bitti",
    ];
    let (mut got, mut exp) = (l.clone(), want.map(String::from).to_vec());
    // Aynı karede olabilenlerin sırası önemli değil
    got[2..10].sort();
    exp[2..10].sort();
    assert_eq!(got, exp, "{l:#?}");
}

#[test]
fn loads_fonts() {
    let mut s = Site::open(
        r##"<style>@font-face { font-family: Sayfa; src: url("/yok.woff2") format("woff2"), url(http://ornek.com/yazi.ttf) } @font-face { font-family: Kayip; src: url(http://ornek.com/kayip.ttf) }</style>
        <canvas id=c></canvas><script type=module>
        const x = document.getElementById("c").getContext("2d");
        const boy = (f) => { x.font = f; return Math.round(x.measureText("mmmm").width); };
        const eski = boy("20px sans-serif");
        const f = new FontFace("Benim", "url(/yazi.ttf)", { weight: "700" });
        console.log(f.status, f.family, document.fonts.size, document.fonts.check("20px Benim"));
        console.log(await f.load() === f, f.status, document.fonts.add(f) === document.fonts, document.fonts.size, document.fonts.has(f), document.querySelectorAll("style").length);
        console.log(boy("20px Benim") > eski, boy("20px Yok, sans-serif") === eski, document.fonts.check("20px Benim"));
        console.log(document.fonts.check("bold 20px Sayfa"));
        const l = await document.fonts.load("bold 20px/1.5 Sayfa", "m"); console.log(l.length, document.fonts.check("bold 20px Sayfa"), boy("20px Sayfa") === boy("20px Benim"));
        try { await new FontFace("Z", "url(/yok)").load(); } catch (e) { console.log(e.name); }
        try { await document.fonts.load("20px Kayip"); console.log("bitti", document.fonts.check("20px Kayip")); } catch (e) { console.log(e.name); }
        const b = await (await fetch("/yazi.ttf")).arrayBuffer(), g = new FontFace("Bayt", b); await g.loaded; document.fonts.add(g); console.log(g.status, boy("20px Bayt") > eski);
        const k = new FontFace("Bozuk", new ArrayBuffer(9)); await k.loaded.catch((e) => console.log(e.name, k.status));
        document.fonts.delete(g); console.log([...document.fonts].length, boy("20px Bayt, sans-serif") === eski);
        console.log(await document.fonts.ready === document.fonts, document.fonts.status);
        </script>"##,
        &[],
    );
    let want = ["unloaded Benim 0 true", "true loaded true 1 true 1", "true true true", "false", "1 true true", "NetworkError", "bitti true", "loaded true", "SyntaxError error", "1 true", "true loaded"];
    let got = s.log();
    assert_eq!(got, want, "{got:#?}");
}

/// Yapısal kopya: türler, döngüler, aktarım, kapılar
#[test]
fn clones_values() {
    let mut s = Site::open("<p id=p>x</p>", &[]);
    let mut t = |code: &str, want: &str| assert_eq!(s.eval(code).trim_matches('"'), want, "{code}");
    t("var o = { a: [1,, 'ş', null, undefined], d: new Date(5), r: /a+/gi, m: new Map([[1, { x: 2 }]]), s: new Set(['k']), n: new Number(3), t: new Float32Array([1.5, 2]) }; o.self = o; o.t2 = new Uint8Array(o.t.buffer, 2, 3); o.v = new DataView(o.t.buffer, 1); var c = structuredClone(o); [c !== o, c.self === c, c.a.length, 1 in c.a, c.a[2], c.a[3], c.d.getTime(), c.r.flags, c.m.get(1).x, c.s.has('k'), +c.n, c.t[0], c.t2.buffer === c.t.buffer, c.t2.length, c.v.byteLength].join()", "true,true,5,false,ş,,5,gi,2,true,3,1.5,true,3,7");
    t("var e = structuredClone(new RangeError('m', { cause: [1] })); [e instanceof RangeError, e.message, e.cause[0], e.stack.length > 0].join()", "true,m,1,true");
    t("var x = structuredClone(new DOMException('a', 'AbortError')); [x instanceof DOMException, x.name, x.code].join()", "true,AbortError,20");
    t("class K { constructor() { this.y = 1; } get z() { return 2; } } var k = structuredClone(new K); [k.constructor === Object, k.y, k.z].join()", "true,1,");
    t("var sp = []; sp[5000000] = 1; sp.ad = 2; var q = structuredClone(sp); [q.length, q[5000000], q.ad].join()", "5000001,1,2");
    for bad in ["() => 1", "Symbol('a')", "document.body", "window", "Promise.resolve()", "new WeakMap", "{ f() {} }"] {
        t(&format!("try {{ structuredClone({bad}); 'olmadı' }} catch (e) {{ e.name }}"), "DataCloneError");
    }
    t("var b = new Uint8Array([1, 2, 3]), c = structuredClone(b, { transfer: [b.buffer] }); [c.length, c[2], b.length, b.byteLength, b.buffer.byteLength, b[0]].join()", "3,3,0,0,0,");
    // Dönüşüm sırasında boşalan tampon çökertmemeli
    t("var u = new Uint8Array(8), gone = { valueOf() { structuredClone(0, { transfer: [u.buffer] }); return 1; } }; u.copyWithin(0, gone, 5); u = new Uint8Array(8); u.fill(3, gone); u = new Uint8Array(8); u.buffer.slice(gone); u = new Uint8Array(8); u.set([1, gone, 3]); u = new Uint8Array(8); try { new DataView(u.buffer).setInt32(gone, 1) } catch (e) { e.name }", "TypeError");
    t("var ab = new ArrayBuffer(4), n = ab.transfer(8); [ab.byteLength, n.byteLength].join()", "0,8");
    t("structuredClone(new File(['ab'], 'a.txt', { type: 'x/y' })).text().then(v => got = v); structuredClone(new ImageData(2, 1)).data.length", "8");
    t("got", "ab");
    t("var deep = []; for (let i = 0; i < 1e5; i++) deep = [deep]; try { structuredClone(deep) } catch (e) { e.name }", "RangeError");
}

#[test]
fn passes_messages() {
    let mut s = Site::open("", &[]);
    let mut t = |code: &str, want: &str| assert_eq!(s.eval(code).trim_matches('"'), want, "{code}");
    // Kapı açılana dek iletiler bekler; aktarılan kapı da kuyruğunu taşır
    t("var log = [], { port1: a, port2: b } = new MessageChannel(); a.postMessage(1); b.addEventListener('message', e => log.push(e.data)); 0", "0");
    t("log.length", "0");
    t("b.start(); a.postMessage(2); 0", "0");
    t("log.join()", "1,2");
    t("var c = new MessageChannel, d = new MessageChannel; c.port1.postMessage('önce'); d.port1.postMessage({ p: c.port2 }, [c.port2]); d.port2.onmessage = e => { q = e.data.p; log.push(e.ports[0] === q); q.onmessage = e => { log.push(e.data); q.postMessage('geri') } }; c.port1.onmessage = e => log.push(e.data); c.port1.postMessage('sonra'); 0", "0");
    t("log.slice(2).join()", "true,önce,sonra,geri,geri");
    t("try { d.port1.postMessage(c.port1); } catch (e) { e.name }", "DataCloneError");
    t("addEventListener('message', e => log = [e.data.x, e.origin, e.source === window]); postMessage({ x: 5 }, '*'); postMessage({ x: 6 }, 'http://baska.com'); try { postMessage(1, 'bozuk') } catch (e) { e.name }", "SyntaxError");
    t("log.join()", "5,http://ornek.com,true");
    t("var h = []; var b1 = new BroadcastChannel('k'), b2 = new BroadcastChannel('k'); b2.onmessage = e => h.push(e.data); b1.onmessage = () => h.push('kendi'); b1.postMessage([1]); b2.close(); 0", "0");
    t("h.length", "0");
}

#[test]
fn runs_workers() {
    let files: Files = &[
        ("/dizin/isci.js", "importScripts('ek.js'); onmessage = async (e) => { if (e.data === 'hata') return setTimeout(() => { throw new TypeError('işçi hatası') }); if (e.data.port) { e.data.port.onmessage = (m) => e.data.port.postMessage(m.data * 2); return; } const r = await (await fetch('veri.json')).json(); postMessage({ kare: kare(e.data.n), veri: r.a, ad: name, kendi: self === globalThis, belge: typeof document, tur: self instanceof DedicatedWorkerGlobalScope, yer: location.pathname, buf: e.data.buf }, e.data.buf ? [e.data.buf] : []); };"),
        ("/dizin/ek.js", "var kare = (x) => x * x;"),
        ("/dizin/veri.json", "{\"a\": 9}"),
        ("/dizin/mod.js", "import { ad } from './m2.js'; postMessage(ad); setTimeout(() => { postMessage('saat'); close(); }, 10);"),
        ("/dizin/m2.js", "export const ad = 'modül';"),
    ];
    let mut s = Site::open("", files);
    let mut t = |code: &str, want: &str| assert_eq!(s.eval(code).trim_matches('"'), want, "{code}");
    t("var log = [], w = new Worker('isci.js', { name: 'ali' }); w.onmessage = e => log.push(e.data); w.onerror = e => { log.push(e.message, e.lineno); e.preventDefault() }; var buf = new ArrayBuffer(5); w.postMessage({ n: 7, buf }, [buf]); buf.byteLength", "0");
    t("var r = log[0]; [r.kare, r.veri, r.ad, r.kendi, r.belge, r.tur, r.yer, r.buf.byteLength].join()", "49,9,ali,true,undefined,true,/dizin/sayfa.html,5");
    t("log = []; w.postMessage('hata'); 0", "0");
    t("log.join()", "Uncaught TypeError: işçi hatası,1");
    // Kapı üzerinden iki dünya arasında
    t("log = []; var ch = new MessageChannel; ch.port1.onmessage = e => log.push(e.data); w.postMessage({ port: ch.port2 }, [ch.port2]); ch.port1.postMessage(21); 0", "0");
    t("log.join()", "42");
    t("log = []; w.terminate(); w.postMessage({ n: 1 }); var m = new Worker('mod.js', { type: 'module' }); m.onmessage = e => log.push(e.data); 0", "0");
    t("log.join()", "modül,saat");
    t("log = []; var bl = new Worker(URL.createObjectURL(new Blob(['onmessage = e => { postMessage([location.href.length > 0, e.data]) }']))); bl.onmessage = e => log.push(e.data.join()); bl.postMessage('blob'); 0", "0");
    t("log.join()", "true,blob");
    t("try { new Worker('http://baska.com/a.js') } catch (e) { e.name }", "SecurityError");
}

#[test]
fn talks_over_sockets() {
    let mut s = Site::open("", &[]);
    let mut t = |code: &str, want: &str| assert_eq!(s.eval(code).trim_matches('"'), want, "{code}");
    t("var log = [], w = new WebSocket('/ws', ['a', 'b']); w.binaryType = 'arraybuffer'; w.onopen = () => { log.push(w.protocol, w.readyState); w.send('selam'); w.send(new Uint8Array([1, 2, 3]).subarray(1)); log.push(w.bufferedAmount); }; w.onmessage = e => { log.push(typeof e.data === 'string' ? e.data : new Uint8Array(e.data).join('-')); if (log.length === 5) w.close(3001, 'bye'); }; w.onclose = e => log.push(e.code, e.reason, e.wasClean, w.readyState, w.bufferedAmount); [w.url, w.readyState].join()", "ws://ornek.com/ws,0");
    t("log.join()", "b,1,7,yankı selam,3-2,3001,bye,true,3,0");
    for (code, want) in [("new WebSocket('ftp://a')", "SyntaxError"), ("new WebSocket('ws://a/#b')", "SyntaxError"), ("new WebSocket('ws://a', ['x', 'x'])", "SyntaxError"), ("w.close(1001)", "InvalidAccessError"), ("new WebSocket('ws://a').send('')", "InvalidStateError")] {
        t(&format!("try {{ {code}; 0 }} catch (e) {{ e.name }}"), want);
    }
    t("var ev = []; var es = new EventSource('/olay'); es.onmessage = e => ev.push(e.data.replace('\\n', '|')); es.addEventListener('özel', e => ev.push(e.data, e.lastEventId, e.origin)); es.onerror = () => ev.push(es.readyState); 0", "0");
    t("ev.join()", "bir|iki,üç,7,http://ornek.com,0,bir|iki,üç,7,http://ornek.com,2");
}
