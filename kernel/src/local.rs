//! Yerel akış soketleri (Unix soketlerine benzer).
//!
//! Bir süreç `LOCAL_LISTEN` ile sistem genelinde bir ada (ör. `masa`) bağlı
//! dinleyici açar; diğerleri `LOCAL_CONNECT` ile bağlanır, dinleyen
//! `LOCAL_ACCEPT` ile kabul eder. Bağlı iki uç arasında iki yönlü, sıralı bir
//! bayt akışı vardır. Uçlar arasında açık dosyalar da gönderilebilir
//! (`LOCAL_SENDFD` / `LOCAL_RECVFD`): örneğin bir pencerenin paylaşılan
//! bellek dosyası. Ad, dinleyicinin son tanımlayıcısı kapanınca boşalır.
//!
//! Masaüstü sunucusu (`masa`) ile uygulamalar arasındaki pencere protokolü
//! bunun üzerinde çalışır.

use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use core::any::Any;
use core::sync::atomic::{AtomicBool, Ordering};

use larp_abi::{POLL_HUP, POLL_IN, POLL_OUT, Stat, errno::*};

use crate::fs::{self, File, Inode, KResult};
use crate::proc::Process;
use crate::sync::{IrqMutex, WaitQueue};

/// Bir yöndeki tampon sınırı
const CAPACITY: usize = 256 * 1024;
/// Bir yönde bekleyebilecek en çok tanımlayıcı
const MAX_FDS: usize = 64;
/// Kabul edilmeyi bekleyen en çok bağlantı
const BACKLOG: usize = 64;
const MAX_NAME: usize = 64;

/// İki uç arasındaki bağlantı. `buf[i]`: `i` ucunun okuyacağı veri.
struct Conn {
    buf: [IrqMutex<VecDeque<u8>>; 2],
    fds: [IrqMutex<VecDeque<Arc<File>>>; 2],
    closed: [AtomicBool; 2],
    pid: [u64; 2],
    wq: WaitQueue,
}

pub struct End {
    conn: Arc<Conn>,
    side: usize,
    ino: u64,
}

impl End {
    fn peer_closed(&self) -> bool {
        self.conn.closed[1 - self.side].load(Ordering::Acquire)
    }
}

impl Inode for End {
    fn stat(&self) -> Stat {
        fs::devfs::char_stat(self.ino)
    }

    fn read_at(&self, _: u64, out: &mut [u8], nonblock: bool) -> KResult<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let c = &self.conn;
        let mut n = 0;
        let ok = c.wq.wait_until(|| {
            let mut b = c.buf[self.side].lock();
            if b.is_empty() {
                return self.peer_closed() || nonblock;
            }
            let (a, bb) = b.as_slices();
            let take_a = a.len().min(out.len());
            out[..take_a].copy_from_slice(&a[..take_a]);
            let take_b = bb.len().min(out.len() - take_a);
            out[take_a..take_a + take_b].copy_from_slice(&bb[..take_b]);
            n = take_a + take_b;
            b.drain(..n);
            true
        });
        if !ok {
            return Err(EINTR);
        }
        if n == 0 && nonblock && !self.peer_closed() {
            return Err(EAGAIN);
        }
        c.wq.wake_all();
        Ok(n)
    }

    fn write_at(&self, _: u64, data: &[u8]) -> KResult<usize> {
        let c = &self.conn;
        let mut written = 0;
        while written < data.len() {
            let mut broken = false;
            let ok = c.wq.wait_until(|| {
                if self.peer_closed() {
                    broken = true;
                    return true;
                }
                let mut b = c.buf[1 - self.side].lock();
                let space = CAPACITY.saturating_sub(b.len());
                if space == 0 {
                    return false;
                }
                let n = space.min(data.len() - written);
                b.extend(&data[written..written + n]);
                written += n;
                true
            });
            c.wq.wake_all();
            if broken {
                if written == 0 {
                    crate::signal::raise(larp_abi::signal::SIGPIPE);
                    return Err(EPIPE);
                }
                return Ok(written);
            }
            if !ok {
                return if written > 0 { Ok(written) } else { Err(EINTR) };
            }
        }
        Ok(written)
    }

    fn poll(&self) -> u16 {
        let c = &self.conn;
        let mut r = 0;
        if !c.buf[self.side].lock().is_empty() || !c.fds[self.side].lock().is_empty() {
            r |= POLL_IN;
        }
        if self.peer_closed() {
            r |= POLL_HUP | POLL_IN;
        } else if c.buf[1 - self.side].lock().len() < CAPACITY {
            r |= POLL_OUT;
        }
        r
    }

    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&self.conn.wq)
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn on_close(&self) {
        self.conn.closed[self.side].store(true, Ordering::Release);
        // Karşı tarafa gönderilmiş ama alınmamış tanımlayıcılar artık
        // kimsenin değil; bizim kuyruğumuzdakiler de bırakılır (döngüsel
        // başvuruları kırar).
        self.conn.fds[self.side].lock().clear();
        self.conn.wq.wake_all();
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

pub struct Listener {
    name: String,
    ino: u64,
    backlog: IrqMutex<VecDeque<Arc<End>>>,
    closed: AtomicBool,
    wq: WaitQueue,
}

impl Inode for Listener {
    fn stat(&self) -> Stat {
        fs::devfs::char_stat(self.ino)
    }

    fn poll(&self) -> u16 {
        if self.backlog.lock().is_empty() { 0 } else { POLL_IN }
    }

    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&self.wq)
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn on_close(&self) {
        self.closed.store(true, Ordering::Release);
        let mut names = NAMES.lock();
        if let Some(w) = names.get(&self.name) {
            if core::ptr::eq(w.as_ptr(), self) {
                names.remove(&self.name);
            }
        }
        drop(names);
        // Kabul edilmemiş bağlantılar kapanır: bağlananlar HUP görür.
        let pending: VecDeque<Arc<End>> = core::mem::take(&mut *self.backlog.lock());
        for e in pending {
            e.on_close();
        }
        self.wq.wake_all();
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

static NAMES: IrqMutex<BTreeMap<String, Weak<Listener>>> = IrqMutex::new(BTreeMap::new());

fn check_name(name: &str) -> KResult<()> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(ENAMETOOLONG);
    }
    if name.bytes().any(|b| b == b'/' || b < 0x20) {
        return Err(EINVAL);
    }
    Ok(())
}

fn rw() -> usize {
    larp_abi::open::READ | larp_abi::open::WRITE
}

pub fn listen(p: &Arc<Process>, name: &str) -> KResult<usize> {
    check_name(name)?;
    let l = Arc::new(Listener {
        name: String::from(name),
        ino: fs::alloc_inode_number(),
        backlog: IrqMutex::new(VecDeque::new()),
        closed: AtomicBool::new(false),
        wq: WaitQueue::new(),
    });
    {
        let mut names = NAMES.lock();
        if let Some(old) = names.get(name).and_then(Weak::upgrade) {
            if !old.closed.load(Ordering::Acquire) {
                return Err(EADDRINUSE);
            }
        }
        names.insert(String::from(name), Arc::downgrade(&l));
    }
    p.alloc_fd(File::new(l, alloc::format!("yerel:{name}"), rw()))
}

pub fn connect(p: &Arc<Process>, name: &str) -> KResult<usize> {
    check_name(name)?;
    let l = NAMES.lock().get(name).and_then(Weak::upgrade).ok_or(ECONNREFUSED)?;
    if l.closed.load(Ordering::Acquire) {
        return Err(ECONNREFUSED);
    }
    let conn = Arc::new(Conn {
        buf: [IrqMutex::new(VecDeque::new()), IrqMutex::new(VecDeque::new())],
        fds: [IrqMutex::new(VecDeque::new()), IrqMutex::new(VecDeque::new())],
        closed: [AtomicBool::new(false), AtomicBool::new(false)],
        // Kabul edenin kimliği kabul sırasında bilinmez; dinleyicinin
        // sahibi olarak 0 bırakılır, `peer` bağlanan için anlamlıdır.
        pid: [p.pid, 0],
        wq: WaitQueue::new(),
    });
    let mine = Arc::new(End { conn: conn.clone(), side: 0, ino: fs::alloc_inode_number() });
    let theirs = Arc::new(End { conn, side: 1, ino: fs::alloc_inode_number() });
    {
        let mut b = l.backlog.lock();
        if b.len() >= BACKLOG {
            return Err(ECONNREFUSED);
        }
        b.push_back(theirs);
    }
    l.wq.wake_all();
    p.alloc_fd(File::new(mine, alloc::format!("yerel:{name}"), rw()))
}

pub fn accept(p: &Arc<Process>, fd: usize, nonblock: bool) -> KResult<usize> {
    let f = p.get_fd(fd)?;
    let l = f.inode.as_any().downcast_ref::<Listener>().ok_or(ENOTSOCK)?;
    let mut got = None;
    let ok = l.wq.wait_until(|| {
        got = l.backlog.lock().pop_front();
        got.is_some() || nonblock || l.closed.load(Ordering::Acquire)
    });
    if !ok {
        return Err(EINTR);
    }
    let e = got.ok_or(EAGAIN)?;
    let path = alloc::format!("yerel:{}", l.name);
    p.alloc_fd(File::new(e, path, rw()))
}

fn end_of(p: &Arc<Process>, fd: usize) -> KResult<Arc<File>> {
    let f = p.get_fd(fd)?;
    if f.inode.as_any().downcast_ref::<End>().is_none() {
        return Err(ENOTSOCK);
    }
    Ok(f)
}

/// `fd`'yi karşı uca gönderir (aynı açık dosya, `dup` gibi paylaşılır).
pub fn send_fd(p: &Arc<Process>, sock: usize, fd: usize) -> KResult<usize> {
    let s = end_of(p, sock)?;
    let e = s.inode.as_any().downcast_ref::<End>().unwrap();
    let file = p.get_fd(fd)?;
    if e.peer_closed() {
        return Err(EPIPE);
    }
    {
        let mut q = e.conn.fds[1 - e.side].lock();
        if q.len() >= MAX_FDS {
            return Err(EAGAIN);
        }
        q.push_back(file);
    }
    e.conn.wq.wake_all();
    Ok(0)
}

/// Gönderilmiş bir tanımlayıcıyı alır; yoksa `EAGAIN`.
pub fn recv_fd(p: &Arc<Process>, sock: usize) -> KResult<usize> {
    let s = end_of(p, sock)?;
    let e = s.inode.as_any().downcast_ref::<End>().unwrap();
    let file = e.conn.fds[e.side].lock().pop_front().ok_or(EAGAIN)?;
    p.alloc_fd(file)
}

/// Bağlanan sürecin kimliği (yalnızca kabul edilen uçta anlamlı; diğerinde 0).
pub fn peer_pid(p: &Arc<Process>, sock: usize) -> KResult<usize> {
    let s = end_of(p, sock)?;
    let e = s.inode.as_any().downcast_ref::<End>().unwrap();
    Ok(e.conn.pid[1 - e.side] as usize)
}
