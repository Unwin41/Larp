//! SSH istemcisinin Larp'a bağlı bölümü: soket, anahtar dosyaları, bilinen
//! sunucular ve parola soruları. `ssh` ve `scp` bunu kullanır.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::abi::{POLL_HUP, POLL_IN, POLL_OUT, PollFd};
use crate::crypto::{hmac::hmac, random_bytes, sha1::Sha1};
use crate::net::TcpStream;
use crate::ssh::keys::{self, KeyError, Private};
use crate::ssh::transport::Transport;
use crate::ssh::wire::{base64, unbase64};
use crate::ssh::{Error, Item, Link};
use crate::{dil, env, eprint, eprintln, fs, io, tty, users};

/// Rastgele kaynak olmadan şifreli bağlantı kurulamaz.
pub fn random(b: &mut [u8]) {
    if !random_bytes(b) {
        crate::cli::fail(dil!("/dev/random okunamadı", "could not read /dev/random"));
    }
}

pub fn home() -> String {
    env::var("HOME").filter(|h| !h.is_empty()).or_else(|| users::user_by_uid(users::uid()).map(|u| u.home)).unwrap_or_else(|| "/".to_string())
}

/// Anahtarların ve bilinen sunucuların dizini
pub fn dir() -> String {
    fs::join(&home(), ".ssh")
}

pub fn make_dir() -> crate::Result<String> {
    let d = dir();
    if !fs::exists(&d) {
        fs::create_dir_all(&d)?;
        users::chmod(&d, 0o700)?;
    }
    Ok(d)
}

/// `[kullanıcı@]sunucu`, IPv6 adresi köşeli ayraç içinde olabilir
#[derive(Clone, Debug)]
pub struct Target {
    pub user: String,
    pub host: String,
    pub port: u16,
}

impl Target {
    pub fn parse(s: &str, user: Option<&str>, port: u16) -> Target {
        let (u, h) = match s.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, s),
        };
        let host = h.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(h);
        Target { user: user.or(u).map(|u| u.to_string()).unwrap_or_else(users::current_user_name), host: host.to_string(), port }
    }

    /// `known_hosts`taki adı
    fn known_as(&self) -> String {
        if self.port == 22 { self.host.to_ascii_lowercase() } else { alloc::format!("[{}]:{}", self.host.to_ascii_lowercase(), self.port) }
    }
}

#[derive(Default)]
pub struct Options {
    /// Kullanılacak anahtar dosyaları; boşsa öntanımlılar
    pub keys: Vec<String>,
    /// Bilinmeyen sunucuyu sormadan kabul et (değişmiş anahtar yine reddedilir)
    pub accept_new: bool,
    pub verbose: bool,
}

// ───────────────────────────── Sorular ─────────────────────────────

/// Standart giriş bir borudan geliyorsa sorular için terminal
fn terminal() -> Option<usize> {
    [0, 2, 1].into_iter().find(|fd| tty::is_tty(*fd))
}

/// Terminalden satır okur; terminal yoksa None
pub fn ask(prompt: &str, echo: bool) -> Option<String> {
    use crate::abi::ioctl::{TTY_GET_MODE, TTY_SET_MODE};
    let fd = terminal()?;
    eprint!("{prompt}");
    let old = crate::sys::ioctl(fd, TTY_GET_MODE, 0).ok()?;
    let mode = (old | tty::CANONICAL | tty::SIGNALS) & !tty::ECHO | if echo { tty::ECHO } else { 0 };
    let _ = crate::sys::ioctl(fd, TTY_SET_MODE, mode);
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    let ok = loop {
        match crate::sys::read(fd, &mut b) {
            Ok(1) if b[0] == b'\n' => break true,
            Ok(1) => line.push(b[0]),
            _ => break !line.is_empty(),
        }
    };
    let _ = crate::sys::ioctl(fd, TTY_SET_MODE, old);
    if !echo || !ok {
        eprintln!();
    }
    ok.then(|| String::from_utf8_lossy(&line).trim_end_matches('\r').to_string())
}

// ───────────────────────────── Bilinen sunucular ─────────────────────────────

#[derive(Debug, PartialEq)]
enum Known {
    Yes,
    New,
    /// Aynı türden başka bir anahtar kayıtlı: satır numarası
    Changed(usize),
    Revoked,
}

fn host_matches(list: &str, name: &str) -> bool {
    if let Some((salt, want)) = list.strip_prefix("|1|").and_then(|h| h.split_once('|')) {
        return unbase64(salt).is_some_and(|s| Some(hmac::<Sha1>(&s, name.as_bytes())) == unbase64(want));
    }
    let hit = |p: &str| crate::glob::matches(&p.to_ascii_lowercase().replace('[', "\\[").replace(']', "\\]"), name);
    let mut found = false;
    for p in list.split(',') {
        match p.strip_prefix('!') {
            Some(p) if hit(p) => return false,
            None if hit(p) => found = true,
            _ => {}
        }
    }
    found
}

/// Kayıtlı anahtarlar: (satır, geçersiz işaretli mi, anahtar)
fn known_keys(text: &str, name: &str) -> Vec<(usize, bool, Vec<u8>)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let mut l = line.trim();
        let revoked = l.starts_with("@revoked");
        if l.starts_with('#') || l.starts_with('@') && !revoked {
            continue;
        }
        if revoked {
            l = l["@revoked".len()..].trim_start();
        }
        let Some((hosts, key)) = l.split_once(char::is_whitespace) else { continue };
        if host_matches(hosts, name)
            && let Some((blob, _)) = keys::parse_public(key)
        {
            out.push((i + 1, revoked, blob));
        }
    }
    out
}

fn known(list: &[(usize, bool, Vec<u8>)], blob: &[u8]) -> Known {
    if list.iter().any(|k| k.1 && k.2 == blob) {
        return Known::Revoked;
    }
    if list.iter().any(|k| k.2 == blob) {
        return Known::Yes;
    }
    list.iter().find(|k| !k.1).map_or(Known::New, |k| Known::Changed(k.0))
}

fn known_path() -> String {
    fs::join(&dir(), "known_hosts")
}

/// Anahtarı kullanıcıya gösterip karar verir.
fn check_host(t: &Target, blob: &[u8], list: &[(usize, bool, Vec<u8>)], o: &Options) -> Result<(), String> {
    let name = t.known_as();
    let print = keys::fingerprint(blob);
    let kind = keys::kind(blob);
    match known(list, blob) {
        Known::Yes => return Ok(()),
        Known::Revoked => return Err(dil!("sunucunun anahtarı geçersiz sayılmış, bağlanılmıyor", "the server's key has been revoked, not connecting").into()),
        Known::Changed(line) => {
            return Err(dil!(alloc::format!(
                "UYARI: {name} SUNUCUSUNUN ANAHTARI DEĞİŞMİŞ!\n  Araya giren biri olabilir ya da sunucu yeniden kurulmuş olabilir.\n  Yeni anahtar: {kind} {print}\n  Değişikliği biliyorsanız {} dosyasının {line}. satırını silin." =>
                "WARNING: THE KEY OF {name} HAS CHANGED!\n  Someone may be intercepting the connection, or the server was reinstalled.\n  New key: {kind} {print}\n  If you know about the change, delete line {line} of {}.",
                known_path()
            )));
        }
        Known::New => {}
    }
    if !o.accept_new {
        dil!(eprintln!("{name} ilk kez görülüyor.\n{kind} anahtarının parmak izi: {print}" => "The authenticity of {name} is not known yet.\n{kind} key fingerprint: {print}"));
        let answer = ask(dil!("Bağlanılsın mı? (evet/hayır) ", "Continue connecting? (yes/no) "), true);
        // Parmak izinin kendisi de yazılabilir
        if !answer.as_deref().is_some_and(|a| crate::cli::is_yes(a) || a.trim() == print) {
            return Err(dil!("sunucu kabul edilmedi", "server not accepted").into());
        }
    }
    let line = alloc::format!("{name} {kind} {}", base64(blob));
    match make_dir().and_then(|_| users::append_line(&known_path(), &line)) {
        Ok(()) => dil!(eprintln!("{name} bilinen sunuculara eklendi." => "Added {name} to the known hosts.")),
        Err(e) => dil!(eprintln!("uyarı: {}: {e}" => "warning: {}: {e}", known_path())),
    }
    Ok(())
}

// ───────────────────────────── Bağlantı ─────────────────────────────

/// Kimliği doğrulanmış bağlantı
pub struct Session {
    pub stream: TcpStream,
    pub link: Link,
    /// Sunucu bağlantıyı kapattı
    gone: bool,
}

pub fn describe(e: &Error) -> String {
    match e {
        Error::Protocol(w) => dil!(alloc::format!("karşı taraf beklenmedik bir şey gönderdi ({w})" => "the other side sent something unexpected ({w})")),
        Error::NoCommon(w, l) => dil!(alloc::format!("ortak yöntem yok ({w}); sunucunun önerileri: {l}" => "no common method ({w}); the server offers: {l}")),
        Error::Integrity => dil!("bağlantının doğrulaması tutmadı: veri bozulmuş ya da değiştirilmiş", "integrity check failed: data was corrupted or tampered with").into(),
        Error::Disconnected(_, t) => dil!(alloc::format!("karşı taraf bağlantıyı bitirdi: {t}" => "the other side ended the connection: {t}")),
    }
}

impl Session {
    /// Bekleyen baytları soketin aldığı kadar gönderir.
    pub fn flush(&mut self) -> Result<(), String> {
        while !self.link.t.out.is_empty() {
            match self.stream.try_write(&self.link.t.out) {
                Ok(n) => drop(self.link.t.out.drain(..n)),
                Err(e) if e.code() == crate::abi::errno::EAGAIN => break,
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }

    /// `poll` için soketin olayları
    pub fn wants(&self) -> PollFd {
        PollFd { fd: if self.gone { -1 } else { self.stream.fd() as i32 }, events: POLL_IN | if self.link.t.out.is_empty() { 0 } else { POLL_OUT }, revents: 0 }
    }

    /// `poll` sonucunu işler.
    pub fn ready(&mut self, revents: u16) -> Result<(), String> {
        if revents & (POLL_IN | POLL_HUP) != 0 {
            let mut buf = [0u8; 32768];
            match self.stream.read(&mut buf) {
                Ok(0) => self.gone = true,
                Ok(n) => self.link.t.feed(&buf[..n]),
                Err(e) => return Err(e.to_string()),
            }
        }
        self.flush()
    }

    pub fn item(&mut self) -> Result<Option<Item>, String> {
        match self.link.next().map_err(|e| describe(&e))? {
            None if self.gone => Err(dil!("sunucu bağlantıyı kapattı", "the server closed the connection").into()),
            i => Ok(i),
        }
    }

    /// Sıradaki olay gelene dek bekler.
    pub fn wait(&mut self) -> Result<Item, String> {
        loop {
            if let Some(i) = self.item()? {
                return Ok(i);
            }
            self.flush()?;
            let mut f = [self.wants()];
            io::poll(&mut f, None);
            self.ready(f[0].revents)?;
        }
    }

    pub fn end(&mut self) {
        self.link.t.disconnect(11, "bye");
        let _ = self.stream.write_all(&self.link.t.out);
    }
}

struct Candidate {
    path: String,
    blob: Vec<u8>,
    text: String,
}

fn candidates(o: &Options) -> Vec<Candidate> {
    let defaults: Vec<String> = ["id_ed25519", "id_ecdsa", "id_rsa"].iter().map(|n| fs::join(&dir(), n)).collect();
    let list = if o.keys.is_empty() { &defaults } else { &o.keys };
    let mut out = Vec::new();
    for path in list {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                if !o.keys.is_empty() {
                    eprintln!("{path}: {e}");
                }
                continue;
            }
        };
        if fs::metadata(path).is_ok_and(|s| s.mode & 0o077 != 0) {
            dil!(eprintln!("uyarı: {path} başkalarına da açık; kullanılmıyor (chmod 600 {path})" => "warning: {path} is accessible to others; ignoring it (chmod 600 {path})"));
            continue;
        }
        match Private::public_of(&text) {
            Some(blob) => out.push(Candidate { path: path.clone(), blob, text }),
            None => dil!(eprintln!("{path}: OpenSSH biçiminde bir anahtar değil" => "{path}: not a key in OpenSSH format")),
        }
    }
    out
}

fn unlock(c: &Candidate) -> Option<Private> {
    match Private::parse(&c.text, None) {
        Ok(k) => return Some(k),
        Err(KeyError::Locked) => {}
        Err(_) => {
            dil!(eprintln!("{}: bu anahtar türü desteklenmiyor" => "{}: this type of key is not supported", c.path));
            return None;
        }
    }
    for _ in 0..3 {
        let p = ask(&dil!(alloc::format!("{} anahtarının parolası: " => "Passphrase for {}: ", c.path)), false)?;
        if p.is_empty() {
            return None;
        }
        match Private::parse(&c.text, Some(&p)) {
            Ok(k) => return Some(k),
            Err(_) => dil!(eprintln!("Parola yanlış." => "Wrong passphrase.")),
        }
    }
    None
}

/// Bağlanır, sunucuyu ve kullanıcıyı doğrular.
pub fn connect(target: &Target, o: &Options) -> Result<Session, String> {
    let ips = crate::net::resolve_all(&target.host).map_err(|e| alloc::format!("{}: {}", target.host, crate::net::resolve_error(e)))?;
    let stream = TcpStream::connect_any(&ips, target.port).map_err(|e| dil!(alloc::format!("{} (port {}): {e}" => "{} (port {}): {e}", target.host, target.port)))?;
    let text = fs::read_to_string(&known_path()).unwrap_or_default();
    let list = known_keys(&text, &target.known_as());
    let mut t = Transport::client(random);
    // Sunucudan bildiğimiz türdeki anahtarını isteyelim
    t.prefer = keys::SIGNATURES.iter().filter(|a| list.iter().any(|k| !k.1 && keys::matches(&k.2, a))).map(|a| a.to_string()).collect();
    let mut s = Session { stream, link: Link::new(t, false, &target.user), gone: false };
    let mut keys = candidates(o).into_iter();
    let mut offered: Option<Candidate> = None;
    let mut tries = 0;
    let mut interactive = 0;
    loop {
        match s.wait()? {
            Item::HostKey(k) => {
                if let Some(a) = s.link.t.agreed.as_ref().filter(|_| o.verbose) {
                    eprintln!("{} · {} · {} · {}/{}", s.link.t.peer_version, a.kex, a.host, a.cipher.0, a.cipher.1);
                }
                check_host(target, &k, &list, o)?;
            }
            Item::Ready => s.link.try_none(),
            Item::Banner(b) => {
                // Sunucunun metni terminale denetim dizisi sokamasın
                let clean: String = b.chars().filter(|c| !c.is_control() || *c == '\n').collect();
                eprintln!("{}", clean.trim_end());
            }
            Item::Welcome => return Ok(s),
            Item::KeyOk => {
                let key = offered.as_ref().and_then(unlock);
                if !key.is_some_and(|k| s.link.try_key(&k)) {
                    s.link.try_none();
                }
            }
            Item::Questions(title, l) => {
                if !title.is_empty() {
                    eprintln!("{title}");
                }
                let mut a = Vec::new();
                for (q, echo) in &l {
                    a.push(ask(q, *echo).ok_or_else(|| denied(target))?);
                }
                s.link.answers(&a);
            }
            Item::Denied(methods, _) => {
                let can = |m: &str| methods.iter().any(|x| x == m);
                if can("publickey")
                    && let Some(c) = keys.next()
                {
                    if o.verbose {
                        dil!(eprintln!("anahtar deneniyor: {}" => "trying key: {}", c.path));
                    }
                    s.link.offer_key(&c.blob);
                    offered = Some(c);
                } else if can("password") && tries < 3 {
                    if tries > 0 {
                        dil!(eprintln!("Parola yanlış." => "Wrong password."));
                    }
                    tries += 1;
                    let p = ask(&dil!(alloc::format!("{}@{} parolası: " => "{}@{}'s password: ", target.user, target.host)), false).ok_or_else(|| denied(target))?;
                    s.link.try_password(&p);
                } else if can("keyboard-interactive") && interactive < 3 {
                    interactive += 1;
                    s.link.try_interactive();
                } else {
                    return Err(denied(target));
                }
            }
            _ => {}
        }
    }
}

fn denied(t: &Target) -> String {
    dil!(alloc::format!("{}@{}: giriş reddedildi" => "{}@{}: permission denied", t.user, t.host))
}
