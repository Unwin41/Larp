//! İnternet sağlama toplamı (RFC 1071). Ana makinede de test edilir.

pub fn sum16(data: &[u8], mut acc: u32) -> u32 {
    let mut chunks = data.chunks_exact(2);
    for c in &mut chunks {
        acc += u16::from_be_bytes([c[0], c[1]]) as u32;
    }
    if let [b] = chunks.remainder() {
        acc += (*b as u32) << 8;
    }
    acc
}

pub fn fold(mut acc: u32) -> u16 {
    while acc >> 16 != 0 {
        acc = (acc & 0xFFFF) + (acc >> 16);
    }
    !(acc as u16)
}

pub fn checksum(data: &[u8]) -> u16 {
    fold(sum16(data, 0))
}

/// TCP/UDP/ICMPv6 sözde başlığıyla sağlama toplamı. Adresler 4 ya da 16
/// bayttır; eşlenmiş IPv4 adresi de aynı sonucu verir (0xFFFF toplamı değiştirmez).
pub fn transport_checksum(src: &[u8], dst: &[u8], proto: u8, segment: &[u8]) -> u16 {
    let mut acc = sum16(src, 0);
    acc = sum16(dst, acc);
    acc += proto as u32;
    acc += segment.len() as u32;
    fold(sum16(segment, acc))
}
