//! Kabuk tarzı joker desenleri: `*`, `?`, `[a-z]`, `[!x]`, `[[:digit:]]`, `\\x`.

use alloc::vec::Vec;

/// Desen tüm metinle eşleşiyor mu? (`&str` kolaylığı)
pub fn matches(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = s.chars().collect();
    glob_match(&p, &t)
}

/// Joker desen eşleme: `*`, `?`, `[a-z]`, `[!x]`; `\` kaçış.
pub fn glob_match(pat: &[char], s: &[char]) -> bool {
    let (mut p, mut i) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while i < s.len() {
        if p < pat.len() {
            match pat[p] {
                '*' => {
                    star = Some((p, i));
                    p += 1;
                    continue;
                }
                '?' => {
                    p += 1;
                    i += 1;
                    continue;
                }
                '[' => {
                    if let Some((matched, next)) = class_match(pat, p, s[i]) {
                        if matched {
                            p = next;
                            i += 1;
                            continue;
                        }
                    } else if s[i] == '[' {
                        p += 1;
                        i += 1;
                        continue;
                    }
                }
                '\\' if p + 1 < pat.len() && pat[p + 1] == s[i] => {
                    p += 2;
                    i += 1;
                    continue;
                }
                c if c != '\\' && c == s[i] => {
                    p += 1;
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some((sp, si)) => {
                p = sp + 1;
                i = si + 1;
                star = Some((sp, si + 1));
            }
            None => return false,
        }
    }
    while p < pat.len() && pat[p] == '*' {
        p += 1;
    }
    p == pat.len()
}

/// `[` ile başlayan karakter sınıfı: (eşleşti mi, sınıftan sonraki konum).
/// Kapanmamışsa `None`.
pub fn class_match(pat: &[char], start: usize, c: char) -> Option<(bool, usize)> {
    let mut j = start + 1;
    let negate = matches!(pat.get(j), Some('!' | '^'));
    if negate {
        j += 1;
    }
    let mut matched = false;
    let mut first = true;
    while j < pat.len() {
        let ch = pat[j];
        if ch == ']' && !first {
            return Some((matched != negate, j + 1));
        }
        first = false;
        let lo = if ch == '\\' && j + 1 < pat.len() {
            j += 1;
            pat[j]
        } else {
            ch
        };
        if pat.get(j + 1) == Some(&'-') && pat.get(j + 2).is_some_and(|&h| h != ']') {
            let hi = pat[j + 2];
            if lo <= c && c <= hi {
                matched = true;
            }
            j += 3;
        } else {
            if lo == c {
                matched = true;
            }
            j += 1;
        }
    }
    None
}
