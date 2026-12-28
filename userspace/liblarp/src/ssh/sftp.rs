//! SFTP 3 (draft-ietf-secsh-filexfer-02): iletiler ve dosya öznitelikleri.

use alloc::string::String;
use alloc::vec::Vec;

use super::wire::{Reader, Writer};

pub mod kind {
    pub const INIT: u8 = 1;
    pub const VERSION: u8 = 2;
    pub const OPEN: u8 = 3;
    pub const CLOSE: u8 = 4;
    pub const READ: u8 = 5;
    pub const WRITE: u8 = 6;
    pub const LSTAT: u8 = 7;
    pub const FSTAT: u8 = 8;
    pub const SETSTAT: u8 = 9;
    pub const FSETSTAT: u8 = 10;
    pub const OPENDIR: u8 = 11;
    pub const READDIR: u8 = 12;
    pub const REMOVE: u8 = 13;
    pub const MKDIR: u8 = 14;
    pub const RMDIR: u8 = 15;
    pub const REALPATH: u8 = 16;
    pub const STAT: u8 = 17;
    pub const RENAME: u8 = 18;
    pub const READLINK: u8 = 19;
    pub const SYMLINK: u8 = 20;
    pub const STATUS: u8 = 101;
    pub const HANDLE: u8 = 102;
    pub const DATA: u8 = 103;
    pub const NAME: u8 = 104;
    pub const ATTRS: u8 = 105;
    pub const EXTENDED: u8 = 200;
}

pub mod status {
    pub const OK: u32 = 0;
    pub const EOF: u32 = 1;
    pub const NO_SUCH_FILE: u32 = 2;
    pub const PERMISSION_DENIED: u32 = 3;
    pub const FAILURE: u32 = 4;
    pub const BAD_MESSAGE: u32 = 5;
    pub const UNSUPPORTED: u32 = 8;
}

/// Açma bayrakları
pub mod flags {
    pub const READ: u32 = 1;
    pub const WRITE: u32 = 2;
    pub const APPEND: u32 = 4;
    pub const CREATE: u32 = 8;
    pub const TRUNCATE: u32 = 16;
    pub const EXCLUSIVE: u32 = 32;
}

/// Kipte dosya türü
pub const S_IFMT: u32 = 0o170000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFLNK: u32 = 0o120000;
pub const S_IFCHR: u32 = 0o020000;

/// Bir iletinin izin verilen en büyük boyu
pub const MAX_MESSAGE: usize = 256 * 1024;
/// Tek okuma/yazma isteğinin boyu
pub const CHUNK: usize = 32 * 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attrs {
    pub size: Option<u64>,
    pub owner: Option<(u32, u32)>,
    pub mode: Option<u32>,
    /// (erişim, değişiklik)
    pub times: Option<(u32, u32)>,
}

impl Attrs {
    pub fn is_dir(&self) -> bool {
        self.mode.is_some_and(|m| m & S_IFMT == S_IFDIR)
    }

    pub fn put(&self, p: &mut Vec<u8>) {
        p.put_u32(self.size.is_some() as u32 | (self.owner.is_some() as u32) << 1 | (self.mode.is_some() as u32) << 2 | (self.times.is_some() as u32) << 3);
        if let Some(s) = self.size {
            p.put_u64(s);
        }
        for (a, b) in [self.owner, self.mode.map(|m| (m, 0)), self.times].into_iter().enumerate().filter_map(|(i, v)| v.map(|v| (v.0, (i != 1).then_some(v.1)))) {
            p.put_u32(a);
            if let Some(b) = b {
                p.put_u32(b);
            }
        }
    }

    pub fn read(r: &mut Reader) -> Option<Attrs> {
        let f = r.u32()?;
        let mut a = Attrs::default();
        if f & 1 != 0 {
            a.size = Some(r.u64()?);
        }
        if f & 2 != 0 {
            a.owner = Some((r.u32()?, r.u32()?));
        }
        if f & 4 != 0 {
            a.mode = Some(r.u32()?);
        }
        if f & 8 != 0 {
            a.times = Some((r.u32()?, r.u32()?));
        }
        if f & 0x8000_0000 != 0 {
            for _ in 0..r.u32()? {
                r.bytes()?;
                r.bytes()?;
            }
        }
        Some(a)
    }
}

/// Uzunluk önekiyle gönderilecek ileti
pub fn frame(kind: u8, id: Option<u32>, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(body.len() + 9);
    p.put_u32((1 + id.map_or(0, |_| 4) + body.len()) as u32);
    p.push(kind);
    if let Some(id) = id {
        p.put_u32(id);
    }
    p.extend_from_slice(body);
    p
}

/// Akıştan iletileri ayırır.
#[derive(Default)]
pub struct Frames {
    buf: Vec<u8>,
}

impl Frames {
    pub fn feed(&mut self, d: &[u8]) {
        self.buf.extend_from_slice(d);
    }

    /// (tür, gövde); `Err`: bozuk uzunluk
    pub fn next(&mut self) -> Result<Option<(u8, Vec<u8>)>, ()> {
        let Some(n) = Reader(&self.buf).u32() else { return Ok(None) };
        let n = n as usize;
        if n == 0 || n > MAX_MESSAGE + 1024 {
            return Err(());
        }
        if self.buf.len() < 4 + n {
            return Ok(None);
        }
        let body = self.buf[5..4 + n].to_vec();
        let kind = self.buf[4];
        self.buf.drain(..4 + n);
        Ok(Some((kind, body)))
    }
}

/// READDIR yanıtındaki adlar
pub fn names(body: &[u8]) -> Option<Vec<(String, Attrs)>> {
    let mut r = Reader(body);
    let n = r.u32()?;
    let mut l = Vec::new();
    for _ in 0..n {
        let name = r.text()?;
        r.bytes()?;
        l.push((name, Attrs::read(&mut r)?));
    }
    Some(l)
}
