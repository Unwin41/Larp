//! TLS 1.3 istemcisini (kripto::tls) bir sunucuya karşı dener.
//! kullanım: tls-dene ADRES:PORT AD KÖKLER.pem [VEKİL:PORT|-] [YOL]

use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("kullanım: tls-dene ADRES:PORT AD KÖKLER.pem [VEKİL:PORT|-] [YOL]");
        std::process::exit(2);
    }
    tls_test(&a);
}

struct Tcp(std::net::TcpStream);
impl kripto::tls::Transport for Tcp {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        use std::io::Read;
        match self.0.read(buf) {
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {
                eprintln!("(sıfırlandı)");
                Ok(0)
            }
            r => r.map_err(|e| e.to_string()),
        }
    }
    fn write_all(&mut self, d: &[u8]) -> Result<(), String> {
        use std::io::Write;
        self.0.write_all(d).map_err(|e| e.to_string())
    }
}
struct Urandom;
impl kripto::util::Rng for Urandom {
    fn fill(&mut self, out: &mut [u8]) {
        use std::io::Read;
        std::fs::File::open("/dev/urandom").unwrap().read_exact(out).unwrap();
    }
}

// tls ADRES ADI KÖK.pem [proxy] [path]
fn tls_test(a: &[String]) {
    use std::io::{Read, Write};
    let roots = kripto::x509::RootStore::from_pem(&std::fs::read_to_string(&a[2]).unwrap());
    let proxy = a.get(3).filter(|s| s.as_str() != "-").cloned();
    let path = a.get(4).cloned().unwrap_or_else(|| "/".into());
    let mut s = std::net::TcpStream::connect(proxy.as_deref().unwrap_or(&a[0])).unwrap();
    if proxy.is_some() {
        write!(s, "CONNECT {} HTTP/1.1\r\nHost: {}\r\n\r\n", a[0], a[0]).unwrap();
        let mut resp = Vec::new();
        let mut b = [0u8; 1];
        while !resp.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut b).unwrap();
            resp.push(b[0]);
        }
        let first = String::from_utf8_lossy(&resp);
        if !first.contains(" 200") {
            println!("HATA vekil: {}", first.lines().next().unwrap_or(""));
            return;
        }
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let cfg = kripto::tls::Config { host: &a[1], roots: &roots, now, insecure: false, alpn: &["http/1.1"] };
    let t0 = Instant::now();
    let mut c = match kripto::tls::Client::connect(Tcp(s), &cfg, &mut Urandom) {
        Ok(c) => c,
        Err(e) => {
            println!("HATA {e}");
            return;
        }
    };
    let hs = t0.elapsed();
    c.write(format!("GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", a[1]).as_bytes()).unwrap();
    let mut body = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match c.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&buf[..n]),
            Err(e) => {
                println!("HATA okuma: {e}");
                return;
            }
        }
    }
    let first = String::from_utf8_lossy(&body).lines().next().unwrap_or("").to_string();
    println!(
        "TAMAM {} {} alpn={:?} doğrulandı={} özne={} veren={} {} bayt el-sıkışma={:?} ilk-satır={first:?}",
        c.info.suite, c.info.group, c.info.alpn, c.info.verified, c.info.subject, c.info.issuer, body.len(), hs
    );
}
