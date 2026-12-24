//! Oyunlar: Larp'a özgü üç küçük oyun.
//!
//! - **Yıldız Avı**: süzülen bir gemiyle yıldız topla, göktaşlarından kaç.
//!   Eylemsizlikli uçuş, ard arda toplamada çarpan, kısa atılma.
//! - **Kuyruk**: ızgarada büyüyen kuyruk; altın meyve kısa süre kalır,
//!   ikinci bölümden sonra geçitler (portallar) ve engeller çıkar.
//! - **Bağla**: boru parçalarını döndürerek kaynaktan çıkan akımı her
//!   kareye ulaştır. Bulmacalar her seferinde rastgele üretilir.
//!
//! En yüksek puanlar `~/.config/oyunlar.conf` dosyasında saklanır.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::{Canvas, Font, Rect, Style, mix};
use gui::icons::Icon;
use gui::libm::{cosf, sinf, sqrtf};
use gui::theme::*;

const TAU: f32 = core::f32::consts::PI * 2.0;
const FRAME_MS: u64 = 16;

/// Kayan noktada pozitif kalan (kenardan sarma)
fn wrapf(v: f32, m: f32) -> f32 {
    let r = gui::libm::fmodf(v, m);
    if r < 0.0 { r + m } else { r }
}

struct Rng(u64);

impl Rng {
    fn new() -> Rng {
        Rng(larp::time::monotonic_ns() ^ 0x9E37_79B9_7F4A_7C15 | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u32) -> u32 {
        (self.next() % n.max(1) as u64) as u32
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }
}

fn conf_path() -> String {
    let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
    format!("{home}/.config/oyunlar.conf")
}

fn load_best() -> [u32; 3] {
    let mut b = [0u32; 3];
    if let Ok(t) = larp::fs::read_to_string(&conf_path()) {
        for l in t.lines() {
            if let Some((k, v)) = l.split_once('=') {
                let i = match k.trim() {
                    "yildiz" => 0,
                    "kuyruk" => 1,
                    "bagla" => 2,
                    _ => continue,
                };
                b[i] = v.trim().parse().unwrap_or(0);
            }
        }
    }
    b
}

fn save_best(b: &[u32; 3]) {
    let path = conf_path();
    if let Some((d, _)) = path.rsplit_once('/') {
        let _ = larp::fs::create_dir_all(d);
    }
    let s = format!("# Oyunlar: en iyi puanlar\nyildiz={}\nkuyruk={}\nbagla={}\n", b[0], b[1], b[2]);
    let _ = larp::fs::write(&path, s.as_bytes());
}

/// Ortalanmış yazı
fn center_text(c: &mut Canvas, r: Rect, y: i32, s: &str, col: u32, f: Font) {
    let w = f.width(s);
    c.text(r.x + (r.w - w) / 2, y, s, col, f);
}

/// Yarı saydam bilgi kutusu (duraklatma, oyun bitti)
fn overlay(c: &mut Canvas, r: Rect, title: &str, lines: &[&str]) {
    c.blend(r, 0x05060c, 150);
    let h = 70 + lines.len() as i32 * 26;
    let b = Rect::new(r.x + (r.w - 380) / 2, r.y + (r.h - h) / 2, 380, h);
    c.round_rect_alpha(b.offset(0, 6), 14, 0, 100);
    c.round_rect(b, 14, SURFACE);
    center_text(c, b, b.y + 18, title, WHITE, Font::LargeBold);
    for (i, l) in lines.iter().enumerate() {
        center_text(c, b, b.y + 58 + i as i32 * 26, l, TEXT_DIM, Font::Regular);
    }
}

// ═════════════════════════════════ Yıldız Avı ═════════════════════════════════

struct Rock {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    r: f32,
    spin: f32,
    ang: f32,
    shape: [f32; 9],
}

struct Star {
    x: f32,
    y: f32,
    phase: f32,
}

struct Spark {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life: f32,
    col: u32,
}

struct Hunt {
    w: f32,
    h: f32,
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    ang: f32,
    lives: u32,
    score: u32,
    combo: u32,
    combo_t: f32,
    invuln: f32,
    dash_cd: f32,
    stars: Vec<Star>,
    rocks: Vec<Rock>,
    sparks: Vec<Spark>,
    bg: Vec<(f32, f32, f32)>,
    keys: [bool; 4], // sol, sağ, ileri, fren
    over: bool,
    paused: bool,
    t: f32,
    rng: Rng,
}

impl Hunt {
    fn new(w: i32, h: i32) -> Hunt {
        let mut rng = Rng::new();
        let bg = (0..90).map(|_| (rng.unit(), rng.unit(), rng.range(0.2, 1.0))).collect();
        let mut g = Hunt {
            w: w as f32,
            h: h as f32,
            x: w as f32 / 2.0,
            y: h as f32 / 2.0,
            vx: 0.0,
            vy: 0.0,
            ang: -TAU / 4.0,
            lives: 3,
            score: 0,
            combo: 0,
            combo_t: 0.0,
            invuln: 2.0,
            dash_cd: 0.0,
            stars: Vec::new(),
            rocks: Vec::new(),
            sparks: Vec::new(),
            bg,
            keys: [false; 4],
            over: false,
            paused: false,
            t: 0.0,
            rng,
        };
        for _ in 0..3 {
            g.spawn_star();
        }
        for _ in 0..3 {
            g.spawn_rock();
        }
        g
    }

    fn level(&self) -> u32 {
        1 + self.score / 150
    }

    fn spawn_star(&mut self) {
        loop {
            let x = self.rng.range(30.0, self.w - 30.0);
            let y = self.rng.range(30.0, self.h - 30.0);
            if (x - self.x).abs() + (y - self.y).abs() > 120.0 {
                let phase = self.rng.unit() * TAU;
                self.stars.push(Star { x, y, phase });
                return;
            }
        }
    }

    fn spawn_rock(&mut self) {
        // Kenardan gir, gemiden uzak
        let side = self.rng.below(4);
        let (x, y) = match side {
            0 => (self.rng.range(0.0, self.w), -40.0),
            1 => (self.w + 40.0, self.rng.range(0.0, self.h)),
            2 => (self.rng.range(0.0, self.w), self.h + 40.0),
            _ => (-40.0, self.rng.range(0.0, self.h)),
        };
        let speed = self.rng.range(40.0, 70.0) + self.level() as f32 * 12.0;
        let a = (self.y - y).atan2_approx(self.x - x) + self.rng.range(-0.7, 0.7);
        let r = self.rng.range(16.0, 34.0);
        let mut shape = [0.0; 9];
        for s in shape.iter_mut() {
            *s = self.rng.range(0.75, 1.15);
        }
        let spin = self.rng.range(-1.5, 1.5);
        self.rocks.push(Rock { x, y, vx: cosf(a) * speed, vy: sinf(a) * speed, r, spin, ang: 0.0, shape });
    }

    fn burst(&mut self, x: f32, y: f32, n: usize, col: u32, speed: f32) {
        for _ in 0..n {
            let a = self.rng.unit() * TAU;
            let s = self.rng.range(speed * 0.3, speed);
            self.sparks.push(Spark { x, y, vx: cosf(a) * s, vy: sinf(a) * s, life: self.rng.range(0.4, 0.9), col });
        }
    }

    fn update(&mut self, dt: f32) -> Option<u32> {
        if self.over || self.paused {
            return None;
        }
        self.t += dt;
        let [left, right, thrust, brake] = self.keys;
        if left {
            self.ang -= 3.6 * dt;
        }
        if right {
            self.ang += 3.6 * dt;
        }
        if thrust {
            self.vx += cosf(self.ang) * 260.0 * dt;
            self.vy += sinf(self.ang) * 260.0 * dt;
            if self.rng.below(2) == 0 {
                let bx = self.x - cosf(self.ang) * 14.0;
                let by = self.y - sinf(self.ang) * 14.0;
                let a = self.ang + core::f32::consts::PI + self.rng.range(-0.4, 0.4);
                self.sparks.push(Spark { x: bx, y: by, vx: cosf(a) * 120.0, vy: sinf(a) * 120.0, life: 0.35, col: ORANGE });
            }
        }
        let drag = if brake { 2.8 } else { 0.35 };
        self.vx -= self.vx * drag * dt;
        self.vy -= self.vy * drag * dt;
        let sp = sqrtf(self.vx * self.vx + self.vy * self.vy);
        let max = 330.0;
        if sp > max {
            self.vx *= max / sp;
            self.vy *= max / sp;
        }
        self.x = wrapf(self.x + self.vx * dt, self.w);
        self.y = wrapf(self.y + self.vy * dt, self.h);
        self.invuln = (self.invuln - dt).max(0.0);
        self.dash_cd = (self.dash_cd - dt).max(0.0);
        self.combo_t -= dt;
        if self.combo_t <= 0.0 {
            self.combo = 0;
        }
        // Yıldızlar
        let mut got = Vec::new();
        for (i, s) in self.stars.iter().enumerate() {
            let (dx, dy) = (s.x - self.x, s.y - self.y);
            if dx * dx + dy * dy < 24.0 * 24.0 {
                got.push(i);
            }
        }
        for &i in got.iter().rev() {
            let s = self.stars.remove(i);
            self.combo = (self.combo + 1).min(5);
            self.combo_t = 2.2;
            self.score += 10 * self.combo;
            self.burst(s.x, s.y, 16, YELLOW, 160.0);
            self.spawn_star();
        }
        // Göktaşları
        let want = 3 + self.level() as usize;
        while self.rocks.len() < want {
            self.spawn_rock();
        }
        let (w, h) = (self.w, self.h);
        for r in self.rocks.iter_mut() {
            r.x += r.vx * dt;
            r.y += r.vy * dt;
            r.ang += r.spin * dt;
        }
        self.rocks.retain(|r| r.x > -80.0 && r.y > -80.0 && r.x < w + 80.0 && r.y < h + 80.0);
        if self.invuln <= 0.0
            && let Some(i) = self.rocks.iter().position(|r| {
                let (dx, dy) = (r.x - self.x, r.y - self.y);
                dx * dx + dy * dy < (r.r * 0.85 + 9.0) * (r.r * 0.85 + 9.0)
            })
        {
            let r = self.rocks.remove(i);
            self.burst(self.x, self.y, 30, RED, 220.0);
            self.burst(r.x, r.y, 20, 0x8a8fa8, 140.0);
            self.lives -= 1;
            self.invuln = 2.0;
            self.combo = 0;
            if self.lives == 0 {
                self.over = true;
                return Some(self.score);
            }
        }
        for s in self.sparks.iter_mut() {
            s.x += s.vx * dt;
            s.y += s.vy * dt;
            s.vx *= 1.0 - 2.0 * dt;
            s.vy *= 1.0 - 2.0 * dt;
            s.life -= dt;
        }
        self.sparks.retain(|s| s.life > 0.0);
        None
    }

    fn dash(&mut self) {
        if self.dash_cd <= 0.0 && !self.over && !self.paused {
            self.vx += cosf(self.ang) * 420.0;
            self.vy += sinf(self.ang) * 420.0;
            self.dash_cd = 1.5;
            self.invuln = self.invuln.max(0.35);
            self.burst(self.x, self.y, 12, CYAN, 120.0);
        }
    }

    fn paint(&self, c: &mut Canvas, r: Rect, best: u32) {
        c.fill(r, 0x07081a);
        // Arka plan yıldızları (hıza göre hafif kayma)
        for &(fx, fy, z) in &self.bg {
            let x = r.x + wrapf(fx * self.w - self.x * z * 0.05, self.w) as i32;
            let y = r.y + wrapf(fy * self.h - self.y * z * 0.05, self.h) as i32;
            let b = (z * 200.0) as u32;
            c.blend_px(x, y, WHITE, b);
        }
        // Yıldızlar
        for s in &self.stars {
            let p = 0.5 + 0.5 * sinf(self.t * 4.0 + s.phase);
            let (x, y) = (r.x + s.x as i32, r.y + s.y as i32);
            c.circle(x, y, 14 + (p * 4.0) as i32, mix(0x07081a, YELLOW, 40));
            for k in 0..5 {
                let a = self.t * 1.2 + k as f32 * TAU / 5.0;
                let (ex, ey) = (x as f32 + cosf(a) * 11.0, y as f32 + sinf(a) * 11.0);
                c.line_q(x * 4, y * 4, (ex * 4.0) as i32, (ey * 4.0) as i32, 10, YELLOW);
            }
            c.circle(x, y, 5, 0xfff3c4);
        }
        // Göktaşları
        for k in &self.rocks {
            let pts: Vec<(f32, f32)> = (0..9)
                .map(|i| {
                    let a = k.ang + i as f32 * TAU / 9.0;
                    (r.x as f32 + k.x + cosf(a) * k.r * k.shape[i], r.y as f32 + k.y + sinf(a) * k.r * k.shape[i])
                })
                .collect();
            c.circle(r.x + k.x as i32, r.y + k.y as i32, (k.r * 0.8) as i32, 0x3a3f58);
            for i in 0..9 {
                let (a, b) = (pts[i], pts[(i + 1) % 9]);
                c.line_q((a.0 * 4.0) as i32, (a.1 * 4.0) as i32, (b.0 * 4.0) as i32, (b.1 * 4.0) as i32, 10, 0x8a8fa8);
            }
        }
        for s in &self.sparks {
            let a = (s.life * 300.0).min(255.0) as u32;
            let (x, y) = (r.x + s.x as i32, r.y + s.y as i32);
            c.blend(Rect::new(x - 1, y - 1, 3, 3), s.col, a);
        }
        // Gemi
        let blink = self.invuln > 0.0 && ((self.invuln * 10.0) as i32) % 2 == 0;
        if !self.over && !blink {
            let (cx, cy) = (r.x as f32 + self.x, r.y as f32 + self.y);
            let p = |a: f32, d: f32| ((cx + cosf(self.ang + a) * d) * 4.0, (cy + sinf(self.ang + a) * d) * 4.0);
            let nose = p(0.0, 16.0);
            let lw = p(2.5, 12.0);
            let rw = p(-2.5, 12.0);
            let tail = p(core::f32::consts::PI, 5.0);
            for (a, b) in [(nose, lw), (lw, tail), (tail, rw), (rw, nose)] {
                c.line_q(a.0 as i32, a.1 as i32, b.0 as i32, b.1 as i32, 12, CYAN);
            }
            c.circle(cx as i32, cy as i32, 3, WHITE);
        }
        // Gösterge
        let hud = format!("Puan {}   Bölüm {}", self.score, self.level());
        c.text(r.x + 16, r.y + 12, &hud, WHITE, Font::Bold);
        for i in 0..self.lives {
            let x = r.right() - 24 - i as i32 * 22;
            c.circle(x, r.y + 22, 7, RED);
        }
        if self.combo > 1 {
            let s = format!("×{}", self.combo);
            c.text(r.x + 16, r.y + 36, &s, YELLOW, Font::LargeBold);
        }
        let cd = if self.dash_cd > 0.0 { "Atılma dolduruluyor…" } else { "Boşluk: atılma hazır" };
        c.text(r.x + 16, r.bottom() - 26, cd, if self.dash_cd > 0.0 { MUTED } else { CYAN }, Font::Small);
        if self.paused {
            overlay(c, r, "Duraklatıldı", &["P: devam et", "Esc: oyun menüsü"]);
        } else if self.over {
            let s = format!("Puan: {}   En iyi: {}", self.score, best.max(self.score));
            overlay(c, r, "Oyun bitti", &[&s, "Enter: yeniden oyna", "Esc: oyun menüsü"]);
        }
    }

    fn key(&mut self, ev: &KeyEv) {
        let k = match ev.code {
            key::LEFT => Some(0),
            key::RIGHT => Some(1),
            key::UP => Some(2),
            key::DOWN => Some(3),
            _ => match ev.ch {
                Some('a') | Some('A') => Some(0),
                Some('d') | Some('D') => Some(1),
                Some('w') | Some('W') => Some(2),
                Some('s') | Some('S') => Some(3),
                _ => None,
            },
        };
        if let Some(k) = k {
            self.keys[k] = ev.pressed;
        }
        if ev.pressed {
            match ev.ch {
                Some(' ') => self.dash(),
                Some('p') | Some('P') if !self.over => self.paused = !self.paused,
                _ => {}
            }
        }
    }
}

trait Atan2 {
    fn atan2_approx(self, x: f32) -> f32;
}

impl Atan2 for f32 {
    fn atan2_approx(self, x: f32) -> f32 {
        gui::libm::atan2f(self, x)
    }
}

// ═════════════════════════════════ Kuyruk ═════════════════════════════════

const KW: i32 = 28;
const KH: i32 = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Food {
    Normal,
    Gold,
}

struct Snake {
    body: Vec<(i32, i32)>,
    dir: (i32, i32),
    queued: Vec<(i32, i32)>,
    food: (i32, i32),
    gold: Option<((i32, i32), f32)>,
    walls: Vec<(i32, i32)>,
    portals: Option<((i32, i32), (i32, i32))>,
    score: u32,
    eaten: u32,
    level: u32,
    step_t: f32,
    grow: u32,
    over: bool,
    paused: bool,
    started: bool,
    t: f32,
    rng: Rng,
}

impl Snake {
    fn new() -> Snake {
        let mut s = Snake {
            body: alloc::vec![(6, KH / 2), (5, KH / 2), (4, KH / 2)],
            dir: (1, 0),
            queued: Vec::new(),
            food: (0, 0),
            gold: None,
            walls: Vec::new(),
            portals: None,
            score: 0,
            eaten: 0,
            level: 1,
            step_t: 0.0,
            grow: 0,
            over: false,
            paused: false,
            started: false,
            t: 0.0,
            rng: Rng::new(),
        };
        s.food = s.free_cell();
        s
    }

    fn occupied(&self, p: (i32, i32)) -> bool {
        self.body.contains(&p)
            || self.walls.contains(&p)
            || self.portals.is_some_and(|(a, b)| a == p || b == p)
            || self.food == p
            || self.gold.is_some_and(|(g, _)| g == p)
    }

    fn free_cell(&mut self) -> (i32, i32) {
        for _ in 0..1000 {
            let p = (self.rng.below(KW as u32) as i32, self.rng.below(KH as u32) as i32);
            if !self.occupied(p) {
                return p;
            }
        }
        (0, 0)
    }

    fn interval(&self) -> f32 {
        (0.14 - self.level as f32 * 0.012).max(0.06)
    }

    fn level_up(&mut self) {
        self.level += 1;
        // Engeller: bölüme göre simetrik parçalar
        let head = self.body[0];
        let mut add = Vec::new();
        let n = self.level.min(6) as i32;
        for k in 0..n {
            let x = 4 + (k * 5) % (KW - 8);
            let y = 3 + (k * 7) % (KH - 6);
            for d in 0..3 {
                add.push((x + d, y));
                add.push((KW - 1 - x - d, KH - 1 - y));
            }
        }
        for p in add {
            if !self.walls.contains(&p) && !self.body.contains(&p) && p != self.food && (p.0 - head.0).abs() + (p.1 - head.1).abs() > 4 {
                self.walls.push(p);
            }
        }
        if self.level >= 2 && self.portals.is_none() {
            let a = self.free_cell();
            self.portals = Some((a, (0, 0)));
            let b = self.free_cell();
            self.portals = Some((a, b));
        }
    }

    fn update(&mut self, dt: f32) -> Option<u32> {
        if self.over || self.paused || !self.started {
            return None;
        }
        self.t += dt;
        if let Some((_, t)) = &mut self.gold {
            *t -= dt;
            if *t <= 0.0 {
                self.gold = None;
            }
        }
        self.step_t += dt;
        while self.step_t >= self.interval() {
            self.step_t -= self.interval();
            if let Some(d) = (!self.queued.is_empty()).then(|| self.queued.remove(0)) {
                if d.0 != -self.dir.0 || d.1 != -self.dir.1 {
                    self.dir = d;
                }
            }
            let h = self.body[0];
            let mut n = ((h.0 + self.dir.0).rem_euclid(KW), (h.1 + self.dir.1).rem_euclid(KH));
            if let Some((a, b)) = self.portals {
                if n == a {
                    n = ((b.0 + self.dir.0).rem_euclid(KW), (b.1 + self.dir.1).rem_euclid(KH));
                } else if n == b {
                    n = ((a.0 + self.dir.0).rem_euclid(KW), (a.1 + self.dir.1).rem_euclid(KH));
                }
            }
            let tail_moves = self.grow == 0;
            let hits_body = self.body[..self.body.len() - tail_moves as usize].contains(&n);
            if hits_body || self.walls.contains(&n) {
                self.over = true;
                return Some(self.score);
            }
            self.body.insert(0, n);
            if self.grow > 0 {
                self.grow -= 1;
            } else {
                self.body.pop();
            }
            let mut ate = None;
            if n == self.food {
                ate = Some(Food::Normal);
                self.food = self.free_cell();
            } else if self.gold.is_some_and(|(g, _)| g == n) {
                ate = Some(Food::Gold);
                self.gold = None;
            }
            match ate {
                Some(Food::Normal) => {
                    self.score += 10 * self.level;
                    self.grow += 1;
                    self.eaten += 1;
                    if self.eaten % 5 == 0 && self.gold.is_none() {
                        let g = self.free_cell();
                        self.gold = Some((g, 6.0));
                    }
                    if self.eaten % 8 == 0 {
                        self.level_up();
                    }
                }
                Some(Food::Gold) => {
                    self.score += 50 * self.level;
                    self.grow += 3;
                }
                None => {}
            }
        }
        None
    }

    fn paint(&self, c: &mut Canvas, r: Rect, best: u32) {
        c.fill(r, 0x10131f);
        let cell = ((r.w - 20) / KW).min((r.h - 60) / KH).max(6);
        let gw = cell * KW;
        let gh = cell * KH;
        let ox = r.x + (r.w - gw) / 2;
        let oy = r.y + 44 + (r.h - 44 - gh) / 2;
        c.round_rect(Rect::new(ox - 6, oy - 6, gw + 12, gh + 12), 10, 0x171b2c);
        for y in 0..KH {
            for x in 0..KW {
                if (x + y) % 2 == 0 {
                    c.fill(Rect::new(ox + x * cell, oy + y * cell, cell, cell), 0x1a1e31);
                }
            }
        }
        let cr = |p: (i32, i32)| Rect::new(ox + p.0 * cell, oy + p.1 * cell, cell, cell);
        for &w in &self.walls {
            c.round_rect(cr(w).inset(1), 3, 0x414868);
        }
        if let Some((a, b)) = self.portals {
            for (p, col) in [(a, ACCENT_2), (b, CYAN)] {
                let q = cr(p);
                let pulse = (sinf(self.t * 6.0) * 2.0) as i32;
                c.circle(q.x + cell / 2, q.y + cell / 2, cell / 2 + pulse, col);
                c.circle(q.x + cell / 2, q.y + cell / 2, cell / 4, 0x10131f);
            }
        }
        let f = cr(self.food);
        c.circle(f.x + cell / 2, f.y + cell / 2, cell / 2 - 2, RED);
        c.circle(f.x + cell / 2 - cell / 6, f.y + cell / 2 - cell / 6, (cell / 8).max(1), 0xffb3c0);
        if let Some((g, t)) = self.gold {
            if t > 1.5 || ((t * 8.0) as i32) % 2 == 0 {
                let q = cr(g);
                c.circle(q.x + cell / 2, q.y + cell / 2, cell / 2 - 1, YELLOW);
                c.circle(q.x + cell / 2, q.y + cell / 2, cell / 4, 0xfff3c4);
            }
        }
        let n = self.body.len();
        for (i, &p) in self.body.iter().enumerate().rev() {
            let col = mix(GREEN, 0x2f7a52, (i * 200 / n.max(1)) as u32);
            let q = cr(p).inset(if i == 0 { 0 } else { 1 });
            c.round_rect(q, cell / 3, col);
            if i == 0 {
                // Gözler
                let (ex, ey) = (self.dir.1, self.dir.0);
                let (cx, cy) = (q.x + cell / 2 + self.dir.0 * cell / 6, q.y + cell / 2 + self.dir.1 * cell / 6);
                for s in [-1, 1] {
                    c.circle(cx + ex * s * cell / 5, cy + ey * s * cell / 5, (cell / 7).max(1), 0x10131f);
                }
            }
        }
        let hud = format!("Puan {}   Uzunluk {}   Bölüm {}", self.score, n, self.level);
        c.text(r.x + 16, r.y + 12, &hud, WHITE, Font::Bold);
        let bs = format!("En iyi {}", best.max(self.score));
        c.text(r.right() - 16 - Font::Regular.width(&bs), r.y + 12, &bs, MUTED, Font::Regular);
        if !self.started {
            overlay(c, r, "Kuyruk", &["Ok tuşlarıyla yön ver", "Altın meyve kısa süre kalır: +3 boy", "Geçitlerden girip öbüründen çık", "Başlamak için bir yön tuşuna bas"]);
        } else if self.paused {
            overlay(c, r, "Duraklatıldı", &["P: devam et", "Esc: oyun menüsü"]);
        } else if self.over {
            let s = format!("Puan: {}   En iyi: {}", self.score, best.max(self.score));
            overlay(c, r, "Oyun bitti", &[&s, "Enter: yeniden oyna", "Esc: oyun menüsü"]);
        }
    }

    fn key(&mut self, ev: &KeyEv) {
        if !ev.pressed {
            return;
        }
        let d = match ev.code {
            key::LEFT => Some((-1, 0)),
            key::RIGHT => Some((1, 0)),
            key::UP => Some((0, -1)),
            key::DOWN => Some((0, 1)),
            _ => match ev.ch {
                Some('a') | Some('A') => Some((-1, 0)),
                Some('d') | Some('D') => Some((1, 0)),
                Some('w') | Some('W') => Some((0, -1)),
                Some('s') | Some('S') => Some((0, 1)),
                _ => None,
            },
        };
        if let Some(d) = d {
            if !self.started {
                self.started = true;
                if d != (-1, 0) {
                    self.dir = d;
                }
                return;
            }
            let last = self.queued.last().copied().unwrap_or(self.dir);
            if d != last && (d.0 != -last.0 || d.1 != -last.1) && self.queued.len() < 3 {
                self.queued.push(d);
            }
        }
        if matches!(ev.ch, Some('p') | Some('P')) && self.started && !self.over {
            self.paused = !self.paused;
        }
    }
}

// ═════════════════════════════════ Bağla ═════════════════════════════════

/// Kenar bitleri: 1 yukarı, 2 sağ, 4 aşağı, 8 sol
const DIRS: [(i32, i32, u8, u8); 4] = [(0, -1, 1, 4), (1, 0, 2, 8), (0, 1, 4, 1), (-1, 0, 8, 2)];

fn rot_cw(m: u8) -> u8 {
    ((m << 1) | (m >> 3)) & 15
}

struct Pipes {
    n: i32,
    cells: Vec<u8>,
    source: (i32, i32),
    powered: Vec<bool>,
    cursor: (i32, i32),
    moves: u32,
    t: f32,
    won: bool,
    /// Bölüm (zorluk)
    stage: u32,
    total_score: u32,
    board: Rect,
    anim: Vec<f32>,
}

impl Pipes {
    fn new(stage: u32, total_score: u32) -> Pipes {
        let n = (4 + stage as i32).min(10);
        let mut rng = Rng::new();
        // Kaynaktan rastgele kapsayan ağaç (yinelemeli geri izleme)
        let mut cells = alloc::vec![0u8; (n * n) as usize];
        let mut seen = alloc::vec![false; (n * n) as usize];
        let src = (n / 2, n / 2);
        let mut stack = alloc::vec![src];
        seen[(src.1 * n + src.0) as usize] = true;
        while let Some(&(x, y)) = stack.last() {
            let mut opts = Vec::new();
            for (k, &(dx, dy, _, _)) in DIRS.iter().enumerate() {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && nx < n && ny < n && !seen[(ny * n + nx) as usize] {
                    // Kaynak çok dallanmasın, dallar dengeli olsun
                    let deg = cells[(y * n + x) as usize].count_ones();
                    if deg < 3 || rng.below(4) == 0 {
                        opts.push(k);
                    }
                }
            }
            if opts.is_empty() {
                stack.pop();
                continue;
            }
            let k = opts[rng.below(opts.len() as u32) as usize];
            let (dx, dy, bit, back) = DIRS[k];
            let (nx, ny) = (x + dx, y + dy);
            cells[(y * n + x) as usize] |= bit;
            cells[(ny * n + nx) as usize] |= back;
            seen[(ny * n + nx) as usize] = true;
            // Bazen geri dön: daha dallı ağaç
            if rng.below(3) == 0 && stack.len() > 1 {
                let i = rng.below(stack.len() as u32) as usize;
                let p = stack[i];
                stack.push(p);
            }
            stack.push((nx, ny));
        }
        // Karıştır
        for c in cells.iter_mut() {
            for _ in 0..rng.below(4) {
                *c = rot_cw(*c);
            }
        }
        let mut p = Pipes {
            n,
            powered: alloc::vec![false; (n * n) as usize],
            anim: alloc::vec![0.0; (n * n) as usize],
            cells,
            source: src,
            cursor: src,
            moves: 0,
            t: 0.0,
            won: false,
            stage,
            total_score,
            board: Rect::default(),
        };
        p.flow();
        // Karıştırma sonucu çözülmüş olmasın
        if p.won {
            let i = 0;
            p.cells[i] = rot_cw(p.cells[i]);
            p.won = false;
            p.flow();
        }
        p
    }

    fn flow(&mut self) {
        let n = self.n;
        self.powered.iter_mut().for_each(|p| *p = false);
        let mut stack = alloc::vec![self.source];
        self.powered[(self.source.1 * n + self.source.0) as usize] = true;
        while let Some((x, y)) = stack.pop() {
            let m = self.cells[(y * n + x) as usize];
            for &(dx, dy, bit, back) in &DIRS {
                let (nx, ny) = (x + dx, y + dy);
                if m & bit != 0 && nx >= 0 && ny >= 0 && nx < n && ny < n {
                    let j = (ny * n + nx) as usize;
                    if self.cells[j] & back != 0 && !self.powered[j] {
                        self.powered[j] = true;
                        stack.push((nx, ny));
                    }
                }
            }
        }
        self.won = self.powered.iter().all(|&p| p);
    }

    fn score(&self) -> u32 {
        let par = (self.n * self.n) as u32 * 2;
        let time_bonus = (300.0 - self.t).max(0.0) as u32;
        (par.saturating_sub(self.moves / 2) + time_bonus) * self.stage
    }

    fn rotate(&mut self, x: i32, y: i32, cw: bool) -> Option<u32> {
        if self.won || x < 0 || y < 0 || x >= self.n || y >= self.n {
            return None;
        }
        let i = (y * self.n + x) as usize;
        self.cells[i] = if cw { rot_cw(self.cells[i]) } else { rot_cw(rot_cw(rot_cw(self.cells[i]))) };
        self.anim[i] = if cw { -1.0 } else { 1.0 };
        self.moves += 1;
        self.flow();
        if self.won {
            return Some(self.total_score + self.score());
        }
        None
    }

    fn update(&mut self, dt: f32) {
        if !self.won {
            self.t += dt;
        }
        for a in self.anim.iter_mut() {
            *a *= 1.0 - (dt * 14.0).min(1.0);
            if a.abs() < 0.02 {
                *a = 0.0;
            }
        }
    }

    fn paint(&mut self, c: &mut Canvas, r: Rect, best: u32) {
        c.fill(r, 0x0f1220);
        let n = self.n;
        let cell = ((r.w - 40) / n).min((r.h - 90) / n).clamp(24, 72);
        let size = cell * n;
        let ox = r.x + (r.w - size) / 2;
        let oy = r.y + 50 + (r.h - 50 - size) / 2;
        self.board = Rect::new(ox, oy, size, size);
        c.round_rect(Rect::new(ox - 8, oy - 8, size + 16, size + 16), 12, 0x171b2c);
        for y in 0..n {
            for x in 0..n {
                let i = (y * n + x) as usize;
                let q = Rect::new(ox + x * cell, oy + y * cell, cell, cell);
                let on = self.powered[i];
                c.round_rect(q.inset(2), 6, if self.cursor == (x, y) && !self.won { 0x2a3152 } else { 0x1b1f33 });
                let col = if on { mix(CYAN, ACCENT, ((x + y) * 20) as u32 % 255) } else { 0x4a5070 };
                let (cx, cy) = (q.x + cell / 2, q.y + cell / 2);
                let m = self.cells[i];
                let a = self.anim[i] * TAU / 4.0;
                let lw = (cell / 6).max(3) * 4;
                for (k, &(dx, dy, bit, _)) in DIRS.iter().enumerate() {
                    if m & bit != 0 {
                        let _ = k;
                        // Döndürme canlandırması: kol açısı
                        let base = gui::libm::atan2f(dy as f32, dx as f32) + a;
                        let ex = cx as f32 + cosf(base) * cell as f32 / 2.0;
                        let ey = cy as f32 + sinf(base) * cell as f32 / 2.0;
                        c.line_q(cx * 4, cy * 4, (ex * 4.0) as i32, (ey * 4.0) as i32, lw, col);
                    }
                }
                let deg = m.count_ones();
                if (x, y) == self.source {
                    c.circle(cx, cy, cell / 3, ORANGE);
                    c.circle(cx, cy, cell / 6, 0xffe0b0);
                } else if deg == 1 {
                    // Uç: lamba
                    c.circle(cx, cy, cell / 4, if on { YELLOW } else { 0x3b4060 });
                    if on {
                        c.circle(cx, cy, cell / 8, 0xfff8d0);
                    }
                } else {
                    c.circle(cx, cy, lw / 8, col);
                }
            }
        }
        let lit = self.powered.iter().filter(|&&p| p).count();
        let hud = format!("Bölüm {}   Hamle {}   Süre {}:{:02}", self.stage, self.moves, self.t as u32 / 60, self.t as u32 % 60);
        c.text(r.x + 16, r.y + 12, &hud, WHITE, Font::Bold);
        let pct = format!("{} / {} kare", lit, self.powered.len());
        c.text(r.right() - 16 - Font::Regular.width(&pct), r.y + 12, &pct, if self.won { GREEN } else { MUTED }, Font::Regular);
        if self.won {
            let s = format!("Bu bölüm: {} puan · Toplam: {}", self.score(), self.total_score + self.score());
            let b = format!("En iyi: {}", best.max(self.total_score + self.score()));
            overlay(c, r, "Hepsi bağlandı!", &[&s, &b, "Enter: sonraki bölüm", "Esc: oyun menüsü"]);
        }
    }

    fn mouse(&mut self, ev: &MouseEv) -> Option<u32> {
        if ev.kind != MouseKind::Down || !self.board.contains(ev.x, ev.y) {
            return None;
        }
        let cell = self.board.w / self.n;
        let (x, y) = ((ev.x - self.board.x) / cell, (ev.y - self.board.y) / cell);
        self.cursor = (x, y);
        self.rotate(x, y, ev.button & 2 == 0)
    }

    fn key(&mut self, ev: &KeyEv) -> Option<u32> {
        if !ev.pressed || self.won {
            return None;
        }
        let n = self.n;
        let (x, y) = self.cursor;
        match ev.code {
            key::LEFT => self.cursor = ((x - 1).rem_euclid(n), y),
            key::RIGHT => self.cursor = ((x + 1).rem_euclid(n), y),
            key::UP => self.cursor = (x, (y - 1).rem_euclid(n)),
            key::DOWN => self.cursor = (x, (y + 1).rem_euclid(n)),
            _ => match ev.ch {
                Some(' ') | Some('e') | Some('E') => return self.rotate(x, y, true),
                Some('q') | Some('Q') => return self.rotate(x, y, false),
                _ => {}
            },
        }
        None
    }
}

// ═════════════════════════════════ Uygulama ═════════════════════════════════

enum Screen {
    Menu,
    Hunt(Hunt),
    Snake(Snake),
    Pipes(Pipes),
}

const GAMES: [(&str, &str, &str); 3] = [
    ("Yıldız Avı", "Süzülen gemiyle yıldız topla, göktaşlarından kaç.", "Oklar/WASD: uç · Boşluk: atıl · P: duraklat"),
    ("Kuyruk", "Meyveleri ye, uza; kendine ve duvarlara çarpma.", "Oklar/WASD: yön · P: duraklat"),
    ("Bağla", "Boruları döndür, akımı her kareye ulaştır.", "Tıkla: döndür (sağ tık: ters) · Oklar + Boşluk"),
];

struct Games {
    screen: Screen,
    sel: usize,
    cards: [Rect; 3],
    hover: Option<usize>,
    best: [u32; 3],
    last: u64,
    w: i32,
    h: i32,
    dirty: bool,
}

impl Games {
    fn area(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    fn start(&mut self, i: usize) {
        let a = self.area();
        self.screen = match i {
            0 => Screen::Hunt(Hunt::new(a.w, a.h)),
            1 => Screen::Snake(Snake::new()),
            _ => Screen::Pipes(Pipes::new(1, 0)),
        };
        self.sel = i;
        self.last = larp::time::monotonic_ns();
        self.dirty = true;
    }

    fn record(&mut self, game: usize, score: u32) {
        if score > self.best[game] {
            self.best[game] = score;
            save_best(&self.best);
        }
    }

    fn paint_menu(&mut self, c: &mut Canvas) {
        let r = self.area();
        c.fill(r, WIN_BG);
        // Başlık
        center_text(c, r, 28, "Oyunlar", WHITE, Font::Px(Style::Bold, 34));
        center_text(c, r, 74, "Larp için tasarlanmış üç küçük oyun", TEXT_DIM, Font::Regular);
        let cw = ((r.w - 80) / 3).min(260);
        let ch = (r.h - 180).clamp(220, 320);
        let total = cw * 3 + 40;
        let x0 = (r.w - total) / 2;
        let t = larp::time::monotonic_ns() as f32 / 1e9;
        for i in 0..3 {
            let cr = Rect::new(x0 + i as i32 * (cw + 20), 120, cw, ch);
            self.cards[i] = cr;
            let sel = self.sel == i;
            if sel {
                c.round_rect(cr.inset(-3), 16, ACCENT);
            }
            c.round_rect(cr, 14, if self.hover == Some(i) { HOVER } else { SURFACE });
            // Küçük resim
            let pic = Rect::new(cr.x + 14, cr.y + 14, cr.w - 28, 120);
            c.round_rect(pic, 10, 0x0c0e1a);
            let (px, py) = (pic.x + pic.w / 2, pic.y + pic.h / 2);
            match i {
                0 => {
                    for k in 0..14 {
                        let fx = (k * 37 % pic.w) + pic.x;
                        let fy = (k * 53 % pic.h) + pic.y;
                        c.blend_px(fx, fy, WHITE, 200);
                    }
                    c.circle(px + 40, py - 20, 9, YELLOW);
                    c.circle(px - 50, py + 25, 16, 0x3a3f58);
                    let a = t;
                    let (sx, sy) = (px as f32 + cosf(a) * 20.0, py as f32 + sinf(a) * 10.0);
                    c.line_q((sx * 4.0) as i32 - 40, (sy * 4.0) as i32 + 28, (sx * 4.0) as i32 + 48, (sy * 4.0) as i32, 12, CYAN);
                    c.line_q((sx * 4.0) as i32 - 40, (sy * 4.0) as i32 - 28, (sx * 4.0) as i32 + 48, (sy * 4.0) as i32, 12, CYAN);
                }
                1 => {
                    let cell = 12;
                    for k in 0..8 {
                        let q = Rect::new(px - 60 + k * cell, py, cell - 1, cell - 1);
                        c.round_rect(q, 4, mix(GREEN, 0x2f7a52, k as u32 * 25));
                    }
                    c.circle(px + 50, py + 6, 6, RED);
                    c.circle(px - 30, py - 30, 7, YELLOW);
                }
                _ => {
                    let cell = 26;
                    let masks = [6u8, 10, 12, 5, 15, 5, 3, 10, 9];
                    for (k, &m) in masks.iter().enumerate() {
                        let (gx, gy) = (k as i32 % 3, k as i32 / 3);
                        let (cx, cy) = (px - cell + gx * cell, py - cell + gy * cell);
                        for &(dx, dy, bit, _) in &DIRS {
                            if m & bit != 0 {
                                c.line_q(cx * 4, cy * 4, (cx + dx * cell / 2) * 4, (cy + dy * cell / 2) * 4, 18, if k < 5 { CYAN } else { 0x4a5070 });
                            }
                        }
                    }
                    c.circle(px, py, 7, ORANGE);
                }
            }
            let (name, desc, keys) = GAMES[i];
            c.text(cr.x + 16, pic.bottom() + 14, name, WHITE, Font::LargeBold);
            let mut y = pic.bottom() + 44;
            for l in gui::gfx::wrap(desc, Font::Regular, cr.w - 32) {
                c.text(cr.x + 16, y, &l, TEXT_DIM, Font::Regular);
                y += 20;
            }
            for l in gui::gfx::wrap(keys, Font::Small, cr.w - 32) {
                c.text(cr.x + 16, y + 4, &l, MUTED, Font::Small);
                y += 17;
            }
            let b = format!("En iyi: {}", self.best[i]);
            c.text(cr.x + 16, cr.bottom() - 30, &b, if self.best[i] > 0 { YELLOW } else { MUTED }, Font::SmallBold);
        }
        center_text(c, r, r.bottom() - 34, "← → seç · Enter başlat · Esc oyundan menüye döner", MUTED, Font::Small);
    }
}

impl App for Games {
    fn title(&self) -> String {
        match &self.screen {
            Screen::Menu => String::from("Oyunlar"),
            Screen::Hunt(_) => String::from("Yıldız Avı"),
            Screen::Snake(_) => String::from("Kuyruk"),
            Screen::Pipes(_) => String::from("Bağla"),
        }
    }

    fn icon(&self) -> Icon {
        Icon::Games
    }

    fn initial_size(&self) -> (i32, i32) {
        (900, 620)
    }

    fn min_size(&self) -> (i32, i32) {
        (760, 540)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        if let Screen::Hunt(g) = &mut self.screen {
            g.w = w as f32;
            g.h = h as f32;
        }
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        let r = self.area();
        let best = self.best;
        match &mut self.screen {
            Screen::Menu => self.paint_menu(c),
            Screen::Hunt(g) => g.paint(c, r, best[0]),
            Screen::Snake(g) => g.paint(c, r, best[1]),
            Screen::Pipes(g) => g.paint(c, r, best[2]),
        }
        Some(r)
    }

    fn frame_interval(&self) -> Option<u64> {
        Some(match self.screen {
            Screen::Menu => 50,
            _ => FRAME_MS,
        })
    }

    fn frame(&mut self, _ctx: &mut Ctx) {
        let now = larp::time::monotonic_ns();
        let dt = ((now - self.last) as f32 / 1e9).min(0.05);
        self.last = now;
        let mut rec = None;
        match &mut self.screen {
            Screen::Menu => {}
            Screen::Hunt(g) => rec = g.update(dt).map(|s| (0, s)),
            Screen::Snake(g) => rec = g.update(dt).map(|s| (1, s)),
            Screen::Pipes(g) => g.update(dt),
        }
        if let Some((i, s)) = rec {
            self.record(i, s);
        }
        self.dirty = true;
    }

    fn focus_changed(&mut self, focused: bool) {
        if !focused {
            match &mut self.screen {
                Screen::Hunt(g) => {
                    g.keys = [false; 4];
                    if !g.over {
                        g.paused = true;
                    }
                }
                Screen::Snake(g) if g.started && !g.over => g.paused = true,
                _ => {}
            }
        }
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if ev.pressed && ev.ctrl_letter() == Some('w') {
            ctx.actions.push(Action::Close);
            return;
        }
        if ev.pressed && ev.code == key::ESC {
            if matches!(self.screen, Screen::Menu) {
                ctx.actions.push(Action::Close);
            } else {
                self.screen = Screen::Menu;
            }
            self.dirty = true;
            return;
        }
        let mut rec = None;
        let mut restart = None;
        match &mut self.screen {
            Screen::Menu => {
                if ev.pressed {
                    match ev.code {
                        key::LEFT => self.sel = (self.sel + 2) % 3,
                        key::RIGHT | key::TAB => self.sel = (self.sel + 1) % 3,
                        key::ENTER => restart = Some(self.sel),
                        _ => {
                            if let Some(c @ '1'..='3') = ev.ch {
                                restart = Some(c as usize - '1' as usize);
                            }
                        }
                    }
                }
            }
            Screen::Hunt(g) => {
                if ev.pressed && ev.code == key::ENTER && g.over {
                    restart = Some(0);
                } else {
                    g.key(ev);
                }
            }
            Screen::Snake(g) => {
                if ev.pressed && ev.code == key::ENTER && g.over {
                    restart = Some(1);
                } else {
                    g.key(ev);
                }
            }
            Screen::Pipes(g) => {
                if ev.pressed && ev.code == key::ENTER && g.won {
                    let total = g.total_score + g.score();
                    let stage = g.stage + 1;
                    self.screen = Screen::Pipes(Pipes::new(stage, total));
                } else if let Some(s) = g.key(ev) {
                    rec = Some((2, s));
                }
            }
        }
        if let Some((i, s)) = rec {
            self.record(i, s);
        }
        if let Some(i) = restart {
            self.start(i);
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        let mut rec = None;
        let mut start = None;
        match &mut self.screen {
            Screen::Menu => {
                let h = self.cards.iter().position(|r| r.contains(ev.x, ev.y));
                if ev.kind == MouseKind::Move && h != self.hover {
                    self.hover = h;
                    self.dirty = true;
                }
                if ev.kind == MouseKind::Up
                    && ev.button & 1 != 0
                    && let Some(i) = h
                {
                    start = Some(i);
                }
            }
            Screen::Pipes(g) => {
                if let Some(s) = g.mouse(ev) {
                    rec = Some((2, s));
                }
                self.dirty = true;
            }
            _ => {}
        }
        if let Some((i, s)) = rec {
            self.record(i, s);
        }
        if let Some(i) = start {
            self.start(i);
        }
    }
}

larp::main!(main);

fn main() -> i32 {
    let mut g = Games {
        screen: Screen::Menu,
        sel: 0,
        cards: [Rect::default(); 3],
        hover: None,
        best: load_best(),
        last: larp::time::monotonic_ns(),
        w: 0,
        h: 0,
        dirty: true,
    };
    // `oyunlar yildiz|kuyruk|bagla`: doğrudan başlat
    if let Some(a) = larp::env::args().get(1) {
        let i = match *a {
            "yildiz" => Some(0),
            "kuyruk" => Some(1),
            "bagla" => Some(2),
            _ => None,
        };
        if let Some(i) = i {
            g.w = 900;
            g.h = 620;
            g.start(i);
        }
    }
    gui::client::run(g)
}
