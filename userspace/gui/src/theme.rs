//! Masaüstü renkleri ve ölçüleri (metin konsoluyla aynı koyu palet).

pub const DESK_A: u32 = 0x161a33;
pub const DESK_B: u32 = 0x2a1846;
pub const DESK_C: u32 = 0x0e1a2e;

pub const PANEL_BG: u32 = 0x0d0f18;
pub const PANEL_ALPHA: u32 = 225;
pub const PANEL_H: i32 = 32;

pub const WIN_BG: u32 = 0x1a1b26;
pub const SURFACE: u32 = 0x1f2335;
pub const SURFACE_2: u32 = 0x24283b;
pub const TITLE_ACTIVE: u32 = 0x262a40;
pub const TITLE_INACTIVE: u32 = 0x1d2031;
pub const BORDER_ACTIVE: u32 = 0x4a5380;
pub const BORDER: u32 = 0x2c3049;
pub const HOVER: u32 = 0x2f3550;
pub const SELECTION: u32 = 0x2e4170;

pub const TEXT: u32 = 0xc0caf5;
pub const TEXT_DIM: u32 = 0x9aa5ce;
pub const MUTED: u32 = 0x6b7394;
pub const ACCENT: u32 = 0x7aa2f7;
pub const ACCENT_2: u32 = 0xbb9af7;
pub const RED: u32 = 0xf7768e;
pub const GREEN: u32 = 0x9ece6a;
pub const YELLOW: u32 = 0xe0af68;
pub const CYAN: u32 = 0x7dcfff;
pub const ORANGE: u32 = 0xff9e64;
pub const WHITE: u32 = 0xffffff;
pub const BLACK: u32 = 0x000000;

pub const TITLE_H: i32 = 34;
pub const BORDER_W: i32 = 1;
pub const RADIUS: i32 = 10;
pub const SHADOW: i32 = 18;
pub const SHADOW_DY: i32 = 6;
/// Kenardan yeniden boyutlandırma için tutma payı
pub const GRIP: i32 = 6;

/// ANSI 16 renk (konsolla aynı).
pub const ANSI: [u32; 16] = [
    0x1d2030, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5, 0x414868, 0xff899d,
    0xb9f27c, 0xffc777, 0x8db0ff, 0xc7a9ff, 0xa4daff, 0xffffff,
];
pub const TERM_BG: u32 = 0x13141f;
pub const TERM_FG: u32 = 0xd8dee9;

/// Larp'ın varsayılan duvar kâğıdı: çapraz geçişli koyu zemin, yumuşak
/// ışımalar ve sağ altta silik logo.
pub fn default_wallpaper(w: i32, h: i32) -> crate::gfx::Canvas {
    let mut c = crate::gfx::Canvas::new(w, h, DESK_A);
    let glows = [
        (w * 4 / 5, h / 5, h * 3 / 4, ACCENT_2, 60u32),
        (w / 6, h * 9 / 10, h * 2 / 3, 0x1f6f8b, 55),
        (w / 2, h / 2, h / 2, 0x3d59a1, 22),
    ];
    let span = (w * 2 + h * 3) as i64;
    for y in 0..h {
        for x in 0..w {
            let t = ((x * 2 + y * 3) as i64 * 255 / span) as u32;
            let mut col = if t < 128 { crate::gfx::mix(DESK_A, DESK_C, t * 2) } else { crate::gfx::mix(DESK_C, DESK_B, (t - 128) * 2) };
            for &(gx, gy, gr, gc, ga) in &glows {
                let (dx, dy) = ((x - gx) as i64, (y - gy) as i64);
                let d2 = dx * dx + dy * dy;
                let r2 = gr as i64 * gr as i64;
                if d2 < r2 {
                    let f = ((r2 - d2) * 256 / r2) as u32; // 0..256
                    let a = ga * f * f / 65536;
                    col = crate::gfx::mix(col, gc, a);
                }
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
                    c.px[i] = crate::gfx::mix(c.px[i], v, 40);
                }
            }
        }
    }
    let t = "larp";
    let tw = crate::gfx::Font::LargeBold.width(t);
    let saved: alloc::vec::Vec<u32> = c.px.clone();
    c.text(lx + 60 - tw / 2 + 10, ly + 126, t, WHITE, crate::gfx::Font::LargeBold);
    // Yazıyı da silikleştir
    for (p, o) in c.px.iter_mut().zip(saved.iter()) {
        if *p != *o {
            *p = crate::gfx::mix(*o, *p, 60);
        }
    }
    c
}

