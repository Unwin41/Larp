//! WAV (RIFF): PCM 8/16/24/32 bit ve 32 bit kayan nokta, WAVE_FORMAT_EXTENSIBLE.

use alloc::vec::Vec;

use super::{Error, Info, Source};

pub struct Decoder<'a> {
    info: Info,
    format: u16,
    data: &'a [u8],
    pos: usize,
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

impl<'a> Decoder<'a> {
    pub fn new(b: &'a [u8]) -> Result<Decoder<'a>, Error> {
        if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
            return Err(Error::Format);
        }
        let mut i = 12;
        let mut fmt: Option<(u16, usize, u32, u16)> = None;
        while i + 8 <= b.len() {
            let id = &b[i..i + 4];
            let len = le32(&b[i + 4..]) as usize;
            let body = &b[i + 8..(i + 8).saturating_add(len).min(b.len())];
            if id == b"fmt " && body.len() >= 16 {
                let mut f = le16(body);
                if f == 0xFFFE && body.len() >= 26 {
                    f = le16(&body[24..]);
                }
                fmt = Some((f, le16(&body[2..]) as usize, le32(&body[4..]), le16(&body[14..])));
            } else if id == b"data" {
                let (format, channels, rate, bits) = fmt.ok_or(Error::Corrupt("biçim bilgisi yok"))?;
                if channels == 0 || channels > 8 || rate == 0 {
                    return Err(Error::Corrupt("geçersiz biçim"));
                }
                match (format, bits) {
                    (1, 8 | 16 | 24 | 32) | (3, 32) => {}
                    _ => return Err(Error::Unsupported("bu WAV kodlaması")),
                }
                let fb = channels * bits as usize / 8;
                let info = Info { rate, channels, bits: if format == 3 { 24 } else { bits as u32 }, frames: (body.len() / fb) as u64 };
                return Ok(Decoder { info, format, data: &body[..body.len() / fb * fb], pos: 0 });
            }
            i = i.saturating_add(8 + len + (len & 1));
        }
        Err(Error::Corrupt("veri bölümü yok"))
    }

    fn frame_bytes(&self) -> usize {
        self.info.channels * if self.format == 3 { 4 } else { self.info.bits as usize / 8 }
    }
}

impl Source for Decoder<'_> {
    fn info(&self) -> Info {
        self.info
    }

    fn next_block(&mut self) -> Option<Result<Vec<i32>, Error>> {
        if self.pos >= self.data.len() {
            return None;
        }
        let fb = self.frame_bytes();
        let end = (self.pos + 4096 * fb).min(self.data.len());
        let chunk = &self.data[self.pos..end];
        self.pos = end;
        let bps = fb / self.info.channels;
        let out = chunk
            .chunks_exact(bps)
            .map(|b| match (self.format, bps) {
                (1, 1) => b[0] as i32 - 128,
                (1, 2) => i16::from_le_bytes([b[0], b[1]]) as i32,
                (1, 3) => i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8,
                (1, _) => i32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                _ => (f32::from_le_bytes([b[0], b[1], b[2], b[3]]).clamp(-1.0, 1.0) * 8_388_607.0) as i32,
            })
            .collect();
        Some(Ok(out))
    }

    fn seek(&mut self, frac: f32) -> u64 {
        let fb = self.frame_bytes();
        let frame = ((self.info.frames as f32 * frac.clamp(0.0, 1.0)) as u64).min(self.info.frames);
        self.pos = frame as usize * fb;
        frame
    }
}
