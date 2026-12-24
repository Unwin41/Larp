//! liblarp::http: başlık ayrıştırma, gövde kuralları, chunked, ardışık istekler.

use crate::http::*;

/// Veriyi küçük parçalar hâlinde veren sahte bağlantı
struct Mock {
    data: Vec<u8>,
    pos: usize,
    step: usize,
}

impl Io for Mock {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        let n = self.step.min(buf.len()).min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
    fn write_all(&mut self, _: &[u8]) -> Result<(), ()> {
        Ok(())
    }
}

fn reader(s: &[u8], step: usize) -> Reader<Mock> {
    Reader::new(Mock { data: s.to_vec(), pos: 0, step })
}

fn body_of(r: &mut Reader<Mock>, kind: Body) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    r.body(kind, 1 << 20, &mut |d| {
        out.extend_from_slice(d);
        true
    })?;
    Ok(out)
}

#[test]
fn heads_and_body_rules() {
    let h = parse_head(b"GET /a?b=1 HTTP/1.1\r\nHost: x\r\nConnection: Keep-Alive, Upgrade\r\nContent-Length: 5").unwrap();
    assert_eq!(h.request_line(), Some(("GET", "/a?b=1", "HTTP/1.1")));
    assert_eq!(h.get("host"), Some("x"));
    assert!(h.has_token("connection", "keep-alive"));
    assert_eq!(request_body(&h).unwrap(), Body::Length(5));
    let r = parse_head(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\nContent-Length: 9").unwrap();
    assert_eq!(r.status_line(), Some(("HTTP/1.1", 200, "OK")));
    assert_eq!(response_body(&r, false).unwrap(), Body::Chunked);
    assert_eq!(response_body(&r, true).unwrap(), Body::None);
    let r = parse_head(b"HTTP/1.0 200 OK\r\nServer: x").unwrap();
    assert_eq!(response_body(&r, false).unwrap(), Body::UntilClose);
    assert!(!keep_alive(&r, "HTTP/1.0"));
    assert!(parse_head(b"HTTP/1.1 304 Not Modified").map(|h| response_body(&h, false).unwrap() == Body::None).unwrap());
    let bad = parse_head(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nContent-Length: 4").unwrap();
    assert!(response_body(&bad, false).is_err(), "çelişen Content-Length kabul edildi");
    assert!(parse_head(b"GET / HTTP/1.1\r\nKotu Baslik: x").is_err());
}

#[test]
fn chunked_and_pipelining() {
    let raw = b"POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n4;ext=1\r\nWiki\r\n6\r\npedia \r\nE\r\nin \r\n\r\nchunks.\r\n0\r\nX-Son: 1\r\n\r\nGET /ikinci HTTP/1.1\r\nHost: a\r\n\r\n";
    for step in [1, 3, 7, 1000] {
        let mut r = reader(raw, step);
        let h = r.head(8192).unwrap().unwrap();
        assert_eq!(body_of(&mut r, request_body(&h).unwrap()).unwrap(), b"Wikipedia in \r\n\r\nchunks.");
        let h2 = r.head(8192).unwrap().unwrap();
        assert_eq!(h2.request_line().unwrap().1, "/ikinci");
        assert!(r.head(8192).unwrap().is_none(), "temiz kapanış None olmalı");
    }
    // Kendi chunk kodlamamız çözülebiliyor
    let mut enc = chunk(b"merhaba ");
    enc.extend(chunk(b"dunya"));
    enc.extend_from_slice(LAST_CHUNK);
    assert_eq!(body_of(&mut reader(&enc, 2), Body::Chunked).unwrap(), b"merhaba dunya");
}

#[test]
fn errors_and_limits() {
    let mut r = reader(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nkisa", 4);
    let h = r.head(8192).unwrap().unwrap();
    assert_eq!(body_of(&mut r, response_body(&h, false).unwrap()), Err(Error::Truncated));
    let mut r = reader(b"zz\r\n", 4);
    assert!(body_of(&mut r, Body::Chunked).is_err());
    let mut r = reader(&[b'a'; 10000], 100);
    assert_eq!(r.head(1000).unwrap_err(), Error::TooLarge);
}

#[test]
fn locations() {
    assert_eq!(resolve_location("https://a.org/x/y.html?q", "z.html"), "https://a.org/x/z.html");
    assert_eq!(resolve_location("https://a.org/x/y", "/k"), "https://a.org/k");
    assert_eq!(resolve_location("http://a.org:8080/", "//b.org/p"), "http://b.org/p");
    assert_eq!(resolve_location("http://a.org", "https://c.org/"), "https://c.org/");
    assert_eq!(percent_decode("a%20b%zz"), b"a b%zz");
}
