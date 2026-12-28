//! Bit akışı ve ön ek (Huffman) kodları: Brotli ve WebP çözücüleri paylaşır.

use crate::deflate::{Error, Result};
use crate::dil;
use alloc::vec;
use alloc::vec::Vec;

/// En düşük bitten okuyan akış
pub struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, pos: 0, acc: 0, n: 0 }
    }

    /// En az 32 bit hazırlar (veri bittiyse sıfırlarla)
    #[inline]
    pub fn fill(&mut self) {
        while self.n <= 56 {
            let b = self.data.get(self.pos).copied().unwrap_or(0);
            self.pos += 1;
            self.acc |= (b as u64) << self.n;
            self.n += 8;
        }
    }

    #[inline]
    pub fn peek(&mut self) -> u64 {
        if self.n < 32 {
            self.fill();
        }
        self.acc
    }

    #[inline]
    pub fn skip(&mut self, n: u32) {
        self.acc >>= n;
        self.n -= n;
    }

    #[inline]
    pub fn get(&mut self, n: u32) -> usize {
        let v = self.peek() & ((1u64 << n) - 1);
        self.skip(n);
        v as usize
    }

    /// Verinin sonu aşıldı mı (sonradan eklenen sıfırlar okundu)?
    pub fn over(&self) -> bool {
        self.pos - self.n as usize / 8 > self.data.len()
    }

    /// Bayt sınırına ilerler; atlanan bitler sıfır olmalı
    pub fn align(&mut self) -> Result<()> {
        let k = self.n % 8;
        if self.get(k) != 0 {
            return Err(Error::Corrupt(dil!("dolgu bitleri", "padding bits")));
        }
        Ok(())
    }

    /// Sınırdaki okuyucudan ham bayt
    pub fn bytes(&mut self, n: usize) -> Result<&[u8]> {
        let at = self.pos - self.n as usize / 8;
        (self.pos, self.acc, self.n) = (at.saturating_add(n), 0, 0);
        self.data.get(at..self.pos).ok_or(Error::Truncated)
    }
}

const ROOT: u32 = 9;

/// Ön ek kodu: ilk 9 bit tablodan, uzunlar tek tek
#[derive(Clone)]
pub struct Code {
    /// uzunluk << 12 | simge; uzunluk 15'ten büyükse uzun yola gidilir
    table: Vec<u16>,
    /// Her uzunluktaki kod sayısı ve sıralı simgeler
    count: [u16; 16],
    symbols: Vec<u16>,
}

impl Code {
    pub fn new(lengths: &[u8]) -> Code {
        let mut count = [0u16; 16];
        for &l in lengths {
            count[l as usize] += 1;
        }
        count[0] = 0;
        let mut at = [0u16; 16];
        for i in 1..16 {
            at[i] = at[i - 1] + count[i - 1];
        }
        let mut symbols = vec![0; count.iter().sum::<u16>() as usize];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[at[l as usize] as usize] = s as u16;
                at[l as usize] += 1;
            }
        }
        let mut c = Code { table: Vec::new(), count, symbols };
        c.table = vec![0xf000; 1 << ROOT];
        if c.symbols.len() == 1 {
            // Tek simge hiç bit tutmaz
            c.table.fill(c.symbols[0]);
            return c;
        }
        let (mut code, mut k) = (0u32, 0);
        for l in 1..=ROOT {
            for _ in 0..count[l as usize] {
                let mut i = (code.reverse_bits() >> (32 - l)) as usize;
                while i < 1 << ROOT {
                    c.table[i] = (l as u16) << 12 | c.symbols[k];
                    i += 1 << l;
                }
                code += 1;
                k += 1;
            }
            code <<= 1;
        }
        c
    }

    pub fn single(s: u16) -> Code {
        Code { table: vec![s; 1 << ROOT], count: [0; 16], symbols: vec![s] }
    }

    #[inline]
    pub fn read(&self, b: &mut Bits) -> usize {
        let v = b.peek();
        let e = self.table[v as usize & ((1 << ROOT) - 1)];
        if e < 0xf000 {
            b.skip(e as u32 >> 12);
            return e as usize & 0xfff;
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for l in 1..16 {
            code |= (v >> (l - 1) & 1) as i32;
            let n = self.count[l] as i32;
            if code - first < n {
                b.skip(l as u32);
                return self.symbols[(index + code - first) as usize] as usize;
            }
            index += n;
            first = (first + n) << 1;
            code <<= 1;
        }
        // Kodlar tam doludur; buraya gelinmez
        b.skip(15);
        0
    }
}
