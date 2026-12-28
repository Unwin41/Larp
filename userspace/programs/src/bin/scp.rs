//! /bin/scp — SSH üzerinden dosya kopyalar (SFTP ile).
//!
//!   scp yazi.txt ada@sunucu:belgeler/
//!   scp -r ada@sunucu:proje .

#![no_std]
#![no_main]

extern crate alloc;

use alloc::collections::{BTreeMap, VecDeque};
use larp::fs::{self, File};
use larp::ssh::Item;
use larp::ssh::link::text;
use larp::ssh::sftp::{self, Attrs, Frames, flags, kind, status};
use larp::ssh::wire::{Reader, Writer};
use larp::sshnet::{self, Options, Session, Target};
use larp::system::Bytes;
use larp::{String, ToString, Vec, cli, dil, eprint, time, tty, users};

larp::main!(main);

/// Yanıtı beklenen en çok istek
const AHEAD: usize = 32;

type Res<T> = Result<T, String>;

struct Remote {
    s: Session,
    chan: u32,
    frames: Frames,
    next: u32,
}

impl Remote {
    fn open(t: &Target, o: &Options) -> Res<Remote> {
        let mut s = sshnet::connect(t, o)?;
        let chan = s.link.open_session();
        let mut r = Remote { s, chan, frames: Frames::default(), next: 0 };
        loop {
            match r.s.wait()? {
                Item::Opened(_) => r.s.link.ask(chan, "subsystem", true, &text("sftp")),
                Item::Answer(_, true) => break,
                Item::Answer(_, false) | Item::Closed(_) | Item::OpenFailed(..) => return Err(dil!("sunucuda SFTP yok", "the server has no SFTP").into()),
                _ => {}
            }
        }
        let mut b = Vec::new();
        b.put_u32(3);
        r.s.link.write(chan, &sftp::frame(kind::INIT, None, &b));
        if r.message()?.0 != kind::VERSION {
            return Err(dil!("beklenmedik SFTP yanıtı", "unexpected SFTP reply").into());
        }
        Ok(r)
    }

    fn message(&mut self) -> Res<(u8, Vec<u8>)> {
        loop {
            if let Some(m) = self.frames.next().map_err(|_| dil!("bozuk SFTP iletisi", "malformed SFTP message"))? {
                return Ok(m);
            }
            match self.s.wait()? {
                Item::Data(_, d) => self.frames.feed(&d),
                Item::Extra(_, d) => eprint!("{}", String::from_utf8_lossy(&d)),
                Item::Closed(_) | Item::Eof(_) => return Err(dil!("sunucu aktarımı kapattı", "the server closed the transfer").into()),
                _ => {}
            }
        }
    }

    fn send(&mut self, k: u8, body: &[u8]) -> Res<u32> {
        self.next += 1;
        self.s.link.write(self.chan, &sftp::frame(k, Some(self.next), body));
        self.s.flush()?;
        Ok(self.next)
    }

    /// Yanıt: (istek numarası, tür, gövde)
    fn reply(&mut self) -> Res<(u32, u8, Vec<u8>)> {
        let (k, mut b) = self.message()?;
        let id = Reader(&b).u32().ok_or(dil!("bozuk SFTP iletisi", "malformed SFTP message"))?;
        b.drain(..4);
        Ok((id, k, b))
    }

    /// Tek istek; hata durumu `Err((kod, ileti))`
    fn call(&mut self, k: u8, body: &[u8]) -> Res<Result<(u8, Vec<u8>), (u32, String)>> {
        let id = self.send(k, body)?;
        loop {
            let (i, k, b) = self.reply()?;
            if i == id {
                return Ok(check(k, b));
            }
        }
    }

    fn path(&mut self, k: u8, p: &str, extra: &[u8]) -> Res<Result<(u8, Vec<u8>), (u32, String)>> {
        let mut b = text(p);
        b.extend_from_slice(extra);
        self.call(k, &b)
    }

    fn stat(&mut self, p: &str) -> Res<Option<Attrs>> {
        Ok(self.path(kind::STAT, p, &[])?.ok().and_then(|(_, b)| Attrs::read(&mut Reader(&b))))
    }

    fn handle(&mut self, k: u8, p: &str, extra: &[u8]) -> Res<Vec<u8>> {
        let (_, b) = self.path(k, p, extra)?.map_err(|e| larp::format!("{p}: {}", e.1))?;
        Ok(Reader(&b).bytes().unwrap_or_default().to_vec())
    }

    fn close(&mut self, h: &[u8]) -> Res<()> {
        let mut b = Vec::new();
        b.put_bytes(h);
        self.call(kind::CLOSE, &b)?.map(|_| ()).map_err(|e| e.1)
    }

    fn list(&mut self, p: &str) -> Res<Vec<(String, Attrs)>> {
        let h = self.handle(kind::OPENDIR, p, &[])?;
        let mut b = Vec::new();
        b.put_bytes(&h);
        let mut l = Vec::new();
        while let Ok((_, r)) = self.call(kind::READDIR, &b)? {
            l.extend(sftp::names(&r).unwrap_or_default().into_iter().filter(|n| n.0 != "." && n.0 != ".."));
        }
        self.close(&h)?;
        Ok(l)
    }
}

fn check(k: u8, b: Vec<u8>) -> Result<(u8, Vec<u8>), (u32, String)> {
    if k != kind::STATUS {
        return Ok((k, b));
    }
    let mut r = Reader(&b);
    let c = r.u32().unwrap_or(status::FAILURE);
    if c == status::OK {
        return Ok((k, b));
    }
    let t = match c {
        status::NO_SUCH_FILE => dil!("böyle bir dosya yok", "no such file").into(),
        status::PERMISSION_DENIED => dil!("erişim reddedildi", "permission denied").into(),
        _ => r.text().unwrap_or_default(),
    };
    Err((c, t))
}

/// İlerleme satırı (yalnızca terminalde)
struct Progress {
    name: String,
    total: u64,
    start: u64,
    last: u64,
    show: bool,
}

impl Progress {
    fn new(name: &str, total: u64) -> Progress {
        let now = time::uptime_ms();
        Progress { name: name.into(), total, start: now, last: 0, show: tty::is_tty(2) }
    }

    fn at(&mut self, n: u64, end: bool) {
        let now = time::uptime_ms();
        if !self.show || !end && now < self.last + 200 {
            return;
        }
        self.last = now;
        let rate = n * 1000 / (now - self.start).max(1);
        let pct = if self.total == 0 { 100 } else { (n * 100 / self.total).min(100) };
        eprint!("\r\x1b[K{}  {pct}%  {}  {}/{}{}", self.name, Bytes(n), Bytes(rate), dil!("sn", "s"), if end { "\n" } else { "" });
    }
}

fn mtime(a: &Attrs) -> Option<(u64, u64)> {
    a.times.map(|t| (t.0 as u64, t.1 as u64))
}

fn download(r: &mut Remote, from: &str, a: &Attrs, to: &str, keep: bool) -> Res<()> {
    let mut open = Vec::new();
    open.put_u32(flags::READ);
    Attrs::default().put(&mut open);
    let h = r.handle(kind::OPEN, from, &open)?;
    let out = File::create(to).map_err(|e| larp::format!("{to}: {e}"))?;
    let mut bar = Progress::new(from, a.size.unwrap_or(0));
    // Yanıtlar sırasız gelebilir; her biri kendi yerine yazılır
    let mut wait: BTreeMap<u32, (u64, usize)> = BTreeMap::new();
    let mut again: VecDeque<(u64, usize)> = VecDeque::new();
    let (mut at, mut got, mut end) = (0u64, 0u64, false);
    loop {
        while wait.len() < AHEAD && (!end || !again.is_empty()) {
            let (off, n) = again.pop_front().unwrap_or_else(|| {
                at += sftp::CHUNK as u64;
                (at - sftp::CHUNK as u64, sftp::CHUNK)
            });
            // Bilinen boyun ötesi için tek istek yeter (dosya büyümüş olabilir)
            end |= off >= a.size.unwrap_or(u64::MAX);
            let mut b = Vec::new();
            b.put_bytes(&h);
            b.put_u64(off);
            b.put_u32(n as u32);
            wait.insert(r.send(kind::READ, &b)?, (off, n));
        }
        if wait.is_empty() {
            break;
        }
        let (id, k, b) = r.reply()?;
        let Some((off, n)) = wait.remove(&id) else { continue };
        match check(k, b) {
            Ok((_, b)) => {
                let d = Reader(&b).bytes().unwrap_or_default();
                if d.is_empty() || d.len() > n {
                    return Err(dil!("beklenmedik SFTP yanıtı", "unexpected SFTP reply").into());
                }
                out.seek(off as i64, larp::abi::seek::SET).and_then(|_| out.write_all(d)).map_err(|e| larp::format!("{to}: {e}"))?;
                if d.len() < n {
                    again.push_back((off + d.len() as u64, n - d.len()));
                }
                got += d.len() as u64;
                bar.at(got, false);
            }
            Err((status::EOF, _)) => end = true,
            Err((_, t)) => return Err(larp::format!("{from}: {t}")),
        }
    }
    r.close(&h)?;
    bar.at(got, true);
    if let Some(m) = a.mode {
        let _ = users::chmod(to, m & if keep { 0o777 } else { 0o755 });
    }
    if let Some((x, m)) = mtime(a).filter(|_| keep) {
        let _ = fs::set_times(to, Some(x), Some(m));
    }
    Ok(())
}

fn upload(r: &mut Remote, from: &str, to: &str, keep: bool) -> Res<()> {
    let s = fs::metadata(from).map_err(|e| larp::format!("{from}: {e}"))?;
    let f = File::open(from).map_err(|e| larp::format!("{from}: {e}"))?;
    let a = Attrs { mode: Some(s.mode & 0o777), ..Default::default() };
    let mut open = Vec::new();
    open.put_u32(flags::WRITE | flags::CREATE | flags::TRUNCATE);
    a.put(&mut open);
    let h = r.handle(kind::OPEN, to, &open)?;
    let mut bar = Progress::new(from, s.size);
    let (mut at, mut waiting, mut end) = (0u64, 0, false);
    let mut buf = larp::vec![0; sftp::CHUNK];
    while !end || waiting > 0 {
        while waiting < AHEAD && !end {
            let n = f.read(&mut buf).map_err(|e| larp::format!("{from}: {e}"))?;
            if n == 0 {
                end = true;
                break;
            }
            let mut b = Vec::with_capacity(n + 32);
            b.put_bytes(&h);
            b.put_u64(at);
            b.put_bytes(&buf[..n]);
            r.send(kind::WRITE, &b)?;
            at += n as u64;
            waiting += 1;
        }
        if waiting > 0 {
            let (_, k, b) = r.reply()?;
            check(k, b).map_err(|e| larp::format!("{to}: {}", e.1))?;
            waiting -= 1;
            bar.at(at.saturating_sub((waiting * sftp::CHUNK) as u64), false);
        }
    }
    if keep {
        let mut b = Vec::new();
        b.put_bytes(&h);
        Attrs { times: Some((s.mtime as u32, s.mtime as u32)), ..a }.put(&mut b);
        let _ = r.call(kind::FSETSTAT, &b)?;
    }
    r.close(&h).map_err(|e| larp::format!("{to}: {e}"))?;
    bar.at(at, true);
    Ok(())
}

struct Flags {
    recursive: bool,
    keep: bool,
}

/// Sunucudan gelen ad: dizinin dışına çıkaran adlar kabul edilmez.
fn safe(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains('/')
}

fn get(r: &mut Remote, from: &str, to: &str, f: &Flags) -> Res<()> {
    let a = r.stat(from)?.ok_or_else(|| dil!(larp::format!("{from}: böyle bir dosya yok" => "{from}: no such file")))?;
    if !a.is_dir() {
        return download(r, from, &a, to, f.keep);
    }
    if !f.recursive {
        return Err(dil!(larp::format!("{from} bir dizin (-r gerekir)" => "{from} is a directory (use -r)")));
    }
    if !fs::is_dir(to) {
        fs::create_dir(to).map_err(|e| larp::format!("{to}: {e}"))?;
    }
    for (n, _) in r.list(from)? {
        if safe(&n) {
            get(r, &fs::join(from, &n), &fs::join(to, &n), f)?;
        }
    }
    Ok(())
}

fn put(r: &mut Remote, from: &str, to: &str, f: &Flags) -> Res<()> {
    if !fs::is_dir(from) {
        return upload(r, from, to, f.keep);
    }
    if !f.recursive {
        return Err(dil!(larp::format!("{from} bir dizin (-r gerekir)" => "{from} is a directory (use -r)")));
    }
    if !r.stat(to)?.is_some_and(|a| a.is_dir()) {
        let mut a = Vec::new();
        Attrs { mode: Some(0o755), ..Default::default() }.put(&mut a);
        r.path(kind::MKDIR, to, &a)?.map_err(|e| larp::format!("{to}: {}", e.1))?;
    }
    for e in fs::read_dir(from).map_err(|e| larp::format!("{from}: {e}"))? {
        if safe(&e.name) {
            put(r, &fs::join(from, &e.name), &fs::join(to, &e.name), f)?;
        }
    }
    Ok(())
}

/// `sunucu:yol` mu? İlk `/`dan önceki `:` ayırır; IPv6 köşeli ayraçta.
fn split(s: &str) -> Option<(&str, &str)> {
    let from = s.find("]:").map_or(0, |i| i + 1);
    let i = from + s[from..].find(':')?;
    (i > 0 && !s[..i].contains('/')).then(|| (&s[..i], &s[i + 1..]))
}

fn main() -> i32 {
    let a = cli::parse("Pi");
    if a.help_requested() || a.free.len() < 2 {
        cli::usage(dil!(
            "scp [-r] [-p] [-P PORT] [-i ANAHTAR] KAYNAK... HEDEF
  Uzaktaki dosya: [KULLANICI@]SUNUCU:YOL
  -r  dizinleri içindekilerle kopyala
  -p  tarih ve izinleri koru
  -P  bağlanılacak port (22)
  -i  gizli anahtar dosyası
  --kabul  ilk kez görülen sunucuyu sormadan kaydet",
            "scp [-r] [-p] [-P PORT] [-i KEY] SOURCE... TARGET
  Remote file: [USER@]HOST:PATH
  -r  copy directories with their contents
  -p  keep times and permissions
  -P  port to connect to (22)
  -i  private key file
  --accept  save a server seen for the first time without asking"
        ));
        return 2;
    }
    let port = a.value('P').unwrap_or("22").parse().unwrap_or_else(|_| cli::fail(dil!("geçersiz port", "invalid port")));
    let o = Options { keys: a.value('i').map(String::from).into_iter().collect(), accept_new: a.has_long("kabul") || a.has_long("accept"), verbose: a.has('v') };
    let f = Flags { recursive: a.has('r'), keep: a.has('p') };
    let (to, from) = a.free.split_last().unwrap();
    match run(from, to, port, &o, &f) {
        Ok(()) => 0,
        Err(e) => {
            cli::error(e);
            1
        }
    }
}

fn run(from: &[&str], to: &str, port: u16, o: &Options, f: &Flags) -> Res<()> {
    let name = |p: &str| fs::file_name(p.trim_end_matches('/')).to_string();
    let not_dir = || dil!(larp::format!("{to}: bir dizin değil" => "{to}: not a directory"));
    if let Some((host, path)) = split(to) {
        if from.iter().any(|s| split(s).is_some()) {
            return Err(dil!("iki uzak bilgisayar arasında kopyalama yok", "copying between two remote hosts is not supported").into());
        }
        let path = if path.is_empty() { "." } else { path };
        let mut r = Remote::open(&Target::parse(host, None, port), o)?;
        let dir = r.stat(path)?.is_some_and(|a| a.is_dir());
        if !dir && (from.len() > 1 || path.ends_with('/')) {
            return Err(not_dir());
        }
        for s in from {
            let t = if dir { fs::join(path, &name(s)) } else { path.to_string() };
            put(&mut r, s, &t, f)?;
        }
        r.s.end();
        return Ok(());
    }
    let dir = fs::is_dir(to);
    if !dir && (from.len() > 1 || to.ends_with('/')) {
        return Err(not_dir());
    }
    let mut last: Option<(String, Remote)> = None;
    for s in from {
        let (host, path) = split(s).ok_or(dil!("kaynak ya da hedef uzakta olmalı (sunucu:yol); yerel kopya için cp", "the source or the target must be remote (host:path); use cp for local copies"))?;
        if last.as_ref().is_none_or(|l| l.0 != host) {
            last = Some((host.into(), Remote::open(&Target::parse(host, None, port), o)?));
        }
        let r = &mut last.as_mut().unwrap().1;
        let path = if path.is_empty() { "." } else { path };
        let base = name(path);
        let t = if dir && safe(&base) { fs::join(to, &base) } else { to.to_string() };
        get(r, path, &t, f)?;
    }
    if let Some((_, r)) = &mut last {
        r.s.end();
    }
    Ok(())
}
