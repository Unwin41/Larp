//! Harflerden satırlar: seçme, kopyalama, arama ve düz metin çıktısı.

use alloc::string::String;
use alloc::vec::Vec;

use super::render::Letter;

/// Satırdaki bir harf; yer dört köşeyle (üst sol, üst sağ, alt sağ, alt sol)
#[derive(Clone, Debug)]
pub struct Glyph {
    pub text: String,
    pub quad: [(f32, f32); 4],
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub glyphs: Vec<Glyph>,
    /// Önceki satırdan ayrı bir paragraf
    pub gap: bool,
}

impl Line {
    pub fn text(&self) -> String {
        self.glyphs.iter().map(|g| g.text.as_str()).collect()
    }
}

fn dot(a: (f32, f32), b: (f32, f32)) -> f32 {
    a.0 * b.0 + a.1 * b.1
}

fn len(a: (f32, f32)) -> f32 {
    libm::hypotf(a.0, a.1)
}

/// Yazılış sırasını koruyarak satırlara böler; boşlukları uzaklıktan bulur.
pub fn lines(letters: &[Letter]) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut last: Option<&Letter> = None;
    let mut line = Line::default();
    for l in letters {
        let size = len(l.up).max(0.01);
        if l.text.is_empty() || !size.is_finite() || !(libm::fabsf(l.at.0) < 1e6 && libm::fabsf(l.at.1) < 1e6) {
            continue;
        }
        let blank = l.text.chars().all(char::is_whitespace);
        if let Some(p) = last {
            let go = if len(p.go) > 0.0 { p.go } else { l.go };
            let n = len(go).max(1e-6);
            let dir = (go.0 / n, go.1 / n);
            let end = (p.at.0 + p.go.0, p.at.1 + p.go.1);
            let d = (l.at.0 - end.0, l.at.1 - end.1);
            let along = dot(d, dir);
            let side = d.0 * dir.1 - d.1 * dir.0;
            let big = size.max(len(p.up));
            let same_way = dot(l.go, dir) >= 0.0;
            // Üst üste basılan (sahte kalın) harfler
            let twin = l.text == p.text && len((l.at.0 - p.at.0, l.at.1 - p.at.1)) < size * 0.12;
            if twin {
                continue;
            }
            if libm::fabsf(side) > big * 0.6 || !same_way || along < -big * 1.5 || along > big * 6.0 {
                let gap = libm::fabsf(side) > big * 1.8;
                push(&mut out, core::mem::take(&mut line));
                line.gap = gap;
            } else if along > size * 0.18 && !blank && line.glyphs.last().is_some_and(|g| !g.text.ends_with(char::is_whitespace)) {
                let up = p.up;
                let e2 = l.at;
                line.glyphs.push(Glyph { text: " ".into(), quad: quad(end, (e2.0 - end.0, e2.1 - end.1), up) });
            }
        }
        line.glyphs.push(Glyph { text: l.text.clone(), quad: quad(l.at, l.go, l.up) });
        last = Some(l);
    }
    push(&mut out, line);
    out
}

fn push(out: &mut Vec<Line>, mut l: Line) {
    while l.glyphs.last().is_some_and(|g| g.text.chars().all(char::is_whitespace)) {
        l.glyphs.pop();
    }
    if !l.glyphs.is_empty() {
        logical(&mut l.glyphs);
        out.push(l);
    }
}

fn rtl(g: &Glyph) -> bool {
    g.text.chars().any(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'))
}

/// Sağdan sola yazılar çoğu belgede ekrandaki sırayla, soldan sağa saklanır;
/// okunuş sırasına çevrilir. Aradaki sayılar ve Latin sözcükler olduğu gibi kalır.
fn logical(g: &mut [Glyph]) {
    let mut turn = 0;
    for w in g.windows(2) {
        if rtl(&w[0]) && rtl(&w[1]) {
            let step = (w[1].quad[0].0 - w[0].quad[0].0, w[1].quad[0].1 - w[0].quad[0].1);
            let side = (w[0].quad[1].0 - w[0].quad[0].0, w[0].quad[1].1 - w[0].quad[0].1);
            turn += if dot(step, side) > 0.0 { 1 } else { -1 };
        }
    }
    if turn <= 0 {
        return;
    }
    let ltr = |g: &Glyph| !rtl(g) && g.text.chars().any(char::is_alphanumeric);
    // Çoğu Latin olan satırda yalnızca yabancı bölümler, ötekinde satırın tamamı döner
    let whole = g.iter().filter(|x| rtl(x)).count() * 2 > g.iter().filter(|x| ltr(x)).count();
    let flip = |g: &mut [Glyph], want: &dyn Fn(&Glyph) -> bool| {
        let mut i = 0;
        while i < g.len() {
            if !want(&g[i]) {
                i += 1;
                continue;
            }
            // Bölüm, aynı yönlü son harfe kadar uzanır
            let mut e = i;
            for (k, x) in g.iter().enumerate().skip(i) {
                if want(x) {
                    e = k;
                } else if ltr(x) || rtl(x) {
                    break;
                }
            }
            g[i..=e].reverse();
            i = e + 1;
        }
    };
    if whole {
        g.reverse();
        flip(g, &ltr);
    } else {
        flip(g, &rtl);
    }
}

fn quad(at: (f32, f32), go: (f32, f32), up: (f32, f32)) -> [(f32, f32); 4] {
    let (a, d) = (0.85, 0.22);
    let top = (at.0 + up.0 * a, at.1 + up.1 * a);
    let low = (at.0 - up.0 * d, at.1 - up.1 * d);
    [top, (top.0 + go.0, top.1 + go.1), (low.0 + go.0, low.1 + go.1), low]
}

/// Sayfanın düz metni
pub fn plain(lines: &[Line]) -> String {
    let mut s = String::new();
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            s.push('\n');
            if l.gap {
                s.push('\n');
            }
        }
        s.push_str(&l.text());
    }
    s
}

/// Aramada büyük/küçük harf ve Türkçe ı/i ayrımı gözetilmez.
pub fn fold(s: &str) -> Vec<char> {
    s.chars().flat_map(folded).collect()
}

fn folded(c: char) -> impl Iterator<Item = char> {
    let c = match c {
        'İ' | 'I' | 'ı' => 'i',
        '\u{a0}' | '\t' | '\n' => ' ',
        '’' => '\'',
        '“' | '”' => '"',
        c => c,
    };
    // Bitişik harfler (ﬁ, ﬂ…) ayrı yazılmış gibi aranır
    let parts: &[char] = match c {
        'ﬀ' => &['f', 'f'],
        'ﬁ' => &['f', 'i'],
        'ﬂ' => &['f', 'l'],
        'ﬃ' => &['f', 'f', 'i'],
        'ﬄ' => &['f', 'f', 'l'],
        _ => &[],
    };
    let one = parts.is_empty().then(|| c.to_lowercase());
    parts.iter().copied().chain(one.into_iter().flatten())
}

/// Metindeki eşleşmeler, sayfadaki harf sırasıyla (ilk, son+1)
pub fn search(lines: &[Line], what: &[char]) -> Vec<(usize, usize)> {
    let mut chars: Vec<(char, usize)> = Vec::new();
    let mut n = 0;
    for l in lines {
        // Satır sonu boşluk sayılır; tireyle bölünmüş sözcük birleştirilir
        if chars.len() > 1 && chars[chars.len() - 1].0 == '-' && chars[chars.len() - 2].0.is_alphabetic() {
            chars.pop();
        } else if !chars.is_empty() {
            chars.push((' ', n.max(1) - 1));
        }
        for g in &l.glyphs {
            chars.extend(g.text.chars().flat_map(folded).map(|c| (c, n)));
            n += 1;
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while !what.is_empty() && i + what.len() <= chars.len() {
        if chars[i..i + what.len()].iter().zip(what).all(|(a, b)| a.0 == *b) {
            out.push((chars[i].1, chars[i + what.len() - 1].1 + 1));
            i += what.len();
        } else {
            i += 1;
        }
    }
    out
}
