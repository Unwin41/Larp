//! Arka plan yükleyicileri: her biri kendi bağlantısını tutan birkaç iş
//! parçacığı sayfa, stil ve resimleri indirir; resimler de orada çözülür.
//!
//! Biten iş bir boruya yazılan baytla pencere döngüsünü uyandırır.

use larp::dil;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

use gui::image::{self, Animation, Image};
use gui::svg;
use gui::ttf::Face;
use larp::fs::{self, File};
use larp::sync::{Condvar, Mutex};
use larp::thread::Builder;
use larp::web::cookie::Jar;
use larp::web::html::{self, Document};
use larp::web::{charset, url::Url};
use larp::webnet::{Extra, Fail, Net, Raw, Request, load, sniff};
use larp::{String, ToString, Vec};

use crate::betik::{Answer, Ask};

const WORKERS: usize = 6;
/// TLS ve resim çözme için yığın
const STACK: usize = 1 << 20;
/// Bundan geniş ya da uzun resimler küçültülerek saklanır
const MAX_SIDE: i32 = 2048;
pub const AGENT: &str = "Mozilla/5.0 (Larp x86_64) tarayici/1.0";

pub type Cancel = Arc<AtomicBool>;

/// Çözülmüş resim
pub enum Loaded {
    Bitmap { img: Image, w: i32, h: i32 },
    /// Hareketli resim
    Movie(Animation, i32, i32),
    Vector(Document),
}

/// Resim verisini çözer.
pub fn decode(data: &[u8]) -> Option<Loaded> {
    match image::frames(data) {
        // Kareler küçültülmüş olabilir: doğal boyut ilk karenin kendisinden
        Ok(a) if a.frames.len() > 1 => {
            let f = image::decode(data).ok()?;
            Some(Loaded::Movie(a, f.w, f.h))
        }
        Ok(mut a) => {
            let img = a.frames.pop()?.0;
            let (w, h) = (img.w, img.h);
            let side = w.max(h);
            let img = if side > MAX_SIDE { img.scaled((w as i64 * MAX_SIDE as i64 / side as i64).max(1) as i32, (h as i64 * MAX_SIDE as i64 / side as i64).max(1) as i32) } else { img };
            Some(Loaded::Bitmap { img, w, h })
        }
        Err(_) => {
            let head = String::from_utf8_lossy(&data[..data.len().min(2048)]).into_owned();
            if !head.contains("<svg") && !head.contains("<?xml") {
                return None;
            }
            let doc = html::parse(&charset::decode(data, None, true));
            svg::root(&doc).map(|_| Loaded::Vector(doc))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Sayfa ya da indirme: sıranın önüne geçer
    Page,
    Sheet,
    Picture,
    Font,
    /// Betik dosyası ya da `fetch`
    Data,
}

struct Job {
    id: u64,
    kind: Kind,
    req: Request,
    extra: Extra,
    cancel: Cancel,
}

pub enum Event {
    Status(u64, String),
    Page(u64, Result<Raw, Fail>),
    /// Stil metni; adresler mutlaklaştırılmamıştır
    Sheet(u64, Option<(Url, String)>),
    Picture(u64, Option<Loaded>),
    Font(u64, Option<Face>),
    Answer(u64, Result<Answer, String>),
}

struct Shared {
    jobs: Mutex<VecDeque<Job>>,
    ready: Condvar,
    out: Mutex<Vec<Event>>,
    wake: File,
}

impl Shared {
    fn send(&self, e: Event) {
        let mut out = self.out.lock();
        out.push(e);
        // Boruda en çok bir bayt bekler
        if out.len() == 1 {
            let _ = self.wake.write(&[1]);
        }
    }
}

pub struct Loader {
    shared: Arc<Shared>,
    wake: File,
    next: u64,
    pub jar: Arc<Mutex<Jar>>,
}

impl Loader {
    pub fn new(insecure: bool, roots: Option<&'static str>) -> Result<Loader, String> {
        let err = |e: larp::Error| e.to_string();
        let (wake, tx) = fs::pipe().map_err(err)?;
        let shared = Arc::new(Shared { jobs: Mutex::new(VecDeque::new()), ready: Condvar::new(), out: Mutex::new(Vec::new()), wake: tx });
        let jar: Arc<Mutex<Jar>> = Arc::default();
        for _ in 0..WORKERS {
            let (shared, jar) = (shared.clone(), jar.clone());
            Builder::new().stack_size(STACK).spawn(move || work(&shared, Net::shared(jar, AGENT, insecure, roots))).map_err(err)?;
        }
        Ok(Loader { shared, wake, next: 1, jar })
    }

    pub fn fd(&self) -> usize {
        self.wake.fd()
    }

    pub fn start(&mut self, kind: Kind, req: Request, cancel: Cancel) -> u64 {
        self.queue(kind, req, Extra::default(), cancel)
    }

    /// Betiğin isteği
    pub fn ask(&mut self, ask: Ask, cancel: Cancel) -> u64 {
        let extra = Extra { method: ask.method, headers: ask.headers, cookies: ask.cookies };
        self.queue(Kind::Data, Request { url: ask.url, body: ask.body.map(|b| (String::new(), b)) }, extra, cancel)
    }

    fn queue(&mut self, kind: Kind, req: Request, extra: Extra, cancel: Cancel) -> u64 {
        let id = self.next;
        self.next += 1;
        let job = Job { id, kind, req, extra, cancel };
        let mut jobs = self.shared.jobs.lock();
        match kind {
            Kind::Page => jobs.push_front(job),
            Kind::Sheet | Kind::Font | Kind::Data => {
                let at = jobs.iter().position(|j| j.kind == Kind::Picture).unwrap_or(jobs.len());
                jobs.insert(at, job);
            }
            Kind::Picture => jobs.push_back(job),
        }
        drop(jobs);
        self.shared.ready.notify_one();
        id
    }

    /// Biten işler; `fd` okunabilir olunca çağrılır.
    pub fn take(&mut self) -> Vec<Event> {
        let mut b = [0u8; 16];
        let mut out = self.shared.out.lock();
        if !out.is_empty() {
            let _ = self.wake.read(&mut b);
        }
        core::mem::take(&mut *out)
    }
}

fn work(s: &Shared, mut net: Net) {
    loop {
        let job = {
            let mut jobs = s.ready.wait_while(s.jobs.lock(), |j| j.is_empty());
            jobs.pop_front()
        };
        let Some(Job { id, kind, req, extra, cancel }) = job else { continue };
        if kind == Kind::Data {
            s.send(Event::Answer(id, fetch(&mut net, req, extra, cancel)));
            continue;
        }
        let result = if cancel.load(Ordering::Relaxed) {
            Err(Fail::Cancelled)
        } else {
            load(&mut net, req, cancel, &|m| {
                if kind == Kind::Page {
                    s.send(Event::Status(id, m.to_string()));
                }
            })
        };
        let good = |r: Result<Raw, Fail>| r.ok().filter(|r| r.info.first().is_none_or(|(k, v)| k != dil!("Durum", "Status") || v.starts_with('2')));
        s.send(match kind {
            Kind::Page => Event::Page(id, result),
            Kind::Sheet => Event::Sheet(
                id,
                good(result).filter(|r| sniff(&r.content_type, &r.body) != "text/html").map(|r| {
                    let css = charset::decode(&r.body, charset::from_content_type(&r.content_type), false);
                    (r.url, css)
                }),
            ),
            Kind::Font => Event::Font(id, good(result).and_then(|r| Face::parse(r.body))),
            Kind::Picture | Kind::Data => Event::Picture(id, good(result).and_then(|r| decode(&r.body))),
        });
    }
}

fn fetch(net: &mut Net, req: Request, extra: Extra, cancel: Cancel) -> Result<Answer, String> {
    let why = |f| match f {
        Fail::Cancelled => String::new(),
        Fail::Message(m) => m,
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(String::new());
    }
    if !req.url.is_http() {
        let r = load(net, req, cancel, &|_| {}).map_err(why)?;
        let headers = alloc::vec![("content-type".to_string(), r.content_type)];
        return Ok(Answer { status: 200, reason: "OK".to_string(), url: r.url, headers, body: r.body });
    }
    let r = net.exchange(req, extra, cancel, &|_| {}).map_err(why)?;
    let headers = r.headers.into_iter().filter(|h| !h.0.to_ascii_lowercase().starts_with("set-cookie")).map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
    Ok(Answer { status: r.status, reason: r.reason, url: r.url, headers, body: r.body })
}
