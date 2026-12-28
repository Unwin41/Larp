//! Adresler (WHATWG URL kurallarının tarayıcıya yeten kısmı).

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Çözümlenmiş adres. `http`, `https` ve `file` sıradüzenseldir; ötekilerde
/// (`mailto:`, `data:`, `gez:`…) her şey `path` içindedir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    /// Yalnızca şemanın öntanımlı portundan farklıysa
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

fn is_hierarchical(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "file")
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

/// Baştaki `şema:` (varsa) ve kalanı
fn split_scheme(s: &str) -> Option<(&str, &str)> {
    let i = s.find(':')?;
    let sc = &s[..i];
    let ok = sc.starts_with(|c: char| c.is_ascii_alphabetic()) && sc.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    ok.then_some((sc, &s[i + 1..]))
}

/// Yüzde kodlaması gereken baytları kodlar; var olan %XX'lere dokunmaz.
fn encode(s: &str, extra: &[u8]) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b <= 0x20 || b >= 0x7f || matches!(b, b'"' | b'<' | b'>' | b'`') || extra.contains(&b) {
            o.push_str(&alloc::format!("%{b:02X}"));
        } else {
            o.push(b as char);
        }
    }
    o
}

/// `.` ve `..` bileşenlerini giderir; sonuç `/` ile başlar.
fn normalize_path(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let parts: Vec<&str> = p.split('/').skip(p.starts_with('/') as usize).collect();
    let last = parts.len().saturating_sub(1);
    for (i, s) in parts.iter().enumerate() {
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "." | "%2e" => {
                if i == last {
                    out.push("");
                }
            }
            ".." | ".%2e" | "%2e." | "%2e%2e" => {
                out.pop();
                if i == last {
                    out.push("");
                }
            }
            _ => out.push(s),
        }
    }
    alloc::format!("/{}", out.join("/"))
}

/// Punycode (RFC 3492) kodlaması; `xn--` öneki eklenmez.
fn punycode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    let chars: Vec<u32> = label.chars().map(|c| c as u32).collect();
    let mut out: String = label.chars().filter(|c| c.is_ascii()).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut h) = (128u32, 0u32, 72u32, basic);
    while (h as usize) < chars.len() {
        let m = *chars.iter().filter(|&&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(h + 1)?)?;
        n = m;
        for &c in &chars {
            if c < n {
                delta += 1;
            }
            if c != n {
                continue;
            }
            let mut q = delta;
            let mut k = BASE;
            loop {
                let t = if k <= bias { TMIN } else { (k - bias).min(TMAX) };
                let digit = |d: u32| (if d < 26 { b'a' + d as u8 } else { b'0' + (d - 26) as u8 }) as char;
                if q < t {
                    out.push(digit(q));
                    break;
                }
                out.push(digit(t + (q - t) % (BASE - t)));
                q = (q - t) / (BASE - t);
                k += BASE;
            }
            // Eğilimi uyarla
            let mut d = if h == basic { delta / 700 } else { delta / 2 };
            d += d / (h + 1);
            let mut k = 0;
            while d > (BASE - TMIN) * TMAX / 2 {
                d /= BASE - TMIN;
                k += BASE;
            }
            bias = k + (BASE - TMIN + 1) * d / (d + 38);
            delta = 0;
            h += 1;
        }
        delta += 1;
        n += 1;
    }
    Some(out)
}

/// Sayısal adres mi (`1.2.3.4`, `[::1]`, `::1`)?
pub fn ip_literal(h: &str) -> Option<core::net::IpAddr> {
    match h.strip_prefix('[') {
        Some(r) => r.strip_suffix(']')?.parse().ok().map(core::net::IpAddr::V6),
        None => h.parse().ok(),
    }
}

/// Alan adını küçük harfe ve ASCII'ye (IDNA) çevirir; geçersizse None.
fn host_to_ascii(h: &str) -> Option<String> {
    if h.starts_with('[') {
        return match ip_literal(h)? {
            core::net::IpAddr::V6(a) => Some(alloc::format!("[{a}]")),
            _ => None,
        };
    }
    let decoded = String::from_utf8(percent_decode(h)).ok()?;
    let mut out = String::new();
    for (i, label) in decoded.trim_end_matches('.').split(['.', '。']).enumerate() {
        if i > 0 {
            out.push('.');
        }
        if label.is_ascii() {
            out.push_str(&label.to_ascii_lowercase());
        } else {
            out.push_str("xn--");
            out.push_str(&punycode(&label.to_lowercase())?);
        }
    }
    let ok = !out.is_empty() && out.len() <= 253 && out.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'));
    ok.then_some(out)
}

/// %XX çözer.
pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// `application/x-www-form-urlencoded` bileşen kodlaması
pub fn form_encode(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b' ' => o.push('+'),
            b'*' | b'-' | b'.' | b'_' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => o.push(b as char),
            _ => o.push_str(&alloc::format!("%{b:02X}")),
        }
    }
    o
}

impl Url {
    /// Mutlak adresi çözümler.
    pub fn parse(s: &str) -> Option<Url> {
        Url::resolve(None, s)
    }

    /// `rel`'i (mutlak ya da göreli) `base`'e göre çözer.
    pub fn join(&self, rel: &str) -> Option<Url> {
        Url::resolve(Some(self), rel)
    }

    fn resolve(base: Option<&Url>, input: &str) -> Option<Url> {
        // Sekme ve satır sonları her yerde, boşluklar uçlarda yok sayılır
        let s: String = input.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
        let s = s.trim_matches(|c: char| c <= ' ');
        let (s, fragment) = match s.split_once('#') {
            Some((a, f)) => (a, Some(encode(f, b""))),
            None => (s, None),
        };
        let (scheme, rest) = match split_scheme(s) {
            Some((sc, r)) => {
                let sc = sc.to_ascii_lowercase();
                // "http:yol" gibi eski yazım: aynı şemada göreli sayılır
                if is_hierarchical(&sc) && !r.starts_with(['/', '\\']) && base.is_some_and(|b| b.scheme == sc) { (None, r) } else { (Some(sc), r) }
            }
            None => (None, s),
        };
        if let Some(sc) = &scheme
            && !is_hierarchical(sc)
        {
            return Some(Url { scheme: sc.clone(), host: String::new(), port: None, path: encode(rest, b""), query: None, fragment });
        }
        if scheme.is_none() && !is_hierarchical(&base?.scheme) {
            // Sıradüzensel olmayan tabanda yalnızca parça değişebilir
            let mut u = base?.clone();
            u.fragment = fragment;
            return rest.is_empty().then_some(u);
        }
        let (rest, query) = match rest.split_once('?') {
            Some((a, q)) => (a, Some(encode(q, b"'"))),
            None => (rest, None),
        };
        let rest = rest.replace('\\', "/");
        let path_enc = |p: &str| normalize_path(&encode(p, b"{}"));
        let sc = scheme.clone().unwrap_or_else(|| base.map(|b| b.scheme.clone()).unwrap_or_default());
        if let Some(after) = rest.strip_prefix("//") {
            // http:////ad gibi fazlalık bölüler
            let after = if sc == "file" { after } else { after.trim_start_matches('/') };
            let (auth, path) = match after.find('/') {
                Some(i) => (&after[..i], &after[i..]),
                None => (after, "/"),
            };
            if sc == "file" {
                return Some(Url { scheme: sc, host: String::new(), port: None, path: path_enc(path), query, fragment });
            }
            // Kullanıcı adı/parola atılır (kimlik avında "banka.com@kotu.org" kullanılır)
            let hostport = auth.rsplit('@').next().unwrap_or(auth);
            // "[::1]:80": iki noktalar köşeli ayraç içindeyse adresin parçasıdır
            let split = match hostport.rfind(']') {
                Some(i) if hostport.starts_with('[') && !hostport[i + 1..].is_empty() => Some((&hostport[..=i], hostport[i + 1..].strip_prefix(':')?)),
                Some(_) => None,
                None => hostport.rsplit_once(':'),
            };
            let (h, port) = match split {
                Some((h, "")) => (h, None),
                Some((h, p)) => (h, Some(p.parse::<u16>().ok()?)),
                None => (hostport, None),
            };
            let port = port.filter(|p| Some(*p) != default_port(&sc));
            return Some(Url { host: host_to_ascii(h)?, scheme: sc, port, path: path_enc(path), query, fragment });
        }
        if scheme.is_some() && sc != "file" {
            // "https:ad/yol": bölüleri eksik mutlak adres
            return Url::resolve(None, &alloc::format!("{sc}://{}{}{}", rest.trim_start_matches('/'), query.map(|q| alloc::format!("?{q}")).unwrap_or_default(), fragment.map(|f| alloc::format!("#{f}")).unwrap_or_default()));
        }
        if scheme.is_some() {
            return Some(Url { scheme: sc, host: String::new(), port: None, path: path_enc(&rest), query, fragment });
        }
        let b = base?;
        let (path, query) = if rest.is_empty() {
            (b.path.clone(), query.or_else(|| b.query.clone()))
        } else if rest.starts_with('/') {
            (path_enc(&rest), query)
        } else {
            let dir = b.path.rfind('/').map(|i| &b.path[..=i]).unwrap_or("/");
            (normalize_path(&alloc::format!("{dir}{}", encode(&rest, b"{}"))), query)
        };
        Some(Url { scheme: sc, host: b.host.clone(), port: b.port, path, query, fragment })
    }

    /// Kullanıcının yazdığı metinden adres: `www.lua.org`, `10.0.2.2:8080/x`,
    /// `/etc/motd`. Adrese benzemiyorsa None (aranacak sözcüklerdir).
    pub fn from_user(s: &str) -> Option<Url> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        if s.starts_with('/') {
            // Dosya adında ? # % yazıldığı gibi alınır
            return Some(Url { scheme: String::from("file"), host: String::new(), port: None, path: normalize_path(&encode(s, b"%?#{}")), query: None, fragment: None });
        }
        if s.contains("://") || ["gez:", "data:", "file:", "mailto:"].iter().any(|p| s.starts_with(p)) {
            return Url::parse(s);
        }
        let host = s.split(['/', '?', '#']).next().unwrap_or("");
        let name = if host.starts_with('[') { host } else { host.split(':').next().unwrap_or("") };
        if host.contains(char::is_whitespace) || !(name.contains('.') || name == "localhost" || host.contains(':')) {
            return None;
        }
        // Sayısal adres, yerel ad ya da port verilmişse büyük olasılıkla düz http
        let numeric = name.split('.').count() == 4 && name.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        let plain = numeric || name == "localhost" || host.contains(':');
        Url::parse(&alloc::format!("{}://{s}", if plain { "http" } else { "https" }))
    }

    pub fn is_http(&self) -> bool {
        self.scheme == "http" || self.scheme == "https"
    }

    pub fn port_or_default(&self) -> u16 {
        self.port.or(default_port(&self.scheme)).unwrap_or(0)
    }

    /// `Host` başlığı ve gösterim için `ad[:port]`
    pub fn authority(&self) -> String {
        match self.port {
            Some(p) => alloc::format!("{}:{p}", self.host),
            None => self.host.clone(),
        }
    }

    /// İstek satırındaki hedef
    pub fn target(&self) -> String {
        match &self.query {
            Some(q) => alloc::format!("{}?{q}", self.path),
            None => self.path.clone(),
        }
    }

    /// Şema, ad ve port aynı mı
    pub fn same_origin(&self, o: &Url) -> bool {
        self.scheme == o.scheme && self.host == o.host && self.port == o.port
    }

    /// Parça dışında aynı belge mi
    pub fn same_document(&self, o: &Url) -> bool {
        self.same_origin(o) && self.path == o.path && self.query == o.query
    }

    pub fn without_fragment(&self) -> Url {
        Url { fragment: None, ..self.clone() }
    }

    /// `file:` adresinin gösterdiği yol
    pub fn file_path(&self) -> String {
        String::from_utf8_lossy(&percent_decode(&self.path)).into_owned()
    }

    /// Kaydederken önerilecek dosya adı
    pub fn file_name(&self) -> String {
        let last = self.path.rsplit('/').next().unwrap_or("");
        let name: String = String::from_utf8_lossy(&percent_decode(last)).chars().filter(|c| !c.is_control() && *c != '/').collect();
        if !is_hierarchical(&self.scheme) || name.is_empty() || name == "." || name == ".." { "index.html".to_string() } else { name }
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:", self.scheme)?;
        if is_hierarchical(&self.scheme) {
            write!(f, "//{}", self.authority())?;
        }
        f.write_str(&self.path)?;
        if let Some(q) = &self.query {
            write!(f, "?{q}")?;
        }
        if let Some(x) = &self.fragment {
            write!(f, "#{x}")?;
        }
        Ok(())
    }
}

fn base64_decode(s: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// `data:` adresinin (şemadan sonrası) içerik türü ve baytları
pub fn parse_data(path: &str) -> Option<(String, Vec<u8>)> {
    let (meta, data) = path.split_once(',')?;
    let raw = percent_decode(data);
    let (ty, body) = match meta.trim_end().strip_suffix(";base64") {
        Some(t) => (t, base64_decode(&raw)?),
        None => (meta, raw),
    };
    Some((if ty.is_empty() || ty.starts_with(';') { alloc::format!("text/plain{ty}") } else { ty.to_string() }, body))
}
