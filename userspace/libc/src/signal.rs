//! signal.h: C işleyicileri tek bir Rust dağıtıcısı üzerinden çağrılır
//! (çekirdek işleyiciye (sinyal, adres) verir; SA_SIGINFO işleyicileri
//! `siginfo_t` bekler).

use core::ffi::{c_int, c_void};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use larp::signal::{self as ls, Handler};
use larp_abi::errno::EINVAL;
use larp_abi::signal as abi;

use crate::util::{fail, ret_int};

const NSIG: usize = 32;
const SA_SIGINFO: c_int = 4;
const SA_NODEFER: c_int = 0x4000_0000;
const SA_RESETHAND: c_int = 0x8000_0000u32 as c_int;
const SA_RESTART: c_int = 0x1000_0000;

#[repr(C)]
pub struct SigInfo {
    signo: c_int,
    code: c_int,
    errno: c_int,
    pid: c_int,
    uid: u32,
    addr: *mut c_void,
    status: c_int,
}

#[repr(C)]
pub struct SigAction {
    handler: usize,
    mask: u64,
    flags: c_int,
}

static HANDLERS: [AtomicUsize; NSIG] = [const { AtomicUsize::new(0) }; NSIG];
static FLAGS: [AtomicU64; NSIG] = [const { AtomicU64::new(0) }; NSIG];

/// C sigset_t: bit (sinyal - 1). Larp: bit sinyal.
fn to_larp(set: u64) -> u64 {
    set << 1
}
fn from_larp(set: u64) -> u64 {
    set >> 1
}

extern "C" fn dispatch(sig: u32, addr: u64) {
    let i = sig as usize;
    if i >= NSIG {
        return;
    }
    let h = HANDLERS[i].load(Ordering::Acquire);
    if h <= 1 {
        return;
    }
    if FLAGS[i].load(Ordering::Relaxed) as c_int & SA_SIGINFO != 0 {
        let mut info = SigInfo {
            signo: sig as c_int,
            code: 0,
            errno: 0,
            pid: 0,
            uid: 0,
            addr: addr as *mut c_void,
            status: 0,
        };
        let f: extern "C" fn(c_int, *mut SigInfo, *mut c_void) = unsafe { core::mem::transmute(h) };
        f(sig as c_int, &mut info, core::ptr::null_mut());
    } else {
        let f: extern "C" fn(c_int) = unsafe { core::mem::transmute(h) };
        f(sig as c_int);
    }
}

fn install(sig: c_int, handler: usize, flags: c_int, mask: u64) -> Result<usize, isize> {
    if sig <= 0 || sig as usize >= NSIG || sig as u32 == abi::SIGKILL || sig as u32 == abi::SIGSTOP {
        return Err(EINVAL);
    }
    let h = match handler {
        0 => Handler::Default,
        1 => Handler::Ignore,
        _ => Handler::Func(dispatch),
    };
    let mut lflags = 0;
    if flags & SA_RESTART != 0 {
        lflags |= abi::SA_RESTART;
    }
    if flags & SA_NODEFER != 0 {
        lflags |= abi::SA_NODEFER;
    }
    if flags & SA_RESETHAND != 0 {
        lflags |= abi::SA_RESETHAND;
    }
    let i = sig as usize;
    let old = HANDLERS[i].swap(handler, Ordering::AcqRel);
    FLAGS[i].store(flags as u32 as u64, Ordering::Relaxed);
    match ls::set_action(sig as u32, h, lflags, to_larp(mask)) {
        Ok(prev) => Ok(match prev {
            Handler::Default => 0,
            Handler::Ignore => 1,
            Handler::Func(_) => old.max(2),
        }),
        Err(e) => {
            HANDLERS[i].store(old, Ordering::Release);
            Err(e.0)
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn signal(sig: c_int, handler: usize) -> usize {
    match install(sig, handler, SA_RESTART, 0) {
        Ok(old) => old,
        Err(e) => fail(e, usize::MAX),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigaction(sig: c_int, act: *const SigAction, old: *mut SigAction) -> c_int {
    if sig <= 0 || sig as usize >= NSIG {
        return fail(EINVAL, -1);
    }
    let i = sig as usize;
    if act.is_null() {
        if !old.is_null() {
            unsafe {
                *old = SigAction {
                    handler: HANDLERS[i].load(Ordering::Acquire),
                    mask: 0,
                    flags: FLAGS[i].load(Ordering::Relaxed) as c_int,
                }
            };
        }
        return 0;
    }
    let a = unsafe { &*act };
    let prev_flags = FLAGS[i].load(Ordering::Relaxed) as c_int;
    match install(sig, a.handler, a.flags, a.mask) {
        Ok(h) => {
            if !old.is_null() {
                unsafe { *old = SigAction { handler: h, mask: 0, flags: prev_flags } };
            }
            0
        }
        Err(e) => fail(e, -1),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigprocmask(how: c_int, set: *const u64, old: *mut u64) -> c_int {
    let prev = if set.is_null() {
        ls::mask()
    } else {
        let s = to_larp(unsafe { *set });
        match how {
            0 => ls::block(s),
            1 => ls::unblock(s),
            2 => ls::set_mask(s),
            _ => return fail(EINVAL, -1),
        }
    };
    if !old.is_null() {
        unsafe { *old = from_larp(prev) };
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pthread_sigmask(how: c_int, set: *const u64, old: *mut u64) -> c_int {
    if unsafe { sigprocmask(how, set, old) } < 0 { crate::util::errno() } else { 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigpending(set: *mut u64) -> c_int {
    unsafe { *set = from_larp(ls::pending()) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sigsuspend(mask: *const u64) -> c_int {
    let old = ls::set_mask(to_larp(unsafe { *mask }));
    // Bir sinyal işleyicisi çalışana kadar uyu.
    while larp::time::sleep_ns(3_600_000_000_000) {}
    ls::set_mask(old);
    fail(larp_abi::errno::EINTR, -1)
}

#[unsafe(no_mangle)]
pub extern "C" fn pause() -> c_int {
    while larp::time::sleep_ns(3_600_000_000_000) {}
    fail(larp_abi::errno::EINTR, -1)
}

#[unsafe(no_mangle)]
pub extern "C" fn raise(sig: c_int) -> c_int {
    ret_int(ls::raise(sig as u32))
}

#[unsafe(no_mangle)]
pub extern "C" fn kill(pid: c_int, sig: c_int) -> c_int {
    let r = if pid > 0 {
        larp::process::signal(pid as u64, sig as u32)
    } else if pid == 0 {
        larp::process::signal_group(0, sig as u32)
    } else if pid == -1 {
        Err(larp::Error(larp_abi::errno::EPERM))
    } else {
        larp::process::signal_group((-(pid as i64)) as u64, sig as u32)
    };
    ret_int(r)
}

#[unsafe(no_mangle)]
pub extern "C" fn killpg(pgid: c_int, sig: c_int) -> c_int {
    if pgid < 0 {
        return fail(EINVAL, -1);
    }
    ret_int(larp::process::signal_group(pgid as u64, sig as u32))
}

#[unsafe(no_mangle)]
pub extern "C" fn alarm(sec: u32) -> u32 {
    let left = ls::alarm(sec as u64 * 1000);
    left.div_ceil(1000) as u32
}
