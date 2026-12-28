//! `@font-face`: sayfanın getirdiği yazı tipleri.
//!
//! Bir ailenin yüzleri süreç boyunca geçerli bir numarayla saklanır; hesaplanmış
//! stil yalnızca numarayı taşır ([`super::style::Style::web`]). Dosyaları çizim
//! katmanı, ilk gereksindiğinde ister (`gui::text::wanted`).

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// Kapsadığı kalınlıklar
    pub weight: (u16, u16),
    pub italic: bool,
    /// Denenecek adresler
    pub src: Vec<String>,
    /// `unicode-range`; boşsa hepsi
    pub ranges: Vec<(u32, u32)>,
}

impl Face {
    pub fn covers(&self, ch: char) -> bool {
        self.ranges.is_empty() || self.ranges.iter().any(|r| (r.0..=r.1).contains(&(ch as u32)))
    }

    /// İstenen biçime uzaklık (küçük olan seçilir)
    pub fn distance(&self, weight: u16, italic: bool) -> u32 {
        let (lo, hi) = self.weight;
        let d = if weight < lo { lo - weight } else { weight.saturating_sub(hi) } as u32;
        // İnce istenince önce daha inceler, kalın istenince önce daha kalınlar (CSS Fonts 4, 5.2)
        let wrong = d != 0 && if weight > 500 { hi < weight } else { lo > weight && !(weight >= 400 && lo <= 500) };
        d + if wrong { 1000 } else { 0 } + if italic != self.italic { 10_000 } else { 0 }
    }
}

#[derive(Debug, PartialEq)]
pub struct Set {
    pub name: String,
    pub faces: Vec<Face>,
}

/// Küçük harfli aile adından numaraya
pub type Names = BTreeMap<String, u16>;

struct Global(core::cell::UnsafeCell<Vec<Rc<Set>>>);
// Stil hesabı ve çizim tek iş parçacığındadır (GUI döngüsü).
unsafe impl Sync for Global {}

#[cfg(not(test))]
static SETS: Global = Global(core::cell::UnsafeCell::new(Vec::new()));
#[cfg(test)]
std::thread_local!(static SETS: &'static Global = std::boxed::Box::leak(std::boxed::Box::new(Global(core::cell::UnsafeCell::new(Vec::new())))));

fn sets() -> &'static mut Vec<Rc<Set>> {
    #[cfg(test)]
    return unsafe { &mut *SETS.with(|s| s.0.get()) };
    #[cfg(not(test))]
    return unsafe { &mut *SETS.0.get() };
}

/// Aynı yüzler hep aynı numarayı alır; 0 kullanılmaz.
pub fn intern(set: Set) -> u16 {
    let l = sets();
    if let Some(i) = l.iter().position(|s| **s == set) {
        return i as u16 + 1;
    }
    if l.len() >= u16::MAX as usize {
        return 0;
    }
    l.push(Rc::new(set));
    l.len() as u16
}

pub fn get(id: u16) -> Option<Rc<Set>> {
    sets().get((id as usize).checked_sub(1)?).cloned()
}

/// `@font-face` gövdesi: (ad, yüz)
pub fn parse(body: &str) -> Option<(String, Face)> {
    let mut name = None;
    let mut f = Face { weight: (400, 400), italic: false, src: Vec::new(), ranges: Vec::new() };
    for d in super::selector::split_top(body, b';') {
        let Some((k, v)) = d.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        match k.as_str() {
            "font-family" => name = Some(v.trim_matches(['"', '\'']).to_owned()),
            "font-weight" => {
                let one = |w: &str| match w {
                    "normal" => Some(400),
                    "bold" => Some(700),
                    w => super::num::parse(w).map(|n| n as u16),
                };
                let w: Vec<u16> = v.split_ascii_whitespace().filter_map(one).collect();
                if let (Some(a), Some(b)) = (w.first(), w.last()) {
                    f.weight = (*a.min(b), *a.max(b));
                }
            }
            "font-style" => f.italic = v.starts_with("italic") || v.starts_with("oblique"),
            // Sonraki tanım öncekinin yerine geçer (eski tarayıcılar için yazılan .eot satırı)
            "src" => {
                f.src = super::selector::split_top(v, b',')
                    .into_iter()
                    .filter(|s| {
                        let l = s.to_ascii_lowercase();
                        let known = |t: &str| ["woff", "truetype", "opentype"].iter().any(|k| t.contains(k));
                        l.split_once("format(").is_none_or(|(_, t)| known(t)) && !l.contains(".eot") && !l.contains(".svg")
                    })
                    .filter_map(|s| {
                        let s = s.trim();
                        let i = s.find("url(")?;
                        // `format()`tan önceki kısım
                        let end = s.find(") format").or(s.find(") tech")).or(s.find(")format")).map_or(s.len(), |e| e + 1);
                        super::style::url_of(s[i..end].trim())
                    })
                    .collect();
            }
            "unicode-range" => {
                f.ranges = v
                    .split(',')
                    .filter_map(|r| {
                        let r = r.trim().get(2..)?;
                        let (a, b) = r.split_once('-').unwrap_or((r, r));
                        let hex = |s: &str, q: &str| u32::from_str_radix(&s.replace('?', q), 16).ok();
                        Some((hex(a, "0")?, hex(b, "F")?))
                    })
                    .collect();
            }
            _ => {}
        }
    }
    Some((name.filter(|n| !n.is_empty())?, f))
}
