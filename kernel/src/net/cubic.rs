//! CUBIC tıkanıklık denetimi (RFC 9438): kayıptan sonra pencere, kaybın
//! yaşandığı boya zamanın küpüyle yaklaşır. Büyüme gidiş-dönüş süresine bağlı
//! olmadığından uzak sunuculara giden hızlı hatlar da çabuk dolar.
//!
//! Hesaplar bayt ve milisaniyeyle, tam sayılarla yapılır; ana makinede birim
//! testleriyle de derlenir (tools/hosttest).

use super::tcpwire::MSS;

#[derive(Default)]
pub struct Cubic {
    /// Son kayıptaki pencere
    w_max: usize,
    /// Süren büyüme döneminin başı (ms) ve w_max'a varış süresi
    epoch: Option<u64>,
    k: u64,
    /// Aynı koşullarda Reno'nun ulaşacağı pencere (daha yavaş kalınmaz)
    w_est: usize,
    prior: usize,
    /// Bir bayttan küçük artışların payı
    rest: u64,
    rest_est: u64,
    last: u64,
}

/// Tam sayı küpkök (aşağı yuvarlanır)
fn cbrt(n: u64) -> u64 {
    let (mut lo, mut hi) = (0u64, 1 << 21);
    while lo + 1 < hi {
        let m = (lo + hi) / 2;
        if m * m * m <= n { lo = m } else { hi = m }
    }
    lo
}

impl Cubic {
    pub const fn new() -> Cubic {
        Cubic { w_max: 0, epoch: None, k: 0, w_est: 0, prior: 0, rest: 0, rest_est: 0, last: 0 }
    }

    /// Kayıp: yeni eşiği döner. `flight`: yoldaki veri.
    pub fn on_loss(&mut self, flight: usize) -> usize {
        // Pencere bir öncekine varamadan daraldıysa yeni bir akış yer istiyor
        // demektir: payı biraz erken bırak.
        self.w_max = if flight < self.w_max { flight * 17 / 20 } else { flight };
        self.prior = flight;
        self.epoch = None;
        (flight * 7 / 10).max(2 * MSS)
    }

    /// Uygulama pencereyi doldurmuyor: geçen süre büyümeye sayılmaz.
    pub fn idle(&mut self, now: u64) {
        if let Some(e) = &mut self.epoch {
            *e += now.saturating_sub(self.last);
        }
        self.last = now;
    }

    /// Tıkanıklıktan kaçınmada `acked` bayt onaylandı: pencerenin yeni boyu.
    pub fn on_ack(&mut self, cwnd: usize, acked: usize, now: u64, rtt: u64) -> usize {
        let start = match self.epoch {
            Some(e) => e,
            None => {
                self.epoch = Some(now);
                self.w_max = self.w_max.max(cwnd);
                // K = ∛((w_max − cwnd) / 0,4 MSS) sn
                self.k = cbrt((self.w_max - cwnd) as u64 * 10_000_000_000 / (4 * MSS as u64));
                self.w_est = cwnd;
                (self.rest, self.rest_est) = (0, 0);
                now
            }
        };
        self.last = now;
        let t = now.saturating_sub(start) + rtt;
        let d = t.abs_diff(self.k).min(100_000);
        let delta = (d * d * d / 10_000 * (4 * MSS as u64) / 1_000_000) as usize;
        let curve = if t < self.k { self.w_max.saturating_sub(delta) } else { self.w_max + delta };
        let target = curve.clamp(cwnd, cwnd + cwnd / 2);
        self.rest += (target - cwnd) as u64 * acked as u64;
        let mut next = cwnd + (self.rest / cwnd as u64) as usize;
        self.rest %= cwnd as u64;
        // Reno'ya denk büyüme: tur başına 9/17 bölüm, eski boya varınca bir bölüm
        let (num, den) = if self.w_est < self.prior { (9, 17) } else { (1, 1) };
        self.rest_est += MSS as u64 * acked as u64 * num / den;
        self.w_est += (self.rest_est / cwnd as u64) as usize;
        self.rest_est %= cwnd as u64;
        if curve < self.w_est {
            next = next.max(self.w_est.min(cwnd + acked));
        }
        next
    }
}
