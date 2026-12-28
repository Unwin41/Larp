//! Ses dosyası çözücüleri: WAV (PCM 8/16/24/32 bit, 32 bit kayan nokta)
//! ve FLAC (tüm alt çerçeve türleri, 4–32 bit, 1–8 kanal, arama), ayrıca
//! etiketler (WAV LIST/INFO, FLAC Vorbis yorumları, kapak resmi) ve
//! 48 kHz'e akan örnekleme hızı dönüştürücüsü.
//!
//! Çıktı her zaman 16 bit stereo çerçevelerdir; tek kanallı ses iki kanala
//! kopyalanır, ikiden fazla kanalın yalnızca ilk ikisi kullanılır.

use crate::dil;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

pub type Frame = [i16; 2];

/// Çözülmüş bir parça: biçim bilgisi, etiketler ve örnek kaynağı.
pub struct Track {
    pub format: &'static str,
    pub rate: u32,
    pub channels: u8,
    pub bits: u8,
    /// Toplam çerçeve sayısı (bilinmiyorsa 0)
    pub total_frames: u64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Gömülü kapak resmi (PNG/JPEG baytları)
    pub cover: Option<Vec<u8>>,
    source: Box<dyn Source>,
}

trait Source {
    /// En çok `max` çerçeve ekler; dosya sonunda 0 döner.
    fn read(&mut self, out: &mut Vec<Frame>, max: usize) -> Result<usize, &'static str>;
    fn seek(&mut self, frame: u64) -> Result<(), &'static str>;
    fn position(&self) -> u64;
}

impl Track {
    /// Kaynak hızındaki çerçeveleri okur.
    pub fn read(&mut self, out: &mut Vec<Frame>, max: usize) -> Result<usize, &'static str> {
        self.source.read(out, max)
    }

    pub fn seek(&mut self, frame: u64) -> Result<(), &'static str> {
        let f = if self.total_frames > 0 { frame.min(self.total_frames) } else { frame };
        self.source.seek(f)
    }

    /// Kaynak hızında şu anki çerçeve
    pub fn position(&self) -> u64 {
        self.source.position()
    }

    /// Süre (milisaniye)
    pub fn duration_ms(&self) -> u64 {
        if self.rate == 0 { 0 } else { self.total_frames * 1000 / self.rate as u64 }
    }
}

/// Dosya içeriğini tanıyıp açar.
pub fn open(data: Vec<u8>) -> Result<Track, &'static str> {
    if data.len() >= 4 && &data[0..4] == b"fLaC" {
        flac_open(data)
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WAVE" {
        wav_open(data)
    } else if data.len() >= 10 && &data[0..3] == b"ID3" {
        // ID3 etiketinden sonra FLAC olabilir
        let size = ((data[6] as usize & 0x7f) << 21)
            | ((data[7] as usize & 0x7f) << 14)
            | ((data[8] as usize & 0x7f) << 7)
            | (data[9] as usize & 0x7f);
        if data.len() > 10 + size + 4 && &data[10 + size..14 + size] == b"fLaC" {
            flac_open(data[10 + size..].to_vec())
        } else {
            Err(dil!("desteklenmeyen biçim (yalnızca WAV ve FLAC)", "unsupported format (only WAV and FLAC)"))
        }
    } else {
        Err(dil!("desteklenmeyen biçim (yalnızca WAV ve FLAC)", "unsupported format (only WAV and FLAC)"))
    }
}

/// Dosyayı okuyup açar.
pub fn load(path: &str) -> Result<Track, String> {
    let data = crate::fs::read(path).map_err(|e| alloc::format!("{e}"))?;
    open(data).map_err(String::from)
}

// ───────────────────────────── Örnekleme hızı dönüştürücü ─────────────────────────────

/// Akan doğrusal aradeğerlemeli dönüştürücü (32.32 sabit nokta).
pub struct Resampler {
    step: u64,
    pos: u64,
    prev: Frame,
    cur: Frame,
    primed: bool,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Resampler {
        Resampler { step: ((from as u64) << 32) / to.max(1) as u64, pos: 0, prev: [0; 2], cur: [0; 2], primed: false }
    }

    pub fn reset(&mut self) {
        self.pos = 0;
        self.primed = false;
    }

    /// Girdi çerçevelerini dönüştürüp `out`'a ekler.
    pub fn process(&mut self, input: &[Frame], out: &mut Vec<Frame>) {
        if self.step == 1 << 32 {
            out.extend_from_slice(input);
            return;
        }
        for &f in input {
            if !self.primed {
                self.prev = f;
                self.cur = f;
                self.primed = true;
                continue;
            }
            self.prev = self.cur;
            self.cur = f;
            // [prev, cur) aralığındaki çıktı noktaları
            while self.pos < 1 << 32 {
                let t = (self.pos >> 16) as i32; // 0..65536
                let mut o = [0i16; 2];
                for c in 0..2 {
                    let a = self.prev[c] as i32;
                    let b = self.cur[c] as i32;
                    o[c] = (a + (((b - a) * t) >> 16)) as i16;
                }
                out.push(o);
                self.pos += self.step;
            }
            self.pos -= 1 << 32;
        }
    }
}

// ───────────────────────────── WAV ─────────────────────────────

struct Wav {
    data: Vec<u8>,
    start: usize,
    len: usize,
    format: u16,
    channels: usize,
    bits: usize,
    pos: u64,
    frames: u64,
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn wav_open(data: Vec<u8>) -> Result<Track, &'static str> {
    let mut i = 12;
    let mut fmt: Option<(u16, usize, u32, usize)> = None;
    let mut found = None;
    let (mut title, mut artist, mut album) = (None, None, None);
    while i + 8 <= data.len() {
        let id = &data[i..i + 4];
        let len = le32(&data[i + 4..]) as usize;
        let body_end = (i + 8 + len).min(data.len());
        let body = &data[i + 8..body_end];
        if id == b"fmt " && body.len() >= 16 {
            let mut f = le16(body);
            if f == 0xFFFE && body.len() >= 26 {
                f = le16(&body[24..]);
            }
            fmt = Some((f, le16(&body[2..]) as usize, le32(&body[4..]), le16(&body[14..]) as usize));
        } else if id == b"data" {
            found = Some((i + 8, body.len()));
        } else if id == b"LIST" && body.len() >= 4 && &body[0..4] == b"INFO" {
            let mut j = 4;
            while j + 8 <= body.len() {
                let sid = &body[j..j + 4];
                let sl = le32(&body[j + 4..]) as usize;
                let s = &body[j + 8..(j + 8 + sl).min(body.len())];
                let text = String::from_utf8_lossy(s).trim_end_matches('\0').trim().into();
                match sid {
                    b"INAM" => title = Some(text),
                    b"IART" => artist = Some(text),
                    b"IPRD" => album = Some(text),
                    _ => {}
                }
                j += 8 + sl + (sl & 1);
            }
        }
        i += 8 + len + (len & 1);
    }
    let (format, channels, rate, bits) = fmt.ok_or(dil!("WAV biçim bilgisi yok", "WAV format information missing"))?;
    let (start, len) = found.ok_or(dil!("WAV veri bölümü yok", "WAV data chunk missing"))?;
    if channels == 0 || rate == 0 {
        return Err(dil!("geçersiz WAV biçimi", "invalid WAV format"));
    }
    match (format, bits) {
        (1, 8 | 16 | 24 | 32) | (3, 32) => {}
        _ => return Err(dil!("desteklenmeyen WAV kodlaması", "unsupported WAV encoding")),
    }
    let frames = (len / (channels * bits / 8)) as u64;
    Ok(Track {
        format: "WAV",
        rate,
        channels: channels as u8,
        bits: bits as u8,
        total_frames: frames,
        title,
        artist,
        album,
        cover: None,
        source: Box::new(Wav { data, start, len, format, channels, bits, pos: 0, frames }),
    })
}

impl Wav {
    fn sample(&self, i: u64, ch: usize) -> i16 {
        let bps = self.bits / 8;
        let o = self.start + (i as usize * self.channels + ch.min(self.channels - 1)) * bps;
        let b = &self.data[o..o + bps];
        match (self.format, self.bits) {
            (1, 8) => ((b[0] as i32 - 128) << 8) as i16,
            (1, 16) => i16::from_le_bytes([b[0], b[1]]),
            (1, 24) => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 16) as i16,
            (1, 32) => (i32::from_le_bytes([b[0], b[1], b[2], b[3]]) >> 16) as i16,
            (3, 32) => (f32::from_le_bytes([b[0], b[1], b[2], b[3]]).clamp(-1.0, 1.0) * 32767.0) as i16,
            _ => 0,
        }
    }
}

impl Source for Wav {
    fn read(&mut self, out: &mut Vec<Frame>, max: usize) -> Result<usize, &'static str> {
        let _ = self.len;
        let n = (self.frames - self.pos).min(max as u64);
        for k in 0..n {
            let i = self.pos + k;
            out.push([self.sample(i, 0), self.sample(i, 1)]);
        }
        self.pos += n;
        Ok(n as usize)
    }

    fn seek(&mut self, frame: u64) -> Result<(), &'static str> {
        self.pos = frame.min(self.frames);
        Ok(())
    }

    fn position(&self) -> u64 {
        self.pos
    }
}

// ───────────────────────────── FLAC ─────────────────────────────

struct Bits<'a> {
    data: &'a [u8],
    /// Bit konumu
    pos: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8], byte: usize) -> Bits<'a> {
        Bits { data, pos: byte * 8 }
    }

    /// Konumdan itibaren 64 biti (sola yaslı) okur; taşan kısım sıfır.
    #[inline]
    fn peek64(&self) -> u64 {
        let byte = self.pos >> 3;
        let mut v = 0u64;
        if byte + 8 <= self.data.len() {
            v = u64::from_be_bytes(self.data[byte..byte + 8].try_into().unwrap());
        } else {
            for k in 0..8 {
                v = (v << 8) | self.data.get(byte + k).copied().unwrap_or(0) as u64;
            }
        }
        v << (self.pos & 7)
    }

    #[inline]
    fn read(&mut self, n: u32) -> Result<u32, &'static str> {
        if n == 0 {
            return Ok(0);
        }
        if self.pos + n as usize > self.data.len() * 8 {
            return Err(dil!("FLAC: beklenmedik dosya sonu", "FLAC: unexpected end of file"));
        }
        let v = (self.peek64() >> (64 - n)) as u32;
        self.pos += n as usize;
        Ok(v)
    }

    #[inline]
    fn read_signed(&mut self, n: u32) -> Result<i32, &'static str> {
        if n == 0 {
            return Ok(0);
        }
        let v = self.read(n)?;
        Ok(((v << (32 - n)) as i32) >> (32 - n))
    }

    /// Birli (unary) sayı: birden önceki sıfırların sayısı
    #[inline]
    fn unary(&mut self) -> Result<u32, &'static str> {
        let mut count = 0u32;
        loop {
            if self.pos >= self.data.len() * 8 {
                return Err(dil!("FLAC: beklenmedik dosya sonu", "FLAC: unexpected end of file"));
            }
            let v = self.peek64();
            // Sondaki sıfırlar dosya sonundan gelebilir; kullanılabilir bit sayısı
            let avail = (self.data.len() * 8 - self.pos).min(57) as u32;
            let z = v.leading_zeros().min(avail);
            if z < avail {
                self.pos += z as usize + 1;
                return Ok(count + z);
            }
            self.pos += avail as usize;
            count += avail;
            if count > 1 << 20 {
                return Err(dil!("FLAC: bozuk Rice kodu", "FLAC: corrupt Rice code"));
            }
        }
    }

    fn align(&mut self) {
        self.pos = (self.pos + 7) & !7;
    }

    fn byte_pos(&self) -> usize {
        self.pos >> 3
    }
}

fn crc8(data: &[u8]) -> u8 {
    let mut c = 0u8;
    for &b in data {
        c ^= b;
        for _ in 0..8 {
            c = if c & 0x80 != 0 { (c << 1) ^ 0x07 } else { c << 1 };
        }
    }
    c
}

struct FrameHeader {
    block: usize,
    chan_assign: u8,
    channels: usize,
    bps: u32,
    /// Bu çerçevenin ilk örneğinin numarası
    first_sample: u64,
}

struct Flac {
    data: Vec<u8>,
    /// İlk çerçevenin bayt konumu
    first_frame: usize,
    /// Sıradaki çerçevenin bayt konumu
    next: usize,
    rate: u32,
    bps: u32,
    channels: usize,
    min_block: u32,
    max_block: u32,
    total: u64,
    /// Çözülmüş ama henüz verilmemiş çerçeveler
    buf: Vec<Frame>,
    buf_pos: usize,
    /// `buf[0]`'ın örnek numarası
    buf_first: u64,
    /// Her kanalın çözülmüş örnekleri (yeniden kullanılır)
    chans: [Vec<i32>; 8],
    eof: bool,
}

fn flac_open(data: Vec<u8>) -> Result<Track, &'static str> {
    let mut i = 4;
    let mut info = None;
    let (mut title, mut artist, mut album, mut cover) = (None, None, None, None);
    loop {
        if i + 4 > data.len() {
            return Err(dil!("FLAC: üst veri bozuk", "FLAC: corrupt metadata"));
        }
        let last = data[i] & 0x80 != 0;
        let typ = data[i] & 0x7f;
        let len = ((data[i + 1] as usize) << 16) | ((data[i + 2] as usize) << 8) | data[i + 3] as usize;
        let body = data.get(i + 4..i + 4 + len).ok_or(dil!("FLAC: üst veri bozuk", "FLAC: corrupt metadata"))?;
        match typ {
            0 if len >= 34 => {
                let mut b = Bits::new(body, 0);
                let min_block = b.read(16)?;
                let max_block = b.read(16)?;
                b.read(24)?;
                b.read(24)?;
                let rate = b.read(20)?;
                let channels = b.read(3)? + 1;
                let bps = b.read(5)? + 1;
                let total = ((b.read(4)? as u64) << 32) | b.read(32)? as u64;
                info = Some((min_block, max_block, rate, channels, bps, total));
            }
            4 => {
                // Vorbis yorumu (küçük sonlu uzunluklar)
                let rd = |o: usize| body.get(o..o + 4).map(le32).unwrap_or(0) as usize;
                let vlen = rd(0);
                let mut o = 4 + vlen;
                let n = rd(o);
                o += 4;
                for _ in 0..n.min(1000) {
                    let l = rd(o);
                    o += 4;
                    let Some(s) = body.get(o..o + l) else { break };
                    o += l;
                    let s = String::from_utf8_lossy(s);
                    if let Some((k, v)) = s.split_once('=') {
                        let v = String::from(v.trim());
                        match k.to_ascii_uppercase().as_str() {
                            "TITLE" => title = Some(v),
                            "ARTIST" => artist = Some(v),
                            "ALBUM" => album = Some(v),
                            _ => {}
                        }
                    }
                }
            }
            6 => {
                // PICTURE (büyük sonlu)
                let rd = |o: usize| body.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0) as usize;
                let ptype = rd(0);
                let mlen = rd(4);
                let mut o = 8 + mlen;
                let dlen = rd(o);
                o += 4 + dlen + 16;
                let plen = rd(o);
                o += 4;
                if let Some(p) = body.get(o..o + plen)
                    && (cover.is_none() || ptype == 3)
                {
                    cover = Some(p.to_vec());
                }
            }
            _ => {}
        }
        i += 4 + len;
        if last {
            break;
        }
    }
    let (min_block, max_block, rate, channels, bps, total) = info.ok_or(dil!("FLAC: STREAMINFO yok", "FLAC: STREAMINFO missing"))?;
    if rate == 0 || bps < 4 || bps > 32 {
        return Err(dil!("FLAC: desteklenmeyen biçim", "FLAC: unsupported format"));
    }
    let f = Flac {
        data,
        first_frame: i,
        next: i,
        rate,
        bps,
        channels: channels as usize,
        min_block,
        max_block,
        total,
        buf: Vec::new(),
        buf_pos: 0,
        buf_first: 0,
        chans: Default::default(),
        eof: false,
    };
    Ok(Track {
        format: "FLAC",
        rate,
        channels: channels as u8,
        bits: bps as u8,
        total_frames: total,
        title,
        artist,
        album,
        cover,
        source: Box::new(f),
    })
}

impl Flac {
    /// `pos` konumunda geçerli bir çerçeve başlığı varsa çözer.
    fn header_at(&self, pos: usize) -> Result<(FrameHeader, usize), &'static str> {
        let d = &self.data;
        if pos + 6 > d.len() || d[pos] != 0xFF || d[pos + 1] & 0xFE != 0xF8 {
            return Err(dil!("FLAC: çerçeve eşlemesi yok", "FLAC: frame sync missing"));
        }
        let variable = d[pos + 1] & 1 != 0;
        let mut b = Bits::new(d, pos + 2);
        let bs_code = b.read(4)?;
        let sr_code = b.read(4)?;
        let chan = b.read(4)? as u8;
        let ss_code = b.read(3)?;
        if b.read(1)? != 0 || sr_code == 15 || chan > 10 || ss_code == 3 || bs_code == 0 {
            return Err(dil!("FLAC: geçersiz çerçeve başlığı", "FLAC: invalid frame header"));
        }
        // UTF-8 benzeri sayı
        let first = b.read(8)?;
        let (mut num, extra) = match first {
            0x00..=0x7F => (first as u64, 0),
            0xC0..=0xDF => ((first & 0x1F) as u64, 1),
            0xE0..=0xEF => ((first & 0x0F) as u64, 2),
            0xF0..=0xF7 => ((first & 0x07) as u64, 3),
            0xF8..=0xFB => ((first & 0x03) as u64, 4),
            0xFC..=0xFD => ((first & 0x01) as u64, 5),
            0xFE => (0, 6),
            _ => return Err(dil!("FLAC: geçersiz çerçeve numarası", "FLAC: invalid frame number")),
        };
        for _ in 0..extra {
            let c = b.read(8)?;
            if c & 0xC0 != 0x80 {
                return Err(dil!("FLAC: geçersiz çerçeve numarası", "FLAC: invalid frame number"));
            }
            num = (num << 6) | (c & 0x3F) as u64;
        }
        let block = match bs_code {
            1 => 192,
            2..=5 => 576 << (bs_code - 2),
            6 => b.read(8)? as usize + 1,
            7 => b.read(16)? as usize + 1,
            _ => 256 << (bs_code - 8),
        };
        // Çerçeve hızı (akış hızıyla aynı varsayılır; bitleri tüketmek için okunur)
        let _rate = match sr_code {
            0 => self.rate,
            1 => 88_200,
            2 => 176_400,
            3 => 192_000,
            4 => 8_000,
            5 => 16_000,
            6 => 22_050,
            7 => 24_000,
            8 => 32_000,
            9 => 44_100,
            10 => 48_000,
            11 => 96_000,
            12 => b.read(8)? * 1000,
            13 => b.read(16)?,
            _ => b.read(16)? * 10,
        };
        let crc = b.read(8)? as u8;
        let end = b.byte_pos();
        if crc8(&d[pos..end - 1]) != crc {
            return Err(dil!("FLAC: başlık sağlaması tutmuyor", "FLAC: header checksum mismatch"));
        }
        let bps = match ss_code {
            0 => self.bps,
            1 => 8,
            2 => 12,
            4 => 16,
            5 => 20,
            6 => 24,
            _ => 32,
        };
        let channels = if chan < 8 { chan as usize + 1 } else { 2 };
        let first_sample = if variable || self.min_block != self.max_block {
            if variable { num } else { num * self.max_block as u64 }
        } else {
            num * self.min_block as u64
        };
        Ok((FrameHeader { block, chan_assign: chan, channels, bps, first_sample }, end))
    }

    /// `next` konumundaki çerçeveyi `buf`'a çözer.
    fn decode_frame(&mut self) -> Result<bool, &'static str> {
        if self.eof || self.next + 2 > self.data.len() {
            self.eof = true;
            return Ok(false);
        }
        let (h, start) = match self.header_at(self.next) {
            Ok(v) => v,
            Err(e) => {
                // Bozuk veri: bir sonraki eşlemeyi ara
                match self.find_sync(self.next + 1) {
                    Some(p) => {
                        self.next = p;
                        return self.decode_frame();
                    }
                    None => {
                        self.eof = true;
                        return if self.next >= self.data.len().saturating_sub(16) { Ok(false) } else { Err(e) };
                    }
                }
            }
        };
        let data = core::mem::take(&mut self.data);
        let mut chans = core::mem::take(&mut self.chans);
        let res = (|| {
            let mut b = Bits::new(&data, start);
            for ch in 0..h.channels {
                let side = match h.chan_assign {
                    8 | 10 => ch == 1,
                    9 => ch == 0,
                    _ => false,
                };
                let bps = h.bps + side as u32;
                decode_subframe(&mut b, &mut chans[ch], h.block, bps)?;
            }
            b.align();
            b.read(16)?; // CRC-16
            Ok::<usize, &'static str>(b.byte_pos())
        })();
        self.data = data;
        let end = match res {
            Ok(e) => e,
            Err(e) => {
                self.chans = chans;
                return Err(e);
            }
        };
        // Kanal ilişkisini çöz (bozuk veride taşma olabilir: sar, panikleme)
        let n = h.block;
        match h.chan_assign {
            8 => {
                for i in 0..n {
                    chans[1][i] = chans[0][i].wrapping_sub(chans[1][i]);
                }
            }
            9 => {
                for i in 0..n {
                    chans[0][i] = chans[0][i].wrapping_add(chans[1][i]);
                }
            }
            10 => {
                for i in 0..n {
                    let side = chans[1][i];
                    let mid = (chans[0][i] << 1) | (side & 1);
                    chans[0][i] = mid.wrapping_add(side) >> 1;
                    chans[1][i] = mid.wrapping_sub(side) >> 1;
                }
            }
            _ => {}
        }
        // 16 bite indir
        let shift = h.bps as i32 - 16;
        let conv = |v: i32| -> i16 {
            if shift > 0 {
                (v >> shift) as i16
            } else {
                (v << -shift) as i16
            }
        };
        self.buf.clear();
        self.buf_pos = 0;
        self.buf_first = h.first_sample;
        let r = if h.channels > 1 { 1 } else { 0 };
        for i in 0..n {
            self.buf.push([conv(chans[0][i]), conv(chans[r][i])]);
        }
        self.chans = chans;
        self.next = end;
        Ok(true)
    }

    /// `from` konumundan sonraki geçerli çerçeve başlığı
    fn find_sync(&self, from: usize) -> Option<usize> {
        let d = &self.data;
        let mut p = from.max(self.first_frame);
        while p + 1 < d.len() {
            if d[p] == 0xFF && d[p + 1] & 0xFE == 0xF8 && self.header_at(p).is_ok() {
                return Some(p);
            }
            p += 1;
        }
        None
    }
}

fn decode_subframe(b: &mut Bits, out: &mut Vec<i32>, n: usize, mut bps: u32) -> Result<(), &'static str> {
    if b.read(1)? != 0 {
        return Err(dil!("FLAC: alt çerçeve dolgusu sıfır değil", "FLAC: subframe padding is not zero"));
    }
    let typ = b.read(6)?;
    let mut wasted = 0;
    if b.read(1)? == 1 {
        wasted = b.unary()? + 1;
        if wasted >= bps {
            return Err(dil!("FLAC: geçersiz boşa bit sayısı", "FLAC: invalid wasted bit count"));
        }
        bps -= wasted;
    }
    out.clear();
    out.resize(n, 0);
    match typ {
        0 => {
            let v = b.read_signed(bps)?;
            out.iter_mut().for_each(|s| *s = v);
        }
        1 => {
            for s in out.iter_mut() {
                *s = b.read_signed(bps)?;
            }
        }
        8..=12 => {
            let order = (typ - 8) as usize;
            if order > n {
                return Err(dil!("FLAC: geçersiz öngörü derecesi", "FLAC: invalid predictor order"));
            }
            for s in out.iter_mut().take(order) {
                *s = b.read_signed(bps)?;
            }
            residual(b, out, n, order)?;
            match order {
                0 => {}
                1 => {
                    for i in 1..n {
                        out[i] = out[i].wrapping_add(out[i - 1]);
                    }
                }
                2 => {
                    for i in 2..n {
                        out[i] = out[i].wrapping_add(2i32.wrapping_mul(out[i - 1]).wrapping_sub(out[i - 2]));
                    }
                }
                3 => {
                    for i in 3..n {
                        let p = 3i64 * out[i - 1] as i64 - 3 * out[i - 2] as i64 + out[i - 3] as i64;
                        out[i] = (out[i] as i64 + p) as i32;
                    }
                }
                _ => {
                    for i in 4..n {
                        let p = 4i64 * out[i - 1] as i64 - 6 * out[i - 2] as i64 + 4 * out[i - 3] as i64 - out[i - 4] as i64;
                        out[i] = (out[i] as i64 + p) as i32;
                    }
                }
            }
        }
        32..=63 => {
            let order = (typ - 31) as usize;
            if order > n {
                return Err(dil!("FLAC: geçersiz öngörü derecesi", "FLAC: invalid predictor order"));
            }
            for s in out.iter_mut().take(order) {
                *s = b.read_signed(bps)?;
            }
            let prec = b.read(4)? + 1;
            if prec == 16 {
                return Err(dil!("FLAC: geçersiz katsayı duyarlığı", "FLAC: invalid coefficient precision"));
            }
            let shift = b.read_signed(5)?;
            if shift < 0 {
                return Err(dil!("FLAC: negatif kaydırma", "FLAC: negative shift"));
            }
            let mut coefs = [0i64; 32];
            for c in coefs.iter_mut().take(order) {
                *c = b.read_signed(prec)? as i64;
            }
            residual(b, out, n, order)?;
            for i in order..n {
                let mut sum = 0i64;
                for (j, &c) in coefs[..order].iter().enumerate() {
                    sum += c * out[i - 1 - j] as i64;
                }
                out[i] = (out[i] as i64 + (sum >> shift)) as i32;
            }
        }
        _ => return Err(dil!("FLAC: ayrılmış alt çerçeve türü", "FLAC: reserved subframe type")),
    }
    if wasted > 0 {
        out.iter_mut().for_each(|s| *s <<= wasted);
    }
    Ok(())
}

/// Artıkları `out[order..]`'a yazar.
fn residual(b: &mut Bits, out: &mut [i32], n: usize, order: usize) -> Result<(), &'static str> {
    let method = b.read(2)?;
    if method > 1 {
        return Err(dil!("FLAC: ayrılmış artık kodlaması", "FLAC: reserved residual coding"));
    }
    let (pbits, escape) = if method == 0 { (4, 15) } else { (5, 31) };
    let porder = b.read(4)?;
    let parts = 1usize << porder;
    if n % parts != 0 || (n >> porder) < order {
        return Err(dil!("FLAC: geçersiz bölüm derecesi", "FLAC: invalid partition order"));
    }
    let mut i = order;
    for p in 0..parts {
        let count = (n >> porder) - if p == 0 { order } else { 0 };
        let param = b.read(pbits)?;
        if param == escape {
            let nb = b.read(5)?;
            for _ in 0..count {
                out[i] = b.read_signed(nb)?;
                i += 1;
            }
        } else {
            for _ in 0..count {
                let q = b.unary()?;
                let r = b.read(param)?;
                let v = (q << param) | r;
                out[i] = ((v >> 1) as i32) ^ -((v & 1) as i32);
                i += 1;
            }
        }
    }
    Ok(())
}

impl Source for Flac {
    fn read(&mut self, out: &mut Vec<Frame>, max: usize) -> Result<usize, &'static str> {
        let mut done = 0;
        while done < max {
            if self.buf_pos >= self.buf.len() && !self.decode_frame()? {
                break;
            }
            let take = (self.buf.len() - self.buf_pos).min(max - done);
            out.extend_from_slice(&self.buf[self.buf_pos..self.buf_pos + take]);
            self.buf_pos += take;
            done += take;
        }
        Ok(done)
    }

    fn seek(&mut self, target: u64) -> Result<(), &'static str> {
        self.eof = false;
        self.buf.clear();
        self.buf_pos = 0;
        let span = self.data.len() - self.first_frame;
        // Bayt konumunu orantıyla tahmin et, gerekirse geri çekil
        let mut guess = if self.total > 0 { (target as u128 * span as u128 / self.total as u128) as usize } else { 0 };
        let margin = (self.max_block.max(4096) as usize) * self.channels * (self.bps as usize).div_ceil(8);
        let mut found = self.first_frame;
        for _ in 0..12 {
            let at = self.first_frame + guess.saturating_sub(margin);
            match self.find_sync(at) {
                Some(p) => {
                    let (h, _) = self.header_at(p)?;
                    if h.first_sample <= target || p == self.first_frame {
                        found = p;
                        break;
                    }
                    // Çok ileride: farkla orantılı geri git
                    let back = ((h.first_sample - target) as u128 * span as u128 / self.total.max(1) as u128) as usize;
                    guess = guess.saturating_sub(back + margin);
                }
                None => guess = guess.saturating_sub(margin * 4),
            }
            if guess == 0 {
                found = self.first_frame;
                break;
            }
        }
        self.next = found;
        // Hedefe kadar çöz ve at
        loop {
            if !self.decode_frame()? {
                return Ok(());
            }
            let end = self.buf_first + self.buf.len() as u64;
            if end > target {
                self.buf_pos = target.saturating_sub(self.buf_first) as usize;
                return Ok(());
            }
        }
    }

    fn position(&self) -> u64 {
        if self.buf.is_empty() && self.next == self.first_frame {
            0
        } else {
            self.buf_first + self.buf_pos as u64
        }
    }
}
