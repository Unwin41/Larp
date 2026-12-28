//! Hesap makinesi.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;

use gui::app::{App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::{Canvas, Font, Rect};
use gui::icons::Icon;
use gui::theme::*;

const KEYS: [[&str; 4]; 5] = [
    ["C", "±", "%", "÷"],
    ["7", "8", "9", "×"],
    ["4", "5", "6", "−"],
    ["1", "2", "3", "+"],
    ["0", "", ".", "="],
];
const DISPLAY_H: i32 = 86;
const GAP: i32 = 8;

pub struct Calc {
    acc: f64,
    op: Option<char>,
    input: String,
    /// Son sonuç gösteriliyor; yeni rakam girişi yeni sayı başlatır
    fresh: bool,
    expr: String,
    error: bool,
    w: i32,
    h: i32,
    dirty: bool,
    pressed: Option<(usize, usize)>,
}

impl Calc {
    pub fn new() -> Calc {
        Calc {
            acc: 0.0,
            op: None,
            input: String::from("0"),
            fresh: true,
            expr: String::new(),
            error: false,
            w: 0,
            h: 0,
            dirty: true,
            pressed: None,
        }
    }

    fn value(&self) -> f64 {
        self.input.parse::<f64>().unwrap_or(0.0)
    }

    fn apply(&mut self) -> bool {
        let v = self.value();
        let r = match self.op {
            Some('+') => self.acc + v,
            Some('−') => self.acc - v,
            Some('×') => self.acc * v,
            Some('÷') => {
                if v == 0.0 {
                    self.error = true;
                    return false;
                }
                self.acc / v
            }
            _ => v,
        };
        if !r.is_finite() {
            self.error = true;
            return false;
        }
        self.acc = r;
        true
    }

    fn press(&mut self, k: &str) {
        self.dirty = true;
        if self.error && k != "C" {
            return;
        }
        match k {
            "C" => *self = Calc { w: self.w, h: self.h, ..Calc::new() },
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                if self.fresh || self.input == "0" {
                    self.input = String::from(k);
                    self.fresh = false;
                } else if self.input.len() < 16 {
                    self.input.push_str(k);
                }
            }
            "." => {
                if self.fresh {
                    self.input = String::from("0.");
                    self.fresh = false;
                } else if !self.input.contains('.') {
                    self.input.push('.');
                }
            }
            "±" => {
                if self.input.starts_with('-') {
                    self.input.remove(0);
                } else if self.input != "0" {
                    self.input.insert(0, '-');
                }
            }
            "%" => {
                let v = self.value() / 100.0;
                self.input = format(v);
            }
            "⌫" => {
                if !self.fresh {
                    self.input.pop();
                    if self.input.is_empty() || self.input == "-" {
                        self.input = String::from("0");
                    }
                }
            }
            "+" | "−" | "×" | "÷" => {
                let op = k.chars().next().unwrap();
                if !self.fresh || self.op.is_none() {
                    if !self.apply() {
                        return;
                    }
                }
                self.op = Some(op);
                self.expr = alloc::format!("{} {}", format(self.acc), op);
                self.input = format(self.acc);
                self.fresh = true;
            }
            "=" => {
                if self.op.is_none() {
                    return;
                }
                let v = self.value();
                self.expr = alloc::format!("{} {} {} =", format(self.acc), self.op.unwrap(), format(v));
                if self.apply() {
                    self.input = format(self.acc);
                }
                self.op = None;
                self.fresh = true;
            }
            _ => {}
        }
    }

    fn key_rect(&self, row: usize, col: usize) -> Rect {
        let bw = (self.w - GAP * 5) / 4;
        let bh = (self.h - DISPLAY_H - GAP * 6) / 5;
        let x = GAP + col as i32 * (bw + GAP);
        let y = DISPLAY_H + GAP + row as i32 * (bh + GAP);
        if row == 4 && col == 0 {
            return Rect::new(x, y, bw * 2 + GAP, bh);
        }
        Rect::new(x, y, bw, bh)
    }

    fn key_at(&self, x: i32, y: i32) -> Option<(usize, usize)> {
        for (r, row) in KEYS.iter().enumerate() {
            for (c, k) in row.iter().enumerate() {
                if !k.is_empty() && self.key_rect(r, c).contains(x, y) {
                    return Some((r, c));
                }
            }
        }
        None
    }
}

/// Sayıyı gereksiz sıfırlar olmadan yazar.
fn format(v: f64) -> String {
    if v == 0.0 {
        return String::from("0");
    }
    let a = if v < 0.0 { -v } else { v };
    if a >= 1e15 || a < 1e-9 {
        return alloc::format!("{:.6e}", v);
    }
    let mut s = alloc::format!("{:.10}", v);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    // Çok uzunsa kırp
    if s.len() > 18 {
        s.truncate(18);
    }
    s
}

impl App for Calc {
    fn title(&self) -> String {
        String::from(dil!("Hesap Makinesi", "Calculator"))
    }

    fn icon(&self) -> Icon {
        Icon::Calculator
    }

    fn initial_size(&self) -> (i32, i32) {
        (300, 400)
    }

    fn min_size(&self) -> (i32, i32) {
        (240, 320)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        c.fill(c.bounds(), WIN_BG);
        // Ekran
        let d = Rect::new(GAP, GAP, self.w - 2 * GAP, DISPLAY_H - GAP);
        c.round_rect(d, 8, INSET);
        let ew = Font::Regular.width(&self.expr);
        c.text_fit((d.right() - 12 - ew).max(d.x + 12), d.y + 10, &self.expr, MUTED, Font::Regular, d.w - 24);
        let main = if self.error { dil!("Hata", "Error") } else { self.input.as_str() };
        let font = if Font::Large.width(main) <= d.w - 24 { Font::Large } else { Font::Regular };
        let mw = font.width(main);
        c.text((d.right() - 12 - mw).max(d.x + 12), d.bottom() - 12 - font.height(), main, if self.error { RED } else { TEXT }, font);
        // Tuşlar
        for (r, row) in KEYS.iter().enumerate() {
            for (col, k) in row.iter().enumerate() {
                if k.is_empty() {
                    continue;
                }
                let rect = self.key_rect(r, col);
                let pressed = self.pressed == Some((r, col));
                let (bg, fg) = match *k {
                    "=" => (ACCENT_STRONG, WHITE),
                    "+" | "−" | "×" | "÷" => (if self.op == Some(k.chars().next().unwrap()) && self.fresh { SELECTION } else { SURFACE_2 }, ACCENT),
                    "C" | "±" | "%" => (SURFACE_2, TEXT_DIM),
                    _ => (SURFACE, TEXT),
                };
                let bg = if pressed { gui::gfx::mix(bg, WHITE, 40) } else { bg };
                c.round_rect(rect, 8, bg);
                c.text_center(rect, k, fg, Font::Large);
            }
        }
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, _ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        let k = match (ev.code, ev.ch) {
            (key::ENTER | key::KP_ENTER, _) => "=",
            (key::BACKSPACE, _) => "⌫",
            (key::ESC | key::DELETE, _) => "C",
            (_, Some(ch)) => match ch {
                '0' => "0",
                '1' => "1",
                '2' => "2",
                '3' => "3",
                '4' => "4",
                '5' => "5",
                '6' => "6",
                '7' => "7",
                '8' => "8",
                '9' => "9",
                '.' | ',' => ".",
                '+' => "+",
                '-' => "−",
                '*' | 'x' => "×",
                '/' => "÷",
                '%' => "%",
                '=' => "=",
                'c' | 'C' => "C",
                _ => return,
            },
            _ => return,
        };
        self.press(k);
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Down if ev.button == 1 => {
                if let Some((r, c)) = self.key_at(ev.x, ev.y) {
                    self.pressed = Some((r, c));
                    self.press(KEYS[r][c]);
                }
            }
            MouseKind::Up => {
                if self.pressed.take().is_some() {
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }
}

larp::main!(main);

fn main() -> i32 {
    gui::client::run(Calc::new())
}
