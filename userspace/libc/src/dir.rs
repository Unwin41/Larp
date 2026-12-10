//! dirent.h: dizin okuma. Girdiler `opendir` sırasında bir kez okunur.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ffi::{c_char, c_int};

use larp_abi::FileType;
use larp_abi::errno::{EBADF, ENOTDIR};

use crate::util::{fail, path};

#[repr(C)]
pub struct Dirent {
    ino: u64,
    off: i64,
    reclen: u16,
    kind: u8,
    name: [u8; 256],
}

pub struct Dir {
    entries: Vec<larp::fs::DirEntry>,
    pos: usize,
    fd: c_int,
    ent: Dirent,
}

fn dt(kind: u8) -> u8 {
    match FileType::from_u8(kind) {
        Some(FileType::File) => 8,
        Some(FileType::Directory) => 4,
        Some(FileType::CharDevice) => 2,
        Some(FileType::BlockDevice) => 6,
        Some(FileType::Pipe) => 1,
        Some(FileType::Socket) => 12,
        Some(FileType::Symlink) => 10,
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn opendir(p: *const c_char) -> *mut Dir {
    let path = match unsafe { path(p) } {
        Ok(v) => v,
        Err(e) => return fail(e, core::ptr::null_mut()),
    };
    if !larp::fs::is_dir(path) {
        return fail(if larp::fs::exists(path) { ENOTDIR } else { larp_abi::errno::ENOENT }, core::ptr::null_mut());
    }
    match larp::fs::read_dir(path) {
        Ok(entries) => Box::into_raw(Box::new(Dir {
            entries,
            pos: 0,
            fd: -1,
            ent: Dirent { ino: 0, off: 0, reclen: 0, kind: 0, name: [0; 256] },
        })),
        Err(e) => fail(e.0, core::ptr::null_mut()),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn fdopendir(_fd: c_int) -> *mut Dir {
    fail(larp_abi::errno::ENOSYS, core::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn readdir(d: *mut Dir) -> *mut Dirent {
    if d.is_null() {
        return fail(EBADF, core::ptr::null_mut());
    }
    let d = unsafe { &mut *d };
    // "." ve ".." önce gelir (Larp readdir bunları vermez).
    let (name, kind, ino): (&[u8], u8, u64) = match d.pos {
        0 => (b".", 4, 1),
        1 => (b"..", 4, 1),
        i => match d.entries.get(i - 2) {
            Some(e) => (e.name.as_bytes(), dt(e.kind as u8), e.inode),
            None => return core::ptr::null_mut(),
        },
    };
    d.pos += 1;
    let n = name.len().min(255);
    d.ent.name[..n].copy_from_slice(&name[..n]);
    d.ent.name[n] = 0;
    d.ent.kind = kind;
    d.ent.ino = ino.max(1);
    d.ent.off = d.pos as i64;
    d.ent.reclen = core::mem::size_of::<Dirent>() as u16;
    &mut d.ent
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn closedir(d: *mut Dir) -> c_int {
    if d.is_null() {
        return fail(EBADF, -1);
    }
    drop(unsafe { Box::from_raw(d) });
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rewinddir(d: *mut Dir) {
    if !d.is_null() {
        unsafe { (*d).pos = 0 };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dirfd(d: *mut Dir) -> c_int {
    if d.is_null() { fail(EBADF, -1) } else { unsafe { (*d).fd } }
}
