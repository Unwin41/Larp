//! ICMP: yankı isteklerine yanıt verir; yankı yanıtlarını ICMP soketlerine
//! (ping) iletir.

use alloc::collections::VecDeque;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};

use larp_abi::errno::*;

use super::{Ip, checksum, ip};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

pub struct IcmpSock {
    pub id: u16,
    pub queue: IrqMutex<VecDeque<(Ip, Vec<u8>)>>,
    pub wq: Arc<WaitQueue>,
}

static SOCKS: IrqMutex<Vec<Weak<IcmpSock>>> = IrqMutex::new(Vec::new());
static NEXT_ID: AtomicU16 = AtomicU16::new(0x4c00);

impl IcmpSock {
    pub fn new(wq: Arc<WaitQueue>) -> Arc<IcmpSock> {
        let s = Arc::new(IcmpSock {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            queue: IrqMutex::new(VecDeque::new()),
            wq,
        });
        let mut l = SOCKS.lock();
        l.retain(|w| w.strong_count() > 0);
        l.push(Arc::downgrade(&s));
        s
    }

    /// Kullanıcının hazırladığı ICMP iletisini gönderir: kimlik alanı bu
    /// soketinkiyle değiştirilir, sağlama toplamı hesaplanır.
    pub fn send(&self, dst: Ip, msg: &[u8]) -> KResult<usize> {
        if msg.len() < 8 || msg.len() > 1472 {
            return Err(EINVAL);
        }
        let mut m = msg.to_vec();
        m[4..6].copy_from_slice(&self.id.to_be_bytes());
        m[2..4].fill(0);
        let c = checksum(&m);
        m[2..4].copy_from_slice(&c.to_be_bytes());
        ip::send(dst, ip::ICMP, &m)?;
        Ok(msg.len())
    }
}

pub fn handle(src: Ip, _dst: Ip, p: &[u8]) {
    if p.len() < 8 || checksum(p) != 0 {
        return;
    }
    match p[0] {
        // Yankı isteği → yanıt
        8 => {
            let mut r = p.to_vec();
            r[0] = 0;
            r[2..4].fill(0);
            let c = checksum(&r);
            r[2..4].copy_from_slice(&c.to_be_bytes());
            let _ = ip::send(src, ip::ICMP, &r);
        }
        // Yankı yanıtı → bekleyen sokete
        0 => {
            let id = u16::from_be_bytes([p[4], p[5]]);
            let sock = SOCKS.lock().iter().filter_map(|w| w.upgrade()).find(|s| s.id == id);
            if let Some(s) = sock {
                let mut q = s.queue.lock();
                if q.len() < 64 {
                    q.push_back((src, p.to_vec()));
                }
                drop(q);
                s.wq.wake_all();
            }
        }
        _ => {}
    }
}
