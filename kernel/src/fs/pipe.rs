//! Borular (pipe): bir yazan ve bir okuyan uç arasında tamponlanmış akış.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::any::Any;
use core::sync::atomic::{AtomicBool, Ordering};

use larp_abi::{POLL_HUP, POLL_IN, POLL_OUT, Stat, errno::*};

use super::{FileType, Inode, KResult, alloc_inode_number};
use crate::sync::{IrqMutex, WaitQueue};

const CAPACITY: usize = 64 * 1024;
/// Bu kadar yer varken yazılabilir sayılır: bu boydaki yazma hiç beklemez
const ATOMIC: usize = 4096;

pub struct Pipe {
    ino: u64,
    buf: IrqMutex<VecDeque<u8>>,
    readers_gone: AtomicBool,
    writers_gone: AtomicBool,
    /// Hem okuyanlar hem yazanlar bu kuyrukta bekler.
    wq: WaitQueue,
}

pub struct PipeReader(Arc<Pipe>);
pub struct PipeWriter(Arc<Pipe>);

pub fn new() -> (Arc<PipeReader>, Arc<PipeWriter>) {
    let p = Arc::new(Pipe {
        ino: alloc_inode_number(),
        buf: IrqMutex::new(VecDeque::new()),
        readers_gone: AtomicBool::new(false),
        writers_gone: AtomicBool::new(false),
        wq: WaitQueue::new(),
    });
    (Arc::new(PipeReader(p.clone())), Arc::new(PipeWriter(p)))
}

fn pipe_stat(p: &Pipe) -> Stat {
    Stat {
        kind: FileType::Pipe as u8,
        inode: p.ino,
        size: p.buf.lock().len() as u64,
        mode: 0o600,
        nlink: 1,
        ..Default::default()
    }
}

impl Inode for PipeReader {
    fn stat(&self) -> Stat {
        pipe_stat(&self.0)
    }
    fn read_at(&self, _: u64, out: &mut [u8], nonblock: bool) -> KResult<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let p = &self.0;
        let mut n = 0;
        let ok = p.wq.wait_until(|| {
            let mut b = p.buf.lock();
            if b.is_empty() {
                return p.writers_gone.load(Ordering::Acquire) || nonblock;
            }
            while n < out.len() {
                match b.pop_front() {
                    Some(x) => {
                        out[n] = x;
                        n += 1;
                    }
                    None => break,
                }
            }
            true
        });
        if !ok {
            return Err(EINTR);
        }
        if n == 0 && nonblock && !p.writers_gone.load(Ordering::Acquire) {
            return Err(EAGAIN);
        }
        p.wq.wake_all();
        Ok(n)
    }
    fn poll(&self) -> u16 {
        let p = &self.0;
        let mut r = 0;
        if !p.buf.lock().is_empty() {
            r |= POLL_IN;
        }
        if p.writers_gone.load(Ordering::Acquire) {
            r |= POLL_HUP | POLL_IN;
        }
        r
    }
    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&self.0.wq)
    }
    fn is_seekable(&self) -> bool {
        false
    }
    fn on_close(&self) {
        self.0.readers_gone.store(true, Ordering::Release);
        self.0.wq.wake_all();
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Inode for PipeWriter {
    fn stat(&self) -> Stat {
        pipe_stat(&self.0)
    }
    fn write_at(&self, _: u64, data: &[u8]) -> KResult<usize> {
        let p = &self.0;
        let mut written = 0;
        while written < data.len() {
            let mut broken = false;
            let ok = p.wq.wait_until(|| {
                if p.readers_gone.load(Ordering::Acquire) {
                    broken = true;
                    return true;
                }
                let mut b = p.buf.lock();
                let space = CAPACITY.saturating_sub(b.len());
                if space == 0 {
                    return false;
                }
                let n = space.min(data.len() - written);
                b.extend(&data[written..written + n]);
                written += n;
                true
            });
            if broken {
                if written == 0 {
                    crate::signal::raise(larp_abi::signal::SIGPIPE);
                }
                return if written > 0 { Ok(written) } else { Err(EPIPE) };
            }
            if !ok {
                return if written > 0 { Ok(written) } else { Err(EINTR) };
            }
            p.wq.wake_all();
        }
        Ok(written)
    }
    fn poll(&self) -> u16 {
        let p = &self.0;
        if p.readers_gone.load(Ordering::Acquire) {
            return POLL_HUP;
        }
        if p.buf.lock().len() + ATOMIC <= CAPACITY {
            POLL_OUT
        } else {
            0
        }
    }
    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&self.0.wq)
    }
    fn is_seekable(&self) -> bool {
        false
    }
    fn on_close(&self) {
        self.0.writers_gone.store(true, Ordering::Release);
        self.0.wq.wake_all();
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}
