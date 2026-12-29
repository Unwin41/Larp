//! `.gitignore` kuralları ve yol kalıpları.

use super::os;
use super::repo::join;
use alloc::string::String;
use alloc::vec::Vec;

struct Rule {
    pattern: Vec<u8>,
    negated: bool,
    dir_only: bool,
    /// Kalıpta `/` var: dosyanın bulunduğu dizine göre bütün yol
    anchored: bool,
}

/// Bir dizinin kuralları
struct Level {
    /// Ağaca göre dizin (`` ya da `a/b/`)
    base: String,
    rules: Vec<Rule>,
}

fn parse(text: &str) -> Vec<Rule> {
    let mut out = Vec::new();
    for l in text.trim_start_matches('\u{feff}').lines() {
        let mut l = l.trim_end_matches('\r');
        // Sondaki boşluklar, `\ ` değilse atılır
        while l.ends_with(' ') && !l.ends_with("\\ ") {
            l = &l[..l.len() - 1];
        }
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let negated = l.starts_with('!');
        l = l.strip_prefix('!').unwrap_or(l);
        let dir_only = l.ends_with('/');
        l = l.strip_suffix('/').unwrap_or(l);
        let anchored = l.contains('/');
        l = l.strip_prefix('/').unwrap_or(l);
        if !l.is_empty() {
            out.push(Rule { pattern: l.as_bytes().to_vec(), negated, dir_only, anchored });
        }
    }
    out
}

/// Kabuk kalıbı. `path`: `*` ve `?` `/` ile eşleşmez, `**` eşleşir.
pub fn wild(p: &[u8], s: &[u8], path: bool) -> bool {
    let Some(&c) = p.first() else { return s.is_empty() };
    match c {
        b'*' => {
            let stars = p.iter().take_while(|c| **c == b'*').count();
            let rest = &p[stars..];
            if path && stars == 2 && rest.first() == Some(&b'/') && wild(&rest[1..], s, path) {
                return true; // `**/x`, `x` ile de eşleşir
            }
            let crosses = !path || stars > 1;
            for i in 0..=s.len() {
                if wild(rest, &s[i..], path) {
                    return true;
                }
                if i < s.len() && s[i] == b'/' && !crosses {
                    return false;
                }
            }
            false
        }
        b'?' => s.first().is_some_and(|&x| !path || x != b'/') && wild(&p[1..], &s[1..], path),
        b'[' => {
            let Some(&x) = s.first().filter(|x| !path || **x != b'/') else { return false };
            let mut i = 1;
            let negated = matches!(p.get(1), Some(b'!' | b'^'));
            i += negated as usize;
            let (start, mut hit) = (i, false);
            loop {
                let Some(&a) = p.get(i) else { return false };
                if a == b']' && i > start {
                    break;
                }
                if a == b'['
                    && p.get(i + 1) == Some(&b':')
                    && let Some(n) = p[i + 2..].windows(2).position(|w| w == b":]")
                {
                    hit |= match &p[i + 2..i + 2 + n] {
                        b"alpha" => x.is_ascii_alphabetic(),
                        b"digit" => x.is_ascii_digit(),
                        b"alnum" => x.is_ascii_alphanumeric(),
                        b"upper" => x.is_ascii_uppercase(),
                        b"lower" => x.is_ascii_lowercase(),
                        b"space" => x.is_ascii_whitespace(),
                        b"punct" => x.is_ascii_punctuation(),
                        b"xdigit" => x.is_ascii_hexdigit(),
                        _ => false,
                    };
                    i += n + 4;
                    continue;
                }
                let one = |i: &mut usize| -> Option<u8> {
                    if p.get(*i) == Some(&b'\\') {
                        *i += 1;
                    }
                    let c = p.get(*i).copied();
                    *i += 1;
                    c
                };
                let Some(lo) = one(&mut i) else { return false };
                let mut hi = lo;
                if p.get(i) == Some(&b'-') && p.get(i + 1).is_some_and(|c| *c != b']') {
                    i += 1;
                    match one(&mut i) {
                        Some(h) => hi = h,
                        None => return false,
                    }
                }
                hit |= (lo..=hi).contains(&x);
            }
            hit != negated && wild(&p[i + 1..], &s[1..], path)
        }
        b'\\' if p.len() > 1 => s.first() == Some(&p[1]) && wild(&p[2..], &s[1..], path),
        c => s.first() == Some(&c) && wild(&p[1..], &s[1..], path),
    }
}

/// İç içe `.gitignore` dosyaları; dizinlere girdikçe eklenir
pub struct Ignore {
    levels: Vec<Level>,
    work: String,
}

impl Ignore {
    pub fn new(repo: &super::repo::Repo) -> Ignore {
        let mut i = Ignore { levels: Vec::new(), work: repo.work.clone().unwrap_or_default() };
        let global = repo.config.get("core.excludesfile").map(|p| match p.strip_prefix("~/") {
            Some(r) => join(&os::home(), r),
            None => p.into(),
        });
        for f in [Some(global.unwrap_or_else(|| join(&os::home(), ".config/git/ignore"))), Some(repo.path("info/exclude")), Some(join(&i.work, ".gitignore"))].into_iter().flatten()
        {
            i.add(&f, "");
        }
        i
    }

    fn add(&mut self, file: &str, base: &str) {
        let text = os::read(file).unwrap_or_default();
        let rules = parse(&String::from_utf8_lossy(&text));
        if !rules.is_empty() {
            self.levels.push(Level { base: base.into(), rules });
        }
    }

    /// Dizine girer (`a/b/`); dönen sayı `leave`e verilir.
    pub fn enter(&mut self, dir: &str) -> usize {
        let n = self.levels.len();
        self.add(&join(&self.work, &alloc::format!("{dir}.gitignore")), dir);
        n
    }

    pub fn leave(&mut self, n: usize) {
        self.levels.truncate(n);
    }

    /// Yalnızca bu yola uyan son kural (üst dizinler ayrıca sorulur)
    pub fn ignored(&self, path: &str, dir: bool) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path).as_bytes();
        for l in self.levels.iter().rev() {
            let Some(rel) = path.strip_prefix(l.base.as_str()) else { continue };
            for r in l.rules.iter().rev() {
                if r.dir_only && !dir {
                    continue;
                }
                if if r.anchored { wild(&r.pattern, rel.as_bytes(), true) } else { wild(&r.pattern, name, true) } {
                    return !r.negated;
                }
            }
        }
        false
    }

    /// Yol ya da üst dizinlerinden biri yok sayılıyor mu (baştan okuyarak)
    pub fn covers(&mut self, path: &str, dir: bool) -> bool {
        let n = self.levels.len();
        let mut hit = false;
        for (i, _) in path.match_indices('/') {
            if self.ignored(&path[..i], true) {
                hit = true;
                break;
            }
            self.enter(&path[..i + 1]);
        }
        let hit = hit || self.ignored(path, dir);
        self.leave(n);
        hit
    }
}

/// Komut satırındaki yollar: dosya, dizin ya da kalıp
#[derive(Default, Clone)]
pub struct Paths(pub Vec<String>);

impl Paths {
    pub fn all(&self) -> bool {
        self.0.is_empty()
    }

    pub fn one(spec: &str, path: &str) -> bool {
        spec.is_empty()
            || path.strip_prefix(spec).is_some_and(|r| r.is_empty() || r.starts_with('/') || spec.ends_with('/'))
            || spec.contains(['*', '?', '[']) && wild(spec.as_bytes(), path.as_bytes(), false)
    }

    pub fn has(&self, path: &str) -> bool {
        self.all() || self.0.iter().any(|s| Self::one(s, path))
    }
}
