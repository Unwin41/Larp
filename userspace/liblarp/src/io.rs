//! Standart giriş/çıkış.
//!
//! Standart çıkış küçük yazmaları birleştirmek için tamponlanır; satır sonunda
//! (terminale yazılırken) ya da program biterken boşaltılır.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::{Result, sys};

pub const STDIN: usize = 0;
pub const STDOUT: usize = 1;
pub const STDERR: usize = 2;

struct OutBuf {
    lock: AtomicBool,
    buf: UnsafeCell<[u8; 1024]>,
    len: UnsafeCell<usize>,
}

// Erişim `lock` ile sıralanır (iş parçacıkları).
unsafe impl Sync for OutBuf {}

static OUT: OutBuf = OutBuf {
    lock: AtomicBool::new(false),
    buf: UnsafeCell::new([0; 1024]),
    len: UnsafeCell::new(0),
};

/// Tampon kilidi (kısa süreli; tutan iş parçacığı kesilirse sıra verilir)
struct OutLock;

impl OutLock {
    fn take() -> OutLock {
        let mut spins = 0u32;
        while OUT.lock.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            spins += 1;
            if spins > 64 {
                sys::yield_now();
            } else {
                core::hint::spin_loop();
            }
        }
        OutLock
    }
}

impl Drop for OutLock {
    fn drop(&mut self) {
        OUT.lock.store(false, Ordering::Release);
    }
}

/// Bir arabelleğin tamamını yazar.
pub fn write_all(fd: usize, mut data: &[u8]) -> Result<()> {
    while !data.is_empty() {
        let n = sys::write(fd, data)?;
        if n == 0 {
            return Err(crate::Error(larp_abi::errno::EIO));
        }
        data = &data[n..];
    }
    Ok(())
}

/// Standart çıkış tamponunu boşaltır.
pub fn flush() {
    let _l = OutLock::take();
    flush_locked();
}

fn flush_locked() {
    unsafe {
        let len = &mut *OUT.len.get();
        if *len > 0 {
            let _ = write_all(STDOUT, &(&*OUT.buf.get())[..*len]);
            *len = 0;
        }
    }
}

fn stdout_write(data: &[u8]) {
    let _l = OutLock::take();
    unsafe {
        let len = &mut *OUT.len.get();
        let buf = &mut *OUT.buf.get();
        if data.len() > buf.len() {
            flush_locked();
            let _ = write_all(STDOUT, data);
            return;
        }
        if *len + data.len() > buf.len() {
            flush_locked();
        }
        buf[*len..*len + data.len()].copy_from_slice(data);
        *len += data.len();
        if data.contains(&b'\n') {
            flush_locked();
        }
    }
}

/// Belirli bir tanımlayıcıya biçimli yazan yardımcı.
pub struct FdWriter(pub usize);

impl Write for FdWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.0 == STDOUT {
            stdout_write(s.as_bytes());
            Ok(())
        } else {
            write_all(self.0, s.as_bytes()).map_err(|_| fmt::Error)
        }
    }
}

pub fn write_fmt_to(fd: usize, args: fmt::Arguments) -> fmt::Result {
    if fd == STDERR {
        flush();
    }
    FdWriter(fd).write_fmt(args)
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    let _ = write_fmt_to(STDOUT, args);
}

#[doc(hidden)]
pub fn _eprint(args: fmt::Arguments) {
    let _ = write_fmt_to(STDERR, args);
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => { $crate::io::_print(format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($arg:tt)*) => { $crate::io::_print(format_args!("{}\n", format_args!($($arg)*))) };
}

#[macro_export]
macro_rules! eprint {
    ($($arg:tt)*) => { $crate::io::_eprint(format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! eprintln {
    () => { $crate::eprint!("\n") };
    ($($arg:tt)*) => { $crate::io::_eprint(format_args!("{}\n", format_args!($($arg)*))) };
}

/// Ham bayt yazma (tampon önce boşaltılır).
pub fn write_bytes(fd: usize, data: &[u8]) -> Result<()> {
    if fd == STDOUT {
        stdout_write(data);
        Ok(())
    } else {
        write_all(fd, data)
    }
}

/// Standart girişten bir satır okur (satır sonu hariç). Dosya sonunda `None`.
pub fn read_line() -> Option<String> {
    flush();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    loop {
        match sys::read(STDIN, &mut b) {
            Ok(0) => {
                if line.is_empty() {
                    return None;
                }
                break;
            }
            Ok(_) => {
                if b[0] == b'\n' {
                    break;
                }
                line.push(b[0]);
            }
            Err(e) if e.0 == larp_abi::errno::EINTR => return None,
            Err(_) => return None,
        }
    }
    Some(String::from_utf8_lossy(&line).into_owned())
}

/// Bir tanımlayıcıdan dosya sonuna kadar okur.
pub fn read_to_end(fd: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = sys::read(fd, &mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n]);
    }
}

/// Bir tanımlayıcıda okunacak veri gelene dek bekler (`timeout_ms` = None: süresiz).
/// Veri hazırsa `true`.
pub fn wait_readable(fd: usize, timeout_ms: Option<u64>) -> bool {
    let mut p = larp_abi::PollFd { fd: fd as i32, events: larp_abi::POLL_IN, revents: 0 };
    let t = timeout_ms.map(|t| t as usize).unwrap_or(usize::MAX);
    matches!(sys::call(sys::nr::POLL, &[&mut p as *mut _ as usize, 1, t]), Ok(n) if n > 0)
}

/// Standart girişten satırları okuyan yineleyici (UTF-8 kayıplı).
pub fn lines(fd: usize) -> Lines {
    Lines { fd, buf: Vec::new(), done: false }
}

pub struct Lines {
    fd: usize,
    buf: Vec<u8>,
    done: bool,
}

impl Iterator for Lines {
    type Item = String;
    fn next(&mut self) -> Option<String> {
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                return Some(String::from_utf8_lossy(&line[..i]).into_owned());
            }
            if self.done {
                if self.buf.is_empty() {
                    return None;
                }
                let line = core::mem::take(&mut self.buf);
                return Some(String::from_utf8_lossy(&line).into_owned());
            }
            let mut tmp = [0u8; 4096];
            match sys::read(self.fd, &mut tmp) {
                Ok(0) | Err(_) => self.done = true,
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
            }
        }
    }
}

/// Birden çok tanımlayıcıyı bekler; hazır olanların sayısını döner.
/// `timeout_ms` = None: süresiz.
pub fn poll(fds: &mut [larp_abi::PollFd], timeout_ms: Option<u64>) -> usize {
    let t = timeout_ms.map(|t| t as usize).unwrap_or(usize::MAX);
    sys::call(sys::nr::POLL, &[fds.as_mut_ptr() as usize, fds.len(), t]).unwrap_or(0)
}
