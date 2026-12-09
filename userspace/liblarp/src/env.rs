//! Program argümanları ve çalışma dizini.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use crate::{Result, sys};

struct Args(UnsafeCell<Vec<&'static str>>);
unsafe impl Sync for Args {}

static ARGS: Args = Args(UnsafeCell::new(Vec::new()));

/// # Güvenlik
/// Yalnızca `_start` tarafından bir kez çağrılır.
pub(crate) unsafe fn init(argc: usize, argv: *const [u64; 2]) {
    let v = unsafe { &mut *ARGS.0.get() };
    for i in 0..argc {
        let [ptr, len] = unsafe { *argv.add(i) };
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
        v.push(core::str::from_utf8(bytes).unwrap_or(""));
    }
}

/// Komut satırı argümanları (ilki program yolu).
pub fn args() -> &'static [&'static str] {
    unsafe { &*ARGS.0.get() }
}

/// Program adı (yolun son bileşeni).
pub fn program_name() -> &'static str {
    args()
        .first()
        .map(|a| a.rsplit('/').next().unwrap_or(a))
        .unwrap_or("?")
}

pub fn current_dir() -> Result<String> {
    let mut buf = alloc::vec![0u8; 512];
    let n = sys::call(sys::nr::GETCWD, &[buf.as_mut_ptr() as usize, buf.len()])?;
    buf.truncate(n);
    Ok(String::from_utf8(buf).unwrap_or_else(|_| String::from("/")))
}

pub fn set_current_dir(path: &str) -> Result<()> {
    sys::call(sys::nr::CHDIR, &[path.as_ptr() as usize, path.len()]).map(|_| ())
}
