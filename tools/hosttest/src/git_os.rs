//! `liblarp::git::os`un Linux karşılığı. "ssh" yalnızca `sh -c`dir, HTTP de
//! şifresiz ve yerel: amaç git'in kendisini denemek.

use super::object::Res;
use std::io::{Read, Write};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;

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

fn meta(m: std::fs::Metadata) -> Meta {
    let t = m.file_type();
    let kind = if t.is_file() {
        FileKind::File
    } else if t.is_dir() {
        FileKind::Dir
    } else if t.is_symlink() {
        FileKind::Link
    } else {
        FileKind::Other
    };
    Meta { kind, mode: m.mode() & 0o7777, size: m.len(), mtime: m.mtime() as u32, ctime: m.ctime() as u32, ino: m.ino() as u32, uid: m.uid(), gid: m.gid() }
}

pub fn lstat(p: &str) -> Option<Meta> {
    std::fs::symlink_metadata(p).ok().map(meta)
}

pub fn stat(p: &str) -> Option<Meta> {
    std::fs::metadata(p).ok().map(meta)
}

fn named<T>(p: &str, r: std::io::Result<T>) -> Res<T> {
    r.map_err(|e| format!("{p}: {e}"))
}

pub fn read(p: &str) -> Res<Vec<u8>> {
    named(p, std::fs::read(p))
}

pub fn read_link(p: &str) -> Res<String> {
    named(p, std::fs::read_link(p)).map(|l| l.to_string_lossy().into_owned())
}

pub fn list(p: &str) -> Res<Vec<String>> {
    Ok(named(p, std::fs::read_dir(p))?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
}

pub fn mkdirs(p: &str) -> Res<()> {
    named(p, std::fs::create_dir_all(p))
}

pub fn remove(p: &str) -> Res<()> {
    let dir = lstat(p).is_some_and(|m| m.kind == FileKind::Dir);
    named(p, if dir { std::fs::remove_dir(p) } else { std::fs::remove_file(p) })
}

pub fn rename(a: &str, b: &str) -> Res<()> {
    named(b, std::fs::rename(a, b))
}

pub fn write(p: &str, d: &[u8]) -> Res<()> {
    named(p, std::fs::write(p, d))
}

pub fn create_new(p: &str, d: &[u8]) -> Res<bool> {
    match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(p) {
        Ok(mut f) => named(p, f.write_all(d)).map(|_| true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("{p}: {e}")),
    }
}

pub fn append(p: &str, d: &[u8]) -> Res<()> {
    named(p, std::fs::OpenOptions::new().append(true).create(true).open(p).and_then(|mut f| f.write_all(d)))
}

pub fn symlink(target: &str, p: &str) -> Res<()> {
    named(p, std::os::unix::fs::symlink(target, p))
}

pub fn chmod(p: &str, mode: u32) -> Res<()> {
    named(p, std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)))
}

pub struct File(std::fs::File, String);

impl File {
    pub fn open(p: &str) -> Res<File> {
        Ok(File(named(p, std::fs::File::open(p))?, p.into()))
    }

    pub fn len(&self) -> Res<u64> {
        named(&self.1, self.0.metadata()).map(|m| m.len())
    }

    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> Res<()> {
        named(&self.1, self.0.read_exact_at(buf, off))
    }
}

pub fn var(n: &str) -> Option<String> {
    std::env::var(n).ok()
}

pub fn cwd() -> Res<String> {
    named(".", std::env::current_dir()).map(|d| d.to_string_lossy().into_owned())
}

pub fn chdir(p: &str) -> Res<()> {
    named(p, std::env::set_current_dir(p))
}

pub fn real_path(p: &str) -> Res<String> {
    named(p, std::fs::canonicalize(p)).map(|d| d.to_string_lossy().into_owned())
}

pub fn home() -> String {
    var("HOME").unwrap_or_default()
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

pub fn zone(_t: i64) -> i32 {
    0
}

pub fn is_tty() -> bool {
    false
}

pub fn screen() -> (usize, usize) {
    (80, 24)
}

pub fn out(d: &[u8]) -> bool {
    let mut o = std::io::stdout();
    o.write_all(d).and_then(|_| o.flush()).is_ok()
}

pub fn err(s: &str) {
    eprint!("{s}");
}

pub fn stdin(buf: &mut [u8]) -> usize {
    std::io::stdin().read(buf).unwrap_or(0)
}

pub fn stdin_all() -> Vec<u8> {
    let mut v = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut v);
    v
}

pub fn edit(path: &str) -> Res<()> {
    let e = var("GIT_EDITOR").ok_or("GIT_EDITOR yok")?;
    let s = named(&e, Command::new("sh").arg("-c").arg(format!("{e} \"$@\"")).arg("sh").arg(path).status())?;
    if s.success() { Ok(()) } else { Err(format!("{e}: {s}")) }
}

pub fn page(_d: &[u8]) -> bool {
    false
}

pub fn ask(_q: &str, _echo: bool) -> Option<String> {
    var("GIT_LARP_CEVAP")
}

pub struct Reply {
    pub status: u16,
    pub url: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub struct Http {
    tell: Rc<dyn Fn(usize)>,
}

impl Http {
    pub fn new(_insecure: bool, tell: Rc<dyn Fn(usize)>) -> Http {
        Http { tell }
    }

    pub fn request(&mut self, url: &str, headers: Vec<(String, String)>, post: Option<(&str, Vec<u8>)>) -> Res<Reply> {
        let bad = || format!("geçersiz adres: {url}");
        let rest = url.strip_prefix("http://").ok_or_else(bad)?;
        let (host, path) = rest.split_once('/').ok_or_else(bad)?;
        let mut s = named(url, std::net::TcpStream::connect(host))?;
        let mut q = format!("{} /{path} HTTP/1.0\r\nHost: {host}\r\n", if post.is_some() { "POST" } else { "GET" });
        headers.iter().for_each(|(k, v)| q += &format!("{k}: {v}\r\n"));
        let body = match post {
            Some((t, b)) => {
                q += &format!("Content-Type: {t}\r\nContent-Length: {}\r\n", b.len());
                b
            }
            None => Vec::new(),
        };
        named(url, s.write_all((q + "\r\n").as_bytes()).and_then(|_| s.write_all(&body)))?;
        let mut d = Vec::new();
        named(url, s.read_to_end(&mut d))?;
        (self.tell)(d.len());
        let n = d.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(bad)?;
        let head = String::from_utf8_lossy(&d[..n]).into_owned();
        let status = head.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or_else(bad)?;
        let content_type = head.lines().find_map(|l| l.split_once(": ").filter(|h| h.0.eq_ignore_ascii_case("content-type")).map(|h| h.1.to_string())).unwrap_or_default();
        Ok(Reply { status, url: url.into(), content_type, body: d.split_off(n + 4) })
    }
}

pub struct Remote {
    c: Child,
}

impl Remote {
    pub fn run(_user: Option<&str>, _host: &str, _port: u16, command: &str) -> Res<Remote> {
        let c = Command::new("sh").arg("-c").arg(command).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        Ok(Remote { c: named("sh", c)? })
    }

    pub fn write(&mut self, d: &[u8]) -> Res<()> {
        named("ssh", self.c.stdin.as_mut().ok_or("kapalı")?.write_all(d))
    }

    pub fn finish(&mut self) -> Res<()> {
        self.c.stdin = None;
        Ok(())
    }

    pub fn read(&mut self, b: &mut [u8]) -> Res<usize> {
        named("ssh", self.c.stdout.as_mut().unwrap().read(b))
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.c.stdin = None;
        let _ = self.c.wait();
    }
}
