//! Program girişi: liblarp `_start` → `__larp_main` → C `main`.

use alloc::vec::Vec;
use core::ffi::{c_char, c_int};

use crate::util::to_c;

unsafe extern "C" {
    fn main(argc: c_int, argv: *mut *mut c_char, envp: *mut *mut c_char) -> c_int;
    fn exit(code: c_int) -> !;
    static mut environ: *mut *mut c_char;
}

/// `malloc` ile ayrılmış, NULL ile biten C dizgi dizisi
pub fn c_list<'a>(items: impl Iterator<Item = &'a [u8]>) -> *mut *mut c_char {
    let v: Vec<*mut c_char> = items.map(to_c).collect();
    let arr = unsafe { crate::malloc::malloc((v.len() + 1) * 8) } as *mut *mut c_char;
    for (i, p) in v.iter().enumerate() {
        unsafe { *arr.add(i) = *p };
    }
    unsafe { *arr.add(v.len()) = core::ptr::null_mut() };
    arr
}

#[unsafe(no_mangle)]
fn __larp_main() -> i32 {
    let args = larp::env::args();
    let argv = c_list(args.iter().map(|a| a.as_bytes()));
    let env = larp::env::environ();
    let envp = c_list(env.iter().map(|e| e.as_bytes()));
    unsafe {
        environ = envp;
        exit(main(args.len() as c_int, argv, envp))
    }
}

/// C `environ` içeriği ("AD=değer" dizgileri)
pub fn c_environ() -> Vec<&'static str> {
    unsafe { crate::util::c_array(environ as *const *const c_char) }
}

#[unsafe(no_mangle)]
pub extern "C" fn _Exit(code: c_int) -> ! {
    // POSIX: yalnızca düşük 8 bit görünür (`exit(-1)` → 255).
    larp::sys::exit(code & 0xff)
}

#[unsafe(no_mangle)]
pub extern "C" fn _exit(code: c_int) -> ! {
    _Exit(code)
}
