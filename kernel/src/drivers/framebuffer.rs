//! Doğrusal framebuffer sürücüsü.
//!
//! Bootloader'ın verdiği piksel formatını (renk maskeleri) okur; böylece
//! RGB/BGR gibi farklı düzenlerde doğru renkleri üretir.

use core::ptr;

/// 24-bit RGB renk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn hex(v: u32) -> Self {
        Self::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// `self` (arka plan) ile `fg` arasında `alpha` (0..=255) oranında karışım.
    #[inline]
    pub fn blend(self, fg: Color, alpha: u8) -> Color {
        let a = alpha as u32;
        let inv = 255 - a;
        let mix = |b: u8, f: u8| ((b as u32 * inv + f as u32 * a + 127) / 255) as u8;
        Color::rgb(mix(self.r, fg.r), mix(self.g, fg.g), mix(self.b, fg.b))
    }
}

/// Piksel formatı: her kanalın bit konumu ve genişliği.
#[derive(Clone, Copy, Debug)]
pub struct PixelFormat {
    pub bytes_per_pixel: usize,
    pub red: (u8, u8), // (shift, size)
    pub green: (u8, u8),
    pub blue: (u8, u8),
}

impl PixelFormat {
    #[inline]
    fn encode(&self, c: Color) -> u32 {
        #[inline]
        fn channel(v: u8, (shift, size): (u8, u8)) -> u32 {
            let scaled = if size >= 8 {
                (v as u32) << (size - 8)
            } else {
                (v as u32) >> (8 - size)
            };
            scaled << shift
        }
        channel(c.r, self.red) | channel(c.g, self.green) | channel(c.b, self.blue)
    }
}

pub struct Framebuffer {
    base: *mut u8,
    pub width: usize,
    pub height: usize,
    pub pitch: usize,
    pub format: PixelFormat,
}

// Framebuffer belleği tek bir sahibe (konsol kilidi) aittir.
unsafe impl Send for Framebuffer {}

impl Framebuffer {
    /// Limine framebuffer yanıtından oluşturur. Desteklenmeyen formatta `None` döner.
    pub fn from_limine(fb: &limine::framebuffer::Framebuffer) -> Option<Self> {
        let bpp = fb.bpp as usize;
        if !(bpp == 32 || bpp == 24) || fb.memory_model != limine::framebuffer::FRAMEBUFFER_RGB {
            return None;
        }
        Some(Self {
            base: fb.address() as *mut u8,
            width: fb.width as usize,
            height: fb.height as usize,
            pitch: fb.pitch as usize,
            format: PixelFormat {
                bytes_per_pixel: bpp / 8,
                red: (fb.red_mask_shift, fb.red_mask_size),
                green: (fb.green_mask_shift, fb.green_mask_size),
                blue: (fb.blue_mask_shift, fb.blue_mask_size),
            },
        })
    }

    #[inline]
    fn offset(&self, x: usize, y: usize) -> usize {
        y * self.pitch + x * self.format.bytes_per_pixel
    }

    #[inline]
    unsafe fn write_raw(&mut self, offset: usize, value: u32) {
        unsafe {
            let p = self.base.add(offset);
            if self.format.bytes_per_pixel == 4 {
                ptr::write_volatile(p as *mut u32, value);
            } else {
                ptr::write_volatile(p, value as u8);
                ptr::write_volatile(p.add(1), (value >> 8) as u8);
                ptr::write_volatile(p.add(2), (value >> 16) as u8);
            }
        }
    }

    #[inline]
    pub fn put_pixel(&mut self, x: usize, y: usize, color: Color) {
        if x < self.width && y < self.height {
            let v = self.format.encode(color);
            unsafe { self.write_raw(self.offset(x, y), v) };
        }
    }

    /// Dikdörtgeni tek renkle doldurur (ekran sınırlarına kırpılır).
    pub fn fill_rect(&mut self, x: usize, y: usize, w: usize, h: usize, color: Color) {
        let x_end = (x + w).min(self.width);
        let y_end = (y + h).min(self.height);
        if x >= x_end || y >= y_end {
            return;
        }
        let v = self.format.encode(color);
        for yy in y..y_end {
            let row = self.offset(0, yy);
            for xx in x..x_end {
                unsafe { self.write_raw(row + xx * self.format.bytes_per_pixel, v) };
            }
        }
    }

    pub fn clear(&mut self, color: Color) {
        self.fill_rect(0, 0, self.width, self.height, color);
    }

    /// Yukarıdan aşağıya iki renk arasında dikey geçişli dikdörtgen.
    pub fn fill_gradient_v(
        &mut self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        top: Color,
        bottom: Color,
    ) {
        if h == 0 {
            return;
        }
        for i in 0..h {
            let alpha = ((i * 255) / h.max(1)) as u8;
            self.fill_rect(x, y + i, w, 1, top.blend(bottom, alpha));
        }
    }

    /// `src_y` satırından başlayan `rows` satırı `dst_y` konumuna taşır (kaydırma için).
    pub fn copy_rows(&mut self, src_y: usize, dst_y: usize, rows: usize) {
        let rows = rows.min(self.height.saturating_sub(src_y.max(dst_y)));
        if rows == 0 {
            return;
        }
        unsafe {
            ptr::copy(
                self.base.add(src_y * self.pitch),
                self.base.add(dst_y * self.pitch),
                rows * self.pitch,
            );
        }
    }
}
