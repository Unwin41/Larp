//! TCP: bağlantı kurma (istemci ve sunucu), güvenilir sıralı veri aktarımı,
//! yeniden gönderim (üstel geri çekilme), akış denetimi (pencere) ve kapanış.
//!
//! - Sırası bozuk gelen bölümler bekletilir, boşluk dolunca sıraya eklenir.
//! - Gecikmeli ACK: tam boy bölümlerde iki bölümde bir (en geç 40 ms) onay.
//! - Nagle: onaylanmamış veri varken küçük bölümler biriktirilir.
//! - Tıkanıklık denetimi: yavaş başlangıç, tıkanıklıktan kaçınma, üç yinelenen
//!   ACK'te hızlı yeniden gönderim ve hızlı kurtarma (NewReno). Pencere ölçekli
//!   bağlantıda CUBIC eğrisiyle büyür (`cubic`).
//! - Seçmeli onay (SACK, RFC 2018/6675): iki taraf da bildirdiyse hızlı
//!   kurtarmada bir turda bütün kayıplar onarılır, ulaşanlar yinelenmez.
//! - Yeniden gönderim süresi RFC 6298'e göre ölçülen RTT'den hesaplanır.
//! - Pencere ölçekleme (RFC 7323): iki taraf da SYN'inde bildirdiyse açılır.
//!   Alma ve gönderme sınırı 64 KiB'tan başlar, bağlantı gerçekten pencereyle
//!   sınırlanıyorsa 2 MiB'a dek büyür (`tcpwire::Tuner`, `grow_send`).
//! - Bütün bağlantıların tamponları ortak bir bellek bütçesinden sayılır
//!   (`MEM_USED`): yarısı dolunca sınırlar büyümez, tamamı dolunca yeni veri
//!   alınmaz (karşı taraf yeniden gönderir).
//! Seçenek olarak MSS, pencere ölçekleme ve SACK kullanılır; seçenek ve pencere
//! hesapları `tcpwire`, tamponlar `tcpbuf`, kayıp hesabı `tcpsack` modülündedir.
//!
//! Kilit kuralı: bir bağlantının kilidi tutulurken paket gönderilmez ve
//! bekleyenler uyandırılmaz; bunlar kilit bırakıldıktan sonra yapılır
//! (`TcpSocket::with`).

use alloc::collections::VecDeque;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, AtomicUsize, Ordering};

use larp_abi::errno::*;

use super::cubic::Cubic;
use super::tcpbuf::{ByteQueue, Reorder};
use super::tcpsack::Scoreboard;
use super::tcpwire::{self, BUF_BASE, BUF_MAX, MSS, Options, RecvWindow, Tuner, WSCALE, le, lt};
use super::{Addr, ip, transport_checksum};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const PSH: u8 = 8;
const ACK: u8 = 16;

const RTO_INIT: u64 = 1000;
const RTO_MIN: u64 = 200;
const RTO_MAX: u64 = 16_000;
const DELAYED_ACK_MS: u64 = 40;
/// Başlangıç tıkanıklık penceresi (RFC 6928: 10 bölüm)
const INIT_CWND: usize = 10 * MSS;
const MAX_RETRIES: u32 = 8;
const TIME_WAIT_MS: u64 = 2000;
/// Ölçeklemeli bağlantıda bir kerede gönderilen en çok bölüm: ağ kartlarının
/// gönderme halkası 64 yuvalıdır, dolunca paket sessizce düşer.
const MAX_BURST: usize = 32;
/// Bellek bütçesi dolduğunda da her bağlantıya tanınan alma/gönderme miktarı
const BUF_MIN: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Closed,
    Listen,
    SynSent,
    SynReceived,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Closed => "CLOSED",
            State::Listen => "LISTEN",
            State::SynSent => "SYN_SENT",
            State::SynReceived => "SYN_RCVD",
            State::Established => "ESTABLISHED",
            State::FinWait1 => "FIN_WAIT1",
            State::FinWait2 => "FIN_WAIT2",
            State::CloseWait => "CLOSE_WAIT",
            State::Closing => "CLOSING",
            State::LastAck => "LAST_ACK",
            State::TimeWait => "TIME_WAIT",
        }
    }
}

/// Bütün bağlantıların tamponlarında duran bellek (bayt)
static MEM_USED: AtomicUsize = AtomicUsize::new(0);

/// Tampon bütçesi: belleğin 1/8'i (160 MB'lık makinede ~20 MB)
fn mem_budget() -> usize {
    static BUDGET: AtomicUsize = AtomicUsize::new(0);
    match BUDGET.load(Ordering::Relaxed) {
        0 => {
            let b = (crate::mm::frame::stats().total_bytes as usize / 8).max(4 * BUF_MAX);
            BUDGET.store(b, Ordering::Relaxed);
            b
        }
        b => b,
    }
}

/// Tamponlarda duran toplam bellek
pub fn mem_used() -> usize {
    MEM_USED.load(Ordering::Relaxed)
}

fn mem_full() -> bool {
    mem_used() >= mem_budget()
}

/// Bir sınır `by` bayt büyüyebilir mi?
fn may_grow(by: usize) -> bool {
    mem_used() + by <= mem_budget() / 2
}

pub struct Tcb {
    pub state: State,
    pub local: (Addr, u16),
    pub remote: (Addr, u16),
    iss: u32,
    snd_una: u32,
    snd_nxt: u32,
    /// Şimdiye dek gönderilen en ileri sıra; zaman aşımında snd_nxt geri
    /// alınır ama karşı taraf buraya kadarını onaylayabilir.
    snd_max: u32,
    snd_wnd: u32,
    /// Karşı tarafın pencere alanının kaydırması ve duyurduğu en büyük pencere
    snd_shift: u8,
    max_wnd: u32,
    rcv_nxt: u32,
    rcv_win: RecvWindow,
    tuner: Tuner,
    send_buf: ByteQueue,
    send_limit: usize,
    fin_queued: bool,
    fin_sent: bool,
    recv_buf: ByteQueue,
    peer_fin: bool,
    error: Option<isize>,
    rto: u64,
    rtx_at: Option<u64>,
    retries: u32,
    tw_until: u64,
    peer_mss: usize,
    /// Bu yolda gönderip alabildiğimiz en büyük bölüm
    mss: usize,
    dup_acks: u32,
    /// Sırası bozuk gelen bölümler
    ooo: Reorder,
    /// Bu bağlantının MEM_USED'a yazılmış payı
    charged: usize,
    /// Onaylanmamış tam boy bölüm sayısı ve gecikmeli ACK'in son anı
    ack_pending: u32,
    ack_due: Option<u64>,
    /// Tıkanıklık penceresi ve eşiği (bayt)
    cwnd: usize,
    ssthresh: usize,
    cubic: Cubic,
    /// Hızlı kurtarmadaysa, kurtarmanın bittiği sıra numarası
    recover: Option<u32>,
    /// SACK iki tarafça da kabul edildi mi ve karşının seçmeli onayladıkları
    sack: bool,
    board: Scoreboard,
    /// Kurtarmada ilk kısmi ACK görüldü mü
    partial_ack: bool,
    /// Zaman aşımı olduysa o anki snd_max: buraya dek gelen yinelenen ACK'ler
    /// geri dönüp yeniden gönderdiklerimizdendir, yeni kayıp değildir.
    timeout_high: Option<u32>,
    /// Son veri gönderimi ve SYN'in gönderim anı (ms)
    last_tx: u64,
    syn_at: u64,
    /// RTT ölçümü (ms): düzleştirilmiş RTT, sapma, ölçülen bölüm (bitiş sırası, gönderim anı)
    srtt: Option<u64>,
    rttvar: u64,
    rtt_probe: Option<(u32, u64)>,
    accept_q: VecDeque<Arc<TcpSocket>>,
    backlog: usize,
    listener: Option<Weak<TcpSocket>>,
    // Kilit bırakılınca yapılacaklar
    outq: Vec<(Addr, Addr, Vec<u8>)>,
    close_after: Vec<Arc<TcpSocket>>,
    wake: bool,
    wake_listener: Option<Arc<TcpSocket>>,
    new_conns: Vec<Arc<TcpSocket>>,
}

impl Tcb {
    fn new(state: State, local: (Addr, u16), remote: (Addr, u16)) -> Tcb {
        let iss = new_iss();
        Tcb {
            state,
            local,
            remote,
            iss,
            snd_una: iss,
            snd_nxt: iss,
            snd_max: iss,
            snd_wnd: MSS as u32,
            snd_shift: 0,
            max_wnd: 0,
            rcv_nxt: 0,
            rcv_win: RecvWindow::new(),
            tuner: Tuner::new(),
            send_buf: ByteQueue::new(),
            send_limit: BUF_BASE,
            fin_queued: false,
            fin_sent: false,
            recv_buf: ByteQueue::new(),
            peer_fin: false,
            error: None,
            rto: RTO_INIT,
            rtx_at: None,
            retries: 0,
            tw_until: 0,
            peer_mss: tcpwire::DEFAULT_MSS,
            mss: if state == State::Listen { MSS } else { super::max_segment(remote.0) },
            dup_acks: 0,
            ooo: Reorder::new(),
            charged: 0,
            ack_pending: 0,
            ack_due: None,
            cwnd: INIT_CWND,
            ssthresh: usize::MAX,
            cubic: Cubic::new(),
            recover: None,
            sack: false,
            board: Scoreboard::new(),
            partial_ack: false,
            timeout_high: None,
            last_tx: 0,
            syn_at: 0,
            srtt: None,
            rttvar: 0,
            rtt_probe: None,
            accept_q: VecDeque::new(),
            backlog: 0,
            listener: None,
            outq: Vec::new(),
            close_after: Vec::new(),
            wake: false,
            wake_listener: None,
            new_conns: Vec::new(),
        }
    }

    /// SYN'i hazırlar: SYN bir sıra numarası tüketir.
    fn start_syn(&mut self, now: u64) {
        self.snd_nxt = self.iss.wrapping_add(1);
        self.snd_max = self.snd_nxt;
        self.syn_at = now;
        self.rtx_at = Some(now + self.rto);
    }

    /// Karşı tarafın SYN'indeki bilgileri alır. SYN'i biz gönderdiysek (etkin
    /// açılış) `active`; pencere alanı SYN'de hiçbir zaman ölçekli değildir.
    fn peer_syn(&mut self, seq: u32, wnd: u32, opts: Options, active: bool) {
        self.rcv_nxt = seq.wrapping_add(1);
        self.snd_wnd = wnd;
        self.max_wnd = wnd;
        self.peer_mss = opts.mss.min(self.mss);
        // Bizim SYN'imiz ölçeklemeyi hep bildirir; SYN-ACK'imiz yalnızca karşı
        // taraf bildirdiyse. İkisinde de karar karşı tarafın seçeneğidir.
        self.snd_shift = opts.wscale.unwrap_or(0);
        self.sack = opts.sack;
        self.rcv_win.start(self.rcv_nxt, active, opts.wscale.map(|_| WSCALE));
    }

    /// Pencere ölçekleme iki tarafça da kabul edildi mi? Büyük pencerenin
    /// gerektirdiği gönderme kuralları da yalnızca o zaman uygulanır.
    fn scaled(&self) -> bool {
        self.rcv_win.scaled()
    }

    /// Yerel döngüde sınırlar büyütülmez: gecikme yoktur, kuyruğu da kısadır.
    fn is_loopback(&self) -> bool {
        self.local.0 == self.remote.0
    }

    /// Şu an kabul edilebilecek bayt (bütçe dolduysa uygulama okuyana dek az)
    fn recv_room(&self) -> usize {
        let room = self.rcv_win.room(self.rcv_nxt, self.recv_buf.len());
        if mem_full() { room.min(BUF_MIN.saturating_sub(self.recv_buf.len())) } else { room }
    }

    fn send_cap(&self) -> usize {
        if mem_full() { BUF_MIN } else { self.send_limit }
    }

    /// Gönderme sınırını tıkanıklık ve karşı taraf penceresinin iki katına dek
    /// büyütür: bir pencere yoldayken uygulama sıradakini yazabilsin.
    fn grow_send(&mut self) {
        let want = (2 * self.cwnd.min(self.snd_wnd as usize)).min(BUF_MAX);
        if self.scaled()
            && want > self.send_limit
            && self.send_buf.len() >= self.send_limit / 2
            && !self.is_loopback()
            && may_grow(want - self.send_limit)
        {
            self.send_limit = want;
        }
    }

    /// Tamponların belleğini ortak sayaca işler.
    fn charge(&mut self) {
        if self.state == State::Closed {
            self.send_buf.clear();
            self.ooo.clear();
        }
        let now = self.send_buf.mem() + self.recv_buf.mem() + self.ooo.mem();
        if now >= self.charged {
            MEM_USED.fetch_add(now - self.charged, Ordering::Relaxed);
        } else {
            MEM_USED.fetch_sub(self.charged - now, Ordering::Relaxed);
        }
        self.charged = now;
    }

    fn segment(&mut self, flags: u8, seq: u32, data: &[u8]) {
        if flags & ACK != 0 {
            // Her ACK'li bölüm bekleyen onayı da taşır.
            self.ack_pending = 0;
            self.ack_due = None;
        }
        let syn = flags & SYN != 0;
        let opts = if syn {
            let offer = flags & ACK == 0 || self.scaled();
            tcpwire::syn_options(self.mss as u16, offer.then_some(WSCALE), flags & ACK == 0 || self.sack)
        } else if self.sack && data.is_empty() && !self.ooo.is_empty() {
            tcpwire::sack_option(&self.ooo.sack_blocks(self.rcv_nxt))
        } else {
            Vec::new()
        };
        let ack = if flags & ACK != 0 { self.rcv_nxt } else { 0 };
        let wnd = self.rcv_win.advertise(self.rcv_nxt, self.recv_buf.len(), syn);
        let s = build(self.local, self.remote, seq, ack, flags, wnd, &opts, data);
        self.outq.push((self.local.0, self.remote.0, s));
    }

    fn send_ack(&mut self) {
        self.segment(ACK, self.snd_nxt, &[]);
    }

    /// RTT örneğiyle RTO'yu günceller (RFC 6298).
    fn rtt_sample(&mut self, r: u64) {
        match self.srtt {
            None => {
                self.srtt = Some(r);
                self.rttvar = r / 2;
            }
            Some(s) => {
                self.rttvar = (3 * self.rttvar + s.abs_diff(r)) / 4;
                self.srtt = Some((7 * s + r) / 8);
            }
        }
        self.rto = self.base_rto();
    }

    fn base_rto(&self) -> u64 {
        match self.srtt {
            Some(s) => (s + (4 * self.rttvar).max(10)).clamp(RTO_MIN, RTO_MAX),
            None => RTO_INIT,
        }
    }

    fn flight(&self) -> usize {
        self.snd_nxt.wrapping_sub(self.snd_una) as usize
    }

    /// Yalnızca ilk onaylanmamış bölümü yeniden gönderir (snd_nxt değişmez).
    fn retransmit_first(&mut self) {
        let n = self.send_buf.len().min(self.peer_mss);
        let seq = self.snd_una;
        if n > 0 {
            let data = self.send_buf.copy(0, n);
            self.segment(ACK | PSH, seq, &data);
        } else if self.fin_sent {
            self.segment(FIN | ACK, seq, &[]);
        }
        self.rtt_probe = None; // Karn: yeniden gönderilen bölümden RTT ölçülmez
    }

    /// Kayıptan sonraki eşik
    fn loss_threshold(&mut self) -> usize {
        let f = self.flight();
        if self.scaled() { self.cubic.on_loss(f) } else { (f / 2).max(2 * MSS) }
    }

    /// Ağda olduğu sanılan bayt: seçmeli onaylananlar yolda değildir.
    fn in_network(&self) -> usize {
        if self.recover.is_some() && self.sack {
            self.board.pipe(self.snd_una, self.snd_nxt)
        } else {
            self.flight() - self.board.sacked_before(self.snd_nxt)
        }
    }

    /// SACK'li kurtarma: pencere izin verdikçe boşlukları yeniden gönderir.
    /// `first`: kurtarma yeni başladı, ilk boşluk her durumda gönderilir.
    fn repair(&mut self, first: bool) {
        let mss = self.peer_mss;
        for i in 0..MAX_BURST {
            let force = first && i == 0;
            if !force && self.in_network() + mss > self.cwnd {
                return;
            }
            // Gönderilecek yeni veri yoksa kayıp olduğu kesinleşmeyenler de onarılır.
            let last = self.send_buf.len() <= self.flight();
            let Some((seq, n)) = self.board.next_hole(self.snd_una, self.snd_nxt, mss, force || last) else { return };
            let data = self.send_buf.copy(seq.wrapping_sub(self.snd_una) as usize, n);
            if data.is_empty() {
                return;
            }
            self.segment(ACK | PSH, seq, &data);
            self.board.retransmitted(seq.wrapping_add(data.len() as u32));
            self.board.sent(data.len());
            self.rtt_probe = None;
        }
    }

    /// Gelen sıralı veriyi alır, ardından bekleyen sırası bozuk bölümlerden
    /// boşluğu dolanları ekler.
    fn take_data(&mut self, seq: u32, data: &[u8]) -> bool {
        if lt(self.rcv_nxt, seq) {
            // Sırası bozuk: pencere içindeyse sakla.
            if !data.is_empty() && !mem_full() {
                let room = self.recv_room();
                self.ooo.insert(self.rcv_nxt, room, seq, data);
            }
            return false;
        }
        // Önceden alınmış kısmı atla.
        let mut accepted = self.append(self.rcv_nxt.wrapping_sub(seq) as usize, data);
        // Boşluk dolduysa bekleyenleri ekle.
        while let Some((skip, d)) = self.ooo.pop_ready(self.rcv_nxt) {
            accepted |= self.append(skip, &d);
        }
        accepted
    }

    /// `data`'nın `skip`'ten sonrasını okuma kuyruğuna ekler (yer oldukça).
    fn append(&mut self, skip: usize, data: &[u8]) -> bool {
        let d = data.get(skip..).unwrap_or(&[]);
        let n = self.recv_buf.push(&d[..d.len().min(self.recv_room())]);
        self.rcv_nxt = self.rcv_nxt.wrapping_add(n as u32);
        n > 0
    }

    fn arm(&mut self, now: u64) {
        if self.snd_nxt != self.snd_una && self.rtx_at.is_none() {
            self.rtx_at = Some(now + self.rto);
        }
    }

    /// Pencerenin izin verdiği kadar veriyi (ve sırası gelince FIN'i) gönderir.
    fn output(&mut self, now: u64) {
        if !matches!(self.state, State::Established | State::CloseWait | State::FinWait1 | State::Closing | State::LastAck) {
            return;
        }
        if self.scaled() && self.snd_nxt == self.snd_una && now.saturating_sub(self.last_tx) > self.rto {
            // Uzun süre boş kalan bağlantı eski penceresini bir anda ağa dökmesin
            // (RFC 5681 4.1).
            self.cwnd = self.cwnd.min(INIT_CWND);
        }
        let mut burst = 0;
        loop {
            // Zaman aşımından sonra geri dönülürken karşıya ulaşmış olanları atla.
            if lt(self.snd_nxt, self.snd_max)
                && let Some(end) = self.board.skip(self.snd_nxt)
            {
                self.snd_nxt = end;
            }
            let gap = self.board.next_sacked(self.snd_nxt).map(|s| s.wrapping_sub(self.snd_nxt) as usize);
            let in_flight = self.snd_nxt.wrapping_sub(self.snd_una) as usize;
            let sent_data = in_flight - self.fin_sent as usize;
            let unsent = self.send_buf.len().saturating_sub(sent_data);
            if unsent > 0 && !self.fin_sent {
                let mut avail =
                    (self.snd_wnd as usize).saturating_sub(in_flight).min(self.cwnd.saturating_sub(self.in_network()));
                if avail == 0 {
                    if in_flight > 0 {
                        break;
                    }
                    avail = 1; // sıfır pencere yoklaması
                }
                let seg = self.peer_mss;
                let n = unsent.min(avail).min(seg).min(gap.unwrap_or(usize::MAX));
                let fills = gap == Some(n);
                // Nagle: onaylanmamış veri varken tam boy olmayan bölümü beklet
                // (kapanış sırasında bekletme).
                if n < seg && in_flight > 0 && !self.fin_queued && !fills && n == unsent {
                    break;
                }
                // Ölçeklemede gönderimi çoğunlukla cwnd sınırlar ve her ACK'te
                // birkaç bayt açılır: kırıntı gönderme (SWS, RFC 1122 4.2.3.4).
                // Yolda veri olduğundan ACK'i ya da zaman aşımı sürdürür.
                if self.scaled() && in_flight > 0 && (n < seg && n < unsent && !fills && 2 * n < self.max_wnd as usize || burst == MAX_BURST) {
                    break;
                }
                burst += 1;
                let data = self.send_buf.copy(sent_data, n);
                let seq = self.snd_nxt;
                let flags = if n == unsent { ACK | PSH } else { ACK };
                self.segment(flags, seq, &data);
                self.snd_nxt = self.snd_nxt.wrapping_add(n as u32);
                self.board.sent(n);
                self.last_tx = now;
                // Karn: yalnızca ilk kez gönderilen bölüm ölçülür; kurtarma
                // sırasında ACK deliğin dolmasını bekleyeceğinden o da ölçülmez.
                if self.rtt_probe.is_none() && self.recover.is_none() && seq == self.snd_max {
                    self.rtt_probe = Some((self.snd_nxt, now));
                }
            } else if self.fin_queued && !self.fin_sent && unsent == 0 {
                let seq = self.snd_nxt;
                self.segment(FIN | ACK, seq, &[]);
                self.snd_nxt = self.snd_nxt.wrapping_add(1);
                self.fin_sent = true;
            } else {
                break;
            }
            if lt(self.snd_max, self.snd_nxt) {
                self.snd_max = self.snd_nxt;
            }
        }
        self.arm(now);
    }

    fn fail(&mut self, err: isize) {
        self.error = Some(err);
        self.state = State::Closed;
        self.rtx_at = None;
        self.wake = true;
    }

    /// Kullanıcı kapattı ya da gönderme yönünü kapattı.
    fn close(&mut self, now: u64) {
        match self.state {
            State::Established | State::SynReceived => {
                self.fin_queued = true;
                self.state = State::FinWait1;
                self.output(now);
            }
            State::CloseWait => {
                self.fin_queued = true;
                self.state = State::LastAck;
                self.output(now);
            }
            State::Listen | State::SynSent => {
                self.state = State::Closed;
                self.rtx_at = None;
                let q: Vec<_> = self.accept_q.drain(..).collect();
                self.close_after.extend(q);
            }
            _ => {}
        }
        self.wake = true;
    }
}

impl Drop for Tcb {
    fn drop(&mut self) {
        MEM_USED.fetch_sub(self.charged, Ordering::Relaxed);
    }
}

pub struct TcpSocket {
    pub tcb: IrqMutex<Tcb>,
    pub wq: Arc<WaitQueue>,
    /// Paketlerin sırasını korur: tcb kilidi bırakılmadan alınır, gönderim
    /// bitene dek tutulur (sıra: tcb → tx; tx tutulurken tcb alınmaz).
    tx: IrqMutex<()>,
}

static CONNS: IrqMutex<Vec<Arc<TcpSocket>>> = IrqMutex::new(Vec::new());
static NEXT_PORT: AtomicU16 = AtomicU16::new(49152);

fn new_iss() -> u32 {
    (crate::time::uptime_ns() / 4000) as u32 ^ crate::fs::devfs::random_u64() as u32
}

#[allow(clippy::too_many_arguments)]
fn build(local: (Addr, u16), remote: (Addr, u16), seq: u32, ack: u32, flags: u8, wnd: u16, opts: &[u8], data: &[u8]) -> Vec<u8> {
    let hlen = 20 + opts.len();
    let mut s = Vec::with_capacity(hlen + data.len());
    s.extend_from_slice(&local.1.to_be_bytes());
    s.extend_from_slice(&remote.1.to_be_bytes());
    s.extend_from_slice(&seq.to_be_bytes());
    s.extend_from_slice(&ack.to_be_bytes());
    s.push(((hlen / 4) as u8) << 4);
    s.push(flags);
    s.extend_from_slice(&wnd.to_be_bytes());
    s.extend_from_slice(&[0, 0, 0, 0]);
    s.extend_from_slice(opts);
    s.extend_from_slice(data);
    let c = transport_checksum(&local.0.0, &remote.0.0, ip::TCP, &s);
    s[16..18].copy_from_slice(&c.to_be_bytes());
    s
}

impl TcpSocket {
    fn new(t: Tcb, wq: Arc<WaitQueue>) -> Arc<TcpSocket> {
        Arc::new(TcpSocket { tcb: IrqMutex::new(t), wq, tx: IrqMutex::new(()) })
    }

    /// Kilidi alıp `f`'yi çalıştırır; ardından bekleyen paketleri gönderir ve
    /// bekleyenleri uyandırır.
    fn with<R>(&self, f: impl FnOnce(&mut Tcb) -> R) -> R {
        let mut t = self.tcb.lock();
        let r = f(&mut t);
        t.charge();
        let out = core::mem::take(&mut t.outq);
        let wake = core::mem::take(&mut t.wake);
        let wl = t.wake_listener.take();
        let conns = core::mem::take(&mut t.new_conns);
        let close_after = core::mem::take(&mut t.close_after);
        let tx = if out.is_empty() { None } else { Some(self.tx.lock()) };
        drop(t);
        for (src, dst, s) in out {
            let _ = super::send(src, dst, ip::TCP, &s);
        }
        drop(tx);
        for c in close_after {
            c.close();
        }
        if !conns.is_empty() {
            CONNS.lock().extend(conns);
        }
        if wake {
            self.wq.wake_all();
        }
        if let Some(l) = wl {
            l.wq.wake_all();
        }
        r
    }

    pub fn state(&self) -> State {
        self.tcb.lock().state
    }

    pub fn endpoints(&self) -> ((Addr, u16), (Addr, u16)) {
        let t = self.tcb.lock();
        (t.local, t.remote)
    }

    pub fn close(&self) {
        let now = crate::time::uptime_ms();
        self.with(|t| t.close(now));
    }

    /// Bağlı bir bağlantı bekler (`listen` edilmiş sokette).
    pub fn accept(&self, nonblock: bool) -> KResult<Arc<TcpSocket>> {
        let mut got = None;
        let mut closed = false;
        let ok = self.wq.wait_until(|| {
            let mut t = self.tcb.lock();
            got = t.accept_q.pop_front();
            closed = t.state != State::Listen;
            got.is_some() || closed || nonblock
        });
        match got {
            Some(c) => Ok(c),
            None if closed => Err(EINVAL),
            None if nonblock => Err(EAGAIN),
            None => {
                let _ = ok;
                Err(EINTR)
            }
        }
    }

    pub fn recv(&self, buf: &mut [u8], nonblock: bool) -> KResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut n = 0;
        let mut res: Option<KResult<usize>> = None;
        let ok = self.wq.wait_until(|| {
            let mut t = self.tcb.lock();
            if !t.recv_buf.is_empty() {
                let before = t.recv_buf.len();
                n = t.recv_buf.pop(buf);
                if t.scaled()
                    && !t.is_loopback()
                    && let limit = t.rcv_win.limit
                    && let Some(new) = t.tuner.on_read(n, crate::time::uptime_ms(), limit)
                    && may_grow(new - limit)
                {
                    t.rcv_win.limit = new;
                }
                // Pencere çok daraldıysa (ya da sınır büyüdüyse) açıldığını bildir.
                if t.rcv_win.update_due(t.rcv_nxt, before, before - n)
                    && matches!(t.state, State::Established | State::FinWait1 | State::FinWait2)
                {
                    t.send_ack();
                }
                res = Some(Ok(n));
                return true;
            }
            if t.peer_fin {
                res = Some(Ok(0));
                return true;
            }
            if let Some(e) = t.error {
                res = Some(Err(e));
                return true;
            }
            if matches!(t.state, State::Closed | State::Listen | State::SynSent) {
                res = Some(if t.state == State::Closed { Ok(0) } else { Err(ENOTCONN) });
                return true;
            }
            nonblock
        });
        // Bekleyen pencere güncellemesini gönder.
        self.with(|_| {});
        match res {
            Some(r) => r,
            None if nonblock => Err(EAGAIN),
            None => {
                let _ = ok;
                Err(EINTR)
            }
        }
    }

    pub fn send(&self, data: &[u8], nonblock: bool) -> KResult<usize> {
        let mut written = 0;
        while written < data.len() {
            let mut err = None;
            let ok = self.wq.wait_until(|| {
                let t = self.tcb.lock();
                if let Some(e) = t.error {
                    err = Some(e);
                    return true;
                }
                if !matches!(t.state, State::Established | State::CloseWait) || t.fin_queued {
                    err = Some(EPIPE);
                    return true;
                }
                t.send_buf.len() < t.send_cap() || nonblock
            });
            if let Some(e) = err {
                return if written > 0 { Ok(written) } else { Err(e) };
            }
            if !ok {
                return if written > 0 { Ok(written) } else { Err(EINTR) };
            }
            let now = crate::time::uptime_ms();
            let n = self.with(|t| {
                // Kilit altında (kesmeler kapalı) bir kerede en çok 64 KiB kopyala.
                let n = t.send_cap().saturating_sub(t.send_buf.len()).min(data.len() - written).min(BUF_BASE);
                let k = t.send_buf.push(&data[written..written + n]);
                t.output(now);
                if k == 0 && n > 0 { Err(ENOMEM) } else { Ok(k) }
            });
            let n = match n {
                Ok(n) => n,
                Err(_) if written > 0 => return Ok(written),
                Err(e) => return Err(e),
            };
            if n == 0 && nonblock {
                return if written > 0 { Ok(written) } else { Err(EAGAIN) };
            }
            written += n;
        }
        Ok(written)
    }

    /// poll bitleri
    pub fn poll(&self) -> u16 {
        let t = self.tcb.lock();
        let mut r = 0;
        if !t.recv_buf.is_empty() || t.peer_fin || t.error.is_some() || !t.accept_q.is_empty() || t.state == State::Closed {
            r |= larp_abi::POLL_IN;
        }
        if matches!(t.state, State::Established | State::CloseWait) && t.send_buf.len() < t.send_cap() {
            r |= larp_abi::POLL_OUT;
        }
        if t.state == State::Closed || t.error.is_some() {
            r |= larp_abi::POLL_HUP;
        }
        r
    }
}

fn port_in_use(port: u16) -> bool {
    CONNS.lock().iter().any(|c| {
        let t = c.tcb.lock();
        t.local.1 == port && t.state != State::Closed
    })
}

fn ephemeral() -> u16 {
    loop {
        let p = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
        if p < 49152 {
            NEXT_PORT.store(49152, Ordering::Relaxed);
            continue;
        }
        if !port_in_use(p) {
            return p;
        }
    }
}

/// Uzak bir uca bağlanır (bağlantı kurulana ya da başarısız olana dek bekler).
/// `timeout_ms`: yanıt gelmezse vazgeçme süresi.
pub fn connect(dst: Addr, dport: u16, wq: Arc<WaitQueue>, timeout_ms: Option<u64>) -> KResult<Arc<TcpSocket>> {
    let src = super::source_for(dst).ok_or(ENETUNREACH)?;
    let t = Tcb::new(State::SynSent, (src, ephemeral()), (dst, dport));
    let sock = TcpSocket::new(t, wq);
    CONNS.lock().push(sock.clone());
    let now = crate::time::uptime_ms();
    sock.with(|t| {
        let iss = t.iss;
        t.start_syn(now);
        t.segment(SYN, iss, &[]);
    });
    let done = || sock.tcb.lock().state != State::SynSent;
    let ok = match timeout_ms {
        Some(ms) => sock.wq.wait_until_timeout(done, ms.saturating_mul(1_000_000)),
        None => sock.wq.wait_until(done),
    };
    let t = sock.tcb.lock();
    match t.state {
        State::Established | State::CloseWait => {
            drop(t);
            Ok(sock)
        }
        State::SynSent if !ok => {
            drop(t);
            sock.close();
            let expired = timeout_ms.is_some_and(|ms| crate::time::uptime_ms() >= now.saturating_add(ms));
            Err(if expired { ETIMEDOUT } else { EINTR })
        }
        _ => Err(t.error.unwrap_or(ECONNREFUSED)),
    }
}

/// Bir portu dinlemeye başlar.
pub fn listen(port: u16, backlog: usize, wq: Arc<WaitQueue>) -> KResult<Arc<TcpSocket>> {
    if port == 0 {
        return Err(EINVAL);
    }
    if CONNS.lock().iter().any(|c| {
        let t = c.tcb.lock();
        t.local.1 == port && t.state == State::Listen
    }) {
        return Err(EADDRINUSE);
    }
    let mut t = Tcb::new(State::Listen, (Addr::ANY, port), (Addr::ANY, 0));
    t.backlog = backlog.clamp(1, 64);
    let sock = TcpSocket::new(t, wq);
    CONNS.lock().push(sock.clone());
    Ok(sock)
}

/// Bağlantı listesi (netstat için): (yerel, uzak, durum)
pub fn list() -> Vec<((Addr, u16), (Addr, u16), State)> {
    let conns: Vec<Arc<TcpSocket>> = CONNS.lock().clone();
    conns.iter().map(|c| {
        let t = c.tcb.lock();
        (t.local, t.remote, t.state)
    }).collect()
}

fn send_reset(local: (Addr, u16), remote: (Addr, u16), seq: u32, ack: u32, flags: u8, len: usize) {
    let s = if flags & ACK != 0 {
        build(local, remote, ack, 0, RST, 0, &[], &[])
    } else {
        let a = seq.wrapping_add(len as u32).wrapping_add((flags & (SYN | FIN) != 0) as u32);
        build(local, remote, 0, a, RST | ACK, 0, &[], &[])
    };
    let _ = super::send(local.0, remote.0, ip::TCP, &s);
}

pub fn handle(src: Addr, dst: Addr, p: &[u8]) {
    if p.len() < 20 || transport_checksum(&src.0, &dst.0, ip::TCP, p) != 0 {
        return;
    }
    let sport = u16::from_be_bytes([p[0], p[1]]);
    let dport = u16::from_be_bytes([p[2], p[3]]);
    let seq = u32::from_be_bytes(p[4..8].try_into().unwrap());
    let ack = u32::from_be_bytes(p[8..12].try_into().unwrap());
    let off = ((p[12] >> 4) as usize) * 4;
    let flags = p[13];
    let wnd = u16::from_be_bytes([p[14], p[15]]) as u32;
    if off < 20 || off > p.len() {
        return;
    }
    // SYN'de MSS, ölçek ve SACK izni; öbür bölümlerde yalnızca SACK blokları.
    let (opts, sack) = if flags & SYN != 0 {
        (tcpwire::parse_options(&p[20..off]), Vec::new())
    } else {
        (tcpwire::parse_options(&[]), tcpwire::parse_sack(&p[20..off]))
    };
    let data = &p[off..];

    let sock = {
        let conns = CONNS.lock();
        let exact = conns.iter().find(|c| {
            let t = c.tcb.lock();
            t.state != State::Listen && t.state != State::Closed && t.local.1 == dport && t.remote == (src, sport) && t.local.0 == dst
        });
        exact
            .or_else(|| {
                conns.iter().find(|c| {
                    let t = c.tcb.lock();
                    t.state == State::Listen && t.local.1 == dport
                })
            })
            .cloned()
    };
    let Some(sock) = sock else {
        if flags & RST == 0 {
            send_reset((dst, dport), (src, sport), seq, ack, flags, data.len());
        }
        return;
    };
    let now = crate::time::uptime_ms();
    let me = sock.clone();
    sock.with(|t| segment_arrives(t, &me, now, src, dst, sport, dport, seq, ack, flags, wnd, opts, &sack, data));
}

#[allow(clippy::too_many_arguments)]
fn segment_arrives(
    t: &mut Tcb,
    me: &Arc<TcpSocket>,
    now: u64,
    src: Addr,
    dst: Addr,
    sport: u16,
    dport: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    wnd: u32,
    opts: Options,
    sack: &[(u32, u32)],
    data: &[u8],
) {
    match t.state {
        State::Closed => {}
        State::Listen => {
            if flags & RST != 0 {
                return;
            }
            if flags & ACK != 0 {
                let s = build((dst, dport), (src, sport), ack, 0, RST, 0, &[], &[]);
                t.outq.push((dst, src, s));
                return;
            }
            if flags & SYN == 0 || t.accept_q.len() >= t.backlog {
                return;
            }
            let mut c = Tcb::new(State::SynReceived, (dst, dport), (src, sport));
            c.peer_syn(seq, wnd, opts, false);
            c.start_syn(now);
            c.listener = Some(Arc::downgrade(me));
            let iss = c.iss;
            c.segment(SYN | ACK, iss, &[]);
            // SYN-ACK'i dinleyicinin kuyruğundan gönder (aynı uzak uç).
            t.outq.extend(c.outq.drain(..));
            let child = TcpSocket::new(c, Arc::new(WaitQueue::new()));
            t.new_conns.push(child);
        }
        State::SynSent => {
            if flags & ACK != 0 && ack != t.iss.wrapping_add(1) {
                if flags & RST == 0 {
                    let s = build(t.local, t.remote, ack, 0, RST, 0, &[], &[]);
                    t.outq.push((t.local.0, t.remote.0, s));
                }
                return;
            }
            if flags & RST != 0 {
                if flags & ACK != 0 {
                    t.fail(ECONNREFUSED);
                }
                return;
            }
            if flags & SYN != 0 && flags & ACK != 0 {
                t.peer_syn(seq, wnd, opts, true);
                t.snd_una = ack;
                t.state = State::Established;
                t.rtx_at = None;
                if t.retries == 0 {
                    t.tuner.rtt_sample(now.saturating_sub(t.syn_at));
                }
                t.retries = 0;
                t.rto = RTO_INIT;
                t.send_ack();
                t.wake = true;
            }
        }
        _ => {
            let wnd = if flags & SYN != 0 { wnd } else { wnd << t.snd_shift };
            // Sıra numarası kabul edilebilir mi (kabaca: beklenen ya da pencere içinde)
            let acceptable = seq == t.rcv_nxt
                || (le(t.rcv_nxt, seq) && lt(seq, t.rcv_nxt.wrapping_add(t.rcv_win.room(t.rcv_nxt, t.recv_buf.len()) as u32)))
                || (!data.is_empty() && lt(seq, t.rcv_nxt) && lt(t.rcv_nxt, seq.wrapping_add(data.len() as u32)));
            if flags & RST != 0 {
                if acceptable {
                    if t.state == State::SynReceived {
                        t.state = State::Closed;
                    } else {
                        t.fail(ECONNRESET);
                    }
                }
                return;
            }
            if flags & SYN != 0 && t.state != State::SynReceived {
                t.send_ack();
                return;
            }
            if flags & ACK == 0 {
                return;
            }
            if t.state == State::SynReceived {
                if ack != t.snd_nxt {
                    let s = build(t.local, t.remote, ack, 0, RST, 0, &[], &[]);
                    t.outq.push((t.local.0, t.remote.0, s));
                    return;
                }
                t.state = State::Established;
                t.snd_una = ack;
                t.snd_wnd = wnd;
                t.rtx_at = None;
                if t.retries == 0 {
                    t.tuner.rtt_sample(now.saturating_sub(t.syn_at));
                }
                t.retries = 0;
                if let Some(l) = t.listener.take().and_then(|w| w.upgrade()) {
                    l.tcb.lock().accept_q.push_back(me.clone());
                    t.wake_listener = Some(l);
                }
            }
            // ACK işleme
            let mut newly = 0;
            let sacked = t.board.sacked_before(t.snd_max);
            if t.sack && !sack.is_empty() && le(t.snd_una, ack) && le(ack, t.snd_max) {
                newly = t.board.update(ack, t.snd_max, sack);
            }
            if lt(t.snd_una, ack) && le(ack, t.snd_max) {
                let flight = t.flight();
                let acked = ack.wrapping_sub(t.snd_una) as usize;
                if t.fin_queued && acked > t.send_buf.len() {
                    // Zaman aşımında geri alınan FIN aslında ulaşmış.
                    t.fin_sent = true;
                }
                t.grow_send();
                t.send_buf.drop_front(acked);
                t.snd_una = ack;
                t.board.advance(ack);
                if lt(t.snd_nxt, ack) {
                    // Geri dönülen bölümlerin bir kısmı karşı tarafta bekliyormuş.
                    // Boşuna yeniden gönderilenler az sonra yinelenen ACK üretecek:
                    // ilk yeni bölüm onaylanana dek onları kayıp sayma.
                    t.snd_nxt = ack;
                    t.timeout_high = Some(ack.wrapping_add(1));
                }
                t.retries = 0;
                if let Some((end, at)) = t.rtt_probe
                    && le(end, ack)
                {
                    t.rtt_sample(now.saturating_sub(at).max(1));
                    t.rtt_probe = None;
                }
                t.rto = t.base_rto();
                // Birden çok kısmi ACK, pencerede çok kayıp demektir. Her turda bir
                // bölüm onarmak büyük pencerede çok uzun sürer: zamanlayıcı ilk
                // kısmi ACK'ten sonra kurulmaz, zaman aşımı yavaş başlangıçla toplar
                // (RFC 6582 4, "Impatient").
                let partial = t.recover.is_some_and(|r| lt(ack, r));
                if t.snd_una == t.snd_nxt {
                    t.rtx_at = None;
                } else if !(t.scaled() && !t.sack && partial && t.partial_ack && t.rtx_at.is_some()) {
                    t.rtx_at = Some(now + t.rto);
                }
                t.partial_ack = partial;
                t.dup_acks = 0;
                let after_timeout = t.timeout_high.is_some();
                if t.timeout_high.is_some_and(|h| le(h, ack)) {
                    t.timeout_high = None;
                }
                // Tıkanıklık denetimi (NewReno)
                match t.recover {
                    // SACK'te ne kadar gideceğini ulaşan veri belirler (PRR).
                    Some(_) if partial && t.sack => {
                        let delivered = (acked + t.board.sacked_before(t.snd_max)).saturating_sub(sacked);
                        t.cwnd = t.board.window(delivered, t.in_network(), t.ssthresh, true);
                        t.repair(false);
                    }
                    Some(_) if partial => {
                        // Kısmi ACK: sıradaki kayıp bölümü hemen gönder, pencereyi daralt.
                        t.retransmit_first();
                        t.cwnd = t.cwnd.saturating_sub(acked).max(MSS) + MSS;
                    }
                    Some(_) => {
                        t.recover = None;
                        t.cwnd = t.ssthresh;
                    }
                    // Uygulama ya da karşı pencere sınırlıyorsa cwnd sınanmıyor
                    // demektir; büyütülürse sonradan birden boşalır (RFC 7661).
                    None if t.scaled() && 2 * flight < t.cwnd => t.cubic.idle(now),
                    None if t.scaled() => {
                        // Bayt sayarak (RFC 3465): gecikmeli ACK büyümeyi yavaşlatmasın
                        let n = acked.min(if after_timeout { MSS } else { 2 * MSS });
                        t.cwnd = if t.cwnd < t.ssthresh { t.cwnd + n } else { t.cubic.on_ack(t.cwnd, acked, now, t.srtt.unwrap_or(0)) };
                    }
                    None if t.cwnd < t.ssthresh => t.cwnd += acked.min(MSS),
                    None => t.cwnd += (MSS * MSS / t.cwnd).max(1),
                }
                t.cwnd = t.cwnd.min(if t.scaled() { BUF_MAX } else { 4 * BUF_BASE });
                t.wake = true;
            } else if ack == t.snd_una
                && t.snd_nxt != t.snd_una
                && if t.sack { newly > 0 } else { data.is_empty() && flags & FIN == 0 && wnd == t.snd_wnd && wnd > 0 }
            {
                // Yinelenen ACK: karşı taraf bir bölümü kaçırdı.
                t.dup_acks += 1;
                let lost = t.dup_acks == 3 || t.sack && t.board.lost(t.snd_una, t.snd_nxt);
                if lost && t.recover.is_none() && t.timeout_high.is_none() {
                    // Hızlı yeniden gönderim + hızlı kurtarma
                    t.ssthresh = t.loss_threshold();
                    t.recover = Some(t.snd_max);
                    t.partial_ack = false;
                    if t.sack {
                        t.board.begin_recovery(t.snd_una, t.flight());
                        t.cwnd = t.board.window(newly, t.in_network(), t.ssthresh, false);
                        t.repair(true);
                    } else {
                        t.retransmit_first();
                        t.cwnd = t.ssthresh + 3 * MSS;
                    }
                    t.rtx_at = Some(now + t.rto);
                } else if t.sack && t.recover.is_some() {
                    t.cwnd = t.board.window(newly, t.in_network(), t.ssthresh, false);
                    t.repair(false);
                } else if t.dup_acks > 3 && t.recover.is_some() {
                    t.cwnd += MSS; // her yinelenen ACK bir bölümün ağdan çıktığını gösterir
                }
            }
            if le(t.snd_una, ack) && le(ack, t.snd_max) {
                if t.snd_wnd == 0 && wnd > 0 && ack == t.snd_una && t.flight() == 1 && !t.fin_sent {
                    // Pencere açıldı ama yoklama baytı alınmamıştı: seyrekleşmiş
                    // zamanlayıcıyı beklemeden baştan gönder.
                    t.snd_nxt = t.snd_una;
                    t.rto = t.base_rto();
                    t.rtx_at = None;
                }
                t.snd_wnd = wnd;
                t.max_wnd = t.max_wnd.max(wnd);
                if wnd == 0 {
                    // Karşı taraf yaşıyor, yalnızca yer yok: yoklamalar bağlantıyı
                    // düşürmez (RFC 1122 4.2.2.17).
                    t.retries = 0;
                }
            }
            let fin_acked = t.fin_sent && t.snd_una == t.snd_nxt;
            match t.state {
                State::FinWait1 if fin_acked => t.state = State::FinWait2,
                State::Closing if fin_acked => {
                    t.state = State::TimeWait;
                    t.tw_until = now + TIME_WAIT_MS;
                }
                State::LastAck if fin_acked => {
                    t.state = State::Closed;
                    t.wake = true;
                    return;
                }
                _ => {}
            }
            // Veri
            let mut need_ack = false;
            if !data.is_empty() {
                let mut in_order = false;
                if matches!(t.state, State::Established | State::FinWait1 | State::FinWait2) {
                    in_order = le(seq, t.rcv_nxt);
                    if t.take_data(seq, data) {
                        t.wake = true;
                        let (next, edge) = (t.rcv_nxt, t.rcv_win.edge());
                        t.tuner.on_data(next, edge, now);
                    }
                }
                if in_order && t.ooo.is_empty() && data.len() >= t.mss && flags & FIN == 0 {
                    // Gecikmeli ACK: iki tam bölümde bir ya da en geç 40 ms sonra.
                    t.ack_pending += 1;
                    if t.ack_pending >= 2 {
                        need_ack = true;
                    } else if t.ack_due.is_none() {
                        t.ack_due = Some(now + DELAYED_ACK_MS);
                    }
                } else {
                    // Küçük ya da sırası bozuk bölüm: hemen (yinelenen) ACK.
                    need_ack = true;
                }
            }
            // FIN: önceki tüm veri alındıysa
            if flags & FIN != 0 && seq.wrapping_add(data.len() as u32) == t.rcv_nxt && !t.peer_fin {
                t.rcv_nxt = t.rcv_nxt.wrapping_add(1);
                t.peer_fin = true;
                need_ack = true;
                t.wake = true;
                t.state = match t.state {
                    State::Established => State::CloseWait,
                    State::FinWait1 if fin_acked => {
                        t.tw_until = now + TIME_WAIT_MS;
                        State::TimeWait
                    }
                    State::FinWait1 => State::Closing,
                    State::FinWait2 => {
                        t.tw_until = now + TIME_WAIT_MS;
                        State::TimeWait
                    }
                    s => s,
                };
            } else if flags & FIN != 0 && t.peer_fin {
                need_ack = true; // yinelenen FIN
            }
            if need_ack {
                t.send_ack();
            }
            t.output(now);
        }
    }
}

/// Zamanlayıcı: yeniden gönderim, TIME_WAIT bitişi, kapanmış bağlantıları atma.
/// ICMP "ulaşılamaz": bağlanmaya çalışan soketi hemen başarısız say. Kurulu
/// bağlantılarda (RFC 1122 4.2.3.9) yumuşak hata sayılır ve yok sayılır.
pub fn on_unreachable(sport: u16, dst: Addr, dport: u16, err: isize) {
    let sock = CONNS.lock().iter().find(|c| {
        let t = c.tcb.lock();
        t.local.1 == sport && t.remote == (dst, dport) && t.state == State::SynSent
    }).cloned();
    if let Some(s) = sock {
        s.with(|t| {
            if t.state == State::SynSent {
                t.fail(err);
            }
        });
    }
}

pub fn tick(now: u64) {
    let conns: Vec<Arc<TcpSocket>> = CONNS.lock().clone();
    for c in &conns {
        c.with(|t| {
            if t.state == State::TimeWait && now >= t.tw_until {
                t.state = State::Closed;
                t.wake = true;
                return;
            }
            if let Some(due) = t.ack_due
                && now >= due
                && matches!(t.state, State::Established | State::FinWait1 | State::FinWait2 | State::CloseWait)
            {
                t.send_ack();
            }
            let Some(at) = t.rtx_at else { return };
            if now < at {
                return;
            }
            t.retries += 1;
            if t.retries > MAX_RETRIES {
                t.fail(ETIMEDOUT);
                return;
            }
            t.rto = (t.rto * 2).min(RTO_MAX);
            t.rtx_at = Some(now + t.rto);
            // Zaman aşımı: tıkanıklık penceresi bir bölüme iner. Eşiği yalnızca
            // verinin ilk zaman aşımı belirler (RFC 5681): kaybolan SYN'in ya da
            // yinelenen denemenin "yoldaki verisi" ağın sığasını göstermez.
            // Sıfır pencere yoklaması ise hiç tıkanıklık belirtisi değildir.
            if t.snd_wnd > 0 {
                if t.retries == 1 && t.snd_una != t.iss {
                    // Kurtarma sürüyorduysa bu kayıp zaten hesaba katıldı.
                    if t.recover.is_none() || !t.scaled() {
                        t.ssthresh = t.loss_threshold();
                    }
                }
                t.cwnd = MSS;
            }
            t.recover = None;
            if t.retries > 1 {
                // Karşı taraf beklettiklerini atmış olabilir (RFC 2018 8): baştan öğren.
                t.board.clear();
            }
            t.timeout_high = Some(t.snd_max);
            t.dup_acks = 0;
            t.rtt_probe = None;
            match t.state {
                State::SynSent => {
                    let iss = t.iss;
                    t.segment(SYN, iss, &[]);
                }
                State::SynReceived => {
                    let iss = t.iss;
                    t.segment(SYN | ACK, iss, &[]);
                }
                _ => {
                    // Geri dön ve onaylanmamış her şeyi yeniden gönder.
                    t.snd_nxt = t.snd_una;
                    t.fin_sent = false;
                    t.output(now);
                }
            }
        });
    }
    // Kapanmış bağlantılar listeden çıkar (kullanıcı tutuyorsa durumu okunabilir).
    CONNS.lock().retain(|c| c.tcb.lock().state != State::Closed);
}

/// Yoldaki bir ağ `mss`'den büyük bölümleri geçirmiyor (ICMP "paket çok büyük").
pub fn on_too_big(dst: Addr, mss: usize) {
    let now = crate::time::uptime_ms();
    let conns: Vec<_> = CONNS.lock().clone();
    for c in conns {
        c.with(|t| {
            if t.remote.0 == dst && t.state != State::Listen && t.peer_mss > mss {
                t.peer_mss = mss;
                if t.rtx_at.is_some() {
                    t.rtx_at = Some(now); // küçük bölümlerle hemen yeniden gönder
                }
            }
        });
    }
}
