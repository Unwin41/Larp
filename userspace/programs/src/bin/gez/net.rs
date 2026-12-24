//! gez'in ağ katmanı: HTTP/1.1 istekleri, TLS, yönlendirme, çerez, sıkıştırma.
//!
//! Bütün beklemeler iptal edilebilir: etkileşimli kipte Esc ya da Ctrl+C,
//! kopan bağlantılarda zaman aşımı.

use alloc::rc::Rc;
use core::cell::Cell;

use larp::http::{self, Body, Head, Io, Reader};
use larp::net::{Ip, TcpStream};
use larp::tls::{self, Client, Config, Session, client::Transport};
use larp::web::cookie::Jar;
use larp::web::url::Url;
use larp::{String, ToString, Vec, abi, deflate, format, io, thread, time};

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
    cancelled: Cell<bool>,
    timed_out: Cell<bool>,
}

impl Control {
    /// Bekleyen tuşları okur; Esc ya da Ctrl+C varsa iptal eder.
    fn check_keys(&self) {
        while self.interactive && !self.cancelled.get() && io::wait_readable(io::STDIN, Some(0)) {
            let mut b = [0u8; 32];
            match larp::sys::read(io::STDIN, &mut b) {
                // Ok tuşları da ESC ile başlar: yalnızca tek başına ESC
                Ok(n) if n > 0 => self.cancelled.set(b[..n].contains(&3) || b[..n] == [0x1b]),
                _ => self.cancelled.set(true),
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
            if self.ctl.cancelled.get() {
                return Err(());
            }
            if fds[0].revents != 0 {
                return self.s.read(buf).map_err(|_| ());
            }
            if time::uptime_ms() - start > IDLE_MS {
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

pub struct Net {
    pub jar: Jar,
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
}

fn env_proxy(https: bool) -> Option<String> {
    let names = if https { ["https_proxy", "HTTPS_PROXY"] } else { ["http_proxy", "HTTP_PROXY"] };
    names.iter().find_map(|n| larp::env::var(n).filter(|v| !v.is_empty()))
}

fn proxy_addr(p: &str) -> Result<(String, u16), Fail> {
    let full = if p.contains("://") { p.to_string() } else { format!("http://{p}") };
    match Url::parse(&full) {
        Some(u) if u.scheme == "http" => Ok((u.host.clone(), u.port_or_default())),
        _ => Err(format!("geçersiz vekil: {p} (http://ad:port bekleniyordu)").into()),
    }
}

impl Net {
    pub fn new(interactive: bool, insecure: bool, extra_roots: Option<&'static str>, proxy: Option<String>) -> Net {
        Net {
            jar: Jar::default(),
            ctl: Rc::new(Control { interactive, cancelled: Cell::new(false), timed_out: Cell::new(false) }),
            pool: None,
            insecure,
            extra_roots,
            trust: tls::trust_tag(extra_roots),
            proxy,
            checked: Vec::new(),
            security: String::new(),
        }
    }

    fn proxy_for(&self, https: bool) -> Result<Option<(String, u16)>, Fail> {
        self.proxy.clone().or_else(|| env_proxy(https)).map(|p| proxy_addr(&p)).transpose()
    }

    /// Kesintiye uğrayan işlemin nedeni
    fn failure(&self, msg: String) -> Fail {
        if self.ctl.cancelled.get() {
            Fail::Cancelled
        } else if self.ctl.timed_out.get() {
            Fail::Message("sunucu yanıt vermiyor (zaman aşımı)".to_string())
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
            if self.ctl.cancelled.get() {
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
        ui(&format!("{h} adresine bağlanılıyor…"));
        let name = h.clone();
        let res = self.background(IDLE_MS, move || {
            let ip: Ip = larp::net::resolve(&name).map_err(|e| larp::net::resolve_error(e).to_string())?;
            TcpStream::connect_ip(ip, p).map_err(|e| e.describe().to_string())
        })?;
        let s = match res {
            Some(Ok(s)) => s,
            Some(Err(e)) => return Err(format!("{h}: {e}").into()),
            None => return Err(format!("{h}: bağlantı zaman aşımına uğradı").into()),
        };
        let mut sock = Sock { s, ctl: self.ctl.clone() };
        if !https {
            self.security.clear();
            return Ok(Conn::Plain(sock));
        }
        if proxy.is_some() {
            self.tunnel(&mut sock, url)?;
        }
        ui(&format!("{}: güvenli bağlantı kuruluyor…", url.host));
        let t = self.handshake(sock, url)?;
        let revocation = if self.insecure || t.resumed { "" } else { self.revocation(&t, url)? };
        self.security = format!("{}, {}, sertifika: {}{}{revocation}", t.version(), t.suite_name(), t.peer_name, if t.resumed { ", oturum sürdürüldü" } else { "" });
        if self.insecure {
            self.security.push_str(" — SERTİFİKA DENETLENMEDİ (-k)");
        }
        Ok(Conn::Tls(t))
    }

    /// Vekilden CONNECT tüneli ister.
    fn tunnel(&self, sock: &mut Sock, url: &Url) -> Result<(), Fail> {
        let at = format!("{}:{}", url.host, url.port_or_default());
        let io_err = |_| self.failure("vekil bağlantıyı kapattı".to_string());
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
        let head = http::parse_head(&resp[..resp.len() - 4]).map_err(|e| Fail::Message(format!("vekil: {e}")))?;
        match head.status_line() {
            Some((_, 200..=299, _)) => Ok(()),
            _ => Err(format!("vekil tüneli reddetti: {}", head.first).into()),
        }
    }

    fn handshake(&self, sock: Sock, url: &Url) -> Result<Client<Sock>, Fail> {
        let mut roots = tls::load_roots(tls::ROOTS_PATH);
        if let Some(p) = self.extra_roots {
            roots.extend(tls::load_roots(p));
        }
        let mut probe = [0u8; 8];
        if !larp::crypto::random_bytes(&mut probe) {
            return Err("rastgele sayı üretilemedi".to_string().into());
        }
        let mut rng = |b: &mut [u8]| {
            if !larp::crypto::random_bytes(b) {
                panic!("gez: /dev/random okunamadı");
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
            return Ok(", OCSP: geçerli");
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
            Some(tls::Revocation::Revoked) => Err(format!("{}: sertifika iptal edilmiş (OCSP)", url.host).into()),
            Some(tls::Revocation::Good) => {
                self.checked.push(key);
                Ok(", OCSP: geçerli (sorgulandı)")
            }
            _ => {
                self.checked.push(key);
                Ok(", OCSP: denetlenemedi")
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
        self.ctl.cancelled.set(false);
        self.ctl.timed_out.set(false);
        let Request { mut url, mut body } = req;
        for _ in 0..=MAX_REDIRECTS {
            let r = self.request(&url, body.as_ref(), ui);
            if r.is_err() {
                self.pool = None;
            }
            let r = r?;
            let target = r.header("location").filter(|_| matches!(r.status, 301 | 302 | 303 | 307 | 308));
            let Some(loc) = target else { return Ok(r) };
            let mut next = url.join(loc).ok_or_else(|| Fail::Message(format!("geçersiz yönlendirme: {loc}")))?;
            // Uzak sayfa yerel dosyalara ya da iç sayfalara yönlendiremez
            if !next.is_http() {
                return Err(format!("izin verilmeyen yönlendirme: {next}").into());
            }
            next.fragment = next.fragment.or(url.fragment.take());
            if r.status == 303 || matches!(r.status, 301 | 302) {
                body = None;
            }
            ui(&format!("yönlendiriliyor: {next}"));
            url = next;
        }
        Err("çok fazla yönlendirme".to_string().into())
    }

    fn request(&mut self, url: &Url, body: Option<&(String, Vec<u8>)>, ui: &dyn Fn(&str)) -> Result<Response, Fail> {
        let https = url.scheme == "https";
        let key = format!("{}://{}", url.scheme, url.authority());
        // POST yeniden denenemez: boşta kapanmış olabilecek bağlantıya güvenilmez
        let mut reuse = body.is_none() && self.pool.as_ref().is_some_and(|p| p.key == key);
        let absolute = !https && self.proxy_for(false)?.is_some();
        let target = if absolute { format!("{key}{}", url.target()) } else { url.target() };
        let mut req = format!(
            "{} {target} HTTP/1.1\r\nHost: {}\r\nUser-Agent: gez/1.0 (Larp; metin)\r\nAccept: text/html,application/xhtml+xml,text/plain;q=0.9,image/png,image/jpeg,*/*;q=0.5\r\nAccept-Language: tr,en;q=0.5\r\nAccept-Encoding: gzip, deflate\r\n",
            if body.is_some() { "POST" } else { "GET" },
            url.authority(),
        );
        if let Some(c) = self.jar.header(url, time::unix_time()) {
            req.push_str(&format!("Cookie: {c}\r\n"));
        }
        if let Some((ty, b)) = body {
            req.push_str(&format!("Content-Type: {ty}\r\nContent-Length: {}\r\n", b.len()));
        }
        req.push_str("\r\n");
        let head = loop {
            if !reuse {
                self.close();
                let conn = self.connect(url, ui)?;
                self.pool = Some(Pool { key: key.clone(), port: url.port_or_default(), reader: Reader::new(conn) });
            }
            ui(&format!("{}: yanıt bekleniyor…", url.host));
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
                _ if reuse && !self.ctl.cancelled.get() && !self.ctl.timed_out.get() => {
                    reuse = false;
                    self.pool = None;
                }
                Ok(None) => return Err(self.failure(if sent { "sunucu yanıt vermeden kapattı" } else { "istek gönderilemedi" }.to_string())),
                Err(e) => return Err(self.failure(e.to_string())),
            }
        };
        self.receive(url, head, ui)
    }

    fn receive(&mut self, url: &Url, head: Head, ui: &dyn Fn(&str)) -> Result<Response, Fail> {
        let Some((version, status, reason)) = head.status_line().map(|(v, s, r)| (v.to_string(), s, r.to_string())) else {
            return Err("geçersiz HTTP yanıtı".to_string().into());
        };
        let now = time::unix_time();
        for (_, v) in head.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")) {
            self.jar.set(url, v, now);
        }
        let kind = http::response_body(&head, false).map_err(|e| Fail::Message(e.to_string()))?;
        let total = if let Body::Length(n) = kind { n } else { 0 };
        let mut data = Vec::new();
        let mut last = time::uptime_ms();
        let res = self.pool.as_mut().unwrap().reader.body(kind, MAX_BODY as u64, &mut |d| {
            data.extend_from_slice(d);
            let t = time::uptime_ms();
            if t - last > 200 {
                last = t;
                let kb = data.len() / 1024;
                ui(&if total > 0 { format!("{}: {kb} / {} KB (%{})  Esc: durdur", url.host, total / 1024, data.len() as u64 * 100 / total) } else { format!("{}: {kb} KB  Esc: durdur", url.host) });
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
            Err(http::Error::TooLarge) => return Err(format!("yanıt çok büyük (sınır {} MB); indirmek için: fetch -O {url}", MAX_BODY >> 20).into()),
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
                "gzip" | "x-gzip" => deflate::gunzip_limit(&data, MAX_BODY),
                "deflate" => deflate::zlib_decompress_limit(&data, MAX_BODY).or_else(|_| deflate::inflate_limit(&data, MAX_BODY).map(|r| r.0)),
                _ => return Err(format!("desteklenmeyen sıkıştırma: {c}").into()),
            };
            data = out.map_err(|e| self.failure(format!("sıkıştırılmış veri açılamadı: {e}")))?;
        }
        Ok(Response { url: url.clone(), status, reason, headers: head.headers, body: data, security: self.security.clone(), partial })
    }
}
