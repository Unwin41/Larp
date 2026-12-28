//! Ağ adresi: IPv4 ve IPv6 için ortak tür. IPv4 adresleri "eşlenmiş" biçimde
//! (`::ffff:a.b.c.d`) tutulur; soketler ikisini de aynı yolla taşır.

use core::fmt;

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Addr(pub [u8; 16]);

impl Addr {
    /// "Her adres" (`::`)
    pub const ANY: Addr = Addr([0; 16]);
    /// Yerel döngü (`::1`)
    pub const LOOPBACK6: Addr = Addr([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);

    pub const fn v4(ip: [u8; 4]) -> Addr {
        Addr([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, ip[0], ip[1], ip[2], ip[3]])
    }

    /// IPv4 adresiyse dört baytı
    pub fn as_v4(&self) -> Option<[u8; 4]> {
        (self.0[..12] == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF]).then(|| [self.0[12], self.0[13], self.0[14], self.0[15]])
    }

    pub fn is_v4(&self) -> bool {
        self.as_v4().is_some()
    }

    /// `::` ya da `0.0.0.0`
    pub fn is_any(&self) -> bool {
        *self == Addr::ANY || self.as_v4() == Some([0; 4])
    }

    pub fn is_loopback(&self) -> bool {
        *self == Addr::LOOPBACK6 || self.as_v4().is_some_and(|a| a[0] == 127)
    }

    /// Yalnızca bağlı ağda geçerli (`fe80::/10`)
    pub fn is_link_local(&self) -> bool {
        self.0[0] == 0xFE && self.0[1] & 0xC0 == 0x80
    }

    pub fn is_multicast(&self) -> bool {
        self.0[0] == 0xFF || self.as_v4().is_some_and(|a| a[0] & 0xF0 == 0xE0)
    }

    /// İnternette yönlendirilen IPv6 adresi (`2000::/3`)
    pub fn is_global6(&self) -> bool {
        self.0[0] & 0xE0 == 0x20
    }

    /// İlk `bits` biti aynı mı?
    pub fn same_prefix(&self, other: &Addr, bits: u8) -> bool {
        let n = (bits.min(128) / 8) as usize;
        let rest = bits.min(128) % 8;
        self.0[..n] == other.0[..n] && (rest == 0 || (self.0[n] ^ other.0[n]) >> (8 - rest) == 0)
    }

    /// `a.b.c.d` ya da IPv6 yazımı (`2001:db8::1`, `::ffff:1.2.3.4`)
    pub fn parse(s: &str) -> Option<Addr> {
        if !s.contains(':') {
            return parse_v4(s).map(Addr::v4);
        }
        s.parse::<core::net::Ipv6Addr>().ok().map(|a| Addr(a.octets()))
    }
}

/// "a.b.c.d"
pub fn parse_v4(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut n = 0;
    for part in s.split('.') {
        if n == 4 || part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out[n] = part.parse().ok()?;
        n += 1;
    }
    (n == 4).then_some(out)
}

impl fmt::Display for Addr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.as_v4() {
            Some(a) => fmt::Display::fmt(&core::net::Ipv4Addr::from(a), f),
            None => fmt::Display::fmt(&core::net::Ipv6Addr::from(self.0), f),
        }
    }
}

impl fmt::Debug for Addr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl From<[u8; 4]> for Addr {
    fn from(ip: [u8; 4]) -> Addr {
        Addr::v4(ip)
    }
}

/// Adres ve port: `1.2.3.4:80`, `[::1]:80`
pub struct HostPort(pub Addr, pub u16);

impl fmt::Display for HostPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_v4() { write!(f, "{}:{}", self.0, self.1) } else { write!(f, "[{}]:{}", self.0, self.1) }
    }
}
