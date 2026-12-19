//! Küçük oyunlar: Solucan (yemi topla, kendine çarpma) ve Eşle (kartların
//! çiftlerini bul). Rekorlar ~/.masa dosyasında saklanır.

use alloc::string::String;
use alloc::vec::Vec;

use super::{App, Ctx, KeyEv, MouseEv, MouseKind, button, key};
use crate::gfx::{Canvas, Font, Rect};
use crate::icons::Icon;
use crate::theme::*;

/// Küçük, tohumlanabilir xorshift
struct Rng(u64);

impl Rng {
    fn new() -> Rng {
        let mut b = [0u8; 8];
        let seed = if larp::crypto::random_bytes(&mut b) { u64::from_le_bytes(b) } else { larp::time::uptime_ms() };
        Rng(seed | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn best(key: &str) -> u32 {
    crate::conf_get(key).and_then(|v| v.parse().ok()).unwrap_or(0)
}

// ───────────────────────────── Solucan ─────────────────────────────

const GW: i32 = 24;
const GH: i32 = 18;
const HUD_H: i32 = 36;

pub struct Worm {
    body: Vec<(i32, i32)>,
    dir: (i32, i32),
    /// Bir sonraki adımda uygulanacak yönler (hızlı tuşlamalar kaybolmasın)
    queue: Vec<(i32, i32)>,
    food: (i32, i32),
    score: u32,
    best: u32,
    dead: bool,
    paused: bool,
    rng: Rng,
    w: i32,
    h: i32,
    dirty: bool,
}

impl Worm {
    pub fn new() -> Worm {
        let mut g = Worm {
            body: Vec::new(),
            dir: (1, 0),
            queue: Vec::new(),
            food: (0, 0),
            score: 0,
            best: best("solucan_rekor"),
            dead: false,
            paused: false,
            rng: Rng::new(),
            w: 0,
            h: 0,
            dirty: true,
        };
        g.reset();
        g
    }

    fn reset(&mut self) {
        self.body = alloc::vec![(6, GH / 2), (5, GH / 2), (4, GH / 2)];
        self.dir = (1, 0);
        self.queue.clear();
        self.score = 0;
        self.dead = false;
        self.place_food();
        self.dirty = true;
    }

    fn place_food(&mut self) {
        loop {
            let f = (self.rng.below(GW as usize) as i32, self.rng.below(GH as usize) as i32);
            if !self.body.contains(&f) {
                self.food = f;
                return;
            }
        }
    }

    fn cell(&self) -> i32 {
        ((self.w - 16) / GW).min((self.h - HUD_H - 16) / GH).max(6)
    }

    fn board(&self) -> Rect {
        let c = self.cell();
        Rect::new((self.w - GW * c) / 2, HUD_H + (self.h - HUD_H - GH * c) / 2, GW * c, GH * c)
    }
}

impl App for Worm {
    fn title(&self) -> String {
        String::from("Solucan")
    }
    fn icon(&self) -> Icon {
        Icon::Game
    }
    fn initial_size(&self) -> (i32, i32) {
        (GW * 22 + 16, GH * 22 + HUD_H + 16)
    }
    fn min_size(&self) -> (i32, i32) {
        (GW * 10 + 16, GH * 10 + HUD_H + 16)
    }
    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.dirty = true;
    }
    fn frame_ms(&self) -> Option<u64> {
        // Hız puanla biraz artar
        (!self.dead && !self.paused).then(|| 140u64.saturating_sub(self.score as u64 * 2).max(70))
    }
    fn frame(&mut self, _ctx: &mut Ctx) {
        if !self.queue.is_empty() {
            self.dir = self.queue.remove(0);
        }
        let (hx, hy) = self.body[0];
        let next = ((hx + self.dir.0).rem_euclid(GW), (hy + self.dir.1).rem_euclid(GH));
        let grow = next == self.food;
        if !grow {
            self.body.pop();
        }
        if self.body.contains(&next) {
            self.dead = true;
            if self.score > self.best {
                self.best = self.score;
                crate::conf_set("solucan_rekor", &alloc::format!("{}", self.best));
            }
        } else {
            self.body.insert(0, next);
            if grow {
                self.score += 1;
                self.place_food();
            }
        }
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        c.fill(c.bounds(), WIN_BG);
        let hud = alloc::format!("Puan {}   Rekor {}", self.score, self.best);
        c.text(12, 10, &hud, TEXT, Font::Regular);
        let help = "oklar · boşluk duraklat";
        c.text(self.w - 12 - Font::Regular.width(help), 10, help, MUTED, Font::Regular);
        let b = self.board();
        let cs = self.cell();
        c.round_rect(b.inset(-4), 8, SURFACE);
        let at = |p: (i32, i32)| Rect::new(b.x + p.0 * cs, b.y + p.1 * cs, cs, cs);
        c.circle(at(self.food).x + cs / 2, at(self.food).y + cs / 2, cs / 2 - 2, YELLOW);
        let n = self.body.len();
        for (i, p) in self.body.iter().enumerate() {
            let col = if i == 0 { ACCENT } else { crate::gfx::mix(ACCENT, ACCENT_STRONG, (i * 200 / n.max(1)) as u32) };
            c.round_rect(at(*p).inset(1), (cs / 3).max(1), col);
        }
        if self.dead || self.paused {
            c.blend(b, 0x000000, 120);
            let msg = if self.dead { "Oyun bitti — yeniden için Enter" } else { "Duraklatıldı" };
            c.text_center(b, msg, WHITE, Font::Regular);
        }
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, _ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        let d = match ev.code {
            key::UP => (0, -1),
            key::DOWN => (0, 1),
            key::LEFT => (-1, 0),
            key::RIGHT => (1, 0),
            key::SPACE => {
                self.paused = !self.paused && !self.dead;
                self.dirty = true;
                return;
            }
            key::ENTER | key::KP_ENTER if self.dead => {
                self.reset();
                return;
            }
            _ => return,
        };
        let last = *self.queue.last().unwrap_or(&self.dir);
        // Geri dönüş yok
        if (d.0 + last.0, d.1 + last.1) != (0, 0) && d != last && self.queue.len() < 3 {
            self.queue.push(d);
        }
    }
}

// ───────────────────────────── Eşle ─────────────────────────────

const COLS: usize = 6;
const ROWS: usize = 4;
/// Kart yüzleri: renk ve şekil (0 daire, 1 kare, 2 elmas)
const FACES: [(u32, u8); 12] = [
    (0x7aa2f7, 0),
    (0x9ece6a, 0),
    (0xe0af68, 0),
    (0xf7768e, 0),
    (0x7aa2f7, 1),
    (0x9ece6a, 1),
    (0xe0af68, 1),
    (0xf7768e, 1),
    (0x7aa2f7, 2),
    (0x9ece6a, 2),
    (0xe0af68, 2),
    (0xf7768e, 2),
];

pub struct Pairs {
    cards: Vec<usize>,
    found: Vec<bool>,
    open: Vec<usize>,
    /// İki yanlış kart açıkken kapanma zamanı
    hide_at: Option<u64>,
    moves: u32,
    best: u32,
    w: i32,
    h: i32,
    dirty: bool,
    pressed: bool,
}

impl Pairs {
    pub fn new() -> Pairs {
        let mut p = Pairs {
            cards: Vec::new(),
            found: Vec::new(),
            open: Vec::new(),
            hide_at: None,
            moves: 0,
            best: best("esle_rekor"),
            w: 0,
            h: 0,
            dirty: true,
            pressed: false,
        };
        p.deal();
        p
    }

    fn deal(&mut self) {
        let mut rng = Rng::new();
        let mut cards: Vec<usize> = (0..COLS * ROWS).map(|i| i / 2).collect();
        for i in (1..cards.len()).rev() {
            let j = rng.below(i + 1);
            cards.swap(i, j);
        }
        self.cards = cards;
        self.found = alloc::vec![false; COLS * ROWS];
        self.open.clear();
        self.hide_at = None;
        self.moves = 0;
        self.dirty = true;
    }

    fn card_rect(&self, i: usize) -> Rect {
        let top = HUD_H + 8;
        let cw = ((self.w - 16) / COLS as i32).max(20);
        let ch = ((self.h - top - 8) / ROWS as i32).max(20);
        Rect::new(8 + (i % COLS) as i32 * cw, top + (i / COLS) as i32 * ch, cw, ch).inset(5)
    }

    fn won(&self) -> bool {
        self.found.iter().all(|f| *f)
    }

    fn new_button(&self) -> Rect {
        Rect::new(self.w - 112, 6, 100, 28)
    }
}

impl App for Pairs {
    fn title(&self) -> String {
        String::from("Eşle")
    }
    fn icon(&self) -> Icon {
        Icon::Game
    }
    fn initial_size(&self) -> (i32, i32) {
        (560, 440)
    }
    fn min_size(&self) -> (i32, i32) {
        (360, 300)
    }
    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.dirty = true;
    }
    fn frame_ms(&self) -> Option<u64> {
        self.hide_at.map(|_| 100)
    }
    fn frame(&mut self, _ctx: &mut Ctx) {
        if self.hide_at.is_some_and(|t| larp::time::uptime_ms() >= t) {
            self.hide_at = None;
            self.open.clear();
            self.dirty = true;
        }
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        c.fill(c.bounds(), WIN_BG);
        let hud = if self.won() {
            alloc::format!("Bitti: {} hamle   Rekor {}", self.moves, self.best)
        } else {
            alloc::format!("Hamle {}   Rekor {}", self.moves, if self.best == 0 { String::from("—") } else { alloc::format!("{}", self.best) })
        };
        c.text(12, 10, &hud, if self.won() { GREEN } else { TEXT }, Font::Regular);
        button(c, self.new_button(), "Yeni oyun", if self.pressed { 2 } else { 0 }, false);
        for i in 0..self.cards.len() {
            let r = self.card_rect(i);
            let shown = self.found[i] || self.open.contains(&i);
            if !shown {
                c.round_rect(r, 10, SURFACE_2);
                c.round_rect(r.inset(6), 6, SURFACE);
                continue;
            }
            c.round_rect(r, 10, if self.found[i] { INSET } else { SURFACE });
            let (col, shape) = FACES[self.cards[i]];
            let col = if self.found[i] { crate::gfx::mix(col, INSET, 110) } else { col };
            let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
            let s = (r.w.min(r.h) / 3).max(4);
            match shape {
                0 => c.circle(cx, cy, s, col),
                1 => c.round_rect(Rect::new(cx - s, cy - s, 2 * s, 2 * s), 4, col),
                _ => {
                    for dy in -s..=s {
                        let half = s - dy.abs();
                        c.fill(Rect::new(cx - half, cy + dy, 2 * half + 1, 1), col);
                    }
                }
            }
        }
        Some(c.bounds())
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Down if ev.button == 1 => {
                if self.new_button().contains(ev.x, ev.y) {
                    self.pressed = true;
                    self.deal();
                    return;
                }
                if self.hide_at.is_some() {
                    // Yanlış çift hemen kapansın
                    self.hide_at = None;
                    self.open.clear();
                }
                let Some(i) = (0..self.cards.len()).find(|&i| self.card_rect(i).contains(ev.x, ev.y)) else { return };
                if self.found[i] || self.open.contains(&i) {
                    return;
                }
                self.open.push(i);
                if self.open.len() == 2 {
                    self.moves += 1;
                    let (a, b) = (self.open[0], self.open[1]);
                    if self.cards[a] == self.cards[b] {
                        self.found[a] = true;
                        self.found[b] = true;
                        self.open.clear();
                        if self.won() && (self.best == 0 || self.moves < self.best) {
                            self.best = self.moves;
                            crate::conf_set("esle_rekor", &alloc::format!("{}", self.best));
                        }
                    } else {
                        self.hide_at = Some(larp::time::uptime_ms() + 900);
                    }
                }
                self.dirty = true;
            }
            MouseKind::Up => {
                if self.pressed {
                    self.pressed = false;
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, ev: &KeyEv, _ctx: &mut Ctx) {
        if ev.pressed && ev.code == 0x3C {
            // F2: yeni oyun
            self.deal();
        }
    }
}
