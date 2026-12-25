//! `gui` ve `liblarp` modüllerinin ana makinede derlenmesi için gereken en
//! küçük karşılıklar. Davranışı sınanan kod burada değildir.

pub mod fs {
    pub fn read(path: &str) -> std::io::Result<Vec<u8>> {
        // Sistem dosyaları depodaki kopyalarından okunur
        match path.strip_prefix("/usr/share/") {
            Some(p) => std::fs::read(format!("{}/../../base/usr/share/{p}", env!("CARGO_MANIFEST_DIR"))),
            None => std::fs::read(path),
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
