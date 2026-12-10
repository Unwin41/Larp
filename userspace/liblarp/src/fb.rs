//! Framebuffer ve ham giriş aygıtı: grafik arayüz programları için.

use larp_abi::{FbInfo, InputEvent, ioctl, open};

use crate::fs::File;
use crate::{Result, sys};

pub use larp_abi::{INPUT_KEY, INPUT_MOUSE, input_mods};

/// Süreç adres alanına eşlenmiş ekran belleği.
///
/// Yüksek çözünürlüklü ekranlarda (≥ 2560×1440) çizim 2× ölçeklenir:
/// programlar mantıksal çözünürlükle (`width()`, `height()`) çalışır, `blit`
/// her pikseli 2×2 olarak yazar. `/etc/ekran` dosyasındaki `olcek=1` ya da
/// `olcek=2` satırı otomatik seçimi geçersiz kılar.
pub struct Framebuffer {
    /// Fiziksel ekran bilgisi
    pub info: FbInfo,
    base: *mut u8,
    scale: usize,
    /// Ölçekli kopyalamada bir satırın genişletilmiş hali
    row: alloc::vec::Vec<u32>,
}

fn configured_scale(info: &FbInfo) -> usize {
    if let Ok(cfg) = crate::fs::read_to_string("/etc/ekran") {
        for line in cfg.lines() {
            match line.trim() {
                "olcek=1" => return 1,
                "olcek=2" => return 2,
                _ => {}
            }
        }
    }
    if info.width >= 2560 && info.height >= 1440 { 2 } else { 1 }
}

impl Framebuffer {
    /// Ekran bilgisini alır ve belleği eşler.
    pub fn open() -> Result<Framebuffer> {
        let mut info = FbInfo::default();
        sys::call(sys::nr::FB_INFO, &[&mut info as *mut _ as usize])?;
        let base = sys::call(sys::nr::FB_MAP, &[])? as *mut u8;
        let scale = configured_scale(&info);
        Ok(Framebuffer { info, base, scale, row: alloc::vec::Vec::new() })
    }

    /// Mantıksal genişlik (ölçek uygulanmış)
    pub fn width(&self) -> usize {
        self.info.width as usize / self.scale
    }

    /// Mantıksal yükseklik
    pub fn height(&self) -> usize {
        self.info.height as usize / self.scale
    }

    /// Ölçek: 1 ya da 2
    pub fn scale(&self) -> usize {
        self.scale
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
        if self.scale == 2 {
            self.blit2(src, stride, x, y, w, h);
            return;
        }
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

impl Framebuffer {
    /// 2× ölçekli kopya: her mantıksal satır genişletilip iki kez yazılır.
    fn blit2(&mut self, src: &[u32], stride: usize, x: usize, y: usize, w: usize, h: usize) {
        let pitch = self.info.pitch as usize;
        let bpp = (self.info.bpp / 8) as usize;
        let xrgb = self.is_xrgb();
        let mut row = core::mem::take(&mut self.row);
        row.resize(2 * w, 0);
        for ly in y..y + h {
            let s = &src[ly * stride + x..ly * stride + x + w];
            for (i, &px) in s.iter().enumerate() {
                let v = if xrgb { px } else { self.encode(px) };
                row[2 * i] = v;
                row[2 * i + 1] = v;
            }
            for dy in 0..2 {
                let py = 2 * ly + dy;
                unsafe {
                    let d = self.base.add(py * pitch + 2 * x * bpp);
                    if bpp == 4 {
                        core::ptr::copy_nonoverlapping(row.as_ptr(), d as *mut u32, 2 * w);
                    } else {
                        for (i, &v) in row.iter().enumerate() {
                            let p = d.add(i * bpp);
                            p.write_volatile(v as u8);
                            p.add(1).write_volatile((v >> 8) as u8);
                            p.add(2).write_volatile((v >> 16) as u8);
                        }
                    }
                }
            }
        }
        self.row = row;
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
