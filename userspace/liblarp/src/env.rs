//! Program argümanları, ortam değişkenleri ve çalışma dizini.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use crate::{Result, sys};

struct Args(UnsafeCell<Vec<&'static str>>);
unsafe impl Sync for Args {}

static ARGS: Args = Args(UnsafeCell::new(Vec::new()));

/// Ortam: "AD=değer" dizgileri (sıra korunur)
static ENV: crate::sync::Mutex<Vec<String>> = crate::sync::Mutex::new(Vec::new());

unsafe fn strings(n: usize, pairs: *const [u64; 2]) -> impl Iterator<Item = &'static str> {
    (0..n).map(move |i| {
        let [ptr, len] = unsafe { *pairs.add(i) };
        let bytes = unsafe { core::slice::from_raw_parts(ptr as *const u8, len as usize) };
        core::str::from_utf8(bytes).unwrap_or("")
    })
}

/// # Güvenlik
/// Yalnızca `_start` tarafından bir kez çağrılır.
pub(crate) unsafe fn init(argc: usize, argv: *const [u64; 2], envc: usize, envp: *const [u64; 2]) {
    let v = unsafe { &mut *ARGS.0.get() };
    v.extend(unsafe { strings(argc, argv) });
    if envc > 0 && !envp.is_null() {
        let mut e = ENV.lock();
        for kv in unsafe { strings(envc, envp) } {
            if kv.contains('=') {
                e.push(String::from(kv));
            }
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('=') && !name.contains('\0')
}

/// Ortam değişkeninin değeri
pub fn var(name: &str) -> Option<String> {
    let e = ENV.lock();
    e.iter().find_map(|kv| kv.strip_prefix(name).and_then(|r| r.strip_prefix('=')).map(String::from))
}

/// Ortam değişkenini ayarlar (alt süreçlere aktarılır).
pub fn set_var(name: &str, value: &str) {
    if !valid_name(name) || value.contains('\0') {
        return;
    }
    let mut e = ENV.lock();
    let kv = alloc::format!("{name}={value}");
    match e.iter_mut().find(|kv| kv.strip_prefix(name).is_some_and(|r| r.starts_with('='))) {
        Some(slot) => *slot = kv,
        None => e.push(kv),
    }
}

pub fn remove_var(name: &str) {
    ENV.lock().retain(|kv| !kv.strip_prefix(name).is_some_and(|r| r.starts_with('=')));
}

/// Tüm ortam: (ad, değer) çiftleri
pub fn vars() -> Vec<(String, String)> {
    ENV.lock()
        .iter()
        .filter_map(|kv| kv.split_once('=').map(|(k, v)| (String::from(k), String::from(v))))
        .collect()
}

/// Ortamın "AD=değer" biçiminde kopyası
pub fn environ() -> Vec<String> {
    ENV.lock().clone()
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
