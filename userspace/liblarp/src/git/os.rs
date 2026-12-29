//! git'in işletim sisteminden istediği her şey. Ana makinedeki testler bu
//! modülün yerine kendi karşılığını koyar (`tools/hosttest/src/git_os.rs`).

use super::object::Res;
use crate::abi::errno;
use crate::process::Command;
use crate::ssh::Item;
use crate::ssh::link::text;
use crate::sshnet::{self, Options, Session, Target};
use crate::web::url::Url;
use crate::webnet::{Extra, Fail, Net, Request};
use crate::{String, ToString, Vec, dil, env, format, fs, io, sync, time, tty, users};
use alloc::collections::VecDeque;
use alloc::rc::Rc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FileKind {
    File,
    Dir,
    Link,
    Other,
}

#[derive(Clone, Debug)]
pub struct Meta {
    pub kind: FileKind,
    pub mode: u32,
    pub size: u64,
    pub mtime: u32,
    pub ctime: u32,
    pub ino: u32,
    pub uid: u32,
    pub gid: u32,
}

fn meta(s: fs::Stat) -> Meta {
    let kind = match fs::FileType::from_u8(s.kind) {
        Some(fs::FileType::File) => FileKind::File,
        Some(fs::FileType::Directory) => FileKind::Dir,
        Some(fs::FileType::Symlink) => FileKind::Link,
        _ => FileKind::Other,
    };
    Meta { kind, mode: s.mode, size: s.size, mtime: s.mtime as u32, ctime: s.ctime as u32, ino: s.inode as u32, uid: s.uid, gid: s.gid }
}

/// Son bağ izlenmez.
pub fn lstat(p: &str) -> Option<Meta> {
    fs::symlink_metadata(p).ok().map(meta)
}

pub fn stat(p: &str) -> Option<Meta> {
    fs::metadata(p).ok().map(meta)
}

fn named<T>(p: &str, r: crate::Result<T>) -> Res<T> {
    r.map_err(|e| format!("{p}: {e}"))
}

pub fn read(p: &str) -> Res<Vec<u8>> {
    named(p, fs::read(p))
}

pub fn read_link(p: &str) -> Res<String> {
    named(p, fs::read_link(p))
}

/// Dizindeki adlar
pub fn list(p: &str) -> Res<Vec<String>> {
    Ok(named(p, fs::read_dir(p))?.into_iter().map(|e| e.name).filter(|n| n != "." && n != "..").collect())
}

pub fn mkdirs(p: &str) -> Res<()> {
    named(p, fs::create_dir_all(p))
}

/// Dosya, bağ ya da boş dizin
pub fn remove(p: &str) -> Res<()> {
    named(p, fs::remove(p))
}

pub fn rename(a: &str, b: &str) -> Res<()> {
    named(b, fs::rename(a, b))
}

pub fn write(p: &str, d: &[u8]) -> Res<()> {
    named(p, fs::write(p, d))
}

/// Dosyayı yalnızca yoksa oluşturur (kilit dosyaları); varsa `false`.
pub fn create_new(p: &str, d: &[u8]) -> Res<bool> {
    match fs::File::open_with(p, fs::flags::WRITE | fs::flags::CREATE | fs::flags::EXCLUSIVE) {
        Ok(f) => named(p, f.write_all(d)).map(|_| true),
        Err(e) if e.0 == errno::EEXIST => Ok(false),
        Err(e) => Err(format!("{p}: {e}")),
    }
}

pub fn append(p: &str, d: &[u8]) -> Res<()> {
    named(p, fs::append(p, d))
}

pub fn symlink(target: &str, p: &str) -> Res<()> {
    named(p, fs::symlink(target, p))
}

pub fn chmod(p: &str, mode: u32) -> Res<()> {
    named(p, users::chmod(p, mode))
}

pub struct File {
    f: sync::Mutex<fs::File>,
    path: String,
}

impl File {
    pub fn open(p: &str) -> Res<File> {
        Ok(File { f: sync::Mutex::new(named(p, fs::File::open(p))?), path: p.into() })
    }

    pub fn len(&self) -> Res<u64> {
        named(&self.path, self.f.lock().stat()).map(|s| s.size)
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> Res<()> {
        let f = self.f.lock();
        named(&self.path, f.seek(off as i64, 0))?;
        let mut n = 0;
        while n < buf.len() {
            match named(&self.path, f.read(&mut buf[n..]))? {
                0 => return Err(dil!(format!("{}: dosya kısa" => "{}: the file is too short", self.path))),
                k => n += k,
            }
        }
        Ok(())
    }
}

pub fn var(n: &str) -> Option<String> {
    env::var(n)
}

pub fn cwd() -> Res<String> {
    env::current_dir().map_err(|e| e.to_string())
}

pub fn chdir(p: &str) -> Res<()> {
    named(p, env::set_current_dir(p))
}

/// Mutlak ve bağları çözülmüş yol
pub fn real_path(p: &str) -> Res<String> {
    named(p, fs::canonicalize(p))
}

pub fn home() -> String {
    env::var("HOME").unwrap_or_else(sshnet::home)
}

pub fn now() -> i64 {
    time::unix_time() as i64
}

/// Yerel saat farkı (dakika)
pub fn zone(_t: i64) -> i32 {
    (time::tz_offset() / 60) as i32
}

pub fn is_tty() -> bool {
    tty::is_tty(io::STDOUT)
}

/// Terminalin sütun ve satırları
pub fn screen() -> (usize, usize) {
    tty::size()
}

/// Standart çıktı; okuyan kapattıysa `false`
pub fn out(d: &[u8]) -> bool {
    io::write_all(io::STDOUT, d).is_ok()
}

pub fn err(s: &str) {
    let _ = io::write_all(io::STDERR, s.as_bytes());
}

pub fn stdin(buf: &mut [u8]) -> usize {
    crate::sys::read(io::STDIN, buf).unwrap_or(0)
}

pub fn stdin_all() -> Vec<u8> {
    io::read_to_end(io::STDIN).unwrap_or_default()
}

fn find_program(name: &str) -> String {
    if name.contains('/') { name.into() } else { format!("/bin/{name}") }
}

/// Dosyayı metin düzenleyicide açar.
pub fn edit(path: &str) -> Res<()> {
    let editor = ["GIT_EDITOR", "VISUAL", "EDITOR"].iter().find_map(|n| env::var(n).filter(|v| !v.is_empty())).unwrap_or_else(|| "edit".into());
    let mut words = editor.split_whitespace();
    let mut c = Command::new(&find_program(words.next().unwrap_or("edit")));
    c.args(words).arg(path);
    match c.status() {
        Ok(0) => Ok(()),
        Ok(n) => Err(dil!(format!("düzenleyici ({editor}) {n} koduyla bitti" => "the editor ({editor}) ended with code {n}"))),
        Err(e) => Err(format!("{editor}: {e}")),
    }
}

/// Uzun çıktıyı sayfa sayfa gösterir.
pub fn page(d: &[u8]) -> bool {
    let run = || -> crate::Result<()> {
        let (r, w) = fs::pipe()?;
        let mut c = Command::new("/bin/less");
        c.fd(0, r.fd()).fd(1, 1).fd(2, 2);
        let child = c.spawn()?;
        drop(r);
        let _ = w.write_all(d);
        drop(w);
        child.wait().map(|_| ())
    };
    run().is_ok()
}

pub fn ask(q: &str, echo: bool) -> Option<String> {
    sshnet::ask(q, echo)
}

// ───────────────────────────── Ağ ─────────────────────────────

pub struct Reply {
    pub status: u16,
    /// Yönlendirmelerden sonraki adres
    pub url: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub struct Http {
    net: Net,
}

impl Http {
    /// `tell`: gelen bayt sayısıyla çağrılır
    pub fn new(insecure: bool, tell: Rc<dyn Fn(usize)>) -> Http {
        let mut net = Net::shared(Default::default(), "git/2.43.0 (Larp)", insecure, None);
        net.limit = super::MAX_PACK;
        net.on_data = Some(tell);
        Http { net }
    }

    /// `post`: (içerik türü, gövde)
    pub fn request(&mut self, url: &str, headers: Vec<(String, String)>, post: Option<(&str, Vec<u8>)>) -> Res<Reply> {
        let u = Url::parse(url).filter(|u| u.is_http()).ok_or_else(|| dil!(format!("geçersiz adres: {url}" => "invalid address: {url}")))?;
        let req = Request { url: u, body: post.map(|(t, b)| (t.to_string(), b)) };
        let method = if req.body.is_some() { "POST" } else { "GET" };
        let extra = Extra { method: method.into(), headers, cookies: false };
        match self.net.exchange(req, extra, Default::default(), &|_| {}) {
            Ok(r) if r.partial => Err(dil!("bağlantı yarıda koptu", "the connection was cut off").into()),
            Ok(r) => Ok(Reply { status: r.status, url: r.url.to_string(), content_type: r.header("content-type").unwrap_or("").into(), body: r.body }),
            Err(Fail::Message(m)) => Err(m),
            Err(Fail::Cancelled) => Err(dil!("iptal edildi", "cancelled").into()),
        }
    }
}

/// Uzaktaki bir komutun giriş ve çıkışı
pub struct Remote {
    s: Session,
    id: u32,
    buf: VecDeque<u8>,
    eof: bool,
}

impl Remote {
    /// `ssh kullanıcı@sunucu komut`
    pub fn run(user: Option<&str>, host: &str, port: u16, command: &str) -> Res<Remote> {
        let t = Target::parse(host, user, port);
        let mut s = sshnet::connect(&t, &Options::default())?;
        let id = s.link.open_session();
        loop {
            match s.wait()? {
                Item::Opened(n) if n == id => s.link.ask(id, "exec", true, &text(command)),
                Item::Answer(n, true) if n == id => break,
                Item::Answer(..) | Item::OpenFailed(..) => return Err(dil!("sunucu komutu çalıştırmadı", "the server refused to run the command").into()),
                _ => {}
            }
        }
        Ok(Remote { s, id, buf: VecDeque::new(), eof: false })
    }

    fn step(&mut self) -> Res<()> {
        match self.s.wait()? {
            Item::Data(n, d) if n == self.id => self.buf.extend(d),
            Item::Extra(n, d) if n == self.id => err(&super::ui::clean(&String::from_utf8_lossy(&d))),
            Item::Eof(n) | Item::Closed(n) if n == self.id => self.eof = true,
            _ => {}
        }
        Ok(())
    }

    pub fn write(&mut self, d: &[u8]) -> Res<()> {
        for c in d.chunks(32 * 1024) {
            self.s.link.write(self.id, c);
            self.s.flush()?;
            while self.s.link.backlog(self.id) > 1 << 20 && !self.eof {
                let mut f = [self.s.wants()];
                io::poll(&mut f, None);
                self.s.ready(f[0].revents)?;
                while let Some(i) = self.s.item()? {
                    if let Item::Data(_, d) = i {
                        self.buf.extend(d);
                    }
                }
            }
        }
        Ok(())
    }

    /// Yazma bitti
    pub fn finish(&mut self) -> Res<()> {
        self.s.link.finish(self.id);
        self.s.flush()
    }

    /// En çok `b.len()` bayt; 0: son
    pub fn read(&mut self, b: &mut [u8]) -> Res<usize> {
        while self.buf.is_empty() && !self.eof {
            self.step()?;
        }
        let n = b.len().min(self.buf.len());
        for (x, y) in b.iter_mut().zip(self.buf.drain(..n)) {
            *x = y;
        }
        Ok(n)
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.s.end();
    }
}
