//! Saat ve Takvim: analog / sayısal saat ve ay takvimi (←/→ ay, Home bugün).

use alloc::string::String;

use larp::time::DateTime;

use super::{App, Ctx, KeyEv, MouseEv, MouseKind, button, key};
use crate::gfx::{Canvas, Font, Rect};
use crate::icons::Icon;
use crate::theme::*;

const MONTHS: [&str; 12] = ["Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim", "Kasım", "Aralık"];
const DAYS: [&str; 7] = ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"];
const WEEKDAYS: [&str; 7] = ["Pazartesi", "Salı", "Çarşamba", "Perşembe", "Cuma", "Cumartesi", "Pazar"];

pub fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Haftanın günü (0 = Pazartesi), Sakamoto yöntemi
pub fn weekday(y: u32, m: u32, d: u32) -> u32 {
    const T: [u32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    let sun0 = (y + y / 4 - y / 100 + y / 400 + T[m as usize - 1] + d) % 7;
    (sun0 + 6) % 7
}

pub struct Clock {
    now: DateTime,
    year: u32,
    month: u32,
    w: i32,
    h: i32,
    dirty: bool,
    pressed: Option<usize>,
}

impl Clock {
    pub fn new() -> Clock {
        let now = DateTime::now();
        Clock { year: now.year, month: now.month as u32, now, w: 0, h: 0, dirty: true, pressed: None }
    }

    fn shift(&mut self, d: i32) {
        let m = self.year as i32 * 12 + self.month as i32 - 1 + d;
        self.year = (m / 12) as u32;
        self.month = (m % 12) as u32 + 1;
        self.dirty = true;
    }

    fn cal_rect(&self) -> Rect {
        let x = (self.w / 2).max(250);
        Rect::new(x, 20, self.w - x - 20, self.h - 40)
    }

    fn nav_buttons(&self) -> [Rect; 3] {
        let r = self.cal_rect();
        [Rect::new(r.right() - 108, r.y, 32, 28), Rect::new(r.right() - 72, r.y, 40, 28), Rect::new(r.right() - 28, r.y, 28, 28)]
    }
}

impl App for Clock {
    fn title(&self) -> String {
        String::from("Saat ve Takvim")
    }

    fn icon(&self) -> Icon {
        Icon::Clock
    }

    fn initial_size(&self) -> (i32, i32) {
        (640, 340)
    }

    fn min_size(&self) -> (i32, i32) {
        (560, 300)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.dirty = true;
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.now = DateTime::now();
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        c.fill(c.bounds(), WIN_BG);
        // Analog saat
        let left_w = self.cal_rect().x - 20;
        let rad = ((left_w - 40).min(self.h - 120) / 2).max(40);
        let (cx, cy) = (20 + left_w / 2, 24 + rad);
        c.circle(cx, cy, rad, SURFACE);
        c.circle(cx, cy, rad - 2, WIN_BG);
        let n = &self.now;
        let point = |frac: f64, len: f64| -> (i32, i32) {
            let a = frac * 2.0 * core::f64::consts::PI;
            (cx + (larp::math::sin(a) * len) as i32, cy - (larp::math::cos(a) * len) as i32)
        };
        for i in 0..60 {
            let (x0, y0) = point(i as f64 / 60.0, rad as f64 - if i % 5 == 0 { 12.0 } else { 6.0 });
            let (x1, y1) = point(i as f64 / 60.0, rad as f64 - 3.0);
            c.line(x0, y0, x1, y1, 1, if i % 5 == 0 { TEXT_DIM } else { HAIRLINE });
        }
        let sec = n.second as f64;
        let min = n.minute as f64 + sec / 60.0;
        let hour = (n.hour % 12) as f64 + min / 60.0;
        let (hx, hy) = point(hour / 12.0, rad as f64 * 0.5);
        c.line(cx, cy, hx, hy, 4, TEXT);
        let (mx, my) = point(min / 60.0, rad as f64 * 0.75);
        c.line(cx, cy, mx, my, 2, TEXT);
        let (sx, sy) = point(sec / 60.0, rad as f64 * 0.85);
        c.line(cx, cy, sx, sy, 1, ACCENT);
        c.circle(cx, cy, 4, ACCENT);
        let digital = alloc::format!("{:02}:{:02}:{:02}", n.hour, n.minute, n.second);
        c.text_center(Rect::new(20, cy + rad + 14, left_w, 30), &digital, TEXT, Font::Large);
        let date = alloc::format!("{} {} {}, {}", n.day, MONTHS[n.month as usize - 1], n.year, WEEKDAYS[n.weekday as usize % 7]);
        c.text_center(Rect::new(20, cy + rad + 48, left_w, 20), &date, TEXT_DIM, Font::Regular);

        // Takvim
        let r = self.cal_rect();
        c.vline(r.x - 20, 16, self.h - 32, HAIRLINE);
        let title = alloc::format!("{} {}", MONTHS[self.month as usize - 1], self.year);
        c.text(r.x, r.y + 2, &title, TEXT, Font::Large);
        for (i, (b, l)) in self.nav_buttons().iter().zip(["‹", "•", "›"]).enumerate() {
            button(c, *b, l, if self.pressed == Some(i) { 2 } else { 0 }, false);
        }
        let gy = r.y + 48;
        let cw = r.w / 7;
        let ch = ((r.bottom() - gy - 24) / 6).clamp(20, 36);
        for (i, d) in DAYS.iter().enumerate() {
            c.text_center(Rect::new(r.x + i as i32 * cw, gy, cw, 20), d, if i >= 5 { MUTED } else { TEXT_DIM }, Font::Regular);
        }
        let first = weekday(self.year, self.month, 1) as i32;
        let days = days_in_month(self.year, self.month) as i32;
        for d in 1..=days {
            let idx = first + d - 1;
            let cell = Rect::new(r.x + (idx % 7) * cw, gy + 24 + (idx / 7) * ch, cw, ch);
            let today = self.year == n.year && self.month == n.month as u32 && d == n.day as i32;
            if today {
                c.round_rect(cell.inset(3), 8, ACCENT_STRONG);
            }
            let col = if today { WHITE } else if idx % 7 >= 5 { TEXT_DIM } else { TEXT };
            c.text_center(cell, &alloc::format!("{d}"), col, Font::Regular);
        }
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, _ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        match ev.code {
            key::LEFT | key::PAGE_UP => self.shift(-1),
            key::RIGHT | key::PAGE_DOWN => self.shift(1),
            key::UP => self.shift(-12),
            key::DOWN => self.shift(12),
            key::HOME => {
                self.year = self.now.year;
                self.month = self.now.month as u32;
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Down if ev.button == 1 => {
                if let Some(i) = self.nav_buttons().iter().position(|b| b.contains(ev.x, ev.y)) {
                    self.pressed = Some(i);
                    match i {
                        0 => self.shift(-1),
                        2 => self.shift(1),
                        _ => {
                            self.year = self.now.year;
                            self.month = self.now.month as u32;
                        }
                    }
                    self.dirty = true;
                }
            }
            MouseKind::Up => {
                if self.pressed.take().is_some() {
                    self.dirty = true;
                }
            }
            MouseKind::Wheel(d) => self.shift(-d.signum()),
            _ => {}
        }
    }
}
