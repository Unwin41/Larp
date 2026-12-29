//! Belgenin dışarıyla bağları: öteki pencereler (`postMessage`), `Worker`,
//! `WebSocket` ve `EventSource`. Burada yalnızca istekler ([`Command`])
//! kurulur, gelen olaylar dağıtılır; bağlantıları ve iş parçacıklarını
//! tarayıcı tutar.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use js::{Obj, Value, Vm};
use larp::web::html::NodeId;
use larp::web::url::Url;

use super::dugum::{arg, node, with};
use super::{Command, Script, St, bytes, origin};

/// `<iframe>` öğesi → penceresinin numarası
pub type Frames = Rc<RefCell<BTreeMap<NodeId, u64>>>;

/// Yeni pencere numarası; bütün sekmelerde ve çerçevelerde tektir.
pub fn new_window() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Betik dünyasının yeri
#[derive(Default, Clone)]
pub struct Place {
    pub window: u64,
    /// Üstteki pencereler, içten dışa
    pub above: Vec<u64>,
    /// `window.name` ya da Worker'ın adı
    pub name: String,
    /// `sandbox`: kökeni hiçbir siteyle aynı sayılmaz
    pub opaque: bool,
    /// Worker'da: kökeni belirleyen adres (sahibinin belgesi)
    pub home: Option<Url>,
    /// Worker'da: doğru olunca betik durur
    pub stop: Option<Arc<AtomicBool>>,
}

/// `WebSocket` ve `EventSource` işleri
#[derive(Debug, Clone, PartialEq)]
pub enum Wire {
    /// Adres http(s) olarak verilir.
    Open {
        url: Url,
        protocols: Vec<String>,
    },
    Stream {
        url: Url,
        cookies: bool,
        /// `Last-Event-ID`
        last: String,
    },
    Text(String),
    Data(Vec<u8>),
    Close(u16, String),
}

#[derive(Debug, Clone)]
pub enum WireEvent {
    /// Seçilen alt protokol ya da olay akışının kökeni
    Open(String),
    Text(String),
    Data(Vec<u8>),
    /// Gönderilen bayt sayısı
    Sent(usize),
    /// Konsola yazılacak hata
    Note(String),
    /// Kapanış el sıkışması başladı
    Closing,
    Close {
        code: u16,
        reason: String,
        clean: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    Open {
        url: Url,
        module: bool,
        name: String,
        /// `blob:` adresinin metni
        text: Option<String>,
    },
    Post(Vec<u8>),
    Stop,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WorkEvent {
    Message(Vec<u8>),
    Error { text: String, file: String, line: u32 },
    /// Konsola yazdığı
    Log(char, String),
    /// `BroadcastChannel`
    Heard(String, Vec<u8>),
    /// `close()` ya da çökme
    End,
}

impl St {
    /// Belgenin kökeni; mühürlü çerçevede "null"
    pub fn origin(&self) -> String {
        if self.setup.place.opaque { "null".to_string() } else { origin(self.home()) }
    }

    fn home(&self) -> &Url {
        self.setup.place.home.as_ref().unwrap_or(&self.setup.url)
    }

    /// Belge ile aynı kökende mi
    pub fn at_home(&self, u: &Url) -> bool {
        !self.setup.place.opaque && u.same_origin(self.home())
    }
}

impl Script {
    pub fn wire(&mut self, id: u64, e: WireEvent) {
        let id = Value::Num(id as f64);
        match e {
            WireEvent::Note(s) => return self.state().log.push(('!', s)),
            WireEvent::Open(s) => self.hook("wire", &[id, "open".into(), Value::str(&s)]),
            WireEvent::Text(s) => self.hook("wire", &[id, "message".into(), Value::str(&s)]),
            WireEvent::Data(b) => {
                let b = bytes(&mut self.vm, b);
                self.hook("wire", &[id, "message".into(), b])
            }
            WireEvent::Sent(n) => self.hook("wire", &[id, "sent".into(), n.into()]),
            WireEvent::Closing => self.hook("wire", &[id, "closing".into()]),
            WireEvent::Close { code, reason, clean } => self.hook("wire", &[id, "close".into(), (code as usize).into(), Value::str(&reason), clean.into()]),
        };
    }

    /// Worker'dan gelen
    pub fn worked(&mut self, id: u64, e: WorkEvent) {
        let id = Value::Num(id as f64);
        match e {
            WorkEvent::Message(b) => {
                let b = bytes(&mut self.vm, b);
                self.hook("worker", &[id, "message".into(), b])
            }
            WorkEvent::Error { text, file, line } => self.hook("worker", &[id, "error".into(), Value::str(&text), Value::str(&file), (line as usize).into()]),
            WorkEvent::Log(c, s) => return self.state().log.push((c, s)),
            WorkEvent::Heard(name, b) => return self.heard(&name, b),
            WorkEvent::End => self.hook("worker", &[id, "end".into()]),
        };
    }

    /// Başka pencerenin `postMessage`'ı
    pub fn posted(&mut self, from: u64, origin: &str, b: Vec<u8>) {
        let b = bytes(&mut self.vm, b);
        self.hook("posted", &[Value::Num(from as f64), Value::str(origin), b]);
    }

    /// `BroadcastChannel`
    pub fn heard(&mut self, name: &str, b: Vec<u8>) {
        let b = bytes(&mut self.vm, b);
        self.hook("broadcast", &[Value::str(name), b]);
    }

    /// Worker'ın içinde: sahibinden gelen ileti
    pub fn mail(&mut self, b: Vec<u8>) {
        let b = bytes(&mut self.vm, b);
        self.hook("mail", &[b]);
    }

    /// Worker'ın ana betiği
    pub fn run_worker(&mut self, url: &str, text: &str) {
        if let Err(e) = self.vm.eval(url, text) {
            self.fail(e);
        }
        self.settle();
    }
}

pub fn install(vm: &mut Vm, o: Obj) {
    // (işlem, numara, …) → numara
    vm.method(o, "socket", 5, |vm, a| {
        let op = arg(vm, a, 0)?;
        let mut id = vm.to_num(&a.get(1))? as u64;
        let c = match op.as_str() {
            "open" | "stream" => {
                let t = arg(vm, a, 2)?;
                let Some(mut url) = Url::parse(&t) else { return Err(vm.type_error("invalid URL")) };
                id = with(vm, |s| {
                    s.next += 1;
                    s.next - 1
                });
                url.fragment = None;
                if op == "open" {
                    let list = a.get(3);
                    let mut protocols = Vec::new();
                    for p in vm.collect_iter(&list)? {
                        protocols.push(super::dugum::text(vm, &p)?);
                    }
                    Wire::Open { url, protocols }
                } else {
                    let last = arg(vm, a, 4)?;
                    let same = with(vm, |s| s.at_home(&url));
                    Wire::Stream { url, cookies: same || a.get(3).truthy(), last }
                }
            }
            "send" => match a.get(2) {
                Value::Str(s) => Wire::Text(s.to_string()),
                v => Wire::Data(vm.bytes_of(&v).unwrap_or_default().to_vec()),
            },
            _ => {
                let code = vm.to_num(&a.get(2))? as u16;
                Wire::Close(code, arg(vm, a, 3)?)
            }
        };
        with(vm, |s| s.out.push(Command::Wire(id, c)));
        Ok(Value::Num(id as f64))
    });
    vm.method(o, "worker", 6, |vm, a| {
        let op = arg(vm, a, 0)?;
        let mut id = vm.to_num(&a.get(1))? as u64;
        let w = match op.as_str() {
            "open" => {
                let t = arg(vm, a, 2)?;
                let Some(url) = Url::parse(&t) else { return Err(vm.type_error("invalid URL")) };
                let name = arg(vm, a, 4)?;
                let text = if a.get(5).is_nullish() { None } else { Some(arg(vm, a, 5)?) };
                id = with(vm, |s| {
                    s.next += 1;
                    s.next - 1
                });
                Work::Open { url, module: a.get(3).truthy(), name, text }
            }
            "post" => Work::Post(vm.bytes_of(&a.get(2)).unwrap_or_default().to_vec()),
            _ => Work::Stop,
        };
        with(vm, |s| s.out.push(Command::Work(id, w)));
        Ok(Value::Num(id as f64))
    });
    // Worker'ın içinden sahibine
    vm.method(o, "reply", 1, |vm, a| {
        let b = vm.bytes_of(&a.get(0)).unwrap_or_default().to_vec();
        with(vm, |s| s.out.push(Command::Reply(WorkEvent::Message(b))));
        Ok(Value::Undefined)
    });
    vm.method(o, "failed", 3, |vm, a| {
        let (text, file) = (arg(vm, a, 0)?, arg(vm, a, 1)?);
        let line = vm.to_num(&a.get(2))? as u32;
        with(vm, |s| s.out.push(Command::Reply(WorkEvent::Error { text, file, line })));
        Ok(Value::Undefined)
    });
    vm.method(o, "quit", 0, |vm, _| {
        with(vm, |s| s.out.push(Command::Reply(WorkEvent::End)));
        Ok(Value::Undefined)
    });
    // Betiği hemen indirip çalıştırır → hata metni ya da undefined
    vm.method(o, "importScript", 1, |vm, a| {
        let t = arg(vm, a, 0)?;
        let r = with(vm, |s| {
            let Some(u) = Url::parse(&t) else { return Err("invalid URL".to_string()) };
            s.view.as_mut().expect("sayfa").import(&u)
        });
        match r {
            Ok((name, text)) => {
                let f = vm.compile(&name, &text, false)?;
                let g = vm.global;
                vm.call(&f.into(), g.into(), &[])?;
                Ok(Value::Undefined)
            }
            Err(e) => Ok(Value::str(&e)),
        }
    });
    // (pencere, hedef köken, baytlar)
    vm.method(o, "post", 3, |vm, a| {
        let to = vm.to_num(&a.get(0))? as u64;
        let mut target = arg(vm, a, 1)?;
        let b = vm.bytes_of(&a.get(2)).unwrap_or_default().to_vec();
        with(vm, |s| {
            if target == "/" {
                target = s.origin();
            }
            s.out.push(Command::Post { to, target, bytes: b });
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "steer", 2, |vm, a| {
        let to = vm.to_num(&a.get(0))? as u64;
        let t = arg(vm, a, 1)?;
        if let Some(url) = Url::parse(&t) {
            with(vm, |s| s.out.push(Command::Steer(to, url)));
        }
        Ok(Value::Undefined)
    });
    vm.method(o, "broadcast", 2, |vm, a| {
        let name = arg(vm, a, 0)?;
        let b = vm.bytes_of(&a.get(1)).unwrap_or_default().to_vec();
        with(vm, |s| s.out.push(Command::Broadcast(name, b)));
        Ok(Value::Undefined)
    });
    // Çerçeve öğesinin penceresi
    vm.method(o, "frame", 1, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let id = with(vm, |s| {
            let f = s.view.as_ref().expect("sayfa").frames();
            *f.borrow_mut().entry(n).or_insert_with(new_window)
        });
        Ok(Value::Num(id as f64))
    });
    // Pencerenin bir üstü (ya da en üstü); bilinmiyorsa kendisi
    vm.method(o, "above", 2, |vm, a| {
        let id = vm.to_num(&a.get(0))? as u64;
        let top = a.get(1).truthy();
        let r = with(vm, |s| {
            let p = &s.setup.place;
            let chain: Vec<u64> = core::iter::once(p.window).chain(p.above.iter().copied()).collect();
            let last = chain[chain.len() - 1];
            match chain.iter().position(|&w| w == id) {
                _ if top => last,
                Some(i) => *chain.get(i + 1).unwrap_or(&last),
                // Kendi çerçevemiz
                None => p.window,
            }
        });
        Ok(Value::Num(r as f64))
    });
}
