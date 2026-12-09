//! 16550 UART seri port sürücüsü (COM1).
//!
//! QEMU'da `-serial stdio` ile, gerçek donanımda seri kablo ile okunabilir.
//! Kernel logları her zaman buraya da yazılır; ekran çalışmasa bile hata ayıklanabilir.

use core::fmt;

use spin::Mutex;

use crate::arch::port::Port8;

pub const COM1: u16 = 0x3F8;

// Register ofsetleri
const DATA: u16 = 0; // DLAB=0: veri, DLAB=1: bölen (düşük bayt)
const INT_ENABLE: u16 = 1; // DLAB=1: bölen (yüksek bayt)
const FIFO_CTRL: u16 = 2;
const LINE_CTRL: u16 = 3;
const MODEM_CTRL: u16 = 4;
const LINE_STATUS: u16 = 5;

const LSR_DATA_READY: u8 = 1 << 0;
const LSR_THR_EMPTY: u8 = 1 << 5;

pub struct SerialPort {
    base: u16,
    present: bool,
}

impl SerialPort {
    pub const fn new(base: u16) -> Self {
        Self {
            base,
            present: false,
        }
    }

    fn reg(&self, offset: u16) -> Port8 {
        Port8::new(self.base + offset)
    }

    /// Portu 115200 baud, 8N1, FIFO açık olarak ayarlar ve geri döngü testiyle varlığını doğrular.
    pub fn init(&mut self) {
        unsafe {
            self.reg(INT_ENABLE).write(0x00); // kesmeler kapalı
            self.reg(LINE_CTRL).write(0x80); // DLAB aç
            self.reg(DATA).write(0x01); // bölen = 1 → 115200 baud
            self.reg(INT_ENABLE).write(0x00);
            self.reg(LINE_CTRL).write(0x03); // 8 bit, parite yok, 1 stop bit
            self.reg(FIFO_CTRL).write(0xC7); // FIFO aç, temizle, 14 bayt eşik
            self.reg(MODEM_CTRL).write(0x1E); // geri döngü (loopback) test modu

            self.reg(DATA).write(0xAE);
            if self.reg(DATA).read() != 0xAE {
                self.present = false;
                return;
            }

            self.reg(MODEM_CTRL).write(0x0F); // normal mod: DTR, RTS, OUT1, OUT2
        }
        self.present = true;
    }

    #[allow(dead_code)]
    pub fn is_present(&self) -> bool {
        self.present
    }

    pub fn write_byte(&mut self, byte: u8) {
        if !self.present {
            return;
        }
        // Gönderme tamponu boşalana kadar bekle (sınırlı deneme: kablo yoksa kilitlenmeyelim).
        for _ in 0..100_000 {
            if unsafe { self.reg(LINE_STATUS).read() } & LSR_THR_EMPTY != 0 {
                break;
            }
            core::hint::spin_loop();
        }
        unsafe { self.reg(DATA).write(byte) };
    }

    /// Bekleyen bir bayt varsa okur.
    #[allow(dead_code)]
    pub fn try_read_byte(&mut self) -> Option<u8> {
        if self.present && unsafe { self.reg(LINE_STATUS).read() } & LSR_DATA_READY != 0 {
            Some(unsafe { self.reg(DATA).read() })
        } else {
            None
        }
    }
}

impl fmt::Write for SerialPort {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            if byte == b'\n' {
                self.write_byte(b'\r');
            }
            self.write_byte(byte);
        }
        Ok(())
    }
}

pub static SERIAL: Mutex<SerialPort> = Mutex::new(SerialPort::new(COM1));

const SERIAL_VECTOR: u8 = crate::arch::interrupts::vector::IRQ_BASE + 4;

/// Alım kesmesini açar: gelen baytlar terminale iletilir.
pub fn enable_rx_interrupt() {
    if !SERIAL.lock().present {
        return;
    }
    crate::arch::interrupts::register_handler(SERIAL_VECTOR, |_| {
        loop {
            let b = crate::arch::without_interrupts(|| SERIAL.lock().try_read_byte());
            match b {
                Some(b) => super::tty::on_serial_byte(b),
                None => break,
            }
        }
    });
    unsafe { Port8::new(COM1 + INT_ENABLE).write(0x01) };
    crate::arch::apic::route_isa_irq(4, SERIAL_VECTOR);
}

pub fn init() {
    SERIAL.lock().init();
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use fmt::Write;
    crate::arch::without_interrupts(|| {
        let _ = SERIAL.lock().write_fmt(args);
    });
}

/// Seri porta yazar.
#[macro_export]
macro_rules! serial_print {
    ($($arg:tt)*) => ($crate::drivers::serial::_print(format_args!($($arg)*)));
}

/// Seri porta satır yazar.
#[macro_export]
macro_rules! serial_println {
    () => ($crate::serial_print!("\n"));
    ($($arg:tt)*) => ($crate::serial_print!("{}\n", format_args!($($arg)*)));
}
