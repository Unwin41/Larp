//! masa — Larp masaüstü ortamı ve pencere sunucusu.
//!
//! Ekranı ve giriş aygıtlarını devralır; pencereleri, üst paneli, başlat
//! menüsünü ve masaüstü simgelerini çizer. Uygulamalar ayrı süreçlerdir:
//! `masa` yerel soketine bağlanıp pencere protokolüyle (`gui::proto`)
//! konuşurlar, içeriklerini paylaşılan bellekteki tamponlarına çizerler. Bir
//! uygulama çökerse yalnızca penceresi kapanır. Birleştirici yalnızca
//! değişen (hasarlı) bölgeleri arka tamponda katman katman yeniden oluşturup
//! ekrana kopyalar.
//!
//! Kısayollar: Ctrl+Alt+T terminal, Alt+Tab pencere değiştir, Alt+F4 kapat,
//! Super menü, Super+←/→/↑/↓ pencereyi yasla/büyüt/geri al, Ctrl+Alt+←/→
//! sanal masaüstü değiştir (Shift ile pencereyi taşı), Super+L ekranı kilitle,
//! PrintScreen ekran görüntüsü (Alt ile etkin pencere), Ctrl+Alt+Backspace
//! oturumu kapat.
//!
//! Masaüstü ayarları `~/.config/masa.conf` dosyasında durur (`duvar`,
//! `kilit_dk`, `ses`); uygulamalar onları pencere protokolüyle değiştirir.

#![no_std]
#![no_main]

extern crate alloc;

mod remote;

use larp::dil;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use gui::app::{Action, App, AppKind, Ctx, KeyEv, MouseEv, MouseKind, key, program_for};
use gui::gfx::{self, Canvas, Font, Rect, mix};
use gui::icons::{self, Icon};
use gui::image::{self, Image};
use gui::theme::*;
use gui::widgets::TextInput;
use remote::{Pending, Remote};
use larp::abi::{InputEvent, POLL_HUP, POLL_IN, PollFd};
use larp::fb::{Framebuffer, INPUT_KEY, INPUT_MOUSE, Input};
use larp::{eprintln, process};

larp::main!(main);

// ───────────────────────────── Süreç toplama ─────────────────────────────

struct Global<T>(UnsafeCell<T>);
// Süreç tek iş parçacıklıdır.
unsafe impl<T> Sync for Global<T> {}

static REAP: Global<Vec<u64>> = Global(UnsafeCell::new(Vec::new()));

/// Kapatılan pencerelerin süreçleri bittiğinde toplanır (zombi kalmasın).
pub fn reap_later(pid: u64) {
    unsafe { (*REAP.0.get()).push(pid) };
}

fn reap() {
    let list = unsafe { &mut *REAP.0.get() };
    list.retain(|&pid| matches!(process::try_wait(pid), Ok(None)));
}

/// Sistem sesleri açık mı (`sistem_sesleri` ayarı)
static SOUNDS_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// Sistem sesi çalar (arka planda); `wait` ise bitmesini bekler.
fn sound(name: &str, wait: bool) {
    if !SOUNDS_ON.load(core::sync::atomic::Ordering::Relaxed) || !larp::fs::exists("/dev/dsp") {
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
    dil!(alloc::format!("Pil %{}{}" => "Battery {}%{}", total / n, if charging { dil!(" (şarjda)", " (charging)") } else { "" }))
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
    let t = dil!(alloc::format!("%{}" => "{}%", vol));
    c.text(x + 29, r.y + 4, &t, if vol == 0 { MUTED } else { TEXT_DIM }, Font::Regular);
}

// ───────────────────────────── Sabit içerik ─────────────────────────────

#[derive(Clone, Copy)]
enum Launch {
    App(AppKind),
    Readme,
}

fn desk_icons() -> [(Icon, &'static str, Launch); 9] {
    [
    (Icon::Terminal, "Terminal", Launch::App(AppKind::Terminal)),
    (Icon::Folder, dil!("Dosyalar", "Files"), Launch::App(AppKind::Files)),
    (Icon::Notepad, dil!("Not Defteri", "Notepad"), Launch::App(AppKind::Notepad)),
    (Icon::Image, dil!("Resimler", "Pictures"), Launch::App(AppKind::Images)),
    (Icon::Settings, dil!("Ayarlar", "Settings"), Launch::App(AppKind::Settings)),
    (Icon::TextFile, dil!("BENİOKU", "READ ME"), Launch::Readme),
    (Icon::About, dil!("Larp Hakkında", "About Larp"), Launch::App(AppKind::About)),
    (Icon::Globe, dil!("Tarayıcı", "Browser"), Launch::App(AppKind::Browser)),
    (Icon::Doom, "DOOM", Launch::App(AppKind::Doom)),
]
}

/// Sanal masaüstü sayısı
const DESKS: u8 = 4;
/// PrintScreen tuşu (E0 37)
const KEY_PRINT: u16 = 0x137;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quit {
    Logout,
    Reboot,
    Shutdown,
}

#[derive(Clone, Copy)]
enum MenuItem {
    Launch(Icon, &'static str, AppKind),
    Sep,
    Lock,
    Quit(Icon, &'static str, Quit),
}

fn menu() -> [MenuItem; 20] {
    [
    MenuItem::Launch(Icon::Terminal, "Terminal", AppKind::Terminal),
    MenuItem::Launch(Icon::Folder, dil!("Dosyalar", "Files"), AppKind::Files),
    MenuItem::Launch(Icon::Globe, dil!("Tarayıcı", "Browser"), AppKind::Browser),
    MenuItem::Launch(Icon::Notepad, dil!("Not Defteri", "Notepad"), AppKind::Notepad),
    MenuItem::Launch(Icon::Image, dil!("Resim Görüntüleyici", "Image Viewer"), AppKind::Images),
    MenuItem::Launch(Icon::Pdf, dil!("PDF Okuyucu", "PDF Reader"), AppKind::Pdf),
    MenuItem::Launch(Icon::Music, dil!("Müzik Çalar", "Music Player"), AppKind::Music),
    MenuItem::Launch(Icon::Clock, dil!("Saat ve Takvim", "Clock and Calendar"), AppKind::Clock),
    MenuItem::Launch(Icon::Calculator, dil!("Hesap Makinesi", "Calculator"), AppKind::Calculator),
    MenuItem::Launch(Icon::Doom, "DOOM", AppKind::Doom),
    MenuItem::Launch(Icon::Screenshot, dil!("Ekran Görüntüsü", "Screenshot"), AppKind::Screenshot),
    MenuItem::Launch(Icon::Monitor, dil!("Sistem İzleyici", "System Monitor"), AppKind::Monitor),
    MenuItem::Launch(Icon::Settings, dil!("Ayarlar", "Settings"), AppKind::Settings),
    MenuItem::Launch(Icon::About, dil!("Larp Hakkında", "About Larp"), AppKind::About),
    MenuItem::Sep,
    MenuItem::Lock,
    MenuItem::Sep,
    MenuItem::Quit(Icon::Logout, dil!("Oturumu kapat", "Log out"), Quit::Logout),
    MenuItem::Quit(Icon::Reboot, dil!("Yeniden başlat", "Restart"), Quit::Reboot),
    MenuItem::Quit(Icon::Power, dil!("Bilgisayarı kapat", "Shut down"), Quit::Shutdown),
]
}
const MENU_ITEM_H: i32 = 32;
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
    /// Büyütülmüşse eski konum
    restore: Option<Rect>,
    full: bool,
    title: String,
    /// Uygulama süreci
    pid: u64,
    /// Kapat isteğine yanıt vermezse zorla kapatma zamanı
    close_deadline: Option<u64>,
    /// Bulunduğu sanal masaüstü
    desk: u8,
    /// Tam ekransa önceki konumu ve `restore` değeri
    fs: Option<(Rect, Option<Rect>)>,
    /// Fareyi yakalamak istiyor (odaktayken geçerli)
    grab: bool,
}

impl Window {
    fn client(&self) -> Rect {
        if self.fs.is_some() {
            return self.rect;
        }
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Menu(Option<usize>),
    MenuButton,
    Pager(u8),
    Clock,
    Task(u32),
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
    /// Uygulama bağlantıları
    listener: Option<larp::local::Listener>,
    pending: Vec<Pending>,
    /// Pano (kopyala/yapıştır)
    clipboard: String,
    /// Ekranın sağ üstündeki bildirim
    toast: Option<Toast>,
    /// Masaüstü ayarları (~/.config/masa.conf)
    config: Vec<(String, String)>,
    /// Görünen sanal masaüstü
    cur_desk: u8,
    /// Pencere sürüklenirken yaslanacağı alan (bölge, önizleme)
    snap: Option<(u8, Rect)>,
    /// Kilit ekranı
    lock: Option<LockScreen>,
    /// Sürüklenen nesne (sürükle-bırak)
    dnd: Option<Dnd>,
    /// Bekleyen ekran görüntüsü
    capture: Option<Capture>,
    /// Son kullanıcı girdisi (kendiliğinden kilit için)
    last_input: u64,
    /// Fare imleci çizilmesin (ekran görüntüsü)
    hide_cursor: bool,
    /// Önceki imleç konumu
    prev_mouse: (i32, i32),
    /// Super tuşu basılı
    super_held: bool,
}

struct LockScreen {
    input: TextInput,
    msg: String,
}

struct Dnd {
    kind: String,
    data: String,
    label: String,
    source: u32,
}

struct Capture {
    /// 0 tüm ekran, 1 etkin pencere, 2 bölge
    mode: u8,
    /// Çekim zamanı (bölge seçiminde 0: seçim bekleniyor)
    at: u64,
    requester: Option<u32>,
    /// Bölge seçimi: başlangıç ve şimdiki köşe
    sel: Option<(i32, i32, i32, i32)>,
    selecting: bool,
}

struct Toast {
    title: String,
    body: String,
    until: u64,
}

const TOAST_W: i32 = 340;
const TOAST_H: i32 = 64;

impl Desk {
    fn new(fb: Framebuffer) -> Desk {
        let (sw, sh) = (fb.width() as i32, fb.height() as i32);
        let mut d = Desk {
            fb,
            sw,
            sh,
            back: Canvas::new(sw, sh, 0),
            wall: gui::theme::default_wallpaper(sw, sh),
            wins: Vec::new(),
            next_id: 1,
            focused: None,
            damage: Vec::new(),
            mx: sw / 2,
            my: sh / 2,
            buttons: 0,
            drag: None,
            hover_btn: None,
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
            listener: None,
            pending: Vec::new(),
            clipboard: String::new(),
            toast: None,
            config: load_config(),
            cur_desk: 0,
            snap: None,
            lock: None,
            dnd: None,
            capture: None,
            last_input: larp::time::uptime_ms(),
            hide_cursor: false,
            prev_mouse: (sw / 2, sh / 2),
            super_held: false,
        };
        d.reload_wallpaper();
        d.dsp = larp::sound::Dsp::open().ok();
        if let Some(v) = d.setting("ses").and_then(|v| v.parse::<i32>().ok())
            && let Some(dsp) = &d.dsp
        {
            let _ = dsp.set_volume(v.clamp(0, 100) as u32);
        }
        if let Some(k) = d.setting("klavye") {
            apply_keyboard(k);
        }
        SOUNDS_ON.store(d.setting("sistem_sesleri") != Some("0"), core::sync::atomic::Ordering::Relaxed);
        d.vol = d.dsp.as_ref().map(|s| s.volume()).unwrap_or(0);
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

    /// Pencere şu an ekranda mı (küçültülmemiş ve görünen masaüstünde)
    fn visible(&self, w: &Window) -> bool {
        !w.minimized && w.desk == self.cur_desk
    }

    fn setting(&self, key: &str) -> Option<&str> {
        self.config.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Ayarı değiştirir, uygular ve dosyaya yazar.
    fn set_setting(&mut self, key: &str, value: &str) {
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || key.contains(['=', '\n']) || value.contains('\n') {
            return;
        }
        if key == "dil" {
            // Dil makine genelindedir (/etc/dil); burada yalnızca yeniden okunur.
            larp::system::load_language();
            self.update_status();
            self.reload_wallpaper(); // simge adları duvar kâğıdına çizilidir
            return;
        }
        match self.config.iter_mut().find(|(k, _)| k == key) {
            Some(e) => e.1 = String::from(value),
            None => self.config.push((String::from(key), String::from(value))),
        }
        match key {
            "duvar" => self.reload_wallpaper(),
            "ses" => {
                if let Ok(v) = value.parse::<i32>() {
                    self.set_volume(v);
                }
            }
            "klavye" => apply_keyboard(value),
            "sistem_sesleri" => SOUNDS_ON.store(value != "0", core::sync::atomic::Ordering::Relaxed),
            "saat_saniye" => self.update_status(),
            _ => {}
        }
        save_config(&self.config);
    }

    /// Ayarların "anahtar=değer" metni (uygulamalara)
    fn settings_text(&self) -> String {
        let mut s = String::new();
        for (k, v) in &self.config {
            s.push_str(&alloc::format!("{k}={v}\n"));
        }
        if self.setting("ses").is_none() {
            s.push_str(&alloc::format!("ses={}\n", self.vol));
        }
        if self.setting("klavye").is_none() {
            let k = if larp::tty::keyboard_layout_global() == Ok(1) { "us" } else { "tr" };
            s.push_str(&alloc::format!("klavye={k}\n"));
        }
        s.push_str(&alloc::format!("ekran={}x{}\nmasaustu={}/{}\n", self.sw, self.sh, self.cur_desk + 1, DESKS));
        s
    }

    fn reload_wallpaper(&mut self) {
        let path = self.setting("duvar").map(String::from);
        let mut wall = match path.as_deref() {
            None | Some("") | Some("larp") => gui::theme::default_wallpaper(self.sw, self.sh),
            Some(p) => match image::load(p) {
                Ok(img) => {
                    let cov = img.cover(self.sw, self.sh);
                    let mut c = Canvas::new(self.sw, self.sh, 0);
                    c.image(&cov, 0, 0);
                    c
                }
                Err(e) => {
                    self.notify(String::from(dil!("Duvar kâğıdı açılamadı", "Could not open the wallpaper")), alloc::format!("{}: {e}", larp::fs::file_name(p)));
                    gui::theme::default_wallpaper(self.sw, self.sh)
                }
            },
        };
        draw_desk_icons(&mut wall, self.sh);
        self.wall = wall;
        self.damage_all();
    }

    // ───────────────────────── Pencere işlemleri ─────────────────────────

    /// Uygulama programını başlatır; penceresi bağlanınca açılır.
    fn open(&mut self, kind: AppKind) {
        self.spawn(kind.program(), &[]);
    }

    /// Komutu yeni terminal penceresinde çalıştırır.
    fn run(&mut self, cmd: String, title: String, hold: bool) {
        let mut args: Vec<&str> = alloc::vec!["-t", title.as_str()];
        if hold {
            args.push("-k");
        }
        args.push("--");
        args.push(cmd.as_str());
        self.spawn("ucbirim", &args);
    }

    fn spawn(&mut self, prog: &str, args: &[&str]) {
        // Yalnızca /bin altındaki programlar (ad yol içeremez)
        if prog.is_empty() || !prog.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.') {
            return;
        }
        let path = alloc::format!("/bin/{prog}");
        match process::Command::new(&path).args(args.iter().copied()).spawn() {
            Ok(c) => reap_later(c.pid),
            Err(e) => {
                let msg = dil!(alloc::format!("{prog} başlatılamadı: {}" => "could not start {prog}: {}", e.describe()));
                self.notify(String::from(dil!("Hata", "Error")), msg);
            }
        }
    }

    fn add_window(&mut self, app: Box<dyn App>) -> u32 {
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
            restore: None,
            full: true,
            title: app.title(),
            pid: 0,
            close_deadline: None,
            desk: self.cur_desk,
            fs: None,
            grab: false,
            app,
        };
        let c = win.client();
        win.canvas.resize(c.w, c.h, WIN_BG);
        win.app.resize(c.w, c.h);
        self.damage(win.outer());
        self.wins.push(win);
        self.update_focus();
        self.damage(self.panel_rect());
        id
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

    /// Uygulamadan pencereyi kapatmasını ister (kaydedilmemiş iş sorabilir).
    /// Yanıt vermezse birkaç saniye sonra süreç sonlandırılır.
    fn request_close(&mut self, id: u32) {
        let Some(i) = self.index(id) else { return };
        let mut ctx = Ctx::default();
        self.wins[i].app.close_requested(&mut ctx);
        if self.wins[i].close_deadline.is_none() {
            self.wins[i].close_deadline = Some(larp::time::uptime_ms() + 3000);
        }
        self.handle_actions(Some(id), ctx);
    }

    /// Pencereyi en üste taşır ve görünür yapar.
    fn raise(&mut self, id: u32) {
        if let Some(i) = self.index(id) {
            if self.wins[i].desk != self.cur_desk {
                let d = self.wins[i].desk;
                self.switch_desk(d);
            }
            let Some(i) = self.index(id) else { return };
            let mut w = self.wins.remove(i);
            if w.minimized {
                w.minimized = false;
                w.full = true;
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

    /// Pencereyi başlıksız olarak tüm ekrana yayar ya da eski yerine döndürür.
    fn set_fullscreen(&mut self, id: u32, on: bool) {
        let Some(i) = self.index(id) else { return };
        if self.wins[i].fs.is_some() == on {
            return;
        }
        let target = match self.wins[i].fs.take() {
            Some((rect, restore)) => {
                self.wins[i].restore = restore;
                rect
            }
            None => {
                let w = &mut self.wins[i];
                w.fs = Some((w.rect, w.restore.take()));
                self.screen()
            }
        };
        if let Some(Drag::Move { id: d, .. } | Drag::Resize { id: d, .. } | Drag::Button { id: d, .. }) = &self.drag
            && *d == id
        {
            self.drag = None;
            self.snap = None;
        }
        self.set_rect(i, target);
        self.damage_all();
    }

    /// En üstteki görünür pencere tam ekransa sırası
    fn fs_top(&self) -> Option<usize> {
        self.wins.iter().rposition(|w| self.visible(w)).filter(|&i| self.wins[i].fs.is_some())
    }

    /// Fareyi şu anda yakalamış olan pencere
    fn mouse_owner(&self) -> Option<u32> {
        if self.menu || self.lock.is_some() || self.capture.is_some() {
            return None;
        }
        self.focused.filter(|&id| self.index(id).is_some_and(|i| self.wins[i].grab))
    }

    fn toggle_maximize(&mut self, id: u32) {
        let Some(i) = self.index(id) else { return };
        if self.wins[i].fs.is_some() {
            self.set_fullscreen(id, false);
            return;
        }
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
        let top = self.wins.iter().rev().find(|w| self.visible(w)).map(|w| w.id);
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
        // Bu masaüstündeki en alttaki pencereyi öne getir: sırayla hepsi dolaşılır.
        if let Some(id) = self.wins.iter().find(|w| w.desk == self.cur_desk).map(|w| w.id) {
            self.raise(id);
        }
    }

    fn switch_desk(&mut self, d: u8) {
        if d >= DESKS || d == self.cur_desk {
            return;
        }
        self.cur_desk = d;
        for w in self.wins.iter_mut() {
            if w.desk == d {
                w.full = true;
            }
        }
        self.update_focus();
        self.damage_all();
    }

    /// Odaktaki pencereyi yandaki masaüstüne taşır ve oraya geçer.
    fn move_to_desk(&mut self, d: u8) {
        if d >= DESKS {
            return;
        }
        if let Some(id) = self.focused
            && let Some(i) = self.index(id)
        {
            self.wins[i].desk = d;
            self.switch_desk(d);
            self.raise(id);
        }
    }

    /// Pencereyi ekranın sol/sağ yarısına ya da tamamına yaslar.
    fn snap_to(&mut self, id: u32, zone: u8) {
        self.set_fullscreen(id, false);
        let Some(i) = self.index(id) else { return };
        let target = self.snap_rect(zone);
        if self.wins[i].restore.is_none() {
            self.wins[i].restore = Some(self.wins[i].rect);
        }
        self.set_rect(i, target);
    }

    /// 0 sol yarı, 1 sağ yarı, 2 tam ekran
    fn snap_rect(&self, zone: u8) -> Rect {
        let h = self.sh - PANEL_H;
        match zone {
            0 => Rect::new(0, PANEL_H, self.sw / 2, h),
            1 => Rect::new(self.sw / 2, PANEL_H, self.sw - self.sw / 2, h),
            _ => Rect::new(0, PANEL_H, self.sw, h),
        }
    }

    fn unsnap(&mut self, id: u32) {
        let Some(i) = self.index(id) else { return };
        if let Some(r) = self.wins[i].restore.take() {
            self.set_rect(i, r);
        }
    }

    fn launch(&mut self, l: Launch) {
        match l {
            Launch::App(k) => self.open(k),
            Launch::Readme => self.spawn("notdefteri", &[dil!("/home/larp/BENIOKU.txt", "/home/larp/README.txt")]),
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
                Action::CopyText(t) => self.clipboard = t,
                Action::Notify { title, body } => self.notify(title, body),
                Action::RequestPaste => {
                    if let Some(i) = id.and_then(|id| self.index(id)) {
                        let mut ctx = Ctx::default();
                        let text = self.clipboard.clone();
                        self.wins[i].app.paste(&text, &mut ctx);
                        self.handle_actions(id, ctx);
                    }
                }
                Action::Setting { key, value } => self.set_setting(&key, &value),
                Action::GetSettings => {
                    if let Some(i) = id.and_then(|id| self.index(id)) {
                        let text = self.settings_text();
                        let list: Vec<(String, String)> = text
                            .lines()
                            .filter_map(|l| l.split_once('=').map(|(k, v)| (String::from(k), String::from(v))))
                            .collect();
                        let mut ctx = Ctx::default();
                        self.wins[i].app.settings(&list, &mut ctx);
                        self.handle_actions(id, ctx);
                    }
                }
                Action::Capture { mode, delay } => self.start_capture(mode.min(2), delay.min(30), id),
                Action::Launch { program, arg } => {
                    if arg.is_empty() {
                        self.spawn(&program, &[]);
                    } else {
                        self.spawn(&program, &[arg.as_str()]);
                    }
                }
                Action::Fullscreen(on) => {
                    if let Some(id) = id {
                        self.set_fullscreen(id, on);
                    }
                }
                Action::GrabMouse(on) => {
                    if let Some(i) = id.and_then(|id| self.index(id)) {
                        self.wins[i].grab = on;
                        self.damage(cursor_rect(self.mx, self.my));
                    }
                }
                Action::DragStart { kind, data, label } => {
                    if let (Some(src), Some(Drag::App { id: d })) = (id, &self.drag)
                        && *d == src
                        && self.buttons & 1 != 0
                    {
                        self.dnd = Some(Dnd { kind, data, label, source: src });
                        let r = dnd_rect(self.mx, self.my);
                        self.damage(r);
                    }
                }
            }
        }
    }

    // ───────────────────────── Yerleşim ─────────────────────────

    fn menu_button_rect(&self) -> Rect {
        Rect::new(4, 4, 88, PANEL_H - 8)
    }

    fn pager_rect(&self, d: u8) -> Rect {
        Rect::new(100 + d as i32 * 24, 6, 20, PANEL_H - 12)
    }

    fn task_rects(&self) -> Vec<(u32, Rect)> {
        let start = 100 + DESKS as i32 * 24 + 8;
        let end = self.sw - STATUS_W;
        let n = self.wins.iter().filter(|w| w.desk == self.cur_desk).count() as i32;
        if n == 0 {
            return Vec::new();
        }
        let w = ((end - start) / n).min(190).max(40);
        // Görev çubuğunda açılış sırası (kimliğe göre)
        let mut ids: Vec<u32> = self.wins.iter().filter(|w| w.desk == self.cur_desk).map(|w| w.id).collect();
        ids.sort();
        ids.iter().enumerate().map(|(i, &id)| (id, Rect::new(start + i as i32 * (w + 4), 3, w, PANEL_H - 6))).collect()
    }

    /// Alçak ekranlarda (800x600) menünün sonu taşmasın diye satırlar sıkışır.
    fn menu_item_h(&self) -> i32 {
        let seps = menu().iter().filter(|m| matches!(m, MenuItem::Sep)).count() as i32;
        let room = self.sh - PANEL_H - 6 - 12 - 6 - seps * MENU_SEP_H;
        (room / (menu().len() as i32 - seps)).clamp(20, MENU_ITEM_H)
    }

    fn menu_rect(&self) -> Rect {
        let item = self.menu_item_h();
        let h: i32 = menu().iter().map(|m| if matches!(m, MenuItem::Sep) { MENU_SEP_H } else { item }).sum();
        Rect::new(6, PANEL_H + 6, MENU_W, h + 12)
    }

    fn menu_item_rects(&self) -> Vec<Rect> {
        let m = self.menu_rect();
        let item = self.menu_item_h();
        let mut y = m.y + 6;
        menu().iter()
            .map(|it| {
                let h = if matches!(it, MenuItem::Sep) { MENU_SEP_H } else { item };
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
                let idx = idx.filter(|&i| !matches!(menu()[i], MenuItem::Sep));
                return Hit::Menu(idx);
            }
        }
        if let Some(i) = self.fs_top() {
            return Hit::Client(self.wins[i].id);
        }
        if y < PANEL_H {
            if self.menu_button_rect().contains(x, y) {
                return Hit::MenuButton;
            }
            for d in 0..DESKS {
                if self.pager_rect(d).contains(x, y) {
                    return Hit::Pager(d);
                }
            }
            if x >= self.sw - 12 - Font::Bold.width(&self.clock) - 12 - Font::Regular.width(&self.date) {
                return Hit::Clock;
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
            if !self.visible(w) {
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
        for i in 0..desk_icons().len() {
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
        self.last_input = now;
        if let Some(id) = self.mouse_owner()
            && self.drag.is_none()
        {
            self.grabbed_mouse(id, ev);
            return;
        }
        if ev.dx != 0 || ev.dy != 0 {
            self.prev_mouse = (self.mx, self.my);
            let accel = |d: i32| if d.abs() > 6 { d * 2 } else { d };
            let old = cursor_rect(self.mx, self.my);
            self.mx = (self.mx + accel(ev.dx)).clamp(0, self.sw - 1);
            self.my = (self.my + accel(ev.dy)).clamp(0, self.sh - 1);
            self.damage(old);
            self.damage(cursor_rect(self.mx, self.my));
            self.on_move();
        }
        if self.lock.is_some() {
            // Kilitliyken yalnızca parola kutusu (fare yok sayılır)
            self.buttons = ev.buttons;
            return;
        }
        if ev.wheel != 0 && self.capture.is_none() {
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

    /// Yakalanmış fare: imleç kıpırdamaz, her şey doğrudan pencereye gider.
    fn grabbed_mouse(&mut self, id: u32, ev: &InputEvent) {
        if (ev.dx != 0 || ev.dy != 0)
            && let Some(i) = self.index(id)
        {
            self.wins[i].app.mouse_rel(ev.dx, ev.dy);
        }
        if ev.wheel != 0 {
            self.send_mouse(id, MouseKind::Wheel(ev.wheel), 0, false);
        }
        let changed = ev.buttons ^ self.buttons;
        self.buttons = ev.buttons;
        for bit in [1u8, 2, 4] {
            if changed & bit != 0 {
                let kind = if ev.buttons & bit != 0 { MouseKind::Down } else { MouseKind::Up };
                self.send_mouse(id, kind, bit, false);
            }
        }
    }

    fn on_move(&mut self) {
        let (mx, my) = (self.mx, self.my);
        if let Some(c) = &mut self.capture {
            if c.selecting
                && let Some((x0, y0, x1, y1)) = c.sel
            {
                let old = sel_rect(x0, y0, x1, y1);
                c.sel = Some((x0, y0, mx, my));
                let new = sel_rect(x0, y0, mx, my);
                self.damage(old.inset(-2));
                self.damage(new.inset(-2));
            }
            return;
        }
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
                // Ekran kenarına değince yaslama önizlemesi
                let zone = if mx <= 1 {
                    Some(0)
                } else if mx >= self.sw - 2 {
                    Some(1)
                } else if my <= PANEL_H + 1 {
                    Some(2)
                } else {
                    None
                };
                let preview = zone.map(|z| (z, self.snap_rect(z).inset(6)));
                if preview != self.snap {
                    if let Some((_, old)) = self.snap {
                        self.damage(old.inset(-4));
                    }
                    if let Some((_, new)) = preview {
                        self.damage(new.inset(-4));
                    }
                    self.snap = preview;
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
                if self.dnd.is_some() {
                    // Sürüklenen etiket imleci izler
                    let (ox, oy) = self.prev_mouse;
                    self.damage(dnd_rect(ox, oy));
                    self.damage(dnd_rect(mx, my));
                }
                self.send_mouse(id, MouseKind::Move, 0, false);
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
            // Fareyi yakalamış pencere varken imleç menüyle belirir
            self.damage(cursor_rect(self.mx, self.my));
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
        match menu()[i] {
            MenuItem::Launch(_, _, k) => self.open(k),
            MenuItem::Quit(_, _, q) => self.quit = Some(q),
            MenuItem::Lock => self.lock_screen(),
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
        if self.capture.as_ref().is_some_and(|c| c.at == 0) {
            // Bölge seçimi: sol düğme başlatır, sağ düğme iptal eder
            if bit == 1 {
                let c = self.capture.as_mut().unwrap();
                c.selecting = true;
                c.sel = Some((mx, my, mx, my));
            } else {
                self.finish_capture(None);
            }
            return;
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
            Hit::Pager(d) => self.switch_desk(d),
            Hit::Clock => self.open(AppKind::Clock),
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
                    self.launch(desk_icons()[i].2);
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
            Hit::Menu(_) | Hit::Panel | Hit::Volume | Hit::Desktop => {}
        }
    }

    /// Sürüklenen nesneyi imlecin altındaki yere bırakır.
    fn drop_dnd(&mut self, d: Dnd) {
        self.damage(dnd_rect(self.mx, self.my));
        self.damage(dnd_rect(self.prev_mouse.0, self.prev_mouse.1));
        match self.hit(self.mx, self.my) {
            Hit::Client(t) | Hit::Title(t) if t != d.source => {
                self.raise(t);
                if let Some(i) = self.index(t) {
                    let c = self.wins[i].client();
                    let mut ctx = Ctx::default();
                    let (x, y) = (self.mx - c.x, self.my - c.y);
                    self.wins[i].app.dropped(x, y, &d.kind, &d.data, &mut ctx);
                    self.handle_actions(Some(t), ctx);
                }
            }
            Hit::Desktop | Hit::Icon(_) if d.kind == "dosya" => match program_for(&d.data) {
                Some(p) => self.spawn(p, &[d.data.as_str()]),
                None => {
                    if larp::fs::is_dir(&d.data) {
                        self.spawn("dosyalar", &[d.data.as_str()]);
                    }
                }
            },
            _ => {}
        }
    }

    fn on_up(&mut self, bit: u8) {
        if let Some(c) = &self.capture {
            if c.selecting
                && bit == 1
                && let Some((x0, y0, x1, y1)) = c.sel
            {
                let r = sel_rect(x0, y0, x1, y1);
                self.damage_all();
                if r.w >= 4 && r.h >= 4 {
                    self.save_capture(r);
                } else {
                    self.finish_capture(None);
                }
            }
            return;
        }
        if let Some(d) = self.dnd.take() {
            if let Some(Drag::App { id }) = self.drag.take() {
                self.send_mouse(id, MouseKind::Up, bit, false);
            }
            self.drop_dnd(d);
            return;
        }
        if let Some((zone, snap)) = self.snap.take() {
            self.damage(snap.inset(-4));
            if let Some(Drag::Move { id, .. }) = self.drag {
                self.drag = None;
                self.snap_to(id, zone);
                return;
            }
        }
        match self.drag.take() {
            Some(Drag::Button { id, which }) => {
                if self.hit(self.mx, self.my) == Hit::Button(id, which) {
                    match which {
                        0 => self.request_close(id),
                        1 => self.toggle_maximize(id),
                        _ => self.minimize(id),
                    }
                }
            }
            Some(Drag::App { id }) => self.send_mouse(id, MouseKind::Up, bit, false),
            _ => {}
        }
    }

    fn key(&mut self, ev: KeyEv) {
        self.last_input = larp::time::uptime_ms();
        if ev.code == key::LSUPER || ev.code == key::RSUPER {
            // Kilit ekranı ya da bölge seçimi sırasında bırakılsa bile izlenir
            self.super_held = ev.pressed;
        }
        if self.lock.is_some() {
            self.lock_key(&ev);
            return;
        }
        if self.capture.is_some() {
            if ev.pressed && ev.code == key::ESC {
                self.finish_capture(None);
            }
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
            // Ekran görüntüsü: PrintScreen (Alt ile etkin pencere)
            if ev.code == KEY_PRINT || ev.code == 0x54 {
                self.start_capture(if ev.alt() { 1 } else { 0 }, 0, None);
                return;
            }
            if self.super_held {
                let f = self.focused;
                match ev.code {
                    key::LEFT | key::RIGHT => {
                        if let Some(id) = f {
                            self.snap_to(id, if ev.code == key::LEFT { 0 } else { 1 });
                        }
                    }
                    key::UP => {
                        if let Some(id) = f {
                            self.snap_to(id, 2);
                        }
                    }
                    key::DOWN => {
                        if let Some(id) = f {
                            let win = self.index(id).map(|i| &self.wins[i]);
                            let snapped = win.is_some_and(|w| w.restore.is_some());
                            if win.is_some_and(|w| w.fs.is_some()) {
                                self.set_fullscreen(id, false);
                            } else if snapped {
                                self.unsnap(id);
                            } else {
                                self.minimize(id);
                            }
                        }
                    }
                    _ => {
                        let ch = ev.ch.map(|c| c.to_ascii_lowercase());
                        if ch == Some('l') {
                            self.lock_screen();
                        } else if ch == Some('f') {
                            if let Some(id) = f {
                                let on = self.index(id).is_some_and(|i| self.wins[i].fs.is_none());
                                self.set_fullscreen(id, on);
                            }
                        } else if let Some(d) = ev.ch.and_then(|c| c.to_digit(10)).filter(|d| (1..=DESKS as u32).contains(d)) {
                            self.switch_desk(d as u8 - 1);
                        }
                    }
                }
                return;
            }
            if ev.ctrl() && ev.alt() && (ev.code == key::LEFT || ev.code == key::RIGHT) {
                let d = if ev.code == key::LEFT {
                    self.cur_desk.checked_sub(1)
                } else {
                    Some(self.cur_desk + 1).filter(|&d| d < DESKS)
                };
                if let Some(d) = d {
                    if ev.shift() {
                        self.move_to_desk(d);
                    } else {
                        self.switch_desk(d);
                    }
                }
                return;
            }
            if ev.ctrl() && ev.alt() && ev.ctrl_letter() == Some('l') {
                self.lock_screen();
                return;
            }
            if ev.alt() && ev.code == key::TAB {
                self.cycle();
                return;
            }
            if ev.alt() && ev.code == key::F4 {
                if let Some(id) = self.focused {
                    self.request_close(id);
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
                let items: Vec<usize> = (0..menu().len()).filter(|&i| !matches!(menu()[i], MenuItem::Sep)).collect();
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
        let clock = if self.setting("saat_saniye") == Some("1") {
            alloc::format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second)
        } else {
            alloc::format!("{:02}:{:02}", t.hour, t.minute)
        };
        let date = alloc::format!("{} {} {}", t.day, &t.month_name()[..3.min(t.month_name().len())], short_day(t.weekday_name()));
        let mut stats = String::new();
        if let Ok(si) = larp::system::info() {
            let (b, tt) = (si.cpu_busy_ticks, si.cpu_total_ticks);
            let cpu = if self.cpu_prev.1 != 0 && tt > self.cpu_prev.1 {
                (b - self.cpu_prev.0) * 100 / (tt - self.cpu_prev.1)
            } else {
                0
            };
            self.cpu_prev = (b, tt);
            let mem = if si.total_memory > 0 { si.total_memory.saturating_sub(si.free_memory + si.cache_memory) * 100 / si.total_memory } else { 0 };
            stats = dil!(alloc::format!("İşlemci %{}   Bellek %{}" => "CPU {}%   Memory {}%", cpu.min(100), mem));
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
                self.damage(Rect::new(self.sw - STATUS_W, 0, STATUS_W, PANEL_H));
            }
        }
    }

    fn tick(&mut self) {
        self.update_status();
        reap();
        let now = larp::time::uptime_ms();
        // Kendiliğinden kilit (ayar: kilit_dk dakika, 0 kapalı)
        let idle_min = self.setting("kilit_dk").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        if idle_min > 0 && self.lock.is_none() && now.saturating_sub(self.last_input) >= idle_min * 60_000 {
            self.lock_screen();
        }
        if self.lock.is_some() {
            // Kilit ekranındaki saat
            self.damage_all();
        }
        // Pencere istemeden bekleyen bağlantılar bırakılır.
        self.pending.retain(|p| now - p.since < 10_000);
        let late: Vec<(u32, u64)> =
            self.wins.iter().filter(|w| w.close_deadline.is_some_and(|d| now >= d)).map(|w| (w.id, w.pid)).collect();
        for (id, pid) in late {
            if pid != 0 {
                let _ = process::kill(pid);
            }
            self.close(id);
        }
        if self.toast.as_ref().is_some_and(|t| now >= t.until) {
            let r = self.toast_rect();
            self.toast = None;
            self.damage(r);
        }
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
        let cur = self.cur_desk;
        let mut dmg = Vec::new();
        let mut panel = false;
        for w in self.wins.iter_mut() {
            let t = w.app.title();
            if t != w.title {
                w.title = t;
                dmg.push(w.title_bar());
                panel = true;
            }
            if w.minimized || w.desk != cur {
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
        if self.lock.is_some() {
            self.back.set_clip(r);
            self.draw_lock();
            self.fb.blit(&self.back.px, self.sw as usize, r.x as usize, r.y as usize, r.w as usize, r.h as usize);
            return;
        }
        let cursor = !self.hide_cursor && self.mouse_owner().is_none();
        if let Some(i) = self.fs_top()
            && self.wins[i].canvas.w == self.sw
            && self.wins[i].canvas.h == self.sh
        {
            // Tam ekran: altta kalan hiçbir şey görünmez. Üstte de bir şey
            // yoksa pencerenin tuvali doğrudan ekrana kopyalanır (ekran
            // görüntüsü alınırken değil: o `back` tuvalini okur).
            let src = &self.wins[i].canvas;
            let clean = !self.hide_cursor
                && !self.menu
                && self.toast.is_none()
                && self.dnd.is_none()
                && self.capture.is_none()
                && (!cursor || !cursor_rect(self.mx, self.my).intersects(&r));
            if clean {
                self.fb.blit(&src.px, self.sw as usize, r.x as usize, r.y as usize, r.w as usize, r.h as usize);
                return;
            }
            self.back.set_clip(r);
            self.back.blit(src, r.x, r.y, r);
            self.compose_overlays(r, cursor);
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
        let cur = self.cur_desk;
        for w in &self.wins {
            if w.minimized || w.desk != cur || !w.outer().intersects(&r) {
                continue;
            }
            draw_window(c, w, focused == Some(w.id), self.hover_btn == Some(w.id));
        }
        if let Some((_, sr)) = self.snap {
            c.round_rect_alpha(sr, 12, ACCENT, 50);
            c.round_rect_alpha(sr.inset(2), 10, WHITE, 18);
        }
        if self.panel_rect().intersects(&r) {
            self.draw_panel();
        }
        self.compose_overlays(r, cursor);
    }

    /// Pencerelerin üstünde duranlar (menü, bildirim, imleç) ve ekrana yazma
    fn compose_overlays(&mut self, r: Rect, cursor: bool) {
        if self.menu && self.menu_rect().inset(-SHADOW).intersects(&r) {
            self.draw_menu();
        }
        if self.toast.is_some() && self.toast_rect().inset(-SHADOW).intersects(&r) && !self.hide_cursor {
            self.draw_toast();
        }
        if let Some(d) = &self.dnd {
            let dr = dnd_rect(self.mx, self.my);
            let c = &mut self.back;
            c.round_rect_alpha(dr, 8, SURFACE_2, 230);
            icons::draw(c, gui::widgets::file_icon(&d.data), dr.x + 6, dr.y + 4, 20);
            c.text_fit(dr.x + 32, dr.y + 6, &d.label, TEXT, Font::Regular, dr.w - 40);
        }
        self.draw_capture_overlay();
        if cursor {
            if self.capture.as_ref().is_some_and(|c| c.at == 0) {
                draw_cross(&mut self.back, self.mx, self.my);
            } else {
                draw_cursor(&mut self.back, self.mx, self.my);
            }
        }
        self.fb.blit(&self.back.px, self.sw as usize, r.x as usize, r.y as usize, r.w as usize, r.h as usize);
    }

    fn toast_rect(&self) -> Rect {
        Rect::new(self.sw - TOAST_W - 12, PANEL_H + 12, TOAST_W, TOAST_H)
    }

    /// Ekranın sağ üstünde birkaç saniyelik bildirim gösterir.
    fn notify(&mut self, title: String, body: String) {
        let r = self.toast_rect();
        self.damage(r.inset(-SHADOW));
        self.toast = Some(Toast { title, body, until: larp::time::uptime_ms() + 5000 });
        sound("bildirim", false);
    }

    fn draw_toast(&mut self) {
        let r = self.toast_rect();
        let Some(t) = &self.toast else { return };
        let c = &mut self.back;
        shadow(c, r, RADIUS);
        c.round_rect(r, RADIUS, SURFACE_2);
        c.fill(Rect::new(r.x, r.y + 12, 3, r.h - 24), ACCENT);
        c.text_fit(r.x + 16, r.y + 12, &t.title, TEXT, Font::Bold, r.w - 28);
        c.text_fit(r.x + 16, r.y + 36, &t.body, TEXT_DIM, Font::Regular, r.w - 28);
    }

    // ───────────────────────── Uygulama bağlantıları ─────────────────────────

    fn accept(&mut self) {
        let Some(l) = &self.listener else { return };
        while let Ok(s) = l.try_accept() {
            self.pending.push(Pending::new(s, larp::time::uptime_ms()));
        }
    }

    /// Pencere isteği bekleyen bağlantıdan veri geldi.
    fn pending_readable(&mut self, i: usize) {
        match self.pending[i].readable() {
            Err(()) => {
                self.pending.remove(i);
            }
            Ok(None) => {}
            // Penceresiz istemci (`bildir`): bildirimi göster, bağlantıyı bırak
            Ok(Some(gui::proto::Msg::Notify { title, body })) => {
                self.pending.remove(i);
                self.notify(title, body);
            }
            Ok(Some(m)) => {
                let p = self.pending.remove(i);
                if let Some(r) = Remote::new(p, m, (self.sw, self.sh)) {
                    let pid = r.pid();
                    let id = self.add_window(Box::new(r));
                    if let Some(i) = self.index(id) {
                        self.wins[i].pid = pid;
                    }
                }
            }
        }
    }

    // ───────────────────────── Kilit ekranı ─────────────────────────

    fn lock_screen(&mut self) {
        if self.lock.is_some() {
            return;
        }
        self.set_menu(false);
        self.drag = None;
        self.dnd = None;
        let mut input = TextInput::new(dil!("Parola", "Password"));
        input.password = true;
        input.focused = true;
        self.lock = Some(LockScreen { input, msg: String::new() });
        self.damage_all();
    }

    fn lock_key(&mut self, ev: &KeyEv) {
        let Some(l) = &mut self.lock else { return };
        let mut ctx = Ctx::default();
        match l.input.key(ev, &mut ctx) {
            gui::widgets::InputEvent::Submit => {
                let pw = core::mem::take(&mut l.input.text);
                l.input.set_text("");
                l.msg = String::from(dil!("Denetleniyor…", "Checking…"));
                self.damage_all();
                self.present();
                if check_password(&pw) {
                    self.lock = None;
                } else if let Some(l) = &mut self.lock {
                    l.msg = String::from(dil!("Parola yanlış", "Wrong password"));
                }
            }
            gui::widgets::InputEvent::Cancel => {
                l.input.set_text("");
                l.msg.clear();
            }
            _ => {}
        }
        self.damage_all();
    }

    fn draw_lock(&mut self) {
        let (sw, sh) = (self.sw, self.sh);
        let c = &mut self.back;
        c.blit(&self.wall, 0, 0, Rect::new(0, 0, sw, sh));
        c.blend(Rect::new(0, 0, sw, sh), 0x05060c, 150);
        let t = larp::time::DateTime::now();
        let clock = alloc::format!("{:02}:{:02}", t.hour, t.minute);
        let big = Font::Px(gui::gfx::Style::Bold, 96);
        let cw = big.width(&clock);
        c.text((sw - cw) / 2, sh / 2 - 230, &clock, WHITE, big);
        let date = alloc::format!("{} {} {}", t.day, t.month_name(), t.weekday_name());
        let f = Font::Px(gui::gfx::Style::Regular, 22);
        let dw = f.width(&date);
        c.text((sw - dw) / 2, sh / 2 - 100, &date, TEXT, f);
        // Kullanıcı
        let name = larp::users::user_name(larp::users::uid());
        let (cx, cy) = (sw / 2, sh / 2 + 10);
        c.circle(cx, cy, 36, ACCENT_STRONG);
        let ini: String = name.chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_default();
        let iw = Font::LargeBold.width(&ini);
        c.text(cx - iw / 2, cy - Font::LargeBold.height() / 2, &ini, WHITE, Font::LargeBold);
        let nw = Font::Bold.width(&name);
        c.text(cx - nw / 2, cy + 46, &name, WHITE, Font::Bold);
        if let Some(l) = &mut self.lock {
            l.input.rect = Rect::new(cx - 140, cy + 80, 280, 38);
            l.input.paint(c);
            let (msg, col) = if l.msg.is_empty() {
                (dil!("Kilidi açmak için parolanızı yazıp Enter'a basın", "Type your password and press Enter to unlock"), MUTED)
            } else {
                (l.msg.as_str(), if l.msg.starts_with(dil!("Parola", "Password")) { RED } else { TEXT_DIM })
            };
            let mw = Font::Small.width(msg);
            c.text(cx - mw / 2, cy + 130, msg, col, Font::Small);
        }
    }

    // ───────────────────────── Ekran görüntüsü ─────────────────────────

    fn start_capture(&mut self, mode: u8, delay: u8, requester: Option<u32>) {
        if self.capture.is_some() {
            return;
        }
        self.set_menu(false);
        let now = larp::time::uptime_ms();
        // İsteyen pencere çekimde görünmesin
        if let Some(id) = requester {
            self.minimize(id);
        }
        let at = if mode == 2 && delay == 0 { 0 } else { now + delay as u64 * 1000 + if requester.is_some() { 300 } else { 0 } };
        self.capture = Some(Capture { mode, at, requester, sel: None, selecting: false });
        if mode == 2 && delay == 0 {
            self.damage_all();
        }
    }

    /// Zamanı gelen çekimi yapar (ana döngüden).
    fn capture_due(&mut self, now: u64) {
        let Some(c) = &self.capture else { return };
        if c.at == 0 || now < c.at {
            return;
        }
        match c.mode {
            0 => {
                let r = self.screen();
                self.save_capture(r);
            }
            1 => {
                let r = self.focused.and_then(|id| self.index(id)).map(|i| self.wins[i].rect).unwrap_or(self.screen());
                self.save_capture(r);
            }
            _ => {
                // Gecikmeli bölge seçimi: şimdi seçim kipine geç
                if let Some(c) = &mut self.capture {
                    c.at = 0;
                }
                self.damage_all();
            }
        }
    }

    /// Ekranın `r` bölgesini (imleçsiz) PNG olarak kaydeder.
    fn save_capture(&mut self, r: Rect) {
        let r = r.intersect(&self.screen());
        // Seçim katmanı ve imleç olmadan yeniden oluştur
        let cap = self.capture.take();
        self.hide_cursor = true;
        self.compose(self.screen());
        self.hide_cursor = false;
        self.capture = cap;
        let img = Image::from_canvas(&self.back, r);
        let png = image::encode_png(&img);
        let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
        let dir = alloc::format!("{home}/Resimler");
        let _ = larp::fs::create_dir_all(&dir);
        let t = larp::time::DateTime::now();
        let name = alloc::format!(
            "ekran-{:04}{:02}{:02}-{:02}{:02}{:02}.png",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
        let path = larp::fs::join(&dir, &name);
        match larp::fs::write(&path, &png) {
            Ok(()) => {
                sound("deklansor", false);
                self.notify(String::from(dil!("Ekran görüntüsü kaydedildi", "Screenshot saved")), alloc::format!("Resimler/{name}"));
                self.finish_capture(Some(path));
            }
            Err(e) => {
                self.notify(String::from(dil!("Ekran görüntüsü kaydedilemedi", "Could not save the screenshot")), alloc::format!("{e}"));
                self.finish_capture(None);
            }
        }
    }

    fn finish_capture(&mut self, path: Option<String>) {
        let Some(c) = self.capture.take() else { return };
        self.damage_all();
        if let Some(id) = c.requester
            && let Some(i) = self.index(id)
        {
            let mut ctx = Ctx::default();
            self.wins[i].app.captured(path.as_deref(), &mut ctx);
            self.handle_actions(Some(id), ctx);
            self.raise(id);
        }
    }

    fn draw_capture_overlay(&mut self) {
        let Some(c) = &self.capture else { return };
        if c.at != 0 {
            return;
        }
        let scr = Rect::new(0, 0, self.sw, self.sh);
        let b = &mut self.back;
        match c.sel {
            Some((x0, y0, x1, y1)) => {
                let r = sel_rect(x0, y0, x1, y1);
                // Seçim dışını karart
                for part in [
                    Rect::new(0, 0, self.sw, r.y),
                    Rect::new(0, r.bottom(), self.sw, self.sh - r.bottom()),
                    Rect::new(0, r.y, r.x, r.h),
                    Rect::new(r.right(), r.y, self.sw - r.right(), r.h),
                ] {
                    b.blend(part, 0x000000, 120);
                }
                b.outline(r, ACCENT);
                let t = alloc::format!("{} × {}", r.w, r.h);
                let tw = Font::Small.width(&t);
                b.round_rect(Rect::new(r.x, (r.bottom() + 4).min(self.sh - 22), tw + 12, 20), 5, SURFACE_2);
                b.text(r.x + 6, (r.bottom() + 6).min(self.sh - 20), &t, TEXT, Font::Small);
            }
            None => {
                b.blend(scr, 0x000000, 100);
                let msg = dil!("Kaydedilecek bölgeyi fareyle seçin — Esc ya da sağ tık iptal eder", "Drag to select the area to save — Esc or right-click cancels");
                let w = Font::Regular.width(msg) + 32;
                let r = Rect::new((self.sw - w) / 2, PANEL_H + 40, w, 40);
                b.round_rect(r, 10, SURFACE_2);
                b.text(r.x + 16, r.y + 11, msg, TEXT, Font::Regular);
            }
        }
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
            c.round_rect(mb, 6, SELECTION);
        }
        icons::logo(c, mb.x + 12, mb.y + 4, 4);
        let fh = Font::Regular.height();
        c.text(mb.x + 32, mb.y + (mb.h - fh) / 2, "Larp", TEXT, Font::Regular);
        c.text(mb.x + 70, mb.y + (mb.h - fh) / 2, "▾", MUTED, Font::Regular);
        // Sanal masaüstleri
        for d in 0..DESKS {
            let r = Rect::new(100 + d as i32 * 24, 6, 20, PANEL_H - 12);
            let used = self.wins.iter().any(|w| w.desk == d);
            let cur = d == self.cur_desk;
            c.round_rect(r, 5, if cur { ACCENT } else if used { HOVER } else { SURFACE });
            let t = alloc::format!("{}", d + 1);
            let sf = Font::SmallBold;
            let tw = sf.width(&t);
            c.text(r.x + (r.w - tw) / 2, r.y + (r.h - sf.height()) / 2, &t, if cur { PANEL_BG } else { TEXT_DIM }, sf);
        }
        // Görev düğmeleri
        for (id, r) in tasks {
            let Some(w) = self.wins.iter().find(|w| w.id == id) else { continue };
            let focused = self.focused == Some(id);
            let bg = if focused { SURFACE_2 } else { SURFACE };
            c.round_rect(r, 6, bg);
            if focused {
                c.fill(Rect::new(r.x + 8, r.bottom() - 2, r.w - 16, 2), ACCENT);
            }
            icons::draw(c, w.app.icon(), r.x + 6, r.y + 3, 20);
            let color = if w.minimized { MUTED } else { TEXT };
            c.text_fit(r.x + 30, r.y + (r.h - Font::Regular.height()) / 2, &w.title, color, Font::Regular, r.w - 36);
        }
        // Sağ: durum ve saat
        let cw = Font::Regular.width(&self.clock);
        let x_clock = self.sw - 12 - cw;
        let ty = (PANEL_H - Font::Regular.height()) / 2;
        c.text(x_clock, ty, &self.clock, TEXT, Font::Regular);
        let dw = Font::Regular.width(&self.date);
        c.text(x_clock - 12 - dw, ty, &self.date, TEXT_DIM, Font::Regular);
        let sw_ = Font::Regular.width(&self.stats);
        let mut x_stats = x_clock - 12 - dw - 20 - sw_;
        if self.dsp.is_some() {
            let vr = vol_rect_at(x_clock - 12 - dw);
            draw_speaker(c, vr, self.vol, self.unmute_to.is_some());
            x_stats = vr.x - 14 - sw_;
        }
        c.text(x_stats, ty, &self.stats, MUTED, Font::Regular);
    }

    fn vol_rect(&self) -> Rect {
        let cw = Font::Regular.width(&self.clock);
        let dw = Font::Regular.width(&self.date);
        vol_rect_at(self.sw - 12 - cw - 12 - dw)
    }

    fn set_volume(&mut self, v: i32) {
        let v = v.clamp(0, 100) as u32;
        if let Some(d) = &self.dsp {
            let _ = d.set_volume(v);
        }
        self.vol = v;
        self.unmute_to = None;
        self.damage(Rect::new(self.sw - STATUS_W, 0, STATUS_W, PANEL_H));
    }

    fn toggle_mute(&mut self) {
        match self.unmute_to.take() {
            Some(v) => self.set_volume(v as i32),
            None => {
                let old = self.vol.max(10);
                self.set_volume(0);
                self.unmute_to = Some(old);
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
        for (i, (it, r)) in menu().iter().zip(items.iter()).enumerate() {
            match *it {
                MenuItem::Sep => c.hline(r.x + 8, r.y + r.h / 2, r.w - 16, HAIRLINE),
                MenuItem::Launch(..) | MenuItem::Quit(..) | MenuItem::Lock => {
                    let (icon, label) = match *it {
                        MenuItem::Launch(i, l, _) | MenuItem::Quit(i, l, _) => (i, l),
                        _ => (Icon::Lock, dil!("Ekranı kilitle", "Lock screen")),
                    };
                    if self.menu_hover == Some(i) {
                        c.round_rect(*r, 8, SELECTION);
                    }
                    icons::draw(c, icon, r.x + 8, r.y + (r.h - 22) / 2, 22);
                    c.text(r.x + 40, r.y + (r.h - Font::Regular.height()) / 2, label, TEXT, Font::Regular);
                }
            }
        }
    }
}

// ───────────────────────────── Çizim yardımcıları ─────────────────────────────

fn short_day(name: &str) -> &str {
    let end = name.char_indices().nth(3).map(|(i, _)| i).unwrap_or(name.len());
    &name[..end]
}

fn cursor_rect(x: i32, y: i32) -> Rect {
    // Artı imleci için sol üstten de pay
    Rect::new(x - 11, y - 11, 24, 31)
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
        c.text_fit(r.x + 38, r.y + (TITLE_H - Font::Regular.height()) / 2, &w.title, tc, Font::Regular, r.w - 38 - 90);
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
    let per_col = ((sh - PANEL_H - 20) / 96).max(1) as usize;
    let col = (i / per_col) as i32;
    // Etiketler 16 karaktere sığsın diye hücre geniş tutulur.
    let row = (i % per_col) as i32;
    Rect::new(10 + col * 118, PANEL_H + 18 + row * 96, 112, 88)
}

/// Masaüstü simgelerini duvar kâğıdının üstüne işler.
fn draw_desk_icons(c: &mut Canvas, h: i32) {
    for (i, (icon, label, _)) in desk_icons().iter().enumerate() {
        let cell = icon_cell(i, h);
        icons::draw(c, *icon, cell.x + (cell.w - 48) / 2, cell.y + 6, 48);
        icons::label(c, Rect::new(cell.x, cell.y + 58, cell.w, 22), label, WHITE);
    }
}

// ───────────────────────────── Ayarlar, yardımcılar ─────────────────────────────

fn config_path() -> String {
    let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
    alloc::format!("{home}/.config/masa.conf")
}

/// Klavye düzenini uygular ("tr" ya da "us")
fn apply_keyboard(v: &str) {
    let l = match v {
        "us" => 1,
        "tr" => 0,
        _ => return,
    };
    let _ = larp::tty::set_keyboard_layout_global(l);
}

fn load_config() -> Vec<(String, String)> {
    let Ok(text) = larp::fs::read_to_string(&config_path()) else { return Vec::new() };
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('=').map(|(k, v)| (String::from(k.trim()), String::from(v.trim()))))
        .collect()
}

fn save_config(cfg: &[(String, String)]) {
    let path = config_path();
    if let Some(i) = path.rfind('/') {
        let _ = larp::fs::create_dir_all(&path[..i]);
    }
    let mut s = String::from("# Larp masaüstü ayarları (Ayarlar uygulaması yazar)\n");
    for (k, v) in cfg {
        s.push_str(&alloc::format!("{k}={v}\n"));
    }
    let _ = larp::fs::write(&path, s.as_bytes());
}

/// Kullanıcının parolasını setuid yardımcıyla (`kilitac`) denetler.
fn check_password(pw: &str) -> bool {
    let Ok((r, w)) = larp::fs::pipe() else { return false };
    let child = process::Command::new("/bin/kilitac").fd(0, r.fd()).spawn();
    drop(r);
    let Ok(child) = child else { return false };
    let _ = w.write_all(pw.as_bytes());
    let _ = w.write_all(b"\n");
    drop(w);
    matches!(child.wait(), Ok(0))
}

fn dnd_rect(x: i32, y: i32) -> Rect {
    Rect::new(x + 14, y + 14, 200, 28)
}

fn sel_rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
    Rect::new(x0.min(x1), y0.min(y1), (x0 - x1).abs() + 1, (y0 - y1).abs() + 1)
}

/// Bölge seçimindeki artı imleci
fn draw_cross(c: &mut Canvas, x: i32, y: i32) {
    c.fill(Rect::new(x - 10, y, 21, 1), WHITE);
    c.fill(Rect::new(x, y - 10, 1, 21), WHITE);
    c.fill(Rect::new(x - 10, y + 1, 21, 1), PANEL_BG);
    c.fill(Rect::new(x + 1, y - 10, 1, 21), PANEL_BG);
}

// ───────────────────────────── Ana döngü ─────────────────────────────

fn main() -> i32 {
    let fb = match Framebuffer::open() {
        Ok(fb) => fb,
        Err(e) => {
            dil!(eprintln!("masa: ekran açılamadı: {}" => "masa: could not open the display: {}", e.describe()));
            return 1;
        }
    };
    if fb.info.bpp < 24 {
        dil!(eprintln!("masa: desteklenmeyen ekran biçimi ({} bit)" => "masa: unsupported display format ({} bits)", fb.info.bpp));
        return 1;
    }
    let input = match Input::grab() {
        Ok(i) => i,
        Err(e) => {
            dil!(eprintln!("masa: klavye/fare devralınamadı: {} (masaüstü zaten açık mı?)" => "masa: could not take over the keyboard and mouse: {} (is the desktop already running?)", e.describe()));
            return 1;
        }
    };
    let _ = larp::env::set_current_dir("/home/larp");
    let _ = larp::tty::set_console_active(false);

    let listener = match larp::local::Listener::bind(gui::proto::SOCKET) {
        Ok(l) => l,
        Err(e) => {
            dil!(eprintln!("masa: pencere soketi açılamadı: {} (masaüstü zaten açık mı?)" => "masa: could not open the window socket: {} (is the desktop already running?)", e.describe()));
            return 1;
        }
    };
    let mut desk = Desk::new(fb);
    desk.listener = Some(listener);
    sound("acilis", false);
    desk.present();

    let mut events = [InputEvent::default(); 64];
    let mut last_tick = larp::time::uptime_ms();
    while desk.quit.is_none() {
        // Beklenecek tanımlayıcılar: giriş aygıtı + uygulamalarınki
        let lfd = desk.listener.as_ref().map_or(0, |l| l.fd());
        let mut fds: Vec<PollFd> = alloc::vec![
            PollFd { fd: input.fd() as i32, events: POLL_IN, revents: 0 },
            PollFd { fd: lfd as i32, events: POLL_IN, revents: 0 },
        ];
        let npending = desk.pending.len();
        for p in &desk.pending {
            fds.push(PollFd { fd: p.s.fd() as i32, events: POLL_IN, revents: 0 });
        }
        let mut owners: Vec<u32> = Vec::new();
        for w in &desk.wins {
            if let Some(fd) = w.app.poll_fd() {
                fds.push(PollFd { fd: fd as i32, events: POLL_IN, revents: 0 });
                owners.push(w.id);
            }
        }
        let now = larp::time::uptime_ms();
        let mut timeout = 1000u64.saturating_sub(now - last_tick).max(1);
        if let Some(c) = &desk.capture
            && c.at != 0
        {
            timeout = timeout.min(c.at.saturating_sub(now).max(1));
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
        if fds[1].revents & POLL_IN != 0 {
            desk.accept();
        }
        // Bekleyen bağlantılar (sondan başa: işlenen listeden çıkar)
        for k in (0..npending).rev() {
            if fds[2 + k].revents & (POLL_IN | POLL_HUP) != 0 {
                desk.pending_readable(k);
            }
        }
        for (pf, id) in fds[2 + npending..].iter().zip(owners) {
            if pf.revents & (POLL_IN | POLL_HUP) != 0
                && let Some(i) = desk.index(id)
            {
                let mut ctx = Ctx::default();
                desk.wins[i].app.readable(&mut ctx);
                // Kapat isteğinden sonra ses verdi: donmamış, "kaydedilsin mi?"
                // gibi bir soru soruyor olabilir; zorla kapatılmaz.
                desk.wins[i].close_deadline = None;
                desk.handle_actions(Some(id), ctx);
            }
        }
        let now = larp::time::uptime_ms();
        if now - last_tick >= 1000 {
            last_tick = now;
            desk.tick();
        }
        desk.capture_due(now);
        desk.paint_apps();
        desk.present();
        for w in desk.wins.iter_mut() {
            w.app.presented();
        }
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
        Quit::Logout => {}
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
