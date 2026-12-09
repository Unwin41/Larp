//! Futex: kullanıcı alanı kilitleri için "değer hâlâ X ise uyu" / "uyandır".
//!
//! Her (süreç, adres) çifti için bir bekleme kaydı tutulur. Kayıp uyandırma
//! olmaması için bekleyen önce kaydın uyandırma sayacını okur, sonra
//! kullanıcı değerini denetler; uyandıran sayacı artırır. Değer denetimden
//! sonra değişip uyandırma gelmişse sayaç farklı olacağından uyunmaz.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use larp_abi::errno::{EAGAIN, EINTR, EINVAL, ETIMEDOUT};

use crate::fs::KResult;
use crate::proc::{self, Process};
use crate::sync::{IrqMutex, WaitQueue};

struct Entry {
    seq: AtomicU64,
    waiters: AtomicUsize,
    wq: WaitQueue,
}

static TABLE: IrqMutex<BTreeMap<(u64, u64), Arc<Entry>>> = IrqMutex::new(BTreeMap::new());

pub fn wait(p: &Process, addr: u64, expected: u32, timeout_ms: u64) -> KResult<usize> {
    if addr % 4 != 0 {
        return Err(EINVAL);
    }
    proc::validate_user(p, addr, 4, false)?;
    let key = (p.pid, addr);
    let e = {
        let mut t = TABLE.lock();
        let e = t
            .entry(key)
            .or_insert_with(|| Arc::new(Entry { seq: AtomicU64::new(0), waiters: AtomicUsize::new(0), wq: WaitQueue::new() }))
            .clone();
        e.waiters.fetch_add(1, Ordering::AcqRel);
        e
    };
    let seq = e.seq.load(Ordering::Acquire);
    let r = match proc::read_user::<u32>(addr) {
        Err(err) => Err(err),
        Ok(v) if v != expected => Err(EAGAIN),
        Ok(_) => {
            let cond = || e.seq.load(Ordering::Acquire) != seq;
            let ok = if timeout_ms == 0 {
                e.wq.wait_until(cond)
            } else {
                e.wq.wait_until_timeout(cond, timeout_ms.saturating_mul(1_000_000))
            };
            if ok {
                Ok(0)
            } else if crate::task::current().killed.load(Ordering::Relaxed) {
                Err(EINTR)
            } else {
                Err(ETIMEDOUT)
            }
        }
    };
    let mut t = TABLE.lock();
    if e.waiters.fetch_sub(1, Ordering::AcqRel) == 1 && t.get(&key).is_some_and(|x| Arc::ptr_eq(x, &e)) {
        t.remove(&key);
    }
    r
}

/// Adreste bekleyenleri uyandırır (hepsi uyanıp yeniden dener); bekleyen sayısını döner.
pub fn wake(pid: u64, addr: u64, _max: usize) -> usize {
    let e = TABLE.lock().get(&(pid, addr)).cloned();
    match e {
        Some(e) => {
            e.seq.fetch_add(1, Ordering::AcqRel);
            e.wq.wake_all();
            e.waiters.load(Ordering::Relaxed)
        }
        None => 0,
    }
}
