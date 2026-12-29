//! `gui`, `liblarp` ve çekirdek modüllerinin ana makinede derlenmesi için gereken en
//! küçük karşılıklar. Davranışı sınanan kod burada değildir.

pub mod fs {
    pub fn read(path: &str) -> std::io::Result<Vec<u8>> {
        // Sistem dosyaları depodaki kopyalarından okunur
        match path.strip_prefix("/usr/share/") {
            Some(p) => std::fs::read(format!("{}/../../base/usr/share/{p}", env!("CARGO_MANIFEST_DIR"))),
            None => std::fs::read(path),
        }
    }

    pub type KResult<T> = Result<T, isize>;

    pub mod devfs {
        pub fn random_u64() -> u64 {
            crate::net::sim::random()
        }
    }
}

/// Çekirdeğin kilit ve bekleme kuyruğu. Tek iş parçacığı vardır: beklemek,
/// koşul sağlanana dek benzetimi ilerletmektir.
pub mod sync {
    pub struct IrqMutex<T>(std::sync::Mutex<T>);

    impl<T> IrqMutex<T> {
        pub const fn new(v: T) -> Self {
            IrqMutex(std::sync::Mutex::new(v))
        }
        pub fn lock(&self) -> std::sync::MutexGuard<'_, T> {
            self.0.lock().unwrap_or_else(|e| e.into_inner())
        }
    }

    pub use IrqMutex as Mutex;

    pub struct WaitQueue;

    impl WaitQueue {
        pub const fn new() -> Self {
            WaitQueue
        }
        pub fn wake_all(&self) {}
        /// 300 benzetim saniyesinde sağlanmazsa `false` (sinyalle kesilmiş gibi)
        pub fn wait_until(&self, cond: impl FnMut() -> bool) -> bool {
            self.wait_until_timeout(cond, 300_000_000_000)
        }
        pub fn wait_until_timeout(&self, mut cond: impl FnMut() -> bool, ns: u64) -> bool {
            let end = crate::net::sim::now_us() + ns / 1000;
            while !cond() {
                if crate::net::sim::now_us() > end {
                    return false;
                }
                crate::net::sim::step();
            }
            true
        }
    }
}

pub mod time {
    pub fn uptime_ns() -> u64 {
        crate::net::sim::now_us() * 1000
    }
    pub fn uptime_ms() -> u64 {
        crate::net::sim::now_us() / 1000
    }
}

pub mod mm {
    pub mod frame {
        pub struct Stats {
            pub total_bytes: u64,
        }
        /// 160 MB'lık makine
        pub fn stats() -> Stats {
            Stats { total_bytes: 160 << 20 }
        }
    }
}

pub mod disk {
    pub fn crc32(data: &[u8]) -> u32 {
        crc32_update(0, data)
    }

    pub fn crc32_update(crc: u32, data: &[u8]) -> u32 {
        !data.iter().fold(!crc, |c, &b| (0..8).fold(c ^ b as u32, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 }))
    }
}
