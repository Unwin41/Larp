//! /bin/httpd — HTTP/1.1 dosya sunucusu ve CGI.
//!
//!   httpd [-p PORT] [DİZİN]
//!
//! - Her bağlantı ayrı iş parçacığında; HTTP/1.1'de bağlantı açık kalır
//!   (Connection: close'a ya da 15 sn boşta kalmaya dek), ardışık istekler
//!   sırayla yanıtlanır.
//! - DİZİN/cgi-bin/ altındaki dosyalar CGI'dır: ELF programlar doğrudan,
//!   .sh / .lsh betikleri lsh ile çalışır. Ortam: REQUEST_METHOD,
//!   QUERY_STRING, CONTENT_LENGTH, CONTENT_TYPE, SCRIPT_NAME, PATH_INFO,
//!   SERVER_PROTOCOL, SERVER_PORT, REMOTE_ADDR ve HTTP_* başlıkları. İstek
//!   gövdesi standart girişten okunur. Çıktının başındaki Status:,
//!   Content-Type:, Location: başlıkları yanıta geçer; gövde HTTP/1.1'de
//!   chunked olarak üretildikçe gönderilir.
//! - Dosyalar parça parça gönderilir; dizinler için index.html ya da liste.

#![no_std]
#![no_main]

use larp::dil;
use larp::fs::{self, File};
use larp::http::{self, Body, Head, Io, Reader};
use larp::net::{TcpListener, TcpStream, HostPort};
use larp::process::Command;
use larp::{String, Vec, cli, io, println, thread};

larp::main!(main);

fn mime(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "html" | "htm" => "text/html; charset=utf-8",
        "txt" | "md" | "rs" | "conf" | "sh" | "lsh" | "c" | "h" | "lua" => "text/plain; charset=utf-8",
        "css" => "text/css",
        "js" => "application/javascript",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "wav" => "audio/wav",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        _ if !path.contains('.') && !path.starts_with("/bin/") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn escape(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '&' => o.push_str("&amp;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
    }
    o
}

/// `..` ve fazlalık bileşenleri ayıklar.
fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let mut s = String::from("/");
    s.push_str(&parts.join("/"));
    s
}

/// Bağlantının yanıt tarafı
struct Resp<'a> {
    io: &'a mut TcpStream,
    version: &'a str,
    keep: bool,
    head_only: bool,
}

impl Resp<'_> {
    fn conn_hdr(&self) -> &'static str {
        if self.keep { "keep-alive" } else { "close" }
    }

    fn send(&mut self, code: u16, reason: &str, ctype: &str, body: &[u8], extra: &str) {
        let hdr = larp::format!(
            "{} {code} {reason}\r\nServer: larp-httpd/1.1\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: {}\r\n{extra}\r\n",
            self.version,
            body.len(),
            self.conn_hdr()
        );
        let _ = Io::write_all(self.io, hdr.as_bytes());
        if !self.head_only {
            let _ = Io::write_all(self.io, body);
        }
    }

    fn error(&mut self, code: u16, reason: &str) {
        let body = larp::format!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{code}</title></head><body><h1>{code} {reason}</h1><hr><i>larp-httpd</i></body></html>\n"
        );
        self.send(code, reason, "text/html; charset=utf-8", body.as_bytes(), "");
    }

    /// Dosyayı parça parça gönderir
    fn file(&mut self, path: &str, rel: &str) -> u16 {
        let Ok(f) = File::open(path) else {
            self.error(403, "Forbidden");
            return 403;
        };
        let size = f.stat().map(|s| s.size).unwrap_or(0);
        let hdr = larp::format!(
            "{} 200 OK\r\nServer: larp-httpd/1.1\r\nContent-Type: {}\r\nContent-Length: {size}\r\nConnection: {}\r\n\r\n",
            self.version,
            mime(rel),
            self.conn_hdr()
        );
        if Io::write_all(self.io, hdr.as_bytes()).is_err() {
            self.keep = false;
            return 200;
        }
        if !self.head_only {
            let mut buf = larp::vec![0u8; 32 * 1024];
            let mut sent = 0u64;
            while sent < size {
                match f.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if Io::write_all(self.io, &buf[..n]).is_err() {
                            break;
                        }
                        sent += n as u64;
                    }
                }
            }
            if sent < size {
                self.keep = false; // dosya küçüldü ya da bağlantı koptu
            }
        }
        200
    }
}

fn listing(rel: &str, full: &str) -> Option<String> {
    let mut entries = fs::read_dir(full).ok()?;
    entries.sort_by(|a, b| b.is_dir().cmp(&a.is_dir()).then(a.name.cmp(&b.name)));
    let title = escape(rel);
    let mut h = dil!(larp::format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
<style>body{{font-family:sans-serif;margin:2em;background:#f6f7fb}}a{{text-decoration:none;color:#2457c5}}\
td{{padding:2px 16px 2px 0}}h1{{font-weight:500}}</style></head><body><h1>Dizin: {title}</h1><table>" => "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
<style>body{{font-family:sans-serif;margin:2em;background:#f6f7fb}}a{{text-decoration:none;color:#2457c5}}\
td{{padding:2px 16px 2px 0}}h1{{font-weight:500}}</style></head><body><h1>Directory: {title}</h1><table>"
    ));
    if rel != "/" {
        h.push_str("<tr><td><a href=\"../\">../</a></td><td></td></tr>");
    }
    for e in entries {
        if e.name == "." || e.name == ".." {
            continue;
        }
        let name = escape(&e.name);
        let slash = if e.is_dir() { "/" } else { "" };
        let size = if e.is_dir() {
            String::from("-")
        } else {
            fs::metadata(&fs::join(full, &e.name)).map(|m| larp::format!("{}", m.size)).unwrap_or_default()
        };
        h.push_str(&larp::format!("<tr><td><a href=\"{name}{slash}\">{name}{slash}</a></td><td>{size}</td></tr>"));
    }
    h.push_str("</table><hr><i>larp-httpd — Larp OS</i></body></html>\n");
    Some(h)
}

/// CGI betiğini çalıştırır ve çıktısını yanıta aktarır.
fn cgi(r: &mut Resp, script: &str, script_name: &str, path_info: &str, query: &str, head: &Head, method: &str, body: &[u8], remote: &str, port: u16) -> u16 {
    let tag = larp::format!("{}-{}", larp::process::getpid(), thread::current_id());
    let in_path = larp::format!("/tmp/.httpd-girdi-{tag}");
    if fs::write(&in_path, body).is_err() {
        r.error(500, "Internal Server Error");
        return 500;
    }
    let (Ok(stdin), Ok((rd, wr))) = (File::open(&in_path), fs::pipe()) else {
        r.error(500, "Internal Server Error");
        return 500;
    };
    let _ = fs::remove(&in_path);
    let is_script = script.ends_with(".sh") || script.ends_with(".lsh");
    let mut c = if is_script {
        let mut c = Command::new("/bin/lsh");
        c.arg(script);
        c
    } else {
        Command::new(script)
    };
    c.env("GATEWAY_INTERFACE", "CGI/1.1")
        .env("REQUEST_METHOD", method)
        .env("QUERY_STRING", query)
        .env("SCRIPT_NAME", script_name)
        .env("PATH_INFO", path_info)
        .env("SERVER_PROTOCOL", r.version)
        .env("SERVER_SOFTWARE", "larp-httpd/1.1")
        .env("SERVER_PORT", &larp::format!("{port}"))
        .env("REMOTE_ADDR", remote)
        .env("CONTENT_LENGTH", &larp::format!("{}", body.len()))
        .env("CONTENT_TYPE", head.get("content-type").unwrap_or(""));
    for (k, v) in &head.headers {
        let name: String = k.chars().map(|ch| if ch == '-' { '_' } else { ch.to_ascii_uppercase() }).collect();
        if name != "CONTENT_TYPE" && name != "CONTENT_LENGTH" && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
            c.env(&larp::format!("HTTP_{name}"), v);
        }
    }
    c.fd(0, stdin.fd()).fd(1, wr.fd()).fd(2, io::STDERR);
    let child = match c.spawn() {
        Ok(ch) => ch,
        Err(_) => {
            r.error(500, "Internal Server Error");
            return 500;
        }
    };
    drop(wr);
    drop(stdin);
    // Çıktı başlıklarını oku
    struct Pipe(File);
    impl Io for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
            self.0.read(buf).map_err(|_| ())
        }
        fn write_all(&mut self, _: &[u8]) -> Result<(), ()> {
            Err(())
        }
    }
    let mut out = Reader::new(Pipe(rd));
    let cgi_head = match out.head(16 * 1024) {
        Ok(Some(h)) => h,
        _ => {
            let _ = child.wait();
            r.error(502, "Bad Gateway");
            return 502;
        }
    };
    let (mut code, mut reason) = (200u16, String::from("OK"));
    if let Some(st) = cgi_head.get("status") {
        let mut it = st.splitn(2, ' ');
        code = it.next().and_then(|c| c.parse().ok()).unwrap_or(200);
        reason = String::from(it.next().unwrap_or("OK"));
    } else if cgi_head.get("location").is_some() {
        code = 302;
        reason = String::from("Found");
    }
    // Başlık bloğu, ilk satırı da başlık olan biçimde: parse_head ilk satırı ayırdı
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some((k, v)) = cgi_head.first.split_once(':') {
        headers.push((String::from(k), String::from(v.trim())));
    }
    headers.extend(cgi_head.headers.iter().cloned());
    let chunked = r.version == "HTTP/1.1";
    if !chunked {
        r.keep = false;
    }
    let mut hdr = larp::format!("{} {code} {reason}\r\nServer: larp-httpd/1.1\r\nConnection: {}\r\n", r.version, r.conn_hdr());
    for (k, v) in &headers {
        if !k.eq_ignore_ascii_case("status") && !k.eq_ignore_ascii_case("connection") && !k.eq_ignore_ascii_case("content-length") {
            hdr.push_str(&larp::format!("{k}: {v}\r\n"));
        }
    }
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
        hdr.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    }
    if chunked {
        hdr.push_str("Transfer-Encoding: chunked\r\n");
    }
    hdr.push_str("\r\n");
    let _ = Io::write_all(r.io, hdr.as_bytes());
    let head_only = r.head_only;
    let io: &mut TcpStream = r.io;
    let mut broken = false;
    let _ = out.body(Body::UntilClose, u64::MAX, &mut |d| {
        if head_only {
            return true;
        }
        let ok = if chunked { Io::write_all(io, &http::chunk(d)).is_ok() } else { Io::write_all(io, d).is_ok() };
        broken |= !ok;
        ok
    });
    if chunked && !head_only && !broken {
        let _ = Io::write_all(r.io, http::LAST_CHUNK);
    }
    if broken {
        r.keep = false;
    }
    let _ = child.wait();
    code
}

/// Bir bağlantıdaki istekleri sırayla yanıtlar.
fn connection(stream: TcpStream, root: String, remote: String, port: u16) {
    let mut reader = Reader::new(stream);
    loop {
        // Boşta en çok 15 sn bekle
        if reader.buffered() == 0 && !io::wait_readable(reader.io.fd(), Some(15_000)) {
            break;
        }
        let head = match reader.head(16 * 1024) {
            Ok(Some(h)) => h,
            Ok(None) => break,
            Err(e) => {
                let mut r = Resp { io: &mut reader.io, version: "HTTP/1.1", keep: false, head_only: false };
                match e {
                    http::Error::TooLarge => r.error(431, "Request Header Fields Too Large"),
                    _ => r.error(400, "Bad Request"),
                }
                break;
            }
        };
        let Some((method, target, version)) = head.request_line().map(|(m, t, v)| (String::from(m), String::from(t), String::from(v))) else {
            let mut r = Resp { io: &mut reader.io, version: "HTTP/1.1", keep: false, head_only: false };
            r.error(400, "Bad Request");
            break;
        };
        if version == "HTTP/1.1" && head.get("host").is_none() {
            let mut r = Resp { io: &mut reader.io, version: "HTTP/1.1", keep: false, head_only: false };
            r.error(400, "Bad Request");
            break;
        }
        // İstek gövdesi (en çok 8 MiB)
        let mut body = Vec::new();
        let kind = match http::request_body(&head) {
            Ok(k) => k,
            Err(_) => {
                let mut r = Resp { io: &mut reader.io, version: "HTTP/1.1", keep: false, head_only: false };
                r.error(400, "Bad Request");
                break;
            }
        };
        if head.has_token("expect", "100-continue") {
            let _ = Io::write_all(&mut reader.io, larp::format!("{version} 100 Continue\r\n\r\n").as_bytes());
        }
        if let Err(e) = reader.body(kind, 8 << 20, &mut |d| {
            body.extend_from_slice(d);
            true
        }) {
            let mut r = Resp { io: &mut reader.io, version: "HTTP/1.1", keep: false, head_only: false };
            if e == http::Error::TooLarge { r.error(413, "Content Too Large") } else { r.error(400, "Bad Request") }
            break;
        }
        let keep = http::keep_alive(&head, &version);
        let vstr = if version == "HTTP/1.1" { "HTTP/1.1" } else { "HTTP/1.0" };
        let mut r = Resp { io: &mut reader.io, version: vstr, keep, head_only: method == "HEAD" };
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p, q.split('#').next().unwrap_or("")),
            None => (target.split('#').next().unwrap_or("/"), ""),
        };
        let rel = normalize(&String::from_utf8_lossy(&http::percent_decode(path)));
        let full = if root == "/" { rel.clone() } else { larp::format!("{}{}", root.trim_end_matches('/'), rel) };
        let code = if let Some(after) = rel.strip_prefix("/cgi-bin/") {
            // /cgi-bin/betik.sh/ek/yol → betik + PATH_INFO
            let (name, info) = match after.split_once('/') {
                Some((n, i)) => (n, larp::format!("/{i}")),
                None => (after, String::new()),
            };
            let script = larp::format!("{}/cgi-bin/{name}", root.trim_end_matches('/'));
            match fs::metadata(&script) {
                Ok(m) if m.kind != larp::abi::FileType::Directory as u8 => {
                    cgi(&mut r, &script, &larp::format!("/cgi-bin/{name}"), &info, query, &head, &method, &body, &remote, port)
                }
                _ => {
                    r.error(404, "Not Found");
                    404
                }
            }
        } else if method != "GET" && method != "HEAD" {
            r.send(405, "Method Not Allowed", "text/plain; charset=utf-8", b"only GET and HEAD\n", "Allow: GET, HEAD\r\n");
            405
        } else {
            match fs::metadata(&full) {
                Ok(m) if m.kind == larp::abi::FileType::Directory as u8 => {
                    if !path.ends_with('/') {
                        r.send(301, "Moved Permanently", "text/plain; charset=utf-8", b"", &larp::format!("Location: {path}/\r\n"));
                        301
                    } else if fs::exists(&fs::join(&full, "index.html")) {
                        r.file(&fs::join(&full, "index.html"), "index.html")
                    } else if let Some(h) = listing(&if rel == "/" { rel.clone() } else { larp::format!("{rel}/") }, &full) {
                        r.send(200, "OK", "text/html; charset=utf-8", h.as_bytes(), "");
                        200
                    } else {
                        r.error(403, "Forbidden");
                        403
                    }
                }
                Ok(_) => r.file(&full, &rel),
                Err(_) => {
                    r.error(404, "Not Found");
                    404
                }
            }
        };
        let keep = r.keep;
        println!("{remote} \"{method} {target} {version}\" {code}");
        if !keep {
            break;
        }
    }
    let _ = reader.io.shutdown();
}

fn main() -> i32 {
    let args = cli::parse("p");
    if args.help_requested() {
        cli::usage(dil!("httpd [-p PORT] [DİZİN]\n  DİZİN'i (varsayılan /) HTTP/1.1 ile sunar; DİZİN/cgi-bin/ altındakiler CGI. Varsayılan port 80.", "httpd [-p PORT] [DIRECTORY]\n  Serves DIRECTORY (default /) over HTTP/1.1; files under DIRECTORY/cgi-bin/ are run as CGI. The default port is 80."));
        return 0;
    }
    let port = args.num('p', 80);
    if !(1..=65535).contains(&port) {
        cli::fail(dil!("geçersiz port", "invalid port"));
    }
    let root = String::from(args.free.first().copied().unwrap_or("/"));
    if !fs::is_dir(&root) {
        cli::fail(dil!(larp::format!("{root}: dizin değil" => "{root}: not a directory")));
    }
    let l = TcpListener::bind(port as u16).unwrap_or_else(|e| cli::fail(larp::format!("port {port}: {e}")));
    dil!(println!("httpd: {root} dizini {port} portunda sunuluyor (Ctrl+C ile durdurun)" => "httpd: serving {root} on port {port} (stop with Ctrl+C)"));
    loop {
        let (s, from) = match l.accept() {
            Ok(x) => x,
            Err(e) => cli::fail(e),
        };
        let root = root.clone();
        let remote = larp::format!("{}", HostPort(from.ip, from.port));
        let p = port as u16;
        // Bağlantı başına iş parçacığı (boşta bekleyen bağlantı diğerlerini tıkamaz)
        match thread::Builder::new().stack_size(128 * 1024).spawn(move || connection(s, root, remote, p)) {
            Ok(_) => {}
            Err(e) => dil!(println!("httpd: iş parçacığı açılamadı: {e}" => "httpd: could not start a thread: {e}")),
        }
    }
}
