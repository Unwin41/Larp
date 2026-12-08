//! Küçük bir düzenli ifade motoru (geri izlemeli).
//!
//! Desteklenen: `.` `*` `+` `?` `^` `$` `[abc]` `[^a-z]` `\d` `\w` `\s` `\.`
//! ve `|` ile seçenekler (en üst düzeyde). Gruplar desteklenmez.

use alloc::vec::Vec;

#[derive(Clone, Debug)]
enum Atom {
    Any,
    Char(char),
    Class(Vec<(char, char)>, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rep {
    One,
    Star,
    Plus,
    Opt,
}

#[derive(Clone, Debug)]
struct Branch {
    anchored_start: bool,
    anchored_end: bool,
    items: Vec<(Atom, Rep)>,
}

#[derive(Clone, Debug)]
pub struct Regex {
    branches: Vec<Branch>,
    icase: bool,
}

fn lower(c: char) -> char {
    match c {
        'İ' => 'i',
        'I' => 'ı',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

impl Atom {
    fn matches(&self, c: char, icase: bool) -> bool {
        let c2 = if icase { lower(c) } else { c };
        match self {
            Atom::Any => true,
            Atom::Char(x) => *x == c2 || (icase && lower(*x) == c2),
            Atom::Class(ranges, neg) => {
                let hit = ranges.iter().any(|&(a, b)| (a..=b).contains(&c) || (icase && (lower(a)..=lower(b)).contains(&c2)));
                hit != *neg
            }
        }
    }
}

fn class_escape(c: char) -> Option<Atom> {
    Some(match c {
        'd' => Atom::Class(alloc::vec![('0', '9')], false),
        'D' => Atom::Class(alloc::vec![('0', '9')], true),
        'w' => Atom::Class(alloc::vec![('a', 'z'), ('A', 'Z'), ('0', '9'), ('_', '_'), ('\u{80}', '\u{10FFFF}')], false),
        's' => Atom::Class(alloc::vec![(' ', ' '), ('\t', '\t'), ('\r', '\r'), ('\n', '\n')], false),
        _ => return None,
    })
}

impl Regex {
    pub fn new(pattern: &str, icase: bool) -> Result<Regex, &'static str> {
        let mut branches = Vec::new();
        for part in split_top(pattern) {
            branches.push(parse_branch(&part)?);
        }
        Ok(Regex { branches, icase })
    }

    /// Satırda eşleşme var mı; varsa (başlangıç, bitiş) karakter indeksleri.
    pub fn find(&self, text: &str) -> Option<(usize, usize)> {
        let chars: Vec<char> = text.chars().collect();
        let mut best: Option<(usize, usize)> = None;
        for b in &self.branches {
            let starts: Vec<usize> = if b.anchored_start { alloc::vec![0] } else { (0..=chars.len()).collect() };
            for s in starts {
                if let Some(e) = match_here(&b.items, &chars, s, b.anchored_end, self.icase) {
                    if best.is_none_or(|(bs, _)| s < bs) {
                        best = Some((s, e));
                    }
                    break;
                }
            }
        }
        best
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.find(text).is_some()
    }
}

fn split_top(p: &str) -> Vec<alloc::string::String> {
    let mut out = Vec::new();
    let mut cur = alloc::string::String::new();
    let mut esc = false;
    let mut in_class = false;
    for c in p.chars() {
        if esc {
            cur.push(c);
            esc = false;
            continue;
        }
        match c {
            '\\' => {
                esc = true;
                cur.push(c);
            }
            '[' => {
                in_class = true;
                cur.push(c);
            }
            ']' => {
                in_class = false;
                cur.push(c);
            }
            '|' if !in_class => out.push(core::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out
}

fn parse_branch(p: &str) -> Result<Branch, &'static str> {
    let chars: Vec<char> = p.chars().collect();
    let mut i = 0;
    let mut b = Branch { anchored_start: false, anchored_end: false, items: Vec::new() };
    if chars.first() == Some(&'^') {
        b.anchored_start = true;
        i = 1;
    }
    let mut end = chars.len();
    if end > i && chars[end - 1] == '$' && (end < 2 || chars[end - 2] != '\\') {
        b.anchored_end = true;
        end -= 1;
    }
    while i < end {
        let atom = match chars[i] {
            '.' => {
                i += 1;
                Atom::Any
            }
            '\\' => {
                let c = *chars.get(i + 1).ok_or("desen '\\' ile bitiyor")?;
                i += 2;
                class_escape(c).unwrap_or(Atom::Char(match c {
                    'n' => '\n',
                    't' => '\t',
                    c => c,
                }))
            }
            '[' => {
                i += 1;
                let neg = chars.get(i) == Some(&'^');
                if neg {
                    i += 1;
                }
                let mut ranges = Vec::new();
                let mut first = true;
                loop {
                    let c = *chars.get(i).ok_or("kapanmamış [")?;
                    if c == ']' && !first {
                        i += 1;
                        break;
                    }
                    first = false;
                    if c == '\\' {
                        let n = *chars.get(i + 1).ok_or("kapanmamış [")?;
                        if let Some(Atom::Class(r, false)) = class_escape(n) {
                            ranges.extend(r);
                        } else {
                            ranges.push((n, n));
                        }
                        i += 2;
                        continue;
                    }
                    if chars.get(i + 1) == Some(&'-') && chars.get(i + 2).is_some_and(|&x| x != ']') {
                        ranges.push((c, chars[i + 2]));
                        i += 3;
                    } else {
                        ranges.push((c, c));
                        i += 1;
                    }
                }
                Atom::Class(ranges, neg)
            }
            '*' | '+' | '?' => return Err("yineleme işlecinden önce ifade yok"),
            c => {
                i += 1;
                Atom::Char(c)
            }
        };
        let rep = match chars.get(i) {
            Some('*') if i < end => Rep::Star,
            Some('+') if i < end => Rep::Plus,
            Some('?') if i < end => Rep::Opt,
            _ => Rep::One,
        };
        if rep != Rep::One {
            i += 1;
        }
        b.items.push((atom, rep));
    }
    Ok(b)
}

fn match_here(items: &[(Atom, Rep)], s: &[char], pos: usize, anchored_end: bool, icase: bool) -> Option<usize> {
    let Some(((atom, rep), rest)) = items.split_first() else {
        return if !anchored_end || pos == s.len() { Some(pos) } else { None };
    };
    match rep {
        Rep::One => {
            if pos < s.len() && atom.matches(s[pos], icase) {
                match_here(rest, s, pos + 1, anchored_end, icase)
            } else {
                None
            }
        }
        Rep::Opt => {
            if pos < s.len() && atom.matches(s[pos], icase) {
                if let Some(e) = match_here(rest, s, pos + 1, anchored_end, icase) {
                    return Some(e);
                }
            }
            match_here(rest, s, pos, anchored_end, icase)
        }
        Rep::Star | Rep::Plus => {
            let mut n = 0;
            while pos + n < s.len() && atom.matches(s[pos + n], icase) {
                n += 1;
            }
            let min = if *rep == Rep::Plus { 1 } else { 0 };
            // Açgözlü: en uzundan geriye doğru dene
            loop {
                if n < min {
                    return None;
                }
                if let Some(e) = match_here(rest, s, pos + n, anchored_end, icase) {
                    return Some(e);
                }
                if n == 0 {
                    return None;
                }
                n -= 1;
            }
        }
    }
}
