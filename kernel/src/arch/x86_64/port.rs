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
