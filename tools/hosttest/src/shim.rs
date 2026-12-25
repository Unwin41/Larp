//! `gui`, `liblarp` ve çekirdek modüllerinin ana makinede derlenmesi için gereken en
//! küçük karşılıklar. Davranışı sınanan kod burada değildir.

pub mod fs {
    pub fn read(path: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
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

    pub struct WaitQueue;

    impl WaitQueue {
        pub const fn new() -> Self {
            WaitQueue
        }
        pub fn wake_all(&self) {}
        /// 300 benzetim saniyesinde sağlanmazsa `false` (sinyalle kesilmiş gibi)
        pub fn wait_until(&self, mut cond: impl FnMut() -> bool) -> bool {
            let end = crate::net::sim::now_us() + 300_000_000;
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

pub mod gfx {
    #[derive(Clone, Copy)]
    pub struct Rect {
        pub x: i32,
        pub y: i32,
        pub w: i32,
        pub h: i32,
    }

    impl Rect {
        pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
            Rect { x, y, w, h }
        }
        pub fn right(&self) -> i32 {
            self.x + self.w
        }
        pub fn bottom(&self) -> i32 {
            self.y + self.h
        }
        pub fn is_empty(&self) -> bool {
            self.w <= 0 || self.h <= 0
        }
        pub fn intersect(&self, o: &Rect) -> Rect {
            let (x, y) = (self.x.max(o.x), self.y.max(o.y));
            Rect::new(x, y, self.right().min(o.right()) - x, self.bottom().min(o.bottom()) - y)
        }
    }

    pub struct Canvas {
        pub w: i32,
        pub h: i32,
        pub px: Vec<u32>,
        pub clip: Rect,
    }

    impl Canvas {
        pub fn bounds(&self) -> Rect {
            Rect::new(0, 0, self.w, self.h)
        }
    }

    pub fn mix(a: u32, b: u32, t: u32) -> u32 {
        [16, 8, 0].iter().fold(0, |v, s| {
            let (x, y) = (a >> s & 0xff, b >> s & 0xff);
            v | ((x * (255 - t) + y * t) / 255) << s
        })
    }
}
