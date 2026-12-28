//! Çerezler (RFC 6265). Kavanoz yalnızca bellektedir: gez kapanınca silinir.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::url::Url;

const MAX_COOKIES: usize = 600;
const MAX_PER_HOST: usize = 60;
const MAX_SIZE: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    /// Domain özniteliği yoktu: alt alanlara gönderilmez
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    /// Betikler göremez
    pub http_only: bool,
    /// Unix zamanı; None: oturum çerezi
    pub expires: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Jar {
    pub cookies: Vec<Cookie>,
}

/// Herkesin ad alabildiği ikinci düzeyler: bunlara çerez konamaz.
fn is_public_suffix(d: &str) -> bool {
    if !d.contains('.') {
        return true;
    }
    let mut it = d.rsplit('.');
    let (tld, sld, more) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next());
    more.is_none()
        && ((tld.len() == 2 && matches!(sld, "com" | "net" | "org" | "gov" | "edu" | "co" | "ac" | "gen" | "web" | "info" | "biz" | "bel" | "pol" | "k12" | "av" | "dr" | "tv" | "name" | "tel" | "mil" | "or" | "ne" | "go" | "gob" | "nom"))
            || matches!(d, "github.io" | "gitlab.io" | "pages.dev" | "workers.dev" | "netlify.app" | "vercel.app" | "herokuapp.com" | "blogspot.com" | "web.app" | "firebaseapp.com" | "appspot.com" | "azurewebsites.net" | "cloudfront.net" | "neocities.org" | "readthedocs.io"))
}

fn is_ip(h: &str) -> bool {
    h.split('.').count() == 4 && h.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

fn domain_match(host: &str, domain: &str) -> bool {
    host == domain || (!is_ip(host) && host.strip_suffix(domain).is_some_and(|r| r.ends_with('.')))
}

fn path_match(path: &str, cookie: &str) -> bool {
    path.strip_prefix(cookie).is_some_and(|r| r.is_empty() || cookie.ends_with('/') || r.starts_with('/'))
}

/// `Sun, 06 Nov 1994 08:49:37 GMT` ve eski türevleri → Unix zamanı
pub fn parse_date(s: &str) -> Option<u64> {
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for t in s.split(|c: char| !(c.is_ascii_alphanumeric() || c == ':')).filter(|t| !t.is_empty()) {
        if time.is_none() && t.contains(':') {
            let mut it = t.split(':').map(|x| x.parse::<u64>().ok());
            let (h, m, s) = (it.next()??, it.next()??, it.next().flatten().unwrap_or(0));
            if h > 23 || m > 59 || s > 60 {
                return None;
            }
            time = Some(h * 3600 + m * 60 + s);
        } else if let Ok(n) = t.parse::<u64>() {
            if day.is_none() && t.len() <= 2 {
                day = Some(n);
            } else if year.is_none() {
                year = Some(match n {
                    70..=99 => 1900 + n,
                    0..=69 => 2000 + n,
                    _ => n,
                });
            }
        } else if month.is_none() && t.len() >= 3 && t.is_ascii() {
            let m = t[..3].to_ascii_lowercase();
            month = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|x| *x == m).map(|i| i as u64 + 1);
        }
    }
    let (d, m, y) = (day?, month?, year?);
    if !(1..=31).contains(&d) || !(1601..=9999).contains(&y) {
        return None;
    }
    if y < 1970 {
        return Some(0);
    }
    // Hinnant'ın days_from_civil algoritması
    let y2 = if m <= 2 { y - 1 } else { y };
    let (era, mp) = (y2 / 400, (m + 9) % 12);
    let yoe = y2 - era * 400;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(days.saturating_sub(719_468) * 86_400 + time?)
}

impl Jar {
    /// Bir `Set-Cookie` başlığını işler.
    pub fn set(&mut self, url: &Url, header: &str, now: u64) {
        self.put(url, header, now, false);
    }

    /// `document.cookie = …`: betikler gizli çerezleri yazamaz.
    pub fn set_by_script(&mut self, url: &Url, line: &str, now: u64) {
        self.put(url, line, now, true);
    }

    fn put(&mut self, url: &Url, header: &str, now: u64, script: bool) {
        if header.len() > MAX_SIZE || header.chars().any(|c| c.is_control() && c != '\t') {
            return;
        }
        let mut parts = header.split(';');
        let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else { return };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() {
            return;
        }
        let dir = match url.path.rfind('/') {
            Some(i) if i > 0 => &url.path[..i],
            _ => "/",
        };
        let mut c = Cookie { name: name.to_string(), value: value.to_string(), domain: url.host.clone(), host_only: true, path: dir.to_string(), secure: false, http_only: false, expires: None };
        let mut max_age = None;
        for a in parts {
            let (k, v) = a.split_once('=').map(|(k, v)| (k.trim(), v.trim())).unwrap_or((a.trim(), ""));
            match k.to_ascii_lowercase().as_str() {
                "domain" => {
                    let d = v.trim_start_matches('.').to_ascii_lowercase();
                    if d.is_empty() || d == url.host {
                        c.host_only = d.is_empty() || is_ip(&d) || is_public_suffix(&d);
                    } else if domain_match(&url.host, &d) && !is_public_suffix(&d) {
                        c.domain = d;
                        c.host_only = false;
                    } else {
                        return;
                    }
                }
                "path" if v.starts_with('/') => c.path = v.to_string(),
                "path" => c.path = dir.to_string(),
                "secure" => c.secure = true,
                "httponly" => c.http_only = true,
                "expires" => c.expires = parse_date(v).or(c.expires),
                "max-age" => max_age = v.parse::<i64>().ok(),
                _ => {}
            }
        }
        if let Some(a) = max_age {
            c.expires = Some(if a <= 0 { 0 } else { now.saturating_add(a as u64) });
        }
        // Güvensiz bağlantı güvenli çerez koyamaz; önekler ek güvence ister
        if c.secure && url.scheme != "https" || c.name.starts_with("__Secure-") && !c.secure || c.name.starts_with("__Host-") && !(c.secure && c.host_only && c.path == "/") {
            return;
        }
        let same = |o: &Cookie| o.name == c.name && o.domain == c.domain && o.path == c.path;
        if script && (c.http_only || self.cookies.iter().any(|o| same(o) && o.http_only)) {
            return;
        }
        if url.scheme != "https" && self.cookies.iter().any(|o| same(o) && o.secure) {
            return;
        }
        self.cookies.retain(|o| !same(o) && o.expires.is_none_or(|e| e > now));
        if c.expires.is_some_and(|e| e <= now) {
            return;
        }
        if self.cookies.iter().filter(|o| o.domain == c.domain).count() >= MAX_PER_HOST
            && let Some(i) = self.cookies.iter().position(|o| o.domain == c.domain)
        {
            self.cookies.remove(i);
        }
        if self.cookies.len() >= MAX_COOKIES {
            self.cookies.remove(0);
        }
        self.cookies.push(c);
    }

    /// İstekte gönderilecek `Cookie` başlığının değeri
    pub fn header(&self, url: &Url, now: u64) -> Option<String> {
        self.list(url, now, false)
    }

    /// `document.cookie`
    pub fn visible(&self, url: &Url, now: u64) -> String {
        self.list(url, now, true).unwrap_or_default()
    }

    fn list(&self, url: &Url, now: u64, script: bool) -> Option<String> {
        let mut v: Vec<&Cookie> = self
            .cookies
            .iter()
            .filter(|c| if c.host_only { url.host == c.domain } else { domain_match(&url.host, &c.domain) })
            .filter(|c| !(script && c.http_only))
            .filter(|c| path_match(&url.path, &c.path) && (!c.secure || url.scheme == "https") && c.expires.is_none_or(|e| e > now))
            .collect();
        v.sort_by_key(|c| core::cmp::Reverse(c.path.len()));
        let s: Vec<String> = v.iter().map(|c| alloc::format!("{}={}", c.name, c.value)).collect();
        (!s.is_empty()).then(|| s.join("; "))
    }
}
