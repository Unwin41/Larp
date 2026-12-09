//! TCP: bağlantı kurma (istemci ve sunucu), güvenilir sıralı veri aktarımı,
//! yeniden gönderim (üstel geri çekilme), akış denetimi (pencere) ve kapanış.
//!
//! - Sırası bozuk gelen bölümler bekletilir, boşluk dolunca sıraya eklenir.
//! - Gecikmeli ACK: tam boy bölümlerde iki bölümde bir (en geç 40 ms) onay.
//! - Nagle: onaylanmamış veri varken küçük bölümler biriktirilir.
//! - Tıkanıklık denetimi: NewReno (yavaş başlangıç, tıkanıklıktan kaçınma,
//!   üç yinelenen ACK'te hızlı yeniden gönderim ve hızlı kurtarma).
//! - Yeniden gönderim süresi RFC 6298'e göre ölçülen RTT'den hesaplanır.
//! Seçenek olarak yalnızca MSS kullanılır.
//!
//! Kilit kuralı: bir bağlantının kilidi tutulurken paket gönderilmez ve
//! bekleyenler uyandırılmaz; bunlar kilit bırakıldıktan sonra yapılır
//! (`TcpSocket::with`).

use alloc::collections::VecDeque;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU16, Ordering};

use larp_abi::errno::*;

use super::{Ip, ip, transport_checksum};
use crate::fs::KResult;
use crate::sync::{IrqMutex, WaitQueue};

const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const PSH: u8 = 8;
const ACK: u8 = 16;

const MSS: usize = 1460;
const RECV_CAP: usize = 64 * 1024;
const SEND_CAP: usize = 64 * 1024;
const RTO_INIT: u64 = 1000;
const RTO_MIN: u64 = 200;
const RTO_MAX: u64 = 16_000;
const DELAYED_ACK_MS: u64 = 40;
/// Başlangıç tıkanıklık penceresi (RFC 6928: 10 bölüm)
const INIT_CWND: usize = 10 * MSS;
const MAX_RETRIES: u32 = 8;
const TIME_WAIT_MS: u64 = 2000;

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

fn lt(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

fn le(a: u32, b: u32) -> bool {
    a == b || lt(a, b)
}

pub struct Tcb {
    pub state: State,
    pub local: (Ip, u16),
    pub remote: (Ip, u16),
    iss: u32,
    snd_una: u32,
    snd_nxt: u32,
    snd_wnd: u32,
    rcv_nxt: u32,
    send_buf: VecDeque<u8>,
    fin_queued: bool,
    fin_sent: bool,
    recv_buf: VecDeque<u8>,
    peer_fin: bool,
    error: Option<isize>,
    rto: u64,
    rtx_at: Option<u64>,
    retries: u32,
    tw_until: u64,
    peer_mss: usize,
    dup_acks: u32,
    /// Sırası bozuk gelen bölümler: (sıra numarası, veri)
    ooo: Vec<(u32, Vec<u8>)>,
    /// Onaylanmamış tam boy bölüm sayısı ve gecikmeli ACK'in son anı
    ack_pending: u32,
    ack_due: Option<u64>,
    /// Tıkanıklık penceresi ve eşiği (bayt)
    cwnd: usize,
    ssthresh: usize,
    /// Hızlı kurtarmadaysa, kurtarmanın bittiği sıra numarası
    recover: Option<u32>,
    /// RTT ölçümü (ms): düzleştirilmiş RTT, sapma, ölçülen bölüm (bitiş sırası, gönderim anı)
    srtt: Option<u64>,
    rttvar: u64,
    rtt_probe: Option<(u32, u64)>,
    accept_q: VecDeque<Arc<TcpSocket>>,
    backlog: usize,
    listener: Option<Weak<TcpSocket>>,
    // Kilit bırakılınca yapılacaklar
    outq: Vec<(Ip, Vec<u8>)>,
    close_after: Vec<Arc<TcpSocket>>,
    wake: bool,
    wake_listener: Option<Arc<TcpSocket>>,
    new_conns: Vec<Arc<TcpSocket>>,
}

impl Tcb {
    fn new(state: State, local: (Ip, u16), remote: (Ip, u16)) -> Tcb {
        let iss = new_iss();
        Tcb {
            state,
            local,
            remote,
            iss,
            snd_una: iss,
            snd_nxt: iss,
            snd_wnd: MSS as u32,
            rcv_nxt: 0,
            send_buf: VecDeque::new(),
            fin_queued: false,
            fin_sent: false,
            recv_buf: VecDeque::new(),
            peer_fin: false,
            error: None,
            rto: RTO_INIT,
            rtx_at: None,
            retries: 0,
            tw_until: 0,
            peer_mss: 536,
            dup_acks: 0,
            ooo: Vec::new(),
            ack_pending: 0,
            ack_due: None,
            cwnd: INIT_CWND,
            ssthresh: usize::MAX,
            recover: None,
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

    fn window(&self) -> u16 {
        (RECV_CAP - self.recv_buf.len()).min(65535) as u16
    }

    fn segment(&mut self, flags: u8, seq: u32, data: &[u8]) {
        if flags & ACK != 0 {
            // Her ACK'li bölüm bekleyen onayı da taşır.
            self.ack_pending = 0;
            self.ack_due = None;
        }
        let opts: &[u8] = if flags & SYN != 0 { &[2, 4, (MSS >> 8) as u8, MSS as u8] } else { &[] };
        let ack = if flags & ACK != 0 { self.rcv_nxt } else { 0 };
        let s = build(self.local, self.remote, seq, ack, flags, self.window(), opts, data);
        self.outq.push((self.remote.0, s));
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
        let n = self.send_buf.len().min(self.peer_mss.min(MSS));
        let seq = self.snd_una;
        if n > 0 {
            let data: Vec<u8> = self.send_buf.range(..n).copied().collect();
            self.segment(ACK | PSH, seq, &data);
        } else if self.fin_sent {
            self.segment(FIN | ACK, seq, &[]);
        }
        self.rtt_probe = None; // Karn: yeniden gönderilen bölümden RTT ölçülmez
    }

    /// Gelen sıralı veriyi alır, ardından bekleyen sırası bozuk bölümlerden
    /// boşluğu dolanları ekler.
    fn take_data(&mut self, seq: u32, data: &[u8]) -> bool {
        let mut accepted = false;
        // Önceden alınmış kısmı atla.
        let skip = self.rcv_nxt.wrapping_sub(seq) as usize;
        if le(seq, self.rcv_nxt) && skip < data.len() {
            let d = &data[skip..];
            let room = RECV_CAP - self.recv_buf.len();
            let n = d.len().min(room);
            self.recv_buf.extend(&d[..n]);
            self.rcv_nxt = self.rcv_nxt.wrapping_add(n as u32);
            accepted = n > 0;
        } else if lt(self.rcv_nxt, seq) && !data.is_empty() {
            // Sırası bozuk: pencere içindeyse sakla.
            let off = seq.wrapping_sub(self.rcv_nxt) as usize;
            let stored: usize = self.ooo.iter().map(|(_, d)| d.len()).sum();
            let room = RECV_CAP - self.recv_buf.len();
            if off + data.len() <= room && stored + data.len() <= room && !self.ooo.iter().any(|(s, _)| *s == seq) {
                let at = self.ooo.iter().position(|(s, _)| lt(seq, *s)).unwrap_or(self.ooo.len());
                self.ooo.insert(at, (seq, data.to_vec()));
            }
            return false;
        }
        // Boşluk dolduysa bekleyenleri ekle.
        while let Some(i) = self.ooo.iter().position(|(s, d)| le(*s, self.rcv_nxt) && lt(self.rcv_nxt, s.wrapping_add(d.len() as u32)) || le(s.wrapping_add(d.len() as u32), self.rcv_nxt)) {
            let (s, d) = self.ooo.remove(i);
            let skip = self.rcv_nxt.wrapping_sub(s) as usize;
            if skip < d.len() {
                let room = RECV_CAP - self.recv_buf.len();
                let n = (d.len() - skip).min(room);
                self.recv_buf.extend(&d[skip..skip + n]);
                self.rcv_nxt = self.rcv_nxt.wrapping_add(n as u32);
                accepted = true;
            }
        }
        accepted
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
        loop {
            let in_flight = self.snd_nxt.wrapping_sub(self.snd_una) as usize;
            let sent_data = in_flight - self.fin_sent as usize;
            let unsent = self.send_buf.len().saturating_sub(sent_data);
            if unsent > 0 && !self.fin_sent {
                let wnd = (self.snd_wnd as usize).min(self.cwnd);
                let mut avail = wnd.saturating_sub(in_flight);
                if avail == 0 {
                    if in_flight > 0 {
                        break;
                    }
                    avail = 1; // sıfır pencere yoklaması
                }
                let seg = self.peer_mss.min(MSS);
                let n = unsent.min(avail).min(seg);
                // Nagle: onaylanmamış veri varken tam boy olmayan bölümü beklet
                // (kapanış sırasında bekletme).
                if n < seg && in_flight > 0 && !self.fin_queued && n == unsent {
                    break;
                }
                let data: Vec<u8> = self.send_buf.range(sent_data..sent_data + n).copied().collect();
                let seq = self.snd_nxt;
                let flags = if n == unsent { ACK | PSH } else { ACK };
                self.segment(flags, seq, &data);
                self.snd_nxt = self.snd_nxt.wrapping_add(n as u32);
                if self.rtt_probe.is_none() {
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
fn build(local: (Ip, u16), remote: (Ip, u16), seq: u32, ack: u32, flags: u8, wnd: u16, opts: &[u8], data: &[u8]) -> Vec<u8> {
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
    let c = transport_checksum(local.0, remote.0, ip::TCP, &s);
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
        let out = core::mem::take(&mut t.outq);
        let wake = core::mem::take(&mut t.wake);
        let wl = t.wake_listener.take();
        let conns = core::mem::take(&mut t.new_conns);
        let close_after = core::mem::take(&mut t.close_after);
        let tx = if out.is_empty() { None } else { Some(self.tx.lock()) };
        drop(t);
        for (dst, s) in out {
            let _ = ip::send(dst, ip::TCP, &s);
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

    pub fn endpoints(&self) -> ((Ip, u16), (Ip, u16)) {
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
                let before_free = RECV_CAP - t.recv_buf.len();
                while n < buf.len() {
                    match t.recv_buf.pop_front() {
                        Some(b) => {
                            buf[n] = b;
                            n += 1;
                        }
                        None => break,
                    }
                }
                // Pencere çok daraldıysa açıldığını bildir.
                if before_free < 2 * MSS && matches!(t.state, State::Established | State::FinWait1 | State::FinWait2) {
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
                t.send_buf.len() < SEND_CAP || nonblock
            });
            if let Some(e) = err {
                return if written > 0 { Ok(written) } else { Err(e) };
            }
            if !ok {
                return if written > 0 { Ok(written) } else { Err(EINTR) };
            }
            let now = crate::time::uptime_ms();
            let n = self.with(|t| {
                let n = (SEND_CAP - t.send_buf.len()).min(data.len() - written);
                t.send_buf.extend(&data[written..written + n]);
                t.output(now);
                n
            });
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
        if matches!(t.state, State::Established | State::CloseWait) && t.send_buf.len() < SEND_CAP {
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
pub fn connect(dst: Ip, dport: u16, wq: Arc<WaitQueue>) -> KResult<Arc<TcpSocket>> {
    let src = ip::source_for(dst).ok_or(ENETUNREACH)?;
    let mut t = Tcb::new(State::SynSent, (src, ephemeral()), (dst, dport));
    t.snd_nxt = t.iss.wrapping_add(1);
    let sock = TcpSocket::new(t, wq);
    CONNS.lock().push(sock.clone());
    let now = crate::time::uptime_ms();
    sock.with(|t| {
        let iss = t.iss;
        t.segment(SYN, iss, &[]);
        t.rtx_at = Some(now + t.rto);
    });
    let ok = sock.wq.wait_until(|| sock.tcb.lock().state != State::SynSent);
    let t = sock.tcb.lock();
    match t.state {
        State::Established | State::CloseWait => {
            drop(t);
            Ok(sock)
        }
        State::SynSent if !ok => {
            drop(t);
            sock.close();
            Err(EINTR)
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
    let mut t = Tcb::new(State::Listen, ([0; 4], port), ([0; 4], 0));
    t.backlog = backlog.clamp(1, 64);
    let sock = TcpSocket::new(t, wq);
    CONNS.lock().push(sock.clone());
    Ok(sock)
}

/// Bağlantı listesi (netstat için): (yerel, uzak, durum)
pub fn list() -> Vec<((Ip, u16), (Ip, u16), State)> {
    let conns: Vec<Arc<TcpSocket>> = CONNS.lock().clone();
    conns.iter().map(|c| {
        let t = c.tcb.lock();
        (t.local, t.remote, t.state)
    }).collect()
}

fn send_reset(local: (Ip, u16), remote: (Ip, u16), seq: u32, ack: u32, flags: u8, len: usize) {
    let s = if flags & ACK != 0 {
        build(local, remote, ack, 0, RST, 0, &[], &[])
    } else {
        let a = seq.wrapping_add(len as u32).wrapping_add((flags & (SYN | FIN) != 0) as u32);
        build(local, remote, 0, a, RST | ACK, 0, &[], &[])
    };
    let _ = ip::send(remote.0, ip::TCP, &s);
}

pub fn handle(src: Ip, dst: Ip, p: &[u8]) {
    if p.len() < 20 || transport_checksum(src, dst, ip::TCP, p) != 0 {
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
    let mut mss = 536;
    let mut i = 20;
    while i < off {
        match p[i] {
            0 => break,
            1 => i += 1,
            kind => {
                let len = *p.get(i + 1).unwrap_or(&0) as usize;
                if len < 2 || i + len > off {
                    break;
                }
                if kind == 2 && len == 4 {
                    mss = u16::from_be_bytes([p[i + 2], p[i + 3]]) as usize;
                }
                i += len;
            }
        }
    }
    let data = &p[off..];

    let sock = {
        let conns = CONNS.lock();
        let exact = conns.iter().find(|c| {
            let t = c.tcb.lock();
            t.state != State::Listen && t.state != State::Closed && t.local.1 == dport && t.remote == (src, sport)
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
    sock.with(|t| segment_arrives(t, &me, now, src, dst, sport, dport, seq, ack, flags, wnd, mss, data));
}

#[allow(clippy::too_many_arguments)]
fn segment_arrives(
    t: &mut Tcb,
    me: &Arc<TcpSocket>,
    now: u64,
    src: Ip,
    dst: Ip,
    sport: u16,
    dport: u16,
    seq: u32,
    ack: u32,
    flags: u8,
    wnd: u32,
    mss: usize,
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
                t.outq.push((src, s));
                return;
            }
            if flags & SYN == 0 || t.accept_q.len() >= t.backlog {
                return;
            }
            let mut c = Tcb::new(State::SynReceived, (dst, dport), (src, sport));
            c.rcv_nxt = seq.wrapping_add(1);
            c.snd_nxt = c.iss.wrapping_add(1);
            c.snd_wnd = wnd;
            c.peer_mss = mss;
            c.listener = Some(Arc::downgrade(me));
            let iss = c.iss;
            c.segment(SYN | ACK, iss, &[]);
            c.rtx_at = Some(now + c.rto);
            // SYN-ACK'i dinleyicinin kuyruğundan gönder (aynı uzak uç).
            t.outq.extend(c.outq.drain(..));
            let child = TcpSocket::new(c, Arc::new(WaitQueue::new()));
            t.new_conns.push(child);
        }
        State::SynSent => {
            if flags & ACK != 0 && ack != t.iss.wrapping_add(1) {
                if flags & RST == 0 {
                    let s = build(t.local, t.remote, ack, 0, RST, 0, &[], &[]);
                    t.outq.push((t.remote.0, s));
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
                t.rcv_nxt = seq.wrapping_add(1);
                t.snd_una = ack;
                t.snd_wnd = wnd;
                t.peer_mss = mss;
                t.state = State::Established;
                t.rtx_at = None;
                t.retries = 0;
                t.rto = RTO_INIT;
                t.send_ack();
                t.wake = true;
            }
        }
        _ => {
            // Sıra numarası kabul edilebilir mi (kabaca: beklenen ya da pencere içinde)
            let acceptable = seq == t.rcv_nxt
                || (le(t.rcv_nxt, seq) && lt(seq, t.rcv_nxt.wrapping_add(RECV_CAP as u32)))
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
                    t.outq.push((t.remote.0, s));
                    return;
                }
                t.state = State::Established;
                t.snd_una = ack;
                t.snd_wnd = wnd;
                t.rtx_at = None;
                t.retries = 0;
                if let Some(l) = t.listener.take().and_then(|w| w.upgrade()) {
                    l.tcb.lock().accept_q.push_back(me.clone());
                    t.wake_listener = Some(l);
                }
            }
            // ACK işleme
            if lt(t.snd_una, ack) && le(ack, t.snd_nxt) {
                let acked = ack.wrapping_sub(t.snd_una) as usize;
                let data_acked = acked.min(t.send_buf.len());
                t.send_buf.drain(..data_acked);
                t.snd_una = ack;
                t.retries = 0;
                if let Some((end, at)) = t.rtt_probe
                    && le(end, ack)
                {
                    t.rtt_sample(now.saturating_sub(at).max(1));
                    t.rtt_probe = None;
                }
                t.rto = t.base_rto();
                t.rtx_at = if t.snd_una != t.snd_nxt { Some(now + t.rto) } else { None };
                t.dup_acks = 0;
                // Tıkanıklık denetimi (NewReno)
                match t.recover {
                    Some(r) if lt(ack, r) => {
                        // Kısmi ACK: sıradaki kayıp bölümü hemen gönder, pencereyi daralt.
                        t.retransmit_first();
                        t.cwnd = t.cwnd.saturating_sub(acked).max(MSS) + MSS;
                    }
                    Some(_) => {
                        t.recover = None;
                        t.cwnd = t.ssthresh;
                    }
                    None if t.cwnd < t.ssthresh => t.cwnd += acked.min(MSS),
                    None => t.cwnd += (MSS * MSS / t.cwnd).max(1),
                }
                t.cwnd = t.cwnd.min(4 * SEND_CAP);
                t.wake = true;
            } else if ack == t.snd_una && data.is_empty() && flags & FIN == 0 && wnd == t.snd_wnd && t.snd_nxt != t.snd_una {
                // Yinelenen ACK: karşı taraf bir bölümü kaçırdı.
                t.dup_acks += 1;
                if t.dup_acks == 3 && t.recover.is_none() {
                    // Hızlı yeniden gönderim + hızlı kurtarma
                    t.ssthresh = (t.flight() / 2).max(2 * MSS);
                    t.recover = Some(t.snd_nxt);
                    t.retransmit_first();
                    t.cwnd = t.ssthresh + 3 * MSS;
                    t.rtx_at = Some(now + t.rto);
                } else if t.dup_acks > 3 && t.recover.is_some() {
                    t.cwnd += MSS; // her yinelenen ACK bir bölümün ağdan çıktığını gösterir
                }
            }
            if le(t.snd_una, ack) {
                t.snd_wnd = wnd;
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
                    }
                }
                if in_order && t.ooo.is_empty() && data.len() >= MSS && flags & FIN == 0 {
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
pub fn on_unreachable(sport: u16, dst: Ip, dport: u16, err: isize) {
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
            // Zaman aşımı: tıkanıklık penceresi bir bölüme iner.
            t.ssthresh = (t.flight() / 2).max(2 * MSS);
            t.cwnd = MSS;
            t.recover = None;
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
