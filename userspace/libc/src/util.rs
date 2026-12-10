//! Ortak yardımcılar: errno, C dizgileri.

use core::ffi::{c_char, c_int};

unsafe extern "C" {
    fn __errno_location() -> *mut c_int;
}

pub fn set_errno(e: isize) {
    unsafe { *__errno_location() = e as c_int };
}

pub fn errno() -> c_int {
    unsafe { *__errno_location() }
}

/// `Result`'ı C geleneğine çevirir: hata → errno ve -1.
pub fn ret<T: Into<i64>>(r: larp::Result<T>) -> i64 {
    match r {
        Ok(v) => v.into(),
        Err(e) => {
            set_errno(e.0);
            -1
        }
    }
}

pub fn ret_int(r: larp::Result<()>) -> c_int {
    match r {
        Ok(()) => 0,
        Err(e) => {
            set_errno(e.0);
            -1
        }
    }
}

pub fn fail<T>(e: isize, v: T) -> T {
    set_errno(e);
    v
}

pub unsafe fn strlen(s: *const c_char) -> usize {
    let mut n = 0;
    while unsafe { *s.add(n) } != 0 {
        n += 1;
    }
    n
}

pub unsafe fn bytes<'a>(s: *const c_char) -> &'a [u8] {
    unsafe { core::slice::from_raw_parts(s as *const u8, strlen(s)) }
}

/// C dizgisini `&str` olarak verir (geçersiz UTF-8 → EILSEQ, NULL → EFAULT).
pub unsafe fn cstr<'a>(s: *const c_char) -> Result<&'a str, isize> {
    if s.is_null() {
        return Err(larp_abi::errno::EFAULT);
    }
    core::str::from_utf8(unsafe { bytes(s) }).map_err(|_| 84)
}

/// Bir yol argümanı: boşsa ENOENT.
pub unsafe fn path<'a>(s: *const c_char) -> Result<&'a str, isize> {
    let p = unsafe { cstr(s) }?;
    if p.is_empty() {
        return Err(larp_abi::errno::ENOENT);
    }
    Ok(p)
}

/// NUL ile biten, `malloc` ile ayrılmış kopya.
pub fn to_c(s: &[u8]) -> *mut c_char {
    let p = unsafe { crate::malloc::malloc(s.len() + 1) } as *mut u8;
    if !p.is_null() {
        unsafe {
            core::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
            *p.add(s.len()) = 0;
        }
    }
    p as *mut c_char
}

/// NULL ile biten `char *` dizisinin öğeleri
pub unsafe fn c_array<'a>(arr: *const *const c_char) -> alloc::vec::Vec<&'a str> {
    let mut v = alloc::vec::Vec::new();
    if arr.is_null() {
        return v;
    }
    let mut i = 0;
    loop {
        let p = unsafe { *arr.add(i) };
        if p.is_null() {
            break;
        }
        v.push(core::str::from_utf8(unsafe { bytes(p) }).unwrap_or(""));
        i += 1;
    }
    v
}

/// Kullanıcı yolunu çalışma dizinine göre mutlak ve sade yapar ("." ve ".." çözülür).
pub fn absolute(path: &str) -> alloc::string::String {
    use alloc::string::String;
    use alloc::vec::Vec;
    let base = if path.starts_with('/') { String::new() } else { larp::env::current_dir().unwrap_or_default() };
    let mut parts: Vec<&str> = Vec::new();
    for c in base.split('/').chain(path.split('/')) {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    let mut out = String::new();
    for p in &parts {
        out.push('/');
        out.push_str(p);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}
