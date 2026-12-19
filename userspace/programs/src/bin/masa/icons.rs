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
    Settings,
    Image,
    Clock,
    Music,
    Lock,
    Game,
    Logout,
    Reboot,
    Power,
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
        Icon::Game => {
            // Oyun kolu: gövde, yön haçı, iki düğme
            c.round_rect(Rect::new(x + px(5), y + px(14), s - px(10), px(22)), px(10).max(2), 0x3b4261);
            c.fill(Rect::new(x + px(12), y + px(23), px(10), px(3).max(1)), TEXT);
            c.fill(Rect::new(x + px(15), y + px(20), px(3).max(1), px(10)), TEXT);
            c.circle(x + px(32), y + px(22), px(3).max(1), GREEN);
            c.circle(x + px(37), y + px(28), px(3).max(1), RED);
        }
        Icon::Lock => {
            let col = TEXT_DIM;
            for (a, b) in [((17, 23), (17, 16)), ((17, 16), (20, 11)), ((20, 11), (28, 11)), ((28, 11), (31, 16)), ((31, 16), (31, 23))] {
                c.line_q(qx + q(a.0), qy + q(a.1), qx + q(b.0), qy + q(b.1), lw, col);
            }
            c.round_rect(Rect::new(x + px(12), y + px(22), px(24), px(18)), px(3).max(1), col);
        }
        Icon::Music => {
            // Nota: iki sap, bağ ve iki baş
            c.round_rect(r.inset(px(4)), px(8).max(2), 0x2b2f45);
            let col = ACCENT;
            c.fill(Rect::new(x + px(19), y + px(12), px(3).max(1), px(20)), col);
            c.fill(Rect::new(x + px(33), y + px(10), px(3).max(1), px(20)), col);
            c.line_q(qx + q(20), qy + q(13), qx + q(35), qy + q(10), lw * 3 / 2, col);
            c.circle(x + px(17), y + px(33), px(5).max(2), col);
            c.circle(x + px(31), y + px(31), px(5).max(2), col);
        }
        Icon::Clock => {
            c.circle(x + s / 2, y + s / 2, px(20), 0x3b4261);
            c.circle(x + s / 2, y + s / 2, px(17), 0xdfe3f0);
            let (cx, cy) = (qx + q(24), qy + q(24));
            c.line_q(cx, cy, qx + q(24), qy + q(13), lw, 0x2e3c64);
            c.line_q(cx, cy, qx + q(32), qy + q(28), lw, 0x2e3c64);
            c.circle(x + s / 2, y + s / 2, px(2).max(1), ACCENT);
        }
        Icon::Image => {
            // Çerçeve, tepe ve güneş
            c.round_rect(r.inset(px(4)), px(6).max(2), 0x3b4261);
            let inner = Rect::new(x + px(7), y + px(9), s - px(14), s - px(18));
            c.round_rect(inner, px(3).max(1), 0x1f2433);
            c.circle(x + px(31), y + px(18), px(4).max(1), YELLOW);
            for i in 0..px(14) {
                // Arka tepe (geniş) ve ön tepe (dar)
                let yy = inner.bottom() - 1 - i;
                let half = (px(14) - i) * 3 / 2;
                c.fill(Rect::new(x + px(18) - half, yy, 2 * half, 1).intersect(&inner), 0x4a6aa8);
                let half2 = px(14) - i;
                c.fill(Rect::new(x + px(30) - half2, yy, 2 * half2, 1).intersect(&inner), ACCENT);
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
        Icon::Settings => {
            let tile = 0x3a3d45;
            c.round_rect(r.inset(px(2)), px(8).max(2), tile);
            let (cx, cy) = (x + s / 2, y + s / 2);
            // Sekiz diş: merkezden dışa kalın çizgiler
            const DIRS: [(i32, i32); 8] =
                [(1000, 0), (707, 707), (0, 1000), (-707, 707), (-1000, 0), (-707, -707), (0, -1000), (707, -707)];
            let (r1, r2) = (s * 10 / 48, s * 16 / 48);
            for (dx, dy) in DIRS {
                c.line_q(
                    cx * 4 + dx * r1 * 4 / 1000,
                    cy * 4 + dy * r1 * 4 / 1000,
                    cx * 4 + dx * r2 * 4 / 1000,
                    cy * 4 + dy * r2 * 4 / 1000,
                    lw * 2,
                    TEXT,
                );
            }
            c.circle(cx, cy, s * 12 / 48, TEXT);
            c.circle(cx, cy, (s * 5 / 48).max(1), tile);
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

/// Larp logosu: yuvarlak bloklardan "L" harfi, tek düz renkte.
pub fn logo(c: &mut Canvas, x: i32, y: i32, cell: i32) {
    let blocks = [(0, 0), (0, 1), (0, 2), (0, 3), (1, 3), (2, 3)];
    for (bx, by) in blocks.iter() {
        let col = ACCENT;
        c.round_rect(Rect::new(x + bx * cell, y + by * cell, cell - cell / 8, cell - cell / 8), cell / 4, col);
    }
}

/// Yazının arkasına hafif gölge vererek çizer (masaüstü etiketleri için).
pub fn label(c: &mut Canvas, r: Rect, s: &str, color: u32) {
    let font = Font::Regular;
    c.text_center(r.offset(1, 1), s, 0x000000, font);
    c.text_center(r, s, color, font);
}
