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

/// Standart girdisi terminal olmayan programlar (masaüstü uygulamaları)
/// için: düzeni `/dev/tty` üzerinden ayarlar ya da okur.
pub fn set_keyboard_layout_global(layout: usize) -> Result<()> {
    let f = crate::fs::File::open("/dev/tty")?;
    sys::ioctl(f.fd(), ioctl::KBD_SET_LAYOUT, layout).map(|_| ())
}

pub fn keyboard_layout_global() -> Result<usize> {
    let f = crate::fs::File::open("/dev/tty")?;
    sys::ioctl(f.fd(), ioctl::KBD_GET_LAYOUT, 0)
}

/// Ekranı temizler ve imleci sol üste taşır.
pub fn clear() {
    crate::print!("\x1b[2J\x1b[H");
}

/// Yeni bir sözde terminal çifti açar: (ana uç, uç). Uç, alt süreçlere
/// standart giriş/çıkış olarak verilir; ana uç terminal öykünücüsünde kalır.
pub fn openpty() -> Result<(crate::fs::File, crate::fs::File)> {
    let mut fds = [0u32; 2];
    sys::call(sys::nr::OPENPTY, &[fds.as_mut_ptr() as usize])?;
    Ok((crate::fs::File::from_fd(fds[0] as usize), crate::fs::File::from_fd(fds[1] as usize)))
}

/// Sözde terminalin boyutunu ayarlar (ana uç üzerinden).
pub fn set_size(master_fd: usize, cols: usize, rows: usize) -> Result<()> {
    sys::ioctl(master_fd, ioctl::TTY_SET_SIZE, (cols << 16) | rows).map(|_| ())
}

/// Metin konsolunu ekrana çizdirir ya da (grafik arayüz için) gizler.
pub fn set_console_active(active: bool) -> Result<()> {
    sys::ioctl(io::STDIN, ioctl::CONSOLE_SET_ACTIVE, active as usize).map(|_| ())
}

/// Yankısız satır okur (parola). Terminal değilse düz satır okunur.
pub fn read_password(prompt: &str) -> Option<alloc::string::String> {
    crate::print!("{prompt}");
    io::flush();
    let old = mode().ok();
    if let Some(m) = old {
        let _ = set_mode((m | CANONICAL) & !ECHO);
    }
    let line = io::read_line();
    if let Some(m) = old {
        let _ = set_mode(m);
        crate::println!();
    }
    line.map(|l| alloc::string::String::from(l.trim_end_matches('\r')))
}
