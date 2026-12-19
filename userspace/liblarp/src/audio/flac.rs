//! FLAC (RFC 9639): STREAMINFO, sabit / kelimesi kelimesine / sabit öngörülü /
//! LPC alt çerçeveler, Rice kalıntıları (kaçış dahil), kanal ilişkisizleştirme
//! (sol/yan, yan/sağ, orta/yan), boşa harcanan bitler, 4-32 bit örnekler.
//! Çerçeve başlığı CRC-8 ve çerçeve CRC-16 denetlenir.

use alloc::vec::Vec;

use super::{Error, Info, Source};

struct Bits<'a> {
    d: &'a [u8],
    /// Bit konumu
    pos: usize,
}

impl Bits<'_> {
    fn bits(&mut self, n: u32) -> Result<u64, Error> {
        if n == 0 {
            return Ok(0);
        }
        if self.pos + n as usize > self.d.len() * 8 {
            return Err(Error::Corrupt("veri bitti"));
        }
        let mut v = 0u64;
        let mut left = n;
        while left > 0 {
            let byte = self.d[self.pos / 8];
            let off = (self.pos % 8) as u32;
            let take = (8 - off).min(left);
            let chunk = (byte >> (8 - off - take)) & ((1u16 << take) - 1) as u8;
            v = (v << take) | chunk as u64;
            self.pos += take as usize;
            left -= take;
        }
        Ok(v)
    }
    fn signed(&mut self, n: u32) -> Result<i64, Error> {
        let v = self.bits(n)?;
        if n == 0 {
            return Ok(0);
        }
        Ok(((v << (64 - n)) as i64) >> (64 - n))
    }
    fn unary(&mut self) -> Result<u32, Error> {
        let mut n = 0;
        loop {
            if self.pos >= self.d.len() * 8 {
                return Err(Error::Corrupt("veri bitti"));
            }
            // Bayt hizalıysa ve bayt sıfırsa 8 bit birden atla
            if self.pos % 8 == 0 && self.d[self.pos / 8] == 0 {
                self.pos += 8;
                n += 8;
                if n > 1 << 20 {
                    return Err(Error::Corrupt("tekli kod çok uzun"));
                }
                continue;
            }
            if self.bits(1)? == 1 {
                return Ok(n);
            }
            n += 1;
        }
    }
    fn align(&mut self) {
        self.pos = self.pos.div_ceil(8) * 8;
    }
}

fn crc8(d: &[u8]) -> u8 {
    let mut c = 0u8;
    for &b in d {
        c ^= b;
        for _ in 0..8 {
            c = if c & 0x80 != 0 { (c << 1) ^ 0x07 } else { c << 1 };
        }
    }
    c
}

fn crc16(d: &[u8]) -> u16 {
    let mut c = 0u16;
    for &b in d {
        c ^= (b as u16) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { (c << 1) ^ 0x8005 } else { c << 1 };
        }
    }
    c
}

pub struct Decoder<'a> {
    d: &'a [u8],
    info: Info,
    /// İlk çerçevenin bayt konumu
    start: usize,
    pos: usize,
}

struct Header {
    block: usize,
    channels: usize,
    assign: u8,
    bits: u32,
    len: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(d: &'a [u8]) -> Result<Decoder<'a>, Error> {
        if !d.starts_with(b"fLaC") {
            return Err(Error::Format);
        }
        let mut i = 4;
        let mut info: Option<Info> = None;
        loop {
            let h = d.get(i..i + 4).ok_or(Error::Corrupt("üst veri kesik"))?;
            let last = h[0] & 0x80 != 0;
            let ty = h[0] & 0x7f;
            let len = (h[1] as usize) << 16 | (h[2] as usize) << 8 | h[3] as usize;
            let body = d.get(i + 4..i + 4 + len).ok_or(Error::Corrupt("üst veri kesik"))?;
            if ty == 0 {
                if len < 34 {
                    return Err(Error::Corrupt("STREAMINFO kısa"));
                }
                let mut b = Bits { d: &body[10..18], pos: 0 };
                let rate = b.bits(20)? as u32;
                let channels = b.bits(3)? as usize + 1;
                let bits = b.bits(5)? as u32 + 1;
                let frames = b.bits(36)?;
                if rate == 0 || bits < 4 {
                    return Err(Error::Corrupt("STREAMINFO"));
                }
                info = Some(Info { rate, channels, bits, frames });
            }
            i += 4 + len;
            if last {
                break;
            }
        }
        let info = info.ok_or(Error::Corrupt("STREAMINFO yok"))?;
        Ok(Decoder { d, info, start: i, pos: i })
    }

    /// `p` konumunda geçerli bir çerçeve başlığı varsa onu çözer
    fn header(&self, p: usize) -> Result<Header, Error> {
        let d = self.d;
        let bad = Error::Corrupt("çerçeve başlığı");
        if d.get(p) != Some(&0xff) || d.get(p + 1).is_none_or(|b| b & 0xfe != 0xf8) {
            return Err(bad);
        }
        let b2 = *d.get(p + 2).ok_or(bad)?;
        let b3 = *d.get(p + 3).ok_or(bad)?;
        let (bs_code, sr_code) = (b2 >> 4, b2 & 15);
        let (assign, ss_code) = (b3 >> 4, (b3 >> 1) & 7);
        if bs_code == 0 || sr_code == 15 || assign > 10 || ss_code == 3 {
            return Err(bad);
        }
        // UTF-8 benzeri çerçeve/örnek numarası
        let mut i = p + 4;
        let first = *d.get(i).ok_or(bad)?;
        let extra = match first.leading_ones() {
            0 => 0,
            2..=7 => first.leading_ones() as usize - 1,
            _ => return Err(bad),
        };
        i += 1 + extra;
        let mut block = match bs_code {
            1 => 192,
            2..=5 => 576 << (bs_code - 2),
            8..=15 => 256 << (bs_code - 8),
            _ => 0,
        };
        if bs_code == 6 {
            block = *d.get(i).ok_or(bad)? as usize + 1;
            i += 1;
        } else if bs_code == 7 {
            block = ((*d.get(i).ok_or(bad)? as usize) << 8 | *d.get(i + 1).ok_or(bad)? as usize) + 1;
            i += 2;
        }
        i += match sr_code {
            12 => 1,
            13 | 14 => 2,
            _ => 0,
        };
        let crc = *d.get(i).ok_or(bad)?;
        if crc8(&d[p..i]) != crc {
            return Err(bad);
        }
        let bits = match ss_code {
            0 => self.info.bits,
            1 => 8,
            2 => 12,
            4 => 16,
            5 => 20,
            6 => 24,
            _ => 32,
        };
        let channels = if assign < 8 { assign as usize + 1 } else { 2 };
        Ok(Header { block, channels, assign, bits, len: i + 1 - p })
    }

    fn residual(b: &mut Bits, block: usize, order: usize, out: &mut [i64]) -> Result<(), Error> {
        let method = b.bits(2)?;
        if method > 1 {
            return Err(Error::Corrupt("kalıntı kodlaması"));
        }
        let (pbits, escape) = if method == 0 { (4, 15) } else { (5, 31) };
        let porder = b.bits(4)? as u32;
        let parts = 1usize << porder;
        if block % parts != 0 || (block >> porder) < order {
            return Err(Error::Corrupt("bölüm düzeni"));
        }
        let mut i = order;
        for p in 0..parts {
            let n = if p == 0 { (block >> porder) - order } else { block >> porder };
            let k = b.bits(pbits)? as u32;
            if k == escape {
                let raw = b.bits(5)? as u32;
                for _ in 0..n {
                    out[i] = b.signed(raw)?;
                    i += 1;
                }
            } else {
                for _ in 0..n {
                    let q = b.unary()? as u64;
                    let v = (q << k) | b.bits(k)?;
                    out[i] = ((v >> 1) as i64) ^ -((v & 1) as i64);
                    i += 1;
                }
            }
        }
        Ok(())
    }

    fn subframe(b: &mut Bits, block: usize, bits: u32, out: &mut [i64]) -> Result<(), Error> {
        if b.bits(1)? != 0 {
            return Err(Error::Corrupt("alt çerçeve dolgusu"));
        }
        let ty = b.bits(6)? as usize;
        let mut wasted = 0;
        if b.bits(1)? == 1 {
            wasted = b.unary()? + 1;
        }
        if wasted >= bits {
            return Err(Error::Corrupt("boşa harcanan bitler"));
        }
        let bits = bits - wasted;
        match ty {
            0 => {
                let v = b.signed(bits)?;
                out[..block].fill(v);
            }
            1 => {
                for o in out[..block].iter_mut() {
                    *o = b.signed(bits)?;
                }
            }
            8..=12 => {
                let order = ty - 8;
                if order > block {
                    return Err(Error::Corrupt("öngörü düzeni"));
                }
                for o in out[..order].iter_mut() {
                    *o = b.signed(bits)?;
                }
                Self::residual(b, block, order, out)?;
                for i in order..block {
                    let p = match order {
                        0 => 0,
                        1 => out[i - 1],
                        2 => 2 * out[i - 1] - out[i - 2],
                        3 => 3 * out[i - 1] - 3 * out[i - 2] + out[i - 3],
                        _ => 4 * out[i - 1] - 6 * out[i - 2] + 4 * out[i - 3] - out[i - 4],
                    };
                    out[i] = out[i].wrapping_add(p);
                }
            }
            32..=63 => {
                let order = ty - 31;
                if order > block {
                    return Err(Error::Corrupt("LPC düzeni"));
                }
                for o in out[..order].iter_mut() {
                    *o = b.signed(bits)?;
                }
                let prec = b.bits(4)? as u32 + 1;
                if prec == 16 {
                    return Err(Error::Corrupt("LPC hassasiyeti"));
                }
                let shift = b.signed(5)?;
                if shift < 0 {
                    return Err(Error::Unsupported("eksi LPC kayması"));
                }
                let mut coefs = [0i64; 32];
                for c in coefs[..order].iter_mut() {
                    *c = b.signed(prec)?;
                }
                Self::residual(b, block, order, out)?;
                for i in order..block {
                    let mut s: i64 = 0;
                    for (j, c) in coefs[..order].iter().enumerate() {
                        s = s.wrapping_add(c.wrapping_mul(out[i - 1 - j]));
                    }
                    out[i] = out[i].wrapping_add(s >> shift);
                }
            }
            _ => return Err(Error::Corrupt("alt çerçeve türü")),
        }
        if wasted > 0 {
            for o in out[..block].iter_mut() {
                *o <<= wasted;
            }
        }
        Ok(())
    }

    fn frame(&mut self) -> Result<Vec<i32>, Error> {
        let h = self.header(self.pos)?;
        if h.channels != self.info.channels {
            return Err(Error::Corrupt("kanal sayısı değişti"));
        }
        let mut b = Bits { d: self.d, pos: (self.pos + h.len) * 8 };
        let mut chans: Vec<Vec<i64>> = Vec::with_capacity(h.channels);
        for c in 0..h.channels {
            // Yan kanalın bir biti fazla
            let extra = match (h.assign, c) {
                (8, 1) | (9, 0) | (10, 1) => 1,
                _ => 0,
            };
            let mut out = alloc::vec![0i64; h.block];
            Self::subframe(&mut b, h.block, h.bits + extra, &mut out)?;
            chans.push(out);
        }
        b.align();
        let end = b.pos / 8;
        let crc = self.d.get(end..end + 2).ok_or(Error::Corrupt("çerçeve kesik"))?;
        if crc16(&self.d[self.pos..end]) != u16::from_be_bytes([crc[0], crc[1]]) {
            return Err(Error::Corrupt("çerçeve CRC'si"));
        }
        self.pos = end + 2;
        if h.assign >= 8 {
            let (a, rest) = chans.split_at_mut(1);
            let (l, r) = (&mut a[0], &mut rest[0]);
            for i in 0..h.block {
                let (x, y) = (l[i], r[i]);
                match h.assign {
                    8 => r[i] = x - y,
                    9 => l[i] = x + y,
                    _ => {
                        let mid = (x << 1) | (y & 1);
                        l[i] = (mid + y) >> 1;
                        r[i] = (mid - y) >> 1;
                    }
                }
            }
        }
        // Çerçevenin örnek derinliği akışınkinden farklıysa akışınkine ölçekle
        let sh = self.info.bits as i32 - h.bits as i32;
        let mut out = Vec::with_capacity(h.block * h.channels);
        for i in 0..h.block {
            for ch in &chans {
                let v = ch[i];
                out.push((if sh >= 0 { v << sh } else { v >> -sh }) as i32);
            }
        }
        Ok(out)
    }
}

impl Source for Decoder<'_> {
    fn info(&self) -> Info {
        self.info
    }

    fn next_block(&mut self) -> Option<Result<Vec<i32>, Error>> {
        if self.pos + 2 > self.d.len() {
            return None;
        }
        Some(self.frame().inspect_err(|_| self.pos = self.d.len()))
    }

    fn seek(&mut self, frac: f32) -> u64 {
        let span = self.d.len() - self.start;
        let target = self.start + (span as f32 * frac.clamp(0.0, 1.0)) as usize;
        // Hedeften ileri, bulunamazsa geri doğru ilk geçerli çerçeve
        // (başlık CRC-8'i rastlantıyla tutabilir: çerçeve CRC-16'sıyla birlikte çözülür)
        let fwd = target..self.d.len().saturating_sub(4);
        let back = (self.start..target).rev();
        for p in fwd.chain(back) {
            self.pos = p;
            if self.header(p).is_ok() && self.frame().is_ok() {
                self.pos = p;
                return (self.info.frames as f32 * (p - self.start) as f32 / span as f32) as u64;
            }
        }
        self.pos = self.d.len();
        self.info.frames
    }
}
