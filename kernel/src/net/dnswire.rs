//! DNS ileti biçimi (RFC 1035): sorgu kurma ve yanıt çözme.
//!
//! Yalnızca `alloc` kullanır; ana makinede birim testleriyle de derlenir
//! (tools/hosttest).

use alloc::string::String;
use alloc::vec::Vec;

pub const TYPE_A: u16 = 1;
pub const TYPE_CNAME: u16 = 5;
pub const TYPE_AAAA: u16 = 28;

/// Yanıt çözme sonucu
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// Ad yok (NXDOMAIN)
    NoName,
    /// Sunucu hatası (RCODE)
    Failure(u8),
    /// Kayıtlar (boş olabilir: ad var, istenen türde kayıt yok)
    Records(Answer),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// (adres, TTL saniye)
    pub a: Vec<([u8; 4], u32)>,
    pub aaaa: Vec<([u8; 16], u32)>,
    /// (takma addan → hedef ad) zinciri, yanıttaki sırayla
    pub cnames: Vec<(String, String)>,
}

impl Answer {
    /// Sorulan adın takma ad zinciri sonundaki asıl adı.
    pub fn canonical(&self, name: &str) -> String {
        let mut cur = String::from(name);
        for _ in 0..16 {
            match self.cnames.iter().find(|(from, _)| from.eq_ignore_ascii_case(&cur)) {
                Some((_, to)) => cur = to.clone(),
                None => break,
            }
        }
        cur
    }
}

/// Özyinelemeli sorgu iletisi kurar. Geçersiz adda `None`.
pub fn build_query(id: u16, name: &str, qtype: u16) -> Option<Vec<u8>> {
    let name = name.trim_end_matches('.');
    if name.is_empty() || name.len() > 253 {
        return None;
    }
    let mut q = Vec::with_capacity(18 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&0x0100u16.to_be_bytes()); // RD
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&[0, 1]); // IN
    Some(q)
}

/// `i` konumundaki (sıkıştırılmış olabilir) adı okur; ad ve adın ardındaki
/// konumu döner.
pub fn read_name(p: &[u8], mut i: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *p.get(i)? as usize;
        if len == 0 {
            return Some((out, end.unwrap_or(i + 1)));
        }
        if len & 0xC0 == 0xC0 {
            let target = ((len & 0x3F) << 8) | *p.get(i + 1)? as usize;
            if end.is_none() {
                end = Some(i + 2);
            }
            jumps += 1;
            if jumps > 32 || target >= p.len() {
                return None; // döngülü ya da bozuk işaretçi
            }
            i = target;
            continue;
        }
        if len & 0xC0 != 0 {
            return None;
        }
        let label = p.get(i + 1..i + 1 + len)?;
        if !out.is_empty() {
            out.push('.');
        }
        for &b in label {
            out.push(b.to_ascii_lowercase() as char);
        }
        if out.len() > 255 {
            return None;
        }
        i += 1 + len;
    }
}

/// Yanıtı çözer. Kimlik uymuyorsa ya da ileti bozuksa `None` (yok sayılır).
pub fn parse_reply(p: &[u8], id: u16) -> Option<Reply> {
    if p.len() < 12 || u16::from_be_bytes([p[0], p[1]]) != id || p[2] & 0x80 == 0 {
        return None;
    }
    match p[3] & 0x0F {
        0 => {}
        3 => return Some(Reply::NoName),
        rc => return Some(Reply::Failure(rc)),
    }
    let qd = u16::from_be_bytes([p[4], p[5]]);
    let an = u16::from_be_bytes([p[6], p[7]]);
    let mut i = 12;
    for _ in 0..qd {
        i = read_name(p, i)?.1 + 4;
    }
    let mut ans = Answer::default();
    for _ in 0..an {
        let (owner, j) = read_name(p, i)?;
        let h = p.get(j..j + 10)?;
        let ty = u16::from_be_bytes([h[0], h[1]]);
        let class = u16::from_be_bytes([h[2], h[3]]);
        let ttl = u32::from_be_bytes([h[4], h[5], h[6], h[7]]);
        let len = u16::from_be_bytes([h[8], h[9]]) as usize;
        let start = j + 10;
        let data = p.get(start..start + len)?;
        if class == 1 {
            match ty {
                TYPE_A if len == 4 => ans.a.push(([data[0], data[1], data[2], data[3]], ttl)),
                TYPE_AAAA if len == 16 => {
                    let mut a = [0u8; 16];
                    a.copy_from_slice(data);
                    ans.aaaa.push((a, ttl));
                }
                TYPE_CNAME => {
                    let (target, _) = read_name(p, start)?;
                    ans.cnames.push((owner, target));
                }
                _ => {}
            }
        }
        i = start + len;
    }
    Some(Reply::Records(ans))
}
