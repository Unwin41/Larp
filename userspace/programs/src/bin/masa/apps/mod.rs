//! Masaüstü uygulamaları ve pencere yöneticisiyle aralarındaki arayüz.

pub mod about;
pub mod calc;
pub mod clock;
pub mod files;
pub mod games;
pub mod monitor;
pub mod music;
pub mod notepad;
pub mod settings;
pub mod terminal;
pub mod viewer;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::gfx::{Canvas, Rect};
use crate::icons::Icon;

pub use larp::gui::event::*;
pub use larp::gui::widgets::{button, focus_ring, next_focus};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppKind {
    Terminal,
    Files,
    Monitor,
    Calculator,
    Settings,
    About,
    Images,
    Notepad,
    Clock,
    Music,
    Worm,
    Pairs,
}

pub enum Action {
    #[allow(dead_code)]
    Open(AppKind),
    /// Bir komutu yeni terminal penceresinde çalıştır (`hold`: bitince pencere açık kalsın)
    Run { cmd: String, title: String, hold: bool },
    /// Bu pencereyi kapat
    Close,
    /// Ses düzeyi (0-100)
    SetVolume(u32),
    /// Sesi kapat / aç
    Mute(bool),
    /// Duvar kâğıdı tonu (`WALL_TONES` sırası)
    SetWallpaper(usize),
    /// Duvar kâğıdı resmi (None: yalnızca ton)
    SetWallpaperImage(Option<String>),
    /// Resmi görüntüleyicide aç
    OpenImage(String),
    /// Metin dosyasını Not Defteri'nde aç
    OpenText(String),
    /// Ses dosyasını Müzik'te çal
    OpenAudio(String),
    /// Dosya sürüklemeye başla (Dosyalar)
    DragFile(String),
    /// Bildirim göster
    Notify(String),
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
    /// Canlandırma aralığı (ms); None: yalnızca olaylarda ve saniyede bir
    fn frame_ms(&self) -> Option<u64> {
        None
    }
    /// `frame_ms` aralığıyla çağrılır
    fn frame(&mut self, _ctx: &mut Ctx) {}
    /// Başka pencereden sürüklenip bırakılan dosya; kabul edildiyse true
    fn drop_file(&mut self, _path: &str, _ctx: &mut Ctx) -> bool {
        false
    }
}

pub fn create(kind: AppKind, w: i32, h: i32) -> Box<dyn App> {
    match kind {
        AppKind::Terminal => Box::new(terminal::Terminal::new(None, String::from("Terminal"), false)),
        AppKind::Files => Box::new(files::Files::new("/home/larp")),
        AppKind::Monitor => Box::new(monitor::Monitor::new()),
        AppKind::Calculator => Box::new(calc::Calc::new()),
        AppKind::Settings => Box::new(settings::Settings::new()),
        AppKind::About => Box::new(about::About::new(w, h)),
        AppKind::Worm => Box::new(games::Worm::new()),
        AppKind::Pairs => Box::new(games::Pairs::new()),
        AppKind::Music => Box::new(music::Music::new(None)),
        AppKind::Clock => Box::new(clock::Clock::new()),
        AppKind::Notepad => Box::new(notepad::Notepad::new(None)),
        AppKind::Images => Box::new(viewer::Viewer::new(&pictures_dir())),
    }
}

// ─────────────────────── Ortak arayüz parçaları ───────────────────────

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

/// Kullanıcının resim klasörü (`~/Resimler`; yoksa hazır duvar kâğıtları)
pub fn pictures_dir() -> String {
    let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
    let p = larp::fs::join(&home, "Resimler");
    if larp::fs::is_dir(&p) { p } else { String::from(crate::WALLPAPER_DIR) }
}
