//! G/Ç portu erişimi (in/out komutları).

use core::arch::asm;

/// 8-bit G/Ç portu.
#[derive(Clone, Copy, Debug)]
pub struct Port8(u16);

impl Port8 {
    pub const fn new(port: u16) -> Self {
        Self(port)
    }

    /// # Güvenlik
    /// Port okumak donanımda yan etkilere sahip olabilir.
    #[inline]
    pub unsafe fn read(self) -> u8 {
        let value: u8;
        unsafe {
            asm!("in al, dx", out("al") value, in("dx") self.0, options(nomem, nostack, preserves_flags));
        }
        value
    }

    /// # Güvenlik
    /// Porta yazmak donanımın durumunu değiştirir.
    #[inline]
    pub unsafe fn write(self, value: u8) {
        unsafe {
            asm!("out dx, al", in("dx") self.0, in("al") value, options(nomem, nostack, preserves_flags));
        }
    }
}

/// Kısa bir G/Ç gecikmesi (kullanılmayan 0x80 portuna yazma).
#[inline]
#[allow(dead_code)]
pub fn io_wait() {
    unsafe { Port8::new(0x80).write(0) };
}

/// 16-bit G/Ç portu.
#[derive(Clone, Copy, Debug)]
pub struct Port16(u16);

impl Port16 {
    pub const fn new(port: u16) -> Self {
        Self(port)
    }

    /// # Güvenlik
    /// Port okumak donanımda yan etkilere sahip olabilir.
    #[inline]
    pub unsafe fn read(self) -> u16 {
        let value: u16;
        unsafe {
            asm!("in ax, dx", out("ax") value, in("dx") self.0, options(nomem, nostack, preserves_flags));
        }
        value
    }

    /// # Güvenlik
    /// Porta yazmak donanımın durumunu değiştirir.
    #[inline]
    pub unsafe fn write(self, value: u16) {
        unsafe {
            asm!("out dx, ax", in("dx") self.0, in("ax") value, options(nomem, nostack, preserves_flags));
        }
    }
}

/// 32-bit G/Ç portu.
#[derive(Clone, Copy, Debug)]
pub struct Port32(u16);

impl Port32 {
    pub const fn new(port: u16) -> Self {
        Self(port)
    }

    /// # Güvenlik
    /// Port okumak donanımda yan etkilere sahip olabilir.
    #[inline]
    pub unsafe fn read(self) -> u32 {
        let value: u32;
        unsafe {
            asm!("in eax, dx", out("eax") value, in("dx") self.0, options(nomem, nostack, preserves_flags));
        }
        value
    }

    /// # Güvenlik
    /// Porta yazmak donanımın durumunu değiştirir.
    #[inline]
    pub unsafe fn write(self, value: u32) {
        unsafe {
            asm!("out dx, eax", in("dx") self.0, in("eax") value, options(nomem, nostack, preserves_flags));
        }
    }
}
