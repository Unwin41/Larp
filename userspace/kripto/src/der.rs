//! DER (ASN.1) okuyucu: X.509 ve imzalar için yeterli alt küme.

pub const BOOLEAN: u8 = 0x01;
pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OCTET_STRING: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const UTF8_STRING: u8 = 0x0c;
pub const PRINTABLE_STRING: u8 = 0x13;
pub const IA5_STRING: u8 = 0x16;
pub const UTC_TIME: u8 = 0x17;
pub const GENERALIZED_TIME: u8 = 0x18;
pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;

/// Bağlama özgü, yapılı etiket: [n]
pub const fn ctx(n: u8) -> u8 {
    0xa0 | n
}

#[derive(Clone, Copy)]
pub struct Der<'a> {
    data: &'a [u8],
}

impl<'a> Der<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Der { data }
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.data
    }

    pub fn peek_tag(&self) -> Option<u8> {
        self.data.first().copied()
    }

    /// (etiket, içerik, öğenin tamamı)
    pub fn read_tlv(&mut self) -> Option<(u8, &'a [u8], &'a [u8])> {
        let d = self.data;
        if d.len() < 2 {
            return None;
        }
        let tag = d[0];
        if tag & 0x1f == 0x1f {
            return None; // çok baytlı etiketler desteklenmiyor
        }
        let (len, hdr) = if d[1] < 0x80 {
            (d[1] as usize, 2)
        } else {
            let n = (d[1] & 0x7f) as usize;
            if n == 0 || n > 4 || d.len() < 2 + n {
                return None;
            }
            let mut l = 0usize;
            for &b in &d[2..2 + n] {
                l = (l << 8) | b as usize;
            }
            (l, 2 + n)
        };
        let end = hdr.checked_add(len)?;
        if end > d.len() {
            return None;
        }
        self.data = &d[end..];
        Some((tag, &d[hdr..end], &d[..end]))
    }

    /// Beklenen etiketli öğenin içeriğini okuyucu olarak döner
    pub fn read(&mut self, tag: u8) -> Option<Der<'a>> {
        self.read_bytes(tag).map(Der::new)
    }

    pub fn read_bytes(&mut self, tag: u8) -> Option<&'a [u8]> {
        if self.peek_tag()? != tag {
            return None;
        }
        self.read_tlv().map(|(_, c, _)| c)
    }

    /// Öğenin tamamı (etiket ve uzunluk dahil)
    pub fn read_raw(&mut self, tag: u8) -> Option<&'a [u8]> {
        if self.peek_tag()? != tag {
            return None;
        }
        self.read_tlv().map(|(_, _, raw)| raw)
    }

    /// Varsa isteğe bağlı öğe
    pub fn optional(&mut self, tag: u8) -> Option<Der<'a>> {
        if self.peek_tag() == Some(tag) { self.read(tag) } else { None }
    }

    pub fn skip(&mut self) -> Option<()> {
        self.read_tlv().map(|_| ())
    }

    /// Pozitif INTEGER (baştaki 0x00 atılır)
    pub fn read_uint(&mut self) -> Option<&'a [u8]> {
        let c = self.read_bytes(INTEGER)?;
        if c.is_empty() || c[0] & 0x80 != 0 {
            return None;
        }
        let mut c = c;
        while c.len() > 1 && c[0] == 0 {
            c = &c[1..];
        }
        Some(c)
    }

    pub fn read_small_uint(&mut self) -> Option<u64> {
        let c = self.read_uint()?;
        if c.len() > 8 {
            return None;
        }
        Some(c.iter().fold(0u64, |a, &b| (a << 8) | b as u64))
    }

    pub fn read_oid(&mut self) -> Option<&'a [u8]> {
        self.read_bytes(OID)
    }

    pub fn read_bool(&mut self) -> Option<bool> {
        let c = self.read_bytes(BOOLEAN)?;
        (c.len() == 1).then(|| c[0] != 0)
    }

    /// BIT STRING içeriği (kullanılmayan bit sayısı 0 olmalı)
    pub fn read_bits(&mut self) -> Option<&'a [u8]> {
        let c = self.read_bytes(BIT_STRING)?;
        if c.is_empty() || c[0] != 0 {
            return None;
        }
        Some(&c[1..])
    }
}

/// Noktalı OID metni (hata iletileri için)
pub fn oid_string(oid: &[u8]) -> alloc::string::String {
    use core::fmt::Write;
    let mut s = alloc::string::String::new();
    if oid.is_empty() {
        return s;
    }
    let _ = write!(s, "{}.{}", oid[0] / 40, oid[0] % 40);
    let mut v: u64 = 0;
    for &b in &oid[1..] {
        v = (v << 7) | (b & 0x7f) as u64;
        if b & 0x80 == 0 {
            let _ = write!(s, ".{v}");
            v = 0;
        }
    }
    s
}
