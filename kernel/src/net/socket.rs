//! Soketler: kullanıcı programlarının ağ erişimi.
//!
//! Bir soket, dosya tanımlayıcısı olarak görünür; `read`/`write`/`poll`
//! normal dosyalardaki gibi çalışır. Sistem çağrıları:
//! - `socket(tür)` → fd  (SOCK_UDP, SOCK_TCP, SOCK_ICMP)
//! - `connect(fd, *SockAddr, süre_ms|0)`: TCP bağlantısı kurar; UDP'de varsayılan hedef
//! - `bind(fd, *SockAddr)`: yerel port
//! - `listen(fd, kuyruk)`, `accept(fd, *SockAddr|0)` → yeni fd
//! - `sendto(fd, buf, len, *SockAddr|0)`, `recvfrom(fd, buf, len, *SockAddr|0, zaman_aşımı_ms)`
//! - `shutdown(fd)`: TCP gönderme yönünü kapatır (FIN)
//! - `netinfo(sıra, *NetInfo)`, `resolve(ad, uzunluk, *[Addr], en_çok, seçenek)` → sayı

use alloc::sync::Arc;
use alloc::string::String;
use core::any::Any;

use larp_abi::net::{NetInfo, RESOLVE_ALL, SOCK_ICMP, SOCK_TCP, SOCK_UDP, SockAddr};
use larp_abi::syscall as nr;
use larp_abi::{Stat, errno::*};

use super::icmp::IcmpSock;
use super::tcp::{self, TcpSocket};
use super::udp::UdpSock;
use crate::fs::{self, File, Inode, KResult};
use crate::proc::{self, Process};
use crate::sync::{IrqMutex, WaitQueue};

enum Inner {
    /// Henüz bağlanmamış TCP soketi (bağlanacağı yerel port)
    NewTcp(u16),
    Tcp(Arc<TcpSocket>),
    Udp(Arc<UdpSock>),
    Icmp(Arc<IcmpSock>),
}

pub struct SocketFile {
    ino: u64,
    wq: Arc<WaitQueue>,
    inner: IrqMutex<Inner>,
}

impl SocketFile {
    fn new(inner: Inner, wq: Arc<WaitQueue>) -> Arc<SocketFile> {
        Arc::new(SocketFile { ino: fs::alloc_inode_number(), wq, inner: IrqMutex::new(inner) })
    }

    fn tcp(&self) -> Option<Arc<TcpSocket>> {
        match &*self.inner.lock() {
            Inner::Tcp(t) => Some(t.clone()),
            _ => None,
        }
    }
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        if let Inner::Tcp(t) = &*self.inner.lock() {
            t.close();
        }
    }
}

impl Inode for SocketFile {
    fn stat(&self) -> Stat {
        fs::devfs::char_stat(self.ino)
    }

    fn read_at(&self, _: u64, buf: &mut [u8], nonblock: bool) -> KResult<usize> {
        let inner = match &*self.inner.lock() {
            Inner::Tcp(t) => Ok(Err(t.clone())),
            Inner::Udp(u) => Ok(Ok(u.clone())),
            _ => Err(ENOTCONN),
        }?;
        match inner {
            Err(t) => t.recv(buf, nonblock),
            Ok(u) => {
                let (_, _, d) = u.recv(nonblock, None)?;
                let n = d.len().min(buf.len());
                buf[..n].copy_from_slice(&d[..n]);
                Ok(n)
            }
        }
    }

    fn write_at(&self, _: u64, buf: &[u8]) -> KResult<usize> {
        let inner = match &*self.inner.lock() {
            Inner::Tcp(t) => Ok(Err(t.clone())),
            Inner::Udp(u) => Ok(Ok(u.clone())),
            _ => Err(ENOTCONN),
        }?;
        match inner {
            Err(t) => t.send(buf, false),
            Ok(u) => {
                let (ip, port) = (*u.remote.lock()).ok_or(ENOTCONN)?;
                u.send_to(ip, port, buf)
            }
        }
    }

    fn poll(&self) -> u16 {
        match &*self.inner.lock() {
            Inner::Tcp(t) => t.poll(),
            Inner::Udp(u) => larp_abi::POLL_OUT | if u.queue.lock().is_empty() { 0 } else { larp_abi::POLL_IN },
            Inner::Icmp(i) => larp_abi::POLL_OUT | if i.queue.lock().is_empty() { 0 } else { larp_abi::POLL_IN },
            Inner::NewTcp(_) => 0,
        }
    }

    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&self.wq)
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn sock_of(p: &Arc<Process>, fd: usize) -> KResult<(Arc<File>, ())> {
    let f = p.get_fd(fd)?;
    if f.inode.as_any().downcast_ref::<SocketFile>().is_none() {
        return Err(ENOTTY);
    }
    Ok((f, ()))
}

fn with_sock<R>(p: &Arc<Process>, fd: usize, op: impl FnOnce(&SocketFile) -> KResult<R>) -> KResult<R> {
    let (f, _) = sock_of(p, fd)?;
    let s = f.inode.as_any().downcast_ref::<SocketFile>().unwrap();
    op(s)
}

fn read_addr(ptr: usize) -> KResult<SockAddr> {
    if ptr == 0 {
        return Err(EFAULT);
    }
    proc::read_user(ptr as u64)
}

fn new_fd(p: &Arc<Process>, s: Arc<SocketFile>, name: &str) -> KResult<usize> {
    let rw = larp_abi::open::READ | larp_abi::open::WRITE;
    p.alloc_fd(File::new(s, String::from(name), rw))
}

pub fn syscall(p: &Arc<Process>, n: usize, a: [usize; 6]) -> KResult<usize> {
    match n {
        nr::SOCKET => {
            let wq = Arc::new(WaitQueue::new());
            let inner = match a[0] {
                SOCK_TCP => Inner::NewTcp(0),
                SOCK_UDP => Inner::Udp(UdpSock::bind(0, wq.clone())?),
                SOCK_ICMP => Inner::Icmp(IcmpSock::new(wq.clone())),
                _ => return Err(EINVAL),
            };
            new_fd(p, SocketFile::new(inner, wq), "socket:")
        }
        nr::BIND => {
            let addr = read_addr(a[1])?;
            with_sock(p, a[0], |s| match &mut *s.inner.lock() {
                Inner::NewTcp(port) => {
                    *port = addr.port;
                    Ok(0)
                }
                Inner::Udp(u) => u.rebind(addr.port).map(|_| 0),
                _ => Err(EINVAL),
            })
        }
        nr::CONNECT => {
            let addr = read_addr(a[1])?;
            with_sock(p, a[0], |s| {
                let is_new = matches!(&*s.inner.lock(), Inner::NewTcp(_));
                if is_new {
                    let t = tcp::connect(addr.ip, addr.port, s.wq.clone(), (a[2] != 0).then_some(a[2] as u64))?;
                    *s.inner.lock() = Inner::Tcp(t);
                    return Ok(0);
                }
                match &*s.inner.lock() {
                    Inner::Udp(u) => {
                        *u.remote.lock() = Some((addr.ip, addr.port));
                        Ok(0)
                    }
                    Inner::Tcp(_) => Err(EINVAL),
                    _ => Err(EINVAL),
                }
            })
        }
        nr::LISTEN => with_sock(p, a[0], |s| {
            let port = match &*s.inner.lock() {
                Inner::NewTcp(port) => *port,
                _ => return Err(EINVAL),
            };
            let l = tcp::listen(port, a[1].max(1), s.wq.clone())?;
            *s.inner.lock() = Inner::Tcp(l);
            Ok(0)
        }),
        nr::ACCEPT => {
            let (f, _) = sock_of(p, a[0])?;
            let s = f.inode.as_any().downcast_ref::<SocketFile>().unwrap();
            let l = s.tcp().ok_or(EINVAL)?;
            let nonblock = f.flags & larp_abi::open::NONBLOCK != 0;
            let c = l.accept(nonblock)?;
            if a[1] != 0 {
                let (_, (ip, port)) = c.endpoints();
                proc::write_user(a[1] as u64, &SockAddr { ip, port, _pad: 0 })?;
            }
            let wq = c.wq.clone();
            new_fd(p, SocketFile::new(Inner::Tcp(c), wq), "socket:")
        }
        nr::SENDTO => {
            let data = proc::user_bytes(a[1] as u64, a[2].min(1 << 20))?;
            with_sock(p, a[0], |s| {
                let inner = match &*s.inner.lock() {
                    Inner::Tcp(t) => Inner::Tcp(t.clone()),
                    Inner::Udp(u) => Inner::Udp(u.clone()),
                    Inner::Icmp(i) => Inner::Icmp(i.clone()),
                    Inner::NewTcp(_) => return Err(ENOTCONN),
                };
                match inner {
                    // TCP'de adres yoktur; dördüncü değer 1 ise beklemeden gönderilir
                    Inner::Tcp(t) => t.send(&data, a[3] == 1),
                    Inner::Udp(u) => {
                        let (ip, port) = if a[3] != 0 {
                            let ad = read_addr(a[3])?;
                            (ad.ip, ad.port)
                        } else {
                            (*u.remote.lock()).ok_or(ENOTCONN)?
                        };
                        u.send_to(ip, port, &data)
                    }
                    Inner::Icmp(i) => i.send(read_addr(a[3])?.ip, &data),
                    Inner::NewTcp(_) => Err(ENOTCONN),
                }
            })
        }
        nr::RECVFROM => {
            let timeout = if a[4] == usize::MAX { None } else { Some(a[4] as u64) };
            let (f, _) = sock_of(p, a[0])?;
            let nonblock = f.flags & larp_abi::open::NONBLOCK != 0 || a[4] == 0;
            let s = f.inode.as_any().downcast_ref::<SocketFile>().unwrap();
            let inner = match &*s.inner.lock() {
                Inner::Tcp(t) => Inner::Tcp(t.clone()),
                Inner::Udp(u) => Inner::Udp(u.clone()),
                Inner::Icmp(i) => Inner::Icmp(i.clone()),
                Inner::NewTcp(_) => return Err(ENOTCONN),
            };
            let (src, data) = match inner {
                Inner::Tcp(t) => {
                    let mut buf = alloc::vec![0u8; a[2].min(65536)];
                    let n = t.recv(&mut buf, nonblock)?;
                    buf.truncate(n);
                    let (_, r) = t.endpoints();
                    (r, buf)
                }
                Inner::Udp(u) => {
                    let (ip, port, d) = u.recv(nonblock, timeout)?;
                    ((ip, port), d)
                }
                Inner::Icmp(i) => {
                    let mut got = None;
                    let mut cond = || {
                        got = i.queue.lock().pop_front();
                        got.is_some() || nonblock
                    };
                    let ok = match timeout {
                        Some(t) => i.wq.wait_until_timeout(&mut cond, t.saturating_mul(1_000_000)),
                        None => i.wq.wait_until(&mut cond),
                    };
                    let interrupted = !ok && crate::task::current().interrupted();
                    let (ip, d) = got.ok_or(if nonblock {
                        EAGAIN
                    } else if interrupted {
                        EINTR
                    } else {
                        ETIMEDOUT
                    })?;
                    ((ip, 0), d)
                }
                Inner::NewTcp(_) => return Err(ENOTCONN),
            };
            let n = data.len().min(a[2]);
            proc::copy_to_user(a[1] as u64, &data[..n])?;
            if a[3] != 0 {
                proc::write_user(a[3] as u64, &SockAddr { ip: src.0, port: src.1, _pad: 0 })?;
            }
            Ok(n)
        }
        nr::SHUTDOWN => with_sock(p, a[0], |s| {
            let t = s.tcp().ok_or(ENOTCONN)?;
            t.close();
            Ok(0)
        }),
        nr::NETINFO => {
            let list = super::interfaces();
            let iface = list.get(a[0]).ok_or(ENODEV)?;
            let c = iface.config();
            use core::sync::atomic::Ordering::Relaxed;
            let mut info = NetInfo {
                up: iface.dev.link_up() as u8,
                _pad: [0],
                mac: iface.mac(),
                ip: c.ip,
                netmask: c.mask,
                gateway: c.gateway,
                dns: c.dns,
                addr6: Default::default(),
                gateway6: Default::default(),
                dns6: Default::default(),
                rx_packets: iface.rx_packets.load(Relaxed),
                tx_packets: iface.tx_packets.load(Relaxed),
                rx_bytes: iface.rx_bytes.load(Relaxed),
                tx_bytes: iface.tx_bytes.load(Relaxed),
            };
            super::ip6::fill_info(iface, &mut info);
            proc::write_user(a[1] as u64, &info).map(|_| 0)
        }
        nr::RESOLVE => {
            let name = proc::user_string(a[0] as u64, a[1])?;
            let found = super::dns::resolve(&name, a[4] & RESOLVE_ALL != 0)?;
            let n = found.len().min(a[3]);
            for (i, ip) in found[..n].iter().enumerate() {
                proc::write_user((a[2] + i * size_of::<super::Addr>()) as u64, ip)?;
            }
            Ok(n)
        }
        _ => Err(ENOSYS),
    }
}
