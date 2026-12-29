//! Çalışan betikli sayfalar: belgeyi betiklere ödünç verme, isteklerini
//! yerine getirme, kullanıcı olaylarını dağıtma, zamanlayıcılar ve depo.
//!
//! Betik yalnızca [`Browser::with_script`] içinde çalışır. Bu sırada belge ve
//! resim belleği [`Live`] içindedir; çıkınca yerlerine konur ve betiğin
//! istedikleri ([`Command`]) sırayla yapılır.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::sync::Arc;
use core::any::Any;
use core::cell::RefCell;
use core::sync::atomic::Ordering;

use gui::app::{Action, Ctx, KeyEv, MouseEv, key};
use gui::image::Image;
use larp::dil;
use larp::fb::input_mods;
use larp::fs;
use larp::process;
use larp::sync::Mutex;
use larp::web::boxes::Target;
use larp::web::cookie::Jar;
use larp::web::form::FieldKind;
use larp::web::html::{BODY, Document, NONE, NodeId};
use larp::web::motion::Motions;
use larp::web::paint::{Map, Page};
use larp::web::style::Style;
use larp::web::url::Url;
use larp::webnet::Request;
use larp::{String, ToString, Vec, env, format, time};

use crate::ag::{AGENT, Cancel, Kind};
use crate::betik::{self, Answer, Area, Clock, Command, Input, Place, Script, Setup, Surfaces, View, WireEvent, WorkEvent};
use crate::cizim::layer_scroll;
use crate::sayfa::{Doc, Store};
use crate::{Browser, Entry, Part, SCHEME};

/// Bir sayfanın açabileceği uyarı penceresi sayısı
const MAX_DIALOGS: u32 = 40;
/// İki kare arasındaki en kısa süre
const FRAME_MS: u64 = 16;

/// Betikler çalışırken belge
struct Live {
    doc: Doc,
    store: Store,
    jar: Arc<Mutex<Jar>>,
    view: (f32, f32),
    zoom: f32,
    scroll: (f32, f32),
    dialogs: u32,
}

impl View for Live {
    fn tree(&self) -> &Document {
        &self.doc.tree
    }
    fn tree_mut(&mut self) -> &mut Document {
        self.doc.tree_mut()
    }
    fn layout(&mut self) {
        self.doc.recollect();
        self.doc.restyle();
        self.doc.layout(self.view, self.zoom, &self.store);
    }
    fn page(&self) -> &Page {
        &self.doc.page
    }
    fn style(&self, n: NodeId) -> Option<Rc<Style>> {
        self.doc.style(n)
    }
    fn pseudo(&self, n: NodeId, after: bool) -> Option<Rc<Style>> {
        self.doc.pseudo(n, after)
    }
    fn viewport(&self) -> (f32, f32) {
        self.view
    }
    fn fonts(&self) -> larp::web::fonts::Names {
        self.doc.font_names()
    }
    fn zoom(&self) -> f32 {
        self.zoom
    }
    fn scroll(&self) -> (f32, f32) {
        self.scroll
    }
    fn set_scroll(&mut self, to: (f32, f32)) {
        let p = &self.doc.page;
        self.scroll = (to.0.min(p.width - self.view.0).max(0.0), to.1.min(p.height - self.view.1).max(0.0));
    }
    fn map(&self, layer: usize) -> Map {
        let p = &self.doc.page;
        let m = p.map(layer, &|l| layer_scroll(&self.doc, l, self.scroll.1, self.view.1));
        if p.is_fixed(layer) { m } else { Map::slide(-self.scroll.0, -self.scroll.1).after(&m) }
    }
    fn layer_scroll(&self, n: NodeId) -> (f32, f32) {
        self.doc.layer_scroll.get(&n).copied().unwrap_or_default()
    }
    fn set_layer_scroll(&mut self, n: NodeId, to: (f32, f32)) {
        self.doc.layer_scroll.insert(n, to);
    }
    fn forget(&mut self, gone: &[NodeId]) {
        for n in gone {
            self.doc.layer_scroll.remove(n);
            self.doc.surfaces.borrow_mut().remove(n);
        }
        let mut st = self.doc.tree.states;
        for n in [&mut st.hover, &mut st.active, &mut st.focus, &mut st.target] {
            if gone.contains(n) {
                *n = NONE;
            }
        }
        if st != self.doc.tree.states {
            self.doc.tree_mut().states = st;
        }
        if self.doc.told.is_some_and(|n| gone.contains(&n)) {
            self.doc.told = None;
        }
    }
    fn picture(&self, url: &str) -> Option<Option<(f32, f32)>> {
        self.store.size(url)
    }
    fn bitmap(&mut self, url: &str) -> Option<(Rc<Image>, f32, f32)> {
        self.store.bitmap(url)
    }
    fn surfaces(&self) -> Surfaces {
        self.doc.surfaces.clone()
    }
    fn motions(&mut self) -> &mut Motions {
        &mut self.doc.motions
    }
    fn cookie(&self) -> String {
        self.jar.lock().visible(&self.doc.url, time::unix_time())
    }
    fn set_cookie(&mut self, line: &str) {
        self.jar.lock().set_by_script(&self.doc.url, line, time::unix_time());
    }
    fn dialog(&mut self, kind: u32, text: &str, default: &str) -> Option<String> {
        self.dialogs += 1;
        if self.dialogs > MAX_DIALOGS { None } else { ask(kind, &self.doc.url.host, text, default) }
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// Soru penceresini ayrı süreçte açar ve yanıtı bekler: betik bu sırada durur.
fn ask(kind: u32, host: &str, text: &str, default: &str) -> Option<String> {
    let (rx, tx) = fs::pipe().ok()?;
    let clean = |s: &str| s.replace('\0', "").chars().take(4000).collect::<String>();
    let mut c = process::Command::new("/bin/tarayici");
    c.args(["--sor", &kind.to_string(), &clean(host), &clean(text), &clean(default)]);
    c.fd(1, tx.fd());
    let child = c.spawn().ok()?;
    drop(tx);
    let out = rx.read_to_end().unwrap_or_default();
    let _ = child.wait();
    let s = String::from_utf8(out).ok()?;
    s.strip_prefix('+').map(|s| s.to_string())
}

pub struct Watch;

impl Clock for Watch {
    fn now(&self) -> f64 {
        (time::unix_time_ns() / 1_000_000) as f64
    }
    fn uptime(&self) -> f64 {
        (time::monotonic_ns() / 1000) as f64 / 1000.0
    }
    fn offset(&self, _utc: f64) -> f64 {
        time::tz_offset() as f64 / 60.0
    }
    fn random(&self) -> f64 {
        let mut b = [0u8; 8];
        larp::crypto::random_bytes(&mut b);
        (u64::from_le_bytes(b) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn locale(&self) -> &str {
        dil!("tr-TR", "en-US")
    }
}

// ───────────────────────────── Kalıcı depo ─────────────────────────────

fn area_path(origin: &str) -> Option<String> {
    let dir = fs::join(&env::var("HOME")?, ".gez/yerel");
    let name: String = origin.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '_' }).take(80).collect();
    // Kısaltılan ya da sadeleşen adlar çakışmasın
    let sum = origin.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    Some(fs::join(&dir, &format!("{name}-{sum:016x}")))
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        out.push(match c {
            '\\' => match it.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some(c) => c,
                None => break,
            },
            c => c,
        });
    }
    out
}

fn read_area(origin: &str) -> Area {
    let text = area_path(origin).and_then(|p| fs::read_to_string(&p).ok()).unwrap_or_default();
    Area { map: text.lines().filter_map(|l| l.split_once('\t')).map(|(k, v)| (unescape(k), unescape(v))).collect(), dirty: false }
}

fn write_area(origin: &str, a: &Area) {
    let Some(p) = area_path(origin) else { return };
    if a.map.is_empty() {
        let _ = fs::remove(&p);
        return;
    }
    if let Some(d) = p.rsplit_once('/').map(|x| x.0) {
        let _ = fs::create_dir_all(d);
    }
    let mut s = String::new();
    for (k, v) in &a.map {
        s.push_str(&format!("{}\t{}\n", escape(k), escape(v)));
    }
    let _ = fs::write(&p, s.as_bytes());
}

pub type Areas = BTreeMap<String, Rc<RefCell<Area>>>;

// ───────────────────────────── Betikler ─────────────────────────────

/// Sayfa bu adresi isteyebilir mi? Yerel sayfalar kendi dizinlerinin altındaki
/// dosyaları okuyabilir; ağdaki sayfalar hiçbir yerel dosyayı okuyamaz.
pub fn reachable(page: &Url, ask: &betik::Ask) -> bool {
    if ask.url.is_http() {
        return true;
    }
    if page.scheme != "file" || ask.url.scheme != "file" {
        return false;
    }
    let (here, to) = (page.file_path(), ask.url.file_path());
    let dir = here.rsplit_once('/').map_or("", |x| x.0);
    ask.wanted == betik::Wanted::Script || to.strip_prefix(dir).is_some_and(|r| r.starts_with('/')) && !to.split('/').any(|p| p == "..")
}

/// Betiğin süren isteği
pub struct Call {
    doc: u64,
    /// Betiğin verdiği numara
    id: u64,
    cancel: Cancel,
}

/// Sayfaya dışarıdan gelen, sırasını bekleyen olay
pub enum Heard {
    Wire(u64, u64, WireEvent),
    Work(u64, u64, WorkEvent),
}

/// UTF-16 konumu ↔ bayt konumu
fn to_units(s: &str, at: usize) -> usize {
    s[..at].chars().map(char::len_utf16).sum()
}

fn to_bytes(s: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= units {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

impl Browser {
    pub fn scripted(&self, t: usize) -> bool {
        self.tabs.get(t).and_then(|t| t.doc()).is_some_and(|d| d.script.is_some())
    }

    fn tab_of(&self, doc: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.doc().is_some_and(|d| d.id == doc))
    }

    /// `t` sekmesindeki sayfanın betiklerine girer; sayfada betik yoksa `None`.
    pub fn with_script<R>(&mut self, t: usize, f: impl FnOnce(&mut Script) -> R) -> Option<R> {
        let (area, z) = (self.area(), self.zoomed());
        let tab = self.tabs.get_mut(t)?;
        let e = tab.hist.get_mut(tab.pos)?;
        e.doc.as_ref()?.script.as_ref()?;
        let mut doc = e.doc.take()?;
        let mut script = doc.script.take()?;
        doc.store_fields();
        script.state().caret = doc.caret.map(|c| {
            let f = &doc.fields[c.field];
            (f.node, to_units(&f.value, c.at.min(c.anchor)), to_units(&f.value, c.at.max(c.anchor)))
        });
        let start = (e.scroll.0 as f32 / z, e.scroll.1 as f32 / z);
        let stale = tab.stale || !doc.laid;
        let live = Live {
            doc,
            store: core::mem::take(&mut self.store),
            jar: self.loader.hub.jar.clone(),
            view: (area.w as f32 / z, area.h as f32 / z),
            zoom: z,
            scroll: start,
            dialogs: e.dialogs,
        };
        let layers = live.doc.layer_scroll.clone();
        let (view, r) = script.enter(Box::new(live), stale, f);
        let Ok(live) = view.into_any().downcast::<Live>() else { return None };
        let mut live = *live;
        self.store = live.store;
        let (changed, fields, late, painted, out) = {
            let mut s = script.state();
            (s.changed, s.fields, s.stale, core::mem::take(&mut s.painted), core::mem::take(&mut s.out))
        };
        if changed {
            live.doc.restyle();
            self.store.forget_inline(live.doc.id);
        }
        if changed || fields {
            live.doc.recollect();
            self.painted = None;
            self.dirty = true;
        }
        if late && (changed || fields) {
            tab.stale = true;
            tab.soon = true;
        }
        if live.doc.layer_scroll != layers {
            self.painted = None;
            self.dirty = true;
        }
        let e = &mut tab.hist[tab.pos];
        e.dialogs = live.dialogs;
        if live.scroll != start {
            tab.goal = None;
            e.scroll = ((live.scroll.0 * z + 0.5) as i32, (live.scroll.1 * z + 0.5) as i32);
            tab.scrolled = true;
            self.dirty = true;
        }
        let id = live.doc.id;
        live.doc.script = Some(script);
        e.doc = Some(live.doc);
        self.repaint(&painted);
        for c in out {
            self.obey(id, c);
        }
        Some(r)
    }

    /// Betiğin isteğini yerine getirir.
    fn obey(&mut self, id: u64, c: Command) {
        let Some(t) = self.tab_of(id) else { return };
        let here = t == self.cur;
        let from = self.tabs[t].doc().map(|d| d.url.clone());
        match c {
            Command::Fetch(n, ask) => {
                if let Some(r) = betik::local(&ask) {
                    self.replies.push((id, n, r));
                } else if !from.is_some_and(|f| reachable(&f, &ask)) {
                    self.replies.push((id, n, Err(format!("access to {} is not allowed", ask.url))));
                } else {
                    let cancel = Cancel::default();
                    let job = self.loader.hub.ask(ask, cancel.clone());
                    self.calls.insert(job, Call { doc: id, id: n, cancel });
                }
            }
            Command::Abort(n) => {
                self.calls.retain(|_, c| {
                    let gone = c.doc == id && c.id == n;
                    if gone {
                        c.cancel.store(true, Ordering::Relaxed);
                    }
                    !gone
                });
            }
            Command::Navigate { url, replace } => {
                let same = self.tabs[t].entry().is_some_and(|e| e.body.is_none() && e.url.same_document(&url) && url.fragment.is_some());
                if same { self.go_within(t, url, replace) } else { self.open(t, Request { url, body: None }, from, replace) }
            }
            Command::Reload => {
                if let Some(e) = self.tabs[t].entry() {
                    let req = Request { url: e.url.clone(), body: e.body.clone() };
                    self.open(t, req, None, true);
                }
            }
            Command::Travel(n) => {
                let to = self.tabs[t].pos as i64 + n as i64;
                if to >= 0 && (to as usize) < self.tabs[t].hist.len() {
                    self.jump(t, to as usize);
                }
            }
            Command::Push { url, state, replace } => {
                self.push_entry(t, url, state, replace);
                self.show_address();
            }
            Command::Open(url) => self.new_tab(Some(url), from, false),
            Command::Title(s) => {
                let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
                let tab = &mut self.tabs[t];
                let e = &mut tab.hist[tab.pos];
                e.title = s.clone();
                if let Some(d) = &mut e.doc {
                    d.title = s;
                }
                self.dirty = true;
            }
            Command::Submit(form, button) => self.send(t, form, button),
            Command::Focus(n) if here => self.focus_by_script(n),
            Command::Select(n, a, b) if here => {
                if let Some(d) = self.tab_mut().doc_mut()
                    && let Some(i) = d.field_of(n)
                    && let Some(c) = d.caret.as_mut().filter(|c| c.field == i)
                {
                    let v = &d.fields[i].value;
                    (c.anchor, c.at) = (to_bytes(v, a), to_bytes(v, b));
                    self.dirty = true;
                }
            }
            Command::Picture(u) => {
                if let Some(p) = self.store.size(&u) {
                    self.landed.push((id, u, p.is_some(), false));
                } else if !self.parts.values().any(|p| p.url == u && !p.sheet) {
                    let local = from.is_some_and(|f| f.scheme == "file");
                    let url = Url::parse(&u).filter(|x| x.is_http() || x.scheme == "data" || x.scheme == "file" && local);
                    let Some(url) = url else { return self.landed.push((id, u, false, false)) };
                    let cancel = self.tabs[t].parts.clone();
                    let job = self.loader.hub.start(Kind::Picture, Request { url, body: None }, cancel.clone());
                    self.parts.insert(job, Part { url: u, sheet: false, font: false, cancel });
                }
            }
            Command::Reveal(n) if here => {
                if self.tab().stale {
                    self.relayout();
                }
                if let Some(p) = self.doc().and_then(|d| d.page.places.get(&n).copied()) {
                    self.reveal(p.r.y, p.r.bottom());
                }
            }
            Command::Wire(n, w) => {
                let Some(owner) = &from else { return };
                self.posts.wire(&self.loader.hub, &crate::hat::Owner { doc: id, url: owner, origin: &betik::origin(owner) }, n, w);
            }
            Command::Work(n, w) => {
                let Some(owner) = &from else { return };
                self.posts.work(&self.loader.hub, &crate::hat::Owner { doc: id, url: owner, origin: &betik::origin(owner) }, n, w);
            }
            Command::Broadcast(name, b) => self.spread(id, None, name, b),
            Command::Reply(_) | Command::Post { .. } | Command::Steer(..) => {}
            Command::Fonts => self.new_fonts(),
            Command::Copy(s) => self.actions.push(Action::CopyText(s)),
            Command::Notice(s) if here => self.say(s),
            Command::Focus(_) | Command::Select(..) | Command::Reveal(_) | Command::Notice(_) => {}
        }
    }

    fn focus_by_script(&mut self, n: Option<NodeId>) {
        // Kullanıcı adres çubuğuna yazıyorsa sayfa odağı çalamaz
        let typing = self.addr.focused || self.finding && self.find.focused;
        let Some(d) = self.tab_mut().doc_mut() else { return };
        d.caret = None;
        d.focus = None;
        if let Some(n) = n {
            match d.field_of(n) {
                Some(i) if d.fields[i].is_editable_text() && !typing => {
                    let end = d.fields[i].value.len();
                    self.focus_field(i, end, end);
                }
                Some(i) => d.focus = Some(Target::Field(i as u32)),
                None => d.focus = d.link_target(n),
            }
        }
        if let Some(d) = self.tab_mut().doc_mut() {
            d.told = d.focus_node();
        }
        self.dirty = true;
    }

    /// Aynı belgede yeni geçmiş girdisi (`pushState`, `#çıpa`)
    fn push_entry(&mut self, t: usize, url: Url, state: String, replace: bool) {
        let tab = &mut self.tabs[t];
        let pos = tab.pos;
        let Some(e) = tab.hist.get_mut(pos) else { return };
        if replace {
            e.url = url.clone();
            e.state = state;
        } else {
            let next = Entry { url: url.clone(), title: e.title.clone(), body: None, doc: e.doc.take(), scroll: e.scroll, doc_id: e.doc_id, state, dialogs: e.dialogs };
            tab.hist.truncate(pos + 1);
            tab.hist.push(next);
            tab.pos += 1;
        }
        if tab.doc_mut().is_some_and(|d| d.move_to(url)) {
            tab.stale = true;
        }
        self.dirty = true;
    }

    /// Aynı belgenin başka çıpasına gider.
    pub fn go_within(&mut self, t: usize, url: Url, replace: bool) {
        let moved = self.tabs[t].entry().is_none_or(|e| e.url != url);
        if moved {
            self.push_entry(t, url.clone(), String::new(), replace);
        }
        self.tabs[t].goal = url.fragment.clone().map(crate::Goal::Anchor);
        self.apply_goal(t);
        self.show_address();
        if moved {
            self.with_script(t, |s| s.popped(url, String::new(), true));
        }
    }

    /// Yeni belge için betik dünyası kurar.
    pub fn start_script(&mut self, t: usize) {
        let tab = &mut self.tabs[t];
        let history = tab.hist.len().max(1);
        let Some(e) = tab.hist.get_mut(tab.pos) else { return };
        let state = e.state.clone();
        let Some(mut doc) = e.doc.take() else { return };
        if !doc.needs_script() {
            e.doc = Some(doc);
            return;
        }
        let origin = if doc.url.is_http() { betik::origin(&doc.url) } else { doc.url.without_fragment().to_string() };
        let keep = doc.url.scheme != "data";
        let local = self.areas.entry(origin.clone()).or_insert_with(|| Rc::new(RefCell::new(if keep { read_area(&origin) } else { Area::default() }))).clone();
        let session = tab.session.entry(origin).or_default().clone();
        let setup = Setup {
            url: doc.url.clone(),
            base: doc.base.clone(),
            referrer: String::new(),
            agent: AGENT.to_string(),
            charset: "UTF-8".to_string(),
            local,
            session,
            state,
            history,
            place: Place { window: betik::new_window(), ..Default::default() },
        };
        doc.store_fields();
        let live = Live { doc, store: Store::default(), jar: self.loader.hub.jar.clone(), view: (1.0, 1.0), zoom: 1.0, scroll: (0.0, 0.0), dialogs: 0 };
        let (script, view) = Script::new(Rc::new(Watch), setup, Box::new(live));
        let Ok(live) = view.into_any().downcast::<Live>() else { return };
        let mut doc = live.doc;
        doc.script = Some(Box::new(script));
        let e = &mut tab.hist[tab.pos];
        e.doc = Some(doc);
        tab.pump = true;
    }

    /// Yükleme sırasını ilerletir: hazır betikler, `DOMContentLoaded`, `load`.
    fn pump(&mut self, t: usize) {
        if !core::mem::take(&mut self.tabs[t].pump) || !self.scripted(t) {
            return;
        }
        let Some(d) = self.tabs[t].doc() else { return };
        let late = time::uptime_ms() >= self.tabs[t].born + crate::SHEET_WAIT_MS;
        let hold = !late && (!d.laid || d.waits_for_sheets(&self.store));
        let busy = self.parts.values().any(|p| if p.sheet { d.sheets.contains(&p.url) } else { d.pictures.contains(&p.url) });
        if hold {
            self.tabs[t].pump = true;
        }
        self.with_script(t, |s| s.pump(hold, busy));
    }

    /// Ağdan gelen yanıt
    pub fn answered(&mut self, job: u64, r: Result<Answer, String>) {
        if let Some(c) = self.calls.remove(&job) {
            self.replies.push((c.doc, c.id, r));
        }
    }

    /// `BroadcastChannel`: aynı kökendeki bütün belgeler ve Worker'lar duyar.
    fn spread(&mut self, doc: u64, work: Option<u64>, name: String, b: Vec<u8>) {
        let Some(home) = self.tab_of(doc).and_then(|t| self.tabs[t].doc()).map(|d| d.url.clone()) else { return };
        let same: Vec<(usize, u64)> = self.tabs.iter().enumerate().filter_map(|(t, x)| Some((t, x.doc()?))).filter(|(_, d)| d.script.is_some() && d.url.same_origin(&home)).map(|(t, d)| (t, d.id)).collect();
        for (t, id) in same {
            self.posts.spread(id, work.filter(|_| id == doc), &name, &b);
            if id != doc || work.is_some() {
                self.with_script(t, |s| s.heard(&name, b.clone()));
            }
        }
    }

    fn hear(&mut self, h: Heard) {
        match h {
            Heard::Work(doc, id, WorkEvent::Heard(name, b)) => self.spread(doc, Some(id), name, b),
            Heard::Work(doc, id, e) => {
                if let Some(t) = self.tab_of(doc) {
                    self.with_script(t, |s| s.worked(id, e));
                }
            }
            Heard::Wire(doc, id, e) => {
                if let Some(t) = self.tab_of(doc) {
                    self.with_script(t, |s| s.wire(id, e));
                }
            }
        }
    }

    /// Resim ya da stil dosyası indi.
    pub fn landed(&mut self, url: &str, ok: bool, sheet: bool) {
        for t in &mut self.tabs {
            if let Some(d) = t.doc().filter(|d| d.script.is_some()) {
                self.landed.push((d.id, url.to_string(), ok, sheet));
                t.pump = true;
            }
        }
    }

    /// Betikli belgenin ilk yerleşimi: önceden inmiş resimler de bildirilir.
    pub fn first_layout(&mut self) {
        if !self.scripted(self.cur) {
            return;
        }
        self.tab_mut().pump = true;
        let d = self.tabs[self.cur].doc().unwrap();
        for u in &d.pictures {
            if let Some(p) = self.store.size(u) {
                self.landed.push((d.id, u.clone(), p.is_some(), false));
            }
        }
    }

    /// Belgenin süren istekleri bırakılır.
    pub fn drop_calls(&mut self, doc: u64) -> bool {
        let n = self.calls.len();
        self.calls.retain(|_, c| {
            if c.doc == doc {
                c.cancel.store(true, Ordering::Relaxed);
            }
            c.doc != doc
        });
        self.posts.drop_doc(doc) | (self.calls.len() != n)
    }

    /// Her pencere olayından sonra: bekleyen yanıtlar, odak ve kaydırma
    /// bildirimleri, yeniden yerleşim.
    pub fn flush(&mut self, ctx: &mut Ctx) {
        self.flush_scripts();
        ctx.actions.append(&mut self.actions);
    }

    fn flush_scripts(&mut self) {
        for _ in 0..50 {
            let (replies, landed) = (core::mem::take(&mut self.replies), core::mem::take(&mut self.landed));
            for (doc, id, r) in replies {
                if let Some(t) = self.tab_of(doc) {
                    self.tabs[t].pump = true;
                    self.with_script(t, |s| s.answer(id, r));
                }
            }
            for (doc, url, ok, sheet) in landed {
                if let Some(t) = self.tab_of(doc) {
                    self.with_script(t, |s| s.arrived(&url, ok, sheet));
                }
            }
            for t in 0..self.tabs.len() {
                // Arka planda açılan sayfa, ilk gösterildiğinde çalışmaya başlar
                if self.tabs.get(t).is_some_and(|x| x.pump && (t == self.cur || x.doc().is_some_and(|d| d.laid))) {
                    self.pump(t);
                }
            }
            for h in core::mem::take(&mut self.heard) {
                self.hear(h);
            }
            if self.replies.is_empty() && self.landed.is_empty() {
                break;
            }
        }
        self.tell_focus();
        if core::mem::take(&mut self.tab_mut().scrolled) {
            self.with_script(self.cur, |s| s.scrolled(None));
        }
        self.settle();
    }

    /// Klavye ya da fareyle değişen odak
    fn tell_focus(&mut self) {
        let Some(d) = self.tab_mut().doc_mut() else { return };
        let n = d.focus_node();
        if d.told != n {
            d.told = n;
            self.with_script(self.cur, |s| s.focused(n));
        }
    }

    /// Zamanlayıcılar ve kareler; `frame_interval` buna göre uyandırır.
    pub fn run_scripts(&mut self) {
        let t = self.cur;
        let Some((timer, frame)) = self.tab().doc().and_then(|d| d.script.as_ref()).map(|s| (s.next_timer(), s.state().wants_frame)) else { return };
        if timer == Some(0) {
            self.with_script(t, |s| s.run_timers());
        }
        let now = time::uptime_ms();
        if frame && now >= self.framed + FRAME_MS && self.doc().is_some_and(|d| d.laid) {
            self.framed = now;
            self.settle();
            self.with_script(t, |s| s.frame());
        }
    }

    /// Oynayan resimlerin karesi değişenleri yeniden çizilir.
    pub fn play(&mut self) {
        let Some(d) = self.doc().filter(|d| d.laid) else { return };
        let (due, _) = self.store.playing(&d.pictures);
        if !due.is_empty() {
            let r = self.picture_area(&due);
            self.refresh(r.into_iter());
        }
    }

    pub fn movie_interval(&self) -> Option<u64> {
        let ms = self.store.playing(&self.doc().filter(|d| d.laid)?.pictures).1?;
        Some((ms as u64 + 1).clamp(FRAME_MS, 1000))
    }

    /// Geçişlerin ve animasyonların sıradaki karesi
    pub fn move_on(&mut self) {
        let Some(d) = self.tab_mut().doc_mut().filter(|d| d.laid && !d.motions.is_empty()) else { return };
        let keys = d.motions.lifted();
        let seen = self.lifted_area(&keys);
        let Some(d) = self.tab_mut().doc_mut() else { return };
        match d.advance() {
            Some(true) => self.relayout(),
            Some(false) => {
                let area = self.lifted_area(&keys);
                self.refresh(seen.into_iter().chain(area));
            }
            None => {}
        }
        let told = self.tab_mut().doc_mut().map(|d| core::mem::take(&mut d.motions.told)).unwrap_or_default();
        let heard = self.doc().and_then(|d| d.script.as_ref()).is_some_and(|s| told.iter().any(|t| t.id != 0 || s.listens(t.kind)));
        if heard {
            self.with_script(self.cur, |s| s.moved(&told));
        }
    }

    pub fn motion_interval(&self) -> Option<u64> {
        let ms = self.doc().filter(|d| d.laid)?.motions.wake()?;
        Some((ms as u64).clamp(FRAME_MS, 1000))
    }

    /// Betiklerin istediği en yakın uyanma
    pub fn script_interval(&self) -> Option<u64> {
        let s = self.doc()?.script.as_ref()?;
        let timer = s.next_timer().map(|t| t.clamp(2, 1000));
        let frame = s.state().wants_frame.then_some(FRAME_MS);
        match (timer, frame) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Saniyede bir: öteki sekmelerin zamanlayıcıları, deponun diske yazılması
    pub fn script_tick(&mut self) {
        for t in 0..self.tabs.len() {
            if t != self.cur && self.tabs[t].doc().is_some_and(|d| d.laid && d.script.as_ref().is_some_and(|s| s.next_timer() == Some(0))) {
                self.with_script(t, |s| s.run_timers());
            }
        }
        self.save_areas();
    }

    pub fn save_areas(&mut self) {
        for (o, a) in &self.areas {
            if core::mem::take(&mut a.borrow_mut().dirty) && !o.starts_with("data:") {
                write_area(o, &a.borrow());
            }
        }
    }

    /// Yerleşimden sonra gözlemciler bir kare ister.
    pub fn observe(&mut self) {
        if let Some(s) = self.doc().and_then(|d| d.script.as_ref())
            && s.listens("#observe")
        {
            s.state().wants_frame = true;
        }
    }

    // ───────────────────────────── Kullanıcı olayları ─────────────────────────────

    /// Olayı etkin sayfaya dağıtır. `false`: sayfa kendisi hallediyor.
    pub fn fire(&mut self, ty: &str, n: Option<NodeId>, i: &Input) -> bool {
        let heard = self.doc().and_then(|d| d.script.as_ref()).is_some_and(|s| s.listens(ty));
        !heard || self.with_script(self.cur, |s| s.event(ty, n, i)).unwrap_or(true)
    }

    /// Klavye olaylarının hedefi
    pub fn active_node(&self) -> NodeId {
        let d = self.doc();
        d.and_then(|d| d.script.as_ref().and_then(|s| s.state().focus).or_else(|| d.focus_node())).unwrap_or(BODY)
    }

    pub fn node_at(&self, x: i32, y: i32) -> Option<NodeId> {
        self.area().contains(x, y).then(|| self.hit(x, y).map(|d| d.node).filter(|n| *n != NONE).unwrap_or(BODY))
    }

    fn input(&self) -> Input {
        let m = |bit: u8, to: u32| if self.mods & bit != 0 { to } else { 0 };
        let mods = m(input_mods::SHIFT, 1) | m(input_mods::CTRL, 2) | m(input_mods::ALT, 4);
        Input { mods, buttons: self.buttons, ..Default::default() }
    }

    pub fn mouse_input(&self, ev: &MouseEv) -> Input {
        let (a, z) = (self.area(), self.zoomed());
        let button = match ev.button {
            2 => 2,
            4 => 1,
            _ => 0,
        };
        Input { x: (ev.x - a.x) as f32 / z, y: (ev.y - a.y) as f32 / z, button, detail: if ev.double { 2.0 } else { 1.0 }, ..self.input() }
    }

    /// Fare hareketi: `mouseover`, `mousemove` ve ötekiler
    pub fn point(&mut self, ev: &MouseEv) {
        if !self.scripted(self.cur) {
            return;
        }
        // Basılı tutulurken pencere dışındaki hareket de basılan öğeye gider
        let n = self.node_at(ev.x, ev.y);
        let i = self.mouse_input(ev);
        let from = core::mem::replace(&mut self.over, n);
        if from != n {
            let gone = from.filter(|f| self.doc().is_some_and(|d| d.tree.nodes.get(*f).is_some()));
            self.with_script(self.cur, |s| s.pointer_moved(gone, n, &i));
        }
        if let Some(n) = n.or(self.pressed.map(|p| p.0)) {
            self.fire("mousemove", Some(n), &i);
        }
    }

    /// Tıklamayı dağıtır; sayfa engellemediyse hedefi etkinleştirir.
    pub fn click(&mut self, n: NodeId, i: &Input, ctx: &mut Ctx) {
        if !self.fire("click", Some(n), i) {
            return;
        }
        let Some(d) = self.doc() else { return };
        // Tıklanan düğümü içeren bağlantı ya da alan
        let mut k = n;
        let mut target = None;
        while k != NONE && target.is_none() {
            target = d.field_of(k).map(|i| Target::Field(i as u32)).or_else(|| if d.tree.tag(k) == "a" { d.link_target(k) } else { None });
            k = d.tree.nodes[k].parent;
        }
        match target {
            Some(Target::Field(f)) if d.fields[f as usize].is_editable_text() => {}
            Some(t) => self.activate(t, i.mods & 2 != 0, ctx),
            None => {}
        }
    }

    /// Metin alanında Enter: formun gönder düğmesine basılmış sayılır.
    pub fn enter_field(&mut self, form: Option<NodeId>, ctx: &mut Ctx) {
        if self.scripted(self.cur) {
            let n = self.active_node();
            self.fire("enter", Some(n), &Input::default());
            let button = self.doc().and_then(|d| form.and_then(|_| d.fields.iter().find(|f| f.form == form && f.kind == FieldKind::Submit && !f.disabled).map(|f| f.node)));
            if let Some(b) = button {
                return self.click(b, &Input { detail: 0.0, ..self.input() }, ctx);
            }
            if form.is_none() {
                return;
            }
        }
        self.submit(form, None);
    }

    /// Klavyeyle etkinleştirme
    pub fn click_key(&mut self, ctx: &mut Ctx) -> bool {
        let Some(n) = self.doc().filter(|d| d.script.is_some()).and_then(|d| d.focus_node()) else { return false };
        self.click(n, &Input { detail: 0.0, ..self.input() }, ctx);
        true
    }

    /// İki düğümün en yakın ortak atası: basıp başka yerde bırakınca tıklanan
    pub fn common(&self, a: NodeId, b: NodeId) -> Option<NodeId> {
        let t = &self.doc()?.tree;
        let mut up = Vec::new();
        let mut n = a;
        while n != NONE {
            up.push(n);
            n = t.nodes.get(n)?.parent;
        }
        let mut n = b;
        while n != NONE {
            if up.contains(&n) {
                return Some(n);
            }
            n = t.nodes.get(n)?.parent;
        }
        None
    }

    /// Basılan yerin odaklanabilir atası
    pub fn press_focus(&mut self, n: Option<NodeId>) {
        let Some(d) = self.tab_mut().doc_mut() else { return };
        let mut k = n.unwrap_or(NONE);
        while k != NONE {
            let able = match d.tree.tag(k) {
                "a" | "area" => d.tree.attr(k, "href").is_some(),
                "button" | "input" | "select" | "textarea" => d.tree.attr(k, "disabled").is_none(),
                _ => false,
            };
            if able || d.tree.attr(k, "tabindex").is_some() {
                break;
            }
            k = d.tree.nodes[k].parent;
        }
        let k = Some(k).filter(|k| *k != NONE);
        d.told = d.focus_node();
        self.with_script(self.cur, |s| s.focused(k));
    }

    /// Metin alanı değişti
    pub fn typed(&mut self, text: Option<&str>, how: &'static str) {
        let Some(n) = self.doc().and_then(|d| Some(d.fields[d.caret?.field].node)) else { return };
        let i = Input { data: text.map(|s| s.to_string()), input_type: how, ..self.input() };
        self.fire("input", Some(n), &i);
    }

    pub fn before_typing(&mut self, text: Option<&str>, how: &'static str) -> bool {
        let Some(n) = self.doc().and_then(|d| Some(d.fields[d.caret?.field].node)) else { return true };
        let i = Input { data: text.map(|s| s.to_string()), input_type: how, ..self.input() };
        self.fire("beforeinput", Some(n), &i)
    }

    /// Seçim listesinden seçildi
    pub fn chosen(&mut self, n: NodeId) {
        self.fire("input", Some(n), &Input::default());
        self.fire("change", Some(n), &Input::default());
    }

    /// Tuş olayı; `false`: sayfa engelledi.
    pub fn key_event(&mut self, ev: &KeyEv) -> bool {
        if !self.scripted(self.cur) {
            return true;
        }
        let repeat = ev.pressed && self.down == ev.code;
        self.down = if ev.pressed { ev.code } else { 0 };
        let (name, code, num) = key_names(ev);
        let n = self.active_node();
        let i = Input { key: name, code, key_code: num, repeat, ..self.input() };
        if !ev.pressed {
            return self.fire("keyup", Some(n), &i);
        }
        if !self.fire("keydown", Some(n), &i) {
            return false;
        }
        let ch = match ev.code {
            key::ENTER | key::KP_ENTER => Some('\r'),
            _ => ev.ch.filter(|c| !c.is_control() && !(ev.ctrl() && !ev.alt())),
        };
        let n = self.active_node();
        ch.is_none_or(|c| self.fire("keypress", Some(n), &Input { key_code: c as u32, repeat: false, ..i }))
    }

    /// Sayfa kapanırken `pagehide` ve `unload`
    pub fn leave_page(&mut self, t: usize) {
        if self.scripted(t) {
            if let Some(s) = self.tabs[t].doc_mut().and_then(|d| d.script.as_mut())
                && !["pagehide", "unload", "visibilitychange"].iter().any(|e| s.listens(e))
            {
                return;
            }
            self.with_script(t, |s| s.unload());
        }
    }

    /// Konsol: betiklerin yazdıkları ve denenen ifade
    pub fn console(&mut self, code: Option<&str>) -> larp::webnet::Raw {
        let t = self.tab_of(self.console_doc);
        if let (Some(t), Some(c)) = (t, code) {
            self.with_script(t, |s| {
                s.state().log.push(('>', c.to_string()));
                let r = s.eval(c);
                s.state().log.push(('<', r));
            });
        }
        let d = t.and_then(|t| self.tabs[t].doc());
        let log = d.and_then(|d| d.script.as_ref()).map(|s| s.state().log.clone());
        crate::icsayfa::console(d.map_or("", |d| &d.title), log.as_deref())
    }

    pub fn open_console(&mut self) {
        let Some(d) = self.doc().filter(|d| d.url.scheme != SCHEME) else { return };
        self.console_doc = d.id;
        let raw = self.console(None);
        self.open_raw(raw);
    }
}

/// `KeyboardEvent`in `key`, `code` ve `keyCode` değerleri
fn key_names(ev: &KeyEv) -> (String, String, u32) {
    const ROWS: [(u16, &str); 3] = [(0x10, "QWERTYUIOP"), (0x1E, "ASDFGHJKL"), (0x2C, "ZXCVBNM")];
    let named = |k: &str, c: &str, n: u32| (k.to_string(), c.to_string(), n);
    match ev.code {
        key::ESC => return named("Escape", "Escape", 27),
        key::BACKSPACE => return named("Backspace", "Backspace", 8),
        key::TAB => return named("Tab", "Tab", 9),
        key::ENTER => return named("Enter", "Enter", 13),
        key::KP_ENTER => return named("Enter", "NumpadEnter", 13),
        key::SPACE => return named(" ", "Space", 32),
        key::HOME => return named("Home", "Home", 36),
        key::END => return named("End", "End", 35),
        key::UP => return named("ArrowUp", "ArrowUp", 38),
        key::DOWN => return named("ArrowDown", "ArrowDown", 40),
        key::LEFT => return named("ArrowLeft", "ArrowLeft", 37),
        key::RIGHT => return named("ArrowRight", "ArrowRight", 39),
        key::PAGE_UP => return named("PageUp", "PageUp", 33),
        key::PAGE_DOWN => return named("PageDown", "PageDown", 34),
        key::INSERT => return named("Insert", "Insert", 45),
        key::DELETE => return named("Delete", "Delete", 46),
        0x2A => return named("Shift", "ShiftLeft", 16),
        0x36 => return named("Shift", "ShiftRight", 16),
        0x1D => return named("Control", "ControlLeft", 17),
        0x11D => return named("Control", "ControlRight", 17),
        0x38 => return named("Alt", "AltLeft", 18),
        0x138 => return named("AltGraph", "AltRight", 18),
        0x3A => return named("CapsLock", "CapsLock", 20),
        key::LSUPER => return named("Meta", "MetaLeft", 91),
        key::RSUPER => return named("Meta", "MetaRight", 92),
        c @ 0x3B..=0x44 => {
            let n = format!("F{}", c - 0x3A);
            return (n.clone(), n, 112 + (c - 0x3B) as u32);
        }
        c @ 0x57..=0x58 => {
            let n = format!("F{}", c - 0x57 + 11);
            return (n.clone(), n, 122 + (c - 0x57) as u32);
        }
        _ => {}
    }
    let ch = match (ev.ctrl_letter(), ev.ch) {
        (Some(c), _) => Some(if ev.shift() { c.to_ascii_uppercase() } else { c }),
        (None, c) => c.filter(|c| !c.is_control()),
    };
    let name = ch.map_or("Unidentified".to_string(), |c| c.to_string());
    for (from, row) in ROWS {
        if let Some(l) = ev.code.checked_sub(from).and_then(|i| row.as_bytes().get(i as usize)) {
            return (name, format!("Key{}", *l as char), *l as u32);
        }
    }
    if let 0x02..=0x0B = ev.code {
        let d = (ev.code - 1) % 10;
        return (name, format!("Digit{d}"), 48 + d as u32);
    }
    let (code, n) = match ev.code {
        0x0C => ("Minus", 189),
        0x0D => ("Equal", 187),
        0x1A => ("BracketLeft", 219),
        0x1B => ("BracketRight", 221),
        0x27 => ("Semicolon", 186),
        0x28 => ("Quote", 222),
        0x29 => ("Backquote", 192),
        0x2B => ("Backslash", 220),
        0x33 => ("Comma", 188),
        0x34 => ("Period", 190),
        0x35 => ("Slash", 191),
        0x56 => ("IntlBackslash", 226),
        _ => ("", ch.map_or(0, |c| c.to_ascii_uppercase() as u32)),
    };
    (name, code.to_string(), n)
}
