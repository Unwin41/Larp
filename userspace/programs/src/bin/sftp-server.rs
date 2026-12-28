//! /bin/sftp-server — SFTP 3 sunucusu; sshd kullanıcının kimliğiyle başlatır.
//! İletiler standart giriş ve çıkıştan akar.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::collections::BTreeMap;
use larp::abi::{FileType, Stat, errno};
use larp::fs::{self, File, flags as open};
use larp::ssh::sftp::{self, Attrs, Frames, flags, kind, status};
use larp::ssh::wire::{Reader, Writer};
use larp::{String, Vec, io, sys, time, users};

larp::main!(main);

/// Bir istemcinin açabileceği dosya sayısı
const MAX_HANDLES: usize = 64;
/// Tek READDIR yanıtındaki ad sayısı
const NAMES: usize = 64;

enum Handle {
    File(File, bool),
    Dir(String, Vec<fs::DirEntry>),
}

fn attrs(s: &Stat) -> Attrs {
    let kind = match FileType::from_u8(s.kind).unwrap_or(FileType::File) {
        FileType::Directory => sftp::S_IFDIR,
        FileType::Symlink => sftp::S_IFLNK,
        FileType::CharDevice => sftp::S_IFCHR,
        _ => sftp::S_IFREG,
    };
    Attrs { size: Some(s.size), owner: Some((s.uid, s.gid)), mode: Some(kind | s.mode & 0o7777), times: Some((s.mtime as u32, s.mtime as u32)) }
}

/// `ls -l` satırı (istemciler olduğu gibi gösterir)
fn long_name(name: &str, a: &Attrs) -> String {
    let m = a.mode.unwrap_or(0);
    let mut s = String::new();
    s.push(match m & sftp::S_IFMT {
        sftp::S_IFDIR => 'd',
        sftp::S_IFLNK => 'l',
        sftp::S_IFCHR => 'c',
        _ => '-',
    });
    for i in (0..9).rev() {
        s.push(if m >> i & 1 == 1 { ['x', 'w', 'r'][i % 3] } else { '-' });
    }
    let (u, g) = a.owner.unwrap_or_default();
    let d = time::DateTime::from_unix(a.times.unwrap_or_default().1 as u64);
    larp::format!("{s} 1 {:8} {:8} {:10} {d} {name}", users::user_name(u), users::group_name(g), a.size.unwrap_or(0))
}

fn code(e: larp::Error) -> u32 {
    match e.code() {
        errno::ENOENT | errno::ENOTDIR => status::NO_SUCH_FILE,
        errno::EACCES | errno::EPERM | errno::EROFS => status::PERMISSION_DENIED,
        _ => status::FAILURE,
    }
}

type Reply = Result<(u8, Vec<u8>), (u32, String)>;

fn fail(e: larp::Error) -> (u32, String) {
    (code(e), larp::format!("{e}"))
}

fn bad() -> (u32, String) {
    (status::BAD_MESSAGE, "bad message".into())
}

fn done() -> Reply {
    Err((status::OK, String::new()))
}

/// Göreli yolu mutlak yapar, `.` ve `..`ları sadeleştirir.
fn absolute(p: &str) -> String {
    let full = if p.starts_with('/') { p.into() } else { fs::join(&larp::env::current_dir().unwrap_or_else(|_| "/".into()), p) };
    let mut l: Vec<&str> = Vec::new();
    for c in full.split('/') {
        match c {
            "" | "." => {}
            ".." => _ = l.pop(),
            c => l.push(c),
        }
    }
    larp::format!("/{}", l.join("/"))
}

fn names(l: &[(String, Attrs)]) -> Reply {
    let mut b = Vec::new();
    b.put_u32(l.len() as u32);
    for (n, a) in l {
        b.put_bytes(n.as_bytes());
        b.put_bytes(long_name(n, a).as_bytes());
        a.put(&mut b);
    }
    Ok((kind::NAME, b))
}

fn apply(path: &str, a: &Attrs) -> larp::Result<()> {
    if let Some(n) = a.size {
        File::open_with(path, open::WRITE)?.set_len(n)?;
    }
    if let Some(m) = a.mode {
        users::chmod(path, m & 0o7777)?;
    }
    if let Some((u, g)) = a.owner {
        users::chown(path, Some(u), Some(g))?;
    }
    if let Some((x, m)) = a.times {
        fs::set_times(path, Some(x as u64), Some(m as u64))?;
    }
    Ok(())
}

#[derive(Default)]
struct Server {
    handles: BTreeMap<u32, (Handle, String)>,
    next: u32,
}

impl Server {
    fn add(&mut self, h: Handle, path: &str) -> Reply {
        if self.handles.len() >= MAX_HANDLES {
            return Err((status::FAILURE, "too many open files".into()));
        }
        self.next += 1;
        self.handles.insert(self.next, (h, path.into()));
        let mut b = Vec::new();
        b.put_bytes(&self.next.to_be_bytes());
        Ok((kind::HANDLE, b))
    }

    fn get(&mut self, r: &mut Reader) -> Result<&mut (Handle, String), (u32, String)> {
        let id = r.bytes().and_then(|b| b.try_into().ok()).map(u32::from_be_bytes).ok_or_else(bad)?;
        self.handles.get_mut(&id).ok_or_else(|| (status::FAILURE, "invalid handle".into()))
    }

    fn handle(&mut self, k: u8, r: &mut Reader) -> Reply {
        let path = |r: &mut Reader| r.text().map(|p| if p.is_empty() { ".".into() } else { p }).ok_or_else(bad);
        let ok = |e: larp::Result<()>| e.map_err(fail).and_then(|_| done());
        let stat = |s: larp::Result<Stat>| {
            let mut b = Vec::new();
            attrs(&s.map_err(fail)?).put(&mut b);
            Ok((kind::ATTRS, b))
        };
        match k {
            kind::OPEN => {
                let p = path(r)?;
                let (f, a) = (r.u32().ok_or_else(bad)?, Attrs::read(r).ok_or_else(bad)?);
                let mut o = 0;
                for (bit, to) in [
                    (flags::READ, open::READ),
                    (flags::WRITE, open::WRITE),
                    (flags::APPEND, open::APPEND),
                    (flags::CREATE, open::CREATE),
                    (flags::TRUNCATE, open::TRUNCATE),
                    (flags::EXCLUSIVE, open::EXCLUSIVE),
                ] {
                    o |= if f & bit != 0 { to } else { 0 };
                }
                if fs::is_dir(&p) {
                    return Err((status::FAILURE, "is a directory".into()));
                }
                let new = f & flags::CREATE != 0 && !fs::exists(&p);
                // İzinleri dar istenen dosya hiçbir an başkasına açık olmasın
                if new && a.mode.is_some_and(|m| m & 0o077 == 0) {
                    o |= open::PRIVATE;
                }
                let file = File::open_with(&p, o).map_err(fail)?;
                if let Some(m) = a.mode.filter(|_| new) {
                    let _ = users::chmod(&p, m & 0o777);
                }
                self.add(Handle::File(file, f & flags::APPEND != 0), &p)
            }
            kind::CLOSE => {
                let id = r.bytes().and_then(|b| b.try_into().ok()).map(u32::from_be_bytes).ok_or_else(bad)?;
                self.handles.remove(&id).map(|_| ()).ok_or_else(|| (status::FAILURE, "invalid handle".into()))?;
                done()
            }
            kind::READ => {
                let (Handle::File(f, _), _) = self.get(r)? else { return Err(bad()) };
                let (off, n) = (r.u64().ok_or_else(bad)?, r.u32().ok_or_else(bad)?);
                f.seek(off as i64, larp::abi::seek::SET).map_err(fail)?;
                let mut buf = larp::vec![0; (n as usize).min(sftp::CHUNK * 2)];
                let mut got = 0;
                while got < buf.len() {
                    match f.read(&mut buf[got..]).map_err(fail)? {
                        0 => break,
                        n => got += n,
                    }
                }
                if got == 0 {
                    return Err((status::EOF, String::new()));
                }
                let mut b = Vec::with_capacity(got + 4);
                b.put_bytes(&buf[..got]);
                Ok((kind::DATA, b))
            }
            kind::WRITE => {
                let (Handle::File(f, append), _) = self.get(r)? else { return Err(bad()) };
                let (off, d) = (r.u64().ok_or_else(bad)?, r.bytes().ok_or_else(bad)?);
                if !*append {
                    f.seek(off as i64, larp::abi::seek::SET).map_err(fail)?;
                }
                ok(f.write_all(d))
            }
            kind::LSTAT => stat(fs::symlink_metadata(&path(r)?)),
            kind::STAT => stat(fs::metadata(&path(r)?)),
            kind::FSTAT => {
                let (h, p) = self.get(r)?;
                stat(match h {
                    Handle::File(f, _) => f.stat(),
                    Handle::Dir(..) => fs::metadata(p),
                })
            }
            kind::SETSTAT => {
                let p = path(r)?;
                ok(apply(&p, &Attrs::read(r).ok_or_else(bad)?))
            }
            kind::FSETSTAT => {
                let p = self.get(r)?.1.clone();
                ok(apply(&p, &Attrs::read(r).ok_or_else(bad)?))
            }
            kind::OPENDIR => {
                let p = path(r)?;
                let mut l = fs::read_dir(&p).map_err(fail)?;
                l.reverse();
                self.add(Handle::Dir(p.clone(), l), &p)
            }
            kind::READDIR => {
                let (Handle::Dir(p, l), _) = self.get(r)? else { return Err(bad()) };
                if l.is_empty() {
                    return Err((status::EOF, String::new()));
                }
                let part: Vec<_> = l.split_off(l.len().saturating_sub(NAMES)).into_iter().rev().map(|e| (fs::symlink_metadata(&fs::join(p, &e.name)).map(|s| attrs(&s)).unwrap_or_default(), e.name)).map(|(a, n)| (n, a)).collect();
                names(&part)
            }
            kind::REMOVE => {
                let p = path(r)?;
                if fs::is_real_dir(&p) {
                    return Err((status::FAILURE, "is a directory".into()));
                }
                ok(fs::remove(&p))
            }
            kind::RMDIR => {
                let p = path(r)?;
                if !fs::is_real_dir(&p) {
                    return Err((status::FAILURE, "not a directory".into()));
                }
                ok(fs::remove(&p))
            }
            kind::MKDIR => {
                let p = path(r)?;
                fs::create_dir(&p).map_err(fail)?;
                if let Some(m) = Attrs::read(r).and_then(|a| a.mode) {
                    let _ = users::chmod(&p, m & 0o777);
                }
                done()
            }
            kind::REALPATH => {
                let p = absolute(&path(r)?);
                names(&[(fs::canonicalize(&p).unwrap_or(p), Attrs::default())])
            }
            kind::RENAME => {
                let (a, b) = (path(r)?, path(r)?);
                // Sürüm 3: var olan hedefin üzerine yazılmaz
                if fs::symlink_metadata(&b).is_ok() {
                    return Err((status::FAILURE, "target exists".into()));
                }
                ok(fs::rename(&a, &b))
            }
            kind::READLINK => names(&[(fs::read_link(&path(r)?).map_err(fail)?, Attrs::default())]),
            // OpenSSH'in sırası: önce hedef, sonra bağ
            kind::SYMLINK => {
                let (target, link) = (path(r)?, path(r)?);
                ok(fs::symlink(&target, &link))
            }
            kind::EXTENDED => match r.bytes() {
                Some(b"posix-rename@openssh.com") => {
                    let (a, b) = (path(r)?, path(r)?);
                    ok(fs::rename(&a, &b))
                }
                Some(b"hardlink@openssh.com") => {
                    let (a, b) = (path(r)?, path(r)?);
                    ok(fs::hard_link(&a, &b))
                }
                Some(b"fsync@openssh.com") => {
                    fs::sync();
                    done()
                }
                _ => Err((status::UNSUPPORTED, "unsupported".into())),
            },
            _ => Err((status::UNSUPPORTED, "unsupported".into())),
        }
    }
}

fn main() -> i32 {
    let mut s = Server::default();
    let mut frames = Frames::default();
    let mut buf = larp::vec![0u8; 65536];
    loop {
        let mut out = Vec::new();
        loop {
            let (k, body) = match frames.next() {
                Ok(Some(f)) => f,
                Ok(None) => break,
                Err(()) => return 1,
            };
            if k == kind::INIT {
                let mut b = Vec::new();
                b.put_u32(3);
                for e in ["posix-rename@openssh.com", "hardlink@openssh.com", "fsync@openssh.com"] {
                    b.put_bytes(e.as_bytes());
                    b.put_bytes(b"1");
                }
                out.extend(sftp::frame(kind::VERSION, None, &b));
                continue;
            }
            let mut r = Reader(&body);
            let Some(id) = r.u32() else { return 1 };
            let (k, b) = s.handle(k, &mut r).unwrap_or_else(|(c, t)| {
                let mut b = Vec::new();
                b.put_u32(c);
                b.put_bytes(t.as_bytes());
                b.put_bytes(b"");
                (kind::STATUS, b)
            });
            out.extend(sftp::frame(k, Some(id), &b));
            if out.len() > 1 << 20 {
                break;
            }
        }
        if !out.is_empty() {
            if io::write_all(1, &out).is_err() {
                return 0;
            }
            continue;
        }
        match sys::read(0, &mut buf) {
            Ok(n) if n > 0 => frames.feed(&buf[..n]),
            _ => return 0,
        }
    }
}
