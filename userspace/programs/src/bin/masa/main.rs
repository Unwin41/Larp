//! masa — Larp masaüstü ortamı.
//!
//! Ekranı ve giriş aygıtlarını devralır; pencereleri, üst paneli, başlat
//! menüsünü ve masaüstü simgelerini çizer. Her pencere kendi piksel tamponuna
//! çizen bir uygulamadır; birleştirici yalnızca değişen (hasarlı) bölgeleri
//! arka tamponda katman katman yeniden oluşturup ekrana kopyalar.
//!
//! Kısayollar: Ctrl+Alt+T terminal, Alt+Tab pencere değiştir, Alt+F4 kapat,
//! Super menü, Ctrl+Alt+Backspace oturumu kapat.

#![no_std]
#![no_main]

extern crate alloc;

mod apps;
mod gfx;
mod icons;
mod theme;
mod vt;


use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use apps::{Action, App, AppKind, Ctx, KeyEv, MouseEv, MouseKind, key};
use gfx::{Canvas, Font, Rect, mix};
use icons::Icon;
use larp::abi::{InputEvent, POLL_HUP, POLL_IN, PollFd};
use larp::fb::{Framebuffer, INPUT_KEY, INPUT_MOUSE, Input};
use larp::{eprintln, process};
use theme::*;

larp::main!(main);

// ───────────────────────────── Süreç toplama ─────────────────────────────

struct Global<T>(UnsafeCell<T>);
// Süreç tek iş parçacıklıdır.
unsafe impl<T> Sync for Global<T> {}

/// Masaüstü durumunun uygulamalarla paylaşılan kısmı (Ayarlar okur).
pub mod shared {
    use core::sync::atomic::{AtomicBool, AtomicU32};
    pub static VOLUME: AtomicU32 = AtomicU32::new(0);
    pub static MUTED: AtomicBool = AtomicBool::new(false);
    pub static HAS_SOUND: AtomicBool = AtomicBool::new(false);
    pub static WALL_TONE: AtomicU32 = AtomicU32::new(0);
    /// Mantıksal ekran boyutu ve ölçek
    pub static SCREEN_W: AtomicU32 = AtomicU32::new(0);
    pub static SCREEN_H: AtomicU32 = AtomicU32::new(0);
    pub static SCALE: AtomicU32 = AtomicU32::new(1);
}

/// Duvar kâğıdı tonları: (ad, sol üst, sağ alt). Hepsi nötr; fark yalnızca ısıda.
pub const WALL_TONES: [(&str, u32, u32); 3] =
    [("Grafit", DESK_A, DESK_B), ("Mürekkep", 0x131722, 0x090b10), ("Sıcak", 0x1b1916, 0x100f0d)];

/// Hazır duvar kâğıtları
pub const WALLPAPER_DIR: &str = "/usr/share/duvar";

/// Kullanıcının masaüstü ayarları: `~/.masa` (satır başına `ad=değer`).
pub fn conf_path() -> String {
    let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
    larp::fs::join(&home, ".masa")
}

pub fn conf_get(key: &str) -> Option<String> {
    let text = larp::fs::read_to_string(&conf_path()).ok()?;
    text.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=').map(|v| String::from(v.trim())))
}

pub fn conf_set(key: &str, value: &str) {
    let path = conf_path();
    let old = larp::fs::read_to_string(&path).unwrap_or_default();
    let mut out = String::new();
    for l in old.lines() {
        if l.trim().strip_prefix(key).is_some_and(|r| r.starts_with('=')) {
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    out.push_str(key);
    out.push('=');
    out.push_str(value);
    out.push('\n');
    let _ = larp::fs::write(&path, out.as_bytes());
}

static REAP: Global<Vec<u64>> = Global(UnsafeCell::new(Vec::new()));

/// Kapatılan pencerelerin süreçleri bittiğinde toplanır (zombi kalmasın).
pub fn reap_later(pid: u64) {
    unsafe { (*REAP.0.get()).push(pid) };
}

fn reap() {
    let list = unsafe { &mut *REAP.0.get() };
    list.retain(|&pid| matches!(process::try_wait(pid), Ok(None)));
}

/// Sistem sesi çalar (arka planda); `wait` ise bitmesini bekler.
fn sound(name: &str, wait: bool) {
    if !larp::fs::exists("/dev/dsp") {
        return;
    }
    let path = alloc::format!("/usr/share/sounds/{name}.wav");
    if let Ok(c) = process::Command::new("/bin/play").args(["-q", path.as_str()]).spawn() {
        if wait {
            let _ = c.wait();
        } else {
            reap_later(c.pid);
        }
    }
}

/// Panelin sağındaki durum alanının genişliği
const STATUS_W: i32 = 560;
const WORKSPACES: u8 = 4;
const TOAST_W: i32 = 320;
const TOAST_H: i32 = 48;

/// /proc/pil'den kısa pil özeti: "Pil %85", şarjdaysa "Pil %85 (şarjda)". Pil yoksa boş.
fn battery_summary() -> String {
    let Ok(text) = larp::fs::read_to_string("/proc/pil") else { return String::new() };
    let mut total = 0u64;
    let mut n = 0u64;
    let mut charging = false;
    for line in text.lines().filter(|l| l.starts_with("pil ") && l.contains("yüzde=")) {
        for tok in line.split_whitespace() {
            if let Some(v) = tok.strip_prefix("yüzde=") {
                total += v.parse::<u64>().unwrap_or(0);
                n += 1;
            }
            if tok == "durum=şarj_oluyor" {
                charging = true;
            }
        }
    }
    if n == 0 {
        return String::new();
    }
    alloc::format!("Pil %{}{}", total / n, if charging { " (şarjda)" } else { "" })
}

fn vol_rect_at(right: i32) -> Rect {
    Rect::new(right - 20 - 64, 4, 64, PANEL_H - 8)
}

/// Hoparlör simgesi ve ses düzeyi.
fn draw_speaker(c: &mut Canvas, r: Rect, vol: u32, muted: bool) {
    let x = r.x + 4;
    let cy = r.y + r.h / 2;
    let col = if vol == 0 { MUTED } else { TEXT };
    c.fill(Rect::new(x, cy - 3, 4, 7), col);
    for i in 0..6 {
        c.fill(Rect::new(x + 4 + i, cy - 3 - i, 1, 7 + 2 * i), col);
    }
    if vol == 0 || muted {
        c.line(x + 13, cy - 4, x + 20, cy + 3, 2, RED);
        c.line(x + 20, cy - 4, x + 13, cy + 3, 2, RED);
    } else {
        let waves = if vol > 66 { 3 } else if vol > 33 { 2 } else { 1 };
        for k in 0..waves {
            let rad = 5.0 + 4.0 * k as f64;
            let mut prev: Option<(i32, i32)> = None;
            for s in 0..=8 {
                let a = -0.8 + 1.6 * s as f64 / 8.0;
                // Çeyrek piksel koordinatlar (kenar yumuşatmalı çizgi)
                let px = (x + 10) * 4 + 2 + (rad * 4.0 * larp::math::cos(a)) as i32;
                let py = cy * 4 + 2 + (rad * 4.0 * larp::math::sin(a)) as i32;
                if let Some((qx, qy)) = prev {
                    c.line_q(qx, qy, px, py, 6, col);
                }
                prev = Some((px, py));
            }
        }
    }
    let t = alloc::format!("%{vol}");
    c.text(x + 29, r.y + 4, &t, if vol == 0 { MUTED } else { TEXT_DIM }, Font::Regular);
}

// ───────────────────────────── Sabit içerik ─────────────────────────────

#[derive(Clone, Copy)]
enum Launch {
    App(AppKind),
    Readme,
}

const DESK_ICONS: [(Icon, &str, Launch); 6] = [
    (Icon::Terminal, "Terminal", Launch::App(AppKind::Terminal)),
    (Icon::Folder, "Dosyalar", Launch::App(AppKind::Files)),
    (Icon::Monitor, "Sistem İzleyici", Launch::App(AppKind::Monitor)),
    (Icon::Calculator, "Hesap Makinesi", Launch::App(AppKind::Calculator)),
    (Icon::TextFile, "BENİOKU", Launch::Readme),
    (Icon::About, "Larp Hakkında", Launch::App(AppKind::About)),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quit {
    Lock,
    Logout,
    Reboot,
    Shutdown,
}

#[derive(Clone, Copy)]
enum MenuItem {
    Launch(Icon, &'static str, AppKind),
    Sep,
    Quit(Icon, &'static str, Quit),
}

const MENU: [MenuItem; 17] = [
    MenuItem::Launch(Icon::Terminal, "Terminal", AppKind::Terminal),
    MenuItem::Launch(Icon::Folder, "Dosyalar", AppKind::Files),
    MenuItem::Launch(Icon::Monitor, "Sistem İzleyici", AppKind::Monitor),
    MenuItem::Launch(Icon::Calculator, "Hesap Makinesi", AppKind::Calculator),
    MenuItem::Launch(Icon::TextFile, "Not Defteri", AppKind::Notepad),
    MenuItem::Launch(Icon::Clock, "Saat ve Takvim", AppKind::Clock),
    MenuItem::Launch(Icon::Image, "Resimler", AppKind::Images),
    MenuItem::Launch(Icon::Music, "Müzik", AppKind::Music),
    MenuItem::Launch(Icon::Game, "Solucan", AppKind::Worm),
    MenuItem::Launch(Icon::Game, "Eşle", AppKind::Pairs),
    MenuItem::Launch(Icon::Settings, "Ayarlar", AppKind::Settings),
    MenuItem::Launch(Icon::About, "Larp Hakkında", AppKind::About),
    MenuItem::Sep,
    MenuItem::Quit(Icon::Lock, "Kilitle", Quit::Lock),
    MenuItem::Quit(Icon::Logout, "Oturumu kapat", Quit::Logout),
    MenuItem::Quit(Icon::Reboot, "Yeniden başlat", Quit::Reboot),
    MenuItem::Quit(Icon::Power, "Bilgisayarı kapat", Quit::Shutdown),
];
const MENU_ITEM_H: i32 = 36;
const MENU_SEP_H: i32 = 11;
const MENU_W: i32 = 236;

const CURSOR: [&[u8; 12]; 19] = [
    b"X           ",
    b"XX          ",
    b"X.X         ",
    b"X..X        ",
    b"X...X       ",
    b"X....X      ",
    b"X.....X     ",
    b"X......X    ",
    b"X.......X   ",
    b"X........X  ",
    b"X.........X ",
    b"X......XXXXX",
    b"X...X..X    ",
    b"X..XX..X    ",
    b"X.X  X..X   ",
    b"XX   X..X   ",
    b"X     X..X  ",
    b"      X..X  ",
    b"       XX   ",
];

// ───────────────────────────── Pencereler ─────────────────────────────

struct Window {
    id: u32,
    rect: Rect,
    app: Box<dyn App>,
    canvas: Canvas,
    minimized: bool,
    /// Sanal masaüstü (0-3)
    ws: u8,
    /// Son canlandırma karesi (ms)
    last_frame: u64,
    /// Büyütülmüşse eski konum
    restore: Option<Rect>,
    full: bool,
    title: String,
}

impl Window {
    fn client(&self) -> Rect {
        Rect::new(
            self.rect.x + BORDER_W,
            self.rect.y + TITLE_H,
            self.rect.w - 2 * BORDER_W,
            self.rect.h - TITLE_H - BORDER_W,
        )
    }

    /// Gölge dahil kapladığı alan.
    fn outer(&self) -> Rect {
        let r = self.rect;
        Rect::new(r.x - SHADOW, r.y - SHADOW + SHADOW_DY, r.w + 2 * SHADOW, r.h + 2 * SHADOW).union(&r)
    }

    fn title_bar(&self) -> Rect {
        Rect::new(self.rect.x, self.rect.y, self.rect.w, TITLE_H)
    }

    /// Kapat, büyüt, küçült düğmelerinin merkezleri.
    fn button_center(&self, k: usize) -> (i32, i32) {
        (self.rect.right() - 22 - k as i32 * 24, self.rect.y + TITLE_H / 2)
    }

    fn button_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..3).find(|&k| {
            let (cx, cy) = self.button_center(k);
            (x - cx).abs() <= 10 && (y - cy).abs() <= 10
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelHover {
    MenuButton,
    Task(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Menu(Option<usize>),
    MenuButton,
    Task(u32),
    Workspace(u8),
    Panel,
    Volume,
    Icon(usize),
    Desktop,
    Title(u32),
    Button(u32, usize),
    Edge(u32, u8),
    Client(u32),
}

const EDGE_L: u8 = 1;
const EDGE_R: u8 = 2;
const EDGE_B: u8 = 4;
const EDGE_T: u8 = 8;

enum Drag {
    Move { id: u32, ox: i32, oy: i32 },
    Resize { id: u32, edges: u8, start: Rect, mx: i32, my: i32 },
    App { id: u32 },
    Button { id: u32, which: usize },
}

struct Desk {
    fb: Framebuffer,
    sw: i32,
    sh: i32,
    back: Canvas,
    wall: Canvas,
    wins: Vec<Window>,
    next_id: u32,
    focused: Option<u32>,
    damage: Vec<Rect>,
    mx: i32,
    my: i32,
    buttons: u8,
    drag: Option<Drag>,
    hover_btn: Option<u32>,
    /// Panelde imlecin üstünde olduğu öğe
    hover_panel: Option<PanelHover>,
    menu: bool,
    menu_hover: Option<usize>,
    icon_sel: Option<usize>,
    last_click: (u64, i32, i32),
    clock: String,
    date: String,
    stats: String,
    cpu_prev: (u64, u64),
    /// Pil özeti ("Pil %85") ve son okuma zamanı
    battery: String,
    battery_at: u64,
    quit: Option<Quit>,
    super_down: bool,
    dsp: Option<larp::sound::Dsp>,
    vol: u32,
    /// Sessize alınmadan önceki düzey
    unmute_to: Option<u32>,
    /// Geçerli sanal masaüstü
    ws: u8,
    /// Bildirimler: (metin, bitiş zamanı ms)
    toasts: Vec<(String, u64)>,
    /// Kilit ekranı açıksa girilen parola ve son deneme yanlış mıydı
    lock: Option<(String, bool)>,
    /// Sürüklenen dosya (Dosyalar'dan)
    drag_file: Option<String>,
}

impl Desk {
    fn new(fb: Framebuffer) -> Desk {
        let (sw, sh) = (fb.width() as i32, fb.height() as i32);
        let mut d = Desk {
            fb,
            sw,
            sh,
            back: Canvas::new(sw, sh, 0),
            wall: Canvas::new(1, 1, 0),
            wins: Vec::new(),
            next_id: 1,
            focused: None,
            damage: Vec::new(),
            mx: sw / 2,
            my: sh / 2,
            buttons: 0,
            drag: None,
            hover_btn: None,
            hover_panel: None,
            menu: false,
            menu_hover: None,
            icon_sel: None,
            last_click: (0, 0, 0),
            clock: String::new(),
            date: String::new(),
            stats: String::new(),
            cpu_prev: (0, 0),
            battery: String::new(),
            battery_at: 0,
            quit: None,
            super_down: false,
            dsp: None,
            vol: 0,
            unmute_to: None,
            ws: 0,
            toasts: Vec::new(),
            lock: None,
            drag_file: None,
        };
        let tone = conf_get("duvar").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).min(WALL_TONES.len() - 1);
        d.wall = make_wallpaper(sw, sh, tone, conf_get("duvar_resmi").as_deref());
        shared::WALL_TONE.store(tone as u32, core::sync::atomic::Ordering::Relaxed);
        shared::SCREEN_W.store(sw as u32, core::sync::atomic::Ordering::Relaxed);
        shared::SCREEN_H.store(sh as u32, core::sync::atomic::Ordering::Relaxed);
        shared::SCALE.store(d.fb.scale() as u32, core::sync::atomic::Ordering::Relaxed);
        d.dsp = larp::sound::Dsp::open().ok();
        d.vol = d.dsp.as_ref().map(|s| s.volume()).unwrap_or(0);
        d.sync_shared();
        d.update_status();
        d.damage_all();
        d
    }

    fn screen(&self) -> Rect {
        Rect::new(0, 0, self.sw, self.sh)
    }

    fn damage(&mut self, r: Rect) {
        let r = r.intersect(&self.screen());
        if !r.is_empty() {
            self.damage.push(r);
        }
    }

    fn damage_all(&mut self) {
        self.damage(self.screen());
    }

    fn panel_rect(&self) -> Rect {
        Rect::new(0, 0, self.sw, PANEL_H)
    }

    fn index(&self, id: u32) -> Option<usize> {
        self.wins.iter().position(|w| w.id == id)
    }

    // ───────────────────────── Pencere işlemleri ─────────────────────────

    fn open(&mut self, kind: AppKind) {
        let app = apps::create(kind, self.sw, self.sh);
        self.add_window(app);
    }

    fn run(&mut self, cmd: String, title: String, hold: bool) {
        let app = Box::new(apps::terminal::Terminal::new(Some(cmd), title, hold));
        self.add_window(app);
    }

    fn add_window(&mut self, mut app: Box<dyn App>) {
        let (cw, ch) = app.initial_size();
        let w = (cw + 2 * BORDER_W).min(self.sw - 20);
        let h = (ch + TITLE_H + BORDER_W).min(self.sh - PANEL_H - 20);
        let n = (self.next_id as i32 - 1) % 8;
        let mut x = (self.sw - w) / 2 - 3 * 28 + n * 28;
        let mut y = PANEL_H + (self.sh - PANEL_H - h) / 2 - 3 * 26 + n * 26;
        x = x.clamp(10, (self.sw - w - 10).max(10));
        y = y.clamp(PANEL_H + 10, (self.sh - h - 10).max(PANEL_H + 10));
        let rect = Rect::new(x, y, w, h);
        let id = self.next_id;
        self.next_id += 1;
        let mut win = Window {
            id,
            rect,
            canvas: Canvas::new(1, 1, WIN_BG),
            minimized: false,
            ws: self.ws,
            last_frame: 0,
            restore: None,
            full: true,
            title: app.title(),
            app: {
                app.resize(1, 1);
                app
            },
        };
        let c = win.client();
        win.canvas.resize(c.w, c.h, WIN_BG);
        win.app.resize(c.w, c.h);
        self.damage(win.outer());
        self.wins.push(win);
        self.update_focus();
        self.damage(self.panel_rect());
    }

    fn close(&mut self, id: u32) {
        if let Some(i) = self.index(id) {
            let w = self.wins.remove(i);
            self.damage(w.outer());
            if let Some(Drag::App { id: d } | Drag::Move { id: d, .. } | Drag::Resize { id: d, .. } | Drag::Button { id: d, .. }) =
                self.drag.as_ref()
                && *d == id
            {
                self.drag = None;
            }
            drop(w);
            self.update_focus();
            self.damage(self.panel_rect());
        }
    }

    fn lock_screen(&mut self) {
        self.set_menu(false);
        self.lock = Some((String::new(), false));
        self.damage_all();
    }

    fn lock_key(&mut self, ev: &KeyEv) {
        if !ev.pressed {
            return;
        }
        let Some((pw, wrong)) = self.lock.as_mut() else { return };
        match ev.code {
            key::ENTER | key::KP_ENTER => {
                let ok = check_own_password(pw);
                if ok {
                    self.lock = None;
                    for w in self.wins.iter_mut() {
                        w.full = true;
                    }
                } else {
                    pw.clear();
                    *wrong = true;
                }
            }
            key::BACKSPACE => {
                pw.pop();
            }
            key::ESC => pw.clear(),
            _ => {
                if let Some(ch) = ev.ch.filter(|c| !c.is_control())
                    && pw.len() < 128
                {
                    pw.push(ch);
                    *wrong = false;
                }
            }
        }
        self.damage_all();
    }

    /// Pencere şu an görünmüyor mu (simge durumunda ya da başka masaüstünde)
    fn hidden(&self, w: &Window) -> bool {
        w.minimized || w.ws != self.ws
    }

    /// Sanal masaüstüne geç; `carry`: odaktaki pencereyi de götür
    fn switch_ws(&mut self, n: u8, carry: bool) {
        let n = n % WORKSPACES;
        if n == self.ws {
            return;
        }
        if carry && let Some(i) = self.focused.and_then(|id| self.index(id)) {
            self.wins[i].ws = n;
        }
        self.ws = n;
        for w in self.wins.iter_mut() {
            if w.ws == n {
                w.full = true;
            }
        }
        self.update_focus();
        self.notify(alloc::format!("Masaüstü {}", n + 1));
        self.damage_all();
    }

    /// Pencereyi ekranın yarısına ya da tamamına yasla (Super+ok, kenara sürükleme)
    fn snap(&mut self, id: u32, side: i8) {
        let Some(i) = self.index(id) else { return };
        let area = Rect::new(0, PANEL_H, self.sw, self.sh - PANEL_H);
        let target = match side {
            -1 => Rect::new(0, area.y, area.w / 2, area.h),
            1 => Rect::new(area.w / 2, area.y, area.w - area.w / 2, area.h),
            2 => area,
            _ => match self.wins[i].restore.take() {
                Some(r) => r,
                None => return,
            },
        };
        if side != 0 && self.wins[i].restore.is_none() {
            self.wins[i].restore = Some(self.wins[i].rect);
        }
        self.set_rect(i, target);
    }

    /// Sağ üstte birkaç saniyelik bildirim
    fn notify(&mut self, text: String) {
        let until = larp::time::uptime_ms() + 3500;
        self.toasts.retain(|t| t.0 != text);
        self.toasts.push((text, until));
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
        self.damage(self.toast_area());
    }

    fn toast_area(&self) -> Rect {
        Rect::new(self.sw - TOAST_W - 24, PANEL_H, TOAST_W + 24, 4 * (TOAST_H + 8) + 24)
    }

    /// Pencereyi en üste taşır ve görünür yapar.
    fn raise(&mut self, id: u32) {
        if let Some(i) = self.index(id) {
            let mut w = self.wins.remove(i);
            if w.minimized {
                w.minimized = false;
                w.full = true;
            }
            if w.ws != self.ws {
                // Başka masaüstündeki pencere öne getirilirken o masaüstüne geçilir
                self.ws = w.ws;
                for o in self.wins.iter_mut() {
                    o.full = true;
                }
                w.full = true;
                self.damage_all();
            }
            self.damage(w.outer());
            self.wins.push(w);
            self.update_focus();
        }
    }

    fn minimize(&mut self, id: u32) {
        if let Some(i) = self.index(id) {
            self.wins[i].minimized = true;
            let o = self.wins[i].outer();
            self.damage(o);
            self.update_focus();
            self.damage(self.panel_rect());
        }
    }

    fn toggle_maximize(&mut self, id: u32) {
        let Some(i) = self.index(id) else { return };
        let target = match self.wins[i].restore.take() {
            Some(r) => r,
            None => {
                self.wins[i].restore = Some(self.wins[i].rect);
                Rect::new(0, PANEL_H, self.sw, self.sh - PANEL_H)
            }
        };
        self.set_rect(i, target);
    }

    fn set_rect(&mut self, i: usize, r: Rect) {
        let old = self.wins[i].outer();
        self.damage(old);
        let w = &mut self.wins[i];
        let size_changed = r.w != w.rect.w || r.h != w.rect.h;
        w.rect = r;
        if size_changed {
            let c = w.client();
            w.canvas.resize(c.w, c.h, WIN_BG);
            w.app.resize(c.w, c.h);
            w.full = true;
        }
        let o = self.wins[i].outer();
        self.damage(o);
    }

    /// Odak en üstteki görünür penceredir; değiştiyse ilgili pencereleri bilgilendir.
    fn update_focus(&mut self) {
        let top = self.wins.iter().rev().find(|w| !self.hidden(w)).map(|w| w.id);
        if top == self.focused {
            return;
        }
        for id in [self.focused, top].into_iter().flatten() {
            if let Some(i) = self.index(id) {
                let on = Some(id) == top;
                self.wins[i].app.focus_changed(on);
                let tb = self.wins[i].title_bar();
                self.damage(tb);
                let o = self.wins[i].rect;
                self.damage(o);
            }
        }
        self.focused = top;
        self.damage(self.panel_rect());
    }

    fn cycle(&mut self) {
        if self.wins.is_empty() {
            return;
        }
        // En alttaki pencereyi öne getir: sırayla hepsi dolaşılır.
        let id = self.wins[0].id;
        self.raise(id);
    }

    /// Ekranın görüntüsünü ~/Resimler/ekran-YYYYAAGG-SSDDss.png olarak kaydeder
    fn screenshot(&mut self) {
        let img = larp::image::Image {
            width: self.sw as usize,
            height: self.sh as usize,
            pixels: self.back.px.iter().map(|p| p | 0xff00_0000).collect(),
        };
        let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
        let dir = larp::fs::join(&home, "Resimler");
        if !larp::fs::is_dir(&dir) {
            let _ = larp::fs::create_dir(&dir);
        }
        let t = larp::time::DateTime::now();
        let name = alloc::format!(
            "ekran-{:04}{:02}{:02}-{:02}{:02}{:02}.png",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
        let path = larp::fs::join(&dir, &name);
        let ok = larp::fs::write(&path, &larp::image::png::encode(&img)).is_ok();
        if ok {
            sound("bildirim", false);
            self.notify(alloc::format!("Ekran görüntüsü: Resimler/{name}"));
        } else {
            self.notify(String::from("Ekran görüntüsü kaydedilemedi"));
        }
    }

    fn launch(&mut self, l: Launch) {
        match l {
            Launch::App(k) => self.open(k),
            Launch::Readme => self.add_window(Box::new(apps::notepad::Notepad::new(Some("/home/larp/BENIOKU.txt")))),
        }
    }

    fn handle_actions(&mut self, id: Option<u32>, ctx: Ctx) {
        for a in ctx.actions {
            match a {
                Action::Open(k) => self.open(k),
                Action::Run { cmd, title, hold } => self.run(cmd, title, hold),
                Action::Close => {
                    if let Some(id) = id {
                        self.close(id);
                    }
                }
                Action::SetVolume(v) => self.set_volume(v as i32),
                Action::Mute(m) => {
                    if m != self.unmute_to.is_some() {
                        self.toggle_mute();
                    }
                }
                Action::SetWallpaper(t) => {
                    let t = t.min(WALL_TONES.len() - 1);
                    self.wall = make_wallpaper(self.sw, self.sh, t, conf_get("duvar_resmi").as_deref());
                    shared::WALL_TONE.store(t as u32, core::sync::atomic::Ordering::Relaxed);
                    conf_set("duvar", &alloc::format!("{t}"));
                    self.damage_all();
                }
                Action::SetWallpaperImage(p) => {
                    conf_set("duvar_resmi", p.as_deref().unwrap_or(""));
                    let t = shared::WALL_TONE.load(core::sync::atomic::Ordering::Relaxed) as usize;
                    self.wall = make_wallpaper(self.sw, self.sh, t, p.as_deref());
                    self.damage_all();
                }
                Action::OpenAudio(p) => self.add_window(Box::new(apps::music::Music::new(Some(&p)))),
                Action::DragFile(p) => self.drag_file = Some(p),
                Action::Notify(t) => self.notify(t),
                Action::OpenText(p) => self.add_window(Box::new(apps::notepad::Notepad::new(Some(&p)))),
                Action::OpenImage(p) => {
                    let app = Box::new(apps::viewer::Viewer::new(&p));
                    self.add_window(app);
                }
            }
        }
    }

    // ───────────────────────── Yerleşim ─────────────────────────

    fn menu_button_rect(&self) -> Rect {
        Rect::new(6, 3, 86, PANEL_H - 6)
    }

    /// Paneldeki sanal masaüstü göstergesi (4 küçük kutu)
    fn ws_rects(&self) -> [Rect; WORKSPACES as usize] {
        core::array::from_fn(|i| Rect::new(102 + i as i32 * 16, 10, 12, PANEL_H - 20))
    }

    fn task_rects(&self) -> Vec<(u32, Rect)> {
        let start = 102 + WORKSPACES as i32 * 16 + 8;
        let end = self.sw - STATUS_W;
        let n = self.wins.iter().filter(|w| w.ws == self.ws).count() as i32;
        if n == 0 {
            return Vec::new();
        }
        let w = ((end - start) / n).min(190).max(40);
        // Görev çubuğunda açılış sırası (kimliğe göre); yalnızca bu masaüstünün pencereleri
        let mut ids: Vec<u32> = self.wins.iter().filter(|w| w.ws == self.ws).map(|w| w.id).collect();
        ids.sort();
        ids.iter().enumerate().map(|(i, &id)| (id, Rect::new(start + i as i32 * (w + 4), 3, w, PANEL_H - 6))).collect()
    }

    fn menu_rect(&self) -> Rect {
        let h: i32 = MENU.iter().map(|m| if matches!(m, MenuItem::Sep) { MENU_SEP_H } else { MENU_ITEM_H }).sum();
        Rect::new(6, PANEL_H + 6, MENU_W, h + 12)
    }

    fn menu_item_rects(&self) -> Vec<Rect> {
        let m = self.menu_rect();
        let mut y = m.y + 6;
        MENU.iter()
            .map(|it| {
                let h = if matches!(it, MenuItem::Sep) { MENU_SEP_H } else { MENU_ITEM_H };
                let r = Rect::new(m.x + 6, y, m.w - 12, h);
                y += h;
                r
            })
            .collect()
    }

    fn icon_rect(&self, i: usize) -> Rect {
        icon_cell(i, self.sh)
    }

    fn hit(&self, x: i32, y: i32) -> Hit {
        if self.menu {
            let m = self.menu_rect();
            if m.contains(x, y) {
                let idx = self.menu_item_rects().iter().position(|r| r.contains(x, y));
                let idx = idx.filter(|&i| !matches!(MENU[i], MenuItem::Sep));
                return Hit::Menu(idx);
            }
        }
        if y < PANEL_H {
            if self.menu_button_rect().contains(x, y) {
                return Hit::MenuButton;
            }
            if let Some(i) = self.ws_rects().iter().position(|r| r.inset(-2).contains(x, y)) {
                return Hit::Workspace(i as u8);
            }
            for (id, r) in self.task_rects() {
                if r.contains(x, y) {
                    return Hit::Task(id);
                }
            }
            if self.dsp.is_some() && self.vol_rect().contains(x, y) {
                return Hit::Volume;
            }
            return Hit::Panel;
        }
        for w in self.wins.iter().rev() {
            if self.hidden(w) {
                continue;
            }
            let r = w.rect;
            let grab = Rect::new(r.x - GRIP, r.y - 2, r.w + 2 * GRIP, r.h + GRIP + 2);
            if !grab.contains(x, y) {
                continue;
            }
            if w.restore.is_none() {
                let mut e = 0;
                if x < r.x + 3 {
                    e |= EDGE_L;
                }
                if x >= r.right() - 3 {
                    e |= EDGE_R;
                }
                if y >= r.bottom() - 3 {
                    e |= EDGE_B;
                }
                if y < r.y + 3 {
                    e |= EDGE_T;
                }
                // Köşelerde iki yönü birden yakala
                if e & (EDGE_L | EDGE_R) != 0 && y >= r.bottom() - 14 {
                    e |= EDGE_B;
                }
                if e & EDGE_B != 0 && x < r.x + 14 {
                    e |= EDGE_L;
                }
                if e & EDGE_B != 0 && x >= r.right() - 14 {
                    e |= EDGE_R;
                }
                if e != 0 {
                    return Hit::Edge(w.id, e);
                }
            }
            if !r.contains(x, y) {
                continue;
            }
            if y < r.y + TITLE_H {
                if let Some(b) = w.button_at(x, y) {
                    return Hit::Button(w.id, b);
                }
                return Hit::Title(w.id);
            }
            return Hit::Client(w.id);
        }
        for i in 0..DESK_ICONS.len() {
            if self.icon_rect(i).contains(x, y) {
                return Hit::Icon(i);
            }
        }
        Hit::Desktop
    }

    // ───────────────────────── Giriş ─────────────────────────

    fn send_mouse(&mut self, id: u32, kind: MouseKind, button: u8, double: bool) {
        let Some(i) = self.index(id) else { return };
        let c = self.wins[i].client();
        let ev = MouseEv { x: self.mx - c.x, y: self.my - c.y, kind, button, double };
        let mut ctx = Ctx::default();
        self.wins[i].app.mouse(&ev, &mut ctx);
        self.handle_actions(Some(id), ctx);
    }

    fn mouse(&mut self, ev: &InputEvent, now: u64) {
        if ev.dx != 0 || ev.dy != 0 {
            let accel = |d: i32| if d.abs() > 6 { d * 2 } else { d };
            let old = cursor_rect(self.mx, self.my);
            self.mx = (self.mx + accel(ev.dx)).clamp(0, self.sw - 1);
            self.my = (self.my + accel(ev.dy)).clamp(0, self.sh - 1);
            self.damage(old);
            self.damage(cursor_rect(self.mx, self.my));
            self.on_move();
        }
        if ev.wheel != 0 {
            match self.hit(self.mx, self.my) {
                Hit::Client(id) => self.send_mouse(id, MouseKind::Wheel(ev.wheel), 0, false),
                // Tekerlek yukarı (negatif) sesi açar.
                Hit::Volume => self.set_volume(self.vol as i32 - ev.wheel as i32 * 5),
                _ => {}
            }
        }
        let changed = ev.buttons ^ self.buttons;
        self.buttons = ev.buttons;
        for bit in [1u8, 2, 4] {
            if changed & bit != 0 {
                if ev.buttons & bit != 0 {
                    self.on_down(bit, now);
                } else {
                    self.on_up(bit);
                }
            }
        }
    }

    fn on_move(&mut self) {
        let (mx, my) = (self.mx, self.my);
        match self.drag {
            Some(Drag::Move { id, ox, oy }) => {
                if let Some(i) = self.index(id) {
                    let r = self.wins[i].rect;
                    let nx = (mx - ox).clamp(-r.w + 80, self.sw - 80);
                    let ny = (my - oy).clamp(PANEL_H, self.sh - 40);
                    if nx != r.x || ny != r.y {
                        self.set_rect(i, Rect::new(nx, ny, r.w, r.h));
                    }
                }
                return;
            }
            Some(Drag::Resize { id, edges, start, mx: sx, my: sy }) => {
                if let Some(i) = self.index(id) {
                    let (minw, minh) = self.wins[i].app.min_size();
                    let (minw, minh) = (minw + 2 * BORDER_W, minh + TITLE_H + BORDER_W);
                    let (dx, dy) = (mx - sx, my - sy);
                    let mut r = start;
                    if edges & EDGE_R != 0 {
                        r.w = (start.w + dx).max(minw);
                    }
                    if edges & EDGE_B != 0 {
                        r.h = (start.h + dy).max(minh);
                    }
                    if edges & EDGE_L != 0 {
                        let w = (start.w - dx).max(minw);
                        r.x = start.right() - w;
                        r.w = w;
                    }
                    if edges & EDGE_T != 0 {
                        let h = (start.h - dy).max(minh);
                        r.y = (start.bottom() - h).max(PANEL_H);
                        r.h = start.bottom() - r.y;
                    }
                    if r != self.wins[i].rect {
                        self.set_rect(i, r);
                    }
                }
                return;
            }
            Some(Drag::App { id }) => {
                self.send_mouse(id, MouseKind::Move, 0, false);
                if self.drag_file.is_some() {
                    self.damage(Rect::new(mx - 120, my - 120, 520, 260));
                }
                return;
            }
            Some(Drag::Button { .. }) => return,
            None => {}
        }
        let hit = self.hit(mx, my);
        // Başlık düğmeleri üzerinde vurgulama
        let hb = match hit {
            Hit::Button(id, _) => Some(id),
            _ => None,
        };
        if hb != self.hover_btn {
            for id in [self.hover_btn, hb].into_iter().flatten() {
                if let Some(i) = self.index(id) {
                    let tb = self.wins[i].title_bar();
                    self.damage(tb);
                }
            }
            self.hover_btn = hb;
        }
        let ph = match hit {
            Hit::MenuButton => Some(PanelHover::MenuButton),
            Hit::Task(id) => Some(PanelHover::Task(id)),
            _ => None,
        };
        if ph != self.hover_panel {
            self.hover_panel = ph;
            let p = self.panel_rect();
            self.damage(p);
        }
        if self.menu {
            let mh = match hit {
                Hit::Menu(i) => i,
                _ => None,
            };
            if mh != self.menu_hover {
                self.menu_hover = mh;
                let m = self.menu_rect();
                self.damage(m);
            }
        }
        if let Hit::Client(id) = hit {
            self.send_mouse(id, MouseKind::Move, 0, false);
        }
    }

    fn set_menu(&mut self, open: bool) {
        if self.menu != open {
            self.menu = open;
            self.menu_hover = None;
            let m = self.menu_rect().inset(-SHADOW);
            self.damage(m);
            let b = self.menu_button_rect();
            self.damage(b);
        }
    }

    fn activate_menu(&mut self, i: usize) {
        self.set_menu(false);
        match MENU[i] {
            MenuItem::Launch(_, _, k) => self.open(k),
            MenuItem::Quit(_, _, Quit::Lock) => self.lock_screen(),
            MenuItem::Quit(_, _, q) => self.quit = Some(q),
            MenuItem::Sep => {}
        }
    }

    fn on_down(&mut self, bit: u8, now: u64) {
        let (mx, my) = (self.mx, self.my);
        let double = bit == 1
            && now.saturating_sub(self.last_click.0) < 400
            && (mx - self.last_click.1).abs() < 6
            && (my - self.last_click.2).abs() < 6;
        if bit == 1 {
            self.last_click = if double { (0, 0, 0) } else { (now, mx, my) };
        }
        let hit = self.hit(mx, my);
        if self.menu {
            match hit {
                Hit::Menu(Some(i)) if bit == 1 => self.activate_menu(i),
                Hit::Menu(_) => {}
                _ => self.set_menu(false),
            }
            return;
        }
        if self.icon_sel.is_some() && !matches!(hit, Hit::Icon(_)) {
            let r = self.icon_rect(self.icon_sel.unwrap());
            self.icon_sel = None;
            self.damage(r);
        }
        match hit {
            Hit::MenuButton => self.set_menu(true),
            Hit::Task(id) => {
                if let Some(i) = self.index(id) {
                    if self.focused == Some(id) && !self.wins[i].minimized {
                        self.minimize(id);
                    } else {
                        self.raise(id);
                    }
                }
            }
            Hit::Icon(i) => {
                if let Some(old) = self.icon_sel {
                    let r = self.icon_rect(old);
                    self.damage(r);
                }
                self.icon_sel = Some(i);
                let r = self.icon_rect(i);
                self.damage(r);
                if double {
                    self.launch(DESK_ICONS[i].2);
                }
            }
            Hit::Title(id) => {
                self.raise(id);
                if double {
                    self.toggle_maximize(id);
                } else if bit == 1
                    && let Some(i) = self.index(id)
                {
                    let r = self.wins[i].rect;
                    if self.wins[i].restore.is_some() {
                        // Büyütülmüş pencereyi sürüklemek eski boyutuna döndürür.
                        let old = self.wins[i].restore.take().unwrap();
                        let nx = (mx - old.w * (mx - r.x) / r.w.max(1)).max(0);
                        self.set_rect(i, Rect::new(nx, r.y, old.w, old.h));
                    }
                    let r = self.wins[i].rect;
                    self.drag = Some(Drag::Move { id, ox: mx - r.x, oy: my - r.y });
                }
            }
            Hit::Button(id, which) => {
                self.raise(id);
                self.drag = Some(Drag::Button { id, which });
            }
            Hit::Edge(id, edges) => {
                self.raise(id);
                if let Some(i) = self.index(id) {
                    self.drag = Some(Drag::Resize { id, edges, start: self.wins[i].rect, mx, my });
                }
            }
            Hit::Client(id) => {
                self.raise(id);
                self.drag = Some(Drag::App { id });
                self.send_mouse(id, MouseKind::Down, bit, double);
            }
            Hit::Volume if bit == 1 => self.toggle_mute(),
            Hit::Workspace(n) => self.switch_ws(n, false),
            // Paneldeki saat ve tarih: Saat ve Takvim
            Hit::Panel if bit == 1 && self.mx > self.sw - 180 => self.open(AppKind::Clock),
            Hit::Menu(_) | Hit::Panel | Hit::Volume | Hit::Desktop => {}
        }
    }

    fn on_up(&mut self, bit: u8) {
        match self.drag.take() {
            Some(Drag::Button { id, which }) => {
                if self.hit(self.mx, self.my) == Hit::Button(id, which) {
                    match which {
                        0 => self.close(id),
                        1 => self.toggle_maximize(id),
                        _ => self.minimize(id),
                    }
                }
            }
            Some(Drag::App { id }) => {
                self.send_mouse(id, MouseKind::Up, bit, false);
                if let Some(path) = self.drag_file.take() {
                    self.drop_file(id, &path);
                }
            }
            Some(Drag::Move { id, .. }) => {
                // Kenara bırakılan pencere yaslanır
                if self.mx <= 1 {
                    self.snap(id, -1);
                } else if self.mx >= self.sw - 2 {
                    self.snap(id, 1);
                } else if self.my <= PANEL_H + 1 {
                    self.snap(id, 2);
                }
            }
            _ => {}
        }
    }

    /// Sürüklenen dosya bir pencereye bırakıldı
    fn drop_file(&mut self, from: u32, path: &str) {
        let r = cursor_rect(self.mx, self.my);
        self.damage(r.inset(-300));
        let target = match self.hit(self.mx, self.my) {
            Hit::Client(id) | Hit::Title(id) => Some(id),
            _ => None,
        };
        let Some(id) = target.filter(|&t| t != from) else { return };
        if let Some(i) = self.index(id) {
            let mut ctx = Ctx::default();
            let handled = self.wins[i].app.drop_file(path, &mut ctx);
            self.handle_actions(Some(id), ctx);
            if !handled {
                self.notify(String::from("Bu pencere dosya kabul etmiyor"));
            }
        }
    }

    fn key(&mut self, ev: KeyEv) {
        if self.lock.is_some() {
            self.lock_key(&ev);
            return;
        }
        if ev.code == key::LSUPER || ev.code == key::RSUPER {
            if ev.pressed {
                self.super_down = true;
            } else if self.super_down {
                self.super_down = false;
                let open = !self.menu;
                self.set_menu(open);
            }
            return;
        }
        if ev.pressed {
            self.super_down = false;
            if ev.code == key::PRINT_SCREEN {
                self.screenshot();
                return;
            }
            let sup = ev.mods & larp::fb::input_mods::SUPER != 0;
            if sup {
                match ev.code {
                    key::LEFT | key::RIGHT | key::UP | key::DOWN => {
                        if let Some(id) = self.focused {
                            let side = match ev.code {
                                key::LEFT => -1,
                                key::RIGHT => 1,
                                key::UP => 2,
                                _ => 0,
                            };
                            self.snap(id, side);
                        }
                        return;
                    }
                    0x26 => {
                        // Super+L: kilitle
                        self.lock_screen();
                        return;
                    }
                    _ => {}
                }
            }
            if ev.ctrl() && ev.alt() && matches!(ev.code, key::LEFT | key::RIGHT) {
                let d = if ev.code == key::LEFT { WORKSPACES - 1 } else { 1 };
                self.switch_ws((self.ws + d) % WORKSPACES, ev.shift());
                return;
            }
            if ev.alt() && ev.code == key::TAB {
                self.cycle();
                return;
            }
            if ev.alt() && ev.code == key::F4 {
                if let Some(id) = self.focused {
                    self.close(id);
                }
                return;
            }
            if ev.ctrl() && ev.alt() && ev.code == key::T {
                self.open(AppKind::Terminal);
                return;
            }
            if ev.ctrl() && ev.alt() && ev.code == key::BACKSPACE {
                self.quit = Some(Quit::Logout);
                return;
            }
            if self.menu {
                let items: Vec<usize> = (0..MENU.len()).filter(|&i| !matches!(MENU[i], MenuItem::Sep)).collect();
                let pos = self.menu_hover.and_then(|h| items.iter().position(|&i| i == h));
                match ev.code {
                    key::ESC => self.set_menu(false),
                    key::DOWN => {
                        self.menu_hover = Some(items[pos.map_or(0, |p| (p + 1) % items.len())]);
                        let m = self.menu_rect();
                        self.damage(m);
                    }
                    key::UP => {
                        self.menu_hover = Some(items[pos.map_or(items.len() - 1, |p| (p + items.len() - 1) % items.len())]);
                        let m = self.menu_rect();
                        self.damage(m);
                    }
                    key::ENTER | key::KP_ENTER => {
                        if let Some(h) = self.menu_hover {
                            self.activate_menu(h);
                        }
                    }
                    _ => {}
                }
                return;
            }
        }
        if let Some(id) = self.focused
            && let Some(i) = self.index(id)
        {
            let mut ctx = Ctx::default();
            self.wins[i].app.key(&ev, &mut ctx);
            self.handle_actions(Some(id), ctx);
        }
    }

    // ───────────────────────── Zamanlı işler ─────────────────────────

    fn update_status(&mut self) {
        let t = larp::time::DateTime::now();
        let clock = alloc::format!("{:02}:{:02}", t.hour, t.minute);
        let date = alloc::format!("{} {} {}", t.day, &t.month_name()[..3.min(t.month_name().len())], ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"][t.weekday as usize % 7]);
        let mut stats = String::new();
        if let Ok(si) = larp::system::info() {
            let (b, tt) = (si.cpu_busy_ticks, si.cpu_total_ticks);
            let cpu = if self.cpu_prev.1 != 0 && tt > self.cpu_prev.1 {
                (b - self.cpu_prev.0) * 100 / (tt - self.cpu_prev.1)
            } else {
                0
            };
            self.cpu_prev = (b, tt);
            let mem = if si.total_memory > 0 { (si.total_memory - si.free_memory) * 100 / si.total_memory } else { 0 };
            stats = alloc::format!("İşlemci %{}   Bellek %{}", cpu.min(100), mem);
        }
        // Süresi dolan bildirimler; başka programların `bildir` ile bıraktıkları
        let now_ms = larp::time::uptime_ms();
        if self.toasts.iter().any(|t| t.1 <= now_ms) {
            self.toasts.retain(|t| t.1 > now_ms);
            self.damage(self.toast_area());
        }
        let inbox = larp::fs::join(&larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp")), ".bildirimler");
        if let Ok(text) = larp::fs::read_to_string(&inbox) {
            let _ = larp::fs::remove(&inbox);
            for l in text.lines().filter(|l| !l.trim().is_empty()) {
                self.notify(String::from(l.trim()));
            }
        }
        // Pil (ACPI): 20 saniyede bir okunur.
        let now = larp::time::uptime_ms();
        if self.battery_at == 0 || now - self.battery_at > 20_000 {
            self.battery_at = now.max(1);
            self.battery = battery_summary();
        }
        if !self.battery.is_empty() {
            stats = alloc::format!("{}   {stats}", self.battery);
        }
        if clock != self.clock || date != self.date || stats != self.stats {
            self.clock = clock;
            self.date = date;
            self.stats = stats;
            let r = Rect::new(self.sw - STATUS_W, 0, STATUS_W, PANEL_H);
            self.damage(r);
        }
        // Ses düzeyi başka bir programla (`volume`) değişmiş olabilir.
        if let Some(d) = &self.dsp {
            let v = d.volume();
            if v != self.vol {
                self.vol = v;
                if v > 0 {
                    self.unmute_to = None;
                }
                self.sync_shared();
                self.damage(Rect::new(self.sw - STATUS_W, 0, STATUS_W, PANEL_H));
            }
        }
    }

    fn tick(&mut self) {
        self.update_status();
        reap();
        let ids: Vec<u32> = self.wins.iter().map(|w| w.id).collect();
        for id in ids {
            if let Some(i) = self.index(id) {
                let mut ctx = Ctx::default();
                self.wins[i].app.tick(&mut ctx);
                self.handle_actions(Some(id), ctx);
            }
        }
    }

    /// Uygulamaların çizimlerini toplar, başlık değişikliklerini izler.
    fn paint_apps(&mut self) {
        let focused = self.focused;
        let mut dmg = Vec::new();
        let mut panel = false;
        let ws = self.ws;
        for w in self.wins.iter_mut() {
            let t = w.app.title();
            if t != w.title {
                w.title = t;
                dmg.push(w.title_bar());
                panel = true;
            }
            if w.minimized || w.ws != ws {
                continue;
            }
            let full = core::mem::take(&mut w.full);
            w.canvas.reset_clip();
            if let Some(d) = w.app.paint(&mut w.canvas, focused == Some(w.id), full) {
                let c = w.client();
                dmg.push(d.offset(c.x, c.y).intersect(&c));
            }
        }
        for d in dmg {
            self.damage(d);
        }
        if panel {
            self.damage(self.panel_rect());
        }
    }

    // ───────────────────────── Birleştirme ─────────────────────────

    fn present(&mut self) {
        if self.damage.is_empty() {
            return;
        }
        let mut rects: Vec<Rect> = Vec::new();
        for mut d in core::mem::take(&mut self.damage) {
            loop {
                let pos = rects.iter().position(|r| {
                    let u = r.union(&d);
                    r.intersects(&d) || u.area() <= r.area() + d.area() + 4096
                });
                match pos {
                    Some(p) => {
                        d = d.union(&rects.swap_remove(p));
                    }
                    None => break,
                }
            }
            rects.push(d);
        }
        if rects.len() > 8 {
            let u = rects.iter().fold(Rect::default(), |a, r| a.union(r));
            rects = alloc::vec![u];
        }
        for r in rects {
            self.compose(r);
        }
    }

    fn compose(&mut self, r: Rect) {
        let r = r.intersect(&self.screen());
        if r.is_empty() {
            return;
        }
        let c = &mut self.back;
        c.set_clip(r);
        c.blit(&self.wall, r.x, r.y, r);
        if let Some(i) = self.icon_sel {
            let ir = icon_cell(i, self.sh);
            c.round_rect_alpha(ir, 10, WHITE, 36);
            c.round_rect_alpha(ir.inset(1), 9, ACCENT, 40);
        }
        let focused = self.focused;
        if let Some((pw, wrong)) = &self.lock {
            draw_lock(c, self.sw, self.sh, &self.clock, &self.date, pw.chars().count(), *wrong);
            draw_cursor(&mut self.back, self.mx, self.my);
            self.fb.blit(&self.back.px, self.sw as usize, r.x as usize, r.y as usize, r.w as usize, r.h as usize);
            return;
        }
        for w in &self.wins {
            if w.minimized || w.ws != self.ws || !w.outer().intersects(&r) {
                continue;
            }
            draw_window(c, w, focused == Some(w.id), self.hover_btn == Some(w.id));
        }
        if self.panel_rect().intersects(&r) {
            self.draw_panel();
        }
        if self.menu && self.menu_rect().inset(-SHADOW).intersects(&r) {
            self.draw_menu();
        }
        let show_toasts = !self.toasts.is_empty() && self.toast_area().intersects(&r);
        let c = &mut self.back;
        if show_toasts {
            let mut y = PANEL_H + 12;
            for (t, _) in &self.toasts {
                let tr = Rect::new(self.sw - TOAST_W - 12, y, TOAST_W, TOAST_H);
                c.round_rect_alpha(tr.offset(0, 3), 12, 0x000000, 70);
                c.round_rect(tr, 12, BORDER);
                c.round_rect(tr.inset(1), 11, SURFACE);
                c.fill(Rect::new(tr.x + 14, tr.y + 14, 3, TOAST_H - 28), ACCENT);
                c.text_fit(tr.x + 28, tr.y + (TOAST_H - 16) / 2, t, TEXT, Font::Regular, TOAST_W - 40);
                y += TOAST_H + 8;
            }
        }
        if let Some(f) = &self.drag_file {
            let name = f.rsplit('/').next().unwrap_or(f);
            let tr = Rect::new(self.mx + 14, self.my + 10, Font::Regular.width(name).min(240) + 44, 30);
            c.round_rect(tr, 8, ACCENT_STRONG);
            icons::draw(c, Icon::File, tr.x + 6, tr.y + 5, 20);
            c.text_fit(tr.x + 32, tr.y + 7, name, WHITE, Font::Regular, 240);
        }
        draw_cursor(&mut self.back, self.mx, self.my);
        self.fb.blit(&self.back.px, self.sw as usize, r.x as usize, r.y as usize, r.w as usize, r.h as usize);
    }

    fn draw_panel(&mut self) {
        let tasks = self.task_rects();
        let c = &mut self.back;
        let p = Rect::new(0, 0, self.sw, PANEL_H);
        c.blend(p, PANEL_BG, PANEL_ALPHA);
        c.hline(0, PANEL_H - 1, self.sw, HAIRLINE);
        // Menü düğmesi
        let mb = Rect::new(4, 4, 88, PANEL_H - 8);
        if self.menu {
            c.round_rect(mb, 8, SELECTION);
        } else if self.hover_panel == Some(PanelHover::MenuButton) {
            c.round_rect(mb, 8, HOVER);
        }
        icons::logo(c, mb.x + 12, mb.y + 4, 4);
        c.text(mb.x + 32, mb.y + 4, "Larp", TEXT, Font::Regular);
        c.text(mb.x + 70, mb.y + 4, "▼", MUTED, Font::Regular);
        // Sanal masaüstleri: geçerli olan vurgulu, pencere olanlar dolu
        let ws_rects = self.ws_rects();
        let c = &mut self.back;
        for (i, r) in ws_rects.iter().enumerate() {
            let cur = i as u8 == self.ws;
            let used = self.wins.iter().any(|w| w.ws == i as u8);
            let col = if cur { ACCENT } else if used { TEXT_DIM } else { HAIRLINE };
            c.round_rect(*r, 3, col);
            if !cur && !used {
                c.round_rect(r.inset(1), 2, PANEL_BG);
            }
        }
        // Görev düğmeleri
        for (id, r) in tasks {
            let Some(w) = self.wins.iter().find(|w| w.id == id) else { continue };
            let focused = self.focused == Some(id);
            let hovered = self.hover_panel == Some(PanelHover::Task(id));
            let bg = if hovered { HOVER } else if focused { SURFACE_2 } else { SURFACE };
            c.round_rect(r, 8, bg);
            if focused {
                c.fill(Rect::new(r.x + 8, r.bottom() - 2, r.w - 16, 2), ACCENT);
            }
            icons::draw(c, w.app.icon(), r.x + 6, r.y + 3, 20);
            let color = if w.minimized { MUTED } else { TEXT };
            c.text_fit(r.x + 30, r.y + 5, &w.title, color, Font::Regular, r.w - 36);
        }
        // Sağ: durum ve saat
        let cw = Font::Regular.width(&self.clock);
        let x_clock = self.sw - 12 - cw;
        c.text(x_clock, 8, &self.clock, TEXT, Font::Regular);
        let dw = Font::Regular.width(&self.date);
        c.text(x_clock - 12 - dw, 8, &self.date, TEXT_DIM, Font::Regular);
        let sw_ = Font::Regular.width(&self.stats);
        let mut x_stats = x_clock - 12 - dw - 20 - sw_;
        if self.dsp.is_some() {
            let vr = vol_rect_at(x_clock - 12 - dw);
            draw_speaker(c, vr, self.vol, self.unmute_to.is_some());
            x_stats = vr.x - 14 - sw_;
        }
        c.text(x_stats, 8, &self.stats, MUTED, Font::Regular);
    }

    fn vol_rect(&self) -> Rect {
        let cw = Font::Regular.width(&self.clock);
        let dw = Font::Regular.width(&self.date);
        vol_rect_at(self.sw - 12 - cw - 12 - dw)
    }

    /// Ses durumunu uygulamaların okuyacağı yere yazar.
    fn sync_shared(&self) {
        use core::sync::atomic::Ordering::Relaxed;
        shared::VOLUME.store(self.vol, Relaxed);
        shared::MUTED.store(self.unmute_to.is_some(), Relaxed);
        shared::HAS_SOUND.store(self.dsp.is_some(), Relaxed);
    }

    fn set_volume(&mut self, v: i32) {
        let v = v.clamp(0, 100) as u32;
        if let Some(d) = &self.dsp {
            let _ = d.set_volume(v);
        }
        self.vol = v;
        self.unmute_to = None;
        self.sync_shared();
        self.damage(Rect::new(self.sw - STATUS_W, 0, STATUS_W, PANEL_H));
    }

    fn toggle_mute(&mut self) {
        match self.unmute_to.take() {
            Some(v) => self.set_volume(v as i32),
            None => {
                let old = self.vol.max(10);
                self.set_volume(0);
                self.unmute_to = Some(old);
                self.sync_shared();
                self.damage(Rect::new(self.sw - STATUS_W, 0, STATUS_W, PANEL_H));
            }
        }
    }

    fn draw_menu(&mut self) {
        let m = self.menu_rect();
        let items = self.menu_item_rects();
        let c = &mut self.back;
        shadow(c, m, 8);
        c.round_rect(m, 12, BORDER);
        c.round_rect(m.inset(1), 11, WIN_BG);
        for (i, (it, r)) in MENU.iter().zip(items.iter()).enumerate() {
            match *it {
                MenuItem::Sep => c.hline(r.x + 8, r.y + r.h / 2, r.w - 16, HAIRLINE),
                MenuItem::Launch(icon, label, _) | MenuItem::Quit(icon, label, _) => {
                    if self.menu_hover == Some(i) {
                        c.round_rect(*r, 8, SELECTION);
                    }
                    icons::draw(c, icon, r.x + 8, r.y + 6, 24);
                    c.text(r.x + 42, r.y + 10, label, TEXT, Font::Regular);
                }
            }
        }
    }
}

// ───────────────────────────── Çizim yardımcıları ─────────────────────────────

fn cursor_rect(x: i32, y: i32) -> Rect {
    Rect::new(x, y, 12, 19)
}

fn draw_cursor(c: &mut Canvas, x: i32, y: i32) {
    for (dy, row) in CURSOR.iter().enumerate() {
        for (dx, &p) in row.iter().enumerate() {
            let color = match p {
                b'X' => PANEL_BG,
                b'.' => WHITE,
                _ => continue,
            };
            let (px, py) = (x + dx as i32, y + dy as i32);
            if c.clip.contains(px, py) {
                let i = (py * c.w + px) as usize;
                c.px[i] = color;
            }
        }
    }
}

/// Dikdörtgenin altına yumuşak gölge.
fn shadow(c: &mut Canvas, r: Rect, radius: i32) {
    let s = r.offset(0, SHADOW_DY);
    let area = Rect::new(s.x - SHADOW, s.y - SHADOW, s.w + 2 * SHADOW, s.h + 2 * SHADOW).intersect(&c.clip);
    if area.is_empty() {
        return;
    }
    let sh = SHADOW;
    for y in area.y..area.bottom() {
        let inside_rows = y >= r.y + radius && y < r.bottom() - radius;
        let mut x = area.x;
        while x < area.right() {
            if inside_rows && x >= r.x && x < r.right() {
                x = r.right();
                continue;
            }
            let dx = (s.x - x).max(x - (s.right() - 1)).max(0);
            let dy = (s.y - y).max(y - (s.bottom() - 1)).max(0);
            let d = if dx == 0 {
                dy
            } else if dy == 0 {
                dx
            } else {
                let (a, b) = (dx.max(dy), dx.min(dy));
                a + b * 3 / 8
            };
            if d < sh {
                let t = (sh - d) as u32;
                let a = 80 * t * t / (sh * sh) as u32;
                let i = (y * c.w + x) as usize;
                if !(r.contains(x, y) && !in_corner(r, x, y, radius)) {
                    c.px[i] = mix(c.px[i], BLACK, a);
                }
            }
            x += 1;
        }
    }
}

/// (x, y) yuvarlak köşenin dışında mı?
fn in_corner(r: Rect, x: i32, y: i32, rad: i32) -> bool {
    let cx = if x < r.x + rad {
        r.x + rad
    } else if x >= r.right() - rad {
        r.right() - rad - 1
    } else {
        return false;
    };
    let cy = if y < r.y + rad {
        r.y + rad
    } else if y >= r.bottom() - rad {
        r.bottom() - rad - 1
    } else {
        return false;
    };
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy > rad * rad
}

fn draw_window(c: &mut Canvas, w: &Window, focused: bool, hover: bool) {
    let r = w.rect;
    shadow(c, r, RADIUS);
    c.round_rect(r, RADIUS, if focused { BORDER_ACTIVE } else { BORDER });
    let inner = r.inset(1);
    let saved = c.clip;
    // Başlık çubuğu
    c.clip = saved.intersect(&Rect::new(r.x, r.y, r.w, TITLE_H));
    if !c.clip.is_empty() {
        c.round_rect(inner, RADIUS - 1, if focused { TITLE_ACTIVE } else { TITLE_INACTIVE });
        c.hline(inner.x, r.y + TITLE_H - 1, inner.w, HAIRLINE);
        icons::draw(c, w.app.icon(), r.x + 10, r.y + (TITLE_H - 20) / 2, 20);
        let tc = if focused { TEXT } else { MUTED };
        c.text_fit(r.x + 38, r.y + (TITLE_H - 16) / 2, &w.title, tc, Font::Regular, r.w - 38 - 90);
        // Düğmeler nötr; üzerine gelince simgeleri belirir, kapat kırmızıya döner.
        for k in 0..3 {
            let (cx, cy) = w.button_center(k);
            let col = match (hover, k) {
                (true, 0) => RED,
                (true, _) => HOVER,
                (false, _) if focused => BORDER_ACTIVE,
                _ => BORDER,
            };
            c.circle(cx, cy, 7, col);
            if hover {
                let g = if k == 0 { WHITE } else { TEXT_DIM };
                match k {
                    0 => {
                        c.line(cx - 3, cy - 3, cx + 3, cy + 3, 1, g);
                        c.line(cx + 3, cy - 3, cx - 3, cy + 3, 1, g);
                    }
                    1 => c.outline(Rect::new(cx - 3, cy - 3, 7, 7), g),
                    _ => c.fill(Rect::new(cx - 3, cy, 7, 1), g),
                }
            }
        }
    }
    // Gövde: içerik, alt köşeleri yuvarlatılarak
    let cl = w.client();
    c.clip = saved.intersect(&cl);
    if !c.clip.is_empty() {
        let rad = RADIUS - 1;
        let straight = Rect::new(cl.x, cl.y, cl.w, cl.h - rad);
        c.blit(&w.canvas, 0, 0, straight);
        for y in (cl.bottom() - rad).max(cl.y)..cl.bottom() {
            let ins = gfx::corner_inset(cl.bottom() - 1 - y, rad);
            c.blit(&w.canvas, ins, y - cl.y, Rect::new(cl.x + ins, y, cl.w - 2 * ins, 1));
        }
    }
    c.clip = saved;
}

/// Masaüstü simgesinin hücresi (sol sütun, yukarıdan aşağı).
fn icon_cell(i: usize, sh: i32) -> Rect {
    let per_col = ((sh - PANEL_H - 16) / 96).max(1) as usize;
    let col = (i / per_col) as i32;
    // Etiketler 16 karaktere sığsın diye hücre geniş tutulur.
    let row = (i % per_col) as i32;
    Rect::new(8 + col * 120, PANEL_H + 16 + row * 96, 112, 88)
}

/// Duvar kâğıdı: tek nötrün iki tonu arasında sakin bir geçiş (sol üst biraz
/// daha açık); simgeler üstüne işlenir.
fn make_wallpaper(w: i32, h: i32, tone: usize, image: Option<&str>) -> Canvas {
    let (_, top, bottom) = WALL_TONES[tone];
    let mut c = Canvas::new(w, h, top);
    // Resim seçiliyse ekranı kaplayacak biçimde ölçeklenir (çözülemezse tona dönülür)
    let pic = image
        .filter(|p| !p.is_empty())
        .and_then(|p| larp::fs::read(p).ok())
        .and_then(|d| larp::image::decode(&d).ok())
        .map(|img| img.cover(w as usize, h as usize));
    if let Some(pic) = pic {
        for (o, p) in c.px.iter_mut().zip(pic.pixels.iter()) {
            *o = mix(top, p & 0xff_ffff, p >> 24);
        }
        for (i, (icon, label, _)) in DESK_ICONS.iter().enumerate() {
            let cell = icon_cell(i, h);
            icons::draw(&mut c, *icon, cell.x + (cell.w - 48) / 2, cell.y + 6, 48);
            // Açık resimlerde de okunsun diye etiketin altına hafif gölge
            let lr = Rect::new(cell.x, cell.y + 58, cell.w, 22);
            icons::label(&mut c, lr.offset(1, 1), label, 0x000000);
            icons::label(&mut c, lr, label, WHITE);
        }
        return c;
    }
    // Tonlar birbirine çok yakın; bantlanmasın diye 4×4 Bayer ile titreştirilir.
    const BAYER: [[i64; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let span = (w * 2 + h * 3) as i64;
    let ch = |c: u32, s: u32| ((c >> s) & 0xff) as i64;
    for y in 0..h {
        for x in 0..w {
            let t = (x * 2 + y * 3) as i64 * 65536 / span;
            let th = BAYER[(y & 3) as usize][(x & 3) as usize] * 4096 + 2048;
            let mut col = 0u32;
            for s in [16, 8, 0] {
                let (a, b) = (ch(top, s), ch(bottom, s));
                let v = (a * 65536 + (b - a) * t + th) >> 16;
                col |= (v.clamp(0, 255) as u32) << s;
            }
            c.px[(y * w + x) as usize] = col;
        }
    }
    // Sağ altta silik logo
    let lx = w - 200;
    let ly = h - 190;
    let mut tmp = Canvas::new(120, 120, 0);
    icons::logo(&mut tmp, 0, 0, 28);
    for yy in 0..120 {
        for xx in 0..120 {
            let v = tmp.px[(yy * 120 + xx) as usize];
            if v != 0 {
                let (px, py) = (lx + xx, ly + yy);
                if px >= 0 && py >= 0 && px < w && py < h {
                    let i = (py * w + px) as usize;
                    c.px[i] = mix(c.px[i], v, 28);
                }
            }
        }
    }
    for (i, (icon, label, _)) in DESK_ICONS.iter().enumerate() {
        let cell = icon_cell(i, h);
        icons::draw(&mut c, *icon, cell.x + (cell.w - 48) / 2, cell.y + 6, 48);
        icons::label(&mut c, Rect::new(cell.x, cell.y + 58, cell.w, 22), label, WHITE);
    }
    c
}

// ───────────────────────────── Ana döngü ─────────────────────────────

fn main() -> i32 {
    let fb = match Framebuffer::open() {
        Ok(fb) => fb,
        Err(e) => {
            eprintln!("masa: ekran açılamadı: {}", e.describe());
            return 1;
        }
    };
    if fb.info.bpp < 24 {
        eprintln!("masa: desteklenmeyen ekran biçimi ({} bit)", fb.info.bpp);
        return 1;
    }
    let input = match Input::grab() {
        Ok(i) => i,
        Err(e) => {
            eprintln!("masa: klavye/fare devralınamadı: {} (masaüstü zaten açık mı?)", e.describe());
            return 1;
        }
    };
    let _ = larp::env::set_current_dir("/home/larp");
    let _ = larp::tty::set_console_active(false);

    let mut desk = Desk::new(fb);
    sound("acilis", false);
    desk.present();

    let mut events = [InputEvent::default(); 64];
    let mut last_tick = larp::time::uptime_ms();
    while desk.quit.is_none() {
        // Beklenecek tanımlayıcılar: giriş aygıtı + uygulamalarınki
        let mut fds: Vec<PollFd> = alloc::vec![PollFd { fd: input.fd() as i32, events: POLL_IN, revents: 0 }];
        let mut owners: Vec<u32> = Vec::new();
        for w in &desk.wins {
            if let Some(fd) = w.app.poll_fd() {
                fds.push(PollFd { fd: fd as i32, events: POLL_IN, revents: 0 });
                owners.push(w.id);
            }
        }
        let now = larp::time::uptime_ms();
        let mut timeout = 1000u64.saturating_sub(now - last_tick).max(1);
        // Canlandırılan (görünür) pencereler daha sık uyandırır
        for w in &desk.wins {
            if let Some(iv) = w.app.frame_ms().filter(|_| !w.minimized && w.ws == desk.ws && desk.lock.is_none()) {
                timeout = timeout.min((w.last_frame + iv).saturating_sub(now).max(1));
            }
        }
        larp::io::poll(&mut fds, Some(timeout));

        if fds[0].revents & POLL_IN != 0
            && let Ok(n) = input.read(&mut events)
        {
            let now = larp::time::uptime_ms();
            for ev in &events[..n] {
                match ev.kind {
                    INPUT_MOUSE => desk.mouse(ev, now),
                    INPUT_KEY => desk.key(KeyEv {
                        code: ev.code,
                        ch: char::from_u32(ev.ch).filter(|&c| c != '\0'),
                        mods: ev.mods,
                        pressed: ev.pressed != 0,
                    }),
                    _ => {}
                }
            }
        }
        for (pf, id) in fds[1..].iter().zip(owners) {
            if pf.revents & (POLL_IN | POLL_HUP) != 0
                && let Some(i) = desk.index(id)
            {
                let mut ctx = Ctx::default();
                desk.wins[i].app.readable(&mut ctx);
                desk.handle_actions(Some(id), ctx);
            }
        }
        let now = larp::time::uptime_ms();
        if now - last_tick >= 1000 {
            last_tick = now;
            desk.tick();
        }
        let due: Vec<u32> = desk
            .wins
            .iter()
            .filter(|w| !w.minimized && w.ws == desk.ws && desk.lock.is_none())
            .filter(|w| w.app.frame_ms().is_some_and(|iv| now >= w.last_frame + iv))
            .map(|w| w.id)
            .collect();
        for id in due {
            if let Some(i) = desk.index(id) {
                desk.wins[i].last_frame = now;
                let mut ctx = Ctx::default();
                desk.wins[i].app.frame(&mut ctx);
                desk.handle_actions(Some(id), ctx);
            }
        }
        desk.paint_apps();
        desk.present();
    }

    // Çıkış: pencereleri kapat (kabuklar sonlanır), konsolu geri getir.
    let quit = desk.quit.unwrap();
    sound("kapanis", true);
    while let Some(w) = desk.wins.pop() {
        drop(w);
    }
    drop(input);
    let _ = larp::tty::set_console_active(true);
    match quit {
        Quit::Logout | Quit::Lock => {}
        Quit::Reboot => {
            larp::fs::sync();
            let _ = larp::system::reboot();
        }
        Quit::Shutdown => {
            larp::fs::sync();
            let _ = larp::system::shutdown();
        }
    }
    larp::print!("\x1b[2J\x1b[H");
    0
}

/// Kilit ekranı parolasını setuid `dogrula` yardımcısıyla denetler (yalnızca
/// kendi hesabımız; /etc/shadow'u masa okuyamaz).
fn check_own_password(pw: &str) -> bool {
    let Ok((r, w)) = larp::fs::pipe() else { return false };
    let child = process::Command::new("/bin/dogrula").fd(0, r.fd()).spawn();
    drop(r);
    let Ok(child) = child else { return false };
    let mut line = String::from(pw);
    line.push('\n');
    let _ = w.write_all(line.as_bytes());
    drop(w);
    child.wait().is_ok_and(|code| code == 0)
}

/// Kilit ekranı: duvar kâğıdının koyulaştırılmışı, saat, tarih ve parola noktaları
fn draw_lock(c: &mut Canvas, sw: i32, sh: i32, clock: &str, date: &str, n: usize, wrong: bool) {
    c.blend(Rect::new(0, 0, sw, sh), 0x05060a, 190);
    let cy = sh / 2 - 80;
    let big = alloc::format!("{clock}");
    c.text_center(Rect::new(0, cy, sw, 40), &big, WHITE, Font::Large);
    c.text_center(Rect::new(0, cy + 44, sw, 20), date, TEXT_DIM, Font::Regular);
    let user = larp::users::current_user_name();
    c.text_center(Rect::new(0, cy + 104, sw, 20), &user, TEXT, Font::Regular);
    let field = Rect::new(sw / 2 - 140, cy + 132, 280, 40);
    c.round_rect(field, 10, if wrong { RED } else { BORDER });
    c.round_rect(field.inset(1), 9, INSET);
    if n == 0 {
        c.text_center(field, "Parola", MUTED, Font::Regular);
    } else {
        let total = n.min(20) as i32 * 16;
        for i in 0..n.min(20) as i32 {
            c.circle(field.x + (field.w - total) / 2 + i * 16 + 8, field.y + 20, 4, TEXT);
        }
    }
    let hint = if wrong { "Parola yanlış" } else { "Kilidi açmak için parolanızı yazıp Enter'a basın" };
    c.text_center(Rect::new(0, field.bottom() + 14, sw, 20), hint, if wrong { RED } else { MUTED }, Font::Regular);
}
