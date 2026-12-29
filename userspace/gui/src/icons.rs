//! Kodla çizilen ikonlar (her boyutta keskin kalsın diye bitmap yerine şekil).

use crate::gfx::{Canvas, Font, Rect, mix};
use crate::theme::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Terminal,
    Folder,
    File,
    TextFile,
    Program,
    Monitor,
    Calculator,
    About,
    Logout,
    Reboot,
    Power,
    Settings,
    Notepad,
    Music,
    Clock,
    Image,
    Audio,
    Screenshot,
    Games,
    Lock,
    Network,
    Keyboard,
    Globe,
    Doom,
    Pdf,
}

impl Icon {
    pub const ALL: [Icon; 25] = [
        Icon::Terminal,
        Icon::Folder,
        Icon::File,
        Icon::TextFile,
        Icon::Program,
        Icon::Monitor,
        Icon::Calculator,
        Icon::About,
        Icon::Logout,
        Icon::Reboot,
        Icon::Power,
        Icon::Settings,
        Icon::Notepad,
        Icon::Music,
        Icon::Clock,
        Icon::Image,
        Icon::Audio,
        Icon::Screenshot,
        Icon::Games,
        Icon::Lock,
        Icon::Network,
        Icon::Keyboard,
        Icon::Globe,
        Icon::Doom,
        Icon::Pdf,
    ];

    /// Protokolde taşınan numara
    pub fn to_u8(self) -> u8 {
        Self::ALL.iter().position(|&i| i == self).unwrap_or(4) as u8
    }

    pub fn from_u8(v: u8) -> Icon {
        Self::ALL.get(v as usize).copied().unwrap_or(Icon::Program)
    }
}

/// `s` × `s` boyutunda ikonu (x, y) konumuna çizer.
pub fn draw(c: &mut Canvas, icon: Icon, x: i32, y: i32, s: i32) {
    // Ölçek: 1/4 piksel biriminde, 48'lik tasarım ızgarasından
    let q = |v: i32| v * s * 4 / 48;
    let px = |v: i32| v * s / 48;
    let r = Rect::new(x, y, s, s);
    let qx = x * 4;
    let qy = y * 4;
    let lw = (s * 4 / 16).max(4); // çizgi kalınlığı (1/4 px)
    match icon {
        Icon::Terminal => {
            c.round_rect(r.inset(px(2)), px(8).max(2), 0x3b4261);
            c.round_rect(r.inset(px(4)), px(6).max(2), 0x15161e);
            c.fill(Rect::new(x + px(4) + px(4), y + px(9), s - px(16), 1.max(px(1))), 0x2c3049);
            // ">" ve "_"
            c.line_q(qx + q(13), qy + q(18), qx + q(21), qy + q(25), lw, GREEN);
            c.line_q(qx + q(21), qy + q(25), qx + q(13), qy + q(32), lw, GREEN);
            c.line_q(qx + q(24), qy + q(33), qx + q(34), qy + q(33), lw, TEXT);
        }
        Icon::Folder => {
            let back = 0xc28a3e;
            let front = YELLOW;
            c.round_rect(Rect::new(x + px(4), y + px(9), px(18), px(10)), px(3).max(1), back);
            c.round_rect(Rect::new(x + px(4), y + px(13), s - px(8), px(29)), px(4).max(1), back);
            c.round_rect(Rect::new(x + px(4), y + px(17), s - px(8), px(25)), px(4).max(1), front);
            c.fill(Rect::new(x + px(6), y + px(18), s - px(12), 1), mix(front, WHITE, 90));
        }
        Icon::File | Icon::TextFile | Icon::Program => {
            let page = 0xdfe3f0;
            let body = Rect::new(x + px(9), y + px(4), s - px(18), s - px(8));
            c.round_rect(body, px(4).max(1), page);
            // Kıvrık köşe
            let k = px(11);
            // Kıvrımın alt-sol üçgeni koyu (arka plan bilinmediğinden köşe kesilmez)
            for i in 0..k {
                c.fill(Rect::new(body.right() - k, body.y + i, i + 1, 1), mix(page, 0x7a83a8, 150));
            }
            match icon {
                Icon::TextFile => {
                    for i in 0..4 {
                        let yy = body.y + px(17) + i * px(6);
                        let w = if i == 3 { px(14) } else { body.w - px(10) };
                        c.fill(Rect::new(body.x + px(5), yy, w, px(2).max(1)), 0x8a93b5);
                    }
                }
                Icon::Program => {
                    c.round_rect(Rect::new(body.x + px(5), body.y + px(16), body.w - px(10), px(18)), px(3).max(1), 0x2e3c64);
                    c.line_q(qx + q(17), qy + q(28), qx + q(21), qy + q(31), lw * 3 / 4, GREEN);
                    c.line_q(qx + q(21), qy + q(31), qx + q(17), qy + q(34), lw * 3 / 4, GREEN);
                }
                _ => {}
            }
        }
        Icon::Monitor => {
            c.round_rect(r.inset(px(2)), px(8).max(2), 0x2e4170);
            c.round_rect(r.inset(px(4)), px(6).max(2), 0x1a2340);
            let pts = [(9, 32), (16, 26), (21, 30), (28, 17), (33, 23), (39, 14)];
            for w in pts.windows(2) {
                let (a, b) = (w[0], w[1]);
                c.line_q(qx + q(a.0), qy + q(a.1), qx + q(b.0), qy + q(b.1), lw, CYAN);
            }
            c.fill(Rect::new(x + px(9), y + px(37), s - px(18), 1.max(px(1))), 0x3b4b7a);
        }
        Icon::Calculator => {
            c.round_rect(r.inset(px(4)).offset(0, 0), px(7).max(2), 0x3b3550);
            c.round_rect(Rect::new(x + px(9), y + px(8), s - px(18), px(10)), px(2).max(1), 0x9ece6a);
            for row in 0..3 {
                for col in 0..3 {
                    let color = if col == 2 { ORANGE } else { 0x6b7394 };
                    c.round_rect(
                        Rect::new(x + px(9 + col * 11), y + px(21 + row * 8), px(8), px(6)),
                        px(2).max(1),
                        color,
                    );
                }
            }
        }
        Icon::About => {
            c.circle(x + s / 2, y + s / 2, s / 2 - px(3), ACCENT);
            c.circle(x + s / 2, y + px(15), px(3).max(1), WIN_BG);
            c.round_rect(Rect::new(x + s / 2 - px(3), y + px(21), px(6).max(2), px(16)), px(2).max(1), WIN_BG);
        }
        Icon::Logout => {
            c.line_q(qx + q(10), qy + q(10), qx + q(26), qy + q(10), lw, TEXT_DIM);
            c.line_q(qx + q(10), qy + q(10), qx + q(10), qy + q(38), lw, TEXT_DIM);
            c.line_q(qx + q(10), qy + q(38), qx + q(26), qy + q(38), lw, TEXT_DIM);
            c.line_q(qx + q(20), qy + q(24), qx + q(40), qy + q(24), lw, TEXT_DIM);
            c.line_q(qx + q(32), qy + q(16), qx + q(40), qy + q(24), lw, TEXT_DIM);
            c.line_q(qx + q(32), qy + q(32), qx + q(40), qy + q(24), lw, TEXT_DIM);
        }
        Icon::Reboot => {
            ring(c, x + s / 2, y + s / 2, s * 15 / 48, lw, TEXT_DIM, true);
            c.line_q(qx + q(34), qy + q(8), qx + q(34), qy + q(17), lw, TEXT_DIM);
            c.line_q(qx + q(34), qy + q(17), qx + q(25), qy + q(17), lw, TEXT_DIM);
        }
        Icon::Power => {
            ring(c, x + s / 2, y + s / 2 + px(2), s * 15 / 48, lw, TEXT_DIM, false);
            c.line_q(qx + q(24), qy + q(6), qx + q(24), qy + q(24), lw, TEXT_DIM);
        }
        Icon::Settings => {
            // Dişli: 8 diş, gövde, ortada delik
            let (cx, cy) = (x + s / 2, y + s / 2);
            let col = 0x8f9bc4;
            for i in 0..8 {
                let a = i as f32 * core::f32::consts::PI / 4.0;
                let (dx, dy) = (libm::cosf(a), libm::sinf(a));
                let r0 = s as f32 * 0.22;
                let r1 = s as f32 * 0.43;
                c.line_q(
                    ((cx as f32 + dx * r0) * 4.0) as i32,
                    ((cy as f32 + dy * r0) * 4.0) as i32,
                    ((cx as f32 + dx * r1) * 4.0) as i32,
                    ((cy as f32 + dy * r1) * 4.0) as i32,
                    (s * 4 * 7 / 48).max(6),
                    col,
                );
            }
            c.circle(cx, cy, s * 14 / 48, col);
            c.circle(cx, cy, s * 6 / 48, 0x1a1b26);
        }
        Icon::Notepad => {
            let body = Rect::new(x + px(8), y + px(5), s - px(16), s - px(9));
            c.round_rect(body, px(4).max(1), 0xf4e3a1);
            c.round_rect(Rect::new(body.x, body.y, body.w, px(9)), px(4).max(1), 0xe0af68);
            c.fill(Rect::new(body.x, body.y + px(5), body.w, px(4)), 0xe0af68);
            for i in 0..4 {
                let yy = body.y + px(16) + i * px(6);
                c.fill(Rect::new(body.x + px(5), yy, body.w - px(10), px(2).max(1)), 0xb8a77a);
            }
            // Kalem
            c.line_q(qx + q(40), qy + q(14), qx + q(26), qy + q(38), lw * 3 / 2, ACCENT);
            c.line_q(qx + q(26), qy + q(38), qx + q(25), qy + q(41), lw, 0x2a2a3a);
        }
        Icon::Music | Icon::Audio => {
            if icon == Icon::Music {
                c.round_rect(r.inset(px(3)), px(10).max(2), 0x7c4dbd);
                c.round_rect(r.inset(px(3)).offset(0, 0), px(10).max(2), mix(0x7c4dbd, ACCENT_2, 80));
            } else {
                let body = Rect::new(x + px(9), y + px(4), s - px(18), s - px(8));
                c.round_rect(body, px(4).max(1), 0xd7c8f5);
            }
            let ink = if icon == Icon::Music { WHITE } else { 0x5b3d99 };
            // Çift sekizlik nota
            c.circle(x + px(18), y + px(33), px(5).max(2), ink);
            c.circle(x + px(32), y + px(30), px(5).max(2), ink);
            c.line_q(qx + q(22), qy + q(33), qx + q(22), qy + q(14), lw, ink);
            c.line_q(qx + q(36), qy + q(30), qx + q(36), qy + q(11), lw, ink);
            c.line_q(qx + q(22), qy + q(14), qx + q(36), qy + q(11), lw * 3 / 2, ink);
        }
        Icon::Clock => {
            let (cx, cy) = (x + s / 2, y + s / 2);
            c.circle(cx, cy, s / 2 - px(3), 0xe6e9f5);
            c.circle(cx, cy, s / 2 - px(6), 0x24283b);
            for i in 0..12 {
                let a = i as f32 * core::f32::consts::PI / 6.0;
                let rr = (s / 2 - px(9)) as f32;
                let (tx, ty) = (cx as f32 + libm::cosf(a) * rr, cy as f32 + libm::sinf(a) * rr);
                c.circle(tx as i32, ty as i32, 1.max(px(1)), if i % 3 == 0 { WHITE } else { MUTED });
            }
            c.line_q(cx * 4, cy * 4, qx + q(24), qy + q(13), lw, WHITE);
            c.line_q(cx * 4, cy * 4, qx + q(32), qy + q(28), lw, ACCENT);
            c.circle(cx, cy, px(2).max(1), ORANGE);
        }
        Icon::Image => {
            let body = Rect::new(x + px(4), y + px(8), s - px(8), s - px(16));
            c.round_rect(body, px(5).max(1), 0x3d59a1);
            c.round_rect(body.inset(px(2)), px(4).max(1), 0x7dcfff);
            // Güneş ve dağlar
            c.circle(x + px(32), y + px(17), px(4).max(1), YELLOW);
            let base = body.bottom() - px(3);
            for i in 0..px(18) {
                // sol büyük dağ
                c.fill(Rect::new(x + px(7) + px(16) - i, base - i, i * 2, 1), 0x2f8a5b);
            }
            for i in 0..px(11) {
                c.fill(Rect::new(x + px(30) - i, base - i, i * 2, 1), 0x56b07a);
            }
        }
        Icon::Screenshot => {
            c.round_rect(Rect::new(x + px(4), y + px(12), s - px(8), s - px(20)), px(6).max(2), 0x3b4261);
            c.round_rect(Rect::new(x + px(16), y + px(7), px(16), px(8)), px(3).max(1), 0x3b4261);
            c.circle(x + s / 2, y + px(27), px(9).max(2), 0x16161e);
            c.circle(x + s / 2, y + px(27), px(6).max(2), ACCENT);
            c.circle(x + s / 2 - px(2), y + px(25), px(2).max(1), 0xd0dcff);
            c.circle(x + px(36), y + px(17), px(2).max(1), RED);
        }
        Icon::Games => {
            let body = Rect::new(x + px(3), y + px(14), s - px(6), px(22));
            c.round_rect(body, px(11).max(2), 0x5a4b8c);
            // Yön tuşları
            c.fill(Rect::new(x + px(11), y + px(23), px(10), px(4).max(1)), 0xe6e9f5);
            c.fill(Rect::new(x + px(14), y + px(20), px(4).max(1), px(10)), 0xe6e9f5);
            c.circle(x + px(32), y + px(22), px(3).max(1), GREEN);
            c.circle(x + px(38), y + px(27), px(3).max(1), RED);
            c.circle(x + px(32), y + px(32), px(3).max(1), YELLOW);
        }
        Icon::Lock => {
            ring_arc(c, x + s / 2, y + px(20), px(9), lw, TEXT_DIM);
            c.round_rect(Rect::new(x + px(10), y + px(20), s - px(20), px(20)), px(5).max(1), YELLOW);
            c.circle(x + s / 2, y + px(29), px(3).max(1), 0x3a2e14);
            c.fill(Rect::new(x + s / 2 - 1.max(px(1)) / 2, y + px(29), 1.max(px(2)), px(6)), 0x3a2e14);
        }
        Icon::Network => {
            // Üç bilgisayarı bağlayan ağ: üstte bir düğüm, altta iki
            let node = |c: &mut Canvas, cx: i32, cy: i32| {
                c.round_rect(Rect::new(x + px(cx - 7), y + px(cy - 5), px(14).max(3), px(10).max(2)), px(3).max(1), 0x2e4170);
                c.round_rect(Rect::new(x + px(cx - 5), y + px(cy - 3), px(10).max(2), px(6).max(1)), px(2).max(1), CYAN);
            };
            c.line_q(qx + q(24), qy + q(16), qx + q(24), qy + q(26), lw, TEXT_DIM);
            c.line_q(qx + q(12), qy + q(26), qx + q(36), qy + q(26), lw, TEXT_DIM);
            c.line_q(qx + q(12), qy + q(26), qx + q(12), qy + q(33), lw, TEXT_DIM);
            c.line_q(qx + q(36), qy + q(26), qx + q(36), qy + q(33), lw, TEXT_DIM);
            node(c, 24, 11);
            node(c, 12, 37);
            node(c, 36, 37);
        }
        Icon::Keyboard => {
            c.round_rect(Rect::new(x + px(3), y + px(13), s - px(6), px(22)), px(5).max(1), 0x3b4261);
            for row in 0..2 {
                for col in 0..6 {
                    c.fill(Rect::new(x + px(8 + col * 6), y + px(17 + row * 6), px(4).max(1), px(4).max(1)), TEXT);
                }
            }
            c.fill(Rect::new(x + px(14), y + px(29), px(20), px(3).max(1)), TEXT);
        }
        Icon::Doom => {
            // Boynuzlu bir iblis kafası
            let (dark, skin) = (0x7a1f1a, 0xc23a2b);
            for side in [-1, 1] {
                let at = |v: i32| qx + q(24) + side * q(v);
                c.line_q(at(11), qy + q(15), at(17), qy + q(10), lw * 2, 0xe8dcc0);
                c.line_q(at(17), qy + q(10), at(17), qy + q(4), lw * 3 / 2, 0xe8dcc0);
            }
            c.round_rect(Rect::new(x + px(7), y + px(11), s - px(14), px(27)), px(12).max(2), skin);
            c.round_rect(Rect::new(x + px(12), y + px(27), s - px(24), px(18)), px(7).max(2), skin);
            // Çatık kaşların altında parlayan gözler
            for side in [-1, 1] {
                let cx = x + s / 2 + side * px(8);
                c.circle(cx, y + px(24), px(4).max(1), 0xffd34d);
                c.circle(cx - side * px(1), y + px(25), px(1).max(1), 0x1a0806);
                let at = |v: i32| qx + q(24) + side * q(v);
                c.line_q(at(3), qy + q(23), at(14), qy + q(18), lw * 3 / 2, dark);
            }
            // Dişli ağız
            c.round_rect(Rect::new(x + px(15), y + px(33), s - px(30), px(8).max(2)), px(3).max(1), 0x1a0806);
            for t in 0..4 {
                c.fill(Rect::new(x + px(17 + t * 4), y + px(33), px(2).max(1), px(4).max(1)), 0xf4ecd8);
            }
        }
        Icon::Pdf => {
            // Köşesi kıvrık kâğıt, altında kırmızı şerit
            let (page, fold) = (Rect::new(x + px(9), y + px(4), px(30), px(40)), px(10));
            c.round_rect(page, px(3).max(1), 0xe9ebf0);
            for i in 0..fold {
                c.fill(Rect::new(page.right() - fold + i, page.y + i, fold - i, 1), 0x9aa0ad);
            }
            for i in 0..3 {
                c.fill(Rect::new(page.x + px(5), page.y + px(8 + i * 5), px(if i == 0 { 11 } else { 20 }), px(2).max(1)), 0xa9afbd);
            }
            let band = Rect::new(x + px(5), y + px(26), px(38), px(13));
            c.round_rect(band, px(3).max(1), 0xd13a3f);
            if s >= 40 {
                c.text_center(band, "PDF", WHITE, Font::Small);
            } else {
                c.fill(Rect::new(band.x + px(6), band.y + band.h / 2 - px(1), band.w - px(12), px(3).max(1)), WHITE);
            }
        }
        Icon::Globe => {
            let (cx, cy, rr) = (x + s / 2, y + s / 2, px(18));
            c.circle(cx, cy, rr, 0x2e6fb0);
            c.circle(cx, cy, rr - 1.max(px(2)), 0x3d8fd9);
            // Boylam ve enlem çizgileri
            c.fill(Rect::new(cx - rr + px(2), cy - 1.max(px(1)) / 2, 2 * rr - px(4), 1.max(px(2))), 0xbfe3ff);
            c.fill(Rect::new(cx - 1.max(px(1)) / 2, cy - rr + px(2), 1.max(px(2)), 2 * rr - px(4)), 0xbfe3ff);
            let n = 16;
            for i in 0..n {
                let a0 = core::f32::consts::PI * (-0.5 + i as f32 / n as f32);
                let a1 = core::f32::consts::PI * (-0.5 + (i + 1) as f32 / n as f32);
                for sx in [-1.0f32, 1.0] {
                    let ex = rr as f32 * 0.5 * sx;
                    c.line_q(
                        ((cx as f32 + libm::cosf(a0) * ex) * 4.0) as i32,
                        ((cy as f32 + libm::sinf(a0) * rr as f32 * 0.92) * 4.0) as i32,
                        ((cx as f32 + libm::cosf(a1) * ex) * 4.0) as i32,
                        ((cy as f32 + libm::sinf(a1) * rr as f32 * 0.92) * 4.0) as i32,
                        (lw / 2).max(3),
                        0xbfe3ff,
                    );
                }
            }
            c.fill(Rect::new(cx - rr + px(4), cy - px(9), 2 * rr - px(8), 1.max(px(1))), 0x9fd0f5);
            c.fill(Rect::new(cx - rr + px(4), cy + px(9), 2 * rr - px(8), 1.max(px(1))), 0x9fd0f5);
        }
    }
}

/// Üst yarım halka (kilit sapı)
fn ring_arc(c: &mut Canvas, cx: i32, cy: i32, r: i32, w4: i32, color: u32) {
    let n = 12;
    for i in 0..n {
        let a0 = core::f32::consts::PI * (1.0 + i as f32 / n as f32);
        let a1 = core::f32::consts::PI * (1.0 + (i + 1) as f32 / n as f32);
        c.line_q(
            ((cx as f32 + libm::cosf(a0) * r as f32) * 4.0) as i32,
            ((cy as f32 + libm::sinf(a0) * r as f32) * 4.0) as i32,
            ((cx as f32 + libm::cosf(a1) * r as f32) * 4.0) as i32,
            ((cy as f32 + libm::sinf(a1) * r as f32) * 4.0) as i32,
            w4,
            color,
        );
    }
}

/// Üstte boşluk bırakan halka (güç ve yenileme ikonları için).
fn ring(c: &mut Canvas, cx: i32, cy: i32, r: i32, w4: i32, color: u32, gap_right: bool) {
    // Halkayı kısa doğru parçalarıyla çiz (tamsayı açı tablosu).
    const PTS: [(i32, i32); 16] = [
        (1000, 0),
        (924, 383),
        (707, 707),
        (383, 924),
        (0, 1000),
        (-383, 924),
        (-707, 707),
        (-924, 383),
        (-1000, 0),
        (-924, -383),
        (-707, -707),
        (-383, -924),
        (0, -1000),
        (383, -924),
        (707, -707),
        (924, -383),
    ];
    for i in 0..16 {
        let j = (i + 1) % 16;
        // Boşluk: güç simgesinde üst (12-13 ve 11-12), yenilemede sağ üst
        let skip = if gap_right { i == 14 || i == 15 } else { i == 11 || i == 12 };
        if skip {
            continue;
        }
        let (a, b) = (PTS[i], PTS[j]);
        c.line_q(
            cx * 4 + a.0 * r * 4 / 1000,
            cy * 4 + a.1 * r * 4 / 1000,
            cx * 4 + b.0 * r * 4 / 1000,
            cy * 4 + b.1 * r * 4 / 1000,
            w4,
            color,
        );
    }
}

/// Larp logosu: yuvarlak bloklardan "L" harfi.
pub fn logo(c: &mut Canvas, x: i32, y: i32, cell: i32) {
    let blocks = [(0, 0), (0, 1), (0, 2), (0, 3), (1, 3), (2, 3)];
    for (bx, by) in blocks.iter() {
        c.round_rect(Rect::new(x + bx * cell, y + by * cell, cell - cell / 8, cell - cell / 8), cell / 4, ACCENT);
    }
}

/// Yazının arkasına hafif gölge vererek çizer (masaüstü etiketleri için).
pub fn label(c: &mut Canvas, r: Rect, s: &str, color: u32) {
    let font = Font::Regular;
    c.text_center(r.offset(1, 1), s, 0x000000, font);
    c.text_center(r, s, color, font);
}
