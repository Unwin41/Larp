//! unistd.h, fcntl.h, sys/stat.h, sys/wait.h, sys/mman.h, time.h'nin
//! çekirdek tarafı.

use alloc::string::String;
use core::ffi::{c_char, c_int, c_long, c_uint, c_void};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use larp::sys::{self, nr};
use larp_abi::errno::*;
use larp_abi::{FileType, Stat};

use crate::util::{absolute, cstr, fail, path, ret, ret_int, set_errno};

macro_rules! tryc {
    ($e:expr, $err:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail(e, $err),
        }
    };
}

fn lerr(e: larp::Error) -> isize {
    e.0
}

// ───────────────────────── Dosya tanımlayıcıları ─────────────────────────

const O_ACCMODE: c_int = 3;
const O_WRONLY: c_int = 1;
const O_RDWR: c_int = 2;
const O_CREAT: c_int = 0o100;
const O_EXCL: c_int = 0o200;
const O_TRUNC: c_int = 0o1000;
const O_APPEND: c_int = 0o2000;
const O_NONBLOCK: c_int = 0o4000;
const O_DIRECTORY: c_int = 0o200000;
const O_CLOEXEC: c_int = 0o2000000;

/// exec/spawn'da kapatılacak tanımlayıcılar (FD_CLOEXEC)
static CLOEXEC: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static UMASK: AtomicU32 = AtomicU32::new(0o022);

pub fn set_cloexec(fd: c_int, on: bool) {
    if (0..256).contains(&fd) {
        let (w, b) = (fd as usize / 64, 1u64 << (fd % 64));
        if on {
            CLOEXEC[w].fetch_or(b, Ordering::Relaxed);
        } else {
            CLOEXEC[w].fetch_and(!b, Ordering::Relaxed);
        }
    }
}

pub fn is_cloexec(fd: c_int) -> bool {
    (0..256).contains(&fd) && CLOEXEC[fd as usize / 64].load(Ordering::Relaxed) & (1 << (fd % 64)) != 0
}

pub fn fd_open(fd: c_int) -> bool {
    let mut st = Stat::default();
    sys::call(nr::FSTAT, &[fd as usize, &mut st as *mut _ as usize]).is_ok()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __larp_open(p: *const c_char, flags: c_int, mode: c_uint) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    use larp_abi::open as o;
    let mut f = match flags & O_ACCMODE {
        O_WRONLY => o::WRITE,
        O_RDWR => o::READ | o::WRITE,
        _ => o::READ,
    };
    if flags & O_CREAT != 0 {
        f |= o::CREATE;
    }
    if flags & O_EXCL != 0 {
        f |= o::EXCLUSIVE;
    }
    if flags & O_TRUNC != 0 {
        f |= o::TRUNCATE;
    }
    if flags & O_APPEND != 0 {
        f |= o::APPEND;
    }
    if flags & O_NONBLOCK != 0 {
        f |= o::NONBLOCK;
    }
    if flags & O_DIRECTORY != 0 {
        f |= o::DIRECTORY;
    }
    let existed = flags & O_CREAT == 0 || larp::fs::exists(path);
    let fd = tryc!(sys::open(path, f).map_err(lerr), -1) as c_int;
    if !existed {
        let _ = larp::users::chmod(path, mode & 0o7777 & !UMASK.load(Ordering::Relaxed));
    }
    set_cloexec(fd, flags & O_CLOEXEC != 0);
    fd
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize {
    if n == 0 {
        return 0;
    }
    let b = unsafe { core::slice::from_raw_parts_mut(buf as *mut u8, n) };
    match sys::read(fd as usize, b) {
        Ok(v) => v as isize,
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn write(fd: c_int, buf: *const c_void, n: usize) -> isize {
    if n == 0 {
        return 0;
    }
    let b = unsafe { core::slice::from_raw_parts(buf as *const u8, n) };
    match sys::write(fd as usize, b) {
        Ok(v) => v as isize,
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pread(fd: c_int, buf: *mut c_void, n: usize, off: i64) -> isize {
    let old = lseek(fd, 0, 1);
    if old < 0 || lseek(fd, off, 0) < 0 {
        return -1;
    }
    let r = unsafe { read(fd, buf, n) };
    lseek(fd, old, 0);
    r
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pwrite(fd: c_int, buf: *const c_void, n: usize, off: i64) -> isize {
    let old = lseek(fd, 0, 1);
    if old < 0 || lseek(fd, off, 0) < 0 {
        return -1;
    }
    let r = unsafe { write(fd, buf, n) };
    lseek(fd, old, 0);
    r
}

#[unsafe(no_mangle)]
pub extern "C" fn close(fd: c_int) -> c_int {
    set_cloexec(fd, false);
    ret_int(sys::close(fd as usize).map(|_| ()))
}

#[unsafe(no_mangle)]
pub extern "C" fn lseek(fd: c_int, off: i64, whence: c_int) -> i64 {
    if !(0..=2).contains(&whence) {
        return fail(EINVAL, -1);
    }
    match sys::seek(fd as usize, off, whence as usize) {
        Ok(v) => v as i64,
        Err(e) => fail(e.0, -1),
    }
}

fn dup_from(fd: c_int, min: c_int) -> c_int {
    if !fd_open(fd) {
        return fail(EBADF, -1);
    }
    for n in min.max(0)..256 {
        if !fd_open(n) {
            return match sys::dup2(fd as usize, n as usize) {
                Ok(_) => n,
                Err(e) => fail(e.0, -1),
            };
        }
    }
    fail(EMFILE, -1)
}

#[unsafe(no_mangle)]
pub extern "C" fn dup(fd: c_int) -> c_int {
    dup_from(fd, 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn dup2(old: c_int, new: c_int) -> c_int {
    if old == new {
        return if fd_open(old) { new } else { fail(EBADF, -1) };
    }
    match sys::dup2(old as usize, new as usize) {
        Ok(_) => {
            set_cloexec(new, false);
            new
        }
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pipe(fds: *mut c_int) -> c_int {
    let mut f = [0u32; 2];
    if let Err(e) = sys::call(nr::PIPE, &[f.as_mut_ptr() as usize]) {
        return fail(e.0, -1);
    }
    unsafe {
        *fds = f[0] as c_int;
        *fds.add(1) = f[1] as c_int;
    }
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn __larp_fcntl(fd: c_int, cmd: c_int, arg: c_long) -> c_int {
    match cmd {
        0 | 1030 => {
            let n = dup_from(fd, arg as c_int);
            if n >= 0 && cmd == 1030 {
                set_cloexec(n, true);
            }
            n
        }
        1 => {
            if !fd_open(fd) {
                return fail(EBADF, -1);
            }
            is_cloexec(fd) as c_int
        }
        2 => {
            if !fd_open(fd) {
                return fail(EBADF, -1);
            }
            set_cloexec(fd, arg & 1 != 0);
            0
        }
        3 => {
            if fd_open(fd) {
                O_RDWR
            } else {
                fail(EBADF, -1)
            }
        }
        4 => 0,
        _ => fail(EINVAL, -1),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn isatty(fd: c_int) -> c_int {
    if larp::tty::is_tty(fd as usize) {
        1
    } else {
        fail(ENOTTY, 0)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ftruncate(fd: c_int, len: i64) -> c_int {
    if len < 0 {
        return fail(EINVAL, -1);
    }
    ret_int(sys::call(nr::TRUNCATE, &[fd as usize, len as usize]).map(|_| ()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn truncate(p: *const c_char, len: i64) -> c_int {
    let fd = unsafe { __larp_open(p, O_WRONLY, 0) };
    if fd < 0 {
        return -1;
    }
    let r = ftruncate(fd, len);
    close(fd);
    r
}

#[unsafe(no_mangle)]
pub extern "C" fn fsync(fd: c_int) -> c_int {
    if !fd_open(fd) {
        return fail(EBADF, -1);
    }
    larp::fs::sync();
    0
}

#[unsafe(no_mangle)]
pub extern "C" fn fdatasync(fd: c_int) -> c_int {
    fsync(fd)
}

#[unsafe(no_mangle)]
pub extern "C" fn sync() {
    larp::fs::sync();
}

// ───────────────────────── Yollar ─────────────────────────

#[repr(C)]
pub struct CStat {
    dev: u64,
    ino: u64,
    mode: u32,
    nlink: u64,
    uid: u32,
    gid: u32,
    rdev: u64,
    size: i64,
    blksize: i64,
    blocks: i64,
    atim: [i64; 2],
    mtim: [i64; 2],
    ctim: [i64; 2],
}

fn type_bits(kind: u8) -> u32 {
    match FileType::from_u8(kind) {
        Some(FileType::File) => 0o100000,
        Some(FileType::Directory) => 0o040000,
        Some(FileType::CharDevice) => 0o020000,
        Some(FileType::BlockDevice) => 0o060000,
        Some(FileType::Pipe) => 0o010000,
        Some(FileType::Socket) => 0o140000,
        Some(FileType::Symlink) => 0o120000,
        None => 0,
    }
}

fn fill_stat(st: &Stat, out: *mut CStat) {
    unsafe {
        *out = CStat {
            dev: 1,
            ino: st.inode,
            mode: type_bits(st.kind) | (st.mode & 0o7777),
            nlink: st.nlink.max(1) as u64,
            uid: st.uid,
            gid: st.gid,
            rdev: 0,
            size: st.size as i64,
            blksize: 4096,
            blocks: (st.size.div_ceil(512)) as i64,
            atim: [st.mtime as i64, 0],
            mtim: [st.mtime as i64, 0],
            ctim: [st.ctime as i64, 0],
        }
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat(p: *const c_char, out: *mut CStat) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    let st = tryc!(larp::fs::metadata(path).map_err(lerr), -1);
    fill_stat(&st, out);
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat(p: *const c_char, out: *mut CStat) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    let st = tryc!(larp::fs::symlink_metadata(path).map_err(lerr), -1);
    fill_stat(&st, out);
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fstat(fd: c_int, out: *mut CStat) -> c_int {
    let mut st = Stat::default();
    if let Err(e) = sys::call(nr::FSTAT, &[fd as usize, &mut st as *mut _ as usize]) {
        return fail(e.0, -1);
    }
    fill_stat(&st, out);
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn access(p: *const c_char, mode: c_int) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    let st = tryc!(larp::fs::metadata(path).map_err(lerr), -1);
    if mode == 0 {
        return 0;
    }
    let want = mode as u32 & 7;
    // access gerçek kimlikle denetler.
    let mut c = larp::users::creds();
    c.euid = c.uid;
    c.egid = c.gid;
    let is_dir = st.kind == FileType::Directory as u8;
    if c.may(st.mode, st.uid, st.gid, want, is_dir) { 0 } else { fail(EACCES, -1) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn unlink(p: *const c_char) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    if larp::fs::is_dir(path) {
        return fail(EISDIR, -1);
    }
    ret_int(larp::fs::remove(path))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rmdir(p: *const c_char) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    if !larp::fs::is_dir(path) {
        return fail(if larp::fs::exists(path) { ENOTDIR } else { ENOENT }, -1);
    }
    ret_int(larp::fs::remove(path))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn remove(p: *const c_char) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    ret_int(larp::fs::remove(path))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rename(from: *const c_char, to: *const c_char) -> c_int {
    let a = tryc!(unsafe { path(from) }, -1);
    let b = tryc!(unsafe { path(to) }, -1);
    if a == b {
        return 0;
    }
    // POSIX: hedef varsa yerine geçer.
    if larp::fs::exists(b) && !larp::fs::is_dir(b) && !larp::fs::is_dir(a) {
        let _ = larp::fs::remove(b);
    }
    ret_int(larp::fs::rename(a, b))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mkdir(p: *const c_char, mode: c_uint) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    if larp::fs::exists(path) {
        return fail(EEXIST, -1);
    }
    if let Err(e) = larp::fs::create_dir(path) {
        return fail(e.0, -1);
    }
    let _ = larp::users::chmod(path, mode & 0o7777 & !UMASK.load(Ordering::Relaxed));
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chdir(p: *const c_char) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    ret_int(larp::env::set_current_dir(path))
}

#[unsafe(no_mangle)]
pub extern "C" fn fchdir(_fd: c_int) -> c_int {
    fail(ENOSYS, -1)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getcwd(buf: *mut c_char, size: usize) -> *mut c_char {
    let cwd = tryc!(larp::env::current_dir().map_err(lerr), core::ptr::null_mut());
    let need = cwd.len() + 1;
    let out = if buf.is_null() {
        let n = if size == 0 { need } else { size };
        if n < need {
            return fail(ERANGE, core::ptr::null_mut());
        }
        let p = unsafe { crate::malloc::malloc(n) } as *mut c_char;
        if p.is_null() {
            return core::ptr::null_mut();
        }
        p
    } else {
        if size < need {
            return fail(ERANGE, core::ptr::null_mut());
        }
        buf
    };
    unsafe {
        core::ptr::copy_nonoverlapping(cwd.as_ptr(), out as *mut u8, cwd.len());
        *out.add(cwd.len()) = 0;
    }
    out
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn link(a: *const c_char, b: *const c_char) -> c_int {
    let a = tryc!(unsafe { path(a) }, -1);
    let b = tryc!(unsafe { path(b) }, -1);
    ret_int(larp::fs::hard_link(a, b))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn symlink(target: *const c_char, linkpath: *const c_char) -> c_int {
    // Hedef olduğu gibi saklanır (göreli olabilir, var olması gerekmez).
    let t = tryc!(unsafe { crate::util::cstr(target) }, -1);
    let l = tryc!(unsafe { path(linkpath) }, -1);
    ret_int(larp::fs::symlink(t, l))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn readlink(p: *const c_char, buf: *mut c_char, n: usize) -> isize {
    let path = tryc!(unsafe { path(p) }, -1);
    let t = tryc!(larp::fs::read_link(path).map_err(lerr), -1);
    let k = t.len().min(n);
    unsafe { core::ptr::copy_nonoverlapping(t.as_ptr(), buf as *mut u8, k) };
    k as isize
}

#[repr(C)]
pub struct Utimbuf {
    actime: i64,
    modtime: i64,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn utime(p: *const c_char, t: *const Utimbuf) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    let (a, m) = if t.is_null() {
        (None, None)
    } else {
        unsafe { (Some((*t).actime as u64), Some((*t).modtime as u64)) }
    };
    ret_int(larp::fs::set_times(path, a, m))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn utimes(p: *const c_char, tv: *const [i64; 2]) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    let (a, m) = if tv.is_null() {
        (None, None)
    } else {
        unsafe { (Some((*tv)[0] as u64), Some((*tv.add(1))[0] as u64)) }
    };
    ret_int(larp::fs::set_times(path, a, m))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chmod(p: *const c_char, mode: c_uint) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    ret_int(larp::users::chmod(path, mode & 0o7777))
}

#[unsafe(no_mangle)]
pub extern "C" fn fchmod(_fd: c_int, _mode: c_uint) -> c_int {
    fail(ENOSYS, -1)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn chown(p: *const c_char, uid: u32, gid: u32) -> c_int {
    let path = tryc!(unsafe { path(p) }, -1);
    let u = (uid != u32::MAX).then_some(uid);
    let g = (gid != u32::MAX).then_some(gid);
    ret_int(larp::users::chown(path, u, g))
}

#[unsafe(no_mangle)]
pub extern "C" fn umask(mask: c_uint) -> c_uint {
    UMASK.swap(mask & 0o777, Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "C" fn mkfifo(_p: *const c_char, _mode: c_uint) -> c_int {
    fail(ENOSYS, -1)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn realpath(p: *const c_char, out: *mut c_char) -> *mut c_char {
    let path = tryc!(unsafe { path(p) }, core::ptr::null_mut());
    let abs = tryc!(larp::fs::canonicalize(&absolute(path)).map_err(lerr), core::ptr::null_mut());
    if abs.len() >= 4096 {
        return fail(ENAMETOOLONG, core::ptr::null_mut());
    }
    if out.is_null() {
        return crate::util::to_c(abs.as_bytes());
    }
    unsafe {
        core::ptr::copy_nonoverlapping(abs.as_ptr(), out as *mut u8, abs.len());
        *out.add(abs.len()) = 0;
    }
    out
}

// ───────────────────────── Süreçler ve kimlik ─────────────────────────

#[unsafe(no_mangle)]
pub extern "C" fn getpid() -> c_int {
    sys::getpid() as c_int
}

#[unsafe(no_mangle)]
pub extern "C" fn getppid() -> c_int {
    sys::getppid() as c_int
}

#[unsafe(no_mangle)]
pub extern "C" fn getpgid(pid: c_int) -> c_int {
    ret(larp::process::getpgid(pid.max(0) as u64).map(|v| v as i64)) as c_int
}

#[unsafe(no_mangle)]
pub extern "C" fn getpgrp() -> c_int {
    getpgid(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn setpgid(pid: c_int, pgid: c_int) -> c_int {
    if pid < 0 || pgid < 0 {
        return fail(EINVAL, -1);
    }
    ret_int(larp::process::setpgid(pid as u64, pgid as u64))
}

#[unsafe(no_mangle)]
pub extern "C" fn setsid() -> c_int {
    match larp::process::setpgid(0, 0) {
        Ok(()) => getpid(),
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn fork() -> c_int {
    // Larp'ta süreçler posix_spawn ile başlatılır.
    fail(ENOSYS, -1)
}

#[unsafe(no_mangle)]
pub extern "C" fn vfork() -> c_int {
    fail(ENOSYS, -1)
}

#[unsafe(no_mangle)]
pub extern "C" fn getuid() -> u32 {
    larp::users::uid()
}
#[unsafe(no_mangle)]
pub extern "C" fn geteuid() -> u32 {
    larp::users::euid()
}
#[unsafe(no_mangle)]
pub extern "C" fn getgid() -> u32 {
    larp::users::gid()
}
#[unsafe(no_mangle)]
pub extern "C" fn getegid() -> u32 {
    larp::users::egid()
}
#[unsafe(no_mangle)]
pub extern "C" fn setuid(uid: u32) -> c_int {
    ret_int(larp::users::set_uid(uid))
}
#[unsafe(no_mangle)]
pub extern "C" fn setgid(gid: u32) -> c_int {
    ret_int(larp::users::set_gid(gid))
}
#[unsafe(no_mangle)]
pub extern "C" fn seteuid(uid: u32) -> c_int {
    if uid == larp::users::euid() { 0 } else { setuid(uid) }
}
#[unsafe(no_mangle)]
pub extern "C" fn setegid(gid: u32) -> c_int {
    if gid == larp::users::egid() { 0 } else { setgid(gid) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getgroups(n: c_int, list: *mut u32) -> c_int {
    let c = larp::users::creds();
    let k = c.ngroups as usize;
    if n == 0 {
        return k as c_int;
    }
    if (n as usize) < k {
        return fail(EINVAL, -1);
    }
    for i in 0..k {
        unsafe { *list.add(i) = c.groups[i] };
    }
    k as c_int
}

static LOGIN: [u8; 64] = [0; 64];

#[unsafe(no_mangle)]
pub extern "C" fn getlogin() -> *mut c_char {
    let name = larp::users::user_name(larp::users::uid());
    let p = LOGIN.as_ptr() as *mut u8;
    let n = name.len().min(63);
    unsafe {
        core::ptr::copy_nonoverlapping(name.as_ptr(), p, n);
        *p.add(n) = 0;
    }
    p as *mut c_char
}

fn hostname() -> String {
    larp::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| String::from(s.trim()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| String::from("larp"))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn gethostname(buf: *mut c_char, n: usize) -> c_int {
    let h = hostname();
    if h.len() + 1 > n {
        return fail(ENAMETOOLONG, -1);
    }
    unsafe {
        core::ptr::copy_nonoverlapping(h.as_ptr(), buf as *mut u8, h.len());
        *buf.add(h.len()) = 0;
    }
    0
}

#[repr(C)]
pub struct UtsName {
    sysname: [u8; 65],
    nodename: [u8; 65],
    release: [u8; 65],
    version: [u8; 65],
    machine: [u8; 65],
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn uname(u: *mut UtsName) -> c_int {
    fn put(dst: &mut [u8; 65], s: &str) {
        let n = s.len().min(64);
        dst[..n].copy_from_slice(&s.as_bytes()[..n]);
        dst[n] = 0;
    }
    let u = unsafe { &mut *u };
    put(&mut u.sysname, "Larp");
    put(&mut u.nodename, &hostname());
    put(&mut u.release, "1.0.0");
    put(&mut u.version, "Larp 1.0");
    put(&mut u.machine, "x86_64");
    0
}

/// Çıkış kodunu POSIX durum sözcüğüne çevirir.
fn encode_status(st: larp::process::WaitStatus) -> c_int {
    match st {
        larp::process::WaitStatus::Stopped(sig) => ((sig as c_int) << 8) | 0x7f,
        larp::process::WaitStatus::Exited(c) => match st.signal() {
            Some(sig) => sig as c_int,
            None => (c & 0xff) << 8,
        },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int {
    let target = if pid > 0 { pid as u64 } else { 0 };
    let mut flags = 0;
    if options & 1 != 0 {
        flags |= larp_abi::signal::WNOHANG;
    }
    if options & 2 != 0 {
        flags |= larp_abi::signal::WUNTRACED;
    }
    match larp::process::wait_flags(target, flags) {
        Ok(Some((p, st))) => {
            if !status.is_null() {
                unsafe { *status = encode_status(st) };
            }
            p as c_int
        }
        Ok(None) => 0,
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wait(status: *mut c_int) -> c_int {
    unsafe { waitpid(-1, status, 0) }
}

// ───────────────────────── Zaman ─────────────────────────

pub static START_NS: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
pub struct TimeSpec {
    sec: i64,
    nsec: i64,
}

fn realtime_ns() -> u64 {
    sys::call(nr::CLOCK, &[larp_abi::clock::REALTIME_NS]).map(|v| v as u64).unwrap_or_else(|_| larp::time::unix_time() * 1_000_000_000)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn time(t: *mut i64) -> i64 {
    let v = (realtime_ns() / 1_000_000_000) as i64;
    if !t.is_null() {
        unsafe { *t = v };
    }
    v
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn clock_gettime(id: c_int, ts: *mut TimeSpec) -> c_int {
    let ns = match id {
        0 => realtime_ns(),
        1 | 4 | 7 => larp::time::monotonic_ns(),
        2 | 3 => larp::time::monotonic_ns().saturating_sub(START_NS.load(Ordering::Relaxed)),
        _ => return fail(EINVAL, -1),
    };
    unsafe {
        *ts = TimeSpec { sec: (ns / 1_000_000_000) as i64, nsec: (ns % 1_000_000_000) as i64 };
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn clock_getres(_id: c_int, ts: *mut TimeSpec) -> c_int {
    if !ts.is_null() {
        unsafe { *ts = TimeSpec { sec: 0, nsec: 1 } };
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn timespec_get(ts: *mut TimeSpec, base: c_int) -> c_int {
    if base != 1 {
        return 0;
    }
    unsafe { clock_gettime(0, ts) };
    base
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn gettimeofday(tv: *mut [i64; 2], _tz: *mut c_void) -> c_int {
    if !tv.is_null() {
        let ns = realtime_ns();
        unsafe { *tv = [(ns / 1_000_000_000) as i64, ((ns % 1_000_000_000) / 1000) as i64] };
    }
    0
}

/// İşlemci zamanı yerine süreç başından beri geçen süre (mikrosaniye).
#[unsafe(no_mangle)]
pub extern "C" fn clock() -> c_long {
    (larp::time::monotonic_ns().saturating_sub(START_NS.load(Ordering::Relaxed)) / 1000) as c_long
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn times(t: *mut [c_long; 4]) -> c_long {
    let ticks = (larp::time::monotonic_ns().saturating_sub(START_NS.load(Ordering::Relaxed)) / 10_000_000) as c_long;
    if !t.is_null() {
        unsafe { *t = [ticks, 0, 0, 0] };
    }
    (larp::time::monotonic_ns() / 10_000_000) as c_long
}

#[unsafe(no_mangle)]
pub extern "C" fn __larp_tz_offset() -> c_long {
    larp::time::tz_offset() as c_long
}

fn sleep_for(ns: u64) -> u64 {
    let start = larp::time::monotonic_ns();
    if larp::time::sleep_ns(ns) {
        0
    } else {
        ns.saturating_sub(larp::time::monotonic_ns() - start)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn nanosleep(req: *const TimeSpec, rem: *mut TimeSpec) -> c_int {
    let r = unsafe { &*req };
    if r.sec < 0 || !(0..1_000_000_000).contains(&r.nsec) {
        return fail(EINVAL, -1);
    }
    let left = sleep_for(r.sec as u64 * 1_000_000_000 + r.nsec as u64);
    if left == 0 {
        return 0;
    }
    if !rem.is_null() {
        unsafe { *rem = TimeSpec { sec: (left / 1_000_000_000) as i64, nsec: (left % 1_000_000_000) as i64 } };
    }
    fail(EINTR, -1)
}

#[unsafe(no_mangle)]
pub extern "C" fn sleep(sec: c_uint) -> c_uint {
    sleep_for(sec as u64 * 1_000_000_000).div_ceil(1_000_000_000) as c_uint
}

#[unsafe(no_mangle)]
pub extern "C" fn usleep(us: c_uint) -> c_int {
    if sleep_for(us as u64 * 1000) == 0 { 0 } else { fail(EINTR, -1) }
}

#[unsafe(no_mangle)]
pub extern "C" fn sysconf(name: c_int) -> c_long {
    match name {
        30 => 4096,
        2 => 100,
        4 => 256,
        0 => 61440,
        83 | 84 => larp::system::info().map(|i| i.cpu_count as c_long).unwrap_or(1),
        85 => larp::system::info().map(|i| (i.total_memory / 4096) as c_long).unwrap_or(0),
        _ => fail(EINVAL, -1),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn getpagesize() -> c_int {
    4096
}

// ───────────────────────── Bellek eşleme ─────────────────────────

const MAP_SHARED: c_int = 1;
const MAP_FIXED: c_int = 0x10;
const MAP_ANONYMOUS: c_int = 0x20;
const MAP_FAILED: usize = usize::MAX;

fn larp_prot(prot: c_int) -> usize {
    (prot & 7) as usize
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn mmap(_addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> usize {
    if len == 0 || off < 0 || off & 4095 != 0 {
        return fail(EINVAL, MAP_FAILED);
    }
    if flags & MAP_FIXED != 0 {
        return fail(ENOTSUP, MAP_FAILED);
    }
    let r = if flags & MAP_ANONYMOUS != 0 {
        // Anonim bellek her zaman okunur+yazılır ayrılır, sonra korunur.
        sys::mmap(len, larp_abi::prot::READ | larp_abi::prot::WRITE).and_then(|p| {
            if larp_prot(prot) != 3 {
                larp::mem::protect(p, len, larp_prot(prot)).map(|_| p)
            } else {
                Ok(p)
            }
        })
    } else {
        let mflags = if flags & MAP_SHARED != 0 { larp_abi::map::SHARED } else { larp_abi::map::PRIVATE };
        let r = sys::call(nr::MMAP_FILE, &[fd as usize, off as usize, len, larp_prot(prot), mflags]);
        // Sıradan dosyalar paylaşılan eşlenemez: özel kopyaya düş.
        match r {
            Err(e) if e.0 == EINVAL && flags & MAP_SHARED != 0 && prot & 2 == 0 => {
                sys::call(nr::MMAP_FILE, &[fd as usize, off as usize, len, larp_prot(prot), larp_abi::map::PRIVATE])
            }
            r => r,
        }
    };
    match r {
        Ok(p) => p,
        Err(e) => fail(e.0, MAP_FAILED),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn munmap(addr: *mut c_void, len: usize) -> c_int {
    ret_int(sys::munmap(addr as usize, len).map(|_| ()))
}

#[unsafe(no_mangle)]
pub extern "C" fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int {
    ret_int(larp::mem::protect(addr as usize, len, larp_prot(prot)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shm_open(name: *const c_char, flags: c_int, _mode: c_uint) -> c_int {
    let n = tryc!(unsafe { cstr(name) }, -1);
    let n = n.strip_prefix('/').unwrap_or(n);
    let mut f = 0;
    if flags & O_CREAT != 0 {
        f |= larp_abi::shm::CREATE;
    }
    if flags & O_EXCL != 0 {
        f |= larp_abi::shm::EXCL;
    }
    match sys::call(nr::SHM_OPEN, &[n.as_ptr() as usize, n.len(), f]) {
        Ok(fd) => fd as c_int,
        Err(e) => fail(e.0, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn shm_unlink(name: *const c_char) -> c_int {
    let n = tryc!(unsafe { cstr(name) }, -1);
    ret_int(larp::mem::shm_unlink(n.strip_prefix('/').unwrap_or(n)))
}

// ───────────────────────── Terminal ve rastgelelik ─────────────────────────

#[unsafe(no_mangle)]
pub unsafe extern "C" fn __larp_winsize(fd: c_int, ws: *mut [u16; 4]) -> c_int {
    match sys::ioctl(fd as usize, larp_abi::ioctl::TTY_GET_SIZE, 0) {
        Ok(v) => {
            unsafe { *ws = [(v & 0xffff) as u16, (v >> 16) as u16, 0, 0] };
            0
        }
        Err(_) => fail(ENOTTY, -1),
    }
}

#[repr(C)]
pub struct Termios {
    iflag: u32,
    oflag: u32,
    cflag: u32,
    lflag: u32,
    cc: [u8; 32],
}

const ICANON: u32 = 0o2;
const ECHO: u32 = 0o10;
const ISIG: u32 = 0o1;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcgetattr(fd: c_int, t: *mut Termios) -> c_int {
    let m = match sys::ioctl(fd as usize, larp_abi::ioctl::TTY_GET_MODE, 0) {
        Ok(m) => m,
        Err(_) => return fail(ENOTTY, -1),
    };
    let mut l = 0;
    if m & larp_abi::ioctl::TTY_MODE_CANONICAL != 0 {
        l |= ICANON;
    }
    if m & larp_abi::ioctl::TTY_MODE_ECHO != 0 {
        l |= ECHO;
    }
    if m & larp_abi::ioctl::TTY_MODE_SIGNALS != 0 {
        l |= ISIG;
    }
    let mut cc = [0u8; 32];
    cc[6] = 1; // VMIN
    unsafe { *t = Termios { iflag: 0o400, oflag: 1, cflag: 0, lflag: l, cc } };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcsetattr(fd: c_int, _act: c_int, t: *const Termios) -> c_int {
    let l = unsafe { (*t).lflag };
    let mut m = 0;
    if l & ICANON != 0 {
        m |= larp_abi::ioctl::TTY_MODE_CANONICAL;
    }
    if l & ECHO != 0 {
        m |= larp_abi::ioctl::TTY_MODE_ECHO;
    }
    if l & ISIG != 0 {
        m |= larp_abi::ioctl::TTY_MODE_SIGNALS;
    }
    match sys::ioctl(fd as usize, larp_abi::ioctl::TTY_SET_MODE, m) {
        Ok(_) => 0,
        Err(_) => fail(ENOTTY, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn getentropy(buf: *mut c_void, n: usize) -> c_int {
    if n > 256 {
        return fail(EIO, -1);
    }
    let b = unsafe { core::slice::from_raw_parts_mut(buf as *mut u8, n) };
    if larp::crypto::random_bytes(b) { 0 } else { fail(EIO, -1) }
}

#[unsafe(no_mangle)]
pub extern "C" fn __larp_set_errno(e: c_int) {
    set_errno(e as isize);
}
