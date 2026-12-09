//! `log` crate'i için kernel log arka ucu.
//!
//! Her kayıt seri porta ve (varsa) ekran konsoluna renkli olarak yazılır.

use log::{Level, LevelFilter, Log, Metadata, Record};

/// Ekrana yazılacak en ayrıntılı seviye (seri port `log::max_level()` kullanır).
const SCREEN_LEVEL: Level = Level::Info;

struct KernelLogger;

static LOGGER: KernelLogger = KernelLogger;

impl Log for KernelLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let (color, label) = match record.level() {
            Level::Error => ("\x1b[1;31m", "HATA "),
            Level::Warn => ("\x1b[1;33m", "UYARI"),
            Level::Info => ("\x1b[1;32m", "BİLGİ"),
            Level::Debug => ("\x1b[1;34m", "DEBUG"),
            Level::Trace => ("\x1b[1;90m", "İZ   "),
        };
        let module = match record.module_path() {
            Some("kernel") | None => "init",
            Some(m) => m.rsplit("::").next().unwrap_or(m),
        };
        remember(label.trim(), module, record.args());
        let line = format_args!(
            "{color}{label}\x1b[0m \x1b[90m{module:<10}\x1b[0m {}\n",
            record.args()
        );
        crate::drivers::serial::_print(line);
        // Ekran daha sade: yalnızca `SCREEN_LEVEL` ve üstü.
        if record.level() <= SCREEN_LEVEL {
            crate::drivers::console::_print(line);
        }
    }

    fn flush(&self) {}
}

/// Kernel log geçmişi (dmesg / /proc/kmsg için), renk kodları olmadan.
const HISTORY_SIZE: usize = 64 * 1024;

struct History {
    buf: [u8; HISTORY_SIZE],
    head: usize,
    len: usize,
}

static HISTORY: spin::Mutex<History> = spin::Mutex::new(History {
    buf: [0; HISTORY_SIZE],
    head: 0,
    len: 0,
});

impl core::fmt::Write for History {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            let idx = (self.head + self.len) % HISTORY_SIZE;
            self.buf[idx] = b;
            if self.len == HISTORY_SIZE {
                self.head = (self.head + 1) % HISTORY_SIZE;
            } else {
                self.len += 1;
            }
        }
        Ok(())
    }
}

fn remember(level: &str, module: &str, args: &core::fmt::Arguments) {
    use core::fmt::Write;
    let ms = crate::time::uptime_ms();
    crate::arch::without_interrupts(|| {
        let mut h = HISTORY.lock();
        let _ = writeln!(
            h,
            "[{:>5}.{:03}] {level} {module}: {args}",
            ms / 1000,
            ms % 1000
        );
    });
}

/// Log geçmişini metin olarak döner.
pub fn history() -> alloc::string::String {
    crate::arch::without_interrupts(|| {
        let h = HISTORY.lock();
        let mut v = alloc::vec::Vec::with_capacity(h.len);
        for i in 0..h.len {
            v.push(h.buf[(h.head + i) % HISTORY_SIZE]);
        }
        // Başta yarım kalmış UTF-8 dizisini atla.
        let start = v
            .iter()
            .position(|&b| b == b'\n')
            .map(|p| if h.len == HISTORY_SIZE { p + 1 } else { 0 })
            .unwrap_or(0);
        alloc::string::String::from_utf8_lossy(&v[start..]).into_owned()
    })
}

pub fn init(level: LevelFilter) {
    // set_logger yalnızca bir kez başarılı olur; ikinci çağrı sessizce yok sayılır.
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(level);
}
