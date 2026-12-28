//! TCP tamponları: sayfa sayfa büyüyen bayt kuyruğu ve sırası bozuk gelen
//! bölümlerin bekletildiği kuyruk.
//!
//! Megabaytlarca bitişik bellek istenmez; bellek veri geldikçe ayrılır,
//! okundukça geri verilir. Ayrılamazsa çekirdek çökmez, çağırana bildirilir.
//!
//! Bu modül yalnızca `alloc` kullanır; ana makinede birim testleriyle de
//! derlenir (tools/hosttest).

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use super::tcpsack::Ranges;
use super::tcpwire::{le, lt};

const CHUNK: usize = 4096;

/// Bayt kuyruğu: sonuncusu dışında hepsi dolu 4 KiB'lık parçalar
#[derive(Default)]
pub struct ByteQueue {
    chunks: VecDeque<Vec<u8>>,
    /// İlk parçanın tüketilmiş baytları
    head: usize,
    len: usize,
}

impl ByteQueue {
    pub const fn new() -> ByteQueue {
        ByteQueue { chunks: VecDeque::new(), head: 0, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Ayrılmış bellek (bayt)
    pub fn mem(&self) -> usize {
        self.chunks.len() * CHUNK
    }

    /// Sona ekler; bellek yetmezse sığan kısmın boyunu döner.
    pub fn push(&mut self, mut data: &[u8]) -> usize {
        let total = data.len();
        while !data.is_empty() {
            if self.chunks.back().is_none_or(|c| c.len() == CHUNK) {
                let mut c = Vec::new();
                if self.chunks.try_reserve(1).is_err() || c.try_reserve_exact(CHUNK).is_err() {
                    break;
                }
                self.chunks.push_back(c);
            }
            let Some(c) = self.chunks.back_mut() else { break };
            let n = data.len().min(CHUNK - c.len());
            c.extend_from_slice(&data[..n]);
            self.len += n;
            data = &data[n..];
        }
        total - data.len()
    }

    /// Baştan `at` bayt sonrasındaki `n` baytın kopyası (kuyrukta kalırlar).
    pub fn copy(&self, at: usize, n: usize) -> Vec<u8> {
        let end = (at + n).min(self.len);
        let mut out = Vec::with_capacity(end.saturating_sub(at));
        let mut pos = self.head + at;
        while pos < self.head + end {
            let c = &self.chunks[pos / CHUNK];
            let from = pos % CHUNK;
            let k = (c.len() - from).min(self.head + end - pos);
            out.extend_from_slice(&c[from..from + k]);
            pos += k;
        }
        out
    }

    /// Baştan `buf`'a sığdığı kadarını alır.
    pub fn pop(&mut self, buf: &mut [u8]) -> usize {
        let mut n = 0;
        while n < buf.len() && self.len > 0 {
            let c = &self.chunks[0][self.head..];
            let k = c.len().min(buf.len() - n);
            buf[n..n + k].copy_from_slice(&c[..k]);
            n += k;
            self.consume(k);
        }
        n
    }

    /// Baştan en çok `n` bayt atar.
    pub fn drop_front(&mut self, n: usize) {
        let mut n = n.min(self.len);
        while n > 0 {
            let k = n.min(self.chunks[0].len() - self.head);
            self.consume(k);
            n -= k;
        }
    }

    /// İlk parçadan `k` bayt tüketir; biten parçayı geri verir. Kuyruk
    /// boşalırsa tek parça saklanır (küçük iletilerde sürekli ayırma olmasın).
    fn consume(&mut self, k: usize) {
        self.head += k;
        self.len -= k;
        if self.head == self.chunks[0].len() {
            self.head = 0;
            if self.chunks.len() > 1 {
                self.chunks.pop_front();
            } else {
                self.chunks[0].clear();
            }
        }
    }

    pub fn clear(&mut self) {
        *self = ByteQueue::new();
    }
}

/// Sırası bozuk gelen bölümler, sıra numarasına göre dizili
#[derive(Default)]
pub struct Reorder {
    q: VecDeque<(u32, Vec<u8>)>,
    bytes: usize,
    /// Bekleyenlerin kapladığı aralıklar ve son gelen bölüm (SACK için)
    ranges: Ranges,
    recent: u32,
}

impl Reorder {
    pub const fn new() -> Reorder {
        Reorder { q: VecDeque::new(), bytes: 0, ranges: Ranges::new(), recent: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }

    /// Tutulan bellek (ayırıcının 2'nin kuvvetine yuvarlaması ve kayıtlar dahil)
    pub fn mem(&self) -> usize {
        2 * self.bytes + self.q.len() * 32
    }

    /// `rcv_nxt`'ten sonraki bir bölümü saklar. Pencereyi (`room`) aşan, toplamı
    /// pencereden çok yapan ya da zaten bekleyen bölüm alınmaz. Minik bölümler
    /// belleği kayıtlarla doldurmasın diye sayıları da pencereyle sınırlıdır.
    pub fn insert(&mut self, rcv_nxt: u32, room: usize, seq: u32, data: &[u8]) -> bool {
        let off = seq.wrapping_sub(rcv_nxt) as usize;
        if off + data.len() > room || self.bytes + data.len() > room || self.q.len() >= 64 + room / 256 {
            return false;
        }
        // Bölümler çoğunlukla sırayla gelir: yeri sondan ara.
        let mut at = self.q.len();
        while at > 0 && lt(seq, self.q[at - 1].0) {
            at -= 1;
        }
        if at > 0 && self.q[at - 1].0 == seq {
            return false;
        }
        self.bytes += data.len();
        self.q.insert(at, (seq, data.to_vec()));
        self.ranges.insert(seq, seq.wrapping_add(data.len() as u32));
        self.recent = seq;
        true
    }

    /// Boşluğu `rcv_nxt`'e dek dolmuş ilk bölümü çıkarır; önceden alınmış
    /// başlangıcının boyuyla döner (bölümün tümünden büyük olabilir).
    pub fn pop_ready(&mut self, rcv_nxt: u32) -> Option<(usize, Vec<u8>)> {
        if !le(self.q.front()?.0, rcv_nxt) {
            return None;
        }
        let (seq, d) = self.q.pop_front()?;
        self.bytes -= d.len();
        Some((rcv_nxt.wrapping_sub(seq) as usize, d))
    }

    /// Karşı tarafa bildirilecek seçmeli onay blokları
    pub fn sack_blocks(&mut self, rcv_nxt: u32) -> Vec<(u32, u32)> {
        if self.q.is_empty() {
            self.ranges.clear();
        }
        self.ranges.trim(rcv_nxt);
        self.ranges.blocks(self.recent)
    }

    pub fn clear(&mut self) {
        *self = Reorder::new();
    }
}
