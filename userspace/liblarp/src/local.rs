//! Yerel akış soketleri: süreçler arası adlı, iki yönlü bağlantı.
//!
//! ```ignore
//! let l = local::Listener::bind("ornek")?;
//! let s = l.accept()?;            // sunucu
//! let c = local::Stream::connect("ornek")?; // istemci
//! ```
//! Bağlantı üzerinden açık dosyalar da gönderilebilir ([`Stream::send_fd`]).

use crate::fs::File;
use crate::{Result, sys};

/// Adlı dinleyici; düşürülünce ad boşalır.
#[derive(Debug)]
pub struct Listener {
    file: File,
}

impl Listener {
    pub fn bind(name: &str) -> Result<Listener> {
        let fd = sys::call(sys::nr::LOCAL_LISTEN, &[name.as_ptr() as usize, name.len()])?;
        Ok(Listener { file: File::from_fd(fd) })
    }

    pub fn fd(&self) -> usize {
        self.file.fd()
    }

    /// Bağlantı gelene kadar bekler.
    pub fn accept(&self) -> Result<Stream> {
        let fd = sys::call(sys::nr::LOCAL_ACCEPT, &[self.fd(), 0])?;
        Ok(Stream { file: File::from_fd(fd) })
    }

    /// Bekleyen bağlantı yoksa `EAGAIN`.
    pub fn try_accept(&self) -> Result<Stream> {
        let fd = sys::call(sys::nr::LOCAL_ACCEPT, &[self.fd(), 1])?;
        Ok(Stream { file: File::from_fd(fd) })
    }
}

/// Bağlı bir uç.
#[derive(Debug)]
pub struct Stream {
    file: File,
}

impl Stream {
    pub fn connect(name: &str) -> Result<Stream> {
        let fd = sys::call(sys::nr::LOCAL_CONNECT, &[name.as_ptr() as usize, name.len()])?;
        Ok(Stream { file: File::from_fd(fd) })
    }

    pub fn fd(&self) -> usize {
        self.file.fd()
    }

    /// Veri gelene kadar bekler; gelen kadarını döner (karşı uç kapandıysa
    /// 0). Beklemeden okumak için önce `io::poll` ile `POLL_IN` denetlenir.
    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        self.file.read(buf)
    }

    pub fn write_all(&self, buf: &[u8]) -> Result<()> {
        self.file.write_all(buf)
    }

    /// Açık bir dosyayı karşı uca gönderir.
    pub fn send_fd(&self, f: &File) -> Result<()> {
        sys::call(sys::nr::LOCAL_SENDFD, &[self.fd(), f.fd()]).map(|_| ())
    }

    /// Gönderilmiş dosyayı alır (yoksa `EAGAIN`).
    pub fn recv_fd(&self) -> Result<File> {
        sys::call(sys::nr::LOCAL_RECVFD, &[self.fd()]).map(File::from_fd)
    }

    /// Bağlanan sürecin kimliği (kabul eden tarafta).
    pub fn peer_pid(&self) -> u64 {
        sys::call(sys::nr::LOCAL_PEER, &[self.fd()]).unwrap_or(0) as u64
    }
}
