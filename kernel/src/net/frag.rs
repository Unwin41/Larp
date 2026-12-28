//! IPv4 ve IPv6 parça birleştirme (RFC 791 / RFC 815 / RFC 8200).
//!
//! Bu modül yalnızca `alloc` kullanır; ana makinede birim testleriyle de
//! derlenir (tools/hosttest).

use alloc::vec::Vec;

use larp_abi::net::Addr;

/// Birleştirilmiş paketin en büyük yük boyu (65535 − 20 bayt başlık)
pub const MAX_PAYLOAD: usize = 65515;
/// Aynı anda birleştirilen en çok paket
const MAX_ENTRIES: usize = 16;
/// Tamamlanmayan paketin bekleme süresi (ms)
pub const TIMEOUT_MS: u64 = 15_000;

/// Paket kimliği: (kaynak, hedef, IP kimliği, protokol)
pub type Key = (Addr, Addr, u32, u8);

struct Entry {
    key: Key,
    data: Vec<u8>,
    /// Alınan aralıklar [başlangıç, bitiş), sıralı ve birleşik
    have: Vec<(usize, usize)>,
    /// Son parça geldiyse toplam yük boyu
    total: Option<usize>,
    born: u64,
}

impl Entry {
    fn add_range(&mut self, start: usize, end: usize) {
        self.have.push((start, end));
        self.have.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(self.have.len());
        for &(s, e) in &self.have {
            match merged.last_mut() {
                Some(last) if s <= last.1 => last.1 = last.1.max(e),
                _ => merged.push((s, e)),
            }
        }
        self.have = merged;
    }

    fn complete(&self) -> bool {
        matches!(self.total, Some(t) if self.have.len() == 1 && self.have[0] == (0, t))
    }
}

#[derive(Default)]
pub struct Reassembler {
    entries: Vec<Entry>,
}

impl Reassembler {
    pub const fn new() -> Reassembler {
        Reassembler { entries: Vec::new() }
    }

    /// Bir parça ekler. `offset` bayt cinsindendir (8'in katı), `more` MF
    /// bayrağıdır. Paket tamamlandıysa birleşik yükü döner.
    pub fn add(&mut self, key: Key, offset: usize, more: bool, payload: &[u8], now: u64) -> Option<Vec<u8>> {
        let end = offset + payload.len();
        if end > MAX_PAYLOAD || (more && payload.len() % 8 != 0) {
            return None;
        }
        let i = match self.entries.iter().position(|e| e.key == key) {
            Some(i) => i,
            None => {
                if self.entries.len() >= MAX_ENTRIES {
                    // En eskisini at.
                    let oldest = (0..self.entries.len()).min_by_key(|&i| self.entries[i].born)?;
                    self.entries.swap_remove(oldest);
                }
                self.entries.push(Entry { key, data: Vec::new(), have: Vec::new(), total: None, born: now });
                self.entries.len() - 1
            }
        };
        let e = &mut self.entries[i];
        if !more {
            // Son parça toplam boyu belirler; çelişen bilgi paketi geçersiz kılar.
            if e.total.is_some_and(|t| t != end) || e.have.last().is_some_and(|&(_, he)| he > end) {
                self.entries.swap_remove(i);
                return None;
            }
            e.total = Some(end);
        } else if e.total.is_some_and(|t| end > t) {
            self.entries.swap_remove(i);
            return None;
        }
        if e.data.len() < end {
            e.data.resize(end, 0);
        }
        e.data[offset..end].copy_from_slice(payload);
        e.add_range(offset, end);
        if e.complete() {
            let mut e = self.entries.swap_remove(i);
            let t = e.total.unwrap_or(0);
            e.data.truncate(t);
            return Some(e.data);
        }
        None
    }

    /// Süresi dolanları atar.
    pub fn expire(&mut self, now: u64) {
        self.entries.retain(|e| now.saturating_sub(e.born) < TIMEOUT_MS);
    }

    pub fn pending(&self) -> usize {
        self.entries.len()
    }
}

/// Yükü en çok `mtu_payload` baytlık parçalara böler: (offset, more, aralık).
/// `mtu_payload` 8'in katına yuvarlanır.
pub fn split(len: usize, mtu_payload: usize) -> Vec<(usize, bool, core::ops::Range<usize>)> {
    let chunk = (mtu_payload / 8 * 8).max(8);
    let mut out = Vec::new();
    let mut off = 0;
    while off < len || (len == 0 && out.is_empty()) {
        let end = (off + chunk).min(len);
        out.push((off, end < len, off..end));
        if end == off {
            break;
        }
        off = end;
    }
    out
}
