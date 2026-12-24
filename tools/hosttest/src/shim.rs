//! `gui` ve `liblarp` modüllerinin ana makinede derlenmesi için gereken en
//! küçük karşılıklar. Davranışı sınanan kod burada değildir.

pub mod fs {
    pub fn read(path: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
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
