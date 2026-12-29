//! Tarayıcı: grafik web tarayıcısı.
//!
//! Sayfaları `larp::web`in CSS motoruyla yerleştirir, `gui::webview` ile
//! çizer. Sekmeler, geçmiş, yer imleri (`gez` ile ortak), sayfada arama,
//! form doldurma, metin seçme, yakınlaştırma ve indirme. Sayfaların
//! JavaScript'i Larp'ın kendi motoruyla ([`betik`], [`canli`]) çalışır.
//!
//! Ağ işleri arka plandadır ([`ag`]); yerleşim ve çizim pencere döngüsünde.

#![no_std]
#![no_main]

extern crate alloc;

mod ag;
mod betik;
mod canli;
mod cizim;
mod girdi;
mod hat;
mod icsayfa;
mod sayfa;
mod soru;

use larp::dil;
use alloc::collections::BTreeMap;
use core::sync::atomic::Ordering;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv};
use gui::gfx::{Canvas, Rect};
use gui::icons::Icon;
use gui::widgets::{FileDialog, FileMode, ListItem, ListView, Menu, MessageBox, ScrollBar, TextInput};
use larp::web::form::{FieldKind, Submission};
use larp::web::url::{Url, percent_decode};
use larp::webnet::{Fail, Raw, Request, address, bookmarks, save_bookmarks};
use larp::{String, ToString, Vec, cli, env, format, fs, time};

use ag::{Cancel, Event, Kind, Loader};
use sayfa::{Doc, Store};

pub const SCHEME: &str = "tarayici";

const TABS_H: i32 = 36;
const BAR_H: i32 = 44;
const FIND_H: i32 = 44;
/// Geçmişte belgesi bellekte tutulan komşu sayfa sayısı
const KEEP_DOCS: usize = 4;
/// Betikleri çalışan belgeler daha çok yer tutar
const KEEP_LIVE: usize = 1;
const MAX_PICTURES: usize = 500;
/// Stil dosyaları bu süreden uzun gecikirse sayfa stilsiz gösterilir
const SHEET_WAIT_MS: u64 = 4000;
/// Gelen resimler için yeniden yerleştirmeler arası en kısa süre
const LAYOUT_MS: u64 = 250;
const ZOOMS: [u32; 13] = [30, 50, 67, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];

/// Yükleme bitince gidilecek yer; kullanıcı kaydırınca unutulur
#[derive(Clone)]
enum Goal {
    Pos(i32, i32),
    Anchor(String),
}

struct Entry {
    url: Url,
    title: String,
    body: Option<(String, Vec<u8>)>,
    doc: Option<Doc>,
    /// Kaydırma (ekran pikseli)
    scroll: (i32, i32),
    /// Belgenin numarası; `pushState` girdileri aynı belgeyi paylaşır
    doc_id: u64,
    /// `history.state` (JSON)
    state: String,
    /// Sayfanın açtığı uyarı pencereleri
    dialogs: u32,
}

struct Load {
    id: u64,
    cancel: Cancel,
    url: Url,
    body: Option<(String, Vec<u8>)>,
    replace: bool,
    hops: u32,
    /// Sayfayı göstermek yerine kaydet
    save: bool,
}

struct Tab {
    hist: Vec<Entry>,
    pos: usize,
    load: Option<Load>,
    /// Sayfanın resim ve stil indirmeleri
    parts: Cancel,
    status: String,
    goal: Option<Goal>,
    /// Belge yerleştirilmeli (yeni resim, stil, boyut)
    stale: bool,
    born: u64,
    /// Zamanlı yönlendirme
    refresh: Option<(u64, Url)>,
    /// Sırada çalışacak betik olabilir
    pump: bool,
    /// Sayfayı betik değiştirdi: yerleşim beklemez
    soon: bool,
    scrolled: bool,
    session: canli::Areas,
}

impl Tab {
    fn new() -> Tab {
        Tab { hist: Vec::new(), pos: 0, load: None, parts: Cancel::default(), status: String::new(), goal: None, stale: false, born: 0, refresh: None, pump: false, soon: false, scrolled: false, session: Default::default() }
    }

    fn entry(&self) -> Option<&Entry> {
        self.hist.get(self.pos)
    }

    fn doc(&self) -> Option<&Doc> {
        self.entry()?.doc.as_ref()
    }

    fn doc_mut(&mut self) -> Option<&mut Doc> {
        self.hist.get_mut(self.pos)?.doc.as_mut()
    }

    fn title(&self) -> &str {
        match (self.entry(), &self.load) {
            (Some(e), _) => &e.title,
            (None, Some(l)) => &l.url.host,
            _ => dil!("Yeni sekme", "New tab"),
        }
    }

    fn url(&self) -> Option<&Url> {
        self.load.as_ref().filter(|l| !l.save).map(|l| &l.url).or(self.entry().map(|e| &e.url))
    }

    fn stop(&mut self) {
        if let Some(l) = self.load.take() {
            l.cancel.store(true, Ordering::Relaxed);
        }
        self.parts.store(true, Ordering::Relaxed);
        self.parts = Cancel::default();
        self.status.clear();
        self.refresh = None;
    }
}

/// Onaydan sonra yapılacak iş
enum After {
    Submit(Submission),
    Reload,
    Overwrite(String, Vec<u8>),
}

enum Modal {
    None,
    Save(FileDialog, Vec<u8>),
    Ask(MessageBox, After),
    Info(MessageBox),
    /// Seçim listesi: alan numarası
    Pick(ListView, usize),
}

/// İndirilen sayfa parçası
struct Part {
    url: String,
    sheet: bool,
    font: bool,
    cancel: Cancel,
}

/// Fareyle süren iş
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    /// Bağlantı, düğme: aynı hedefte bırakılırsa etkinleşir
    Press(larp::web::boxes::Target),
    Text,
    Field,
}

/// Geçici dosya ve klasörü
struct Temp(String, String);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove(&self.0);
        let _ = fs::remove(&self.1);
    }
}

struct Browser {
    loader: Loader,
    store: Store,
    parts: BTreeMap<u64, Part>,
    tabs: Vec<Tab>,
    cur: usize,
    closed: Vec<Url>,
    /// Gezilenler: (adres, başlık), eskiden yeniye
    log: Vec<(String, String)>,
    downloads: Vec<(String, usize)>,
    /// Okuyucuda açılan PDF'ler; pencere kapanınca silinir
    temps: Vec<Temp>,
    marks: Vec<(String, String)>,
    next_doc: u64,

    addr: TextInput,
    suggest: Option<ListView>,
    suggested: Vec<String>,
    find: TextInput,
    finding: bool,
    bar: ScrollBar,
    menu: Menu,
    menu_target: Option<Url>,
    modal: Modal,
    zoom: usize,
    /// Üzerinde durulan bağlantının adresi
    hint: String,
    /// Geçici ileti ve bitiş zamanı
    notice: (String, u64),
    hover: Option<cizim::Spot>,
    /// Farenin altındaki ve basılı tutulan öğe
    under: larp::web::html::NodeId,
    held: larp::web::html::NodeId,
    /// Odak klavyeyle taşındı
    ring: bool,
    mouse: (i32, i32),
    mods: u8,
    drag: Drag,
    /// Metin seçiminin başladığı yer
    anchor: gui::webview::Point,
    /// İmlecin son yanıp sönmesi
    blinked: u64,
    last_layout: u64,
    /// Son yerleşimin süresi
    layout_cost: u64,
    w: i32,
    h: i32,
    focused: bool,
    /// Son bakışta stil dosyaları bekleniyordu
    was_waiting: bool,
    dirty: bool,
    /// Yalnızca bu bölge değişti
    dirty_rect: Option<Rect>,
    painted: Option<cizim::Painted>,
    /// Son çizimdeki seçim, imleç ve alanların özeti
    page_state: String,
    scrolled_only: bool,

    // Betikler
    calls: BTreeMap<u64, canli::Call>,
    /// Sayfaların bağlantıları ve Worker'ları
    posts: hat::Posts,
    heard: Vec<canli::Heard>,
    replies: Vec<(u64, u64, Result<betik::Answer, String>)>,
    /// İnen resim ve stiller: (belge, adres, başarılı, stil)
    landed: Vec<(u64, String, bool, bool)>,
    actions: Vec<Action>,
    areas: canli::Areas,
    /// Farenin üstündeki öğe
    over: Option<larp::web::html::NodeId>,
    /// Basılan öğe, düğme, çift tıklama
    pressed: Option<(larp::web::html::NodeId, u8, bool)>,
    /// Basılı fare düğmeleri (DOM biçiminde)
    buttons: u32,
    /// Basılı tutulan tuş
    down: u16,
    /// Son karenin zamanı
    framed: u64,
    /// Konsolun gösterdiği belge
    console_doc: u64,
}

/// `from` sayfasındaki bir bağlantı `to` adresine gidebilir mi
fn allowed(from: Option<&Url>, to: &Url) -> Result<(), String> {
    let internal = from.is_none_or(|f| f.scheme == SCHEME);
    if to.scheme == SCHEME && !internal {
        return Err(dil!("Web sayfaları tarayıcının iç sayfalarını açamaz.", "Web pages cannot open the browser's internal pages.").to_string());
    }
    if to.scheme == "file" && !internal && from.is_some_and(|f| f.scheme != "file") {
        return Err(dil!("Web sayfaları yerel dosyalara bağlanamaz; adresi adres çubuğuna yazabilirsiniz.", "Web pages cannot link to local files; you can type the address into the address bar.").to_string());
    }
    if !to.is_http() && !matches!(to.scheme.as_str(), "file" | "data" | SCHEME) {
        return Err(dil!(format!("Desteklenmeyen adres türü: {}:" => "Unsupported address type: {}:", to.scheme)));
    }
    Ok(())
}

impl Browser {
    fn new(loader: Loader) -> Browser {
        Browser {
            loader,
            store: Store::default(),
            parts: BTreeMap::new(),
            tabs: Vec::new(),
            cur: 0,
            closed: Vec::new(),
            log: Vec::new(),
            downloads: Vec::new(),
            temps: Vec::new(),
            marks: bookmarks(),
            next_doc: 1,
            addr: TextInput::new(dil!("Adres ya da aranacak sözcükler", "Address or words to search for")),
            suggest: None,
            suggested: Vec::new(),
            find: TextInput::new(dil!("Sayfada bul", "Find in page")),
            finding: false,
            bar: ScrollBar::new(),
            menu: Menu::new(Vec::new()),
            menu_target: None,
            modal: Modal::None,
            zoom: 5,
            hint: String::new(),
            notice: (String::new(), 0),
            hover: None,
            under: larp::web::html::NONE,
            held: larp::web::html::NONE,
            ring: false,
            mouse: (-1, -1),
            mods: 0,
            drag: Drag::None,
            anchor: (0, 0),
            blinked: 0,
            last_layout: 0,
            layout_cost: 0,
            w: 1,
            h: 1,
            focused: false,
            was_waiting: false,
            dirty: true,
            dirty_rect: None,
            painted: None,
            page_state: String::new(),
            scrolled_only: false,
            calls: BTreeMap::new(),
            posts: Default::default(),
            heard: Vec::new(),
            replies: Vec::new(),
            landed: Vec::new(),
            actions: Vec::new(),
            areas: Default::default(),
            over: None,
            pressed: None,
            buttons: 0,
            down: 0,
            framed: 0,
            console_doc: 0,
        }
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.cur]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.cur]
    }

    fn doc(&self) -> Option<&Doc> {
        self.tab().doc()
    }

    fn zoomed(&self) -> f32 {
        ZOOMS[self.zoom] as f32 / 100.0
    }

    /// Sayfanın göründüğü alan
    fn area(&self) -> Rect {
        let top = TABS_H + BAR_H;
        Rect::new(0, top, (self.w - ScrollBar::W).max(1), (self.h - top - if self.finding { FIND_H } else { 0 }).max(1))
    }

    fn say(&mut self, s: impl Into<String>) {
        self.notice = (s.into(), time::uptime_ms() + 4000);
        self.dirty = true;
    }

    // ───────────────────────────── Sekmeler ─────────────────────────────

    fn new_tab(&mut self, url: Option<Url>, from: Option<Url>, background: bool) {
        // Reddedilecek adres için boş sekme açılmasın
        if let Some(u) = &url
            && let Err(e) = allowed(from.as_ref(), u)
        {
            return self.say(e);
        }
        let at = if self.tabs.is_empty() { 0 } else { self.cur + 1 };
        self.tabs.insert(at, Tab::new());
        if !background || self.tabs.len() == 1 {
            self.leave_field();
            self.cur = at;
        }
        let blank = url.is_none();
        let url = url.unwrap_or_else(|| Url::parse(&format!("{SCHEME}:baslangic")).unwrap());
        self.open(at, Request { url, body: None }, from, false);
        self.tab_changed();
        if blank {
            self.addr.focused = true;
        }
    }

    fn close_tab(&mut self, i: usize, ctx: &mut Ctx) {
        self.leave_page(i);
        if let Some(id) = self.tabs[i].doc().map(|d| d.id) {
            self.drop_calls(id);
        }
        self.tabs[i].stop();
        if let Some(u) = self.tabs[i].entry().map(|e| e.url.clone()).filter(|u| u.scheme != SCHEME) {
            self.closed.push(u);
        }
        if self.tabs.len() == 1 {
            ctx.actions.push(Action::Close);
            return;
        }
        self.tabs.remove(i);
        if self.cur > i || self.cur == self.tabs.len() {
            self.cur -= 1;
        }
        self.tab_changed();
    }

    fn switch(&mut self, i: usize) {
        if i < self.tabs.len() && i != self.cur {
            self.leave_field();
            self.cur = i;
            self.tab_changed();
        }
    }

    fn tab_changed(&mut self) {
        self.addr.focused = false;
        self.suggest = None;
        self.hint.clear();
        self.drag = Drag::None;
        self.over = None;
        self.pressed = None;
        self.show_address();
        self.refind();
        self.tab_mut().stale = true;
        self.last_layout = 0;
        self.settle();
        self.dirty = true;
    }

    fn show_address(&mut self) {
        if self.addr.focused {
            return;
        }
        let s = self.tab().url().filter(|u| u.scheme != SCHEME).map(|u| if u.scheme == "data" { "data:".to_string() } else { u.to_string() }).unwrap_or_default();
        self.addr.set_text(&s);
        self.dirty = true;
    }

    // ───────────────────────────── Gezinme ─────────────────────────────

    /// Kullanıcının adres çubuğuna yazdığı
    fn go(&mut self, text: &str) {
        if let Some(url) = address(text) {
            self.addr.focused = false;
            self.suggest = None;
            self.open(self.cur, Request { url, body: None }, None, false);
        }
    }

    /// Adresi `t` sekmesinde açar. `from`: bağlantının bulunduğu sayfa.
    fn open(&mut self, t: usize, req: Request, from: Option<Url>, replace: bool) {
        self.open_hop(t, req, from, replace, 0);
    }

    fn open_hop(&mut self, t: usize, mut req: Request, from: Option<Url>, replace: bool, hops: u32) {
        if let Err(e) = allowed(from.as_ref(), &req.url) {
            return self.say(e);
        }
        // Başlangıç sayfasındaki adres kutusu
        if req.url.scheme == SCHEME && req.url.path == "git" {
            let q = req.url.query.take().unwrap_or_default().replace('+', " ");
            let q = String::from_utf8_lossy(&percent_decode(q.strip_prefix("q=").unwrap_or(&q))).into_owned();
            let Some(u) = address(&q) else { return };
            req = Request { url: u, body: None };
            if let Err(e) = allowed(None, &req.url) {
                return self.say(e);
            }
        }
        let url = req.url.clone();
        // Aynı sayfanın başka yeri: yeniden yüklenmez ama geri dönülebilir
        let tab = &mut self.tabs[t];
        if !replace
            && req.body.is_none()
            && url.fragment.is_some()
            && tab.entry().is_some_and(|e| e.body.is_none() && e.doc.is_some() && e.url.same_document(&url))
        {
            self.go_within(t, url, false);
            return;
        }
        tab.stop();
        if url.scheme == SCHEME {
            let raw = self.internal(&url);
            return self.show(t, raw, None, replace, None, hops);
        }
        let cancel = Cancel::default();
        let id = self.loader.hub.start(Kind::Page, Request { url: url.clone(), body: req.body.clone() }, cancel.clone());
        self.tabs[t].load = Some(Load { id, cancel, url, body: req.body, replace, hops, save: false });
        self.show_address();
        self.dirty = true;
    }

    fn internal(&mut self, url: &Url) -> Raw {
        let (name, arg) = match &url.query {
            Some(q) => (url.path.clone(), q.clone()),
            None => url.path.split_once('?').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((url.path.clone(), String::new())),
        };
        match name.as_str() {
            "yardim" => icsayfa::help(),
            "konsol" => {
                let code = String::from_utf8_lossy(&percent_decode(&arg.strip_prefix("k=").unwrap_or("").replace('+', " "))).into_owned();
                self.console(Some(code.as_str()).filter(|c| !c.trim().is_empty()))
            }
            "yerimleri" => icsayfa::bookmark_page(),
            "gecmis" => icsayfa::history(&self.log),
            "indirilenler" => icsayfa::downloads(&self.downloads),
            "sil" => {
                self.marks = bookmarks();
                if let Some(i) = arg.parse::<usize>().ok().filter(|&i| i < self.marks.len()) {
                    self.marks.remove(i);
                    self.write_marks();
                }
                icsayfa::bookmark_page()
            }
            _ => icsayfa::start(),
        }
    }

    fn write_marks(&mut self) {
        if let Err(e) = save_bookmarks(&self.marks) {
            self.say(dil!(format!("Yer imleri yazılamadı: {e}" => "Could not write the bookmarks: {e}")));
        }
    }

    /// İç sayfayı yeni sekmede açar.
    fn open_internal(&mut self, name: &str) {
        self.new_tab(Url::parse(&format!("{SCHEME}:{name}")), None, false);
        self.addr.focused = false;
    }

    /// Bu sayfayla ilgili üretilmiş sayfayı (kaynak, bilgi) yeni sekmede gösterir.
    fn open_raw(&mut self, raw: Raw) {
        self.leave_field();
        self.tabs.insert(self.cur + 1, Tab::new());
        self.cur += 1;
        self.show(self.cur, raw, None, false, None, 0);
        self.tab_changed();
    }

    /// Yüklenen kaynağı geçmişe ekleyip gösterir.
    fn show(&mut self, t: usize, raw: Raw, body: Option<(String, Vec<u8>)>, replace: bool, fragment: Option<String>, hops: u32) {
        let id = self.next_doc;
        self.next_doc += 1;
        let doc = match Doc::load(id, raw, &mut self.store, true) {
            Ok(d) => d,
            Err(raw) => {
                // Gösterilemeyen tür: kaydet
                if self.tabs[t].hist.is_empty() {
                    let start = icsayfa::start();
                    self.show(t, start, None, false, None, 0);
                }
                self.show_address();
                return if raw.body[..raw.body.len().min(1024)].windows(5).any(|w| w == b"%PDF-") { self.open_pdf(raw) } else { self.save_as(&raw.url, raw.body) };
            }
        };
        let mut url = doc.url.clone();
        url.fragment = url.fragment.or(fragment);
        if let Some((0, to)) = &doc.refresh
            && hops < 5
            && allowed(Some(&doc.url), to).is_ok()
        {
            let (to, from) = (to.clone(), doc.url.clone());
            return self.open_hop(t, Request { url: to, body: None }, Some(from), replace, hops + 1);
        }
        if url.scheme != SCHEME {
            let s = url.to_string();
            self.log.retain(|(u, _)| *u != s);
            self.log.push((s, doc.title.clone()));
        }
        let now = time::uptime_ms();
        self.leave_page(t);
        if replace {
            if let Some(id) = self.tabs[t].doc().map(|d| d.id) {
                self.drop_calls(id);
            }
        } else {
            self.shelve(t);
        }
        let tab = &mut self.tabs[t];
        tab.stop();
        tab.refresh = doc.refresh.as_ref().filter(|(s, _)| *s > 0).map(|(s, u)| (now + *s as u64 * 1000, u.clone()));
        tab.goal = url.fragment.clone().filter(|_| !replace).map(Goal::Anchor);
        let mut e = Entry { title: doc.title.clone(), url, body, doc: Some(doc), scroll: (0, 0), doc_id: id, state: String::new(), dialogs: 0 };
        if replace && !tab.hist.is_empty() {
            let old = &mut tab.hist[tab.pos];
            e.scroll = old.scroll;
            tab.goal = Some(Goal::Pos(old.scroll.0, old.scroll.1));
            // Yenilenen belgenin öteki girdileri yenisine bağlanır
            let same = old.url.same_document(&e.url).then_some(old.doc_id);
            if same.is_some() {
                e.state = core::mem::take(&mut old.state);
            }
            *old = e;
            for h in tab.hist.iter_mut().filter(|h| Some(h.doc_id) == same) {
                h.doc_id = id;
            }
        } else {
            tab.hist.truncate(tab.pos + 1);
            tab.hist.push(e);
            tab.pos = tab.hist.len() - 1;
        }
        tab.stale = true;
        tab.born = now;
        // Uzaktaki belgeler bellekten atılır; yeniden üretilemeyenler (POST) tutulur
        let pos = tab.pos;
        for (i, e) in tab.hist.iter_mut().enumerate() {
            let keep = if e.doc.as_ref().is_some_and(|d| d.script.is_some()) { KEEP_LIVE } else { KEEP_DOCS };
            if i.abs_diff(pos) > keep && e.body.is_none() && e.url.scheme != SCHEME {
                e.doc = None;
            }
        }
        self.start_script(t);
        if t == self.cur && !self.addr.focused {
            self.autofocus();
        }
        if t == self.cur {
            self.drag = Drag::None;
            self.over = None;
            self.pressed = None;
            self.hint.clear();
            self.last_layout = 0;
            self.show_address();
            self.settle();
        }
        self.dirty = true;
    }

    /// `autofocus` özniteliği olan ilk alana odaklanır.
    fn autofocus(&mut self) {
        let Some(d) = self.doc() else { return };
        if let Some((i, n)) = d.fields.iter().enumerate().find(|(_, f)| d.tree.attr(f.node, "autofocus").is_some() && f.is_editable_text() && !f.disabled).map(|(i, f)| (i, f.value.len())) {
            self.focus_field(i, n, n);
        }
    }

    fn travel(&mut self, back: bool) {
        let tab = self.tab();
        let to = if back { tab.pos.checked_sub(1) } else { Some(tab.pos + 1).filter(|&p| p < tab.hist.len()) };
        if let Some(to) = to {
            self.jump(self.cur, to);
        }
    }

    /// Geçmişin `to` girdisine gider.
    fn jump(&mut self, t: usize, to: usize) {
        if t == self.cur {
            self.leave_field();
        }
        let tab = &mut self.tabs[t];
        let from = tab.pos;
        let (a, b) = (&tab.hist[from], &tab.hist[to]);
        if from == to {
            return;
        }
        let (sx, sy) = b.scroll;
        // `pushState` ya da çıpa: belge aynıdır, yalnızca adresi değişir
        if a.doc_id == b.doc_id && a.doc.is_some() {
            let hash_only = a.url.same_document(&b.url) && a.url != b.url;
            let (url, state) = (b.url.clone(), b.state.clone());
            tab.hist[to].doc = tab.hist[from].doc.take();
            tab.hist[to].dialogs = tab.hist[from].dialogs;
            tab.pos = to;
            tab.goal = Some(Goal::Pos(sx, sy));
            if tab.doc_mut().is_some_and(|d| d.move_to(url.clone())) {
                tab.stale = true;
            }
            self.show_address();
            self.with_script(t, |s| s.popped(url, state, hash_only));
            self.apply_goal(t);
            self.dirty = true;
            return;
        }
        self.leave_page(t);
        self.shelve(t);
        let tab = &mut self.tabs[t];
        tab.stop();
        tab.pos = to;
        tab.goal = Some(Goal::Pos(sx, sy));
        if tab.hist[to].doc.is_none() {
            // Daha önce açılmış girdi: yazılmış adres gibi güvenilir
            let req = Request { url: tab.hist[to].url.clone(), body: tab.hist[to].body.clone() };
            self.open(t, req, None, true);
        }
        if t == self.cur {
            self.tab_changed();
        }
    }

    /// Ayrılınan betikli belge: isteği yarım kalan yeniden kullanılmaz.
    fn shelve(&mut self, t: usize) {
        let tab = &mut self.tabs[t];
        let pos = tab.pos;
        let Some(id) = tab.doc().filter(|d| d.script.is_some()).map(|d| d.id) else { return };
        if self.drop_calls(id) || !self.tabs[t].doc().is_some_and(|d| d.script.as_ref().is_some_and(|s| s.done())) {
            let e = &mut self.tabs[t].hist[pos];
            if e.body.is_none() {
                e.doc = None;
            }
        }
    }

    fn reload(&mut self, sure: bool) {
        let t = self.cur;
        let Some(e) = self.tab().entry() else { return };
        if e.body.is_some() && !sure {
            self.modal = Modal::Ask(MessageBox::new(dil!("Form yeniden gönderilsin mi?", "Submit the form again?"), dil!("Bu sayfa bir form gönderilerek açıldı. Yenilemek aynı bilgileri bir kez daha gönderir.", "This page was opened by submitting a form. Reloading sends the same information once more."), &[dil!("Gönder", "Send"), dil!("Vazgeç", "Cancel")]), After::Reload);
            self.dirty = true;
            return;
        }
        let req = Request { url: e.url.clone(), body: e.body.clone() };
        // Üretilmiş iç sayfaların (kaynak, bilgi) yenisi yoktur
        if req.url.scheme == SCHEME && matches!(req.url.path.as_str(), "kaynak" | "bilgi" | "sil") {
            return;
        }
        if let Some(d) = self.tabs[t].doc() {
            for u in &d.pictures {
                self.store.pictures.remove(u);
            }
            for u in &d.sheets {
                self.store.sheets.remove(u);
            }
            self.store.forget_scaled();
        }
        self.leave_field();
        self.open(t, req, None, true);
    }

    fn follow(&mut self, url: Url, new_tab: bool) {
        let from = self.doc().map(|d| d.url.clone());
        if new_tab {
            self.new_tab(Some(url), from, true);
        } else {
            self.leave_field();
            self.open(self.cur, Request { url, body: None }, from, false);
        }
    }

    fn toggle_bookmark(&mut self) {
        let Some(e) = self.tab().entry().filter(|e| e.url.scheme != SCHEME) else { return };
        let (u, t) = (e.url.to_string(), e.title.clone());
        self.marks = bookmarks();
        match self.marks.iter().position(|(m, _)| *m == u) {
            Some(i) => {
                self.marks.remove(i);
                self.say(dil!("Yer imi silindi", "Bookmark removed"));
            }
            None => {
                self.marks.push((u, t));
                self.say(dil!("Yer imlerine eklendi", "Added to bookmarks"));
            }
        }
        self.write_marks();
    }

    // ───────────────────────────── Kaydetme ─────────────────────────────

    fn save_as(&mut self, url: &Url, data: Vec<u8>) {
        let home = env::var("HOME").unwrap_or_else(|| "/tmp".to_string());
        let mut d = FileDialog::new(FileMode::Save, &home, &[]);
        d.set_name(&url.file_name());
        self.modal = Modal::Save(d, data);
        self.menu.close();
        self.dirty = true;
    }

    fn write_download(&mut self, path: &str, data: &[u8]) {
        match fs::write(path, data) {
            Ok(()) => {
                self.downloads.retain(|(p, _)| p != path);
                self.downloads.push((path.to_string(), data.len()));
                self.say(dil!(format!("Kaydedildi: {path} ({})" => "Saved: {path} ({})", gui::app::human(data.len() as u64))));
            }
            Err(e) => self.modal = Modal::Info(MessageBox::new(dil!("Kaydedilemedi", "Could not save"), &format!("{path}: {e}"), &[dil!("Tamam", "OK")])),
        }
    }

    /// PDF'i geçici bir dosyaya yazıp okuyucuda açar.
    fn open_pdf(&mut self, raw: Raw) {
        let dir = format!("/tmp/tarayici-{}-{}", larp::sys::getpid(), self.next_doc);
        let name = raw.url.file_name();
        let path = fs::join(&dir, if name.to_lowercase().ends_with(".pdf") { &name } else { "belge.pdf" });
        // Klasör yeni olmalı: başkasının hazırladığı bir yere yazılmaz
        let done = fs::create_dir(&dir).and_then(|()| {
            self.temps.push(Temp(path.clone(), dir));
            fs::File::create_private(&path)?.write_all(&raw.body)
        });
        match done {
            Ok(()) => {
                self.actions.push(Action::Launch { program: "pdf".into(), arg: path });
                self.say(dil!("PDF okuyucuda açılıyor", "Opening in the PDF reader"));
            }
            Err(_) => self.save_as(&raw.url, raw.body),
        }
    }

    fn save_page(&mut self) {
        if let Some((u, b)) = self.doc().map(|d| (d.url.clone(), d.source.clone())) {
            self.save_as(&u, b);
        }
    }

    /// Bağlantının gösterdiği dosyayı indirip kaydetme penceresini açar.
    fn download(&mut self, url: Url) {
        let from = self.doc().map(|d| d.url.clone());
        if url.scheme == SCHEME {
            return self.say(dil!("İç sayfalar kaydedilemez", "Internal pages cannot be saved"));
        }
        if let Err(e) = allowed(from.as_ref(), &url) {
            return self.say(e);
        }
        if let Some(l) = self.tab_mut().load.take() {
            l.cancel.store(true, Ordering::Relaxed);
        }
        let cancel = Cancel::default();
        let id = self.loader.hub.start(Kind::Page, Request { url: url.clone(), body: None }, cancel.clone());
        self.tab_mut().load = Some(Load { id, cancel, url, body: None, replace: false, hops: 0, save: true });
        self.dirty = true;
    }

    // ───────────────────────────── Yükleme olayları ─────────────────────────────

    fn event(&mut self, e: Event) {
        match e {
            Event::Status(id, s) => {
                if let Some(t) = self.tabs.iter_mut().find(|t| t.load.as_ref().is_some_and(|l| l.id == id)) {
                    t.status = s;
                    self.dirty = true;
                }
            }
            Event::Page(id, r) => {
                let Some(t) = self.tabs.iter().position(|t| t.load.as_ref().is_some_and(|l| l.id == id)) else { return };
                let l = self.tabs[t].load.take().unwrap();
                self.tabs[t].status.clear();
                self.dirty = true;
                match r {
                    Err(Fail::Cancelled) => {}
                    Err(Fail::Message(m)) if l.save => self.say(m),
                    Ok(raw) if l.save => self.save_as(&raw.url, raw.body),
                    Err(Fail::Message(m)) => self.show(t, icsayfa::error(&l.url, &m), None, l.replace, None, l.hops),
                    Ok(raw) => self.show(t, raw, l.body, l.replace, l.url.fragment, l.hops),
                }
            }
            Event::Sheet(id, r) => {
                let Some(p) = self.parts.remove(&id) else { return };
                let ok = r.is_some();
                if !p.cancel.load(Ordering::Relaxed) {
                    let css = r.map(|(u, css)| larp::web::style::absolute_urls(&css, &u).into());
                    self.store.sheets.insert(p.url.clone(), css);
                }
                self.arrived(&p, ok);
            }
            Event::Answer(id, r) => self.answered(id, r),
            Event::Wire(doc, id, e) => self.heard.push(canli::Heard::Wire(doc, id, e)),
            Event::Work(doc, id, e) => self.heard.push(canli::Heard::Work(doc, id, e)),
            Event::Font(id, f) => {
                let Some(p) = self.parts.remove(&id) else { return };
                if p.cancel.load(Ordering::Relaxed) {
                    return;
                }
                gui::text::add_web(&p.url, f);
                self.new_fonts();
                if self.parts.is_empty() {
                    self.last_layout = 0;
                }
            }
            Event::Picture(id, r) => {
                let Some(p) = self.parts.remove(&id) else { return };
                if !p.cancel.load(Ordering::Relaxed) {
                    self.store.pictures.insert(p.url.clone(), r.and_then(Into::into));
                }
                let ok = self.store.size(&p.url).flatten().is_some();
                self.arrived(&p, ok);
            }
        }
    }

    /// Yazıların ölçüleri değişmiş olabilir.
    pub fn new_fonts(&mut self) {
        self.tabs.iter_mut().for_each(|t| t.stale = true);
        self.dirty = true;
    }

    /// Bu parçayı kullanan sayfalar yeniden yerleştirilecek.
    fn arrived(&mut self, p: &Part, ok: bool) {
        self.landed(&p.url, ok, p.sheet);
        for (i, t) in self.tabs.iter_mut().enumerate() {
            let Some(d) = t.doc_mut() else { continue };
            if p.sheet && d.sheets.contains(&p.url) {
                d.restyle();
                t.stale = true;
            } else if !p.sheet && d.icon.as_ref() == Some(&p.url) {
                self.dirty = true;
            }
            if !p.sheet && t.doc().is_some_and(|d| d.pictures.contains(&p.url)) {
                t.stale = true;
            }
            if i == self.cur && t.stale {
                self.dirty = true;
            }
        }
        if self.parts.is_empty() {
            self.last_layout = 0;
        }
    }

    /// Sayfanın eksik stil ve resimlerini istemeye başlar.
    fn request_parts(&mut self) {
        let t = &self.tabs[self.cur];
        let Some(d) = t.doc() else { return };
        let cancel = t.parts.clone();
        let mut want: Vec<(String, bool)> = d.sheets.iter().filter(|u| !self.store.sheets.contains_key(*u)).map(|u| (u.clone(), true)).collect();
        want.extend(d.icon.iter().chain(d.pictures.iter().take(MAX_PICTURES)).filter(|u| !u.starts_with("svg:") && !self.store.pictures.contains_key(*u)).map(|u| (u.clone(), false)));
        let local = d.url.scheme == "file";
        for (u, sheet) in want {
            if self.parts.values().any(|p| p.url == u && p.sheet == sheet && !p.font) {
                continue;
            }
            // Yerel dosya yalnızca yerel sayfadan
            let url = Url::parse(&u).filter(|x| x.is_http() || x.scheme == "data" || x.scheme == "file" && local);
            let Some(url) = url else {
                if sheet {
                    self.store.sheets.insert(u, None);
                } else {
                    self.store.pictures.insert(u, None);
                }
                continue;
            };
            let id = self.loader.hub.start(if sheet { Kind::Sheet } else { Kind::Picture }, Request { url, body: None }, cancel.clone());
            self.parts.insert(id, Part { url: u, sheet, font: false, cancel: cancel.clone() });
        }
        for u in gui::text::wanted() {
            if self.parts.values().any(|p| p.url == u && p.font && !p.cancel.load(Ordering::Relaxed)) {
                continue;
            }
            match Url::parse(&u).filter(|x| x.is_http() || x.scheme == "data" || x.scheme == "file" && local) {
                Some(url) => {
                    let id = self.loader.hub.start(Kind::Font, Request { url, body: None }, cancel.clone());
                    self.parts.insert(id, Part { url: u, sheet: false, font: true, cancel: cancel.clone() });
                }
                None => gui::text::add_web(&u, None),
            }
        }
    }

    /// Stil dosyaları beklenirken sayfa gösterilmez.
    fn waiting(&self) -> bool {
        let t = self.tab();
        t.doc().is_some_and(|d| d.waits_for_sheets(&self.store)) && time::uptime_ms() < t.born + SHEET_WAIT_MS
    }

    /// Sayfa bekleyen değişiklik varsa yeniden yerleştirilir (sık değil).
    fn settle(&mut self) {
        let now = time::uptime_ms();
        let first = self.doc().is_some_and(|d| d.page.draws.is_empty());
        // Betiğin değiştirdiği sayfa hemen, ama yerleşime zamanın yarısından çoğu gitmeden
        let wait = if self.tab().soon { (self.layout_cost * 2).min(LAYOUT_MS) } else { LAYOUT_MS };
        if self.tab().stale && !(self.waiting() && !first) && now >= self.last_layout + wait {
            self.relayout();
        }
    }

    fn relayout(&mut self) {
        let (area, z) = (self.area(), self.zoomed());
        let t = &mut self.tabs[self.cur];
        t.stale = false;
        t.soon = false;
        let start = time::uptime_ms();
        let keep = t.doc().map(|d| d.pictures.clone()).unwrap_or_default();
        let Some(d) = t.doc_mut() else { return };
        let first = !d.laid;
        d.layout((area.w as f32 / z, area.h as f32 / z), z, &self.store);
        self.store.trim(&keep);
        self.request_parts();
        // İstenen adres geçersiz çıktıysa stil beklemesi bitmiş olabilir
        self.apply_goal(self.cur);
        self.last_layout = time::uptime_ms();
        self.layout_cost = self.last_layout - start;
        if first {
            self.first_layout();
        }
        self.observe();
        self.refind();
        self.painted = None;
        self.dirty = true;
    }

    // ───────────────────────────── Kaydırma ─────────────────────────────

    fn max_scroll(&self, t: usize) -> (i32, i32) {
        let (a, z) = (self.area(), self.zoomed());
        self.tabs[t].doc().map_or((0, 0), |d| (((d.page.width * z) as i32 - a.w).max(0), ((d.page.height * z) as i32 - a.h).max(0)))
    }

    fn scroll_to(&mut self, t: usize, x: i32, y: i32) {
        let m = self.max_scroll(t);
        let tab = &mut self.tabs[t];
        if let Some(e) = tab.hist.get_mut(tab.pos) {
            let to = (x.clamp(0, m.0), y.clamp(0, m.1));
            if e.scroll != to {
                e.scroll = to;
                tab.scrolled = true;
                self.dirty = true;
            }
        }
    }

    fn scroll_by(&mut self, dx: i32, dy: i32) {
        self.tab_mut().goal = None;
        if let Some((x, y)) = self.tab().entry().map(|e| e.scroll) {
            self.scroll_to(self.cur, x + dx, y + dy);
        }
    }

    fn apply_goal(&mut self, t: usize) {
        let z = self.zoomed();
        let tab = &self.tabs[t];
        let old = tab.entry().map_or((0, 0), |e| e.scroll);
        let to = match (&tab.goal, tab.doc()) {
            (Some(Goal::Pos(x, y)), _) => (*x, *y),
            (Some(Goal::Anchor(a)), Some(d)) => {
                let name = String::from_utf8_lossy(&percent_decode(a)).into_owned();
                match d.anchor(&name).or_else(|| d.anchor(a)) {
                    Some(y) => (0, (y * z) as i32),
                    None if a.is_empty() || a == "top" => (0, 0),
                    None => old,
                }
            }
            _ => old,
        };
        self.scroll_to(t, to.0, to.1);
    }

    fn set_zoom(&mut self, i: usize) {
        let old = self.zoomed();
        self.zoom = i.min(ZOOMS.len() - 1);
        let k = self.zoomed() / old;
        // Okunan yer korunur
        let t = self.cur;
        if let Some((x, y)) = self.tab().entry().map(|e| e.scroll) {
            self.tabs[t].goal = Some(Goal::Pos((x as f32 * k) as i32, (y as f32 * k) as i32));
        }
        self.store.forget_scaled();
        self.relayout();
        self.tabs[t].goal = None;
        self.say(dil!(format!("Yakınlaştırma: %{}" => "Zoom: {}%", ZOOMS[self.zoom])));
    }

    // ───────────────────────────── Formlar ─────────────────────────────

    fn submit(&mut self, form: Option<larp::web::html::NodeId>, button: Option<usize>) {
        let Some(id) = form else { return self.say(dil!("Bu düğme bir forma bağlı değil", "This button does not belong to a form")) };
        let button = button.and_then(|b| Some(self.doc()?.fields.get(b)?.node));
        if self.scripted(self.cur) && !self.fire("submit", Some(id), &betik::Input { related: button, ..Default::default() }) {
            return;
        }
        self.send(self.cur, id, button);
    }

    /// Formu olaysız gönderir.
    fn send(&mut self, t: usize, id: larp::web::html::NodeId, button: Option<larp::web::html::NodeId>) {
        let Some(page) = self.tabs[t].entry().map(|e| e.url.clone()) else { return };
        let Some(d) = self.tabs[t].doc() else { return };
        let form = Some(id);
        let button = button.and_then(|b| d.field_of(b));
        let Some(s) = larp::web::form::submit(&d.tree, &d.fields, id, button, &d.base, &page) else {
            return self.say(dil!("Formun adresi geçersiz", "The form's address is invalid"));
        };
        let secret = d.fields.iter().any(|f| f.form == form && f.kind == FieldKind::Password && !f.value.is_empty());
        if secret && s.url.scheme == "http" {
            let text = dil!(format!("Parola {} sunucusuna şifrelenmeden gidecek; aradaki herkes okuyabilir." => "The password will be sent to {} without encryption; anyone in between can read it.", s.url.host));
            self.modal = Modal::Ask(MessageBox::new(dil!("Parola şifresiz gönderilsin mi?", "Send the password unencrypted?"), &text, &[dil!("Vazgeç", "Cancel"), dil!("Yine de gönder", "Send anyway")]), After::Submit(s));
            self.dirty = true;
            return;
        }
        if t == self.cur {
            self.send_form(s);
        } else {
            let from = self.tabs[t].doc().map(|d| d.url.clone());
            self.open(t, Request { url: s.url, body: s.body }, from, false);
        }
    }

    fn send_form(&mut self, s: Submission) {
        let from = self.doc().map(|d| d.url.clone());
        self.leave_field();
        self.open(self.cur, Request { url: s.url, body: s.body }, from, false);
    }

    fn pick(&mut self, field: usize) {
        let Some(f) = self.doc().and_then(|d| d.fields.get(field)) else { return };
        let multiple = matches!(f.kind, FieldKind::Select { multiple: true });
        let mut l = ListView::new();
        l.set_items(
            f.choices
                .iter()
                .map(|c| ListItem::new(&format!("{}{}", if multiple && c.selected { "✓ " } else { "" }, c.label)).detail(if c.disabled { dil!("kapalı", "off") } else { "" }))
                .collect(),
        );
        l.focused = true;
        l.select(f.choices.iter().position(|c| c.selected));
        self.modal = Modal::Pick(l, field);
        self.dirty = true;
    }
}

impl App for Browser {
    fn title(&self) -> String {
        dil!(format!("{} — Tarayıcı" => "{} — Browser", self.tab().title()))
    }

    fn icon(&self) -> Icon {
        Icon::Globe
    }

    fn initial_size(&self) -> (i32, i32) {
        (1000, 680)
    }

    fn min_size(&self) -> (i32, i32) {
        (420, 300)
    }

    fn resize(&mut self, w: i32, h: i32) {
        (self.w, self.h) = (w, h);
        self.tab_mut().stale = true;
        self.last_layout = 0;
        self.settle();
        if self.doc().is_some_and(|d| d.laid) {
            self.with_script(self.cur, |s| s.resized());
        }
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect> {
        self.focused = focused;
        self.draw(c, full)
    }

    fn focus_changed(&mut self, on: bool) {
        self.focused = on;
        self.mods = 0;
        self.dirty = true;
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        self.mods = ev.mods;
        if ev.pressed {
            self.on_key(ev, ctx);
        } else if self.page_has_keys() {
            self.key_event(ev);
        }
        self.sense();
        self.flush(ctx);
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        self.mouse = (ev.x, ev.y);
        let bit = match ev.button {
            1 => 1,
            2 => 2,
            4 => 4,
            _ => 0,
        };
        match ev.kind {
            gui::app::MouseKind::Down => self.buttons |= bit,
            gui::app::MouseKind::Up => self.buttons &= !bit,
            _ => {}
        }
        self.on_mouse(ev, ctx);
        self.flush(ctx);
    }

    fn poll_fd(&self) -> Option<usize> {
        Some(self.loader.fd())
    }

    fn readable(&mut self, ctx: &mut Ctx) {
        for e in self.loader.take() {
            self.event(e);
        }
        self.settle();
        self.flush(ctx);
    }

    fn paste(&mut self, text: &str, ctx: &mut Ctx) {
        self.on_paste(text);
        self.flush(ctx);
    }

    fn dropped(&mut self, _x: i32, _y: i32, kind: &str, data: &str, _ctx: &mut Ctx) {
        if kind == "dosya"
            && let Some(url) = Url::from_user(data)
        {
            self.open(self.cur, Request { url, body: None }, None, false);
        }
    }

    fn frame_interval(&self) -> Option<u64> {
        let script = [self.script_interval(), self.motion_interval(), self.movie_interval()].into_iter().flatten().min();
        let tab = self.tab();
        if tab.soon || tab.pump && !self.waiting() {
            Some(5)
        } else if let Some(ms) = script.filter(|ms| *ms < 100) {
            Some(ms)
        } else if tab.load.is_some() || tab.stale || self.was_waiting {
            Some(100)
        } else if self.focused && self.doc().is_some_and(|d| d.caret.is_some()) || self.notice.1 != 0 {
            Some(script.unwrap_or(500).min(500))
        } else {
            script
        }
    }

    fn frame(&mut self, ctx: &mut Ctx) {
        self.settle();
        self.run_scripts();
        self.sense();
        self.move_on();
        self.play();
        self.animate();
        self.flush(ctx);
    }

    fn close_requested(&mut self, ctx: &mut Ctx) {
        (0..self.tabs.len()).for_each(|t| self.leave_page(t));
        self.save_areas();
        ctx.actions.push(Action::Close);
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.script_tick();
        let now = time::uptime_ms();
        for t in 0..self.tabs.len() {
            if let Some((at, to)) = self.tabs[t].refresh.clone()
                && now >= at
            {
                self.tabs[t].refresh = None;
                let from = self.tabs[t].doc().map(|d| d.url.clone());
                self.open(t, Request { url: to, body: None }, from, false);
            }
        }
        self.flush(ctx);
    }
}

larp::main!(main);

/// Betikler iç içe çağrılarda yığını kullanır; sayfaları yalnızca dokunuldukça ayrılır.
const STACK: usize = 64 << 20;

fn main() -> i32 {
    if let [_, "--sor", rest @ ..] = env::args() {
        return soru::run(rest);
    }
    match larp::thread::Builder::new().stack_size(STACK).spawn(window) {
        Ok(t) => t.join(),
        Err(e) => cli::fail(e),
    }
}

fn window() -> i32 {
    let a = cli::parse("c");
    if a.help_requested() {
        cli::usage(dil!("[-c KÖKLER.pem] [ADRES | DOSYA | DİZİN]…\n  Grafik web tarayıcısı; her adres bir sekmede açılır.\n  -c  ek güvenilen kök sertifikalar (PEM)\n  --guvensiz  sertifikaları denetleme (yalnızca deneme için)", "[-c ROOTS.pem] [ADDRESS | FILE | DIRECTORY]…\n  Graphical web browser; each address opens in a tab.\n  -c  extra trusted root certificates (PEM)\n  --guvensiz  do not verify certificates (for testing only)"));
        return 0;
    }
    let loader = match Loader::new(a.has_long("guvensiz"), a.value('c')) {
        Ok(l) => l,
        Err(e) => cli::fail(e),
    };
    let mut b = Browser::new(loader);
    for u in a.free.iter().filter_map(|s| address(s)) {
        b.new_tab(Some(u), None, false);
    }
    if b.tabs.is_empty() {
        b.new_tab(None, None, false);
    }
    b.switch(0);
    gui::client::run(b)
}
