//! En küçük DER okuyucusu (X.509 için): etiket-uzunluk-değer, OID, zaman.

/// Bir DER öğesi
#[derive(Clone, Copy, Debug)]
pub struct Tlv<'a> {
    pub tag: u8,
    /// İçerik
    pub value: &'a [u8],
    /// Başlık dahil tamamı (imzalanan TBS baytları ve ad karşılaştırması için)
    pub raw: &'a [u8],
}

pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;
pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OCTET_STRING: u8 = 0x04;
pub const OID: u8 = 0x06;
pub const BOOLEAN: u8 = 0x01;
pub const UTC_TIME: u8 = 0x17;
pub const GEN_TIME: u8 = 0x18;

/// Sıralı okuyucu
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn peek_tag(&self) -> Option<u8> {
        self.data.first().copied()
    }

    /// Sıradaki öğe
    pub fn next(&mut self) -> Option<Tlv<'a>> {
        let d = self.data;
        if d.len() < 2 {
            return None;
        }
        let tag = d[0];
        if tag & 0x1f == 0x1f {
            return None; // çok baytlı etiket: X.509'da kullanılmaz
        }
        let (len, hdr): (usize, usize) = match d[1] {
            l if l < 0x80 => (l as usize, 2),
            0x81 => (*d.get(2)? as usize, 3),
            0x82 => (u16::from_be_bytes([*d.get(2)?, *d.get(3)?]) as usize, 4),
            0x83 => (((*d.get(2)? as usize) << 16) | ((*d.get(3)? as usize) << 8) | *d.get(4)? as usize, 5),
            _ => return None,
        };
        let end = hdr.checked_add(len)?;
        if d.len() < end {
            return None;
        }
        self.data = &d[end..];
        Some(Tlv { tag, value: &d[hdr..end], raw: &d[..end] })
    }

    /// Belirli etiketli sıradaki öğe
    pub fn expect(&mut self, tag: u8) -> Option<Tlv<'a>> {
        let t = self.next()?;
        (t.tag == tag).then_some(t)
    }

    /// İsteğe bağlı öğe: etiket uyuyorsa okur
    pub fn optional(&mut self, tag: u8) -> Option<Tlv<'a>> {
        if self.peek_tag() == Some(tag) { self.next() } else { None }
    }
}

impl<'a> Tlv<'a> {
    pub fn reader(&self) -> Reader<'a> {
        Reader::new(self.value)
    }

    /// BIT STRING içeriği (kullanılmayan bit sayısı 0 olmalı)
    pub fn bit_string(&self) -> Option<&'a [u8]> {
        match self.value.split_first() {
            Some((0, rest)) if self.tag == BIT_STRING => Some(rest),
            _ => None,
        }
    }

    /// Pozitif INTEGER'ın baştaki sıfırları atılmış baytları
    pub fn unsigned(&self) -> Option<&'a [u8]> {
        if self.tag != INTEGER || self.value.is_empty() || self.value[0] & 0x80 != 0 {
            return None;
        }
        let v = self.value;
        Some(&v[v.iter().position(|&b| b != 0).unwrap_or(v.len() - 1)..])
    }
}

/// UTCTime ya da GeneralizedTime → Unix saniyesi (yalnızca "Z" biçimi)
pub fn time(t: &Tlv) -> Option<u64> {
    let s = core::str::from_utf8(t.value).ok()?;
    let s = s.strip_suffix('Z')?;
    let (year, rest) = match t.tag {
        UTC_TIME if s.len() == 12 => {
            let y: u64 = s[..2].parse().ok()?;
            (if y < 50 { 2000 + y } else { 1900 + y }, &s[2..])
        }
        GEN_TIME if s.len() == 14 => (s[..4].parse().ok()?, &s[4..]),
        _ => return None,
    };
    let n = |i: usize| -> Option<u64> { rest.get(i..i + 2)?.parse().ok() };
    let (mo, d, h, mi, se) = (n(0)?, n(2)?, n(4)?, n(6)?, n(8)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    // Gün sayısı (Howard Hinnant'ın algoritması)
    let (y, m) = if mo <= 2 { (year as i64 - 1, mo as i64 + 12) } else { (year as i64, mo as i64) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m - 3) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400) as u64 + h * 3600 + mi * 60 + se)
}
