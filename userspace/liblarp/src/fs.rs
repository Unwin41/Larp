//! Dosya sistemi erişimi.

use alloc::string::String;
use alloc::vec::Vec;

pub use larp_abi::{FileType, Stat, open as flags};

use crate::{Error, Result, sys};

/// Açık bir dosya; düşürüldüğünde kapanır.
#[derive(Debug)]
pub struct File {
    fd: usize,
}

impl File {
    pub fn open(path: &str) -> Result<File> {
        Self::open_with(path, flags::READ)
    }

    /// Yazmak için oluşturur (varsa içeriği silinir).
    pub fn create(path: &str) -> Result<File> {
        Self::open_with(path, flags::WRITE | flags::CREATE | flags::TRUNCATE)
    }

    /// Yalnızca sahibinin okuyabildiği (0600) yeni bir dosya oluşturur; eskisi
    /// varsa silinir. Dosya bu kiple doğar: sonradan `chmod` yapmak, arada
    /// açmış olanı engellemez.
    pub fn create_private(path: &str) -> Result<File> {
        let _ = remove(path);
        Self::open_with(path, flags::WRITE | flags::CREATE | flags::EXCLUSIVE | flags::PRIVATE)
    }

    pub fn open_with(path: &str, f: usize) -> Result<File> {
        sys::open(path, f).map(|fd| File { fd })
    }

    /// Var olan bir tanımlayıcıyı sahiplenir.
    pub fn from_fd(fd: usize) -> File {
        File { fd }
    }

    pub fn fd(&self) -> usize {
        self.fd
    }

    /// Tanımlayıcıyı kapatmadan bırakır.
    pub fn into_fd(self) -> usize {
        let fd = self.fd;
        core::mem::forget(self);
        fd
    }

    pub fn read(&self, buf: &mut [u8]) -> Result<usize> {
        sys::read(self.fd, buf)
    }

    pub fn write(&self, buf: &[u8]) -> Result<usize> {
        sys::write(self.fd, buf)
    }

    pub fn write_all(&self, buf: &[u8]) -> Result<()> {
        crate::io::write_all(self.fd, buf)
    }

    pub fn read_to_end(&self) -> Result<Vec<u8>> {
        crate::io::read_to_end(self.fd)
    }

    pub fn seek(&self, off: i64, whence: usize) -> Result<u64> {
        sys::seek(self.fd, off, whence)
    }

    pub fn stat(&self) -> Result<Stat> {
        let mut st = Stat::default();
        sys::call(sys::nr::FSTAT, &[self.fd, &mut st as *mut _ as usize])?;
        Ok(st)
    }

    pub fn set_len(&self, len: u64) -> Result<()> {
        sys::call(sys::nr::TRUNCATE, &[self.fd, len as usize]).map(|_| ())
    }

    pub fn ioctl(&self, cmd: usize, arg: usize) -> Result<usize> {
        sys::ioctl(self.fd, cmd, arg)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = sys::close(self.fd);
    }
}

impl core::fmt::Write for File {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.write_all(s.as_bytes()).map_err(|_| core::fmt::Error)
    }
}

pub fn read(path: &str) -> Result<Vec<u8>> {
    File::open(path)?.read_to_end()
}

pub fn read_to_string(path: &str) -> Result<String> {
    let data = read(path)?;
    String::from_utf8(data).map_err(|_| Error(larp_abi::errno::EINVAL))
}

pub fn write(path: &str, data: &[u8]) -> Result<()> {
    File::create(path)?.write_all(data)
}

pub fn append(path: &str, data: &[u8]) -> Result<()> {
    File::open_with(path, flags::WRITE | flags::CREATE | flags::APPEND)?.write_all(data)
}

pub fn metadata(path: &str) -> Result<Stat> {
    let mut st = Stat::default();
    sys::call(
        sys::nr::STAT,
        &[
            path.as_ptr() as usize,
            path.len(),
            &mut st as *mut _ as usize,
        ],
    )?;
    Ok(st)
}

pub fn exists(path: &str) -> bool {
    metadata(path).is_ok()
}

pub fn is_dir(path: &str) -> bool {
    metadata(path)
        .map(|s| s.kind == FileType::Directory as u8)
        .unwrap_or(false)
}

pub fn create_dir(path: &str) -> Result<()> {
    sys::call(sys::nr::MKDIR, &[path.as_ptr() as usize, path.len()]).map(|_| ())
}

/// Yol üzerindeki eksik dizinlerin hepsini oluşturur.
pub fn create_dir_all(path: &str) -> Result<()> {
    let mut cur = String::new();
    if path.starts_with('/') {
        cur.push('/');
    }
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if !cur.is_empty() && !cur.ends_with('/') {
            cur.push('/');
        }
        cur.push_str(part);
        match create_dir(&cur) {
            Ok(()) => {}
            Err(e) if e.0 == larp_abi::errno::EEXIST => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Dosya ya da boş dizin siler.
pub fn remove(path: &str) -> Result<()> {
    sys::call(sys::nr::UNLINK, &[path.as_ptr() as usize, path.len()]).map(|_| ())
}

pub fn rename(from: &str, to: &str) -> Result<()> {
    sys::call(
        sys::nr::RENAME,
        &[
            from.as_ptr() as usize,
            from.len(),
            to.as_ptr() as usize,
            to.len(),
        ],
    )
    .map(|_| ())
}

/// Dizin girdisi.
#[derive(Clone, Debug)]
pub struct DirEntry {
    pub name: String,
    pub kind: FileType,
    pub inode: u64,
}

impl DirEntry {
    pub fn is_dir(&self) -> bool {
        self.kind == FileType::Directory
    }
}

/// Bir dizinin girdilerini ada göre sıralı döndürür.
pub fn read_dir(path: &str) -> Result<Vec<DirEntry>> {
    let f = File::open_with(path, flags::READ | flags::DIRECTORY)?;
    let mut out = Vec::new();
    let mut buf = alloc::vec![0u8; 4096];
    let hdr = core::mem::size_of::<larp_abi::DirEntryHeader>();
    loop {
        let n = sys::call(
            sys::nr::READDIR,
            &[f.fd, buf.as_mut_ptr() as usize, buf.len()],
        )?;
        if n == 0 {
            break;
        }
        let mut off = 0;
        while off + hdr <= n {
            let h: larp_abi::DirEntryHeader =
                unsafe { core::ptr::read_unaligned(buf[off..].as_ptr() as *const _) };
            let name = &buf[off + hdr..off + hdr + h.name_len as usize];
            out.push(DirEntry {
                name: String::from_utf8_lossy(name).into_owned(),
                kind: FileType::from_u8(h.kind).unwrap_or(FileType::File),
                inode: h.inode,
            });
            off += h.rec_len as usize;
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Yolları birleştirir (`b` mutlaksa `b` döner).
pub fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') {
        return String::from(b);
    }
    let mut s = String::from(a);
    if !s.ends_with('/') {
        s.push('/');
    }
    s.push_str(b);
    s
}

/// Dosya adı bileşeni.
pub fn file_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// Boru (pipe) oluşturur: (okuma, yazma).
pub fn pipe() -> Result<(File, File)> {
    let mut fds = [0u32; 2];
    sys::call(sys::nr::PIPE, &[fds.as_mut_ptr() as usize])?;
    Ok((
        File::from_fd(fds[0] as usize),
        File::from_fd(fds[1] as usize),
    ))
}

/// Bir blok aygıtını (ör. "sda1") bir dizine bağlar.
pub fn mount(device: &str, target: &str) -> Result<()> {
    sys::call(
        sys::nr::MOUNT,
        &[
            device.as_ptr() as usize,
            device.len(),
            target.as_ptr() as usize,
            target.len(),
        ],
    )
    .map(|_| ())
}

pub fn unmount(target: &str) -> Result<()> {
    sys::call(sys::nr::UMOUNT, &[target.as_ptr() as usize, target.len()]).map(|_| ())
}

/// Önbellekteki bütün değişiklikleri diske yazar.
pub fn sync() {
    let _ = sys::call(sys::nr::SYNC, &[]);
}

/// Bir yolun bulunduğu dosya sisteminin bilgisi.
pub fn statfs(path: &str) -> Result<larp_abi::StatFs> {
    let mut st = larp_abi::StatFs::default();
    sys::call(
        sys::nr::STATFS,
        &[
            path.as_ptr() as usize,
            path.len(),
            &mut st as *mut _ as usize,
        ],
    )?;
    Ok(st)
}

/// Son bileşen sembolik bağsa bağın kendi bilgisi.
pub fn symlink_metadata(path: &str) -> Result<Stat> {
    let mut st = Stat::default();
    sys::call(
        sys::nr::LSTAT,
        &[path.as_ptr() as usize, path.len(), &mut st as *mut _ as usize],
    )?;
    Ok(st)
}

/// `link` yolunda `target`'ı gösteren sembolik bağ oluşturur.
pub fn symlink(target: &str, link: &str) -> Result<()> {
    sys::call(
        sys::nr::SYMLINK,
        &[target.as_ptr() as usize, target.len(), link.as_ptr() as usize, link.len()],
    )
    .map(|_| ())
}

/// Sembolik bağın hedefini okur.
pub fn read_link(path: &str) -> Result<String> {
    let mut buf = alloc::vec![0u8; 4096];
    let n = sys::call(
        sys::nr::READLINK,
        &[path.as_ptr() as usize, path.len(), buf.as_mut_ptr() as usize, buf.len()],
    )?;
    buf.truncate(n);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Sabit bağ: `new` aynı dosyayı gösterir.
pub fn hard_link(old: &str, new: &str) -> Result<()> {
    sys::call(
        sys::nr::LINK,
        &[old.as_ptr() as usize, old.len(), new.as_ptr() as usize, new.len()],
    )
    .map(|_| ())
}

/// Zaman damgalarını ayarlar (Unix saniye; `None` = şimdi).
pub fn set_times(path: &str, atime: Option<u64>, mtime: Option<u64>) -> Result<()> {
    sys::call(
        sys::nr::UTIMES,
        &[
            path.as_ptr() as usize,
            path.len(),
            atime.unwrap_or(u64::MAX) as usize,
            mtime.unwrap_or(u64::MAX) as usize,
        ],
    )
    .map(|_| ())
}

/// Diskin bölüm tablosunu yeniden okutur; bölüm sayısını döner.
pub fn rescan_partitions(disk: &str) -> Result<usize> {
    sys::call(sys::nr::RESCAN, &[disk.as_ptr() as usize, disk.len()])
}

/// Takas alanını (bölüm: /dev/..., ya da dosya) etkinleştirir (kök).
pub fn swapon(path: &str) -> Result<()> {
    sys::call(sys::nr::SWAPON, &[path.as_ptr() as usize, path.len()]).map(|_| ())
}

/// Takas alanını kapatır; içindeki sayfalar belleğe geri okunur (kök).
pub fn swapoff(path: &str) -> Result<()> {
    sys::call(sys::nr::SWAPOFF, &[path.as_ptr() as usize, path.len()]).map(|_| ())
}

/// Gerçek dizin mi (sembolik bağ izlenmez)? Özyinelemeli araçlar bağların
/// gösterdiği dizinlere inmemek için bunu kullanır.
pub fn is_real_dir(path: &str) -> bool {
    symlink_metadata(path)
        .map(|s| s.kind == FileType::Directory as u8)
        .unwrap_or(false)
}

pub fn is_symlink(path: &str) -> bool {
    symlink_metadata(path)
        .map(|s| s.kind == FileType::Symlink as u8)
        .unwrap_or(false)
}

/// Yolu mutlak hale getirir ve bütün sembolik bağları çözer (`readlink -f`).
pub fn canonicalize(path: &str) -> Result<String> {
    let cwd = crate::env::current_dir().unwrap_or_else(|_| String::from("/"));
    let mut pending: Vec<String> = Vec::new();
    let start = if path.starts_with('/') { String::from(path) } else { join(&cwd, path) };
    for c in start.split('/').rev().filter(|c| !c.is_empty()) {
        pending.push(String::from(c));
    }
    let mut parts: Vec<String> = Vec::new();
    let mut hops = 0;
    while let Some(c) = pending.pop() {
        match c.as_str() {
            "." => continue,
            ".." => {
                parts.pop();
                continue;
            }
            _ => {}
        }
        let mut cur = String::new();
        for p in &parts {
            cur.push('/');
            cur.push_str(p);
        }
        cur.push('/');
        cur.push_str(&c);
        let st = symlink_metadata(&cur)?;
        if st.kind == FileType::Symlink as u8 {
            hops += 1;
            if hops > 40 {
                return Err(Error(larp_abi::errno::ELOOP));
            }
            let target = read_link(&cur)?;
            if target.starts_with('/') {
                parts.clear();
            }
            for t in target.split('/').rev().filter(|t| !t.is_empty()) {
                pending.push(String::from(t));
            }
        } else {
            parts.push(c);
        }
    }
    let mut out = String::new();
    for p in &parts {
        out.push('/');
        out.push_str(p);
    }
    Ok(if out.is_empty() { String::from("/") } else { out })
}
