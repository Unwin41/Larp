//! exec ailesi ve posix_spawn. Larp'ta `fork` yoktur; yeni süreçler
//! çekirdeğin SPAWN_EX çağrısıyla başlatılır. Açık tanımlayıcılar (FD_CLOEXEC
//! olmayanlar) alt sürece aynı numarayla aktarılır.

use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::{c_char, c_int, c_short, c_uint};

use larp::process::Command;
use larp_abi::errno::*;

use crate::posix::{fd_open, is_cloexec};
use crate::util::{c_array, cstr, fail, path};

/// C tarafındaki `struct __spawn_action` ile aynı düzen
#[repr(C)]
pub struct SpawnAction {
    kind: c_int,
    fd: c_int,
    newfd: c_int,
    flags: c_int,
    mode: c_uint,
    path: *mut c_char,
}

#[repr(C)]
pub struct FileActions {
    count: c_int,
    cap: c_int,
    actions: *mut SpawnAction,
}

#[repr(C)]
pub struct SpawnAttr {
    flags: c_int,
    pgroup: c_int,
}

const ACT_DUP2: c_int = 1;
const ACT_CLOSE: c_int = 2;
const ACT_OPEN: c_int = 3;
const POSIX_SPAWN_SETPGROUP: c_int = 2;
const POSIX_SPAWN_SETSIGDEF: c_int = 4;
/// Çekirdeğin kabul ettiği en çok aktarılan tanımlayıcı
const MAX_PASS: usize = 64;

unsafe extern "C" {
    fn __larp_open(p: *const c_char, flags: c_int, mode: c_uint) -> c_int;
}

fn env_list(envp: *const *const c_char) -> Vec<&'static str> {
    if envp.is_null() { crate::start::c_environ() } else { unsafe { c_array(envp) } }
}

fn build(path: &str, argv: *const *const c_char, envp: *const *const c_char) -> Command {
    let args = unsafe { c_array(argv) };
    let mut c = Command::new(path);
    if let Some(a0) = args.first() {
        c.arg0(a0);
    }
    for a in args.iter().skip(1) {
        c.arg(a);
    }
    c.env_clear();
    for kv in env_list(envp) {
        if let Some((k, v)) = kv.split_once('=') {
            c.env(k, v);
        }
    }
    c
}

/// PATH'te arar; bulunan yolları sırayla döner.
fn candidates(file: &str, envp: *const *const c_char) -> Vec<String> {
    if file.contains('/') {
        return alloc::vec![String::from(file)];
    }
    let path = env_list(envp)
        .iter()
        .find_map(|kv| kv.strip_prefix("PATH="))
        .map(String::from)
        .unwrap_or_else(|| String::from("/bin:/usr/bin"));
    path.split(':')
        .map(|d| if d.is_empty() { String::from(file) } else { alloc::format!("{}/{}", d.trim_end_matches('/'), file) })
        .collect()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execve(p: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> c_int {
    let path = match unsafe { path(p) } {
        Ok(v) => v,
        Err(e) => return fail(e, -1),
    };
    let e = build(path, argv, envp).exec();
    fail(e.0, -1)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execv(p: *const c_char, argv: *const *const c_char) -> c_int {
    unsafe { execve(p, argv, core::ptr::null()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execvpe(file: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> c_int {
    let f = match unsafe { path(file) } {
        Ok(v) => v,
        Err(e) => return fail(e, -1),
    };
    let mut err = ENOENT;
    for cand in candidates(f, envp) {
        let e = build(&cand, argv, envp).exec();
        if e.0 != ENOENT && e.0 != ENOTDIR {
            err = e.0;
        }
    }
    fail(err, -1)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn execvp(file: *const c_char, argv: *const *const c_char) -> c_int {
    unsafe { execvpe(file, argv, core::ptr::null()) }
}

unsafe fn spawn_common(
    pid: *mut c_int,
    paths: Vec<String>,
    fa: *const FileActions,
    attr: *const SpawnAttr,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> c_int {
    // Alt süreçteki tanımlayıcı → üst süreçteki tanımlayıcı
    let mut map: Vec<(c_int, c_int)> = (0..MAX_PASS as c_int).filter(|&fd| fd_open(fd) && !is_cloexec(fd)).map(|fd| (fd, fd)).collect();
    let mut opened: Vec<c_int> = Vec::new();
    let cleanup = |opened: &Vec<c_int>| {
        for &fd in opened {
            crate::posix::close(fd);
        }
    };
    if !fa.is_null() {
        let fa = unsafe { &*fa };
        for i in 0..fa.count.max(0) as usize {
            let a = unsafe { &*fa.actions.add(i) };
            match a.kind {
                ACT_DUP2 => {
                    let Some(&(_, src)) = map.iter().find(|(c, _)| *c == a.fd) else {
                        cleanup(&opened);
                        return EBADF as c_int;
                    };
                    map.retain(|(c, _)| *c != a.newfd);
                    map.push((a.newfd, src));
                }
                ACT_CLOSE => map.retain(|(c, _)| *c != a.fd),
                ACT_OPEN => {
                    let fd = unsafe { __larp_open(a.path, a.flags, a.mode) };
                    if fd < 0 {
                        cleanup(&opened);
                        return crate::util::errno();
                    }
                    opened.push(fd);
                    map.retain(|(c, _)| *c != a.fd);
                    map.push((a.fd, fd));
                }
                _ => {}
            }
        }
    }
    if map.len() > MAX_PASS {
        cleanup(&opened);
        return EMFILE as c_int;
    }
    let mut err = ENOENT;
    let mut result = None;
    for p in &paths {
        let mut c = build(p, argv, envp);
        for &(child, parent) in &map {
            c.fd(child as usize, parent as usize);
        }
        if !attr.is_null() {
            let a = unsafe { &*attr };
            if a.flags & POSIX_SPAWN_SETPGROUP != 0 {
                if a.pgroup == 0 {
                    c.new_group();
                } else {
                    c.group(a.pgroup as u64);
                }
            }
            if a.flags & POSIX_SPAWN_SETSIGDEF != 0 {
                c.reset_signals();
            }
        }
        match c.spawn() {
            Ok(child) => {
                result = Some(child.pid);
                break;
            }
            Err(e) => {
                if e.0 != ENOENT && e.0 != ENOTDIR {
                    err = e.0;
                }
            }
        }
    }
    cleanup(&opened);
    match result {
        Some(p) => {
            if !pid.is_null() {
                unsafe { *pid = p as c_int };
            }
            0
        }
        None => err as c_int,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn posix_spawn(
    pid: *mut c_int,
    p: *const c_char,
    fa: *const FileActions,
    attr: *const SpawnAttr,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> c_int {
    let path = match unsafe { path(p) } {
        Ok(v) => String::from(v),
        Err(e) => return e as c_int,
    };
    unsafe { spawn_common(pid, alloc::vec![path], fa, attr, argv, envp) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn posix_spawnp(
    pid: *mut c_int,
    file: *const c_char,
    fa: *const FileActions,
    attr: *const SpawnAttr,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> c_int {
    let f = match unsafe { cstr(file) } {
        Ok(v) if !v.is_empty() => v,
        Ok(_) => return ENOENT as c_int,
        Err(e) => return e as c_int,
    };
    unsafe { spawn_common(pid, candidates(f, envp), fa, attr, argv, envp) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn posix_spawnattr_setflags(a: *mut SpawnAttr, flags: c_short) -> c_int {
    unsafe { (*a).flags = flags as c_int };
    0
}
