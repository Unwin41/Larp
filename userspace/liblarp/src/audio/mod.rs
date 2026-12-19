//! Ses dosyası çözücüler: WAV (PCM 8/16/24/32 bit, 32 bit kayan nokta) ve
//! FLAC. Yalnızca `core`/`alloc` kullanır (ana makine testleri dosya yoluyla
//! derler). Çözücüler blok blok çalışır; tüm dosya belleğe açılmaz.
//! Örnekler kanal sırasıyla iç içe, dosyanın kendi bit derinliğinde `i32`.

pub mod flac;
pub mod wav;

use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Format,
    Corrupt(&'static str),
    Unsupported(&'static str),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Format => write!(f, "tanınmayan ses biçimi"),
            Error::Corrupt(m) => write!(f, "bozuk ses dosyası: {m}"),
            Error::Unsupported(m) => write!(f, "desteklenmiyor: {m}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub rate: u32,
    pub channels: usize,
    pub bits: u32,
    /// Toplam çerçeve sayısı (bilinmiyorsa 0)
    pub frames: u64,
}

/// Blok blok çözen kaynak
pub trait Source {
    fn info(&self) -> Info;
    /// Sonraki blok (iç içe örnekler); son: None
    fn next_block(&mut self) -> Option<Result<Vec<i32>, Error>>;
    /// Yaklaşık konuma atla (0.0-1.0); dönen değer yeni çerçeve konumu
    fn seek(&mut self, frac: f32) -> u64;
}

/// Sihirli baytlara göre kaynak açar
pub fn open(data: &[u8]) -> Result<alloc::boxed::Box<dyn Source + '_>, Error> {
    if data.starts_with(b"fLaC") {
        Ok(alloc::boxed::Box::new(flac::Decoder::new(data)?))
    } else if data.starts_with(b"RIFF") {
        Ok(alloc::boxed::Box::new(wav::Decoder::new(data)?))
    } else {
        Err(Error::Format)
    }
}

/// Örneği 16 bite ölçekler
pub fn to_i16(v: i32, bits: u32) -> i16 {
    let v = if bits > 16 { v >> (bits - 16) } else { v << (16 - bits) };
    v.clamp(-32768, 32767) as i16
}

/// Bir kaynağı 48 kHz stereo 16 bite çeviren doğrusal aradeğerleyici
pub struct Resampler {
    step: u64,
    pos: u64,
    /// Önceki bloktan kalan son çerçeve (aradeğerleme için)
    prev: [i32; 2],
    have_prev: bool,
}

impl Resampler {
    pub fn new(rate: u32, out_rate: u32) -> Resampler {
        Resampler { step: ((rate as u64) << 32) / out_rate as u64, pos: 0, prev: [0; 2], have_prev: false }
    }

    /// Bir bloğu dönüştürür; `gain` 256 = 1.0
    pub fn process(&mut self, block: &[i32], info: &Info, gain: i32, out: &mut Vec<[i16; 2]>) {
        let ch = info.channels.max(1);
        let n = block.len() / ch;
        let frame = |i: usize| -> [i32; 2] {
            let l = to_i16(block[i * ch], info.bits) as i32;
            let r = to_i16(block[i * ch + (ch > 1) as usize], info.bits) as i32;
            [l, r]
        };
        // Konum, önceki son çerçeveyi -1 sayarak bu bloğa göre
        let base: i64 = if self.have_prev { -1 } else { 0 };
        loop {
            let ip = (self.pos >> 32) as i64 + base;
            if ip + 1 >= n as i64 {
                break;
            }
            let a = if ip < 0 { self.prev } else { frame(ip as usize) };
            let b = frame((ip + 1) as usize);
            let t = ((self.pos >> 16) & 0xffff) as i32;
            let mut o = [0i16; 2];
            for k in 0..2 {
                let v = a[k] + (((b[k] - a[k]) * t) >> 16);
                o[k] = ((v * gain) >> 8).clamp(-32768, 32767) as i16;
            }
            out.push(o);
            self.pos += self.step;
        }
        if n > 0 {
            // Kalan konumu bir sonraki bloğa taşı: son çerçeve "önceki" olur
            let consumed = (n as i64 - 1 - base) as u64;
            self.pos -= consumed << 32;
            self.prev = frame(n - 1);
            self.have_prev = true;
        }
    }
}
