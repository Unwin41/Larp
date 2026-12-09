//! Ses çalma: `/dev/dsp` (48 kHz, 16 bit, stereo, küçük sonlu).

use larp_abi::ioctl;

use crate::Result;
use crate::fs::File;

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;

pub struct Dsp {
    file: File,
}

impl Dsp {
    pub fn open() -> Result<Dsp> {
        Ok(Dsp { file: File::open_with("/dev/dsp", larp_abi::open::WRITE)? })
    }

    pub fn fd(&self) -> usize {
        self.file.fd()
    }

    /// Ara bellekte (sol, sağ) örnek çiftleri; yer açılana dek bekler.
    pub fn write(&self, frames: &[[i16; 2]]) -> Result<()> {
        let bytes = unsafe { core::slice::from_raw_parts(frames.as_ptr() as *const u8, frames.len() * 4) };
        self.file.write_all(bytes)
    }

    pub fn write_bytes(&self, data: &[u8]) -> Result<()> {
        self.file.write_all(data)
    }

    /// Yazılan her şey çalınana dek bekler.
    pub fn drain(&self) -> Result<()> {
        self.file.ioctl(ioctl::SOUND_DRAIN, 0).map(|_| ())
    }

    /// Henüz çalınmamış veri (örnek çifti sayısı).
    pub fn pending_frames(&self) -> usize {
        self.file.ioctl(ioctl::SOUND_PENDING, 0).unwrap_or(0) / 4
    }

    pub fn volume(&self) -> u32 {
        self.file.ioctl(ioctl::SOUND_GET_VOLUME, 0).unwrap_or(0) as u32
    }

    pub fn set_volume(&self, v: u32) -> Result<()> {
        self.file.ioctl(ioctl::SOUND_SET_VOLUME, v.min(100) as usize).map(|_| ())
    }
}

/// Basit bir sinüs (kısa giriş/çıkış yumuşatmalı); `vol` 0.0-1.0.
pub fn tone(freq: f64, ms: u32, vol: f64) -> alloc::vec::Vec<[i16; 2]> {
    let n = (RATE as u64 * ms as u64 / 1000) as usize;
    let fade = (RATE as usize / 200).min(n / 2).max(1); // 5 ms
    let mut out = alloc::vec::Vec::with_capacity(n);
    let step = freq / RATE as f64;
    let mut phase = 0.0f64;
    for i in 0..n {
        let env = if i < fade {
            i as f64 / fade as f64
        } else if i + fade > n {
            (n - i) as f64 / fade as f64
        } else {
            1.0
        };
        let v = (crate::math::sin(phase * 2.0 * core::f64::consts::PI) * env * vol * 32767.0) as i16;
        out.push([v, v]);
        phase += step;
        if phase >= 1.0 {
            phase -= 1.0;
        }
    }
    out
}
