//! Sayfa satırlarını terminal kaçış dizilerine çevirme.

use alloc::collections::{BTreeMap, BTreeSet};

use gui::image::Image;
use larp::web::layout::{Line, Page, Span, Style};
use larp::{String, format};

use crate::Target;
use crate::doc::Images;

/// Hücre boyutuna küçültülmüş resimler: (adres, sütun, satır)
#[derive(Default)]
pub struct Scaled(BTreeMap<(String, usize, usize), Image>);

impl Scaled {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    fn get(&mut self, images: &Images, url: &str, cols: usize, rows: usize) -> Option<&Image> {
        let key = (String::from(url), cols, rows);
        if !self.0.contains_key(&key) {
            let img = images.get(url)?.as_ref()?.scaled(cols as i32, rows as i32 * 2);
            self.0.insert(key.clone(), img);
        }
        self.0.get(&key)
    }
}

fn style_sgr(s: &Style) -> String {
    let mut o = String::from("\x1b[0");
    let mut add = |c: &str| {
        o.push(';');
        o.push_str(c);
    };
    if s.bold || s.heading > 0 {
        add("1");
    }
    if s.underline {
        add("4");
    }
    match s.heading {
        1 => add("95"),
        2 => add("96"),
        3..=6 => add("93"),
        _ if s.mark => add("30;103"),
        _ if s.dim => add("90"),
        _ => {
            if let Some(c) = s.color {
                add(&format!("38;2;{};{};{}", c >> 16 & 255, c >> 8 & 255, c & 255));
            } else if s.code {
                add("38;2;230;190;130");
            } else if s.italic {
                // Konsolda eğik yazı yok: hafif renk farkı
                add("3;38;2;205;195;235");
            }
        }
    }
    o.push('m');
    o
}

pub struct Painter<'a> {
    pub page: &'a Page,
    pub images: &'a Images,
    pub visited: &'a BTreeSet<String>,
    pub selected: Option<Target>,
    /// Küçük harfe çevrilmiş aranan metin
    pub search: &'a str,
}

/// Karşılaştırma için küçük harf; Türkçe İ/I ayrımı gözetilmez.
pub fn fold(c: char) -> char {
    match c {
        'İ' | 'I' | 'ı' => 'i',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

/// Aranan metnin satırda başladığı karakter konumları
pub fn matches(text: &str, needle: &str) -> larp::Vec<usize> {
    let t: larp::Vec<char> = text.chars().map(fold).collect();
    let n: larp::Vec<char> = needle.chars().map(fold).collect();
    if n.is_empty() {
        return larp::Vec::new();
    }
    (0..(t.len() + 1).saturating_sub(n.len())).filter(|&i| t[i..i + n.len()] == n[..]).collect()
}

impl Painter<'_> {
    fn span_sgr(&self, s: &Span) -> String {
        let mut st = s.style;
        let target = s.field.map(Target::Field).or(s.link.map(Target::Link));
        let chosen = target.is_some() && target == self.selected;
        let mut o = if let Some(l) = s.link.filter(|_| s.field.is_none()) {
            let seen = self.page.links.get(l as usize).and_then(|u| u.as_ref()).is_some_and(|u| self.visited.contains(&larp::ToString::to_string(&u.without_fragment())));
            format!("\x1b[0;4;{}{}m", if st.bold || st.heading > 0 { "1;" } else { "" }, if seen { "35" } else { "94" })
        } else {
            if s.field.is_some() && st.color.is_none() && !st.dim {
                st.color = Some(0x8fd6b4);
            }
            style_sgr(&st)
        };
        if chosen {
            o.push_str("\x1b[7m");
        }
        o
    }

    pub fn line(&self, l: &Line, scaled: &mut Scaled) -> String {
        let text = l.text();
        let hits = matches(&text, self.search);
        let len = self.search.chars().count();
        let mut out = String::new();
        let mut pos = 0;
        for s in &l.spans {
            let n = s.text.chars().count();
            if let Some((idx, row)) = s.picture {
                let p = &self.page.pictures[idx as usize];
                let chosen = s.link.is_some() && s.link.map(Target::Link) == self.selected;
                match scaled.get(self.images, &p.url, p.cols, p.rows) {
                    Some(img) => picture_row(img, row as usize, chosen, &mut out),
                    None => out.push_str(&s.text),
                }
                pos += n;
                continue;
            }
            let sgr = self.span_sgr(s);
            out.push_str(&sgr);
            let mut lit = false;
            for (i, c) in s.text.chars().enumerate() {
                let hit = hits.iter().any(|&h| (h..h + len).contains(&(pos + i)));
                if hit != lit {
                    out.push_str(if hit { "\x1b[0;30;43m" } else { &sgr });
                    lit = hit;
                }
                out.push(c);
            }
            pos += n;
        }
        out.push_str("\x1b[0m");
        out
    }
}

/// Bir hücre satırı: üst yarısı yazı, alt yarısı zemin rengi
fn picture_row(img: &Image, row: usize, chosen: bool, out: &mut String) {
    let px = |x: usize, y: usize| -> u32 {
        let p = img.px.get(y * img.w as usize + x).copied().unwrap_or(0);
        // Saydam yerler koyu zemine karışır
        let a = p >> 24;
        let mix = |s: u32| (p >> s & 255) * a / 255 + 0x18 * (255 - a) / 255;
        let c = mix(16) << 16 | mix(8) << 8 | mix(0);
        if chosen { c ^ 0x404040 } else { c }
    };
    let (mut fg, mut bg) = (u32::MAX, u32::MAX);
    for x in 0..img.w as usize {
        let (t, b) = (px(x, row * 2), px(x, row * 2 + 1));
        if t != fg {
            out.push_str(&format!("\x1b[38;2;{};{};{}m", t >> 16 & 255, t >> 8 & 255, t & 255));
            fg = t;
        }
        if b != bg {
            out.push_str(&format!("\x1b[48;2;{};{};{}m", b >> 16 & 255, b >> 8 & 255, b & 255));
            bg = b;
        }
        out.push('▀');
    }
    out.push_str("\x1b[0m");
}
