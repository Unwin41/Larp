//! Betiklerin yüklenme sırası, modüller ve `fetch` istekleri.
//!
//! Sayfa önce bütünüyle ayrıştırılır. Sıradan betikler belge sırasıyla,
//! ardından `defer` ve modüller, sonra `DOMContentLoaded`; `async` olanlar
//! gelince. Resimler ve betikler bitince `load` olayı gönderilir.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use js::{JsStr, Obj, Value, Vm};
use larp::web::charset;
use larp::web::html::{BODY, DOCUMENT, Document, Kind, NodeId};
use larp::web::url::Url;

use super::dugum::{arg, node, with, wrap};
use super::{Command, Script, St, origin};

const MAX_MODULES: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Script,
    /// `fetch` / `XMLHttpRequest`
    Data,
}

/// Ağ isteği
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub url: Url,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub cookies: bool,
    pub wanted: Wanted,
}

impl Ask {
    /// Betik dosyası isteği
    pub fn script(url: Url) -> Ask {
        Ask { url, method: "GET".to_string(), headers: Vec::new(), body: None, cookies: true, wanted: Wanted::Script }
    }
}

pub struct Answer {
    pub status: u16,
    pub reason: String,
    /// Yönlendirmelerden sonraki adres
    pub url: Url,
    /// Adlar küçük harfli
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    fn header(&self, n: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0 == n).map(|h| h.1.as_str())
    }

    fn text(&self) -> String {
        charset::decode(&self.body, self.header("content-type").and_then(charset::from_content_type).or(Some("utf-8")), false)
    }
}

enum Slot {
    Wait(u64),
    /// (ad, metin)
    Text(String, String),
    Module(String),
    Failed,
}

struct Item {
    node: NodeId,
    slot: Slot,
}

#[derive(Clone, Copy)]
enum Mod {
    Wait,
    Ready(usize),
    /// Hatanın kök numarası
    Failed(usize),
}

enum Pending {
    Script,
    Module(String),
    /// (istek, çapraz köken, ön yoklama, `no-cors`)
    Data {
        ask: Ask,
        cross: bool,
        preflight: bool,
        opaque: bool,
    },
}

#[derive(Default)]
pub struct Scripts {
    queue: VecDeque<Item>,
    loose: Vec<Item>,
    /// Çalışmış ya da sıraya girmiş öğeler
    seen: BTreeSet<NodeId>,
    modules: BTreeMap<String, Mod>,
    map: Vec<(String, String)>,
    pending: BTreeMap<u64, Pending>,
    imports: Vec<(String, usize)>,
    inline: usize,
    /// Ayrıştırmayı durduran, henüz bitmemiş betikler
    early: BTreeSet<NodeId>,
    /// Ayrıştırıcının betikleri sıraya girdi
    begun: bool,
}

impl Scripts {
    pub fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.queue.iter().chain(&self.loose).map(|i| i.node)
    }

    /// Belge okundu; yalnızca ertelenen betikler bekliyor
    pub fn read(&self) -> bool {
        self.begun && self.early.is_empty()
    }

    fn busy(&self) -> bool {
        !self.queue.is_empty() || !self.loose.is_empty()
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Type {
    Classic,
    Module,
    Map,
    Data,
}

fn type_of(t: &Document, n: NodeId) -> Type {
    let ty = t.attr(n, "type").unwrap_or("").trim().to_ascii_lowercase();
    match ty.as_str() {
        "module" => Type::Module,
        "importmap" => Type::Map,
        _ if t.attr(n, "nomodule").is_some() => Type::Data,
        "" | "text/javascript" | "application/javascript" | "text/ecmascript" | "application/ecmascript" | "application/x-javascript" | "text/jscript" | "text/x-javascript" => {
            Type::Classic
        }
        _ => Type::Data,
    }
}

fn script_text(t: &Document, n: NodeId) -> String {
    t.children(n).iter().map(|&c| if let Kind::Text(x) = &t.nodes[c].kind { x.as_str() } else { "" }).collect()
}

/// Sayfada çalışacak bir şey var mı (yoksa motor hiç kurulmaz)
pub fn needed(t: &Document) -> bool {
    t.descendants(DOCUMENT).any(|n| {
        t.tag(n) == "script" && type_of(t, n) != Type::Data
            || t.attrs(n).iter().any(|(k, v)| k.starts_with("on") && k.len() > 3 || k == "href" && v.trim_start().get(..11).is_some_and(|s| s.eq_ignore_ascii_case("javascript:")))
    })
}

impl St {
    fn ask(&mut self, p: Pending, ask: Ask) -> u64 {
        let id = self.next;
        self.next += 1;
        self.scripts.pending.insert(id, p);
        self.out.push(Command::Fetch(id, ask));
        id
    }

    fn ask_script(&mut self, p: Pending, url: Url) -> u64 {
        let ask = Ask { url, method: "GET".into(), headers: Vec::new(), body: None, cookies: true, wanted: Wanted::Script };
        self.ask(p, ask)
    }

    /// Belirtecin adresi: içe aktarma haritası, göreli ya da mutlak adres
    fn specifier(&self, from: &str, name: &str) -> Option<String> {
        let relative = name.starts_with("./") || name.starts_with("../") || name.starts_with('/');
        let whole = if relative { Url::parse(from).and_then(|f| f.join(name)).map(|u| u.to_string()) } else { Url::parse(name).map(|u| u.to_string()) };
        let key = whole.as_deref().unwrap_or(name);
        let mut best: Option<(usize, String)> = None;
        for (k, v) in &self.scripts.map {
            if k == key || k == name {
                return Some(v.clone());
            }
            if k.ends_with('/')
                && let Some(rest) = key.strip_prefix(k.as_str()).or_else(|| name.strip_prefix(k.as_str()))
                && best.as_ref().is_none_or(|b| k.len() > b.0)
            {
                best = Url::parse(v).and_then(|u| u.join(rest)).map(|u| (k.len(), u.to_string()));
            }
        }
        best.map(|b| b.1).or(whole)
    }

    /// Modül dosyasını (daha önce istenmediyse) ister.
    fn want_module(&mut self, url: &str) {
        if self.scripts.modules.contains_key(url) || self.scripts.modules.len() > MAX_MODULES {
            return;
        }
        let Some(u) = Url::parse(url) else { return };
        self.scripts.modules.insert(url.to_string(), Mod::Wait);
        self.ask_script(Pending::Module(url.to_string()), u);
    }

    /// Betik öğesini sıraya koyar. `ordered`: belge sırasını bekler.
    /// Hemen çalışacak satır içi betikte metnini döndürür.
    fn enqueue(&mut self, n: NodeId, parser: bool, ordered: bool) -> Option<(String, String)> {
        let t = self.view.as_ref()?.tree();
        let ty = type_of(t, n);
        let src = t.attr(n, "src").map(String::from);
        let is_async = t.attr(n, "async").is_some();
        let text = script_text(t, n);
        if ty == Type::Data || src.is_none() && text.trim().is_empty() || !self.scripts.seen.insert(n) {
            return None;
        }
        self.scripts.inline += 1;
        let name = format!("{}#{}", self.setup.url.without_fragment(), self.scripts.inline);
        let slot = match (ty, src) {
            (Type::Map, _) => return Some((String::new(), text)),
            (Type::Classic, None) if !parser => return Some((name, text)),
            (Type::Classic, None) => Slot::Text(name, text),
            (Type::Classic, Some(s)) => match self.base().join(&s).filter(|u| !s.trim().is_empty() && self.may_load(u)) {
                Some(u) => Slot::Wait(self.ask_script(Pending::Script, u)),
                None => Slot::Failed,
            },
            (_, None) => Slot::Module(format!("!{name}\n{text}")),
            (_, Some(s)) => match self.base().join(&s).filter(|u| self.may_load(u)) {
                Some(u) => {
                    self.want_module(&u.to_string());
                    Slot::Module(u.to_string())
                }
                None => Slot::Failed,
            },
        };
        let item = Item { node: n, slot };
        if is_async && matches!(item.slot, Slot::Wait(_) | Slot::Module(_)) || !parser && !ordered {
            self.scripts.loose.push(item)
        } else {
            self.scripts.queue.push_back(item)
        }
        None
    }

    /// Web sayfası yerel dosyalara erişemez.
    fn may_load(&self, u: &Url) -> bool {
        u.is_http() || u.scheme == "data" || u.scheme == "file" && self.setup.url.scheme == "file"
    }
}

/// `data:` adresleri ağa çıkmadan çözülür.
fn data_answer(u: &Url) -> Option<Answer> {
    let (ty, body) = larp::web::url::parse_data(&u.path)?;
    Some(Answer { status: 200, reason: "OK".into(), url: u.clone(), headers: Vec::from([("content-type".to_string(), ty)]), body })
}

enum Graph {
    Wait,
    Ready(usize),
    Failed(Value),
}

impl Script {
    /// Ayrıştırıcıdan gelen betikleri sıraya koyar, indirmeleri başlatır.
    pub fn begin(&mut self) {
        let mut st = self.state();
        if st.scripts.begun {
            return;
        }
        st.scripts.begun = true;
        let t = st.tree();
        let all: Vec<NodeId> = t.descendants(DOCUMENT).filter(|&n| t.tag(n) == "script").collect();
        let late = |n: NodeId| {
            let external = t.attr(n, "src").is_some();
            type_of(t, n) == Type::Module || external && t.attr(n, "defer").is_some() && t.attr(n, "async").is_none()
        };
        let (last, first): (Vec<NodeId>, Vec<NodeId>) = all.into_iter().partition(|&n| late(n));
        let mut maps = Vec::new();
        st.scripts.early = first.iter().copied().filter(|&n| st.tree().attr(n, "async").is_none()).collect();
        for n in first.into_iter().chain(last) {
            if let Some((_, m)) = st.enqueue(n, true, true) {
                maps.push(m);
            }
        }
        let t = st.tree();
        let on: Vec<String> = t.descendants(DOCUMENT).flat_map(|n| t.attrs(n)).filter(|x| x.0.starts_with("on")).map(|x| x.0[2..].to_string()).collect();
        for h in on {
            *st.heard.entry(h).or_default() += 1;
        }
        drop(st);
        for m in maps {
            self.import_map(&m);
        }
    }

    fn import_map(&mut self, text: &str) {
        let Ok(Value::Obj(o)) = js::builtins::json::parse(&mut self.vm, &JsStr::new(text)) else { return };
        let Ok(Value::Obj(m)) = self.vm.get_name(o, "imports") else { return };
        for k in self.vm.own_keys(m).unwrap_or_default() {
            let name = self.vm.key_text(k);
            let to = match self.vm.get(m, k) {
                Ok(Value::Str(s)) => s.to_string(),
                _ => continue,
            };
            let mut st = self.state();
            let base = st.base();
            let Some(to) = base.join(&to) else { continue };
            let name = if name.starts_with("./") || name.starts_with("../") || name.starts_with('/') { base.join(&name).map_or(name, |u| u.to_string()) } else { name };
            st.scripts.map.push((name, to.to_string()));
        }
    }

    /// Hazır betikleri sırayla çalıştırır. `hold`: stil dosyaları bekleniyor.
    /// `busy`: resim ya da stil indirmeleri sürüyor.
    pub fn pump(&mut self, hold: bool, busy: bool) {
        self.begin();
        while !self.dead {
            // Gelmiş `async` betikler sırayı beklemez
            let next = {
                let mut st = self.state();
                if hold && st.phase == 0 {
                    return;
                }
                let ready = |s: &St, i: &Item| match &i.slot {
                    Slot::Wait(_) => false,
                    Slot::Module(u) if !u.starts_with('!') => !matches!(s.scripts.modules.get(u), Some(Mod::Wait)),
                    _ => true,
                };
                if let Some(i) = st.scripts.loose.iter().position(|i| ready(&st, i)) {
                    Some(st.scripts.loose.remove(i))
                } else if st.scripts.queue.front().is_some_and(|i| ready(&st, i)) {
                    st.scripts.queue.pop_front()
                } else {
                    None
                }
            };
            {
                // Sıradaki betik ertelenmişse belge okunmuş sayılır
                let mut st = self.state();
                let s = &mut st.scripts;
                if !s.early.is_empty() && !s.queue.iter().chain(&next).any(|i| s.early.contains(&i.node)) {
                    s.early.clear();
                    drop(st);
                    self.hook("read", &[]);
                }
            }
            let Some(item) = next else { break };
            if let Some((item, front)) = self.run_item(item) {
                // Bağımlılıkları bekleyen modül
                let mut st = self.state();
                if front {
                    st.scripts.queue.push_front(item)
                } else {
                    st.scripts.loose.push(item)
                }
                break;
            }
        }
        let phase = self.state().phase;
        if phase == 0 && self.state().scripts.queue.is_empty() {
            self.state().phase = 1;
            if !core::mem::take(&mut self.state().scripts.early).is_empty() {
                self.hook("read", &[]);
            }
            self.hook("ready", &[]);
        }
        if self.state().phase == 1 && !busy && !self.state().scripts.busy() {
            self.state().phase = 2;
            self.hook("loaded", &[]);
        }
    }

    pub fn done(&self) -> bool {
        self.dead || self.st.0.borrow().phase == 2
    }

    /// Çalıştıramazsa (modül ağacı eksik) öğeyi geri verir.
    fn run_item(&mut self, item: Item) -> Option<(Item, bool)> {
        let n = item.node;
        match item.slot {
            Slot::Text(name, text) => {
                self.run_classic(n, &name, &text);
                if self.state().tree().attr(n, "src").is_some() {
                    self.tell(n, "load");
                }
                None
            }
            Slot::Failed => {
                self.tell(n, "error");
                None
            }
            Slot::Wait(_) => None,
            Slot::Module(u) => {
                let ordered = {
                    let st = self.state();
                    st.tree().attr(n, "async").is_none() && st.phase == 0
                };
                // Satır içi modül: metni adıyla birlikte taşınır
                let url = match u.strip_prefix('!') {
                    Some(rest) => {
                        let (name, text) = rest.split_once('\n').unwrap_or((rest, ""));
                        self.add_module(name, name, text);
                        name.to_string()
                    }
                    None => u,
                };
                match self.graph(&url) {
                    Graph::Wait => return Some((Item { node: n, slot: Slot::Module(url) }, ordered)),
                    Graph::Failed(e) => {
                        self.fail(e);
                        self.settle();
                        self.tell(n, "error");
                    }
                    Graph::Ready(m) => {
                        self.extend();
                        match self.vm.link_module(m) {
                            Ok(()) => {
                                self.vm.run_module(m);
                                self.settle();
                                self.tell(n, "load");
                            }
                            Err(e) => {
                                self.fail(e);
                                self.settle();
                            }
                        }
                    }
                }
                None
            }
        }
    }

    /// Çok betikli sayfada her betiğin kendi süresi olsun
    fn extend(&self) {
        self.machine.deadline.set(self.machine.clock.uptime() + super::RUN_MS);
    }

    fn run_classic(&mut self, n: NodeId, name: &str, text: &str) {
        self.extend();
        {
            let mut st = self.state();
            st.current = Some(n);
            st.write_at = Some(n);
        }
        let r = self.vm.eval(name, text);
        if let Err(e) = r {
            self.fail(e);
        }
        {
            let mut st = self.state();
            st.current = None;
            st.write_at = None;
        }
        self.settle();
        self.vm.gc_if_needed();
    }

    /// Öğeye `load` / `error`
    fn tell(&mut self, n: NodeId, ty: &str) {
        let v = wrap(&mut self.vm, n);
        self.hook("tell", &[v, Value::str(ty)]);
    }

    fn add_module(&mut self, key: &str, url: &str, text: &str) {
        let m = match self.vm.add_module(url, text) {
            Ok(i) => {
                let names: Vec<String> = self.vm.modules[i].requests.iter().map(|r| r.0.to_string()).collect();
                let mut st = self.state();
                for n in names {
                    if let Some(u) = st.specifier(url, &n) {
                        st.want_module(&u);
                    }
                }
                Mod::Ready(i)
            }
            Err(e) => Mod::Failed(self.vm.root(e)),
        };
        self.state().scripts.modules.insert(key.to_string(), m);
    }

    /// Modülün bütün bağımlılıkları geldiyse isteklerini bağlar.
    fn graph(&mut self, url: &str) -> Graph {
        let mut seen = BTreeSet::from([url.to_string()]);
        let mut todo = Vec::from([url.to_string()]);
        let mut root = None;
        let mut wait = false;
        while let Some(u) = todo.pop() {
            let m = self.state().scripts.modules.get(&u).copied();
            match m {
                Some(Mod::Wait) => wait = true,
                None => {
                    let e = self.vm.type_error(&format!("failed to resolve module '{u}'"));
                    return Graph::Failed(e);
                }
                Some(Mod::Failed(i)) => return Graph::Failed(self.vm.roots[i].clone()),
                Some(Mod::Ready(i)) => {
                    root.get_or_insert(i);
                    let from = self.vm.modules[i].url.to_string();
                    for k in 0..self.vm.modules[i].requests.len() {
                        let (name, at) = self.vm.modules[i].requests[k].clone();
                        if at.is_some() {
                            continue;
                        }
                        let name = name.to_string();
                        let to = self.state().specifier(&from, &name);
                        let Some(to) = to else {
                            let e = self.vm.type_error(&format!("failed to resolve module specifier '{name}'"));
                            return Graph::Failed(e);
                        };
                        let m = self.state().scripts.modules.get(&to).copied();
                        if let Some(Mod::Ready(j)) = m {
                            self.vm.modules[i].requests[k].1 = Some(j);
                        }
                        if seen.insert(to.clone()) {
                            todo.push(to);
                        }
                    }
                    // Daha önce bağlanan bağımlılıkların altı da hazır olmalı
                    let deps: Vec<usize> = self.vm.modules[i].requests.iter().filter_map(|r| r.1).collect();
                    for d in deps {
                        let u = {
                            let st = self.state();
                            st.scripts.modules.iter().find(|m| matches!(m.1, Mod::Ready(x) if *x == d)).map(|m| m.0.clone())
                        };
                        if let Some(u) = u
                            && seen.insert(u.clone())
                        {
                            todo.push(u);
                        }
                    }
                }
            }
        }
        match (wait, root) {
            (false, Some(i)) => Graph::Ready(i),
            _ => Graph::Wait,
        }
    }

    /// `import(…)` istekleri
    pub(super) fn take_imports(&mut self) {
        for r in core::mem::take(&mut self.vm.imports) {
            let name = r.name.to_string();
            let url = self.state().specifier(&r.from, &name);
            let Some(url) = url else {
                let e = self.vm.type_error(&format!("failed to resolve module specifier '{name}'"));
                self.vm.reject(r.promise, e);
                continue;
            };
            let i = self.vm.root(r.promise.into());
            let mut st = self.state();
            st.want_module(&url);
            st.scripts.imports.push((url, i));
        }
        self.finish_imports();
    }

    fn finish_imports(&mut self) {
        let list = core::mem::take(&mut self.state().scripts.imports);
        for (url, i) in list {
            let Value::Obj(p) = self.vm.roots[i] else { continue };
            match self.graph(&url) {
                Graph::Wait => {
                    self.state().scripts.imports.push((url, i));
                    continue;
                }
                Graph::Failed(e) => self.vm.reject(p, e),
                Graph::Ready(m) => match self.vm.link_module(m) {
                    Ok(()) => self.vm.finish_import(m, p),
                    Err(e) => self.vm.reject(p, e),
                },
            }
            self.vm.unroot(i);
        }
    }

    /// İstenen kaynak geldi (ya da gelemedi).
    pub fn answer(&mut self, id: u64, r: Result<Answer, String>) {
        let p = self.state().scripts.pending.remove(&id);
        let good = |r: Result<Answer, String>| r.ok().filter(|a| (200..300).contains(&a.status) || a.status == 0);
        match p {
            None => {}
            Some(Pending::Script) => {
                let slot = match good(r) {
                    Some(a) => Slot::Text(a.url.to_string(), a.text()),
                    None => Slot::Failed,
                };
                let mut st = self.state();
                let s = &mut st.scripts;
                if let Some(i) = s.queue.iter_mut().chain(&mut s.loose).find(|i| matches!(i.slot, Slot::Wait(x) if x == id)) {
                    i.slot = slot;
                }
            }
            Some(Pending::Module(key)) => {
                match good(r) {
                    Some(a) => {
                        let json = a.header("content-type").is_some_and(|c| c.contains("json"));
                        let (url, text) = (a.url.to_string(), a.text());
                        if json {
                            let m = js::builtins::json::parse(&mut self.vm, &JsStr::new(&text)).and_then(|v| self.vm.add_value_module(&url, v));
                            let m = match m {
                                Ok(i) => Mod::Ready(i),
                                Err(e) => Mod::Failed(self.vm.root(e)),
                            };
                            self.state().scripts.modules.insert(key, m);
                        } else {
                            self.add_module(&key, &url, &text);
                        }
                    }
                    None => {
                        let e = self.vm.type_error(&format!("failed to fetch module '{key}'"));
                        let i = self.vm.root(e);
                        self.state().scripts.modules.insert(key, Mod::Failed(i));
                    }
                }
                self.finish_imports();
                self.settle();
            }
            Some(Pending::Data { ask, cross, preflight, opaque }) => self.data(id, ask, cross, preflight, opaque, r),
        }
    }

    fn data(&mut self, id: u64, ask: Ask, cross: bool, preflight: bool, opaque: bool, r: Result<Answer, String>) {
        let from = self.state().origin();
        let r = r.and_then(|a| {
            if !(cross || origin(&a.url) != from && a.url.is_http()) || opaque {
                return Ok(a);
            }
            let ok = match a.header("access-control-allow-origin").map(str::trim) {
                Some("*") => !ask.cookies,
                Some(o) => o == from && (!ask.cookies || a.header("access-control-allow-credentials") == Some("true")),
                None => false,
            };
            if ok { Ok(a) } else { Err(format!("cross-origin request to {} was blocked: the server does not allow {from}", ask.url)) }
        });
        if preflight {
            let allowed = r.and_then(|a| {
                let list = |n: &str| a.header(n).unwrap_or("").to_ascii_lowercase();
                let (methods, headers) = (list("access-control-allow-methods"), list("access-control-allow-headers"));
                let has = |l: &str, x: &str| l.split(',').any(|m| m.trim() == x || m.trim() == "*" && !ask.cookies);
                let method = matches!(ask.method.as_str(), "GET" | "HEAD" | "POST") || has(&methods, &ask.method.to_ascii_lowercase());
                let bad = ask.headers.iter().find(|h| !simple_header(&h.0, &h.1) && !has(&headers, &h.0.to_ascii_lowercase()) && !h.0.eq_ignore_ascii_case("origin"));
                if (200..300).contains(&a.status) && method && bad.is_none() { Ok(()) } else { Err(format!("cross-origin request to {} was blocked by its preflight", ask.url)) }
            });
            match allowed {
                Ok(()) => {
                    let mut st = self.state();
                    st.scripts.pending.insert(id, Pending::Data { ask: ask.clone(), cross, preflight: false, opaque });
                    st.out.push(Command::Fetch(id, ask));
                }
                Err(e) => self.fetched(id, Err(e), cross, opaque),
            }
            return;
        }
        self.fetched(id, r, cross, opaque);
    }

    fn fetched(&mut self, id: u64, r: Result<Answer, String>, cross: bool, opaque: bool) {
        let id = Value::Num(id as f64);
        match r {
            Err(e) => {
                self.hook("fetched", &[id, Value::str(&e)]);
            }
            Ok(a) => {
                let shown = a.header("access-control-expose-headers").unwrap_or("").to_ascii_lowercase();
                let safe = |n: &str| {
                    matches!(n, "cache-control" | "content-language" | "content-length" | "content-type" | "expires" | "last-modified" | "pragma")
                        || shown.split(',').any(|s| s.trim() == n || s.trim() == "*")
                };
                let list: Vec<Value> = a
                    .headers
                    .iter()
                    .filter(|h| !matches!(h.0.as_str(), "set-cookie" | "set-cookie2") && (!cross || safe(&h.0)))
                    .flat_map(|h| [Value::str(&h.0), Value::str(&h.1)])
                    .collect();
                let list = self.vm.array(list);
                let hidden = opaque && cross;
                let body = super::bytes(&mut self.vm, if hidden { Vec::new() } else { a.body });
                let ty = if hidden {
                    "opaque"
                } else if cross {
                    "cors"
                } else {
                    "basic"
                };
                self.hook(
                    "fetched",
                    &[
                        id,
                        Value::Null,
                        Value::Num(if hidden { 0.0 } else { a.status as f64 }),
                        Value::str(&a.reason),
                        Value::str(&a.url.to_string()),
                        list.into(),
                        body,
                        Value::str(ty),
                    ],
                );
            }
        }
    }
}

/// Ön yoklama gerektirmeyen başlık
fn simple_header(k: &str, v: &str) -> bool {
    match k.to_ascii_lowercase().as_str() {
        "accept" | "accept-language" | "content-language" => true,
        "content-type" => {
            matches!(v.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str(), "text/plain" | "multipart/form-data" | "application/x-www-form-urlencoded")
        }
        _ => false,
    }
}

/// Betiğin belirleyemeyeceği başlıklar
fn forbidden(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    k.starts_with("sec-")
        || k.starts_with("proxy-")
        || matches!(
            k.as_str(),
            "accept-charset"
                | "accept-encoding"
                | "connection"
                | "content-length"
                | "cookie"
                | "cookie2"
                | "date"
                | "dnt"
                | "expect"
                | "host"
                | "keep-alive"
                | "origin"
                | "referer"
                | "set-cookie"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
                | "via"
                | "user-agent"
        )
        || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

pub fn install(vm: &mut Vm, o: Obj) {
    // Eklenen alt ağaçtaki betikleri çalıştırır ya da sıraya koyar.
    vm.method(o, "runScripts", 2, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let ordered = a.get(1).truthy();
        let list = with(vm, |s| {
            let t = s.tree();
            core::iter::once(n).chain(t.descendants(n)).filter(|&x| t.tag(x) == "script").collect::<Vec<_>>()
        });
        for x in list {
            let Some((name, text)) = with(vm, |s| s.enqueue(x, false, ordered)) else { continue };
            if name.is_empty() {
                continue;
            }
            let old = with(vm, |s| (s.current.replace(x), s.write_at.replace(x)));
            let r = vm.compile(&name, &text, false).and_then(|f| {
                let g = vm.global;
                vm.call(&f.into(), g.into(), &[])
            });
            with(vm, |s| (s.current, s.write_at) = old);
            r?;
        }
        Ok(Value::Undefined)
    });
    // `innerHTML` ile gelen betikler çalışmaz
    vm.method(o, "muteScripts", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        with(vm, |s| {
            let t = s.view.as_ref().expect("sayfa").tree();
            let v: Vec<NodeId> = t.descendants(n).filter(|&x| t.tag(x) == "script").collect();
            s.scripts.seen.extend(v);
        });
        Ok(Value::Undefined)
    });
    // `document.write`: çalışan betiğin ardına ekler; eklenen düğümleri döndürür
    vm.method(o, "write", 1, |vm, a| {
        let t = arg(vm, a, 0)?;
        let v = with(vm, |s| {
            let at = s.write_at.filter(|&n| s.tree().connected(n));
            let d = s.edit();
            let f = larp::web::html::parse_into(d, "body", &t);
            let kids = d.children(f).to_vec();
            match at {
                Some(at) => {
                    let mut last = at;
                    for k in kids.iter().copied() {
                        // <head> içindeki betikten yazılan görünür içerik gövdeye gider
                        let p = d.nodes[last].parent;
                        let head = d.tag(p) == "head" && !matches!(d.tag(k), "script" | "style" | "link" | "meta" | "title" | "base");
                        if head {
                            let first = d.children(BODY).first().copied();
                            d.insert(BODY, k, first);
                        } else {
                            let next = d.index(last).and_then(|i| d.children(p).get(i + 1).copied());
                            d.insert(p, k, next);
                        }
                        last = k;
                    }
                    s.write_at = Some(last);
                }
                None => {
                    for k in kids.iter().copied() {
                        d.insert(BODY, k, None);
                    }
                }
            }
            kids
        });
        Ok(super::dugum::wrap_list(vm, v))
    });
    // (yöntem, adres, başlıklar, gövde, çerezler, kip) → numara ya da hata metni
    vm.method(o, "fetch", 6, |vm, a| {
        let method = arg(vm, a, 0)?;
        let url = arg(vm, a, 1)?;
        let h = a.get(2);
        let list = vm.collect_iter(&h)?;
        let mut headers = Vec::new();
        for p in list.chunks(2) {
            let (k, v) = (super::dugum::text(vm, &p[0])?, super::dugum::text(vm, p.get(1).unwrap_or(&Value::Undefined))?);
            if !forbidden(&k) && !v.contains(['\r', '\n', '\0']) {
                headers.push((k, v.trim().to_string()));
            }
        }
        let b = a.get(3);
        let body = if b.is_nullish() { None } else { vm.bytes_of(&b).map(|b| b.to_vec()) };
        let (creds, mode) = (arg(vm, a, 4)?, arg(vm, a, 5)?);
        let upper = method.to_ascii_uppercase();
        let method = if matches!(upper.as_str(), "GET" | "HEAD" | "POST" | "PUT" | "DELETE" | "OPTIONS" | "PATCH") { upper } else { method };
        let r = with(vm, |s| {
            let Some(url) = s.base().join(&url) else { return Err(format!("invalid URL '{url}'")) };
            if !url.is_http() && url.scheme != "data" {
                return Err(format!("requests to {}: addresses are not allowed", url.scheme));
            }
            if method.is_empty() || !method.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || matches!(method.as_str(), "CONNECT" | "TRACE" | "TRACK") {
                return Err("invalid method".to_string());
            }
            let cross = url.scheme != "data" && !s.at_home(&url);
            if cross && mode == "same-origin" {
                return Err(format!("cross-origin request to {url} is not allowed"));
            }
            let mut headers = headers;
            let simple = matches!(method.as_str(), "GET" | "HEAD" | "POST") && headers.iter().all(|h| simple_header(&h.0, &h.1));
            if cross || !matches!(method.as_str(), "GET" | "HEAD") {
                headers.push(("Origin".to_string(), s.origin()));
            }
            let opaque = mode == "no-cors";
            let ask = Ask { url, method, headers, body, cookies: creds == "include" || creds != "omit" && !cross, wanted: Wanted::Data };
            let preflight = cross && !simple && !opaque;
            let first = if preflight {
                let names: Vec<String> = ask.headers.iter().filter(|h| !simple_header(&h.0, &h.1) && h.0 != "Origin").map(|h| h.0.to_ascii_lowercase()).collect();
                let mut h = Vec::from([("Origin".to_string(), s.origin()), ("Access-Control-Request-Method".to_string(), ask.method.clone())]);
                if !names.is_empty() {
                    h.push(("Access-Control-Request-Headers".to_string(), names.join(",")));
                }
                Ask { method: "OPTIONS".into(), headers: h, body: None, cookies: false, ..ask.clone() }
            } else {
                ask.clone()
            };
            Ok(s.ask(Pending::Data { ask, cross, preflight, opaque }, first))
        });
        Ok(match r {
            Ok(id) => Value::Num(id as f64),
            Err(e) => Value::str(&e),
        })
    });
    vm.method(o, "abort", 1, |vm, a| {
        let id = vm.to_num(&a.get(0))? as u64;
        with(vm, |s| {
            if s.scripts.pending.remove(&id).is_some() {
                s.out.push(Command::Abort(id));
            }
        });
        Ok(Value::Undefined)
    });
}

/// `data:` istekleri tarayıcıya sorulmadan yanıtlanır.
pub fn local(ask: &Ask) -> Option<Result<Answer, String>> {
    (ask.url.scheme == "data").then(|| data_answer(&ask.url).ok_or_else(|| "invalid data URL".to_string()))
}
