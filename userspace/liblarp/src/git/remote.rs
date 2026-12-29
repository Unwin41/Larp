//! Uzak depolarla konuşma: paket satırları, HTTP ve SSH taşıması, istemci ve
//! sunucu (`upload-pack`, `receive-pack`) yanları. Protokol sürümü 0.

use super::MAX_PACK;
use super::object::{Commit, Id, Kind, Res};
use super::os::{self, Http, Remote};
use super::pack;
use super::repo::{Repo, join, valid_ref};
use super::ui::{Progress, clean};
use crate::dil;
use crate::ssh::wire::base64;
use crate::web::url::percent_decode;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

const AGENT: &str = "agent=git/larp";

/// `+refs/heads/*:refs/remotes/origin/*`
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub force: bool,
    pub src: String,
    pub dst: String,
}

impl Spec {
    pub fn parse(s: &str) -> Option<Spec> {
        let force = s.starts_with('+');
        let s = s.strip_prefix('+').unwrap_or(s);
        let (src, dst) = s.split_once(':').unwrap_or((s, ""));
        (src.matches('*').count() <= 1 && (dst.is_empty() || src.contains('*') == dst.contains('*'))).then(|| Spec { force, src: src.into(), dst: dst.into() })
    }

    /// Kaynak adın hedefteki karşılığı
    pub fn map(&self, name: &str) -> Option<String> {
        match self.src.split_once('*') {
            None => (self.src == name).then(|| self.dst.clone()),
            Some((a, b)) => {
                let mid = name.strip_prefix(a)?.strip_suffix(b)?;
                Some(self.dst.replacen('*', mid, 1))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Http(String),
    Ssh { user: Option<String>, host: String, port: u16, path: String },
    Local(String),
}

impl Place {
    pub fn parse(s: &str) -> Res<Place> {
        let bad = || dil!(format!("geçersiz adres: {s}" => "invalid address: {s}"));
        if s.starts_with("http://") || s.starts_with("https://") {
            return Ok(Place::Http(s.trim_end_matches('/').into()));
        }
        let place = if let Some(r) = s.strip_prefix("ssh://").or_else(|| s.strip_prefix("git+ssh://")) {
            let (auth, path) = r.split_at(r.find('/').ok_or_else(bad)?);
            let (user, hp) = auth.rsplit_once('@').map_or((None, auth), |(u, h)| (Some(u.to_string()), h));
            let (host, port) = match hp.rsplit_once(':').filter(|(h, _)| !h.contains(':') || h.ends_with(']')) {
                Some((h, p)) => (h, p.parse().map_err(|_| bad())?),
                None => (hp, 22),
            };
            // `/~/proje` ev dizinine göredir
            let path = if path.starts_with("/~") { &path[1..] } else { path };
            Place::Ssh { user, host: host.into(), port, path: path.into() }
        } else if let Some(p) = s.strip_prefix("file://") {
            return Ok(Place::Local(p.into()));
        } else if s.contains("://") {
            return Err(dil!(format!("desteklenmeyen adres türü: {s}" => "unsupported address type: {s}")));
        } else {
            // `kullanıcı@sunucu:yol`; ilk `:`den önce `/` varsa yerel yoldur
            let colon = match s.find(']') {
                Some(n) if s.rsplit('@').next().is_some_and(|h| h.starts_with('[')) => s[n..].find(':').map(|k| n + k),
                _ => s.find(':'),
            };
            match colon.filter(|&n| !s[..n].contains('/')) {
                None => return Ok(Place::Local(s.into())),
                Some(n) => {
                    let (user, host) = s[..n].rsplit_once('@').map_or((None, &s[..n]), |(u, h)| (Some(u.to_string()), h));
                    Place::Ssh { user, host: host.into(), port: 22, path: s[n + 1..].into() }
                }
            }
        };
        // `-` ile başlayan ad, bir programa seçenek olarak gitmesin
        match &place {
            Place::Ssh { user, host, path, .. }
                if host.is_empty() || host.starts_with('-') || path.is_empty() || path.starts_with('-') || user.as_ref().is_some_and(|u| u.starts_with('-')) =>
            {
                Err(bad())
            }
            _ => Ok(place),
        }
    }
}

/// Kullanıcı adı ve parola olmadan gösterim (git gibi)
pub fn public_url(u: &str) -> String {
    if let Some((scheme, r)) = u.split_once("://") {
        let end = r.find('/').unwrap_or(r.len());
        return r[..end].rfind('@').map_or(u.into(), |n| format!("{scheme}://{}", &r[n + 1..]));
    }
    match u.split_once('@') {
        Some((who, r)) if !who.contains('/') && r.contains(':') => r.into(),
        _ => u.into(),
    }
}

// ───────────────────────────── Paket satırları ─────────────────────────────

pub fn pkt(out: &mut Vec<u8>, d: &[u8]) {
    out.extend_from_slice(format!("{:04x}", d.len() + 4).as_bytes());
    out.extend_from_slice(d);
}

fn pkt_str(out: &mut Vec<u8>, s: &str) {
    pkt(out, s.as_bytes());
}

const FLUSH: &[u8] = b"0000";

enum Source {
    Done,
    Ssh(Remote),
    Stdin,
}

/// Karşıdan gelen baytlar
pub struct Input {
    buf: Vec<u8>,
    at: usize,
    src: Source,
}

impl Input {
    fn from(buf: Vec<u8>) -> Input {
        Input { buf, at: 0, src: Source::Done }
    }

    /// En az `n` bayt birikene dek okur; kaç bayt olduğu döner.
    fn fill(&mut self, n: usize) -> Res<usize> {
        while self.buf.len() - self.at < n {
            if self.at > 1 << 16 {
                self.buf.drain(..self.at);
                self.at = 0;
            }
            let mut b = alloc::vec![0; 32 << 10];
            let k = match &mut self.src {
                Source::Done => 0,
                Source::Ssh(r) => r.read(&mut b)?,
                Source::Stdin => os::stdin(&mut b),
            };
            if k == 0 {
                break;
            }
            self.buf.extend_from_slice(&b[..k]);
        }
        Ok(self.buf.len() - self.at)
    }

    fn cut() -> String {
        dil!("uzak yan beklenmedik biçimde kapandı", "the remote end hung up unexpectedly").into()
    }

    fn take(&mut self, n: usize) -> Res<Vec<u8>> {
        if self.fill(n)? < n {
            return Err(Self::cut());
        }
        let v = self.buf[self.at..self.at + n].to_vec();
        self.at += n;
        Ok(v)
    }

    /// Bir paket satırı; None: ayraç (0000)
    fn line(&mut self) -> Res<Option<Vec<u8>>> {
        let h = self.take(4)?;
        let n = core::str::from_utf8(&h).ok().and_then(|h| usize::from_str_radix(h, 16).ok());
        match n {
            Some(0) => Ok(None),
            Some(n) if n >= 4 => self.take(n - 4).map(Some),
            _ => {
                // SSH kabuğunun yazdığı bir ileti olabilir
                let _ = self.fill(200);
                let rest: String = String::from_utf8_lossy(&self.buf[self.at..self.buf.len().min(self.at + 200)]).into();
                Err(dil!(format!("uzak yan git konuşmuyor: {}" => "the remote end does not speak git: {}", clean(&(String::from_utf8_lossy(&h) + rest.as_str())).trim())))
            }
        }
    }

    fn text(&mut self) -> Res<Option<String>> {
        Ok(self.line()?.map(|l| String::from_utf8_lossy(&l).trim_end_matches('\n').to_string()))
    }

    /// Sona kadar
    fn rest(&mut self) -> Res<Vec<u8>> {
        loop {
            let n = self.buf.len() - self.at;
            if n > MAX_PACK {
                return Err(dil!("gelen veri çok büyük", "too much data received").into());
            }
            if self.fill(n + 1)? == n {
                break;
            }
        }
        let v = self.buf.split_off(self.at);
        self.buf.clear();
        self.at = 0;
        Ok(v)
    }
}

/// Uzak yanın sunduğu adlar
#[derive(Default, Debug)]
pub struct Advert {
    pub refs: BTreeMap<String, Id>,
    /// Açıklamalı etiketlerin gösterdiği işlemeler
    pub peeled: BTreeMap<String, Id>,
    pub caps: Vec<String>,
    pub shallow: BTreeSet<Id>,
}

impl Advert {
    fn read(i: &mut Input) -> Res<Advert> {
        let mut a = Advert::default();
        let mut first = true;
        while let Some(l) = i.text()? {
            if let Some(e) = l.strip_prefix("ERR ") {
                return Err(clean(e));
            }
            // HTTP'de önce hizmetin adı ve bir ayraç gelir
            if first && l.starts_with("# service=") {
                i.line()?;
                continue;
            }
            let (l, caps) = l.split_once('\0').map_or((l.as_str(), None), |(l, c)| (l, Some(c)));
            if first {
                a.caps = caps.unwrap_or("").split_whitespace().map(String::from).collect();
                first = false;
            }
            if let Some(s) = l.strip_prefix("shallow ") {
                a.shallow.extend(Id::parse(s));
                continue;
            }
            let Some((id, name)) = l.split_once(' ').and_then(|(i, n)| Some((Id::parse(i)?, n))) else {
                return Err(dil!("anlaşılmayan yanıt", "the response was not understood").into());
            };
            if let Some(n) = name.strip_suffix("^{}") {
                if n != "capabilities" {
                    a.peeled.insert(n.into(), id);
                }
            } else if name == "HEAD" || name.starts_with("refs/") && valid_ref(name) {
                a.refs.insert(name.into(), id);
            }
        }
        Ok(a)
    }

    pub fn has(&self, cap: &str) -> bool {
        self.caps.iter().any(|c| c == cap)
    }

    /// Uzak deponun geçerli dalı
    pub fn head(&self) -> Option<String> {
        if let Some(t) = self.caps.iter().find_map(|c| c.strip_prefix("symref=HEAD:")) {
            return Some(t.into()).filter(|t: &String| valid_ref(t));
        }
        let id = self.refs.get("HEAD")?;
        let same = |n: &&String| n.starts_with("refs/heads/") && self.refs[*n] == *id;
        ["refs/heads/main", "refs/heads/master"].iter().map(|s| s.to_string()).find(|n| self.refs.get(n) == Some(id)).or_else(|| self.refs.keys().find(same).cloned())
    }
}

// ───────────────────────────── İstemci ─────────────────────────────

enum Link {
    Http { http: Http, base: String, auth: Option<String> },
    Ssh(Input),
    Local(Repo),
}

pub struct Client {
    link: Link,
    service: &'static str,
    pub advert: Advert,
    bar: Rc<Progress>,
}

/// Kabuğa verilecek yol: `'` ile sarılır.
fn shell_quote(p: &str) -> String {
    format!("'{}'", p.replace('\'', "'\\''"))
}

/// `https://kullanıcı:parola@sunucu/…` → (adres, kimlik)
fn split_auth(url: &str) -> (String, Option<(String, String)>) {
    let Some((scheme, r)) = url.split_once("://") else { return (url.into(), None) };
    let end = r.find('/').unwrap_or(r.len());
    let Some(n) = r[..end].rfind('@') else { return (url.into(), None) };
    let (u, p) = r[..n].split_once(':').unwrap_or((&r[..n], ""));
    let dec = |s: &str| String::from_utf8_lossy(&percent_decode(s)).into_owned();
    (format!("{scheme}://{}", &r[n + 1..]), Some((dec(u), dec(p))))
}

fn site(url: &str) -> &str {
    let from = url.find("://").map_or(0, |n| n + 3);
    &url[..url[from..].find('/').map_or(url.len(), |n| from + n)]
}

/// `~/.git-credentials`: satır başına bir adres
fn saved_login(url: &str, user: Option<&str>) -> Option<(String, String)> {
    let d = os::read(&join(&os::home(), ".git-credentials")).ok()?;
    String::from_utf8_lossy(&d).lines().find_map(|l| {
        let (u, a) = split_auth(l.trim());
        a.filter(|a| site(&u) == site(url) && !a.1.is_empty() && user.is_none_or(|n| n == a.0))
    })
}

fn save_login(url: &str, a: &(String, String)) {
    let enc = |s: &str| -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect() };
    let f = join(&os::home(), ".git-credentials");
    let Some((scheme, host)) = site(url).split_once("://") else { return };
    if os::stat(&f).is_none() {
        let _ = os::write(&f, b"");
        let _ = os::chmod(&f, 0o600);
    }
    let _ = os::append(&f, format!("{scheme}://{}:{}@{host}\n", enc(&a.0), enc(&a.1)).as_bytes());
}

impl Client {
    /// Bağlanır ve uzaktaki adları okur. `push`: göndermek için
    pub fn open(place: &Place, repo: Option<&Repo>, push: bool, quiet: bool) -> Res<Client> {
        let service = if push { "git-receive-pack" } else { "git-upload-pack" };
        let bar = Rc::new(Progress::new(quiet));
        let mut c = match place {
            Place::Http(u) => {
                let b = bar.clone();
                let insecure = repo.is_some_and(|r| !r.config.bool("http.sslverify", true));
                let http = Http::new(insecure, Rc::new(move |n| b.bytes(dil!("Alınıyor", "Receiving"), n)));
                let mut c = Client { link: Link::Http { http, base: String::new(), auth: None }, service, advert: Advert::default(), bar };
                c.http_advert(u, repo)?;
                return Ok(c);
            }
            Place::Ssh { user, host, port, path } => {
                let r = Remote::run(user.as_deref(), host, *port, &format!("{service} {}", shell_quote(path)))?;
                Client { link: Link::Ssh(Input { buf: Vec::new(), at: 0, src: Source::Ssh(r) }), service, advert: Advert::default(), bar }
            }
            Place::Local(p) => {
                let r = open_at(p)?;
                Client { advert: advert_of(&r, push), link: Link::Local(r), service, bar }
            }
        };
        if let Link::Ssh(i) = &mut c.link {
            c.advert = Advert::read(i)?;
        }
        Ok(c)
    }

    fn http_advert(&mut self, url: &str, repo: Option<&Repo>) -> Res<()> {
        let (clean_url, mut login) = split_auth(url);
        let user = login.as_ref().map(|l| l.0.clone()).filter(|u| !u.is_empty());
        if login.as_ref().is_some_and(|l| l.1.is_empty()) {
            login = None;
        }
        login = login.or_else(|| saved_login(&clean_url, user.as_deref()));
        let suffix = format!("/info/refs?service={}", self.service);
        let mut asked = false;
        let mut tries = 0;
        let Link::Http { http, base, auth } = &mut self.link else { unreachable!() };
        let reply = loop {
            *auth = login.as_ref().map(|(u, p)| format!("Basic {}", base64(format!("{u}:{p}").as_bytes())));
            let headers = auth.iter().map(|a| ("Authorization".to_string(), a.clone())).collect();
            let r = http.request(&format!("{clean_url}{suffix}"), headers, None)?;
            if r.status != 401 || tries == 3 {
                break r;
            }
            if login.is_some() {
                os::err(dil!("kullanıcı adı ya da parola kabul edilmedi\n", "the user name or password was not accepted\n"));
            }
            tries += 1;
            let at = site(&clean_url);
            let name = match &user {
                Some(u) => Some(u.clone()),
                None => os::ask(&dil!(format!("{at} için kullanıcı adı: " => "Username for '{at}': ")), true),
            };
            let word = name.as_ref().and_then(|_| os::ask(&dil!(format!("{at} için parola ya da erişim anahtarı: " => "Password or access token for '{at}': ")), false));
            match (name, word) {
                (Some(n), Some(w)) => login = Some((n, w)),
                _ => return Err(dil!(format!("{at} giriş istiyor" => "{at} requires authentication"))),
            }
            asked = true;
        };
        self.bar.end();
        match reply.status {
            200 => {}
            401 | 403 => return Err(dil!(format!("{} erişime izin vermedi ({})" => "{} refused access ({})", public_url(url), reply.status))),
            404 => return Err(dil!(format!("depo bulunamadı: {}" => "repository not found: {}", public_url(url)))),
            n => return Err(dil!(format!("{}: sunucu {n} yanıtı verdi" => "{}: the server answered {n}", public_url(url)))),
        }
        if reply.content_type.split(';').next() != Some(&format!("application/x-{}-advertisement", self.service)) {
            return Err(dil!(format!("{} bir git deposu değil" => "{} is not a git repository", public_url(url))));
        }
        // Depo taşınmışsa bundan sonra yeni adresle konuşulur; giriş bilgisi
        // başka sunucuya gitmez
        let to = reply.url.strip_suffix(&suffix).ok_or_else(|| dil!("beklenmeyen yönlendirme", "unexpected redirect").to_string())?.to_string();
        if to != clean_url {
            os::err(&dil!(format!("yeni adres: {}\n" => "redirected to {}\n", clean(&to))));
            if site(&to) != site(&clean_url) {
                *auth = None;
            }
        }
        *base = to;
        self.advert = Advert::read(&mut Input::from(reply.body))?;
        if asked
            && let Some(l) = &login
            && repo.is_some_and(|r| r.config.get("credential.helper") == Some("store"))
        {
            save_login(&clean_url, l);
        }
        Ok(())
    }

    /// İsteği gönderir; yanıt okunmaya hazır döner.
    fn exchange(&mut self, body: Vec<u8>) -> Res<&mut Input> {
        if let Link::Http { http, base, auth } = &mut self.link {
            let kind = |w: &str| format!("application/x-{}-{w}", self.service);
            let mut headers: Vec<(String, String)> = auth.iter().map(|a| ("Authorization".into(), a.clone())).collect();
            headers.push(("Accept".into(), kind("result")));
            let r = http.request(&format!("{base}/{}", self.service), headers, Some((&kind("request"), body)))?;
            self.bar.end();
            if r.status != 200 {
                let why = if r.content_type.starts_with("text/plain") { clean(&String::from_utf8_lossy(&r.body[..r.body.len().min(500)])) } else { String::new() };
                return Err(dil!(format!("sunucu {} yanıtı verdi {why}" => "the server answered {} {why}", r.status)).trim_end().into());
            }
            self.link = Link::Ssh(Input::from(r.body));
        } else if let Link::Ssh(Input { src: Source::Ssh(r), .. }) = &mut self.link {
            r.write(&body)?;
        }
        match &mut self.link {
            Link::Ssh(i) => Ok(i),
            _ => unreachable!(),
        }
    }

    /// İstenen nesneleri getirip depoya koyar. `depth`: sığ kopyanın derinliği.
    /// Bağlantı bir kez kullanılır.
    pub fn fetch(mut self, repo: &Repo, want: &[Id], depth: Option<usize>) -> Res<()> {
        let mut want: Vec<Id> = want.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
        if depth.is_none() {
            want.retain(|w| !repo.has(w));
        }
        if want.is_empty() {
            self.close();
            return Ok(());
        }
        if let Link::Local(from) = &self.link {
            return copy_objects(from, repo, &want, &tips(repo), depth, &self.bar);
        }
        let a = &self.advert;
        let caps: Vec<&str> = ["side-band-64k", "ofs-delta"].into_iter().chain((!os::is_tty()).then_some("no-progress")).filter(|c| a.has(c)).chain([AGENT]).collect();
        let banded = a.has("side-band-64k");
        let mut q = Vec::new();
        for (i, w) in want.iter().enumerate() {
            pkt_str(&mut q, &if i == 0 { format!("want {w} {}\n", caps.join(" ")) } else { format!("want {w}\n") });
        }
        let old_shallow = repo.shallow_ids();
        let shallow = depth.is_some() || !old_shallow.is_empty();
        if shallow && !a.has("shallow") {
            return Err(dil!("sunucu sığ kopyayı desteklemiyor", "the server does not support shallow copies").into());
        }
        for s in &old_shallow {
            pkt_str(&mut q, &format!("shallow {s}\n"));
        }
        if let Some(d) = depth {
            pkt_str(&mut q, &format!("deepen {d}\n"));
        }
        q.extend_from_slice(FLUSH);
        for h in haves(repo)? {
            pkt_str(&mut q, &format!("have {h}\n"));
        }
        pkt_str(&mut q, "done\n");
        let bar = self.bar.clone();
        let i = self.exchange(q)?;
        let mut cuts = old_shallow.clone();
        if depth.is_some() {
            while let Some(l) = i.text()? {
                match l.split_once(' ').and_then(|(k, v)| Some((k, Id::parse(v)?))) {
                    Some(("shallow", id)) => drop(cuts.insert(id)),
                    Some(("unshallow", id)) => drop(cuts.remove(&id)),
                    _ => return Err(clean(l.strip_prefix("ERR ").unwrap_or(&l))),
                }
            }
        }
        // ACK ya da NAK
        let l = i.text()?.unwrap_or_default();
        if !l.starts_with("ACK ") && l != "NAK" {
            return Err(clean(l.strip_prefix("ERR ").unwrap_or(&l)));
        }
        let data = if banded { sideband(i, &bar)? } else { i.rest()? };
        bar.end();
        self.close();
        let mut items = pack::index(&data, &mut |n, t, delta| {
            let what = if delta { dil!("Farklar çözülüyor", "Resolving deltas") } else { dil!("Nesneler açılıyor", "Unpacking objects") };
            bar.show(what, n, t)
        })?;
        bar.end();
        if !items.is_empty() {
            repo.add_pack(&data, &mut items)?;
        }
        if cuts != old_shallow {
            repo.set_shallow(&cuts)?;
        }
        match want.iter().find(|w| !repo.has(w)) {
            Some(w) => Err(dil!(format!("sunucu {w} nesnesini göndermedi" => "the server did not send {w}"))),
            None => Ok(()),
        }
    }

    /// Uzaktaki adları değiştirir. Dönen: ad → hata (yoksa None)
    pub fn push(mut self, repo: &Repo, l: &[Update]) -> Res<BTreeMap<String, Option<String>>> {
        let new: Vec<Id> = l.iter().map(|u| u.new).filter(|i| !i.is_zero()).collect();
        let theirs: Vec<Id> = self.advert.refs.values().copied().collect();
        if let Link::Local(to) = &self.link {
            if !new.is_empty() {
                copy_objects(repo, to, &new, &theirs, None, &self.bar)?;
            }
            return Ok(l.iter().map(|u| (u.name.clone(), accept(to, u).err())).collect());
        }
        let caps: Vec<&str> = ["report-status", "side-band-64k", "ofs-delta"].into_iter().filter(|c| self.advert.has(c)).chain([AGENT]).collect();
        let (banded, report) = (self.advert.has("side-band-64k"), self.advert.has("report-status"));
        if new.len() < l.len() && !self.advert.has("delete-refs") {
            return Err(dil!("sunucu silmeye izin vermiyor", "the server does not allow deleting refs").into());
        }
        let mut q = Vec::new();
        for (i, u) in l.iter().enumerate() {
            let line = format!("{} {} {}", u.old, u.new, u.name);
            pkt_str(&mut q, &if i == 0 { format!("{line}\0 {}", caps.join(" ")) } else { line });
        }
        q.extend_from_slice(FLUSH);
        let bar = self.bar.clone();
        if !new.is_empty() {
            q.extend(make_pack(repo, &new, &theirs, &BTreeSet::new(), &bar)?);
        }
        let i = self.exchange(q)?;
        if let Source::Ssh(r) = &mut i.src {
            r.finish()?;
        }
        let mut out: BTreeMap<String, Option<String>> = BTreeMap::new();
        if !report {
            out.extend(l.iter().map(|u| (u.name.clone(), None)));
            return Ok(out);
        }
        let mut inner = if banded { Input::from(sideband(i, &bar)?) } else { Input::from(i.rest()?) };
        bar.end();
        let first = inner.text()?.unwrap_or_default();
        if first != "unpack ok" {
            return Err(dil!(format!("sunucu paketi açamadı: {}" => "the server could not unpack: {}", clean(first.strip_prefix("unpack ").unwrap_or(&first)))));
        }
        while let Ok(Some(l)) = inner.text() {
            if let Some(n) = l.strip_prefix("ok ") {
                out.insert(n.into(), None);
            } else if let Some((n, why)) = l.strip_prefix("ng ").and_then(|r| r.split_once(' ')) {
                out.insert(n.into(), Some(clean(why)));
            }
        }
        for u in l {
            out.entry(u.name.clone()).or_insert_with(|| Some(dil!("sunucu sonucu bildirmedi", "the server did not report a result").into()));
        }
        Ok(out)
    }

    /// Başka isteği olmayan istemci
    pub fn close(&mut self) {
        if let Link::Ssh(Input { src: Source::Ssh(r), .. }) = &mut self.link {
            let _ = r.write(FLUSH);
            let _ = r.finish();
        }
        self.bar.end();
    }
}

/// Üç kanalı ayırır: veri, ilerleme iletileri, hata.
fn sideband(i: &mut Input, bar: &Progress) -> Res<Vec<u8>> {
    let mut out = Vec::new();
    // `remote:` satırları parça parça gelebilir
    let mut say = String::new();
    while let Some(l) = i.line()? {
        match l.split_first() {
            Some((1, d)) => {
                out.extend_from_slice(d);
                if out.len() > MAX_PACK {
                    return Err(dil!("gelen veri çok büyük", "too much data received").into());
                }
                bar.bytes(dil!("Alınıyor", "Receiving"), out.len());
            }
            Some((2, d)) => {
                say += &clean(&String::from_utf8_lossy(d));
                while let Some(n) = say.find(['\n', '\r']) {
                    let l: String = say.drain(..=n).collect();
                    // Yüzde satırları yalnızca bitince
                    if l.ends_with('\n') && !l.trim().is_empty() {
                        bar.end();
                        os::err(&format!("remote: {}\n", l.trim_end()));
                    }
                }
            }
            Some((3, d)) => return Err(dil!(format!("uzak hata: {}" => "remote error: {}", clean(&String::from_utf8_lossy(d)).trim()))),
            _ => {}
        }
    }
    if !say.trim().is_empty() {
        os::err(&format!("remote: {}\n", say.trim_end()));
    }
    Ok(out)
}

/// Deponun bütün uçları
pub fn tips(repo: &Repo) -> Vec<Id> {
    let mut v: Vec<Id> = repo.refs("refs/").into_values().chain(repo.head()).collect();
    v.sort();
    v.dedup();
    v
}

/// Sunucuya söylenecek işlemeler: uçlar ve yakın geçmişleri
fn haves(repo: &Repo) -> Res<Vec<Id>> {
    let t: Vec<Id> = tips(repo).iter().filter_map(|t| repo.peel(t, Kind::Commit).ok()).collect();
    let mut out: Vec<Id> = t.iter().take(512).copied().collect();
    let mut seen: BTreeSet<Id> = out.iter().copied().collect();
    // Yakın geçmişin hepsi, uzağı seyrelerek
    let mut step = 1;
    for (n, c) in repo.walk(&t, &[])?.enumerate() {
        let id = c?.0;
        if n < 256 || n % step == 0 {
            if n >= 256 {
                step = (step * 2).min(1024);
            }
            if seen.insert(id) {
                out.push(id);
            }
        }
        if out.len() > 1500 || n > 50_000 {
            break;
        }
    }
    Ok(out)
}

fn make_pack(repo: &Repo, want: &[Id], have: &[Id], cut: &BTreeSet<Id>, bar: &Progress) -> Res<Vec<u8>> {
    let mut l = repo.missing_cut(want, have, cut)?;
    let (d, _) = pack::build(&mut l, &|i| repo.read(i).map(|r| r.1), &mut |n, t| bar.show(dil!("Nesneler sıkıştırılıyor", "Compressing objects"), n, t))?;
    bar.end();
    Ok(d)
}

/// `depth` derinliğindeki işlemeler: ebeveynleri olup da gönderilmeyecekler
fn boundary(repo: &Repo, want: &[Id], depth: usize) -> Res<BTreeSet<Id>> {
    let mut level: Vec<Id> = want.iter().filter_map(|w| repo.peel(w, Kind::Commit).ok()).collect();
    let mut seen: BTreeSet<Id> = level.iter().copied().collect();
    for _ in 1..depth.max(1) {
        let mut next = Vec::new();
        for c in &level {
            next.extend(repo.commit(c)?.parents.iter().filter(|p| seen.insert(**p)));
        }
        level = next;
    }
    let mut out = BTreeSet::new();
    for c in level {
        if !repo.commit(&c)?.parents.is_empty() {
            out.insert(c);
        }
    }
    Ok(out)
}

/// Aynı makinedeki iki depo arasında
fn copy_objects(from: &Repo, to: &Repo, want: &[Id], have: &[Id], depth: Option<usize>, bar: &Progress) -> Res<()> {
    let mut cuts = to.shallow_ids();
    cuts.extend(from.shallow_ids());
    let cut = depth.map(|d| boundary(from, want, d)).transpose()?.unwrap_or_default();
    let have: &[Id] = if depth.is_some() { &[] } else { have };
    let d = make_pack(from, want, have, &cut, bar)?;
    let mut items = pack::index(&d, &mut |_, _, _| {})?;
    if !items.is_empty() {
        to.add_pack(&d, &mut items)?;
    }
    // Ebeveynleri gelmiş olanlar artık kesik değil
    cuts.retain(|c| to.read(c).and_then(|d| Commit::parse(&d.1)).is_ok_and(|c| c.parents.iter().any(|p| !to.has(p))));
    cuts.extend(cut);
    if cuts != to.shallow_ids() {
        to.set_shallow(&cuts)?;
    }
    Ok(())
}

// ───────────────────────────── Sunucu ─────────────────────────────

/// Bir adın değişmesi; kimlik sıfırsa yok demektir.
#[derive(Clone, Debug)]
pub struct Update {
    pub name: String,
    pub old: Id,
    pub new: Id,
}

pub fn open_at(p: &str) -> Res<Repo> {
    let full = match p.strip_prefix("~/").or(if p == "~" { Some("") } else { None }) {
        Some(r) => join(&os::home(), r),
        None => join(&os::cwd()?, p),
    };
    let full = super::repo::normalize(&full);
    Repo::open(&full).or_else(|| Repo::open(&format!("{full}.git"))).ok_or_else(|| dil!(format!("{p} bir git deposu değil" => "'{p}' does not appear to be a git repository")))
}

fn advert_of(r: &Repo, push: bool) -> Advert {
    let mut a = Advert { refs: r.refs("refs/"), shallow: r.shallow_ids(), ..Advert::default() };
    if !push {
        for (n, i) in &a.refs {
            if let Ok((Kind::Tag, _)) = r.read(i)
                && let Ok(c) = r.peel(i, Kind::Commit)
            {
                a.peeled.insert(n.clone(), c);
            }
        }
        if let Some(h) = r.head() {
            a.refs.insert("HEAD".into(), h);
        }
        if let Some(h) = r.head_ref() {
            a.caps.push(format!("symref=HEAD:{h}"));
        }
    }
    a
}

fn send_advert(r: &Repo, push: bool, caps: &str) {
    let mut a = advert_of(r, push);
    a.caps.insert(0, caps.into());
    let mut out = Vec::new();
    let mut caps = Some(a.caps.join(" "));
    let mut line = |out: &mut Vec<u8>, s: String| match caps.take() {
        Some(c) => pkt_str(out, &format!("{s}\0{c}\n")),
        None => pkt_str(out, &format!("{s}\n")),
    };
    for (n, i) in &a.refs {
        line(&mut out, format!("{i} {n}"));
        if let Some(p) = a.peeled.get(n) {
            line(&mut out, format!("{p} {n}^{{}}"));
        }
    }
    if a.refs.is_empty() {
        line(&mut out, format!("{} capabilities^{{}}", Id::ZERO));
    }
    for s in &a.shallow {
        pkt_str(&mut out, &format!("shallow {s}\n"));
    }
    out.extend_from_slice(FLUSH);
    os::out(&out);
}

fn send_band(band: u8, d: &[u8]) {
    for c in d.chunks(65515) {
        let mut l = Vec::with_capacity(c.len() + 1);
        l.push(band);
        l.extend_from_slice(c);
        let mut out = Vec::new();
        pkt(&mut out, &l);
        if !os::out(&out) {
            return;
        }
    }
}

/// Karşı yan hatayı protokolün içinde görsün.
fn serve(r: Res<()>) -> Res<()> {
    if let Err(e) = &r {
        let mut out = Vec::new();
        pkt_str(&mut out, &format!("ERR {e}\n"));
        os::out(&out);
    }
    r
}

/// `git-upload-pack <dizin>`: getirenlere hizmet
pub fn upload_pack(dir: &str) -> Res<()> {
    serve(upload(dir))
}

fn upload(dir: &str) -> Res<()> {
    let repo = open_at(dir)?;
    send_advert(&repo, false, &format!("side-band-64k ofs-delta shallow no-progress {AGENT}"));
    let mut i = Input { buf: Vec::new(), at: 0, src: Source::Stdin };
    let offered: BTreeSet<Id> = tips(&repo).into_iter().collect();
    let (mut want, mut theirs, mut depth, mut banded) = (Vec::new(), BTreeSet::new(), None, false);
    // Yalnızca adlara bakanlar hemen kapatır
    if i.fill(4)? == 0 {
        return Ok(());
    }
    while let Some(l) = i.text()? {
        let mut w = l.split_whitespace();
        match (w.next(), w.next()) {
            (Some("want"), Some(id)) => {
                let id = Id::parse(id).filter(|i| offered.contains(i)).ok_or_else(|| dil!(format!("sunulmayan nesne istendi: {id}" => "not our ref {id}")))?;
                want.push(id);
                banded |= w.any(|c| c == "side-band-64k");
            }
            (Some("shallow"), Some(id)) => theirs.extend(Id::parse(id)),
            (Some("deepen"), Some(n)) => depth = n.parse().ok().filter(|n| *n > 0),
            _ => return Err(dil!(format!("anlaşılmayan istek: {l}" => "unknown request: {l}"))),
        }
    }
    if want.is_empty() {
        return Ok(());
    }
    let mut cut = BTreeSet::new();
    if let Some(d) = depth {
        cut = boundary(&repo, &want, d)?;
        let mut out = Vec::new();
        cut.iter().filter(|c| !theirs.contains(c)).for_each(|c| pkt_str(&mut out, &format!("shallow {c}")));
        // Artık ebeveynleri de gelecek olanlar
        theirs.iter().filter(|c| !cut.contains(c) && repo.has(c)).for_each(|c| pkt_str(&mut out, &format!("unshallow {c}")));
        out.extend_from_slice(FLUSH);
        os::out(&out);
    }
    let mut have: Vec<Id> = Vec::new();
    loop {
        let say = |s: &str| {
            let mut out = Vec::new();
            pkt_str(&mut out, s);
            os::out(&out);
        };
        match i.text()? {
            None if have.is_empty() => say("NAK\n"),
            None => {}
            Some(l) if l == "done" => {
                if have.is_empty() {
                    say("NAK\n");
                }
                break;
            }
            Some(l) => {
                if let Some(id) = l.strip_prefix("have ").and_then(Id::parse).filter(|i| repo.has(i)) {
                    have.push(id);
                    if have.len() == 1 {
                        say(&format!("ACK {id}\n"));
                    }
                }
            }
        }
    }
    // Sığ kopyanın bildirdiği işlemelerin geçmişi onda eksik olabilir
    if depth.is_some() || !theirs.is_empty() {
        if depth.is_none() {
            cut = theirs.iter().filter(|c| repo.has(c)).copied().collect();
        }
        have.clear();
    }
    let d = make_pack(&repo, &want, &have, &cut, &Progress::new(true))?;
    if banded {
        send_band(1, &d);
        os::out(FLUSH);
    } else {
        os::out(&d);
    }
    Ok(())
}

/// Gönderilen değişikliği kurallara göre uygular.
fn accept(repo: &Repo, u: &Update) -> Res<()> {
    let say = |tr: &str, en: &str| Err(if crate::dil::en() { en } else { tr }.to_string());
    if !u.name.starts_with("refs/") || !valid_ref(&u.name) {
        return say("geçersiz ad", "funny refname");
    }
    let now = repo.read_ref(&u.name);
    if now.unwrap_or(Id::ZERO) != u.old && !(u.new.is_zero() && now.is_none()) {
        return say("bu arada değişmiş", "failed to update ref");
    }
    let current = repo.work.is_some() && repo.head_ref().as_deref() == Some(&u.name);
    let how = repo.config.get("receive.denycurrentbranch").unwrap_or("refuse").to_ascii_lowercase();
    if u.new.is_zero() {
        if repo.config.bool("receive.denydeletes", false) || current || repo.head_ref().as_deref() == Some(&u.name) {
            return say("bu dal silinemez", "deletion prohibited");
        }
        return if now.is_some() { repo.delete_ref(&u.name) } else { Ok(()) };
    }
    if u.name.starts_with("refs/heads/") && repo.read(&u.new)?.0 != Kind::Commit {
        return say("dal bir işlemeyi göstermeli", "a branch must point to a commit");
    }
    if let Some(n) = now
        && u.name.starts_with("refs/heads/")
        && repo.config.bool("receive.denynonfastforwards", false)
        && !repo.is_ancestor(&n, &u.new)?
    {
        return say("ileri sarma değil", "non-fast-forward");
    }
    if current && how == "updateinstead" {
        // Çalışma ağacı temizse o da güncellenir
        let mut idx = super::index::Index::load(repo)?;
        let old = super::worktree::head_files(repo)?;
        let s = super::worktree::status(repo, &mut idx, &Default::default(), false)?;
        if !s.clean() {
            return say("çalışma ağacında değişiklik var", "Working directory has unstaged changes");
        }
        let new = repo.files(&repo.commit(&u.new)?.tree)?;
        super::worktree::switch(repo, &mut idx, &old, &new, false)?;
        idx.save(repo)?;
    } else if current && !matches!(how.as_str(), "ignore" | "warn") {
        return say("bu dal uzakta açık; çalışma ağacı bozulurdu (çıplak depoya gönderin ya da receive.denyCurrentBranch=updateInstead yapın)", "branch is currently checked out");
    }
    repo.update_ref(&u.name, &u.new, Some(u.old), "push")
}

/// `git-receive-pack <dizin>`: gönderenlere hizmet
pub fn receive_pack(dir: &str) -> Res<()> {
    serve(receive(dir))
}

fn receive(dir: &str) -> Res<()> {
    let repo = open_at(dir)?;
    send_advert(&repo, true, &format!("report-status delete-refs side-band-64k ofs-delta no-thin {AGENT}"));
    let mut i = Input { buf: Vec::new(), at: 0, src: Source::Stdin };
    let (mut l, mut banded) = (Vec::new(), false);
    if i.fill(4)? == 0 {
        return Ok(());
    }
    while let Some(t) = i.text()? {
        if let Some(s) = t.strip_prefix("shallow ") {
            return Err(dil!(format!("sığ depodan gönderim desteklenmiyor ({s})" => "pushing from a shallow repository is not supported ({s})")));
        }
        let (t, caps) = t.split_once('\0').unwrap_or((&t, ""));
        banded |= caps.split_whitespace().any(|c| c == "side-band-64k");
        let mut w = t.splitn(3, ' ');
        let (Some(old), Some(new), Some(name)) = (w.next().and_then(Id::parse), w.next().and_then(Id::parse), w.next()) else {
            return Err(dil!("anlaşılmayan istek", "unknown request").into());
        };
        l.push(Update { name: name.into(), old, new });
    }
    if l.is_empty() {
        return Ok(());
    }
    let unpacked = if l.iter().all(|u| u.new.is_zero()) { Ok(()) } else { unpack(&repo, &mut i, &l) };
    let mut rep = Vec::new();
    pkt_str(&mut rep, &format!("unpack {}\n", unpacked.as_ref().err().map_or("ok", |e| e.as_str()).replace('\n', " ")));
    for u in &l {
        let r = unpacked.clone().and_then(|_| accept(&repo, u));
        pkt_str(
            &mut rep,
            &match r {
                Ok(()) => format!("ok {}\n", u.name),
                Err(e) => format!("ng {} {}\n", u.name, e.replace('\n', " ")),
            },
        );
    }
    rep.extend_from_slice(FLUSH);
    if banded {
        send_band(1, &rep);
        os::out(FLUSH);
    } else {
        os::out(&rep);
    }
    Ok(())
}

fn unpack(repo: &Repo, i: &mut Input, l: &[Update]) -> Res<()> {
    let d = i.rest()?;
    let mut items = pack::index(&d, &mut |_, _, _| {})?;
    if !items.is_empty() {
        repo.add_pack(&d, &mut items)?;
    }
    // Eksik nesneli geçmiş kabul edilmez
    let new: Vec<Id> = l.iter().map(|u| u.new).filter(|n| !n.is_zero()).collect();
    for w in repo.missing(&new, &tips(repo))? {
        if !repo.has(&w.id) {
            return Err(dil!(format!("eksik nesne: {}" => "missing object: {}", w.id)));
        }
    }
    Ok(())
}
