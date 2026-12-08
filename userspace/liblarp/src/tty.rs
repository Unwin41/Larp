//! Terminal denetimi.

use larp_abi::ioctl;

use crate::{Result, io, sys};

/// Terminal modu bitleri.
pub use larp_abi::ioctl::{
    TTY_MODE_CANONICAL as CANONICAL, TTY_MODE_ECHO as ECHO, TTY_MODE_SIGNALS as SIGNALS,
};

pub fn mode() -> Result<usize> {
    sys::ioctl(io::STDIN, ioctl::TTY_GET_MODE, 0)
}

pub fn set_mode(mode: usize) -> Result<()> {
    sys::ioctl(io::STDIN, ioctl::TTY_SET_MODE, mode).map(|_| ())
}

/// Ham mod: tuşlar anında, yankısız; Ctrl+C sinyal üretmeye devam eder.
pub fn set_raw(signals: bool) -> Result<usize> {
    let old = mode()?;
    set_mode(if signals { SIGNALS } else { 0 })?;
    Ok(old)
}

/// (sütun, satır)
pub fn size() -> (usize, usize) {
    match sys::ioctl(io::STDOUT, ioctl::TTY_GET_SIZE, 0) {
        Ok(v) => (v >> 16, v & 0xFFFF),
        Err(_) => (80, 25),
    }
}

pub fn set_foreground(pid: u64) {
    let _ = sys::ioctl(io::STDIN, ioctl::TTY_SET_FOREGROUND, pid as usize);
}

pub fn is_tty(fd: usize) -> bool {
    sys::ioctl(fd, ioctl::TTY_GET_MODE, 0).is_ok()
}

/// Klavye düzeni: 0 = Türkçe Q, 1 = ABD.
pub fn set_keyboard_layout(layout: usize) -> Result<()> {
    sys::ioctl(io::STDIN, ioctl::KBD_SET_LAYOUT, layout).map(|_| ())
}

pub fn keyboard_layout() -> Result<usize> {
    sys::ioctl(io::STDIN, ioctl::KBD_GET_LAYOUT, 0)
}

/// Ekranı temizler ve imleci sol üste taşır.
pub fn clear() {
    crate::print!("\x1b[2J\x1b[H");
}
