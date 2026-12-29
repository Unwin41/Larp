//! HTTP/1.1 ortak parçaları (RFC 9112): başlık ayrıştırma, gövde uzunluğu
//! kuralları, chunked kodlama/çözme ve tamponlu okuyucu. `fetch` ve `httpd`
//! kullanır. Yalnızca `core`/`alloc`; taşıma `Io` arayüzüyle soyut.

use crate::dil;
use alloc::string::String;
use alloc::vec::Vec;

/// Bayt akışı (TCP ya da TLS)
pub trait Io {
    /// En az bir bayt okur; bağlantı kapandıysa 0
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()>;
    fn write_all(&mut self, data: &[u8]) -> Result<(), ()>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Taşıma hatası
    Io,
    /// Bağlantı ileti ortasında kapandı
    Truncated,
    /// Bozuk başlık ya da chunk
    Malformed(&'static str),
    /// Sınır aşıldı (başlık ya da gövde çok büyük)
    TooLarge,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Io => dil!(write!(f, "bağlantı hatası" => "connection error")),
            Error::Truncated => dil!(write!(f, "bağlantı ileti bitmeden kapandı" => "the connection closed before the message ended")),
            Error::Malformed(m) => dil!(write!(f, "bozuk HTTP iletisi: {m}" => "malformed HTTP message: {m}")),
            Error::TooLarge => dil!(write!(f, "ileti çok büyük" => "message too large")),
        }
    }
}

/// İstek ya da durum satırı ve başlıklar
#[derive(Debug, Clone, Default)]
pub struct Head {
    pub first: String,
    pub headers: Vec<(String, String)>,
}

impl Head {
    /// Başlık değeri (ad büyük/küçük harf duyarsız; birden çoksa ilki)
    pub fn get(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// Virgüllü bir başlıkta belirteç var mı (ör. Connection: keep-alive, Upgrade)
    pub fn has_token(&self, name: &str, token: &str) -> bool {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .any(|(_, v)| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
    }

    /// İstek satırı: (yöntem, hedef, sürüm)
    pub fn request_line(&self) -> Option<(&str, &str, &str)> {
        let mut it = self.first.split(' ');
        let (m, t, v) = (it.next()?, it.next()?, it.next()?);
        (it.next().is_none() && v.starts_with("HTTP/1.")).then_some((m, t, v))
    }

    /// Durum satırı: (sürüm, kod, açıklama)
    pub fn status_line(&self) -> Option<(&str, u16, &str)> {
        let mut it = self.first.splitn(3, ' ');
        let v = it.next()?;
        let code = it.next()?.parse().ok()?;
        v.starts_with("HTTP/1.").then_some((v, code, it.next().unwrap_or("")))
    }
}

/// Başlık bloğunu (boş satır hariç) ayrıştırır.
pub fn parse_head(raw: &[u8]) -> Result<Head, Error> {
    let text = core::str::from_utf8(raw).map_err(|_| Error::Malformed(dil!("UTF-8 olmayan başlık", "header is not UTF-8")))?;
    let mut lines = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
    let first = lines.next().ok_or(Error::Malformed(dil!("boş ileti", "empty message")))?;
    let mut head = Head { first: String::from(first), headers: Vec::new() };
    for l in lines {
        if l.is_empty() {
            continue;
        }
        if l.starts_with(' ') || l.starts_with('\t') {
            return Err(Error::Malformed(dil!("katlanmış başlık", "folded header")));
        }
        let (k, v) = l.split_once(':').ok_or(Error::Malformed(dil!("':' olmayan başlık", "header without ':'")))?;
        if k.is_empty() || k.contains(' ') {
            return Err(Error::Malformed(dil!("geçersiz başlık adı", "invalid header name")));
        }
        head.headers.push((String::from(k), String::from(v.trim())));
    }
    Ok(head)
}

/// İleti gövdesinin nasıl sınırlandığı
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Body {
    None,
    Length(u64),
    Chunked,
    /// Bağlantı kapanana kadar (yalnızca yanıtlar)
    UntilClose,
}

fn length_or_chunked(head: &Head) -> Result<Option<Body>, Error> {
    if let Some(te) = head.get("transfer-encoding") {
        // Son kodlama chunked olmalı; Content-Length ile birlikte gelirse yok sayılır (RFC 9112 §6.3)
        return if te.split(',').next_back().is_some_and(|t| t.trim().eq_ignore_ascii_case("chunked")) {
            Ok(Some(Body::Chunked))
        } else {
            Err(Error::Malformed(dil!("desteklenmeyen Transfer-Encoding", "unsupported Transfer-Encoding")))
        };
    }
    let lens: Vec<&str> = head.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.as_str()).collect();
    match lens.first() {
        None => Ok(None),
        Some(first) => {
            if lens.iter().any(|l| l != first) {
                return Err(Error::Malformed(dil!("çelişen Content-Length", "conflicting Content-Length")));
            }
            first.parse::<u64>().map(|n| Some(Body::Length(n))).map_err(|_| Error::Malformed(dil!("geçersiz Content-Length", "invalid Content-Length")))
        }
    }
}

/// İstek gövdesi
pub fn request_body(head: &Head) -> Result<Body, Error> {
    Ok(length_or_chunked(head)?.unwrap_or(Body::None))
}

/// Yanıt gövdesi (`head_request`: istek HEAD idi)
pub fn response_body(head: &Head, head_request: bool) -> Result<Body, Error> {
    let code = head.status_line().map(|s| s.1).unwrap_or(200);
    if head_request || (100..200).contains(&code) || code == 204 || code == 304 {
        return Ok(Body::None);
    }
    Ok(length_or_chunked(head)?.unwrap_or(Body::UntilClose))
}

/// Bağlantı bu iletiden sonra açık kalabilir mi
pub fn keep_alive(head: &Head, version: &str) -> bool {
    if head.has_token("connection", "close") {
        return false;
    }
    version == "HTTP/1.1" || head.has_token("connection", "keep-alive")
}

/// Bir chunk (boş veri için son chunk)
pub fn chunk(data: &[u8]) -> Vec<u8> {
    let mut v = alloc::format!("{:x}\r\n", data.len()).into_bytes();
    v.extend_from_slice(data);
    v.extend_from_slice(b"\r\n");
    v
}

pub const LAST_CHUNK: &[u8] = b"0\r\n\r\n";

/// Tamponlu okuyucu: başlık, sabit uzunluk, chunked ve kapanışa kadar okuma
pub struct Reader<T: Io> {
    pub io: T,
    buf: Vec<u8>,
    pos: usize,
}

impl<T: Io> Reader<T> {
    pub fn new(io: T) -> Self {
        Reader { io, buf: Vec::new(), pos: 0 }
    }

    /// Tamponda okunmamış bayt var mı (ardışık istekler)
    pub fn buffered(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Akışı ve okunup kullanılmamış baytları geri verir (protokol değişince).
    pub fn into_parts(self) -> (T, Vec<u8>) {
        let rest = self.buf[self.pos..].to_vec();
        (self.io, rest)
    }

    fn fill(&mut self) -> Result<bool, Error> {
        if self.pos > 0 && self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
        let mut tmp = [0u8; 8192];
        let n = self.io.read(&mut tmp).map_err(|_| Error::Io)?;
        self.buf.extend_from_slice(&tmp[..n]);
        Ok(n > 0)
    }

    /// Boş satıra kadar başlığı okur. Hiç bayt gelmeden bağlantı kapandıysa None.
    pub fn head(&mut self, max: usize) -> Result<Option<Head>, Error> {
        loop {
            let data = &self.buf[self.pos..];
            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n").map(|i| (i, 4)).or_else(|| data.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2))) {
                let raw = data[..end.0].to_vec();
                self.pos += end.0 + end.1;
                return parse_head(&raw).map(Some);
            }
            if data.len() > max {
                return Err(Error::TooLarge);
            }
            let empty = data.is_empty();
            if !self.fill()? {
                return if empty { Ok(None) } else { Err(Error::Truncated) };
            }
        }
    }

    /// Bir satır (CRLF'siz)
    fn line(&mut self, max: usize) -> Result<String, Error> {
        loop {
            let data = &self.buf[self.pos..];
            if let Some(i) = data.iter().position(|&b| b == b'\n') {
                let l = String::from_utf8_lossy(&data[..i]).trim_end_matches('\r').into();
                self.pos += i + 1;
                return Ok(l);
            }
            if data.len() > max {
                return Err(Error::TooLarge);
            }
            if !self.fill()? {
                return Err(Error::Truncated);
            }
        }
    }

    /// Gövdeyi okuyup parça parça `sink`'e verir; `sink` false dönerse durur.
    /// `limit`: en çok bayt (sınırsız için u64::MAX).
    pub fn body(&mut self, kind: Body, limit: u64, sink: &mut dyn FnMut(&[u8]) -> bool) -> Result<u64, Error> {
        let mut total = 0u64;
        let mut give = |this: &mut Self, n: usize, total: &mut u64| -> Result<bool, Error> {
            *total += n as u64;
            if *total > limit {
                return Err(Error::TooLarge);
            }
            let ok = sink(&this.buf[this.pos..this.pos + n]);
            this.pos += n;
            Ok(ok)
        };
        match kind {
            Body::None => {}
            Body::Length(mut left) => {
                while left > 0 {
                    if self.buffered() == 0 && !self.fill()? {
                        return Err(Error::Truncated);
                    }
                    let n = (self.buffered() as u64).min(left) as usize;
                    left -= n as u64;
                    if !give(self, n, &mut total)? {
                        break;
                    }
                }
            }
            Body::Chunked => loop {
                let l = self.line(1024)?;
                let size_s = l.split(';').next().unwrap_or("").trim();
                let mut size = u64::from_str_radix(size_s, 16).map_err(|_| Error::Malformed(dil!("geçersiz chunk boyu", "invalid chunk size")))?;
                if size == 0 {
                    // Ek başlıklar (trailer) ve son boş satır
                    while !self.line(8192)?.is_empty() {}
                    break;
                }
                while size > 0 {
                    if self.buffered() == 0 && !self.fill()? {
                        return Err(Error::Truncated);
                    }
                    let n = (self.buffered() as u64).min(size) as usize;
                    size -= n as u64;
                    if !give(self, n, &mut total)? {
                        return Ok(total);
                    }
                }
                if !self.line(2)?.is_empty() {
                    return Err(Error::Malformed(dil!("chunk sonunda CRLF yok", "no CRLF after chunk")));
                }
            },
            Body::UntilClose => loop {
                if self.buffered() == 0 && !self.fill()? {
                    break;
                }
                let n = self.buffered();
                if !give(self, n, &mut total)? {
                    break;
                }
            },
        }
        Ok(total)
    }
}

/// %XX çözme (+ boşluk değil; o yalnızca sorgu dizgesinde)
pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = ((b[i + 1] as char).to_digit(16), (b[i + 2] as char).to_digit(16)) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Göreli Location başlığını tam URL'ye çevirir
pub fn resolve_location(base: &str, loc: &str) -> String {
    if loc.contains("://") {
        return String::from(loc);
    }
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    let host = rest.split('/').next().unwrap_or("");
    if loc.starts_with("//") {
        return alloc::format!("{scheme}:{loc}");
    }
    if loc.starts_with('/') {
        return alloc::format!("{scheme}://{host}{loc}");
    }
    // Göreli: tabanın dizinine
    let path = &rest[host.len()..];
    let path = path.split(['?', '#']).next().unwrap_or("");
    let dir = match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "/",
    };
    alloc::format!("{scheme}://{host}{dir}{loc}")
}
