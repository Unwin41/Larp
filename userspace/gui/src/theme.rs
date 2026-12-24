//! Masaüstü renkleri ve ölçüleri.
//!
//! Tek bir grafit ramp (çok hafif mavi): yüzeyler, çizgiler ve üç yazı rolü
//! buradan gelir. Renk içerikte kalır (terminalin ANSI renkleri, uygulama
//! ikonları, izleyicinin grafiği); kabuk sakin, tek vurgu rengi seyrek.

// Duvar kâğıdı: aynı nötrün iki tonu arasında hafif geçiş
pub const DESK_A: u32 = 0x16181d;
pub const DESK_B: u32 = 0x0d0e11;

pub const PANEL_BG: u32 = 0x0b0c0f;
pub const PANEL_ALPHA: u32 = 230;
pub const PANEL_H: i32 = 32;

// Yüzeyler (koyudan açığa)
pub const INSET: u32 = 0x101114;
pub const WIN_BG: u32 = 0x15161a;
pub const SURFACE: u32 = 0x1b1c21;
pub const SURFACE_2: u32 = 0x222329;
pub const TITLE_ACTIVE: u32 = 0x1e1f24;
pub const TITLE_INACTIVE: u32 = 0x18191d;
pub const HOVER: u32 = 0x2a2c33;
/// Seçim: vurgu renginin yüzeye karışmış hâli
pub const SELECTION: u32 = 0x243049;

// Çizgiler (birincil yazının %6-10'u kadar)
pub const HAIRLINE: u32 = 0x24262b;
pub const BORDER: u32 = 0x2a2c32;
pub const BORDER_ACTIVE: u32 = 0x3a3d45;

// Üç yazı rolü
pub const TEXT: u32 = 0xe4e6eb;
pub const TEXT_DIM: u32 = 0xa3a7b1;
pub const MUTED: u32 = 0x80848f;

/// Tek vurgu: seçim, birincil düğme, izlenen değer
pub const ACCENT: u32 = 0x7aa2f7;
pub const ACCENT_STRONG: u32 = 0x3d63c4;
pub const ACCENT_HOVER: u32 = 0x4a70d1;

/// İçerikte ikinci renk (oyunlar, takvim, ses çubukları); kabukta kullanılmaz
pub const ACCENT_2: u32 = 0xbb9af7;

// Anlamsal ve ikon renkleri (yalnızca içerikte)
pub const RED: u32 = 0xe5484d;
pub const GREEN: u32 = 0x9ece6a;
pub const YELLOW: u32 = 0xe0af68;
pub const CYAN: u32 = 0x7dcfff;
pub const ORANGE: u32 = 0xff9e64;
pub const WHITE: u32 = 0xffffff;
pub const BLACK: u32 = 0x000000;

pub const TITLE_H: i32 = 36;
pub const BORDER_W: i32 = 1;
pub const RADIUS: i32 = 10;
pub const SHADOW: i32 = 16;
pub const SHADOW_DY: i32 = 4;
/// Kenardan yeniden boyutlandırma için tutma payı
pub const GRIP: i32 = 8;

/// ANSI 16 renk (konsolla aynı).
pub const ANSI: [u32; 16] = [
    0x1d2030, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5, 0x414868, 0xff899d,
    0xb9f27c, 0xffc777, 0x8db0ff, 0xc7a9ff, 0xa4daff, 0xffffff,
];
pub const TERM_BG: u32 = 0x111216;
pub const TERM_FG: u32 = 0xd8dee9;

/// Larp'ın varsayılan duvar kâğıdı: tek nötrün iki tonu arasında sakin bir
/// geçiş (sol üst biraz daha açık) ve sağ altta silik logo.
pub fn default_wallpaper(w: i32, h: i32) -> crate::gfx::Canvas {
    let mut c = crate::gfx::Canvas::new(w, h, DESK_A);
    // Tonlar birbirine çok yakın; bantlanmasın diye 4×4 Bayer ile titreştirilir.
    const BAYER: [[i64; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let span = (w * 2 + h * 3) as i64;
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as i64;
    for y in 0..h {
        for x in 0..w {
            let t = (x * 2 + y * 3) as i64 * 65536 / span;
            let th = BAYER[(y & 3) as usize][(x & 3) as usize] * 4096 + 2048;
            let mut col = 0u32;
            for s in [16, 8, 0] {
                let (a, b) = (ch(DESK_A, s), ch(DESK_B, s));
                let v = (a * 65536 + (b - a) * t + th) >> 16;
                col |= (v.clamp(0, 255) as u32) << s;
            }
            c.px[(y * w + x) as usize] = col;
        }
    }
    // Sağ altta silik logo ve yazı
    let lx = w - 200;
    let ly = h - 190;
    let mut tmp = crate::gfx::Canvas::new(120, 120, 0);
    crate::icons::logo(&mut tmp, 0, 0, 28);
    for yy in 0..120 {
        for xx in 0..120 {
            let v = tmp.px[(yy * 120 + xx) as usize];
            if v != 0 {
                let (px, py) = (lx + xx, ly + yy);
                if px >= 0 && py >= 0 && px < w && py < h {
                    let i = (py * w + px) as usize;
                    c.px[i] = crate::gfx::mix(c.px[i], v, 28);
                }
            }
        }
    }
    let t = "larp";
    let tw = crate::gfx::Font::Large.width(t);
    let saved: alloc::vec::Vec<u32> = c.px.clone();
    c.text(lx + 60 - tw / 2 + 12, ly + 128, t, TEXT, crate::gfx::Font::Large);
    // Yazıyı da silikleştir
    for (p, o) in c.px.iter_mut().zip(saved.iter()) {
        if *p != *o {
            *p = crate::gfx::mix(*o, *p, 40);
        }
    }
    c
}
