//! Betiklerin açtığı uzun ömürlü işler: `WebSocket` ve `EventSource`
//! bağlantıları ile `Worker`lar. Her biri kendi iş parçacığında çalışır,
//! olaylarını sahibinin ([`Sink`]) kuyruğuna yollar.
//!
//! [`Posts`] sayfaların da Worker'ların da işlerini tutar: Worker da
//! bağlantı ya da başka Worker açabilir.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use alloc::sync::Arc;
use core::any::Any;
use core::cell::RefCell;
use core::sync::atomic::Ordering;

use gui::image::Image;
use larp::fs::{self, File};
use larp::sync::{Condvar, Mutex};
use larp::thread::Builder;
use larp::web::html::{self, Document, NodeId};
use larp::web::motion::Motions;
use larp::web::paint::{Map, Page};
use larp::web::style::Style;
use larp::web::url::Url;
use larp::webnet::{Extra, Fail, Net, Piece};
use larp::ws::{self, Message};
use larp::{String, ToString, Vec, abi, format, io, time};

use crate::ag::{AGENT, Cancel, Event, Hub};
use crate::betik::{self, Command, Place, Script, Setup, Surfaces, View, Wire, WireEvent, Work, WorkEvent};
use crate::canli::{Watch, reachable};

/// TLS için yığın
const LINE_STACK: usize = 1 << 20;
/// Betik iç içe çağrılarda yığını kullanır; sayfalar dokunuldukça ayrılır.
const WORK_STACK: usize = 64 << 20;
/// Bir belgenin aynı anda açık tutabileceği bağlantı ve Worker
const MAX_LINES: usize = 64;
const MAX_WORKS: usize = 16;
/// Bizim kapanış isteğimize sunucunun yanıt süresi
const CLOSE_MS: u64 = 3000;

/// İşi açan: (belge, betiğin verdiği numara)
type Key = (u64, u64);

#[derive(Default)]
pub struct Posts {
    lines: BTreeMap<Key, Arc<Line>>,
    works: BTreeMap<Key, Arc<Mailbox>>,
}

/// İşi açan belge
pub struct Owner<'a> {
    pub doc: u64,
    pub url: &'a Url,
    /// `Origin` başlığı
    pub origin: &'a str,
}

impl Posts {
    pub fn wire(&mut self, hub: &Hub, o: &Owner, id: u64, w: Wire) {
        let key = (o.doc, id);
        self.lines.retain(|_, l| !l.done.load(Ordering::Relaxed));
        let opens = matches!(w, Wire::Open { .. } | Wire::Stream { .. });
        if !opens {
            if let Some(l) = self.lines.get(&key) {
                l.push(w);
            }
            return;
        }
        let refuse = |why: &str| {
            hub.emit(Event::Wire(o.doc, id, WireEvent::Note(why.to_string())));
            hub.emit(Event::Wire(o.doc, id, WireEvent::Close { code: ws::ABNORMAL, reason: String::new(), clean: false }));
        };
        if self.lines.keys().filter(|k| k.0 == o.doc).count() >= MAX_LINES {
            return refuse("too many open connections");
        }
        let Ok((rx, tx)) = fs::pipe() else { return refuse("out of file descriptors") };
        let line = Arc::new(Line { queue: Mutex::new(VecDeque::new()), wake: tx, rx, cancel: Cancel::default(), done: Cancel::default() });
        let job = Job { hub: hub.clone(), doc: o.doc, id, line: line.clone(), origin: o.origin.to_string() };
        if Builder::new().stack_size(LINE_STACK).spawn(move || job.run(w)).is_err() {
            return refuse("out of memory");
        }
        self.lines.insert(key, line);
    }

    pub fn work(&mut self, hub: &Hub, o: &Owner, id: u64, w: Work) {
        let key = (o.doc, id);
        self.works.retain(|_, b| !b.stop.load(Ordering::Relaxed));
        match w {
            Work::Post(b) => {
                if let Some(m) = self.works.get(&key) {
                    m.push(Mail::Post(b));
                }
            }
            Work::Stop => {
                if let Some(m) = self.works.remove(&key) {
                    m.end();
                }
            }
            Work::Open { url, module, name, text } => {
                let refuse = |why: &str| hub.emit(Event::Work(o.doc, id, WorkEvent::Error { text: why.to_string(), file: url.to_string(), line: 0 }));
                if self.works.keys().filter(|k| k.0 == o.doc).count() >= MAX_WORKS {
                    return refuse("too many workers");
                }
                let bx = Arc::new(Mailbox::default());
                let job = Desk { up: hub.clone(), doc: o.doc, id, home: o.url.clone(), origin: o.origin.to_string(), mail: bx.clone() };
                let start = Start { url: url.clone(), module, name, text };
                if Builder::new().stack_size(WORK_STACK).spawn(move || job.run(start)).is_err() {
                    return refuse("out of memory");
                }
                self.works.insert(key, bx);
            }
        }
    }

    /// Belgenin işlerini kapatır; iş kaldıysa true.
    pub fn drop_doc(&mut self, doc: u64) -> bool {
        let n = self.lines.len() + self.works.len();
        self.lines.retain(|k, l| {
            if k.0 == doc {
                l.end();
            }
            k.0 != doc
        });
        self.works.retain(|k, w| {
            if k.0 == doc {
                w.end();
            }
            k.0 != doc
        });
        self.lines.len() + self.works.len() != n
    }

    /// `BroadcastChannel` iletisini belgenin Worker'larına yollar.
    pub fn spread(&self, doc: u64, from: Option<u64>, name: &str, b: &[u8]) {
        for (k, w) in &self.works {
            if k.0 == doc && Some(k.1) != from {
                w.push(Mail::Heard(name.to_string(), b.to_vec()));
            }
        }
    }
}

impl Drop for Posts {
    fn drop(&mut self) {
        self.lines.values().for_each(|l| l.end());
        self.works.values().for_each(|w| w.end());
    }
}

// ───────────────────────────── Bağlantılar ─────────────────────────────

struct Line {
    queue: Mutex<VecDeque<Wire>>,
    /// Bekleyen iş parçacığını uyandıran boru. İki ucu da burada durur:
    /// okuyanı kapanmış boruya yazmak programı sonlandırır.
    wake: File,
    rx: File,
    cancel: Cancel,
    done: Cancel,
}

impl Line {
    fn push(&self, w: Wire) {
        let mut q = self.queue.lock();
        q.push_back(w);
        if q.len() == 1 {
            let _ = self.wake.write(&[1]);
        }
    }

    fn end(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.push(Wire::Close(1001, String::new()));
    }
}

struct Job {
    hub: Hub,
    doc: u64,
    id: u64,
    line: Arc<Line>,
    origin: String,
}

impl Job {
    fn emit(&self, e: WireEvent) {
        if !self.line.cancel.load(Ordering::Relaxed) {
            self.hub.emit(Event::Wire(self.doc, self.id, e));
        }
    }

    fn run(self, w: Wire) {
        let mut net = self.hub.net();
        match w {
            Wire::Open { url, protocols } => {
                let e = self.talk(&mut net, &url, &protocols);
                self.emit(e);
            }
            Wire::Stream { url, cookies, last } => {
                let reason = self.listen(&mut net, url, cookies, last);
                self.emit(WireEvent::Close { code: 0, reason, clean: true });
            }
            _ => {}
        }
        self.line.done.store(true, Ordering::Relaxed);
    }

    /// Son olayı döndürür.
    fn talk(&self, net: &mut Net, url: &Url, protocols: &[String]) -> WireEvent {
        let lost = || WireEvent::Close { code: ws::ABNORMAL, reason: String::new(), clean: false };
        let mut s = match net.websocket(url, &self.origin, protocols, self.line.cancel.clone()) {
            Ok(s) => s,
            Err(f) => {
                if let Fail::Message(m) = f {
                    self.emit(WireEvent::Note(format!("WebSocket: {url}: {m}")));
                }
                return lost();
            }
        };
        self.emit(WireEvent::Open(s.protocol.clone()));
        // Kapanışı biz istedik: bu zamana dek yanıt beklenir
        let mut until = None;
        loop {
            loop {
                match s.next() {
                    Ok(Some(Message::Text(t))) => self.emit(WireEvent::Text(t)),
                    Ok(Some(Message::Binary(b))) => self.emit(WireEvent::Data(b)),
                    Ok(Some(Message::Ping(b))) => _ = s.send(&Message::Pong(b)),
                    Ok(Some(Message::Pong(_))) => {}
                    Ok(Some(Message::Close(code, reason))) => {
                        if until.is_none() {
                            self.emit(WireEvent::Closing);
                            let _ = s.send(&Message::Close(code, String::new()));
                        }
                        s.close();
                        return WireEvent::Close { code, reason, clean: true };
                    }
                    Ok(None) => break,
                    Err(code) => {
                        let _ = s.send(&Message::Close(code, String::new()));
                        s.close();
                        return lost();
                    }
                }
            }
            let list = {
                let mut q = self.line.queue.lock();
                if !q.is_empty() {
                    let _ = self.line.rx.read(&mut [0u8; 8]);
                }
                core::mem::take(&mut *q)
            };
            for w in list {
                let m = match w {
                    Wire::Text(t) => Message::Text(t),
                    Wire::Data(b) => Message::Binary(b),
                    Wire::Close(c, r) => Message::Close(c, r),
                    _ => continue,
                };
                if until.is_some() {
                    continue;
                }
                if s.send(&m).is_err() {
                    return lost();
                }
                match m {
                    Message::Text(t) => self.emit(WireEvent::Sent(t.len())),
                    Message::Binary(b) => self.emit(WireEvent::Sent(b.len())),
                    _ => until = Some(time::uptime_ms() + CLOSE_MS),
                }
            }
            if self.line.cancel.load(Ordering::Relaxed) {
                s.close();
                return lost();
            }
            if !s.ready() {
                let wait = until.map(|t| t.saturating_sub(time::uptime_ms()));
                if wait == Some(0) {
                    return lost();
                }
                let fd = |fd: usize| abi::PollFd { fd: fd as i32, events: abi::POLL_IN, revents: 0 };
                let mut fds = [fd(s.fd()), fd(self.line.rx.fd())];
                io::poll(&mut fds, wait);
                if fds[0].revents == 0 {
                    continue;
                }
            }
            if !s.fill() {
                // Son baytlarla kapanış çerçevesi de gelmiş olabilir
                while let Ok(Some(m)) = s.next() {
                    match m {
                        Message::Text(t) => self.emit(WireEvent::Text(t)),
                        Message::Binary(b) => self.emit(WireEvent::Data(b)),
                        Message::Close(code, reason) => return WireEvent::Close { code, reason, clean: true },
                        _ => {}
                    }
                }
                return lost();
            }
        }
    }

    /// Olay akışını okur; yeniden denenmeyecekse nedenini döndürür.
    fn listen(&self, net: &mut Net, url: Url, cookies: bool, last: String) -> String {
        let mut headers = alloc::vec![("Accept".to_string(), "text/event-stream".to_string()), ("Cache-Control".to_string(), "no-store".to_string())];
        if !last.is_empty() {
            headers.push(("Last-Event-ID".to_string(), last));
        }
        let cross = betik::origin(&url) != self.origin;
        if cross {
            headers.push(("Origin".to_string(), self.origin.clone()));
        }
        let extra = Extra { method: "GET".to_string(), headers, cookies };
        // Neden geçersiz ve henüz çözülmemiş UTF-8 artığı
        let state = Rc::new(RefCell::new((String::new(), Vec::<u8>::new())));
        let (st, hub, doc, id, cancel, origin) = (state.clone(), self.hub.clone(), self.doc, self.id, self.line.cancel.clone(), self.origin.clone());
        let emit = move |e| {
            if !cancel.load(Ordering::Relaxed) {
                hub.emit(Event::Wire(doc, id, e));
            }
        };
        let r = net.events(
            url,
            extra,
            self.line.cancel.clone(),
            Rc::new(move |p: Piece| match p {
                Piece::Head(u, status, headers) => {
                    let get = |k: &str| headers.iter().find(|h| h.0.eq_ignore_ascii_case(k)).map_or("", |h| h.1.trim());
                    let from = betik::origin(u);
                    let allow = get("access-control-allow-origin");
                    let open = from == origin || allow == origin && (!cookies || get("access-control-allow-credentials") == "true") || allow == "*" && !cookies;
                    let kind = get("content-type").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
                    let bad = if status != 200 {
                        format!("{u}: HTTP {status}")
                    } else if !open {
                        format!("{u}: blocked by CORS")
                    } else if kind != "text/event-stream" {
                        format!("{u}: \"{kind}\" is not \"text/event-stream\"")
                    } else {
                        emit(WireEvent::Open(from));
                        return true;
                    };
                    st.borrow_mut().0 = bad;
                    false
                }
                Piece::Data(d) => {
                    let rest = &mut st.borrow_mut().1;
                    rest.extend_from_slice(d);
                    let mut text = String::new();
                    // Yarım kalan son harf sonraki parçayı bekler
                    loop {
                        match core::str::from_utf8(rest) {
                            Ok(s) => {
                                text.push_str(s);
                                rest.clear();
                                break;
                            }
                            Err(e) => {
                                let n = e.valid_up_to();
                                text.push_str(core::str::from_utf8(&rest[..n]).unwrap_or(""));
                                rest.drain(..n);
                                match e.error_len() {
                                    Some(k) => {
                                        text.push('\u{fffd}');
                                        rest.drain(..k);
                                    }
                                    None => break,
                                }
                            }
                        }
                    }
                    if !text.is_empty() {
                        emit(WireEvent::Text(text));
                    }
                    true
                }
            }),
        );
        if let Err(Fail::Message(m)) = r {
            self.emit(WireEvent::Note(format!("EventSource: {m}")));
        }
        let s = state.borrow().0.clone();
        s
    }
}

// ───────────────────────────── Worker ─────────────────────────────

enum Mail {
    /// Sahibinden
    Post(Vec<u8>),
    Heard(String, Vec<u8>),
    /// Worker'ın kendi istekleri, bağlantıları ve Worker'ları
    Event(Event),
}

#[derive(Default)]
struct Mailbox {
    queue: Mutex<VecDeque<Mail>>,
    ready: Condvar,
    stop: Cancel,
}

impl Mailbox {
    fn push(&self, m: Mail) {
        self.queue.lock().push_back(m);
        self.ready.notify_one();
    }

    fn end(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // Kilit: bekleyen, uyarıyı uykuya dalarken kaçırmasın
        drop(self.queue.lock());
        self.ready.notify_all();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// `pick`e uyan ilk ileti; süre dolunca ya da durdurulunca None
    fn wait(&self, ms: Option<u64>, pick: impl Fn(&Mail) -> bool) -> Option<Mail> {
        let end = ms.map(|m| time::uptime_ms() + m);
        let mut q = self.queue.lock();
        loop {
            if self.stopped() {
                return None;
            }
            if let Some(i) = q.iter().position(&pick) {
                return q.remove(i);
            }
            q = match end {
                None => self.ready.wait(q),
                Some(t) => match t.saturating_sub(time::uptime_ms()) {
                    0 => return None,
                    left => self.ready.wait_timeout(q, left).0,
                },
            };
        }
    }
}

struct Start {
    url: Url,
    module: bool,
    name: String,
    text: Option<String>,
}

struct Desk {
    /// Sahibinin olay kuyruğu
    up: Hub,
    doc: u64,
    id: u64,
    /// Sahibinin adresi ve kökeni
    home: Url,
    origin: String,
    mail: Arc<Mailbox>,
}

impl Desk {
    fn tell(&self, e: WorkEvent) {
        if !self.mail.stopped() {
            self.up.emit(Event::Work(self.doc, self.id, e));
        }
    }

    fn run(self, mut start: Start) {
        let mail = self.mail.clone();
        let hub = self.up.with_sink(Arc::new(move |e| mail.push(Mail::Event(e))));
        let view = Blank { tree: html::parse(""), page: crate::sayfa::empty_page(), motions: Motions::default(), hub: hub.clone(), mail: self.mail.clone(), home: self.home.clone() };
        let mut url = start.url.clone();
        let text = match start.text.take() {
            Some(t) => Ok(t),
            None if start.module => Ok(String::new()),
            None => view.fetch(&url).map(|(u, t)| {
                url = Url::parse(&u).unwrap_or(url.clone());
                t
            }),
        };
        let text = match text {
            Ok(t) => t,
            Err(e) => {
                self.tell(WorkEvent::Error { text: format!("{}: {e}", start.url), file: start.url.to_string(), line: 0 });
                return self.close();
            }
        };
        let setup = Setup {
            url: url.clone(),
            // `data:` ve `blob:` betikleri sahibinin adresine göre çözer
            base: if url.is_http() || url.scheme == "file" { url.clone() } else { self.home.clone() },
            referrer: String::new(),
            agent: AGENT.to_string(),
            charset: "UTF-8".to_string(),
            local: Rc::default(),
            session: Rc::default(),
            state: String::new(),
            history: 1,
            place: Place { window: betik::new_window(), above: Vec::new(), name: start.name, home: Some(self.home.clone()), opaque: self.origin == "null" && self.home.is_http(), stop: Some(self.mail.stop.clone()) },
        };
        let (script, view) = Script::new(Rc::new(Watch), setup, Box::new(view));
        let mut run = Running { desk: &self, hub, script, view: Some(view), posts: Posts::default(), calls: BTreeMap::new() };
        let name = url.to_string();
        let alive = if start.module {
            let code = match text.is_empty() {
                true => format!("import({})", quote(&name)),
                // `blob:` modülü: metni eldedir
                false => format!("import({})", quote(&format!("data:text/javascript;base64,{}", larp::ssh::wire::base64(text.as_bytes())))),
            };
            run.enter(|s| s.run_worker(&name, &code))
        } else {
            run.enter(|s| s.run_worker(&name, &text))
        };
        if alive {
            run.serve();
        }
        drop(run);
        self.close();
    }

    fn close(&self) {
        self.tell(WorkEvent::End);
        self.mail.stop.store(true, Ordering::Relaxed);
    }
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
}

struct Running<'a> {
    desk: &'a Desk,
    hub: Hub,
    script: Script,
    view: Option<Box<dyn View>>,
    posts: Posts,
    /// Süren istekler: iş → (betiğin numarası, iptal)
    calls: BTreeMap<u64, (u64, Cancel)>,
}

impl Running<'_> {
    /// Betiğe girer, sonra istediklerini yapar. `false`: Worker bitti.
    fn enter(&mut self, f: impl FnOnce(&mut Script)) -> bool {
        let view = self.view.take().expect("görünüm");
        let (view, ()) = self.script.enter(view, false, f);
        self.view = Some(view);
        let (out, log) = {
            let mut s = self.script.state();
            (core::mem::take(&mut s.out), core::mem::take(&mut s.log))
        };
        for (c, s) in log {
            self.desk.tell(WorkEvent::Log(c, s));
        }
        let mut alive = !self.script.dead && !self.desk.mail.stopped();
        for c in out {
            alive &= self.obey(c);
        }
        alive
    }

    fn obey(&mut self, c: Command) -> bool {
        let owner = Owner { doc: 0, url: &self.desk.home, origin: &self.desk.origin };
        match c {
            Command::Fetch(n, ask) => {
                let refused = (!reachable(&self.desk.home, &ask)).then(|| Err(format!("access to {} is not allowed", ask.url)));
                match betik::local(&ask).or(refused) {
                    Some(r) => return self.enter(|s| s.answer(n, r)),
                    None => {
                        let cancel = Cancel::default();
                        self.calls.insert(self.hub.ask(ask, cancel.clone()), (n, cancel));
                    }
                }
            }
            Command::Abort(n) => self.calls.retain(|_, c| {
                if c.0 == n {
                    c.1.store(true, Ordering::Relaxed);
                }
                c.0 != n
            }),
            Command::Wire(id, w) => self.posts.wire(&self.hub, &owner, id, w),
            Command::Work(id, w) => self.posts.work(&self.hub, &owner, id, w),
            Command::Reply(WorkEvent::End) => return false,
            Command::Reply(e) => self.desk.tell(e),
            Command::Broadcast(name, b) => {
                self.posts.spread(0, None, &name, &b);
                self.desk.tell(WorkEvent::Heard(name, b));
            }
            _ => {}
        }
        true
    }

    fn serve(&mut self) {
        loop {
            let m = self.desk.mail.wait(self.script.next_timer(), |_| true);
            if self.desk.mail.stopped() {
                return;
            }
            let alive = match m {
                None => self.enter(|s| s.run_timers()),
                Some(Mail::Post(b)) => self.enter(|s| s.mail(b)),
                Some(Mail::Heard(name, b)) => {
                    self.posts.spread(0, None, &name, &b);
                    self.enter(|s| s.heard(&name, b))
                }
                Some(Mail::Event(e)) => match e {
                    Event::Answer(job, r) => match self.calls.remove(&job) {
                        Some((n, _)) => self.enter(|s| s.answer(n, r)),
                        None => true,
                    },
                    Event::Wire(_, id, e) => self.enter(|s| s.wire(id, e)),
                    Event::Work(_, _, WorkEvent::Log(c, s)) => {
                        self.desk.tell(WorkEvent::Log(c, s));
                        true
                    }
                    Event::Work(_, id, WorkEvent::Heard(name, b)) => {
                        self.posts.spread(0, Some(id), &name, &b);
                        self.desk.tell(WorkEvent::Heard(name.clone(), b.clone()));
                        self.enter(|s| s.heard(&name, b))
                    }
                    Event::Work(_, id, e) => self.enter(|s| s.worked(id, e)),
                    _ => true,
                },
            };
            if !alive {
                return;
            }
            // İletiler sürekli gelse de zamanlayıcılar beklemez
            if self.script.next_timer() == Some(0) && !self.enter(|s| s.run_timers()) {
                return;
            }
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.calls.values().for_each(|c| c.1.store(true, Ordering::Relaxed));
    }
}

/// Worker'ın belgesi yoktur: boş ağaç
struct Blank {
    tree: Document,
    page: Page,
    motions: Motions,
    hub: Hub,
    mail: Arc<Mailbox>,
    home: Url,
}

impl Blank {
    /// Betik dosyasını bekleyerek indirir → (son adres, metin)
    fn fetch(&self, url: &Url) -> Result<(String, String), String> {
        let ask = betik::Ask::script(url.clone());
        let r = match betik::local(&ask) {
            Some(r) => r,
            None if !reachable(&self.home, &ask) => Err(format!("access to {url} is not allowed")),
            None => {
                let cancel = Cancel::default();
                let id = self.hub.ask(ask, cancel.clone());
                match self.mail.wait(None, |m| matches!(m, Mail::Event(Event::Answer(n, _)) if *n == id)) {
                    Some(Mail::Event(Event::Answer(_, r))) => r,
                    _ => {
                        cancel.store(true, Ordering::Relaxed);
                        Err(String::new())
                    }
                }
            }
        }?;
        if !(200..300).contains(&r.status) {
            return Err(format!("HTTP {}", r.status));
        }
        Ok((r.url.to_string(), charset(&r.body)))
    }
}

/// Worker betikleri her zaman UTF-8'dir.
fn charset(b: &[u8]) -> String {
    String::from_utf8_lossy(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(b)).into_owned()
}

impl View for Blank {
    fn tree(&self) -> &Document {
        &self.tree
    }
    fn tree_mut(&mut self) -> &mut Document {
        &mut self.tree
    }
    fn layout(&mut self) {}
    fn page(&self) -> &Page {
        &self.page
    }
    fn style(&self, _: NodeId) -> Option<Rc<Style>> {
        None
    }
    fn pseudo(&self, _: NodeId, _: bool) -> Option<Rc<Style>> {
        None
    }
    fn viewport(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
    fn zoom(&self) -> f32 {
        1.0
    }
    fn scroll(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
    fn set_scroll(&mut self, _: (f32, f32)) {}
    fn map(&self, _: usize) -> Map {
        Map::slide(0.0, 0.0)
    }
    fn layer_scroll(&self, _: NodeId) -> (f32, f32) {
        (0.0, 0.0)
    }
    fn set_layer_scroll(&mut self, _: NodeId, _: (f32, f32)) {}
    fn forget(&mut self, _: &[NodeId]) {}
    fn picture(&self, _: &str) -> Option<Option<(f32, f32)>> {
        Some(None)
    }
    fn bitmap(&mut self, _: &str) -> Option<(Rc<Image>, f32, f32)> {
        None
    }
    fn surfaces(&self) -> Surfaces {
        Default::default()
    }
    fn motions(&mut self) -> &mut Motions {
        &mut self.motions
    }
    fn cookie(&self) -> String {
        String::new()
    }
    fn set_cookie(&mut self, _: &str) {}
    fn dialog(&mut self, _: u32, _: &str, _: &str) -> Option<String> {
        None
    }
    fn import(&mut self, url: &Url) -> Result<(String, String), String> {
        self.fetch(url)
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}
