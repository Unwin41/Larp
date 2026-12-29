//! Pencere uygulaması arayüzü: bir uygulama kendi tuvaline çizer, klavye ve
//! fare olaylarını alır. [`crate::client::run`] onu masaüstünde ayrı bir
//! süreç olarak çalıştırır.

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
    pub const KP_ENTER: u16 = 0x11C;
    pub const F3: u16 = 0x3D;
    pub const F4: u16 = 0x3E;
    pub const F5: u16 = 0x3F;
    pub const SPACE: u16 = 0x39;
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
    /// Ctrl ile basılan harf ('a'..'z'); Ctrl+harf denetim karakteri olarak gelir.
    pub fn ctrl_letter(&self) -> Option<char> {
        if !self.ctrl() || matches!(self.code, key::BACKSPACE | key::TAB | key::ENTER | key::KP_ENTER | key::ESC) {
            return None;
        }
        match self.ch? {
            c @ '\x01'..='\x1a' => Some((b'a' + c as u8 - 1) as char),
            c if c.is_ascii_alphabetic() => Some(c.to_ascii_lowercase()),
            _ => None,
        }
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

/// Masaüstünün bildiği uygulamalar (her biri ayrı bir program).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppKind {
    Terminal,
    Files,
    Monitor,
    Calculator,
    About,
    Settings,
    Notepad,
    Music,
    Clock,
    Images,
    Screenshot,
    Browser,
    Doom,
    Pdf,
}

impl AppKind {
    pub const ALL: [AppKind; 14] = [
        AppKind::Terminal,
        AppKind::Files,
        AppKind::Monitor,
        AppKind::Calculator,
        AppKind::About,
        AppKind::Settings,
        AppKind::Notepad,
        AppKind::Music,
        AppKind::Clock,
        AppKind::Images,
        AppKind::Screenshot,
        AppKind::Browser,
        AppKind::Doom,
        AppKind::Pdf,
    ];

    /// Programın adı (`/bin` altında)
    pub fn program(self) -> &'static str {
        match self {
            AppKind::Terminal => "ucbirim",
            AppKind::Files => "dosyalar",
            AppKind::Monitor => "izleyici",
            AppKind::Calculator => "hesap",
            AppKind::About => "hakkinda",
            AppKind::Settings => "ayarlar",
            AppKind::Notepad => "notdefteri",
            AppKind::Music => "muzik",
            AppKind::Clock => "saat",
            AppKind::Images => "resim",
            AppKind::Screenshot => "ekrangoruntusu",
            AppKind::Browser => "tarayici",
            AppKind::Doom => "doom",
            AppKind::Pdf => "pdf",
        }
    }

    pub fn from_program(name: &str) -> Option<AppKind> {
        Self::ALL.into_iter().find(|k| k.program() == name)
    }
}

pub enum Action {
    Open(AppKind),
    /// Bir komutu yeni terminal penceresinde çalıştır (`hold`: bitince pencere açık kalsın)
    Run { cmd: String, title: String, hold: bool },
    /// Bu pencereyi kapat
    Close,
    /// Panoya metin koy
    CopyText(String),
    /// Masaüstü bildirimi göster
    Notify { title: String, body: String },
    /// Panodaki metni iste; gelince [`App::paste`] çağrılır
    RequestPaste,
    /// Masaüstü ayarını değiştir ("duvar", "ses", ...)
    Setting { key: String, value: String },
    /// Masaüstü ayarlarını iste; gelince [`App::settings`] çağrılır
    GetSettings,
    /// Ekran görüntüsü (0 tüm ekran, 1 etkin pencere, 2 bölge); bitince [`App::captured`]
    Capture { mode: u8, delay: u8 },
    /// Programı bir dosya yoluyla başlat
    Launch { program: String, arg: String },
    /// Sürükle-bırak başlat (fare düğmesi basılıyken)
    DragStart { kind: String, data: String, label: String },
    /// Tam ekrana geç (`true`) ya da pencereye dön
    Fullscreen(bool),
    /// Fareyi yakala ([`App::mouse_rel`]) ya da bırak
    GrabMouse(bool),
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
    /// Ekran boyutu (bağlanınca bir kez)
    fn screen(&mut self, _w: i32, _h: i32) {}
    /// [`Action::RequestPaste`] yanıtı: panodaki metin
    fn paste(&mut self, _text: &str, _ctx: &mut Ctx) {}
    /// Masaüstü pencereyi kapatmak istiyor (kapat düğmesi, Alt+F4).
    /// Varsayılan: kapat.
    fn close_requested(&mut self, ctx: &mut Ctx) {
        ctx.actions.push(Action::Close);
    }
    /// [`Action::GetSettings`] yanıtı: (anahtar, değer) çiftleri
    fn settings(&mut self, _list: &[(String, String)], _ctx: &mut Ctx) {}
    /// [`Action::Capture`] yanıtı: kaydedilen dosya (`None`: iptal/başarısız)
    fn captured(&mut self, _path: Option<&str>, _ctx: &mut Ctx) {}
    /// Pencereye bir şey bırakıldı (`kind` "dosya" ise `data` bir yoldur)
    fn dropped(&mut self, _x: i32, _y: i32, _kind: &str, _data: &str, _ctx: &mut Ctx) {}
    /// Canlandırma: `Some(ms)` dönerse [`App::frame`] bu aralıkla çağrılır
    fn frame_interval(&self) -> Option<u64> {
        None
    }
    fn frame(&mut self, _ctx: &mut Ctx) {}
    /// Yakalanmış farenin göreli hareketi
    fn mouse_rel(&mut self, _dx: i32, _dy: i32) {}
    /// Son çizim ekrana yazıldı
    fn presented(&mut self) {}
}

/// Dosya uzantısına göre onu açacak program
pub fn program_for(path: &str) -> Option<&'static str> {
    let l = path.to_lowercase();
    let ext = l.rsplit('.').next().unwrap_or("");
    Some(match ext {
        "png" | "bmp" | "jpg" | "jpeg" | "webp" | "gif" | "ppm" | "pgm" => "resim",
        "wav" | "flac" => "muzik",
        "txt" | "md" | "rs" | "c" | "h" | "lua" | "sh" | "conf" | "cfg" | "ini" | "log" | "json" | "toml" | "csv"
        | "css" => "notdefteri",
        "html" | "htm" | "svg" => "tarayici",
        "wad" => "doom",
        "pdf" => "pdf",
        _ => return None,
    })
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
