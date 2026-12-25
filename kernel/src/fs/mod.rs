//! Sanal dosya sistemi (VFS).
//!
//! Her dosya sistemi nesnesi [`Inode`] arayüzünü uygular. Bağlama (mount) tablosu
//! yol öneklerini dosya sistemi köklerine eşler; yol çözümleme en uzun eşleşen
//! bağlama noktasından başlar ve bileşen bileşen `lookup` yapar.

pub mod devfs;
pub mod ext2;
pub mod fat;
pub mod fatname;
pub mod paged;
pub mod pagecache;
pub mod path;
pub mod pipe;
pub mod procfs;
pub mod ramfs;
pub mod tar;

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::sync::atomic::{AtomicU64, Ordering};

pub use larp_abi::FileType;
pub use path::normalize;
use larp_abi::{Stat, errno::*, open};

use crate::sync::{Mutex, WaitQueue};

/// Kernel hata kodu (pozitif errno).
pub type Errno = isize;
pub type KResult<T> = Result<T, Errno>;

static NEXT_INODE: AtomicU64 = AtomicU64::new(1);

pub fn alloc_inode_number() -> u64 {
    NEXT_INODE.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug)]
pub struct DirEntry {
    pub name: String,
    pub kind: FileType,
    pub inode: u64,
}

/// Dosya sistemi nesnesi (dosya, dizin, aygıt, boru...).
pub trait Inode: Send + Sync + Any {
    fn stat(&self) -> Stat;

    fn kind(&self) -> FileType {
        FileType::from_u8(self.stat().kind).unwrap_or(FileType::File)
    }

    fn read_at(&self, _offset: u64, _buf: &mut [u8], _nonblock: bool) -> KResult<usize> {
        Err(if self.kind() == FileType::Directory {
            EISDIR
        } else {
            EINVAL
        })
    }

    fn write_at(&self, _offset: u64, _buf: &[u8]) -> KResult<usize> {
        Err(if self.kind() == FileType::Directory {
            EISDIR
        } else {
            EINVAL
        })
    }

    fn truncate(&self, _size: u64) -> KResult<()> {
        Err(EINVAL)
    }

    fn lookup(&self, _name: &str) -> KResult<Arc<dyn Inode>> {
        Err(ENOTDIR)
    }

    fn create(&self, _name: &str, _kind: FileType) -> KResult<Arc<dyn Inode>> {
        Err(ENOTDIR)
    }

    /// Yalnızca sahibine açık (0600) dosya oluşturur. İzin tutan dosya sistemleri
    /// dosyayı bu kiple doğurur; sonradan daraltmak, o arada açana yetişmez.
    fn create_private(&self, name: &str) -> KResult<Arc<dyn Inode>> {
        self.create(name, FileType::File)
    }

    /// Dosyanın verisini ve üstverisini aygıta kadar yazar; hata bildirir.
    fn sync(&self) -> KResult<()> {
        Err(EINVAL)
    }

    fn unlink(&self, _name: &str) -> KResult<()> {
        Err(ENOTDIR)
    }

    /// Bu dizindeki `old_name`'i `new_dir` içinde `new_name` olarak taşır (aynı dosya sistemi).
    fn rename(&self, _old_name: &str, _new_dir: &Arc<dyn Inode>, _new_name: &str) -> KResult<()> {
        Err(EXDEV)
    }

    fn readdir(&self) -> KResult<Vec<DirEntry>> {
        Err(ENOTDIR)
    }

    fn ioctl(&self, _cmd: usize, _arg: usize) -> KResult<usize> {
        Err(ENOTTY)
    }

    /// Hazır olan olaylar (POLL_IN / POLL_OUT / POLL_HUP).
    fn poll(&self) -> u16 {
        larp_abi::POLL_IN | larp_abi::POLL_OUT
    }

    /// `poll` ile beklemek için olay kuyruğu.
    fn wait_queue(&self) -> Option<&WaitQueue> {
        None
    }

    fn is_seekable(&self) -> bool {
        true
    }

    /// Bu inode'u gösteren son açık dosya kapandığında çağrılır.
    fn on_close(&self) {}

    /// Belleğe eşlenebilen aygıtlar için fiziksel adres ve boyut (framebuffer).
    fn mmap_phys(&self) -> Option<(u64, usize)> {
        None
    }

    /// Dosya sistemi kimliği (taşıma işlemlerinde aynı dosya sistemi denetimi).
    fn fs_id(&self) -> usize {
        0
    }

    /// Dosya sisteminin (toplam, boş) bayt miktarı (yalnızca kök inode'lar).
    fn fs_usage(&self) -> Option<(u64, u64)> {
        None
    }

    /// Sembolik bağın hedefi.
    fn readlink(&self) -> KResult<String> {
        Err(EINVAL)
    }

    /// Bu dizinde `target`'ı gösteren `name` sembolik bağını oluşturur.
    fn symlink(&self, _name: &str, _target: &str) -> KResult<()> {
        Err(EPERM)
    }

    /// Bu dizinde aynı dosya sistemindeki `inode` için `name` sabit bağını oluşturur.
    fn link(&self, _name: &str, _inode: &Arc<dyn Inode>) -> KResult<()> {
        Err(EPERM)
    }

    /// Erişim/değişiklik zamanını ayarlar (Unix saniye).
    fn set_times(&self, _atime: Option<u64>, _mtime: Option<u64>) -> KResult<()> {
        Ok(())
    }

    /// Kök inode'a: dosya sistemi ayrılıyor (temiz kapanış işareti vb.).
    fn on_unmount(&self) {}

    /// Takas dosyası olarak kullan: dosyanın ilk `len` baytının bütün
    /// blokları ayrılmış olmalı. (aygıt, blok boyutu, her bloğun aygıttaki
    /// bayt konumu) döner; dosya bundan sonra yazılamaz ve kesilemez.
    fn swap_map(&self, _len: u64) -> KResult<(Arc<crate::block::Disk>, u32, Vec<u64>)> {
        Err(EINVAL)
    }

    /// Takas dosyası kapatıldı: yazma kilidini kaldır.
    fn swap_release(&self) {}

    /// Sahip/kip değiştirme (`chmod`, `chown`). İzin denetimini çağıran yapar.
    fn set_attr(&self, _mode: Option<u32>, _uid: Option<u32>, _gid: Option<u32>) -> KResult<()> {
        Err(EPERM)
    }

    fn as_any(&self) -> &dyn Any;
}

// ───────────────────────────── İzinler ─────────────────────────────

/// Geçerli sürecin kimliği; kernel görevleri (süreçsiz) için kök.
pub fn current_creds() -> larp_abi::Creds {
    crate::proc::current().map(|p| *p.creds.lock()).unwrap_or(larp_abi::Creds::ROOT)
}

/// Geçerli sürecin `inode` üzerinde `want` (mode::R/W/X) iznini denetler.
pub fn check_access(inode: &Arc<dyn Inode>, want: u32) -> KResult<()> {
    check_access_as(&current_creds(), inode, want)
}

pub fn check_access_as(c: &larp_abi::Creds, inode: &Arc<dyn Inode>, want: u32) -> KResult<()> {
    let st = inode.stat();
    let is_dir = st.kind == FileType::Directory as u8;
    if c.may(st.mode, st.uid, st.gid, want, is_dir) { Ok(()) } else { Err(EACCES) }
}

/// Yapışkan dizinde (/tmp) yalnızca dosyanın ya da dizinin sahibi ve kök silebilir/taşıyabilir.
fn check_sticky(dir: &Arc<dyn Inode>, name: &str) -> KResult<()> {
    let c = current_creds();
    let ds = dir.stat();
    if c.is_root() || ds.mode & larp_abi::mode::STICKY == 0 || ds.uid == c.euid {
        return Ok(());
    }
    let child = dir.lookup(name)?;
    if child.stat().uid == c.euid { Ok(()) } else { Err(EPERM) }
}

// ───────────────────────────── Bağlama tablosu ─────────────────────────────

struct Mount {
    path: String,
    root: Arc<dyn Inode>,
    fs_name: &'static str,
    source: String,
}

/// Bağlama tablosu girdisi (dışarıya verilen biçim).
#[derive(Clone)]
pub struct MountInfo {
    pub path: String,
    pub fs_name: &'static str,
    pub source: String,
    /// (toplam, boş) bayt
    pub usage: Option<(u64, u64)>,
}

static MOUNTS: spin::RwLock<Vec<Mount>> = spin::RwLock::new(Vec::new());

pub fn mount(path: &str, root: Arc<dyn Inode>, fs_name: &'static str) {
    mount_from(path, root, fs_name, fs_name);
}

pub fn mount_from(path: &str, root: Arc<dyn Inode>, fs_name: &'static str, source: &str) {
    let path = normalize("/", path);
    let mut m = MOUNTS.write();
    m.retain(|x| x.path != path);
    m.push(Mount {
        path,
        root,
        fs_name,
        source: source.to_string(),
    });
    // En uzun önek önce gelsin.
    m.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
}

pub fn mounts() -> Vec<MountInfo> {
    MOUNTS
        .read()
        .iter()
        .map(|m| MountInfo {
            path: m.path.clone(),
            fs_name: m.fs_name,
            source: m.source.clone(),
            usage: m.root.fs_usage(),
        })
        .collect()
}

/// Bir bağlama noktasını kaldırır (önce önbellek diske yazılır).
pub fn unmount(path: &str) -> KResult<()> {
    let path = normalize("/", path);
    if path == "/" || path == "/dev" || path == "/proc" {
        return Err(EBUSY);
    }
    {
        let m = MOUNTS.read();
        if !m.iter().any(|x| x.path == path) {
            return Err(EINVAL);
        }
        if m.iter()
            .any(|x| x.path != path && x.path.starts_with(&(path.clone() + "/")))
        {
            return Err(EBUSY);
        }
    }
    sync_all();
    let root = MOUNTS.read().iter().find(|x| x.path == path).map(|m| m.root.clone());
    MOUNTS.write().retain(|x| x.path != path);
    if let Some(r) = root {
        r.on_unmount();
    }
    Ok(())
}

/// Kök diskteki bir ext2 bölümüyse kök dizini; bellekteki kökte `None`.
fn persistent_root() -> Option<Arc<dyn Inode>> {
    MOUNTS.read().iter().find(|m| m.path == "/" && m.fs_name == "ext2").map(|m| m.root.clone())
}

/// Kapanışta: önbellekleri yazar ve bütün dosya sistemlerini temiz işaretler.
pub fn shutdown() {
    if let Some(root) = persistent_root() {
        crate::rng::save_seed(&root);
    }
    crate::mm::swap::shutdown();
    sync_all();
    let roots: Vec<Arc<dyn Inode>> = MOUNTS.read().iter().map(|m| m.root.clone()).collect();
    for r in roots {
        r.on_unmount();
    }
    crate::block::sync_all();
}

/// Bir yolun bağlı olduğu dosya sisteminin bilgisi.
pub fn mount_of(path: &str) -> Option<MountInfo> {
    let path = normalize("/", path);
    mounts()
        .into_iter()
        .find(|m| path == m.path || m.path == "/" || path.starts_with(&(m.path.clone() + "/")))
}

/// Bir blok aygıtındaki dosya sistemini tanıyıp `target`'a bağlar.
pub fn mount_device(dev_name: &str, target: &str) -> KResult<&'static str> {
    let disk = crate::block::find(dev_name.trim_start_matches("/dev/")).ok_or(ENODEV)?;
    let target = normalize("/", target);
    if resolve(&target)?.kind() != FileType::Directory {
        return Err(ENOTDIR);
    }
    if mounts().iter().any(|m| m.source == disk.name) {
        return Err(EBUSY);
    }
    if crate::mm::swap::partition_in_use(&disk.name) {
        return Err(EBUSY);
    }
    let (root, name) = if ext2::probe(&disk) {
        (ext2::mount(disk.clone())?, "ext2")
    } else {
        (fat::mount(disk.clone())?, "fat32")
    };
    mount_from(&target, root, name, &disk.name);
    Ok(name)
}

/// Bölümlerdeki dosya sistemlerini /mnt/<ad> altına otomatik bağlar.
pub fn automount() {
    automount_where(|_| true);
}

/// Yalnızca verilen fiziksel aygıtın bölümlerini bağlar (sonradan takılan diskler).
pub fn automount_device(dev_id: usize) {
    automount_where(|d| d.dev_id == dev_id);
}

static AUTOMOUNT_LOCK: Mutex<()> = Mutex::new(());

fn automount_where(filter: impl Fn(&crate::block::Disk) -> bool) {
    let _g = AUTOMOUNT_LOCK.lock();
    let all = crate::block::disks();
    for d in all.iter().filter(|d| filter(d)) {
        let candidate = match &d.partition {
            Some(p) => p.may_have_fs(),
            // Bölüm tablosu olmayan disk: doğrudan dosya sistemi olabilir.
            None => !all.iter().any(|x| x.dev_id == d.dev_id && x.partition.is_some()),
        };
        if !candidate || mounts().iter().any(|m| m.source == d.name) {
            continue;
        }
        let target = alloc::format!("/mnt/{}", d.name);
        let _ = mkdir(&target);
        match mount_device(&d.name, &target) {
            Ok(_) => log::info!("Bağlandı     : /dev/{} → {target}", d.name),
            Err(_) => {
                let _ = unlink(&target);
            }
        }
    }
}

/// Sembolik bağ izleme sınırı (döngüler ELOOP ile biter).
const MAX_SYMLINKS: usize = 40;

/// Mutlak, normalleştirilmiş bir yolu çözümler; sembolik bağlar izlenir.
pub fn resolve(path: &str) -> KResult<Arc<dyn Inode>> {
    resolve_ex(path, true, 0)
}

/// Son bileşen sembolik bağsa bağın kendisini döner (`lstat`, `readlink`).
pub fn resolve_nofollow(path: &str) -> KResult<Arc<dyn Inode>> {
    resolve_ex(path, false, 0)
}

fn resolve_ex(path: &str, follow_last: bool, depth: usize) -> KResult<Arc<dyn Inode>> {
    let (mut node, mount_path, rest) = {
        let m = MOUNTS.read();
        let mnt = m
            .iter()
            .find(|mt| {
                path == mt.path || mt.path == "/" || path.starts_with(&(mt.path.clone() + "/"))
            })
            .ok_or(ENOENT)?;
        let rest = if mnt.path == "/" {
            &path[1..]
        } else {
            path[mnt.path.len()..].trim_start_matches('/')
        };
        (mnt.root.clone(), mnt.path.clone(), rest.to_string())
    };
    let creds = current_creds();
    let comps: Vec<&str> = rest.split('/').filter(|c| !c.is_empty()).collect();
    let mut cur = if mount_path == "/" { String::new() } else { mount_path };
    for (i, comp) in comps.iter().enumerate() {
        if comp.len() > 255 {
            return Err(ENAMETOOLONG);
        }
        if node.kind() != FileType::Directory {
            return Err(ENOTDIR);
        }
        if !creds.is_root() {
            check_access_as(&creds, &node, larp_abi::mode::X)?;
        }
        node = node.lookup(comp)?;
        let last = i + 1 == comps.len();
        if node.kind() == FileType::Symlink && (!last || follow_last) {
            if depth >= MAX_SYMLINKS {
                return Err(ELOOP);
            }
            let target = node.readlink()?;
            // Göreli hedef, bağın bulunduğu dizine göredir.
            let base = if cur.is_empty() { String::from("/") } else { cur.clone() };
            let mut next = normalize(&base, &target);
            for c in &comps[i + 1..] {
                if !next.ends_with('/') {
                    next.push('/');
                }
                next.push_str(c);
            }
            let next = normalize("/", &next);
            return resolve_ex(&next, follow_last, depth + 1);
        }
        cur.push('/');
        cur.push_str(comp);
    }
    Ok(node)
}

/// Bir yolu sembolik bağları izleyerek gerçek (kanonik) yola çevirir.
pub fn realpath(path: &str) -> KResult<String> {
    realpath_ex(path, 0)
}

fn realpath_ex(path: &str, depth: usize) -> KResult<String> {
    let comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
    let mut cur = String::new();
    for (i, comp) in comps.iter().enumerate() {
        let candidate = alloc::format!("{cur}/{comp}");
        let node = resolve_nofollow(&candidate)?;
        if node.kind() == FileType::Symlink {
            if depth >= MAX_SYMLINKS {
                return Err(ELOOP);
            }
            let base = if cur.is_empty() { String::from("/") } else { cur.clone() };
            let mut next = normalize(&base, &node.readlink()?);
            for c in &comps[i + 1..] {
                next.push('/');
                next.push_str(c);
            }
            return realpath_ex(&normalize("/", &next), depth + 1);
        }
        cur = candidate;
    }
    Ok(if cur.is_empty() { String::from("/") } else { cur })
}

/// Yolun üst dizinini ve son bileşenini döner.
pub fn resolve_parent(path: &str) -> KResult<(Arc<dyn Inode>, String)> {
    let path = path.trim_end_matches('/');
    let idx = path.rfind('/').ok_or(EINVAL)?;
    let (dir, name) = (&path[..idx], &path[idx + 1..]);
    if name.is_empty() {
        return Err(EINVAL);
    }
    let parent = resolve(if dir.is_empty() { "/" } else { dir })?;
    if parent.kind() != FileType::Directory {
        return Err(ENOTDIR);
    }
    Ok((parent, name.to_string()))
}

// ───────────────────────────── Açık dosya ─────────────────────────────

/// Açık dosya tanımı: inode + konum + bayraklar. Süreçler arasında paylaşılabilir.
pub struct File {
    pub inode: Arc<dyn Inode>,
    pub path: String,
    pub flags: usize,
    offset: Mutex<u64>,
}

impl File {
    pub fn new(inode: Arc<dyn Inode>, path: String, flags: usize) -> Arc<File> {
        Arc::new(File {
            inode,
            path,
            flags,
            offset: Mutex::new(0),
        })
    }

    pub fn read(&self, buf: &mut [u8]) -> KResult<usize> {
        if self.flags & open::READ == 0 {
            return Err(EBADF);
        }
        let nonblock = self.flags & open::NONBLOCK != 0;
        if !self.inode.is_seekable() {
            return self.inode.read_at(0, buf, nonblock);
        }
        let mut off = self.offset.lock();
        let n = self.inode.read_at(*off, buf, nonblock)?;
        *off += n as u64;
        Ok(n)
    }

    pub fn write(&self, buf: &[u8]) -> KResult<usize> {
        if self.flags & open::WRITE == 0 {
            return Err(EBADF);
        }
        if !self.inode.is_seekable() {
            return self.inode.write_at(0, buf);
        }
        let mut off = self.offset.lock();
        if self.flags & open::APPEND != 0 {
            *off = self.inode.stat().size;
        }
        let n = self.inode.write_at(*off, buf)?;
        *off += n as u64;
        Ok(n)
    }

    pub fn seek(&self, offset: i64, whence: usize) -> KResult<u64> {
        if !self.inode.is_seekable() {
            return Err(ESPIPE);
        }
        let mut off = self.offset.lock();
        let base = match whence {
            larp_abi::seek::SET => 0,
            larp_abi::seek::CUR => *off as i64,
            larp_abi::seek::END => self.inode.stat().size as i64,
            _ => return Err(EINVAL),
        };
        let new = base.checked_add(offset).filter(|&v| v >= 0).ok_or(EINVAL)?;
        *off = new as u64;
        Ok(*off)
    }

    pub fn offset(&self) -> u64 {
        *self.offset.lock()
    }

    pub fn set_offset(&self, v: u64) {
        *self.offset.lock() = v;
    }
}

impl Drop for File {
    fn drop(&mut self) {
        self.inode.on_close();
    }
}

/// Bir yolu açar (gerekirse oluşturur).
pub fn open_path(path: &str, flags: usize) -> KResult<Arc<File>> {
    let inode = match resolve(path) {
        Ok(i) => {
            if flags & open::CREATE != 0 && flags & open::EXCLUSIVE != 0 {
                return Err(EEXIST);
            }
            let mut want = 0;
            if flags & open::READ != 0 {
                want |= larp_abi::mode::R;
            }
            if flags & (open::WRITE | open::TRUNCATE | open::APPEND) != 0 {
                want |= larp_abi::mode::W;
            }
            check_access(&i, want)?;
            i
        }
        Err(ENOENT) if flags & open::CREATE != 0 => {
            let (parent, name) = resolve_parent(path)?;
            check_access(&parent, larp_abi::mode::W | larp_abi::mode::X)?;
            if flags & open::PRIVATE != 0 { parent.create_private(&name)? } else { parent.create(&name, FileType::File)? }
        }
        Err(e) => return Err(e),
    };
    if flags & open::DIRECTORY != 0 && inode.kind() != FileType::Directory {
        return Err(ENOTDIR);
    }
    if inode.kind() == FileType::Directory && flags & open::WRITE != 0 {
        return Err(EISDIR);
    }
    if flags & open::TRUNCATE != 0 && flags & open::WRITE != 0 && inode.kind() == FileType::File {
        inode.truncate(0)?;
    }
    Ok(File::new(inode, path.to_string(), flags))
}

/// Bir dosyanın tüm içeriğini okur (kernel içi kullanım).
pub fn read_all(path: &str) -> KResult<Vec<u8>> {
    let inode = resolve(path)?;
    let size = inode.stat().size as usize;
    let mut buf = alloc::vec![0u8; size];
    let mut done = 0;
    while done < size {
        let n = inode.read_at(done as u64, &mut buf[done..], false)?;
        if n == 0 {
            break;
        }
        done += n;
    }
    buf.truncate(done);
    Ok(buf)
}

pub fn mkdir(path: &str) -> KResult<()> {
    if resolve_nofollow(path).is_ok() {
        return Err(EEXIST);
    }
    let (parent, name) = resolve_parent(path)?;
    check_access(&parent, larp_abi::mode::W | larp_abi::mode::X)?;
    parent.create(&name, FileType::Directory).map(|_| ())
}

pub fn unlink(path: &str) -> KResult<()> {
    if MOUNTS.read().iter().any(|m| m.path == path) {
        return Err(EBUSY);
    }
    let (parent, name) = resolve_parent(path)?;
    check_access(&parent, larp_abi::mode::W | larp_abi::mode::X)?;
    check_sticky(&parent, &name)?;
    parent.unlink(&name)
}

pub fn symlink(target: &str, linkpath: &str) -> KResult<()> {
    if target.is_empty() || target.len() > 4095 {
        return Err(EINVAL);
    }
    if resolve_nofollow(linkpath).is_ok() {
        return Err(EEXIST);
    }
    let (parent, name) = resolve_parent(linkpath)?;
    check_access(&parent, larp_abi::mode::W | larp_abi::mode::X)?;
    parent.symlink(&name, target)
}

pub fn link(old: &str, new: &str) -> KResult<()> {
    let inode = resolve_nofollow(old)?;
    if inode.kind() == FileType::Directory {
        return Err(EPERM);
    }
    if resolve_nofollow(new).is_ok() {
        return Err(EEXIST);
    }
    let (parent, name) = resolve_parent(new)?;
    if parent.fs_id() != inode.fs_id() {
        return Err(EXDEV);
    }
    check_access(&parent, larp_abi::mode::W | larp_abi::mode::X)?;
    parent.link(&name, &inode)
}

pub fn rename(old: &str, new: &str) -> KResult<()> {
    let (op, oname) = resolve_parent(old)?;
    let (np, nname) = resolve_parent(new)?;
    if op.fs_id() != np.fs_id() {
        return Err(EXDEV);
    }
    check_access(&op, larp_abi::mode::W | larp_abi::mode::X)?;
    check_access(&np, larp_abi::mode::W | larp_abi::mode::X)?;
    check_sticky(&op, &oname)?;
    if np.lookup(&nname).is_ok() {
        check_sticky(&np, &nname)?;
    }
    op.rename(&oname, &np, &nname)
}

/// Kök dosya sistemini kurar: ramfs + initramfs içeriği, /dev, /proc, /tmp.
pub fn init() {
    let root = ramfs::RamFs::new_root();
    mount("/", root.clone(), "ramfs");
    let mut loaded = 0;
    if let Some(modules) = crate::boot::MODULES.response() {
        for m in modules.modules() {
            let data: &'static [u8] = m.data();
            if m.path().ends_with(".tar") {
                loaded += tar::unpack(data, &root);
            }
        }
    }
    for d in ["/dev", "/proc", "/tmp", "/mnt", "/home"] {
        let _ = mkdir(d);
    }
    mount("/dev", devfs::init(), "devfs");
    mount("/proc", procfs::new(), "procfs");
    let tmp = ramfs::RamFs::new_root();
    // Herkes yazabilir, ama yalnızca kendi dosyasını silebilir.
    let _ = tmp.set_attr(Some(0o1777), None, None);
    mount("/tmp", tmp, "tmpfs");
    log::info!("VFS          : kök ramfs, initramfs'ten {loaded} dosya");
}

static ROOT_SPEC: spin::Once<&'static str> = spin::Once::new();

/// `root=` seçeneği: kök dosya sistemi diskteki bir ext2 bölümü olacak.
/// (Yığın hazır olmadan çağrılır: `boot::cmdline` içindeki dilim saklanır.)
pub fn set_root_spec(spec: &'static str) {
    ROOT_SPEC.call_once(|| spec);
}

/// `root=` biçimine uyan diski bulur: `PARTUUID=…`, `LABEL=…` ya da aygıt adı.
fn find_root_disk(spec: &str) -> Option<Arc<crate::block::Disk>> {
    let disks = crate::block::disks();
    if let Some(u) = spec.strip_prefix("PARTUUID=") {
        return disks
            .into_iter()
            .find(|d| d.partition.as_ref().is_some_and(|p| p.partuuid.eq_ignore_ascii_case(u)));
    }
    if let Some(label) = spec.strip_prefix("LABEL=") {
        return disks.into_iter().find(|d| {
            let mut sb = [0u8; 16];
            ext2::probe(d)
                && d.read_exact(1024 + 120, &mut sb).is_ok()
                && core::str::from_utf8(&sb).is_ok_and(|s| s.trim_end_matches('\0') == label)
        });
    }
    let name = spec.trim_start_matches("/dev/");
    disks.into_iter().find(|d| d.name == name)
}

/// Komut satırında `root=` varsa o ext2 bölümünü "/" olarak bağlar.
/// Bulunamazsa (ya da /bin/init yoksa) initrd kökü kullanılmaya devam eder.
pub fn mount_root_from_cmdline() {
    let Some(&spec) = ROOT_SPEC.get() else { return };
    // USB diskler biraz sonra görünebilir: 10 saniyeye kadar bekle.
    let mut disk = None;
    for _ in 0..100 {
        disk = find_root_disk(spec);
        if disk.is_some() {
            break;
        }
        crate::task::sleep_ms(100);
    }
    let Some(disk) = disk else {
        log::error!("Kök dosya sistemi bulunamadı: root={spec}");
        crate::println!("\x1b[1;31mKök bulunamadı (root={spec}); bellekteki sistemle devam ediliyor.\x1b[0m");
        return;
    };
    let root = match ext2::mount(disk.clone()) {
        Ok(r) => r,
        Err(e) => {
            log::error!("Kök {} bağlanamadı: {}", disk.name, larp_abi::errno::describe(e));
            return;
        }
    };
    if root.lookup("bin").and_then(|b| b.lookup("init")).is_err() {
        log::error!("Kök {} üzerinde /bin/init yok; bellekteki sistem kullanılıyor", disk.name);
        root.on_unmount();
        return;
    }
    for d in ["dev", "proc", "tmp", "mnt", "home"] {
        if root.lookup(d).is_err() {
            let _ = root.create(d, FileType::Directory);
        }
    }
    // Eski (initrd) kök bırakılır; /dev, /proc, /tmp bağlamaları yerinde kalır.
    mount_from("/", root.clone(), "ext2", &disk.name);
    log::info!("Kök         : /dev/{} (ext2)", disk.name);
    // Ağ ve kullanıcı süreçleri başlamadan önce
    crate::rng::load_seed(&root);
}

/// Bütün dosya sistemlerinin önbelleklerini diske yazar.
pub fn sync_all() {
    // Kancalar diske yazar (uyur): kilit tutulurken çağrılmamalı.
    let hooks: Vec<fn()> = SYNC_HOOKS.lock().clone();
    for f in hooks {
        f();
    }
}

static SYNC_HOOKS: crate::sync::IrqMutex<Vec<fn()>> = crate::sync::IrqMutex::new(Vec::new());

/// `sync_all` sırasında çağrılacak bir işlev kaydeder (ör. blok önbelleği).
pub fn register_sync_hook(f: fn()) {
    SYNC_HOOKS.lock().push(f);
}
