//! Masaüstü uygulamaları ve pencere yöneticisiyle aralarındaki arayüz.

pub mod about;
pub mod calc;
pub mod files;
pub mod monitor;
pub mod terminal;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::gfx::{Canvas, Font, Rect};
use crate::icons::Icon;
use crate::theme::*;

/// Tuş kodları (PS/2 set 1; E0 önekliler `0x100 |`).
pub mod key {
    pub const ESC: u16 = 0x01;
    pub const BACKSPACE: u16 = 0x0E;
    pub const TAB: u16 = 0x0F;
    pub const ENTER: u16 = 0x1C;
    pub const SPACE: u16 = 0x39;
    pub const KP_ENTER: u16 = 0x11C;
    pub const F4: u16 = 0x3E;
    pub const T: u16 = 0x14;
    pub const HOME: u16 = 0x147;
    pub const UP: u16 = 0x148;
    pub const PAGE_UP: u16 = 0x149;
    pub const LEFT: u16 = 0x14B;
    pub const RIGHT: u16 = 0x14D;
    pub const END: u16 = 0x14F;
    pub const DOWN: u16 = 0x150;
    pub const PAGE_DOWN: u16 = 0x151;
    pub const INSERT: u16 = 0x152;
    pub const DELETE: u16 = 0x153;
    pub const LSUPER: u16 = 0x15B;
    pub const RSUPER: u16 = 0x15C;
}

#[derive(Clone, Copy, Debug)]
pub struct KeyEv {
    pub code: u16,
    pub ch: Option<char>,
    pub mods: u8,
    pub pressed: bool,
}

impl KeyEv {
    pub fn ctrl(&self) -> bool {
        self.mods & larp::fb::input_mods::CTRL != 0
    }
    pub fn alt(&self) -> bool {
        self.mods & larp::fb::input_mods::ALT != 0
    }
    pub fn shift(&self) -> bool {
        self.mods & larp::fb::input_mods::SHIFT != 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseKind {
    Down,
    Up,
    Move,
    Wheel(i32),
}

#[derive(Clone, Copy, Debug)]
pub struct MouseEv {
    /// İstemci alanına göre konum
    pub x: i32,
    pub y: i32,
    pub kind: MouseKind,
    /// Basılan/bırakılan düğme (1 sol, 2 sağ, 4 orta)
    pub button: u8,
    /// Çift tıklama mı
    pub double: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppKind {
    Terminal,
    Files,
    Monitor,
    Calculator,
    About,
}

pub enum Action {
    #[allow(dead_code)]
    Open(AppKind),
    /// Bir komutu yeni terminal penceresinde çalıştır (`hold`: bitince pencere açık kalsın)
    Run { cmd: String, title: String, hold: bool },
    /// Bu pencereyi kapat
    Close,
}

#[derive(Default)]
pub struct Ctx {
    pub actions: Vec<Action>,
}

pub trait App {
    fn title(&self) -> String;
    fn icon(&self) -> Icon;
    /// Önerilen ilk istemci boyutu
    fn initial_size(&self) -> (i32, i32);
    fn min_size(&self) -> (i32, i32) {
        (240, 140)
    }
    fn resize(&mut self, _w: i32, _h: i32) {}
    /// İçeriği tuvale çizer. `full`: her şey yeniden çizilmeli. Değişen
    /// bölgeyi (tuval koordinatında) döner; değişiklik yoksa `None`.
    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect>;
    fn key(&mut self, _ev: &KeyEv, _ctx: &mut Ctx) {}
    fn mouse(&mut self, _ev: &MouseEv, _ctx: &mut Ctx) {}
    /// Beklenmesi gereken tanımlayıcı (ör. sözde terminal)
    fn poll_fd(&self) -> Option<usize> {
        None
    }
    fn readable(&mut self, _ctx: &mut Ctx) {}
    /// Saniyede bir çağrılır.
    fn tick(&mut self, _ctx: &mut Ctx) {}
    fn focus_changed(&mut self, _focused: bool) {}
}

pub fn create(kind: AppKind, w: i32, h: i32) -> Box<dyn App> {
    match kind {
        AppKind::Terminal => Box::new(terminal::Terminal::new(None, String::from("Terminal"), false)),
        AppKind::Files => Box::new(files::Files::new("/home/larp")),
        AppKind::Monitor => Box::new(monitor::Monitor::new()),
        AppKind::Calculator => Box::new(calc::Calc::new()),
        AppKind::About => Box::new(about::About::new(w, h)),
    }
}

// ─────────────────────── Ortak arayüz parçaları ───────────────────────

/// Düz bir düğme çizer. `state`: 0 normal, 1 üzerinde, 2 basılı/vurgulu.
pub fn button(c: &mut Canvas, r: Rect, label: &str, state: u8, accent: bool) {
    let bg = match (accent, state) {
        (true, 0) => ACCENT_STRONG,
        (true, _) => ACCENT_HOVER,
        (false, 0) => SURFACE_2,
        (false, 1) => HOVER,
        (false, _) => SELECTION,
    };
    c.round_rect(r, 8, bg);
    c.text_center(r, label, if accent { WHITE } else { TEXT }, Font::Regular);
}

/// Klavye odağı halkası: `r` çevresinde 2 px vurgu çizgisi. Denetimden önce çizilir;
/// `bg` halkayla denetim arasındaki 1 px boşluğun rengidir.
pub fn focus_ring(c: &mut Canvas, r: Rect, radius: i32, bg: u32) {
    c.round_rect(r.inset(-3), radius + 3, ACCENT);
    c.round_rect(r.inset(-1), radius + 1, bg);
}

/// Tab / Shift+Tab ile odak sırasında ilerler (`n` öğe).
pub fn next_focus(cur: usize, n: usize, ev: &KeyEv) -> usize {
    if ev.shift() { (cur + n - 1) % n } else { (cur + 1) % n }
}

/// Bayt miktarını kısa biçimde yazar.
pub fn human(bytes: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes * 10;
    let mut i = 0;
    while v >= 10240 && i < 4 {
        v /= 1024;
        i += 1;
    }
    if i == 0 {
        alloc::format!("{} B", bytes)
    } else if v < 100 {
        alloc::format!("{}.{} {}", v / 10, v % 10, U[i])
    } else {
        alloc::format!("{} {}", v / 10, U[i])
    }
}
