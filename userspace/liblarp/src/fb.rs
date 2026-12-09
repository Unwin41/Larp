//! Framebuffer ve ham giriş aygıtı: grafik arayüz programları için.

use larp_abi::{FbInfo, InputEvent, ioctl, open};

use crate::fs::File;
use crate::{Result, sys};

pub use larp_abi::{INPUT_KEY, INPUT_MOUSE, input_mods};

/// Süreç adres alanına eşlenmiş ekran belleği.
pub struct Framebuffer {
    pub info: FbInfo,
    base: *mut u8,
}

impl Framebuffer {
    /// Ekran bilgisini alır ve belleği eşler.
    pub fn open() -> Result<Framebuffer> {
        let mut info = FbInfo::default();
        sys::call(sys::nr::FB_INFO, &[&mut info as *mut _ as usize])?;
        let base = sys::call(sys::nr::FB_MAP, &[])? as *mut u8;
        Ok(Framebuffer { info, base })
    }

    pub fn width(&self) -> usize {
        self.info.width as usize
    }

    pub fn height(&self) -> usize {
        self.info.height as usize
    }

    /// Standart 32 bit xRGB biçiminde mi (dönüştürmeden kopyalanabilir)?
    pub fn is_xrgb(&self) -> bool {
        self.info.bpp == 32 && self.info.red_shift == 16 && self.info.green_shift == 8 && self.info.blue_shift == 0
    }

    /// 0xRRGGBB rengini ekran biçimine çevirir.
    #[inline]
    pub fn encode(&self, c: u32) -> u32 {
        let (r, g, b) = ((c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF);
        (r << self.info.red_shift) | (g << self.info.green_shift) | (b << self.info.blue_shift)
    }

    /// `src` tamponundaki (genişlik `stride`, 0xRRGGBB) dikdörtgeni ekrana kopyalar.
    pub fn blit(&mut self, src: &[u32], stride: usize, x: usize, y: usize, w: usize, h: usize) {
        let w = w.min(self.width().saturating_sub(x));
        let h = h.min(self.height().saturating_sub(y));
        let pitch = self.info.pitch as usize;
        let bpp = (self.info.bpp / 8) as usize;
        let xrgb = self.is_xrgb();
        for row in y..y + h {
            let s = &src[row * stride + x..row * stride + x + w];
            unsafe {
                let d = self.base.add(row * pitch + x * bpp);
                if xrgb {
                    core::ptr::copy_nonoverlapping(s.as_ptr(), d as *mut u32, w);
                } else {
                    for (i, &px) in s.iter().enumerate() {
                        let v = self.encode(px);
                        let p = d.add(i * bpp);
                        if bpp == 4 {
                            (p as *mut u32).write_volatile(v);
                        } else {
                            p.write_volatile(v as u8);
                            p.add(1).write_volatile((v >> 8) as u8);
                            p.add(2).write_volatile((v >> 16) as u8);
                        }
                    }
                }
            }
        }
    }
}

/// /dev/input: klavye ve fare olayları.
pub struct Input {
    file: File,
}

impl Input {
    /// Aygıtı açar ve klavye/fareyi devralır (metin konsolu artık tuş almaz).
    pub fn grab() -> Result<Input> {
        let file = File::open_with("/dev/input", open::READ)?;
        file.ioctl(ioctl::INPUT_GRAB, 1)?;
        Ok(Input { file })
    }

    pub fn fd(&self) -> usize {
        self.file.fd()
    }

    /// Bekleyen olayları okur (en az bir olay gelene dek bekler).
    pub fn read(&self, out: &mut [InputEvent]) -> Result<usize> {
        let size = core::mem::size_of::<InputEvent>();
        let buf = unsafe { core::slice::from_raw_parts_mut(out.as_mut_ptr() as *mut u8, out.len() * size) };
        Ok(self.file.read(buf)? / size)
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let _ = self.file.ioctl(ioctl::INPUT_GRAB, 0);
    }
}
