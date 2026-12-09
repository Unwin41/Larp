//! /bin/httpd — basit HTTP/1.0 dosya sunucusu.

#![no_std]
#![no_main]

use larp::fs;
use larp::net::{TcpListener, TcpStream, fmt_ip};
use larp::{String, Vec, cli, io, println};

larp::main!(main);

fn mime(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "html" | "htm" => "text/html; charset=utf-8",
        "txt" | "md" | "rs" | "conf" | "sh" | "lsh" => "text/plain; charset=utf-8",
        "css" => "text/css",
        "js" => "application/javascript",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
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

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && s.is_char_boundary(i + 3) {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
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

fn respond(s: &TcpStream, code: u32, reason: &str, ctype: &str, body: &[u8], head_only: bool) {
    let hdr = larp::format!(
        "HTTP/1.0 {code} {reason}\r\nServer: larp-httpd/1.0\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(hdr.as_bytes());
    if !head_only {
        let _ = s.write_all(body);
    }
}

fn error_page(s: &TcpStream, code: u32, reason: &str) {
    let body = larp::format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{code}</title></head><body><h1>{code} {reason}</h1><hr><i>larp-httpd</i></body></html>\n"
    );
    respond(s, code, reason, "text/html; charset=utf-8", body.as_bytes(), false);
}

fn listing(root: &str, rel: &str, full: &str) -> Option<String> {
    let mut entries = fs::read_dir(full).ok()?;
    entries.sort_by(|a, b| b.is_dir().cmp(&a.is_dir()).then(a.name.cmp(&b.name)));
    let _ = root;
    let title = escape(rel);
    let mut h = larp::format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{title}</title>\
<style>body{{font-family:sans-serif;margin:2em;background:#f6f7fb}}a{{text-decoration:none;color:#2457c5}}\
td{{padding:2px 16px 2px 0}}h1{{font-weight:500}}</style></head><body><h1>Dizin: {title}</h1><table>"
    );
    if rel != "/" {
        h.push_str("<tr><td><a href=\"../\">../</a></td><td></td></tr>");
    }
    for e in entries {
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

fn serve(s: &TcpStream, root: &str) -> Option<(String, String, u32)> {
    let mut req = Vec::new();
    let mut buf = [0u8; 2048];
    loop {
        if !io::wait_readable(s.fd(), Some(5000)) {
            return None;
        }
        let n = s.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        req.extend_from_slice(&buf[..n]);
        if req.windows(4).any(|w| w == b"\r\n\r\n") || req.windows(2).any(|w| w == b"\n\n") {
            break;
        }
        if req.len() > 16 * 1024 {
            error_page(s, 431, "Request Header Fields Too Large");
            return None;
        }
    }
    let text = String::from_utf8_lossy(&req).into_owned();
    let line = text.lines().next().unwrap_or("");
    let mut it = line.split(' ');
    let method = String::from(it.next().unwrap_or(""));
    let target = it.next().unwrap_or("/");
    let head_only = method == "HEAD";
    if method != "GET" && !head_only {
        error_page(s, 501, "Not Implemented");
        return Some((method, String::from(target), 501));
    }
    let path = target.split(['?', '#']).next().unwrap_or("/");
    let rel = normalize(&url_decode(path));
    let full = if root == "/" { rel.clone() } else { larp::format!("{}{}", root.trim_end_matches('/'), rel) };
    let code = match fs::metadata(&full) {
        Ok(m) if m.kind == larp::abi::FileType::Directory as u8 => {
            if !path.ends_with('/') {
                let hdr = larp::format!("HTTP/1.0 301 Moved Permanently\r\nLocation: {path}/\r\nContent-Length: 0\r\n\r\n");
                let _ = s.write_all(hdr.as_bytes());
                301
            } else if let Ok(idx) = fs::read(&fs::join(&full, "index.html")) {
                respond(s, 200, "OK", "text/html; charset=utf-8", &idx, head_only);
                200
            } else if let Some(h) = listing(root, &rel, &full) {
                respond(s, 200, "OK", "text/html; charset=utf-8", h.as_bytes(), head_only);
                200
            } else {
                error_page(s, 403, "Forbidden");
                403
            }
        }
        Ok(_) => match fs::read(&full) {
            Ok(data) => {
                respond(s, 200, "OK", mime(&rel), &data, head_only);
                200
            }
            Err(_) => {
                error_page(s, 403, "Forbidden");
                403
            }
        },
        Err(_) => {
            error_page(s, 404, "Not Found");
            404
        }
    };
    Some((method, String::from(target), code))
}

fn main() -> i32 {
    let args = cli::parse("p");
    if args.help_requested() {
        cli::usage("httpd [-p PORT] [DİZİN]\n  DİZİN'i (varsayılan /) HTTP ile sunar. Varsayılan port 80.");
        return 0;
    }
    let port = args.num('p', 80);
    if !(1..=65535).contains(&port) {
        cli::fail("geçersiz port");
    }
    let root = String::from(args.free.first().copied().unwrap_or("/"));
    if !fs::is_dir(&root) {
        cli::fail(larp::format!("{root}: dizin değil"));
    }
    let l = TcpListener::bind(port as u16).unwrap_or_else(|e| cli::fail(larp::format!("port {port}: {e}")));
    println!("httpd: {root} dizini {port} portunda sunuluyor (Ctrl+C ile durdurun)");
    loop {
        let (s, from) = match l.accept() {
            Ok(x) => x,
            Err(e) => cli::fail(e),
        };
        if let Some((m, t, code)) = serve(&s, &root) {
            println!("{}:{} \"{} {}\" {}", fmt_ip(&from.ip), from.port, m, t, code);
        }
        let _ = s.shutdown();
    }
}
