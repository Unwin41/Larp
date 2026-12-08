//! Standart giriş/çıkış.
//!
//! Standart çıkış küçük yazmaları birleştirmek için tamponlanır; satır sonunda
//! (terminale yazılırken) ya da program biterken boşaltılır.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::fmt::{self, Write};

use crate::{Result, sys};

pub const STDIN: usize = 0;
pub const STDOUT: usize = 1;
pub const STDERR: usize = 2;

struct OutBuf {
    buf: UnsafeCell<[u8; 1024]>,
    len: UnsafeCell<usize>,
}

// Süreçler tek görevlidir.
unsafe impl Sync for OutBuf {}

static OUT: OutBuf = OutBuf {
    buf: UnsafeCell::new([0; 1024]),
    len: UnsafeCell::new(0),
};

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
    unsafe {
        let len = &mut *OUT.len.get();
        if *len > 0 {
            let _ = write_all(STDOUT, &(&*OUT.buf.get())[..*len]);
            *len = 0;
        }
    }
}

fn stdout_write(data: &[u8]) {
    unsafe {
        let len = &mut *OUT.len.get();
        let buf = &mut *OUT.buf.get();
        if data.len() > buf.len() {
            flush();
            let _ = write_all(STDOUT, data);
            return;
        }
        if *len + data.len() > buf.len() {
            flush();
        }
        buf[*len..*len + data.len()].copy_from_slice(data);
        *len += data.len();
        if data.contains(&b'\n') {
            flush();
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
