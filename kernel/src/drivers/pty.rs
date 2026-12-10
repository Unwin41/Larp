//! Sözde terminaller (PTY): grafik terminal pencereleri için.
//!
//! Ana uç (master) terminal öykünücüsündedir: yazdıkları klavye girdisi gibi
//! satır disiplininden geçer, okudukları programların çıktısıdır. Uç (slave)
//! tarafı programlara normal bir TTY gibi görünür (mod, boyut, Ctrl+C).

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::sync::Arc;
use core::any::Any;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use larp_abi::{POLL_HUP, POLL_IN, POLL_OUT, Stat, errno::*, ioctl};

use super::tty::{InputEffect, Ldisc};
use crate::fs::{File, Inode, KResult};
use crate::sync::{IrqMutex, WaitQueue};

/// Uçtan ana uca bekleyen çıktının üst sınırı (yazan bekletilir).
const OUT_LIMIT: usize = 64 * 1024;

struct Pty {
    ld: IrqMutex<Ldisc>,
    out: IrqMutex<VecDeque<u8>>,
    /// Uç tarafında okuma bekleyenler
    in_wq: WaitQueue,
    /// Ana uçta okuma bekleyenler ve uçta yer bekleyen yazarlar
    out_wq: WaitQueue,
    /// (sütun << 16) | satır
    size: AtomicUsize,
    master_gone: AtomicBool,
    slave_gone: AtomicBool,
}

impl Pty {
    fn apply(&self, fx: InputEffect) {
        if !fx.echo.is_empty() {
            self.out.lock().extend(fx.echo.iter());
            self.out_wq.wake_all();
        }
        if let Some((fg, sig)) = fx.signal {
            crate::signal::send_foreground(fg, sig);
        }
        if fx.wake {
            self.in_wq.wake_all();
        }
    }
}

pub struct PtyMaster {
    ino: u64,
    pty: Arc<Pty>,
}

pub struct PtySlave {
    ino: u64,
    pty: Arc<Pty>,
}

impl Drop for PtyMaster {
    fn drop(&mut self) {
        self.pty.master_gone.store(true, Ordering::Release);
        // Bağlantı koptu: ön plandaki süreci sonlandır, okuyucuları uyandır.
        let fg = self.pty.ld.lock().fg_pid;
        crate::signal::send_foreground(fg, larp_abi::signal::SIGHUP);
        self.pty.in_wq.wake_all();
        self.pty.out_wq.wake_all();
    }
}

impl Drop for PtySlave {
    fn drop(&mut self) {
        self.pty.slave_gone.store(true, Ordering::Release);
        self.pty.out_wq.wake_all();
    }
}

impl Inode for PtyMaster {
    fn stat(&self) -> Stat {
        crate::fs::devfs::char_stat(self.ino)
    }

    fn read_at(&self, _: u64, buf: &mut [u8], nonblock: bool) -> KResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut n = 0;
        let mut eof = false;
        let ok = self.pty.out_wq.wait_until(|| {
            let mut out = self.pty.out.lock();
            while n < buf.len() {
                match out.pop_front() {
                    Some(b) => {
                        buf[n] = b;
                        n += 1;
                    }
                    None => break,
                }
            }
            if n == 0 && self.pty.slave_gone.load(Ordering::Acquire) {
                eof = true;
            }
            n > 0 || eof || nonblock
        });
        if n > 0 {
            // Yer açıldı: bekleyen yazarları uyandır.
            self.pty.out_wq.wake_all();
            return Ok(n);
        }
        if !ok {
            return Err(EINTR);
        }
        if eof {
            return Ok(0);
        }
        Err(EAGAIN)
    }

    fn write_at(&self, _: u64, buf: &[u8]) -> KResult<usize> {
        let mut fx = InputEffect::default();
        self.pty.ld.lock().input_bytes(buf, &mut fx);
        self.pty.apply(fx);
        Ok(buf.len())
    }

    fn ioctl(&self, cmd: usize, arg: usize) -> KResult<usize> {
        match cmd {
            ioctl::TTY_SET_SIZE => {
                self.pty.size.store(arg, Ordering::Relaxed);
                Ok(0)
            }
            ioctl::TTY_GET_SIZE => Ok(self.pty.size.load(Ordering::Relaxed)),
            _ => Err(ENOTTY),
        }
    }

    fn poll(&self) -> u16 {
        let mut r = POLL_OUT;
        if !self.pty.out.lock().is_empty() {
            r |= POLL_IN;
        } else if self.pty.slave_gone.load(Ordering::Acquire) {
            r |= POLL_IN | POLL_HUP;
        }
        r
    }

    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&self.pty.out_wq)
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Inode for PtySlave {
    fn stat(&self) -> Stat {
        crate::fs::devfs::char_stat(self.ino)
    }

    fn read_at(&self, _: u64, buf: &mut [u8], nonblock: bool) -> KResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        super::tty::background_read_check(self.pty.ld.lock().fg_pid)?;
        let mut result = None;
        let ok = self.pty.in_wq.wait_until(|| {
            result = self.pty.ld.lock().read(buf);
            if result.is_none() && self.pty.master_gone.load(Ordering::Acquire) {
                result = Some(0);
            }
            result.is_some() || nonblock
        });
        if let Some(n) = result {
            return Ok(n);
        }
        if !ok {
            return Err(EINTR);
        }
        Err(EAGAIN)
    }

    fn write_at(&self, _: u64, buf: &[u8]) -> KResult<usize> {
        if self.pty.master_gone.load(Ordering::Acquire) {
            return Err(EIO);
        }
        // Ana uç okumazsa sınırsız büyümesin.
        let ok = self.pty.out_wq.wait_until(|| {
            self.pty.out.lock().len() < OUT_LIMIT || self.pty.master_gone.load(Ordering::Acquire)
        });
        if !ok {
            return Err(EINTR);
        }
        self.pty.out.lock().extend(buf.iter());
        self.pty.out_wq.wake_all();
        Ok(buf.len())
    }

    fn ioctl(&self, cmd: usize, arg: usize) -> KResult<usize> {
        match cmd {
            ioctl::TTY_SET_MODE => {
                self.pty.ld.lock().set_mode(arg);
                Ok(0)
            }
            ioctl::TTY_GET_MODE => Ok(self.pty.ld.lock().mode),
            ioctl::TTY_GET_SIZE => Ok(self.pty.size.load(Ordering::Relaxed)),
            ioctl::TTY_SET_FOREGROUND => {
                self.pty.ld.lock().fg_pid = arg as u64;
                Ok(0)
            }
            // Konsolu bir pencereden açıp kapatmak anlamsız: yok say.
            ioctl::CONSOLE_SET_ACTIVE => Ok(0),
            _ => super::tty::common_ioctl(cmd, arg),
        }
    }

    fn poll(&self) -> u16 {
        let mut r = POLL_OUT;
        if self.pty.ld.lock().readable() || self.pty.master_gone.load(Ordering::Acquire) {
            r |= POLL_IN;
        }
        r
    }

    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&self.pty.in_wq)
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Yeni bir sözde terminal çifti oluşturur: (ana, uç) dosyaları.
pub fn open() -> (Arc<File>, Arc<File>) {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let pty = Arc::new(Pty {
        ld: IrqMutex::new(Ldisc::new()),
        out: IrqMutex::new(VecDeque::new()),
        in_wq: WaitQueue::new(),
        out_wq: WaitQueue::new(),
        size: AtomicUsize::new((80 << 16) | 25),
        master_gone: AtomicBool::new(false),
        slave_gone: AtomicBool::new(false),
    });
    let master = Arc::new(PtyMaster { ino: crate::fs::alloc_inode_number(), pty: pty.clone() });
    let slave = Arc::new(PtySlave { ino: crate::fs::alloc_inode_number(), pty });
    let rw = larp_abi::open::READ | larp_abi::open::WRITE;
    (
        File::new(master, alloc::format!("pty:[ana {n}]"), rw),
        File::new(slave, String::from(alloc::format!("/dev/pts/{n}")), rw),
    )
}
