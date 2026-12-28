//! kernel::net'in TCP'si ana makinede: tcp.rs olduğu gibi derlenir, altındaki
//! IP katmanı ile zaman benzetimlidir (`sim`).

pub use larp_abi::net::Addr;

#[path = "../../../kernel/src/net/checksum.rs"]
mod checksum;
pub use checksum::transport_checksum;

#[path = "../../../kernel/src/net/cubic.rs"]
pub mod cubic;
#[path = "../../../kernel/src/net/tcpwire.rs"]
pub mod tcpwire;
#[path = "../../../kernel/src/net/tcpbuf.rs"]
pub mod tcpbuf;
#[path = "../../../kernel/src/net/tcpsack.rs"]
pub mod tcpsack;
#[path = "../../../kernel/src/net/tcp.rs"]
pub mod tcp;

/// tcp.rs'in kullandığı IP katmanı: paketler benzetim hattına konur.
pub mod ip {
    pub const TCP: u8 = 6;
}

pub fn send(_src: Addr, dst: Addr, _proto: u8, payload: &[u8]) -> crate::fs::KResult<()> {
    sim::transmit(dst, payload);
    Ok(())
}

pub fn source_for(dst: Addr) -> Option<Addr> {
    Some(sim::other(dst))
}

pub fn max_segment(_dst: Addr) -> usize {
    tcpwire::MSS
}

/// İki makine arasındaki hattın olay tabanlı benzetimi. Zaman gerçek saatten
/// bağımsız ilerler; aynı ayarlarla sonuç hep aynıdır.
pub mod sim {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, MutexGuard};

    use super::{Addr, tcp};

    pub const A: Addr = Addr::v4([10, 0, 0, 1]);
    pub const B: Addr = Addr::v4([10, 0, 0, 2]);

    pub fn other(ip: Addr) -> Addr {
        if ip == A { B } else { A }
    }

    /// Hattın iki yönü için aynı olan özellikleri
    #[derive(Clone, Copy)]
    pub struct Link {
        /// Tek yön gecikme (µs)
        pub delay_us: u64,
        /// Hız (bayt/sn) ve darboğaz kuyruğu (paket); kuyruk dolunca paket düşer
        pub rate: u64,
        pub queue: u64,
        /// Milyonda kaç paketin kaybolacağı ve sırasının bozulacağı
        pub loss_ppm: u64,
        pub reorder_ppm: u64,
    }

    impl Default for Link {
        fn default() -> Link {
            Link { delay_us: 1000, rate: 125_000_000, queue: 1000, loss_ppm: 0, reorder_ppm: 0 }
        }
    }

    type Hook = Box<dyn FnMut(Addr, &mut Vec<u8>) -> bool + Send>;

    #[derive(Default)]
    struct Net {
        now_us: u64,
        link: Link,
        /// (varış anı, sıra) → paket
        events: BTreeMap<(u64, u64), (Addr, Vec<u8>)>,
        seq: u64,
        /// Yön başına hattın boşalacağı an
        busy: [u64; 2],
        next_tick: u64,
        rng: u64,
        hook: Option<Hook>,
        dropped: u64,
    }

    static NET: Mutex<Option<Net>> = Mutex::new(None);
    static ONE: Mutex<()> = Mutex::new(());

    fn net<R>(f: impl FnOnce(&mut Net) -> R) -> R {
        let mut g = NET.lock().unwrap_or_else(|e| e.into_inner());
        f(g.get_or_insert_with(Net::default))
    }

    /// Yeni bir hat kurar. Çekirdek durumu ortak olduğundan testler sıraya girer:
    /// dönen bekçi test boyunca tutulmalı.
    pub fn start(link: Link) -> MutexGuard<'static, ()> {
        let g = ONE.lock().unwrap_or_else(|e| e.into_inner());
        net(|n| {
            let now = n.now_us;
            *n = Net { now_us: now, next_tick: now, link, rng: 0x9E37_79B9_7F4A_7C15, ..Net::default() };
        });
        g
    }

    /// Gönderilen her bölümü görür (hedef, bölüm) ve değiştirebilir; `false`
    /// dönerse bölüm kaybolur.
    pub fn set_hook(h: impl FnMut(Addr, &mut Vec<u8>) -> bool + Send + 'static) {
        net(|n| n.hook = Some(Box::new(h)));
    }

    pub fn now_us() -> u64 {
        net(|n| n.now_us)
    }

    /// Hatta (kayıp ya da dolu kuyruk yüzünden) düşen paket sayısı
    pub fn dropped() -> u64 {
        net(|n| n.dropped)
    }

    pub fn random() -> u64 {
        net(|n| n.random())
    }

    impl Net {
        fn random(&mut self) -> u64 {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            self.rng
        }
    }

    pub fn transmit(dst: Addr, seg: &[u8]) {
        let mut seg = seg.to_vec();
        let hook = net(|n| n.hook.take());
        if let Some(mut h) = hook {
            let pass = h(dst, &mut seg);
            net(|n| n.hook = Some(h));
            if !pass {
                return;
            }
        }
        net(|n| {
            let l = n.link;
            let dir = (dst == A) as usize;
            let bytes = seg.len() as u64 + 38; // IP + Ethernet + aralık
            let per = (bytes * 1_000_000 / l.rate).max(1);
            let start = n.busy[dir].max(n.now_us);
            if n.random() % 1_000_000 < l.loss_ppm || (start - n.now_us) / (1538 * 1_000_000 / l.rate).max(1) >= l.queue {
                n.dropped += 1;
                return;
            }
            n.busy[dir] = start + per;
            let mut at = start + per + l.delay_us;
            if n.random() % 1_000_000 < l.reorder_ppm {
                at += 5 * per + 200;
            }
            n.seq += 1;
            let key = (at, n.seq);
            n.events.insert(key, (dst, seg));
        });
    }

    /// Sıradaki olaya ilerler: bir paketin varışı ya da 20 ms'lik zamanlayıcı.
    pub fn step() {
        let pkt = net(|n| match n.events.first_key_value() {
            Some((&(at, _), _)) if at <= n.next_tick => {
                n.now_us = n.now_us.max(at);
                n.events.pop_first().map(|(_, p)| p)
            }
            _ => {
                n.now_us = n.next_tick;
                n.next_tick += 20_000;
                None
            }
        });
        match pkt {
            Some((dst, seg)) => tcp::handle(other(dst), dst, &seg),
            None => tcp::tick(now_us() / 1000),
        }
    }

    /// `ms` boyunca ilerler.
    pub fn run_ms(ms: u64) {
        let end = now_us() + ms * 1000;
        while now_us() < end {
            step();
        }
    }
}
