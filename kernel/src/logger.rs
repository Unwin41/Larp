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
            Some(m) => m.strip_prefix("kernel::").unwrap_or(m),
        };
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

pub fn init(level: LevelFilter) {
    // set_logger yalnızca bir kez başarılı olur; ikinci çağrı sessizce yok sayılır.
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(level);
}
