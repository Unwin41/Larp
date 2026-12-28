//! Seçmeli onay (SACK): alıcının bildirdiği ve göndericinin tuttuğu sıra
//! numarası aralıkları (RFC 2018) ile kayıp hesabı (RFC 6675).
//!
//! Bu modül yalnızca `alloc` kullanır; ana makinede birim testleriyle de
//! derlenir (tools/hosttest).

use alloc::vec::Vec;

use super::tcpwire::{MSS, le, lt};

/// Bir ACK'e sığan blok sayısı (40 baytlık seçenek alanı, 2 NOP ile)
pub const MAX_BLOCKS: usize = 4;
/// Tutulan en çok aralık: kötü niyetli bir uç listeyi şişiremez.
const MAX_RANGES: usize = 256;

/// Sıralı, birbirine değmeyen `[baş, son)` aralıkları
#[derive(Default)]
pub struct Ranges {
    v: Vec<(u32, u32)>,
}

impl Ranges {
    pub const fn new() -> Ranges {
        Ranges { v: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.v.is_empty()
    }

    pub fn clear(&mut self) {
        self.v = Vec::new();
    }

    /// Aralığı ekler (komşularıyla birleşir); yeni giren bayt sayısını döner.
    pub fn insert(&mut self, mut a: u32, mut b: u32) -> usize {
        if !lt(a, b) {
            return 0;
        }
        // Yeni aralık çoğunlukla sondadır: yeri sondan ara.
        let mut to = self.v.len();
        while to > 0 && lt(b, self.v[to - 1].0) {
            to -= 1;
        }
        let mut from = to;
        let mut had = 0;
        while from > 0 && le(a, self.v[from - 1].1) {
            from -= 1;
            let (x, y) = self.v[from];
            had += y.wrapping_sub(x) as usize;
            if lt(x, a) {
                a = x;
            }
            if lt(b, y) {
                b = y;
            }
        }
        if from == to && self.v.len() >= MAX_RANGES {
            return 0;
        }
        self.v.splice(from..to, [(a, b)]);
        b.wrapping_sub(a) as usize - had
    }

    /// `seq`'ten öncesini atar. `seq` bir aralığın başında ya da içindeyse
    /// `true` döner.
    pub fn trim(&mut self, seq: u32) -> bool {
        let n = self.v.iter().take_while(|r| le(r.1, seq)).count();
        self.v.drain(..n);
        self.v.first().is_some_and(|r| le(r.0, seq))
    }

    /// `seq`'i içeren aralık
    fn containing(&self, seq: u32) -> Option<(u32, u32)> {
        self.v.iter().copied().find(|r| le(r.0, seq) && lt(seq, r.1))
    }

    /// Bildirilecek bloklar: önce `recent`'i içeren (en son gelen), ardından
    /// en baştakiler. Baştakiler ilk boşlukları gösterir: göndericinin önce
    /// onaracağı yer orasıdır.
    pub fn blocks(&self, recent: u32) -> Vec<(u32, u32)> {
        let first = self.containing(recent);
        first.into_iter().chain(self.v.iter().copied().filter(|r| Some(*r) != first)).take(MAX_BLOCKS).collect()
    }

    /// `seq`'ten önceki bayt sayısı
    fn before(&self, seq: u32) -> usize {
        self.v.iter().take_while(|r| lt(r.0, seq)).map(|r| if lt(seq, r.1) { seq } else { r.1 }.wrapping_sub(r.0) as usize).sum()
    }
}

/// Göndericinin tuttuğu SACK bilgisi
#[derive(Default)]
pub struct Scoreboard {
    sacked: Ranges,
    /// Kurtarmada yeniden gönderilen en ileri sıra
    high_rxt: u32,
    prr: Prr,
}

/// Kurtarmada gönderimi ulaşan veriyle orantılı tutan sayaçlar (RFC 6937).
/// Kayıplar topluca fark edilince boşalan pencere bir anda doldurulursa
/// darboğazın kuyruğu yeniden taşar.
#[derive(Default)]
struct Prr {
    delivered: usize,
    out: usize,
    flight: usize,
}

impl Scoreboard {
    pub const fn new() -> Scoreboard {
        Scoreboard { sacked: Ranges::new(), high_rxt: 0, prr: Prr { delivered: 0, out: 0, flight: 1 } }
    }

    pub fn clear(&mut self) {
        self.sacked.clear();
    }

    /// Gelen blokları işler, yeni onaylanan baytları döner. Yoldaki verinin
    /// dışını gösteren bloklar (eski, yinelenen ya da uydurma) atılır.
    pub fn update(&mut self, una: u32, max: u32, blocks: &[(u32, u32)]) -> usize {
        blocks.iter().filter(|(a, b)| lt(una, *a) && lt(*a, *b) && le(*b, max)).map(|&(a, b)| self.sacked.insert(a, b)).sum()
    }

    /// Toplu onay `una`'ya ilerledi. Onay bir aralığın önünde ya da içinde
    /// durduysa karşı taraf bekletileni atmıştır: bilgi artık geçersizdir.
    pub fn advance(&mut self, una: u32) {
        if self.sacked.trim(una) {
            self.sacked.clear();
        }
    }

    pub fn begin_recovery(&mut self, una: u32, flight: usize) {
        self.high_rxt = una;
        self.prr = Prr { delivered: 0, out: 0, flight: flight.max(1) };
    }

    /// Kurtarmada bir ACK `delivered` baytın ulaştığını bildirdi: yeni pencere.
    /// `progress`: toplu onay da ilerledi (onarımlar ulaşıyor).
    pub fn window(&mut self, delivered: usize, pipe: usize, ssthresh: usize, progress: bool) -> usize {
        let p = &mut self.prr;
        p.delivered += delivered;
        let send = if pipe > ssthresh {
            (p.delivered as u64 * ssthresh as u64).div_ceil(p.flight as u64) as usize
        } else {
            let owed = p.delivered.max(p.out + delivered) + if progress { MSS } else { 0 };
            owed.min(p.out + ssthresh - pipe)
        };
        pipe + send.saturating_sub(p.out)
    }

    /// Kurtarma sırasında `n` bayt gönderildi.
    pub fn sent(&mut self, n: usize) {
        self.prr.out += n;
    }

    /// `seq`'ten önce seçmeli onaylanmış bayt sayısı
    pub fn sacked_before(&self, seq: u32) -> usize {
        self.sacked.before(seq)
    }

    /// `seq` onaylanmış bir aralıktaysa onun sonu
    pub fn skip(&self, seq: u32) -> Option<u32> {
        self.sacked.containing(seq).map(|r| r.1)
    }

    /// `seq`'ten sonraki ilk onaylanmış aralığın başı
    pub fn next_sacked(&self, seq: u32) -> Option<u32> {
        self.sacked.v.iter().map(|r| r.0).find(|&a| lt(seq, a))
    }

    /// Onaylanmamış boşluklar: (baş, son, kayıp sayılır mı). Bir boşluk,
    /// üstünde en az üç ayrı aralık ya da iki bölümden çok veri onaylandıysa
    /// kayıptır (RFC 6675 IsLost). `end`: gönderilenin sonu.
    fn gaps(&self, una: u32, end: u32) -> impl Iterator<Item = (u32, u32, bool)> {
        let mut above: usize = self.sacked.before(end);
        let n = self.sacked.v.len();
        let mut at = una;
        (0..=n).filter_map(move |i| {
            let (a, b) = self.sacked.v.get(i).copied().unwrap_or((end, end));
            let gap = (at, a, n - i >= 3 || above > 2 * MSS);
            above = above.saturating_sub(b.wrapping_sub(a) as usize);
            at = b;
            lt(gap.0, gap.1).then_some(gap)
        })
    }

    pub fn lost(&self, una: u32, end: u32) -> bool {
        self.gaps(una, end).next().is_some_and(|g| g.0 == una && g.2)
    }

    /// Ağda olduğu sanılan bayt (RFC 6675 pipe)
    pub fn pipe(&self, una: u32, end: u32) -> usize {
        let mut sum = 0;
        for (a, b, lost) in self.gaps(una, end) {
            if !lost {
                sum += b.wrapping_sub(a) as usize;
            }
            if lt(a, self.high_rxt) {
                let r = if lt(self.high_rxt, b) { self.high_rxt } else { b };
                sum += r.wrapping_sub(a) as usize;
            }
        }
        sum
    }

    /// Yeniden gönderilecek sıradaki parça (en çok `mss` bayt): önce kayıp
    /// sayılanlar; `any` ise en üst onayın altındaki öbür boşluklar da.
    pub fn next_hole(&self, una: u32, end: u32, mss: usize, any: bool) -> Option<(u32, usize)> {
        let top = self.sacked.v.last()?.0;
        for (a, b, lost) in self.gaps(una, end) {
            let from = if lt(a, self.high_rxt) { self.high_rxt } else { a };
            if lt(from, b) && lt(from, top) && (lost || any) {
                return Some((from, mss.min(b.wrapping_sub(from) as usize)));
            }
        }
        None
    }

    pub fn retransmitted(&mut self, end: u32) {
        if lt(self.high_rxt, end) {
            self.high_rxt = end;
        }
    }
}
