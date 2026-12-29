//! Sayfa betikleri: JavaScript motorunu (`js`) belge ağacına bağlar.
//!
//! [`Script`] bir belgenin betik dünyasıdır. Tarayıcı her girişte belgeyi
//! [`View`] olarak ödünç verir, betik bitince geri alır; betiğin istediği
//! gezinme, indirme gibi işler [`Command`] olarak döner. Böylece pencere
//! döngüsü ile betikler hiçbir şeyi aynı anda tutmaz.
//!
//! - [`dugum`]: ağacın yerel işlevleri, düğüm nesneleri, canlı listeler
//! - [`gorunum`]: yerleşim, stil ve kaydırma soruları
//! - [`yuzey`]: `<canvas>` çizimi
//! - [`bag`]: öteki pencereler, `Worker`, `WebSocket`
//! - [`mesaj`]: aralarında gidip gelen değerler
//! - [`yukle`]: betiklerin sırası, modüller, ağ istekleri
//! - `dom.js`: olaylar, öğe sınıfları, `fetch` ve ötekiler

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, Ordering};

use gui::image::Image;
use js::{Host, Marker, Obj, Value, Vm};
use larp::web::html::{DOCUMENT, Document, NONE, NodeId};
use larp::web::motion::{Motions, Told};
use larp::web::paint::{Map, Page};
use larp::web::selector::Selector;
use larp::web::style::Style;
use larp::web::url::Url;

mod bag;
mod dugum;
mod gorunum;
mod mesaj;
mod yukle;
mod yuzey;

pub use bag::{Frames, Place, Wire, WireEvent, Work, WorkEvent, new_window};
pub use yuzey::Surfaces;
pub use yukle::{Answer, Ask, Wanted, local, needed};

use dugum::Query;

/// Bir girişte kesintisiz çalışma süresi
const RUN_MS: f64 = 8000.0;
/// Yerleşim soruları bir girişte bundan uzun sürerse eldeki yerleşim kullanılır
const LAYOUT_MS: f64 = 1500.0;
const HEAP_MAX: usize = 384 << 20;
/// Bu kadar yeni düğümden sonra kullanılmayanlar aranır
const FREE_AFTER: usize = 4096;
/// `localStorage` payı (karakter)
const AREA_MAX: usize = 5 << 20;

/// Belge ve çevresi
pub trait View: Any {
    fn tree(&self) -> &Document;
    fn tree_mut(&mut self) -> &mut Document;
    /// Değişen ağacı hemen yerleştirir.
    fn layout(&mut self);
    fn page(&self) -> &Page;
    fn style(&self, n: NodeId) -> Option<Rc<Style>>;
    fn pseudo(&self, n: NodeId, after: bool) -> Option<Rc<Style>>;
    fn viewport(&self) -> (f32, f32);
    /// Sayfanın `@font-face` aileleri
    fn fonts(&self) -> larp::web::fonts::Names {
        Default::default()
    }
    fn zoom(&self) -> f32;
    fn scroll(&self) -> (f32, f32);
    fn set_scroll(&mut self, to: (f32, f32));
    /// Katmanın içeriğinin pencereye dönüşümü
    fn map(&self, layer: usize) -> Map;
    fn layer_scroll(&self, n: NodeId) -> (f32, f32);
    fn set_layer_scroll(&mut self, n: NodeId, to: (f32, f32));
    /// Numaraları yeniden kullanılacak düğümler
    fn forget(&mut self, gone: &[NodeId]);
    /// Dış: bilinmiyor; iç None: yüklenemedi
    fn picture(&self, url: &str) -> Option<Option<(f32, f32)>>;
    /// Yüklenmiş resmin pikselleri ve doğal boyutu
    fn bitmap(&mut self, url: &str) -> Option<(Rc<Image>, f32, f32)>;
    /// `<canvas>` öğelerinin yüzeyleri
    fn surfaces(&self) -> Surfaces;
    /// Geçişler ve animasyonlar
    fn motions(&mut self) -> &mut Motions;
    fn cookie(&self) -> String;
    fn set_cookie(&mut self, line: &str);
    /// 0 uyarı, 1 onay, 2 soru. Onayda boş metin "evet", None "vazgeç" demektir.
    fn dialog(&mut self, kind: u32, text: &str, default: &str) -> Option<String>;
    /// `<iframe>` pencereleri
    fn frames(&self) -> Frames {
        Default::default()
    }
    /// `importScripts`: beklenerek indirilen (son adres, metin)
    fn import(&mut self, _url: &Url) -> Result<(String, String), String> {
        Err("not in a worker".into())
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

/// Zaman ve ortam
pub trait Clock {
    /// 1970'ten beri ms
    fn now(&self) -> f64;
    /// Açılıştan beri ms
    fn uptime(&self) -> f64;
    /// Yerel saatin farkı, dakika
    fn offset(&self, utc: f64) -> f64;
    fn random(&self) -> f64;
    fn locale(&self) -> &str;
}

/// Tarayıcının yapacağı işler
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Fetch(u64, Ask),
    Abort(u64),
    Navigate {
        url: Url,
        replace: bool,
    },
    Reload,
    Travel(i32),
    /// Yeni geçmiş girdisi (ya da `replace`: şimdikini değiştir)
    Push {
        url: Url,
        state: String,
        replace: bool,
    },
    Open(Url),
    Title(String),
    /// Form gönderme (form, düğme)
    Submit(NodeId, Option<NodeId>),
    Focus(Option<NodeId>),
    /// Metin alanındaki seçim
    Select(NodeId, usize, usize),
    /// Resim yüklensin; sonucu [`Script::arrived`] ile bildirilir
    Picture(String),
    /// Öğeyi görünür yap
    Reveal(NodeId),
    Copy(String),
    Notice(String),
    /// Yeni yazı tipi tanıtıldı: yazılar yeniden ölçülecek
    Fonts,
    Wire(u64, Wire),
    Work(u64, Work),
    /// Worker'dan sahibine
    Reply(WorkEvent),
    /// Başka pencereye ileti; `target`: beklenen köken ya da "*"
    Post {
        to: u64,
        target: String,
        bytes: Vec<u8>,
    },
    /// Başka pencereyi gezindirme
    Steer(u64, Url),
    Broadcast(String, Vec<u8>),
}

/// `localStorage` / `sessionStorage`
#[derive(Default)]
pub struct Area {
    pub map: BTreeMap<String, String>,
    pub dirty: bool,
}

pub struct Setup {
    pub url: Url,
    pub base: Url,
    pub referrer: String,
    pub agent: String,
    pub charset: String,
    pub local: Rc<RefCell<Area>>,
    pub session: Rc<RefCell<Area>>,
    /// `history.state` (JSON)
    pub state: String,
    pub history: usize,
    pub place: Place,
}

pub struct St {
    pub view: Option<Box<dyn View>>,
    wrappers: Vec<u32>,
    protos: BTreeMap<String, Obj>,
    /// SVG ad alanında yaratılanlar
    foreign: BTreeSet<NodeId>,
    /// `document` dışındaki belgeler
    docs: BTreeSet<NodeId>,
    lists: Vec<(NodeId, Query)>,
    cache: ((u32, u32, u64), Vec<NodeId>),
    ids: (u64, BTreeMap<String, NodeId>),
    selectors: BTreeMap<String, Rc<Vec<Selector>>>,
    version: u64,
    laid: u64,
    /// Bu girişte yerleşime giden süre
    spent: f64,
    /// Ağaç değişti: sayfa yeniden yerleştirilmeli
    pub changed: bool,
    /// Alan değerleri betikten değişti
    pub fields: bool,
    /// Son ayıklamadan beri yaratılan düğümler
    made: usize,
    pub out: Vec<Command>,
    pub setup: Setup,
    timers: BTreeMap<(u64, u64), Option<u64>>,
    next: u64,
    /// `requestAnimationFrame` bekliyor
    pub wants_frame: bool,
    current: Option<NodeId>,
    /// Dinleyicisi olan olay türleri
    heard: BTreeMap<String, u32>,
    /// Betiklerin yazdıkları (konsol sayfası için)
    pub log: Vec<(char, String)>,
    pub focus: Option<NodeId>,
    /// Kullanıcı hareketi sürüyor: pencere açılabilir
    gesture: bool,
    /// `document.write` ile gelenler buraya eklenir
    write_at: Option<NodeId>,
    phase: u8,
    scripts: yukle::Scripts,
    clock: Rc<dyn Clock>,
    deadline: Rc<Cell<f64>>,
    /// Odaktaki metin alanının seçimi (UTF-16)
    pub caret: Option<(NodeId, usize, usize)>,
    contexts: BTreeMap<NodeId, yuzey::Drawing>,
    tiles: Vec<Rc<Image>>,
    /// Üzerine çizilen `<canvas>`lar
    pub painted: BTreeSet<NodeId>,
    /// Çıkışta: ağaç son yerleşimden sonra değişti
    pub stale: bool,
}

pub struct State(pub RefCell<St>, RefCell<Option<Vec<(NodeId, Obj)>>>);

struct Machine {
    clock: Rc<dyn Clock>,
    deadline: Rc<Cell<f64>>,
    stop: Option<Arc<AtomicBool>>,
}

impl Host for Machine {
    fn now(&self) -> f64 {
        self.clock.now()
    }
    fn offset(&self, utc: f64) -> f64 {
        self.clock.offset(utc)
    }
    fn random(&self) -> f64 {
        self.clock.random()
    }
    fn locale(&self) -> &str {
        self.clock.locale()
    }
    fn interrupted(&self) -> bool {
        match &self.stop {
            // Worker'ın süresi yoktur, sahibi durdurur
            Some(s) => s.load(Ordering::Relaxed),
            None => self.clock.uptime() > self.deadline.get(),
        }
    }
}

pub struct Script {
    vm: Vm,
    st: Rc<State>,
    machine: Rc<Machine>,
    /// `dom.js`in döndürdüğü, Rust'tan çağrılan işlevler
    hooks: Obj,
    /// Durdurulan uzun koşular
    kills: u32,
    pub dead: bool,
}

/// Betiklere iletilen kullanıcı olayı
#[derive(Default, Clone, Debug)]
pub struct Input {
    pub x: f32,
    pub y: f32,
    pub button: i32,
    pub buttons: u32,
    /// 1 Shift, 2 Ctrl, 4 Alt, 8 Meta
    pub mods: u32,
    pub detail: f64,
    pub key: String,
    pub code: String,
    pub key_code: u32,
    pub repeat: bool,
    pub delta: (f32, f32),
    /// `input` olayında eklenen metin ve tür
    pub data: Option<String>,
    pub input_type: &'static str,
    pub related: Option<NodeId>,
}

fn mark(m: &mut Marker, any: &dyn Any) {
    let Some(s) = any.downcast_ref::<State>() else { return };
    let mut list = s.1.borrow_mut();
    let st = s.0.borrow();
    let Some(view) = &st.view else {
        // Belge ödünçte değilken hiçbir düğüm nesnesi ölmez
        return st.wrappers.iter().filter(|w| **w != 0).for_each(|w| m.obj(Obj(*w - 1)));
    };
    let t = view.tree();
    if list.is_none() {
        st.protos.values().for_each(|p| m.obj(*p));
        let mut v = Vec::new();
        for (n, w) in st.wrappers.iter().enumerate().filter(|x| *x.1 != 0) {
            let root = t.root(n);
            if root == DOCUMENT { m.obj(Obj(w - 1)) } else { v.push((root, Obj(w - 1))) }
        }
        v.sort_unstable_by_key(|x| x.0);
        *list = Some(v);
    }
    // Ağacın bir nesnesi yaşıyorsa hepsi yaşar
    let Some(v) = list.as_mut() else { return };
    let mut keep = Vec::new();
    for group in v.chunk_by(|a, b| a.0 == b.0) {
        if group.iter().any(|x| m.is_marked(x.1)) {
            group.iter().for_each(|x| m.obj(x.1));
        } else {
            keep.extend_from_slice(group);
        }
    }
    *v = keep;
}

fn sweep(h: &js::Heap, any: &dyn Any) {
    let Some(s) = any.downcast_ref::<State>() else { return };
    *s.1.borrow_mut() = None;
    s.0.borrow_mut().wrappers.iter_mut().filter(|w| **w != 0 && !h.is_live(Obj(**w - 1))).for_each(|w| *w = 0);
}

impl Script {
    /// Belgenin betik dünyasını kurar; hiçbir sayfa betiği çalışmaz.
    pub fn new(clock: Rc<dyn Clock>, setup: Setup, view: Box<dyn View>) -> (Script, Box<dyn View>) {
        let deadline = Rc::new(Cell::new(f64::MAX));
        let machine = Rc::new(Machine { clock: clock.clone(), deadline: deadline.clone(), stop: setup.place.stop.clone() });
        let mut vm = Vm::new(machine.clone());
        vm.limit = HEAP_MAX;
        let st = St {
            view: Some(view),
            wrappers: Vec::new(),
            protos: BTreeMap::new(),
            foreign: BTreeSet::new(),
            docs: BTreeSet::new(),
            lists: Vec::new(),
            cache: ((0, 0, u64::MAX), Vec::new()),
            ids: (0, BTreeMap::new()),
            selectors: BTreeMap::new(),
            version: 1,
            laid: 0,
            spent: 0.0,
            changed: false,
            fields: false,
            made: 0,
            out: Vec::new(),
            setup,
            timers: BTreeMap::new(),
            next: 1,
            wants_frame: false,
            current: None,
            heard: BTreeMap::new(),
            log: Vec::new(),
            focus: None,
            gesture: false,
            write_at: None,
            phase: 0,
            scripts: Default::default(),
            clock,
            deadline,
            caret: None,
            stale: false,
            contexts: BTreeMap::new(),
            tiles: Vec::new(),
            painted: BTreeSet::new(),
        };
        let st = Rc::new(State(RefCell::new(st), RefCell::new(None)));
        vm.user = Some(st.clone());
        vm.host_gc = Some((mark, sweep));
        vm.exotic = Some((dugum::exotic_get, dugum::exotic_len));
        let natives = vm.plain();
        dugum::install(&mut vm, natives);
        gorunum::install(&mut vm, natives);
        mesaj::install(&mut vm, natives);
        bag::install(&mut vm, natives);
        yukle::install(&mut vm, natives);
        yuzey::install(&mut vm, natives);
        install(&mut vm, natives);
        let g = vm.global;
        let hooks = vm.compile("dom.js", include_str!("dom.js"), true);
        let hooks = hooks.and_then(|f| vm.call_top(&f.into(), g.into(), &[])).and_then(|f| vm.call_top(&f, Value::Undefined, &[natives.into()]));
        let hooks = match hooks {
            Ok(Value::Obj(o)) => o,
            Ok(_) => Obj(0),
            Err(e) => {
                let m = vm.describe_error(&e);
                st.0.borrow_mut().log.push(('!', format!("dom.js: {m}")));
                Obj(0)
            }
        };
        vm.root(hooks.into());
        let mut s = Script { vm, st, machine, hooks, kills: 0, dead: false };
        s.vm.run_jobs();
        let view = s.st.0.borrow_mut().view.take().expect("sayfa");
        s.dead = s.hooks.0 == 0;
        (s, view)
    }

    /// Belgeyi betiklere verip `f`yi çalıştırır. `stale`: yerleşim eskimiş.
    pub fn enter<R>(&mut self, view: Box<dyn View>, stale: bool, f: impl FnOnce(&mut Script) -> R) -> (Box<dyn View>, R) {
        {
            let mut st = self.st.0.borrow_mut();
            st.view = Some(view);
            st.spent = 0.0;
            // Tarayıcı da ağacı ve alanları değiştirmiş olabilir
            st.version += 1;
            st.laid = if stale { 0 } else { st.version };
            st.changed = false;
            st.fields = false;
        }
        self.machine.deadline.set(self.machine.clock.uptime() + RUN_MS);
        let r = f(self);
        self.vm.gc_if_needed();
        {
            let mut st = self.st.0.borrow_mut();
            st.stale = st.laid != st.version;
        }
        self.free_nodes();
        let view = self.st.0.borrow_mut().view.take().expect("sayfa");
        (view, r)
    }

    pub fn state(&self) -> core::cell::RefMut<'_, St> {
        self.st.0.borrow_mut()
    }

    /// Bağlantısı kalmayan ağaçların belleği
    fn free_nodes(&mut self) {
        if dugum::with(&self.vm, |s| s.made < FREE_AFTER.max(s.tree().nodes.len() / 2)) {
            return;
        }
        self.vm.gc();
        let mut st = self.st.0.borrow_mut();
        let st = &mut *st;
        st.made = 0;
        let Some(view) = &mut st.view else { return };
        let t = view.tree_mut();
        let mut alive = BTreeSet::new();
        for (n, _) in st.wrappers.iter().enumerate().filter(|x| *x.1 != 0) {
            alive.insert(t.root(n));
        }
        for n in st.lists.iter().map(|l| l.0).chain(st.write_at).chain(st.scripts.nodes()) {
            if t.nodes.get(n).is_some() {
                alive.insert(t.root(n));
            }
        }
        let gone = t.free(&|n| alive.contains(&n));
        for n in &gone {
            st.contexts.remove(n);
            st.foreign.remove(n);
            st.docs.remove(n);
        }
        view.forget(&gone);
        st.version += 1;
    }

    /// `dom.js`teki işlevi çağırır; hatası sayfaya bildirilir.
    fn hook(&mut self, name: &str, args: &[Value]) -> Value {
        if self.dead {
            return Value::Undefined;
        }
        let r = self.vm.get_name(self.hooks, name).and_then(|f| self.vm.call_top(&f, Value::Undefined, args));
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                self.fail(e);
                Value::Undefined
            }
        };
        self.settle();
        v
    }

    /// Bekleyen sözler, modül istekleri ve yakalanmamış retler
    fn settle(&mut self) {
        for _ in 0..1000 {
            if self.killed() {
                return;
            }
            self.vm.run_jobs();
            self.take_imports();
            let lost = core::mem::take(&mut self.vm.rejected);
            for p in lost {
                if !self.vm.promise(p).handled {
                    let v = self.vm.promise(p).value.clone();
                    let f = self.vm.get_name(self.hooks, "rejected");
                    let _ = f.and_then(|f| self.vm.call_top(&f, Value::Undefined, &[v, p.into()]));
                }
            }
            if self.vm.jobs.is_empty() && self.vm.imports.is_empty() {
                return;
            }
        }
    }

    /// Süresi dolan koşu: birkaçından sonra sayfanın betikleri kapatılır.
    fn killed(&mut self) -> bool {
        if !self.vm.killed {
            return false;
        }
        self.vm.killed = false;
        self.vm.jobs.clear();
        self.kills += 1;
        let mut st = self.st.0.borrow_mut();
        if self.machine.stop.is_some() {
            self.dead = true;
            return true;
        }
        st.log.push(('!', larp::dil!("Betik çok uzun sürdüğü için durduruldu", "The script was stopped because it took too long").to_string()));
        if self.kills >= 3 {
            self.dead = true;
            st.timers.clear();
            st.wants_frame = false;
        }
        st.out.push(Command::Notice(larp::dil!("Sayfadaki bir betik çok uzun sürdüğü için durduruldu", "A script on the page was stopped because it took too long").to_string()));
        self.machine.deadline.set(self.machine.clock.uptime() + RUN_MS / 4.0);
        true
    }

    /// Yakalanmamış hata: `window.onerror` ve konsol
    fn fail(&mut self, e: Value) {
        if self.killed() {
            return;
        }
        let i = self.vm.root(e.clone());
        let r = self.vm.get_name(self.hooks, "failed").and_then(|f| self.vm.call_top(&f, Value::Undefined, &[e]));
        self.vm.unroot(i);
        if r.is_err() {
            self.vm.killed = false;
        }
    }

    // ───────────────────────────── Olaylar ─────────────────────────────

    /// Kullanıcı olayını dağıtır. `false`: sayfa öntanımlı davranışı istemedi.
    pub fn event(&mut self, ty: &str, n: Option<NodeId>, i: &Input) -> bool {
        if !self.listens(ty) {
            return true;
        }
        let t = match n {
            Some(n) if n != NONE => dugum::wrap(&mut self.vm, n),
            _ => Value::Null,
        };
        let related = dugum::wrap_opt(&mut self.vm, i.related);
        let num = |v: f32| Value::Num(v as f64);
        let args = [
            Value::str(ty),
            t,
            num(i.x),
            num(i.y),
            Value::Num(i.button as f64),
            Value::Num(i.buttons as f64),
            Value::Num(i.mods as f64),
            Value::Num(i.detail),
            Value::str(&i.key),
            Value::str(&i.code),
            Value::Num(i.key_code as f64),
            i.repeat.into(),
            num(i.delta.0),
            num(i.delta.1),
            i.data.as_deref().map_or(Value::Null, Value::str),
            Value::str(i.input_type),
            related,
        ];
        let gesture = matches!(ty, "click" | "keydown" | "keyup" | "mousedown" | "mouseup" | "submit" | "change" | "dblclick");
        self.state().gesture = gesture;
        let r = self.hook("event", &args);
        self.state().gesture = false;
        !matches!(r, Value::Bool(false))
    }

    /// Bu türü dinleyen var mı (`on…` öznitelikleri de sayılır)
    pub fn listens(&self, ty: &str) -> bool {
        !self.dead && (matches!(ty, "click" | "submit" | "input" | "change" | "keydown" | "focus" | "blur" | "reset") || self.st.0.borrow().heard.contains_key(ty))
    }

    /// Farenin üstünde olduğu öğe değişti.
    pub fn pointer_moved(&mut self, from: Option<NodeId>, to: Option<NodeId>, i: &Input) {
        if from != to && ["mouseover", "mouseout", "mouseenter", "mouseleave", "pointerover", "pointerout", "pointerenter", "pointerleave"].iter().any(|t| self.listens(t)) {
            let (a, b) = (dugum::wrap_opt(&mut self.vm, from), dugum::wrap_opt(&mut self.vm, to));
            self.hook("over", &[a, b, Value::Num(i.x as f64), Value::Num(i.y as f64), Value::Num(i.buttons as f64), Value::Num(i.mods as f64)]);
        }
    }

    /// Odak tarayıcıda değişti: `blur`, `focus` ve ötekiler
    pub fn focused(&mut self, to: Option<NodeId>) {
        let from = core::mem::replace(&mut self.state().focus, to);
        if from != to {
            let (a, b) = (dugum::wrap_opt(&mut self.vm, from), dugum::wrap_opt(&mut self.vm, to));
            self.hook("focused", &[a, b]);
        }
    }

    pub fn popped(&mut self, url: Url, state: String, hash_only: bool) {
        let old = {
            let mut st = self.state();
            st.setup.state = state;
            core::mem::replace(&mut st.setup.url, url).to_string()
        };
        self.hook("popped", &[Value::str(&old), hash_only.into()]);
    }

    /// Resim ya da stil dosyası geldi.
    pub fn arrived(&mut self, url: &str, ok: bool, sheet: bool) {
        self.hook("arrived", &[Value::str(url), ok.into(), sheet.into()]);
    }

    /// Sıradaki zamanlayıcıya kalan süre
    pub fn next_timer(&self) -> Option<u64> {
        let now = self.machine.clock.uptime() as u64;
        self.st.0.borrow().timers.keys().next().map(|k| k.0.saturating_sub(now))
    }

    /// Süresi gelen zamanlayıcılar
    pub fn run_timers(&mut self) {
        let start = self.machine.clock.uptime();
        loop {
            let now = self.machine.clock.uptime();
            let id = {
                let mut st = self.state();
                let Some((&k, &every)) = st.timers.iter().next() else { return };
                // Bu girişte kurulanlar sonrakine kalır; uzun koşular pencereyi bekletmez
                if k.0 as f64 > start || now - start > 50.0 {
                    return;
                }
                st.timers.remove(&k);
                if let Some(e) = every {
                    st.timers.insert((now as u64 + e.max(4), k.1), every);
                }
                k.1
            };
            self.hook("timer", &[Value::Num(id as f64)]);
            if self.dead {
                return;
            }
        }
    }

    /// Yeni kare: `requestAnimationFrame` ve gözlemciler
    pub fn frame(&mut self) {
        self.state().wants_frame = false;
        self.hook("frame", &[]);
    }

    /// Geçiş ve animasyonların başlangıç ve bitişleri
    pub fn moved(&mut self, told: &[Told]) {
        for t in told {
            if self.dead || t.id == 0 && !self.listens(t.kind) {
                continue;
            }
            let n = dugum::wrap(&mut self.vm, t.key.0);
            let part = ["", "::before", "::after"][t.key.1 as usize];
            self.hook("moved", &[Value::str(t.kind), n, Value::str(&t.name), Value::Num(t.elapsed as f64), Value::str(part), Value::Num(t.id as f64)]);
        }
    }

    pub fn scrolled(&mut self, n: Option<NodeId>) {
        if self.listens("scroll") || self.state().heard.contains_key("#observe") {
            let v = dugum::wrap_opt(&mut self.vm, n);
            self.hook("scrolled", &[v]);
        }
    }

    pub fn resized(&mut self) {
        self.hook("resized", &[]);
    }

    /// Sayfadan ayrılınıyor
    pub fn unload(&mut self) {
        self.hook("unload", &[]);
    }


    /// Sınama ve konsol için: ifadenin metni
    pub fn eval(&mut self, code: &str) -> String {
        let r = self.vm.eval("konsol", code);
        let s = match r {
            Ok(v) => {
                let f = self.vm.get_name(self.hooks, "show");
                f.and_then(|f| self.vm.call_top(&f, Value::Undefined, &[v])).and_then(|v| self.vm.to_str(&v)).map(|s| s.to_string()).unwrap_or_default()
            }
            Err(e) => self.vm.describe_error(&e),
        };
        self.settle();
        s
    }
}

/// Ortam işlevleri: zaman, depo, çerez, gezinme
fn install(vm: &mut Vm, o: Obj) {
    use dugum::{arg, node, with};
    vm.method(o, "log", 2, |vm, a| {
        let (k, t) = (arg(vm, a, 0)?, arg(vm, a, 1)?);
        with(vm, |s| {
            if s.log.len() >= 1000 {
                s.log.drain(..200);
            }
            s.log.push((k.chars().next().unwrap_or(' '), t.chars().take(4000).collect()));
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "describe", 1, |vm, a| {
        let v = a.get(0);
        let s = vm.describe_error(&v);
        Ok(Value::str(&s))
    });
    // (ms, yinele) → numara
    vm.method(o, "timer", 2, |vm, a| {
        let ms = vm.to_num(&a.get(0))?;
        let ms = if ms.is_nan() { 0.0 } else { ms.clamp(0.0, 2_147_483_647.0) } as u64;
        let again = a.get(1).truthy();
        let now = uptime(vm);
        Ok(Value::Num(with(vm, |s| {
            let id = s.next;
            s.next += 1;
            s.timers.insert((now as u64 + ms, id), again.then_some(ms));
            id as f64
        })))
    });
    vm.method(o, "untimer", 1, |vm, a| {
        let id = vm.to_num(&a.get(0))? as u64;
        with(vm, |s| s.timers.retain(|k, _| k.1 != id));
        Ok(Value::Undefined)
    });
    vm.method(o, "wantFrame", 0, |vm, _| {
        with(vm, |s| s.wants_frame = true);
        Ok(Value::Undefined)
    });
    // Dinleyici sayısı: olaylar boşuna dağıtılmasın
    vm.method(o, "listen", 2, |vm, a| {
        let (t, by) = (arg(vm, a, 0)?, vm.to_num(&a.get(1))? as i32);
        with(vm, |s| {
            let n = s.heard.get(&t).copied().unwrap_or(0) as i32 + by;
            if n <= 0 {
                s.heard.remove(&t);
            } else {
                s.heard.insert(t, n as u32);
            }
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "gesture", 0, |vm, _| Ok(with(vm, |s| s.gesture).into()));
    vm.method(o, "current", 0, |vm, _| {
        let n = with(vm, |s| s.current);
        Ok(dugum::wrap_opt(vm, n))
    });
    vm.method(o, "phase", 0, |vm, _| Ok((with(vm, |s| if s.phase == 0 && s.scripts.read() { 1 } else { s.phase }) as usize).into()));
    vm.method(o, "info", 1, |vm, a| {
        let k = arg(vm, a, 0)?;
        Ok(with(vm, |s| match k.as_str() {
            "url" => Value::str(&s.setup.url.to_string()),
            "base" => Value::str(&s.base().to_string()),
            "referrer" => Value::str(&s.setup.referrer),
            "agent" => Value::str(&s.setup.agent),
            "charset" => Value::str(&s.setup.charset),
            "state" => Value::str(&s.setup.state),
            "history" => s.setup.history.into(),
            "origin" => Value::str(&s.origin()),
            "name" => Value::str(&s.setup.place.name),
            "uid" => Value::Num(s.setup.place.window as f64),
            "worker" => s.setup.place.stop.is_some().into(),
            _ => Value::Undefined,
        }))
    });
    // Adresi böler: [href, protocol, host, hostname, port, pathname, search, hash, origin]
    vm.method(o, "url", 2, |vm, a| {
        let t = arg(vm, a, 0)?;
        let b = a.get(1);
        let u = if b.is_undefined() {
            Url::parse(&t)
        } else if b.is_nullish() {
            with(vm, |s| s.base().join(&t))
        } else {
            let b = dugum::text(vm, &b)?;
            Url::parse(&b).and_then(|b| b.join(&t))
        };
        let Some(u) = u else { return Ok(Value::Null) };
        let opt = |c: &str, v: &Option<String>| v.as_ref().filter(|v| !v.is_empty()).map_or(String::new(), |v| format!("{c}{v}"));
        let v = [
            u.to_string(),
            format!("{}:", u.scheme),
            u.authority(),
            u.host.clone(),
            u.port.map_or(String::new(), |p| p.to_string()),
            u.path.clone(),
            opt("?", &u.query),
            opt("#", &u.fragment),
            origin(&u),
        ];
        let v = v.iter().map(|s| Value::str(s)).collect();
        Ok(vm.array(v).into())
    });
    vm.method(o, "cookie", 0, |vm, _| Ok(Value::str(&with(vm, |s| s.view.as_ref().map(|v| v.cookie()).unwrap_or_default()))));
    vm.method(o, "setCookie", 1, |vm, a| {
        let t = arg(vm, a, 0)?;
        with(vm, |s| s.view.as_mut().expect("sayfa").set_cookie(&t));
        Ok(Value::Undefined)
    });
    // (yerel mi, işlem, ad, değer): 0 oku, 1 yaz, 2 sil, 3 boşalt, 4 adlar
    vm.method(o, "store", 4, |vm, a| {
        let (local, op) = (a.get(0).truthy(), vm.to_num(&a.get(1))? as u32);
        let (k, v) = (arg(vm, a, 2)?, arg(vm, a, 3)?);
        let area = with(vm, |s| if local { s.setup.local.clone() } else { s.setup.session.clone() });
        let mut area = area.borrow_mut();
        Ok(match op {
            0 => area.map.get(&k).map_or(Value::Null, |v| Value::str(v)),
            1 => {
                let used: usize = area.map.iter().filter(|x| *x.0 != k).map(|(a, b)| a.len() + b.len()).sum();
                if used + k.len() + v.len() > AREA_MAX {
                    return Ok(false.into());
                }
                area.map.insert(k, v);
                area.dirty = true;
                true.into()
            }
            2 | 3 => {
                if op == 2 {
                    drop(area.map.remove(&k))
                } else {
                    area.map.clear()
                }
                area.dirty = true;
                Value::Undefined
            }
            _ => {
                let v = area.map.keys().map(|k| Value::str(k)).collect();
                vm.array(v).into()
            }
        })
    });
    vm.method(o, "dialog", 3, |vm, a| {
        let k = vm.to_num(&a.get(0))? as u32;
        let (t, d) = (arg(vm, a, 1)?, arg(vm, a, 2)?);
        let r = with(vm, |s| {
            let start = s.clock.uptime();
            let r = s.view.as_mut().expect("sayfa").dialog(k, &t, &d);
            s.deadline.set(s.deadline.get() + s.clock.uptime() - start);
            r
        });
        // Kullanıcının düşündüğü süre betiğin süresinden sayılmaz
        Ok(r.map_or(Value::Null, |r| Value::str(&r)))
    });
    // Tarayıcıya komut
    vm.method(o, "ask", 4, |vm, a| {
        let k = arg(vm, a, 0)?;
        let t = arg(vm, a, 1)?;
        let c = match k.as_str() {
            "navigate" | "open" | "push" => {
                let Some(url) = with(vm, |s| s.base().join(&t)) else { return Ok(false.into()) };
                let flag = a.get(2).truthy();
                match k.as_str() {
                    "navigate" => Command::Navigate { url, replace: flag },
                    "open" => Command::Open(url),
                    _ => {
                        let state = arg(vm, a, 3)?;
                        with(vm, |s| {
                            if !s.at_home(&url) {
                                return None;
                            }
                            // Taban adres `<base>` yoksa belgeninkidir
                            if s.setup.base == s.setup.url {
                                s.setup.base = url.clone();
                            }
                            s.setup.url = url.clone();
                            s.setup.state = state.clone();
                            s.setup.history += !flag as usize;
                            Some(())
                        });
                        if with(vm, |s| s.setup.url != url) {
                            return Ok(false.into());
                        }
                        Command::Push { url, state, replace: flag }
                    }
                }
            }
            "reload" => Command::Reload,
            "travel" => Command::Travel(vm.to_num(&a.get(1))? as i32),
            "title" => Command::Title(t),
            "picture" => Command::Picture(t),
            "copy" => Command::Copy(t),
            "notice" => Command::Notice(t),
            "submit" | "focus" | "select" | "reveal" => {
                let (n, b) = (a.get(1), a.get(2));
                if n.is_nullish() {
                    with(vm, |s| s.focus = None);
                    Command::Focus(None)
                } else {
                    let n = node(vm, &n)?;
                    match k.as_str() {
                        "submit" => Command::Submit(n, dugum::as_node(vm, &b)),
                        "focus" => {
                            with(vm, |s| s.focus = Some(n));
                            Command::Focus(Some(n))
                        }
                        "reveal" => Command::Reveal(n),
                        _ => {
                            let (from, to) = (vm.to_num(&b)? as usize, vm.to_num(&a.get(3))? as usize);
                            with(vm, |s| s.caret = Some((n, from, to)));
                            Command::Select(n, from, to)
                        }
                    }
                }
            }
            _ => return Ok(false.into()),
        };
        with(vm, |s| s.out.push(c));
        Ok(true.into())
    });
    vm.method(o, "caret", 1, |vm, a| {
        let n = node(vm, &a.get(0))?;
        match with(vm, |s| s.caret.filter(|c| c.0 == n)) {
            Some((_, from, to)) => Ok(vm.array(alloc::vec![from.into(), to.into()]).into()),
            None => Ok(Value::Undefined),
        }
    });
    // Alan denetiminin kullanıcıya görünen iletileri
    vm.method(o, "say", 1, |vm, a| {
        let k = vm.to_num(&a.get(0))? as u32;
        Ok(Value::str(match k {
            0 => larp::dil!("Lütfen bu alanı doldurun", "Please fill out this field"),
            1 => larp::dil!("Lütfen istenen biçimde yazın", "Please match the requested format"),
            _ => larp::dil!("Lütfen geçerli bir değer yazın", "Please enter a valid value"),
        }))
    });
    vm.method(o, "focused", 0, |vm, _| {
        let n = with(vm, |s| s.focus.filter(|&n| s.tree().connected(n)));
        Ok(dugum::wrap_opt(vm, n))
    });
    vm.method(o, "uptime", 0, |vm, _| Ok(Value::Num(uptime(vm))));
    // Yapıştırma ve eski kodlama işlevleri
    vm.method(o, "utf8", 1, |vm, a| {
        let t = arg(vm, a, 0)?;
        Ok(bytes(vm, t.into_bytes()))
    });
    vm.method(o, "decode", 3, |vm, a| {
        let v = a.get(0);
        let label = arg(vm, a, 1)?;
        let b = vm.bytes_of(&v).unwrap_or_default();
        if !matches!(label.trim().to_ascii_lowercase().as_str(), "utf-8" | "utf8" | "unicode-1-1-utf-8") {
            if larp::web::charset::by_label(label.trim()).is_none() {
                return Ok(Value::Null);
            }
            return Ok(Value::str(&larp::web::charset::decode(&b, Some(label.trim()), false)));
        }
        // Önbellek: yarım kalan karakter için geçerli önek
        if a.get(2).truthy() && core::str::from_utf8(&b).is_err() {
            return Ok(Value::Undefined);
        }
        Ok(Value::str(&String::from_utf8_lossy(&b)))
    });
    vm.method(o, "random", 1, |vm, a| {
        let n = (vm.to_num(&a.get(0))? as usize).min(65536);
        let v = (0..n).map(|_| (vm.host.random() * 256.0) as u8).collect();
        Ok(bytes(vm, v))
    });
}

pub fn uptime(vm: &Vm) -> f64 {
    dugum::with(vm, |s| s.clock.uptime())
}

/// Baytlardan `ArrayBuffer`
pub fn bytes(vm: &mut Vm, v: Vec<u8>) -> Value {
    vm.buffer(v).into()
}

pub fn origin(u: &Url) -> String {
    if u.is_http() { format!("{}://{}", u.scheme, u.authority()) } else { "null".to_string() }
}

impl St {
    /// Göreli adreslerin tabanı
    pub fn base(&self) -> Url {
        if self.setup.place.stop.is_some() {
            return self.setup.base.clone();
        }
        match self.view.as_ref().and_then(|v| v.tree().base_href().map(String::from)) {
            Some(h) => self.setup.url.join(&h).filter(|b| b.is_http()).unwrap_or_else(|| self.setup.url.clone()),
            None => self.setup.url.clone(),
        }
    }
}
