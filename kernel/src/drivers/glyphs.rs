//! Fontta bulunmayan bazı karakterlerin çizimle üretilmesi: kutu çizgileri,
//! bloklar, oklar, madde işaretleri ve tireler. Böylece metin arayüzleri
//! (tablolar, editör, ilerleme çubukları) düzgün görünür.

/// Karakter için bir hücre içi kaplama işlevi (0-255 alfa) döner.
pub fn synth(ch: char) -> Option<Shape> {
    use Shape::*;
    Some(match ch {
        // ─ │ ┌ ┐ └ ┘ ├ ┤ ┬ ┴ ┼ (ince, kalın, çift ve yuvarlak türleri)
        '─' | '━' | '═' => Box(L | R),
        '│' | '┃' | '║' => Box(U | D),
        '┌' | '┏' | '╔' | '╭' => Box(R | D),
        '┐' | '┓' | '╗' | '╮' => Box(L | D),
        '└' | '┗' | '╚' | '╰' => Box(U | R),
        '┘' | '┛' | '╝' | '╯' => Box(U | L),
        '├' | '┣' | '╠' => Box(U | D | R),
        '┤' | '┫' | '╣' => Box(U | D | L),
        '┬' | '┳' | '╦' => Box(L | R | D),
        '┴' | '┻' | '╩' => Box(L | R | U),
        '┼' | '╋' | '╬' => Box(U | D | L | R),
        '╴' => Box(L),
        '╶' => Box(R),
        '╵' => Box(U),
        '╷' => Box(D),
        '█' => Block(0, 0, 8, 8, 255),
        '▀' => Block(0, 0, 8, 4, 255),
        '▄' => Block(0, 4, 8, 8, 255),
        '▌' => Block(0, 0, 4, 8, 255),
        '▐' => Block(4, 0, 8, 8, 255),
        '░' => Block(0, 0, 8, 8, 64),
        '▒' => Block(0, 0, 8, 8, 128),
        '▓' => Block(0, 0, 8, 8, 192),
        '▁'..='▇' => Block(0, 8 - (ch as u32 - '▁' as u32 + 1) as u8, 8, 8, 255),
        '→' => Arrow(0),
        '↓' => Arrow(1),
        '←' => Arrow(2),
        '↑' => Arrow(3),
        '•' | '∙' => Dot(28, true),
        '●' => Dot(42, true),
        '○' => Dot(42, false),
        '—' | '―' => Dash(0),
        '–' | '‒' => Dash(1),
        '…' => Ellipsis,
        '✓' | '✔' => Check,
        '✗' | '✘' | '×' => Cross,
        '▶' | '►' | '▸' => Triangle(0),
        '▼' | '▾' => Triangle(1),
        '◀' | '◄' => Triangle(2),
        '▲' => Triangle(3),
        _ => return None,
    })
}

/// Basit tipografik karakterleri fonttaki karşılıklarıyla değiştirir.
pub fn substitute(ch: char) -> Option<char> {
    Some(match ch {
        '‘' | '’' | '‚' | '′' => '\'',
        '“' | '”' | '„' | '″' => '"',
        '\u{00A0}' | '\u{2002}'..='\u{200A}' => ' ',
        '≤' | '‹' => '<',
        '≥' | '›' => '>',
        '−' => '-',
        _ => return None,
    })
}

pub const U: u8 = 1;
pub const D: u8 = 2;
pub const L: u8 = 4;
pub const R: u8 = 8;

#[derive(Clone, Copy)]
pub enum Shape {
    /// Kutu çizgisi kolları (U/D/L/R bitleri)
    Box(u8),
    /// Sekizde birlik birimlerle dikdörtgen (x0, y0, x1, y1, alfa)
    Block(u8, u8, u8, u8, u8),
    /// 0 = sağ, 1 = aşağı, 2 = sol, 3 = yukarı
    Arrow(u8),
    /// Yarıçap (hücre genişliğinin yüzdesi), dolu mu
    Dot(u8, bool),
    /// 0 = uzun tire, 1 = kısa tire
    Dash(u8),
    Ellipsis,
    Check,
    Cross,
    /// Dolu üçgen; yön Arrow ile aynı
    Triangle(u8),
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0)
    };
    let (cx, cy) = (ax + t * dx - px, ay + t * dy - py);
    sqrt(cx * cx + cy * cy)
}

fn sqrt(v: f32) -> f32 {
    if v <= 0.0 {
        return 0.0;
    }
    // Newton yöntemi (soft-float ortamında libm yok).
    let mut x = if v > 1.0 { v / 2.0 } else { 1.0 };
    for _ in 0..8 {
        x = 0.5 * (x + v / x);
    }
    x
}

/// Uzaklıktan kenar yumuşatmalı kaplama.
fn stroke(d: f32, half: f32) -> u8 {
    let a = (half + 0.5 - d).clamp(0.0, 1.0);
    (a * 255.0) as u8
}

impl Shape {
    /// `w`×`h` hücresinde (dx, dy) pikselinin kaplaması. `glyph_h`: harf yüksekliği
    /// (satır aralığı hariç); tire ve oklar bunun ortasına hizalanır.
    pub fn coverage(self, dx: usize, dy: usize, w: usize, h: usize, glyph_h: usize) -> u8 {
        let t = (glyph_h / 16).max(1); // çizgi kalınlığı
        let (x, y) = (dx as f32 + 0.5, dy as f32 + 0.5);
        let (wf, gh) = (w as f32, glyph_h as f32);
        let cx = (w / 2) as f32;
        let cy = (glyph_h / 2 + 1) as f32;
        match self {
            Shape::Box(arms) => {
                let (lx0, lx1) = (w / 2 - t / 2, w / 2 - t / 2 + t);
                let mid = glyph_h / 2 + 1;
                let (ly0, ly1) = (mid - t / 2, mid - t / 2 + t);
                let in_v = dx >= lx0 && dx < lx1;
                let in_h = dy >= ly0 && dy < ly1;
                let hit = (in_v && arms & U != 0 && dy < ly1)
                    || (in_v && arms & D != 0 && dy >= ly0)
                    || (in_h && arms & L != 0 && dx < lx1)
                    || (in_h && arms & R != 0 && dx >= lx0);
                if hit { 255 } else { 0 }
            }
            Shape::Block(x0, y0, x1, y1, a) => {
                let inside = dx * 8 >= x0 as usize * w
                    && dx * 8 < x1 as usize * w
                    && dy * 8 >= y0 as usize * h
                    && dy * 8 < y1 as usize * h;
                if inside { a } else { 0 }
            }
            Shape::Arrow(dir) => {
                // Sağa bakan oku döndürerek çiz.
                let s = wf.min(gh) * 0.8;
                let (ux, uy) = match dir {
                    0 => (x - cx, y - cy),
                    1 => (y - cy, cx - x),
                    2 => (cx - x, cy - y),
                    _ => (cy - y, x - cx),
                };
                let half = s / 2.0;
                let head = s * 0.4;
                let d = dist_to_segment(ux, uy, -half, 0.0, half, 0.0)
                    .min(dist_to_segment(ux, uy, half, 0.0, half - head, -head))
                    .min(dist_to_segment(ux, uy, half, 0.0, half - head, head));
                stroke(d, t as f32 * 0.6)
            }
            Shape::Dot(pct, filled) => {
                let r = wf * pct as f32 / 100.0;
                let d = sqrt((x - cx) * (x - cx) + (y - cy) * (y - cy));
                if filled {
                    stroke(d - r, 0.0)
                } else {
                    stroke((d - r).abs(), t as f32 * 0.5)
                }
            }
            Shape::Dash(kind) => {
                let mid = glyph_h / 2 + 1;
                let inset = if kind == 0 { 0 } else { w / 6 };
                if dx >= inset && dx < w - inset && dy >= mid - t / 2 && dy < mid - t / 2 + t {
                    255
                } else {
                    0
                }
            }
            Shape::Ellipsis => {
                let base = gh * 0.78;
                let r = (wf / 10.0).max(0.8);
                let mut best = f32::MAX;
                for i in 0..3 {
                    let px = wf * (0.2 + 0.3 * i as f32);
                    best = best.min(sqrt((x - px) * (x - px) + (y - base) * (y - base)));
                }
                stroke(best - r, 0.0)
            }
            Shape::Check => {
                let d = dist_to_segment(x, y, wf * 0.12, gh * 0.55, wf * 0.4, gh * 0.78).min(
                    dist_to_segment(x, y, wf * 0.4, gh * 0.78, wf * 0.9, gh * 0.28),
                );
                stroke(d, t as f32 * 0.7)
            }
            Shape::Cross => {
                let d = dist_to_segment(x, y, wf * 0.15, gh * 0.3, wf * 0.85, gh * 0.8).min(
                    dist_to_segment(x, y, wf * 0.85, gh * 0.3, wf * 0.15, gh * 0.8),
                );
                stroke(d, t as f32 * 0.6)
            }
            Shape::Triangle(dir) => {
                let s = wf.min(gh) * 0.4;
                let (ux, uy) = match dir {
                    0 => (x - cx, y - cy),
                    1 => (y - cy, cx - x),
                    2 => (cx - x, cy - y),
                    _ => (cy - y, x - cx),
                };
                // Sağa bakan üçgen: x ∈ [-s, s], |y| ≤ (s - x) / 2
                let inside = ux >= -s && ux <= s && uy.abs() <= (s - ux) / 2.0;
                if inside { 255 } else { 0 }
            }
        }
    }
}
