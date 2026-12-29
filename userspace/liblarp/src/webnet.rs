//! Web tarayıcılarının (`gez`, `tarayici`) ortak ağ katmanı: HTTP/1.1
//! istekleri, TLS, yönlendirme, çerez, sıkıştırma; yerel dosyalar, adres
//! çözme ve yer imleri.
//!
//! Bütün beklemeler iptal edilebilir: etkileşimli kipte Esc ya da Ctrl+C,
//! [`Net::fetch_with`] ile başka iş parçacığından; kopan bağlantılarda zaman
//! aşımı.

use crate::dil;
use alloc::rc::Rc;
use alloc::sync::Arc;
use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::http::{self, Body, Head, Io, Reader};
use crate::net::TcpStream;
use crate::tls::{self, Client, Config, Session, client::Transport};
use crate::web::cookie::Jar;
use crate::web::url::Url;
use crate::sync::Mutex;
use crate::web::url::{form_encode, parse_data};
use crate::{String, ToString, Vec, abi, brotli, deflate, env, format, fs, io, thread, time, ws};

/// En büyük yanıt (sıkıştırılmış ve açılmış hâli)
const MAX_BODY: usize = 32 << 20;
/// Sunucu bu kadar süre hiç veri göndermezse vazgeçilir
const IDLE_MS: u64 = 45_000;
const MAX_REDIRECTS: usize = 10;
/// İptal durumu sorgusuna tanınan süre
const OCSP_MS: u64 = 5_000;

/// Kullanıcının vazgeçip geçmediği; soketle paylaşılır.
struct Control {
    /// Klavye dinlensin mi (tam ekran kip)
    interactive: bool,
    cancelled: RefCell<Arc<AtomicBool>>,
    timed_out: Cell<bool>,
    /// Sunucunun susmasına izin var (olay akışları)
    patient: Cell<bool>,
}

impl Control {
    fn is_cancelled(&self) -> bool {
        self.cancelled.borrow().load(Ordering::Relaxed)
    }

    fn cancel(&self) {
        self.cancelled.borrow().store(true, Ordering::Relaxed);
    }

    /// Bekleyen tuşları okur; Esc ya da Ctrl+C varsa iptal eder.
    fn check_keys(&self) {
        while self.interactive && !self.is_cancelled() && io::wait_readable(io::STDIN, Some(0)) {
            let mut b = [0u8; 32];
            match crate::sys::read(io::STDIN, &mut b) {
                // Ok tuşları da ESC ile başlar: yalnızca tek başına ESC
                Ok(n) if n > 0 => {
                    if b[..n].contains(&3) || b[..n] == [0x1b] {
                        self.cancel();
                    }
                }
                _ => self.cancel(),
            }
        }
    }
}

/// İptal edilebilir TCP soketi
struct Sock {
    s: TcpStream,
    ctl: Rc<Control>,
}

impl Sock {
    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        let start = time::uptime_ms();
        loop {
            let mut fds = [abi::PollFd { fd: self.s.fd() as i32, events: abi::POLL_IN, revents: 0 }, abi::PollFd { fd: io::STDIN as i32, events: abi::POLL_IN, revents: 0 }];
            let n = if self.ctl.interactive { 2 } else { 1 };
            io::poll(&mut fds[..n], Some(500));
            if fds[1].revents != 0 {
                self.ctl.check_keys();
            }
            if self.ctl.is_cancelled() {
                return Err(());
            }
            if fds[0].revents != 0 {
                return self.s.read(buf).map_err(|_| ());
            }
            if time::uptime_ms() - start > IDLE_MS && !self.ctl.patient.get() {
                self.ctl.timed_out.set(true);
                return Err(());
            }
        }
    }
}

impl Transport for Sock {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        self.recv(buf)
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), ()> {
        self.s.write_all(data).map_err(|_| ())
    }
}

enum Conn {
    Plain(Sock),
    Tls(Client<Sock>),
}

impl Io for Conn {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        match self {
            Conn::Plain(s) => s.recv(buf),
            Conn::Tls(t) => t.read(buf).map_err(|_| ()),
        }
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), ()> {
        match self {
            Conn::Plain(s) => Transport::write_all(s, data),
            Conn::Tls(t) => t.write_all(data).map_err(|_| ()),
        }
    }
}

impl Conn {
    fn sock(&self) -> &Sock {
        match self {
            Conn::Plain(s) => s,
            Conn::Tls(t) => t.transport_ref(),
        }
    }
}

struct Pool {
    key: String,
    port: u16,
    reader: Reader<Conn>,
}

pub struct Request {
    pub url: Url,
    /// (içerik türü, gövde): POST
    pub body: Option<(String, Vec<u8>)>,
}

/// Sayfa betiklerinin isteklerindeki ayrıntılar
#[derive(Clone)]
pub struct Extra {
    /// Boşsa gövdeye göre GET ya da POST
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub cookies: bool,
}

impl Default for Extra {
    fn default() -> Extra {
        Extra { method: String::new(), headers: Vec::new(), cookies: true }
    }
}

pub struct Response {
    /// Yönlendirmelerden sonraki adres
    pub url: Url,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// TLS bilgisi; düz http'de boş
    pub security: String,
    /// Yanıt yarıda kesildi mi
    pub partial: bool,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

pub enum Fail {
    Cancelled,
    Message(String),
}

impl From<String> for Fail {
    fn from(s: String) -> Fail {
        Fail::Message(s)
    }
}

/// Geldikçe işlenen yanıt; `false` dönünce okuma biter.
pub enum Piece<'a> {
    Head(&'a Url, u16, &'a [(String, String)]),
    Data(&'a [u8]),
}

pub type Stream = Rc<dyn Fn(Piece) -> bool>;

pub struct Net {
    /// Aynı oturumun öteki iş parçacıklarıyla paylaşılır
    jar: Arc<Mutex<Jar>>,
    agent: &'static str,
    ctl: Rc<Control>,
    pool: Option<Pool>,
    insecure: bool,
    extra_roots: Option<&'static str>,
    trust: String,
    proxy: Option<String>,
    /// İptal denetiminden geçmiş sunucular (bu çalışmada)
    checked: Vec<String>,
    /// Son TLS bağlantısının açıklaması
    security: String,
    /// En büyük yanıt (bayt)
    pub limit: usize,
    /// Gelen bayt sayısı değiştikçe çağrılır
    pub on_data: Option<Rc<dyn Fn(usize)>>,
    /// Varsa yanıt gövdesi biriktirilmez, geldikçe buna verilir (bkz. [`Net::events`])
    stream: Option<Stream>,
}

fn env_proxy(https: bool) -> Option<String> {
    let names = if https { ["https_proxy", "HTTPS_PROXY"] } else { ["http_proxy", "HTTP_PROXY"] };
    names.iter().find_map(|n| crate::env::var(n).filter(|v| !v.is_empty()))
}

fn proxy_addr(p: &str) -> Result<(String, u16), Fail> {
    let full = if p.contains("://") { p.to_string() } else { format!("http://{p}") };
    match Url::parse(&full) {
        Some(u) if u.scheme == "http" => Ok((u.host.clone(), u.port_or_default())),
        _ => Err(dil!(format!("geçersiz vekil: {p} (http://ad:port bekleniyordu)" => "invalid proxy: {p} (expected http://name:port)")).into()),
    }
}

impl Net {
    pub fn new(interactive: bool, insecure: bool, extra_roots: Option<&'static str>, proxy: Option<String>) -> Net {
        Net {
            jar: Arc::default(),
            agent: "gez/1.0 (Larp; metin)",
            ctl: Rc::new(Control { interactive, cancelled: RefCell::default(), timed_out: Cell::new(false), patient: Cell::new(false) }),
            pool: None,
            insecure,
            extra_roots,
            trust: tls::trust_tag(extra_roots),
            proxy,
            checked: Vec::new(),
            security: String::new(),
            limit: MAX_BODY,
            on_data: None,
            stream: None,
        }
    }

    /// Etkileşimsiz ağ; `jar` aynı tarayıcının bütün iş parçacıklarında ortaktır.
    pub fn shared(jar: Arc<Mutex<Jar>>, agent: &'static str, insecure: bool, extra_roots: Option<&'static str>) -> Net {
        Net { jar, agent, ..Net::new(false, insecure, extra_roots, None) }
    }

    fn proxy_for(&self, https: bool) -> Result<Option<(String, u16)>, Fail> {
        self.proxy.clone().or_else(|| env_proxy(https)).map(|p| proxy_addr(&p)).transpose()
    }

    /// Kesintiye uğrayan işlemin nedeni
    fn failure(&self, msg: String) -> Fail {
        if self.ctl.is_cancelled() {
            Fail::Cancelled
        } else if self.ctl.timed_out.get() {
            Fail::Message(dil!("sunucu yanıt vermiyor (zaman aşımı)", "the server is not responding (timed out)").to_string())
        } else {
            Fail::Message(msg)
        }
    }

    /// Engelleyen işi ayrı iş parçacığında yapar; iptal edilirse beklemeyi bırakır.
    fn background<T: Send + 'static>(&self, limit_ms: u64, f: impl FnOnce() -> T + Send + 'static) -> Result<Option<T>, Fail> {
        let h = thread::spawn(f);
        let start = time::uptime_ms();
        let mut nap = 1;
        while !h.is_finished() {
            self.ctl.check_keys();
            if self.ctl.is_cancelled() {
                return Err(Fail::Cancelled);
            }
            if time::uptime_ms() - start > limit_ms {
                return Ok(None);
            }
            time::sleep_ms(nap);
            nap = (nap * 2).min(30);
        }
        Ok(Some(h.join()))
    }

    fn connect(&mut self, url: &Url, ui: &dyn Fn(&str)) -> Result<Conn, Fail> {
        let https = url.scheme == "https";
        let port = url.port_or_default();
        let proxy = self.proxy_for(https)?;
        let (h, p) = proxy.clone().unwrap_or((url.host.clone(), port));
        ui(&dil!(format!("{h} adresine bağlanılıyor…" => "connecting to {h}…")));
        let name = h.clone();
        let res = self.background(IDLE_MS, move || {
            let ips = crate::net::resolve_all(&name).map_err(|e| crate::net::resolve_error(e).to_string())?;
            TcpStream::connect_any(&ips, p).map_err(|e| e.describe().to_string())
        })?;
        let s = match res {
            Some(Ok(s)) => s,
            Some(Err(e)) => return Err(format!("{h}: {e}").into()),
            None => return Err(dil!(format!("{h}: bağlantı zaman aşımına uğradı" => "{h}: connection timed out")).into()),
        };
        let mut sock = Sock { s, ctl: self.ctl.clone() };
        if !https {
            self.security.clear();
            return Ok(Conn::Plain(sock));
        }
        if proxy.is_some() {
            self.tunnel(&mut sock, url)?;
        }
        ui(&dil!(format!("{}: güvenli bağlantı kuruluyor…" => "{}: setting up a secure connection…", url.host)));
        let t = self.handshake(sock, url)?;
        let revocation = if self.insecure || t.resumed { "" } else { self.revocation(&t, url)? };
        self.security = dil!(format!("{}, {}, sertifika: {}{}{revocation}" => "{}, {}, certificate: {}{}{revocation}", t.version(), t.suite_name(), t.peer_name, if t.resumed { dil!(", oturum sürdürüldü", ", session resumed") } else { "" }));
        if self.insecure {
            self.security.push_str(dil!(" — SERTİFİKA DENETLENMEDİ (-k)", " — CERTIFICATE NOT VERIFIED (-k)"));
        }
        Ok(Conn::Tls(t))
    }

    /// Vekilden CONNECT tüneli ister.
    fn tunnel(&self, sock: &mut Sock, url: &Url) -> Result<(), Fail> {
        let at = format!("{}:{}", url.host, url.port_or_default());
        let io_err = |_| self.failure(dil!("vekil bağlantıyı kapattı", "the proxy closed the connection").to_string());
        Transport::write_all(sock, format!("CONNECT {at} HTTP/1.1\r\nHost: {at}\r\n\r\n").as_bytes()).map_err(io_err)?;
        let mut resp = Vec::new();
        let mut b = [0u8; 1];
        while !resp.ends_with(b"\r\n\r\n") {
            // Tek tek: tünelin ilk TLS baytları yutulmasın
            if sock.recv(&mut b).map_err(io_err)? == 0 || resp.len() > 16 * 1024 {
                return Err(io_err(()));
            }
            resp.push(b[0]);
        }
        let head = http::parse_head(&resp[..resp.len() - 4]).map_err(|e| Fail::Message(dil!(format!("vekil: {e}" => "proxy: {e}"))))?;
        match head.status_line() {
            Some((_, 200..=299, _)) => Ok(()),
            _ => Err(dil!(format!("vekil tüneli reddetti: {}" => "the proxy refused the tunnel: {}", head.first)).into()),
        }
    }

    fn handshake(&self, sock: Sock, url: &Url) -> Result<Client<Sock>, Fail> {
        let mut roots = tls::load_roots(tls::ROOTS_PATH);
        if let Some(p) = self.extra_roots {
            roots.extend(tls::load_roots(p));
        }
        let mut probe = [0u8; 8];
        if !crate::crypto::random_bytes(&mut probe) {
            return Err(dil!("rastgele sayı üretilemedi", "could not generate random numbers").to_string().into());
        }
        let mut rng = |b: &mut [u8]| {
            if !crate::crypto::random_bytes(b) {
                dil!(panic!("/dev/random okunamadı" => "could not read /dev/random"));
            }
        };
        let session: Option<Session> = if self.insecure { None } else { tls::load_session(&url.host, url.port_or_default(), &self.trust) };
        let cfg = Config {
            server_name: &url.host,
            roots: &roots,
            now: time::unix_time(),
            verify: !self.insecure,
            suites: tls::Options::default().suites,
            alpn: Some("http/1.1"),
            session: session.as_ref(),
            client_auth: None,
            early_data: None,
        };
        Client::connect(sock, &cfg, &mut rng).map_err(|e| self.failure(format!("{}: {e}", url.host)))
    }

    /// Sertifika iptal denetimi; yanıtlayıcıya ulaşılamazsa bağlantı sürer.
    fn revocation(&mut self, t: &Client<Sock>, url: &Url) -> Result<&'static str, Fail> {
        if t.ocsp_good {
            return Ok(dil!(", OCSP: geçerli", ", OCSP: valid"));
        }
        let key = url.authority();
        if self.checked.contains(&key) {
            return Ok("");
        }
        let chain = t.chain.clone();
        let roots = self.extra_roots;
        let proxy = self.proxy_for(false)?;
        let r = self.background(OCSP_MS, move || tls::check_revocation(&chain, roots, proxy.as_ref().map(|(h, p)| (h.as_str(), *p))))?;
        match r {
            Some(tls::Revocation::Revoked) => Err(dil!(format!("{}: sertifika iptal edilmiş (OCSP)" => "{}: the certificate has been revoked (OCSP)", url.host)).into()),
            Some(tls::Revocation::Good) => {
                self.checked.push(key);
                Ok(dil!(", OCSP: geçerli (sorgulandı)", ", OCSP: valid (queried)"))
            }
            _ => {
                self.checked.push(key);
                Ok(dil!(", OCSP: denetlenemedi", ", OCSP: could not be checked"))
            }
        }
    }

    /// Boştaki bağlantıyı kapatır; TLS oturum biletini saklar.
    pub fn close(&mut self) {
        if let Some(mut p) = self.pool.take()
            && let Conn::Tls(t) = &mut p.reader.io
        {
            if let Some(s) = t.sessions.last()
                && !self.insecure
            {
                tls::save_session(s, p.port, &self.trust);
            }
            t.close();
        }
    }

    /// İsteği yapar ve yönlendirmeleri izler. `ui`: ilerleme iletileri.
    pub fn fetch(&mut self, req: Request, ui: &dyn Fn(&str)) -> Result<Response, Fail> {
        self.fetch_with(req, Arc::default(), ui)
    }

    /// [`Net::fetch`]; `cancel` doğru olunca vazgeçilir.
    pub fn fetch_with(&mut self, req: Request, cancel: Arc<AtomicBool>, ui: &dyn Fn(&str)) -> Result<Response, Fail> {
        self.exchange(req, Extra::default(), cancel, ui)
    }

    /// Yöntemi ve başlıkları seçilen istek. Gövdenin türü boşsa başlıklardadır.
    pub fn exchange(&mut self, req: Request, mut extra: Extra, cancel: Arc<AtomicBool>, ui: &dyn Fn(&str)) -> Result<Response, Fail> {
        let token = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
        if !extra.method.is_empty() && !token(&extra.method) {
            return Err(dil!("geçersiz istek yöntemi", "invalid request method").to_string().into());
        }
        extra.headers.retain(|(k, v)| token(k) && !v.chars().any(|c| c.is_control() && c != '\t'));
        *self.ctl.cancelled.borrow_mut() = cancel;
        self.ctl.timed_out.set(false);
        let Request { mut url, mut body } = req;
        for _ in 0..=MAX_REDIRECTS {
            let r = self.request(&url, body.as_ref(), &extra, ui);
            if r.is_err() {
                self.pool = None;
            }
            let r = r?;
            let target = r.header("location").filter(|_| matches!(r.status, 301 | 302 | 303 | 307 | 308));
            let Some(loc) = target else { return Ok(r) };
            let mut next = url.join(loc).ok_or_else(|| Fail::Message(dil!(format!("geçersiz yönlendirme: {loc}" => "invalid redirect: {loc}"))))?;
            // Uzak sayfa yerel dosyalara ya da iç sayfalara yönlendiremez
            if !next.is_http() {
                return Err(dil!(format!("izin verilmeyen yönlendirme: {next}" => "redirect not allowed: {next}")).into());
            }
            next.fragment = next.fragment.or(url.fragment.take());
            if r.status == 303 || matches!(r.status, 301 | 302) {
                body = None;
                if extra.method != "HEAD" {
                    extra.method.clear();
                }
                extra.headers.retain(|h| !h.0.eq_ignore_ascii_case("content-type"));
            }
            if !next.same_origin(&url) {
                extra.headers.retain(|h| !h.0.eq_ignore_ascii_case("authorization"));
            }
            ui(&dil!(format!("yönlendiriliyor: {next}" => "redirecting: {next}")));
            url = next;
        }
        Err(dil!("çok fazla yönlendirme", "too many redirects").to_string().into())
    }

    /// Yanıtı bitmesini beklemeden `f`'ye verir; sunucu uzun süre susabilir.
    pub fn events(&mut self, url: Url, extra: Extra, cancel: Arc<AtomicBool>, f: Stream) -> Result<(), Fail> {
        self.stream = Some(f);
        let r = self.exchange(Request { url, body: None }, extra, cancel, &|_| {});
        self.stream = None;
        self.ctl.patient.set(false);
        self.pool = None;
        r.map(|_| ())
    }

    /// WebSocket bağlantısı kurar. `url` http(s) adresidir (ws → http, wss → https).
    pub fn websocket(&mut self, url: &Url, origin: &str, protocols: &[String], cancel: Arc<AtomicBool>) -> Result<WebSocket, Fail> {
        *self.ctl.cancelled.borrow_mut() = cancel;
        self.ctl.timed_out.set(false);
        let mut key = [0u8; 16];
        if !crate::crypto::random_bytes(&mut key) {
            return Err(dil!("rastgele sayı üretilemedi", "could not generate random numbers").to_string().into());
        }
        let key = crate::ssh::wire::base64(&key);
        let mut conn = self.connect(url, &|_| {})?;
        if let Conn::Plain(s) = &mut conn
            && self.proxy_for(false)?.is_some()
        {
            self.tunnel(s, url)?;
        }
        let mut req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nOrigin: {origin}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n",
            url.target(),
            url.authority(),
            self.agent,
        );
        if !protocols.is_empty() {
            req.push_str(&format!("Sec-WebSocket-Protocol: {}\r\n", protocols.join(", ")));
        }
        if let Some(c) = self.jar.lock().header(url, time::unix_time()) {
            req.push_str(&format!("Cookie: {c}\r\n"));
        }
        req.push_str("\r\n");
        let mut r = Reader::new(conn);
        let closed = || dil!("sunucu yanıt vermeden kapattı", "the server closed the connection without responding").to_string();
        r.io.write_all(req.as_bytes()).map_err(|_| self.failure(closed()))?;
        let head = r.head(64 * 1024).map_err(|e| self.failure(e.to_string()))?.ok_or_else(|| self.failure(closed()))?;
        let now = time::unix_time();
        for (_, v) in head.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")) {
            self.jar.lock().set(url, v, now);
        }
        match head.status_line() {
            Some((_, 101, _)) => {}
            Some((_, s, _)) => return Err(dil!(format!("beklenmeyen yanıt kodu: {s}" => "unexpected response code: {s}")).into()),
            None => return Err(dil!("geçersiz HTTP yanıtı", "invalid HTTP response").to_string().into()),
        }
        let protocol = head.get("sec-websocket-protocol").unwrap_or("").trim().to_string();
        let good = head.has_token("upgrade", "websocket")
            && head.has_token("connection", "upgrade")
            && head.get("sec-websocket-accept").is_some_and(|a| a.trim() == ws::accept(&key))
            && head.get("sec-websocket-extensions").is_none_or(|e| e.trim().is_empty())
            && (protocol.is_empty() || protocols.contains(&protocol));
        if !good {
            return Err(dil!("sunucu WebSocket el sıkışmasını tamamlamadı", "the server did not complete the WebSocket handshake").to_string().into());
        }
        let (conn, rest) = r.into_parts();
        let mut decoder = ws::Decoder::default();
        decoder.feed(&rest);
        Ok(WebSocket { conn, decoder, protocol })
    }

    fn request(&mut self, url: &Url, body: Option<&(String, Vec<u8>)>, extra: &Extra, ui: &dyn Fn(&str)) -> Result<Response, Fail> {
        let https = url.scheme == "https";
        let key = format!("{}://{}", url.scheme, url.authority());
        // POST yeniden denenemez: boşta kapanmış olabilecek bağlantıya güvenilmez
        let method = if !extra.method.is_empty() { &extra.method } else if body.is_some() { "POST" } else { "GET" };
        let mut reuse = matches!(method, "GET" | "HEAD") && self.pool.as_ref().is_some_and(|p| p.key == key);
        let absolute = !https && self.proxy_for(false)?.is_some();
        let target = if absolute { format!("{key}{}", url.target()) } else { url.target() };
        let mut req = format!(
            "{} {target} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {}\r\nAccept-Encoding: {}\r\n",
            method,
            url.authority(),
            self.agent,
            // Geldikçe işlenen yanıt açılmaz
            if self.stream.is_some() { "identity" } else { "gzip, deflate, br" },
        );
        let fixed = [
            ("Accept", if extra.method.is_empty() { "text/html,application/xhtml+xml,text/plain;q=0.9,image/webp,image/png,image/jpeg,*/*;q=0.5" } else { "*/*" }),
            ("Accept-Language", dil!("tr,en;q=0.5", "en,tr;q=0.5")),
        ];
        for (k, v) in fixed.into_iter().filter(|f| !extra.headers.iter().any(|h| h.0.eq_ignore_ascii_case(f.0))).chain(extra.headers.iter().map(|h| (h.0.as_str(), h.1.as_str()))) {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if extra.cookies
            && let Some(c) = self.jar.lock().header(url, time::unix_time())
        {
            req.push_str(&format!("Cookie: {c}\r\n"));
        }
        if let Some((ty, b)) = body {
            if !ty.is_empty() {
                req.push_str(&format!("Content-Type: {ty}\r\n"));
            }
            req.push_str(&format!("Content-Length: {}\r\n", b.len()));
        } else if !matches!(method, "GET" | "HEAD" | "OPTIONS") {
            req.push_str("Content-Length: 0\r\n");
        }
        req.push_str("\r\n");
        let head = loop {
            if !reuse {
                self.close();
                let conn = self.connect(url, ui)?;
                self.pool = Some(Pool { key: key.clone(), port: url.port_or_default(), reader: Reader::new(conn) });
            }
            ui(&dil!(format!("{}: yanıt bekleniyor…" => "{}: waiting for a response…", url.host)));
            let r = &mut self.pool.as_mut().unwrap().reader;
            let sent = r.io.write_all(req.as_bytes()).is_ok() && body.is_none_or(|(_, b)| r.io.write_all(b).is_ok());
            // 1xx ara yanıtları atla
            let head = loop {
                match r.head(256 * 1024) {
                    Ok(Some(h)) if h.status_line().is_some_and(|s| (100..200).contains(&s.1)) => continue,
                    h => break h,
                }
            };
            match head {
                Ok(Some(h)) => break h,
                // Sunucu boştaki bağlantıyı kapatmış: bir kez yeni bağlantıyla dene
                _ if reuse && !self.ctl.is_cancelled() && !self.ctl.timed_out.get() => {
                    reuse = false;
                    self.pool = None;
                }
                Ok(None) => return Err(self.failure(if sent { dil!("sunucu yanıt vermeden kapattı", "the server closed the connection without responding") } else { dil!("istek gönderilemedi", "could not send the request") }.to_string())),
                Err(e) => return Err(self.failure(e.to_string())),
            }
        };
        self.receive(url, head, method == "HEAD", extra.cookies, ui)
    }

    fn receive(&mut self, url: &Url, head: Head, bodyless: bool, cookies: bool, ui: &dyn Fn(&str)) -> Result<Response, Fail> {
        let Some((version, status, reason)) = head.status_line().map(|(v, s, r)| (v.to_string(), s, r.to_string())) else {
            return Err(dil!("geçersiz HTTP yanıtı", "invalid HTTP response").to_string().into());
        };
        let now = time::unix_time();
        for (_, v) in head.headers.iter().filter(|(k, _)| cookies && k.eq_ignore_ascii_case("set-cookie")) {
            self.jar.lock().set(url, v, now);
        }
        let kind = http::response_body(&head, bodyless).map_err(|e| Fail::Message(e.to_string()))?;
        if let Some(f) = self.stream.clone()
            && !matches!(status, 301 | 302 | 303 | 307 | 308)
        {
            if f(Piece::Head(url, status, &head.headers)) {
                self.ctl.patient.set(true);
                let r = self.pool.as_mut().unwrap().reader.body(kind, u64::MAX, &mut |d| f(Piece::Data(d)));
                r.map_err(|e| self.failure(e.to_string()))?;
            }
            return Ok(Response { url: url.clone(), status, reason, headers: Vec::new(), body: Vec::new(), security: String::new(), partial: false });
        }
        let total = if let Body::Length(n) = kind { n } else { 0 };
        let mut data = Vec::new();
        let mut last = time::uptime_ms();
        let (max, on_data) = (self.limit, self.on_data.clone());
        let res = self.pool.as_mut().unwrap().reader.body(kind, max as u64, &mut |d| {
            data.extend_from_slice(d);
            let t = time::uptime_ms();
            if t - last > 200 {
                last = t;
                if let Some(f) = &on_data {
                    f(data.len());
                }
                let kb = data.len() / 1024;
                ui(&if total > 0 { dil!(format!("{}: {kb} / {} KB (%{})  Esc: durdur" => "{}: {kb} / {} KB ({}%)  Esc: stop", url.host, total / 1024, data.len() as u64 * 100 / total)) } else { dil!(format!("{}: {kb} KB  Esc: durdur" => "{}: {kb} KB  Esc: stop", url.host)) });
            }
            true
        });
        let mut partial = false;
        match res {
            Ok(_) => {
                if kind == Body::UntilClose || !http::keep_alive(&head, &version) {
                    self.close();
                }
            }
            Err(http::Error::TooLarge) => return Err(dil!(format!("yanıt çok büyük (sınır {} MB); indirmek için: fetch -O {url}" => "the response is too large (limit {} MB); to download it: fetch -O {url}", max >> 20)).into()),
            // Gelen kadarını göster
            Err(e) if data.is_empty() => return Err(self.failure(e.to_string())),
            Err(_) => {
                partial = true;
                self.pool = None;
            }
        }
        // Yarım sıkıştırılmış veri açılamaz
        let codings = head.get("content-encoding").unwrap_or("").to_ascii_lowercase();
        for c in codings.split(',').rev().map(str::trim).filter(|c| !c.is_empty() && *c != "identity") {
            if data.is_empty() {
                break;
            }
            let out = match c {
                "gzip" | "x-gzip" => deflate::gunzip_limit(&data, max),
                "br" => brotli::decompress_limit(&data, max),
                "deflate" => deflate::zlib_decompress_limit(&data, max).or_else(|_| deflate::inflate_limit(&data, max).map(|r| r.0)),
                _ => return Err(dil!(format!("desteklenmeyen sıkıştırma: {c}" => "unsupported compression: {c}")).into()),
            };
            data = out.map_err(|e| self.failure(dil!(format!("sıkıştırılmış veri açılamadı: {e}" => "could not decompress the data: {e}"))))?;
        }
        Ok(Response { url: url.clone(), status, reason, headers: head.headers, body: data, security: self.security.clone(), partial })
    }
}

/// Açık WebSocket bağlantısı. Hiçbir okuma, gelen veri yokken beklemez:
/// çağıran [`WebSocket::fd`]'yi yoklar.
pub struct WebSocket {
    conn: Conn,
    decoder: ws::Decoder,
    /// Sunucunun seçtiği alt protokol
    pub protocol: String,
}

impl WebSocket {
    pub fn fd(&self) -> usize {
        self.conn.sock().s.fd()
    }

    /// Büyük iletiler parça parça yazılır; bu sırada gelenler okunur, yoksa
    /// iki taraf da birbirinin okumasını bekleyebilirdi.
    pub fn send(&mut self, m: &ws::Message) -> Result<(), ()> {
        let mut mask = [0u8; 4];
        crate::crypto::random_bytes(&mut mask);
        for part in ws::encode(m, Some(mask)).chunks(4096) {
            loop {
                let mut fds = [abi::PollFd { fd: self.fd() as i32, events: abi::POLL_IN | abi::POLL_OUT, revents: 0 }];
                io::poll(&mut fds, Some(500));
                if self.conn.sock().ctl.is_cancelled() {
                    return Err(());
                }
                if (self.ready() || fds[0].revents & abi::POLL_IN != 0) && !self.fill() {
                    return Err(());
                }
                if fds[0].revents & abi::POLL_OUT != 0 {
                    break;
                }
            }
            self.conn.write_all(part)?;
        }
        Ok(())
    }

    /// Çözülmüş ileti; daha gelmediyse None, bozuksa kapanış kodu
    pub fn next(&mut self) -> Result<Option<ws::Message>, u16> {
        self.decoder.next()
    }

    /// Soketten okumadan işlenecek veri var mı
    pub fn ready(&self) -> bool {
        matches!(&self.conn, Conn::Tls(t) if t.ready())
    }

    /// `fd` okunabilirken çağrılır; bağlantı bittiyse false.
    pub fn fill(&mut self) -> bool {
        let mut buf = [0u8; 16384];
        loop {
            let n = match &mut self.conn {
                Conn::Plain(s) => match s.s.read(&mut buf) {
                    Ok(n) if n > 0 => n,
                    _ => return false,
                },
                Conn::Tls(t) => match t.read_record(&mut buf) {
                    Ok(Some(0)) | Err(_) => return false,
                    Ok(n) => n.unwrap_or(0),
                },
            };
            self.decoder.feed(&buf[..n]);
            if !self.ready() {
                return true;
            }
        }
    }

    pub fn close(&mut self) {
        if let Conn::Tls(t) = &mut self.conn {
            t.close();
        }
    }
}

// ───────────────────────────── Kaynaklar ─────────────────────────────

const SEARCH_URL: &str = "https://lite.duckduckgo.com/lite/?q=";

/// Gövdesi olan her kaynak (ağ, dosya, iç sayfa) buna çevrilir.
pub struct Raw {
    pub url: Url,
    pub content_type: String,
    pub body: Vec<u8>,
    /// Bilgi sayfasında gösterilecek ayrıntılar
    pub info: Vec<(String, String)>,
}

pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '&' => o.push_str("&amp;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
    }
    o
}

/// Dosya adından içerik türü
pub fn type_by_name(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" | "xhtml" => "text/html",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "bmp" => "image/bmp",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "svg" => "image/svg+xml",
        _ => "",
    }
}

/// Bildirilmemiş ya da genel bir türü içeriğe bakarak belirler.
pub fn sniff(declared: &str, data: &[u8]) -> String {
    let bare = declared.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !matches!(bare.as_str(), "" | "application/octet-stream" | "unknown/unknown" | "*/*") {
        return bare;
    }
    let ty = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
        "image/jpeg"
    } else if data.starts_with(b"GIF8") {
        "image/gif"
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else if data.starts_with(b"BM") && data.len() > 54 {
        "image/bmp"
    } else {
        let head = &data[..data.len().min(1024)];
        let start = String::from_utf8_lossy(head).trim_start_matches('\u{feff}').trim_start().to_ascii_lowercase();
        if ["<!doctype html", "<html", "<head", "<body", "<title", "<!--"].iter().any(|p| start.starts_with(p)) {
            "text/html"
        } else if head.iter().any(|&b| b == 0 || b < 9) {
            "application/octet-stream"
        } else {
            "text/plain"
        }
    };
    ty.to_string()
}

/// Kullanıcının yazdığını adrese çevirir; adres değilse arama yapar.
pub fn address(s: &str) -> Option<Url> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let local = s.starts_with("./") || s.starts_with("../") || s == "." || s == ".." || s.starts_with('~') || !s.contains("://") && fs::exists(s);
    if local && !s.starts_with('/') {
        let base = if s.starts_with('~') { env::var("HOME").unwrap_or_default() } else { env::current_dir().unwrap_or_default() };
        return Url::from_user(&fs::join(&base, s.trim_start_matches('~').trim_start_matches('/')));
    }
    Url::from_user(s).or_else(|| Url::parse(&format!("{SEARCH_URL}{}", form_encode(s))))
}

/// Ağ dışı adresleri de kapsayan yükleyici
pub fn load(net: &mut Net, req: Request, cancel: Arc<AtomicBool>, ui: &dyn Fn(&str)) -> Result<Raw, Fail> {
    let url = req.url.clone();
    match url.scheme.as_str() {
        "http" | "https" => {
            let r = net.fetch_with(req, cancel, ui)?;
            let mut info = Vec::new();
            info.push((dil!("Durum", "Status").to_string(), format!("{} {}", r.status, r.reason)));
            info.push((dil!("Güvenlik", "Security").to_string(), if r.url.scheme == "https" { r.security.clone() } else { dil!("yok (düz http)", "none (plain http)").to_string() }));
            if r.partial {
                info.push((dil!("Uyarı", "Warning").to_string(), dil!("yanıt yarıda kesildi, sayfa eksik", "the response was cut short, the page is incomplete").to_string()));
            }
            info.extend(r.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("set-cookie")).cloned());
            let content_type = r.header("content-type").unwrap_or("").to_string();
            let mut body = r.body;
            if body.is_empty() {
                body = dil!(format!("<title>{0} {1}</title><h1>{0} {1}</h1><p>Sunucu boş yanıt verdi." => "<title>{0} {1}</title><h1>{0} {1}</h1><p>The server sent an empty response.", r.status, escape(&r.reason))).into_bytes();
                return Ok(Raw { url: r.url, content_type: "text/html; charset=utf-8".to_string(), body, info });
            }
            Ok(Raw { url: r.url, content_type, body, info })
        }
        "file" => Ok(read_file(&url)?),
        "data" => {
            let (content_type, body) = parse_data(&url.path).ok_or_else(|| dil!("bozuk data: adresi", "corrupt data: address").to_string())?;
            Ok(Raw { url, content_type, body, info: Vec::new() })
        }
        s => Err(dil!(format!("desteklenmeyen adres türü: {s}:" => "unsupported address type: {s}:")).into()),
    }
}

/// `file:` adresini okur; dizinler için liste üretir.
pub fn read_file(url: &Url) -> Result<Raw, String> {
    let path = url.file_path();
    let err = |e: crate::Error| format!("{path}: {e}");
    if fs::is_dir(&path) {
        let mut entries = fs::read_dir(&path).map_err(err)?;
        entries.retain(|e| e.name != "." && e.name != "..");
        entries.sort_by(|a, b| b.is_dir().cmp(&a.is_dir()).then_with(|| a.name.cmp(&b.name)));
        let mut h = format!("<title>{0}</title><h1>{0}</h1><table>", escape(&path));
        let mut row = |full: &str, name: &str, size: &str| {
            let href = Url::from_user(full).map(|u| u.to_string()).unwrap_or_default();
            h.push_str(&format!("<tr><td><a href=\"{}\">{}</a><td align=right>{size}", escape(&href), escape(name)));
        };
        if path != "/" {
            row(&fs::join(&path, ".."), "../", "");
        }
        for e in &entries {
            let full = fs::join(&path, &e.name);
            if e.is_dir() {
                row(&full, &format!("{}/", e.name), dil!("dizin", "directory"));
            } else {
                row(&full, &e.name, &fs::metadata(&full).map(|m| dil!(format!("{} bayt" => "{} bytes", m.size))).unwrap_or_default());
            }
        }
        h.push_str("</table>");
        return Ok(Raw { url: url.clone(), content_type: "text/html; charset=utf-8".to_string(), body: h.into_bytes(), info: Vec::new() });
    }
    let size = fs::metadata(&path).map_err(err)?.size;
    if size > 32 << 20 {
        return Err(dil!(format!("{path}: dosya çok büyük" => "{path}: file too large")));
    }
    let body = fs::read(&path).map_err(err)?;
    Ok(Raw { url: url.clone(), content_type: type_by_name(&path).to_string(), body, info: Vec::new() })
}

// ───────────────────────────── Yer imleri ─────────────────────────────

fn dir() -> Option<String> {
    env::var("HOME").map(|h| fs::join(&h, ".gez"))
}

/// (adres, başlık)
pub fn bookmarks() -> Vec<(String, String)> {
    let text = dir().and_then(|d| fs::read_to_string(&fs::join(&d, "yerimleri")).ok()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('\t')).map(|(u, t)| (u.to_string(), t.to_string())).collect()
}

pub fn save_bookmarks(v: &[(String, String)]) -> Result<(), String> {
    let d = dir().ok_or(dil!("HOME tanımlı değil", "HOME is not set"))?;
    if !fs::is_dir(&d) {
        fs::create_dir(&d).map_err(|e| format!("{d}: {e}"))?;
    }
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let text: String = v.iter().map(|(u, t)| format!("{}\t{}\n", clean(u), clean(t))).collect();
    let p = fs::join(&d, "yerimleri");
    crate::users::write_private(&p, text.as_bytes()).map_err(|e| format!("{p}: {e}"))
}
