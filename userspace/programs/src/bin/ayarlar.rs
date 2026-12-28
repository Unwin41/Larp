//! Ayarlar: masaüstü ve sistem ayarları.
//!
//! Sayfalar: Görünüm (duvar kâğıdı), Ses, Klavye, Saat ve Tarih (saat
//! dilimi), Ağ (arayüz bilgileri), Ekran ve Kilit, Sistem (makine adı,
//! donanım özeti, parola). Masaüstü ayarları `masa`'ya
//! [`Action::Setting`] ile gönderilir ve orada `~/.config/masa.conf`'a
//! yazılır; saat dilimi ve makine adı `sistemayar` yardımcısıyla değişir.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, human, key};
use gui::gfx::{Canvas, Font, Rect, Style};
use gui::icons::{self, Icon};
use gui::image::{self, Image};
use gui::theme::*;
use gui::widgets::{
    Button, DialogEvent, FileDialog, FileMode, InputEvent, ListEvent, ListItem, ListView, Slider, Switch, Tabs,
    TextInput,
};

const SIDE_W: i32 = 210;
const PAD: i32 = 28;
const THUMB_W: i32 = 176;
const THUMB_H: i32 = 110;
const IMG_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "bmp"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Appearance,
    Sound,
    Keyboard,
    Time,
    Network,
    Display,
    System,
}

const PAGES: [(Page, &str, Icon); 7] = [
    (Page::Appearance, "Görünüm", Icon::Image),
    (Page::Sound, "Ses", Icon::Audio),
    (Page::Keyboard, "Klavye", Icon::Keyboard),
    (Page::Time, "Saat ve Tarih", Icon::Clock),
    (Page::Network, "Ağ", Icon::Network),
    (Page::Display, "Ekran ve Kilit", Icon::Lock),
    (Page::System, "Sistem", Icon::About),
];

/// Saat dilimleri: (değer, gösterilen ad)
const ZONES: [(&str, &str); 18] = [
    ("UTC-10", "Honolulu"),
    ("UTC-8", "Los Angeles, Vancouver"),
    ("UTC-6", "Meksiko, Chicago (kış)"),
    ("UTC-5", "New York, Toronto (kış)"),
    ("UTC-3", "São Paulo, Buenos Aires"),
    ("UTC", "Londra (kış), Reykjavik"),
    ("UTC+1", "Berlin, Paris, Roma (kış)"),
    ("UTC+2", "Atina, Kahire, Kiev (kış)"),
    ("UTC+3", "İstanbul, Moskova, Riyad"),
    ("UTC+3:30", "Tahran"),
    ("UTC+4", "Bakü, Dubai, Tiflis"),
    ("UTC+5", "Taşkent, Karaçi"),
    ("UTC+5:30", "Yeni Delhi"),
    ("UTC+7", "Bangkok, Cakarta"),
    ("UTC+8", "Pekin, Singapur"),
    ("UTC+9", "Tokyo, Seul"),
    ("UTC+10", "Sidney (kış)"),
    ("UTC+12", "Auckland (kış)"),
];

/// Kilit süresi seçenekleri (dakika; 0 kapalı)
const LOCK_MINS: [u32; 6] = [0, 1, 5, 10, 15, 30];

struct Wallpaper {
    path: String,
    name: String,
    thumb: Option<Image>,
    failed: bool,
    rect: Rect,
}

struct Settings {
    page: Page,
    side: ListView,
    /// masa'dan gelen ayarlar
    conf: Vec<(String, String)>,
    asked: bool,
    // Görünüm
    walls: Vec<Wallpaper>,
    wall_scroll: i32,
    b_pick: Button,
    dialog: Option<FileDialog>,
    // Ses
    volume: Slider,
    vol_drag: bool,
    sys_sounds: Switch,
    b_test: Button,
    // Klavye
    kb_rects: [Rect; 2],
    kb_hover: Option<usize>,
    kb_test: TextInput,
    // Saat
    zones: ListView,
    /// Klavye odağı saat dilimi listesinde mi (Tab ile değişir)
    zones_focus: bool,
    seconds: Switch,
    // Ağ (eth0)
    net_mode: Tabs,
    /// Adres/önek, ağ geçidi, DNS
    net_in: [TextInput; 3],
    b_net: Button,
    /// Tab ile dolaşılan alan: 0 kip, 1–3 metin kutuları
    net_focus: Option<usize>,
    // Ekran ve kilit
    lock_tabs: Tabs,
    // Sistem
    host: TextInput,
    b_host: Button,
    b_passwd: Button,
    /// Durum iletisi (sayfa, metin, hata mı)
    msg: Option<(Page, String, bool)>,
    /// Çalan ses süreçleri (toplanacak)
    children: Vec<u64>,
    w: i32,
    h: i32,
    dirty: bool,
    focused: bool,
}

/// Programı çalıştırır, hata çıktısını yakalar.
fn run(path: &str, args: &[&str]) -> Result<String, String> {
    let (r_out, w_out) = larp::fs::pipe().map_err(|e| e.describe().to_string())?;
    let (r_err, w_err) = larp::fs::pipe().map_err(|e| e.describe().to_string())?;
    let child = larp::process::Command::new(path)
        .args(args.iter().copied())
        .fd(1, w_out.fd() as usize)
        .fd(2, w_err.fd() as usize)
        .spawn()
        .map_err(|e| format!("{path} başlatılamadı: {}", e.describe()))?;
    drop(w_out);
    drop(w_err);
    let read_all = |f: &larp::fs::File| {
        let mut v = Vec::new();
        let mut buf = [0u8; 512];
        while let Ok(n) = f.read(&mut buf) {
            if n == 0 {
                break;
            }
            v.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&v).trim().to_string()
    };
    let out = read_all(&r_out);
    let err = read_all(&r_err);
    match child.wait() {
        Ok(0) => Ok(out),
        _ => Err(if err.is_empty() { String::from("işlem başarısız") } else { err }),
    }
}

fn prefix_len(mask: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*mask).count_ones()
}

impl Settings {
    fn new() -> Settings {
        let mut side = ListView::new();
        side.row_h = 40;
        side.bg = SURFACE;
        side.set_items(PAGES.iter().map(|(_, n, i)| ListItem::new(n).icon(*i)).collect());
        side.select(Some(0));
        side.focused = true;
        let mut zones = ListView::new();
        zones.row_h = 34;
        zones.bg = SURFACE;
        zones.set_items(ZONES.iter().map(|(v, n)| ListItem::new(n).detail(v)).collect());
        let mut host = TextInput::new("makine adı");
        host.set_text(larp::fs::read_to_string("/etc/hostname").unwrap_or_default().trim());
        let mut s = Settings {
            page: Page::Appearance,
            side,
            conf: Vec::new(),
            asked: false,
            walls: Vec::new(),
            wall_scroll: 0,
            b_pick: Button::new("Başka bir resim seç…").with_icon(Icon::Folder),
            dialog: None,
            volume: Slider::new(0, 100, 80),
            vol_drag: false,
            sys_sounds: Switch::new(true),
            b_test: Button::new("Sesi dene").with_icon(Icon::Audio),
            kb_rects: [Rect::default(); 2],
            kb_hover: None,
            kb_test: TextInput::new("Denemek için buraya yazın: ğüşıöç"),
            zones,
            zones_focus: false,
            seconds: Switch::new(false),
            net_mode: Tabs::new(&["DHCP (otomatik)", "Elle"]),
            net_in: [TextInput::new("192.168.1.20/24"), TextInput::new("isteğe bağlı"), TextInput::new("isteğe bağlı")],
            b_net: Button::new("Uygula").accent(),
            net_focus: None,
            lock_tabs: Tabs::new(&["Kapalı", "1 dk", "5 dk", "10 dk", "15 dk", "30 dk"]),
            host,
            b_host: Button::new("Kaydet").accent(),
            b_passwd: Button::new("Parolayı değiştir…").with_icon(Icon::Lock),
            msg: None,
            children: Vec::new(),
            w: 0,
            h: 0,
            dirty: true,
            focused: true,
        };
        s.scan_walls();
        s.select_current_zone();
        s
    }

    fn get(&self, k: &str) -> Option<&str> {
        self.conf.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }

    fn set(&mut self, k: &str, v: &str, ctx: &mut Ctx) {
        match self.conf.iter_mut().find(|(a, _)| a == k) {
            Some(e) => e.1 = v.to_string(),
            None => self.conf.push((k.to_string(), v.to_string())),
        }
        ctx.actions.push(Action::Setting { key: k.to_string(), value: v.to_string() });
        self.dirty = true;
    }

    fn scan_walls(&mut self) {
        self.walls.clear();
        self.walls.push(Wallpaper {
            path: String::from("larp"),
            name: String::from("Larp (varsayılan)"),
            thumb: None,
            failed: false,
            rect: Rect::default(),
        });
        let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
        // Duvar kâğıtlarının görünen adları: /usr/share/duvar/adlar ("dosya=Ad")
        let names = larp::fs::read_to_string("/usr/share/duvar/adlar").unwrap_or_default();
        for dir in [String::from("/usr/share/duvar"), format!("{home}/Resimler")] {
            let Ok(mut list) = larp::fs::read_dir(&dir) else { continue };
            list.sort_by(|a, b| a.name.cmp(&b.name));
            for e in list {
                let ext = e.name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
                if e.name.starts_with('.') || !IMG_EXTS.contains(&ext.as_str()) {
                    continue;
                }
                let stem = e.name.rsplit_once('.').map(|(a, _)| a).unwrap_or(&e.name);
                let known = names
                    .lines()
                    .filter_map(|l| l.split_once('='))
                    .find(|(f, _)| f.trim() == e.name)
                    .map(|(_, n)| n.trim().to_string());
                let name: String = if let Some(n) = known {
                    n
                } else {
                    stem
                    .replace(['-', '_'], " ")
                    .split(' ')
                    .filter(|w| !w.is_empty())
                    .map(|w| {
                        let mut cs = w.chars();
                        match cs.next() {
                            Some(f) => f.to_uppercase().chain(cs).collect::<String>(),
                            None => String::new(),
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
                };
                self.walls.push(Wallpaper {
                    path: larp::fs::join(&dir, &e.name),
                    name,
                    thumb: None,
                    failed: false,
                    rect: Rect::default(),
                });
            }
        }
    }

    /// Henüz yüklenmemiş bir küçük resim var mı
    fn thumbs_pending(&self) -> bool {
        self.page == Page::Appearance && self.walls.iter().any(|w| w.thumb.is_none() && !w.failed)
    }

    fn load_next_thumb(&mut self) {
        let Some(w) = self.walls.iter_mut().find(|w| w.thumb.is_none() && !w.failed) else { return };
        if w.path == "larp" {
            // Varsayılan duvar kâğıdı küçük boyutta çizilip küçültülür
            let (bw, bh) = (THUMB_W * 4, THUMB_H * 4);
            let c = gui::theme::default_wallpaper(bw, bh);
            w.thumb = Some(Image::from_canvas(&c, Rect::new(0, 0, bw, bh)).scaled(THUMB_W, THUMB_H));
        } else {
            match image::load(&w.path) {
                Ok(img) => w.thumb = Some(img.cover(THUMB_W, THUMB_H)),
                Err(_) => w.failed = true,
            }
        }
        self.dirty = true;
    }

    fn select_current_zone(&mut self) {
        let off = larp::time::tz_offset();
        let i = ZONES.iter().position(|(v, _)| larp::time::parse_tz(v) == Some(off));
        self.zones.select(i);
        if let Some(i) = i {
            self.zones.reveal(i);
        }
    }

    fn content(&self) -> Rect {
        Rect::new(SIDE_W, 0, self.w - SIDE_W, self.h)
    }

    fn set_page(&mut self, p: Page) {
        if self.page != p {
            self.page = p;
            self.wall_scroll = 0;
            self.kb_test.focused = false;
            self.host.focused = false;
            self.zones_focus = false;
            self.zones.focused = false;
            self.side.focused = true;
            self.focus_net(None);
            self.dirty = true;
            if p == Page::Network {
                self.load_net();
            }
            if p == Page::Time {
                self.select_current_zone();
            }
        }
    }

    fn message(&mut self, text: String, error: bool) {
        self.msg = Some((self.page, text, error));
        self.dirty = true;
    }

    fn apply_conf(&mut self) {
        if let Some(v) = self.get("ses").and_then(|v| v.parse::<i32>().ok()) {
            self.volume.value = v.clamp(0, 100);
        }
        self.sys_sounds.on = self.get("sistem_sesleri") != Some("0");
        self.seconds.on = self.get("saat_saniye") == Some("1");
        let lock: u32 = self.get("kilit_dk").and_then(|v| v.parse().ok()).unwrap_or(0);
        self.lock_tabs.current = LOCK_MINS.iter().position(|&m| m == lock).unwrap_or(0);
        self.dirty = true;
    }

    fn set_zone(&mut self, i: usize) {
        let (v, n) = ZONES[i];
        match run("/bin/sistemayar", &["saatdilimi", v]) {
            Ok(_) => self.message(format!("Saat dilimi: {v} ({n})"), false),
            Err(e) => {
                self.message(e, true);
                self.select_current_zone();
            }
        }
    }

    fn save_host(&mut self) {
        let name = self.host.text.trim().to_string();
        match run("/bin/sistemayar", &["makineadi", &name]) {
            Ok(_) => self.message(format!("Makine adı “{name}” olarak kaydedildi. Yeni terminallerde görünür."), false),
            Err(e) => self.message(e, true),
        }
    }

    /// Ağ alanlarının ilk değerleri: /etc/ag'de eth0 için elle ayar varsa o,
    /// yoksa arayüzün şu anki (DHCP) adresi.
    fn load_net(&mut self) {
        use larp::net::{IfaceConf, fmt_ip};
        let saved = larp::fs::read_to_string("/etc/ag").unwrap_or_default().lines().find_map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            IfaceConf::parse(&words).ok().filter(|c| c.index == 0 && c.fixed.is_some())
        });
        self.net_mode.current = saved.is_some() as usize;
        let fixed = saved.and_then(|c| c.fixed).or_else(|| {
            let i = larp::net::interface(0).ok().filter(|i| i.ip != [0; 4])?;
            Some((i.ip, prefix_len(&i.netmask), i.gateway, i.dns))
        });
        if let Some((ip, bits, gw, dns)) = fixed {
            let opt = |a: [u8; 4]| if a == [0; 4] { String::new() } else { fmt_ip(&a) };
            self.net_in[0].set_text(&format!("{}/{bits}", fmt_ip(&ip)));
            self.net_in[1].set_text(&opt(gw));
            self.net_in[2].set_text(&opt(dns));
        }
    }

    fn focus_net(&mut self, f: Option<usize>) {
        self.net_focus = f;
        for (i, t) in self.net_in.iter_mut().enumerate() {
            t.focused = f == Some(i + 1);
        }
        if f.is_some() {
            self.side.focused = false;
        }
        self.dirty = true;
    }

    fn save_net(&mut self) {
        let mut args: Vec<&str> = Vec::from(["ag", "eth0"]);
        if self.net_mode.current == 0 {
            args.push("dhcp");
        } else {
            args.push(self.net_in[0].text.trim());
            for (k, t) in [("gw", &self.net_in[1]), ("dns", &self.net_in[2])] {
                if !t.text.trim().is_empty() {
                    args.extend([k, t.text.trim()]);
                }
            }
        }
        match run("/bin/sistemayar", &args) {
            Ok(_) if self.net_mode.current == 0 => self.message(String::from("Adres DHCP ile yeniden isteniyor."), false),
            Ok(s) => self.message(format!("Uygulandı: {s}"), false),
            Err(e) => self.message(e, true),
        }
    }

    // ───────────────────────── Çizim ─────────────────────────

    fn header(c: &mut Canvas, r: Rect, title: &str, sub: &str) -> i32 {
        c.text(r.x + PAD, r.y + 22, title, WHITE, Font::LargeBold);
        let y = r.y + 22 + Font::LargeBold.height() + 4;
        c.text(r.x + PAD, y, sub, TEXT_DIM, Font::Regular);
        y + Font::Regular.height() + 22
    }

    fn row_label(c: &mut Canvas, x: i32, y: i32, h: i32, title: &str, sub: &str) {
        let fh = Font::Regular.height();
        if sub.is_empty() {
            c.text(x, y + (h - fh) / 2, title, TEXT, Font::Regular);
        } else {
            let sh = Font::Small.height();
            let top = y + (h - fh - sh - 2) / 2;
            c.text(x, top, title, TEXT, Font::Regular);
            c.text(x, top + fh + 2, sub, MUTED, Font::Small);
        }
    }

    fn paint_message(&self, c: &mut Canvas, r: Rect) {
        if let Some((p, text, err)) = &self.msg
            && *p == self.page
        {
            let h = 38;
            let m = Rect::new(r.x + PAD, r.bottom() - h - 18, r.w - 2 * PAD, h);
            c.round_rect(m, 8, if *err { 0x3a2030 } else { 0x1f3326 });
            c.circle(m.x + 18, m.y + h / 2, 5, if *err { RED } else { GREEN });
            c.text_fit(m.x + 32, m.y + (h - Font::Regular.height()) / 2, text, TEXT, Font::Regular, m.w - 44);
        }
    }

    fn paint_appearance(&mut self, c: &mut Canvas, r: Rect) {
        let y0 = Self::header(c, r, "Görünüm", "Masaüstü duvar kâğıdını seçin.");
        let cur = self.get("duvar").unwrap_or("larp").to_string();
        let cols = ((r.w - 2 * PAD + 16) / (THUMB_W + 16)).max(1);
        let area = Rect::new(r.x, y0, r.w, r.h - y0 - 70);
        c.set_clip(area);
        let cell_h = THUMB_H + 36;
        for (i, w) in self.walls.iter_mut().enumerate() {
            let col = i as i32 % cols;
            let row = i as i32 / cols;
            let x = r.x + PAD + col * (THUMB_W + 16);
            let y = y0 + row * cell_h - self.wall_scroll;
            let tr = Rect::new(x, y, THUMB_W, THUMB_H);
            w.rect = tr;
            if tr.bottom() + 30 < area.y || tr.y > area.bottom() {
                continue;
            }
            let selected = w.path == cur || (cur.is_empty() && w.path == "larp");
            if selected {
                c.round_rect(Rect::new(x - 4, y - 4, THUMB_W + 8, THUMB_H + 8), 10, ACCENT);
            }
            match &w.thumb {
                Some(img) => {
                    c.round_rect(tr, 7, SURFACE);
                    c.image(img, x, y);
                }
                None => {
                    c.round_rect(tr, 7, SURFACE_2);
                    let label = if w.failed { "açılamadı" } else { "yükleniyor…" };
                    let lw = Font::Small.width(label);
                    c.text(x + (THUMB_W - lw) / 2, y + THUMB_H / 2 - 7, label, MUTED, Font::Small);
                }
            }
            if selected {
                c.circle(tr.right() - 16, tr.y + 16, 11, ACCENT);
                c.line(tr.right() - 21, tr.y + 16, tr.right() - 17, tr.y + 20, 2, INSET);
                c.line(tr.right() - 17, tr.y + 20, tr.right() - 11, tr.y + 12, 2, INSET);
            }
            c.text_fit(x + 2, y + THUMB_H + 8, &w.name, if selected { WHITE } else { TEXT_DIM }, Font::Small, THUMB_W - 4);
        }
        c.set_clip(Rect::new(0, 0, self.w, self.h));
        let bw = self.b_pick.pref_w();
        self.b_pick.rect = Rect::new(r.x + PAD, r.bottom() - 54, bw, 34);
        self.b_pick.paint(c);
        if !cur.is_empty() && cur != "larp" {
            c.text_fit(
                self.b_pick.rect.right() + 16,
                r.bottom() - 54 + (34 - Font::Small.height()) / 2,
                &cur,
                MUTED,
                Font::Small,
                r.w - bw - 3 * PAD - 16,
            );
        }
    }

    fn paint_sound(&mut self, c: &mut Canvas, r: Rect) {
        let mut y = Self::header(c, r, "Ses", "Ses düzeyi ve sistem sesleri.");
        let x = r.x + PAD;
        let w = r.w - 2 * PAD;
        // Ses düzeyi kartı
        let card = Rect::new(x, y, w, 96);
        c.round_rect(card, 10, SURFACE);
        c.text(card.x + 18, card.y + 16, "Ses düzeyi", TEXT, Font::Regular);
        let pct = format!("%{}", self.volume.value);
        let pw = Font::Bold.width(&pct);
        c.text(card.right() - 18 - pw, card.y + 16, &pct, WHITE, Font::Bold);
        let ic = if self.volume.value == 0 { Icon::Audio } else { Icon::Audio };
        icons::draw(c, ic, card.x + 18, card.y + 52, 22);
        self.volume.rect = Rect::new(card.x + 52, card.y + 50, card.w - 70, 26);
        self.volume.paint(c);
        y = card.bottom() + 14;
        // Sistem sesleri
        let card = Rect::new(x, y, w, 64);
        c.round_rect(card, 10, SURFACE);
        Self::row_label(c, card.x + 18, card.y, card.h, "Sistem sesleri", "Açılış, kapanış, bildirim ve deklanşör sesleri");
        self.sys_sounds.rect = Rect::new(card.right() - 18 - Switch::W, card.y, Switch::W, card.h);
        self.sys_sounds.paint(c);
        y = card.bottom() + 14;
        // Aygıt
        let dev = larp::fs::read_to_string("/proc/sound").unwrap_or_default();
        let dev = dev.split(" · ").next().unwrap_or("").trim().to_string();
        let card = Rect::new(x, y, w, 64);
        c.round_rect(card, 10, SURFACE);
        let have = !dev.is_empty() && larp::fs::exists("/dev/dsp");
        Self::row_label(
            c,
            card.x + 18,
            card.y,
            card.h,
            "Ses aygıtı",
            if have { &dev } else { "Ses kartı bulunamadı" },
        );
        let bw = self.b_test.pref_w();
        self.b_test.rect = Rect::new(card.right() - 14 - bw, card.y + 15, bw, 34);
        self.b_test.enabled = have;
        self.b_test.paint(c);
    }

    fn paint_keyboard(&mut self, c: &mut Canvas, r: Rect) {
        let mut y = Self::header(c, r, "Klavye", "Klavye düzenini seçin. Tüm masaüstünde ve konsolda geçerlidir.");
        let x = r.x + PAD;
        let w = (r.w - 2 * PAD - 16) / 2;
        let cur = match self.get("klavye") {
            Some("us") => 1,
            _ => 0,
        };
        let opts = [("Türkçe Q", "tr", "Q W E R T Ğ Ü Ş İ Ö Ç"), ("İngilizce (ABD)", "us", "Q W E R T [ ] ; ' , .")];
        for (i, (name, code, keys)) in opts.iter().enumerate() {
            let rr = Rect::new(x + i as i32 * (w + 16), y, w, 120);
            self.kb_rects[i] = rr;
            let sel = cur == i;
            if sel {
                c.round_rect(rr, 12, ACCENT);
                c.round_rect(rr.inset(2), 10, SURFACE);
            } else {
                c.round_rect(rr, 12, if self.kb_hover == Some(i) { HOVER } else { SURFACE });
            }
            c.text(rr.x + 18, rr.y + 16, name, if sel { WHITE } else { TEXT }, Font::Bold);
            c.text(rr.x + 18, rr.y + 40, code, MUTED, Font::Small);
            // Tuş sırası çizimi
            let mut kx = rr.x + 18;
            let ky = rr.y + 72;
            for k in keys.split(' ') {
                let kr = Rect::new(kx, ky, 22, 26);
                if kr.right() > rr.right() - 14 {
                    break;
                }
                c.round_rect(kr, 4, if sel { SELECTION } else { SURFACE_2 });
                let kw = Font::SmallBold.width(k);
                c.text(kr.x + (22 - kw) / 2, ky + 5, k, TEXT, Font::SmallBold);
                kx += 25;
            }
        }
        y += 140;
        c.text(x, y, "Deneme alanı", TEXT_DIM, Font::Small);
        self.kb_test.rect = Rect::new(x, y + 22, r.w - 2 * PAD, 36);
        self.kb_test.paint(c);
    }

    fn paint_time(&mut self, c: &mut Canvas, r: Rect) {
        let x = r.x + PAD;
        let t = larp::time::DateTime::now();
        let clock = format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second);
        let big = Font::Px(Style::Bold, 44);
        c.text(x, r.y + 20, &clock, WHITE, big);
        let date = format!("{} {} {}, {}", t.day, t.month_name(), t.year, t.weekday_name());
        c.text(x, r.y + 20 + big.height() + 2, &date, TEXT_DIM, Font::Regular);
        let mut y = r.y + 20 + big.height() + Font::Regular.height() + 22;
        // Saniye anahtarı
        let card = Rect::new(x, y, r.w - 2 * PAD, 56);
        c.round_rect(card, 10, SURFACE);
        Self::row_label(c, card.x + 18, card.y, card.h, "Panel saatinde saniyeyi göster", "");
        self.seconds.rect = Rect::new(card.right() - 18 - Switch::W, card.y, Switch::W, card.h);
        self.seconds.paint(c);
        y = card.bottom() + 18;
        c.text(x, y, "Saat dilimi", TEXT, Font::Bold);
        let cur = format!("Şu an: {}", larp::time::tz_name(larp::time::tz_offset()));
        let cw = Font::Small.width(&cur);
        c.text(r.right() - PAD - cw, y + 2, &cur, MUTED, Font::Small);
        y += 28;
        let lr = Rect::new(x, y, r.w - 2 * PAD, r.bottom() - y - 74);
        c.round_rect(lr, 10, SURFACE);
        self.zones.set_rect(lr.inset(4));
        self.zones.paint(c);
    }

    fn paint_network(&mut self, c: &mut Canvas, r: Rect) {
        let mut y = Self::header(c, r, "Ağ", "Ağ bağdaştırıcıları; adres DHCP ile kendiliğinden ya da elle verilir.");
        let x = r.x + PAD;
        let mut n = 0;
        while let Ok(i) = larp::net::interface(n) {
            let six = i.addr6.iter().filter(|a| a.state == 2).max_by_key(|a| !a.addr.is_link_local());
            let lines: [(&str, String); 8] = [
                (
                    "Durum",
                    String::from(if i.up == 0 {
                        "Bağlantı yok"
                    } else if i.ip == [0; 4] {
                        "Adres bekleniyor"
                    } else {
                        "Bağlı"
                    }),
                ),
                ("IPv4 adresi", if i.ip == [0; 4] { String::from("—") } else { format!("{}/{}", larp::net::fmt_ip(&i.ip), prefix_len(&i.netmask)) }),
                ("Ağ geçidi", if i.gateway == [0; 4] { String::from("—") } else { larp::net::fmt_ip(&i.gateway) }),
                ("DNS sunucusu", if i.dns == [0; 4] { String::from("—") } else { larp::net::fmt_ip(&i.dns) }),
                ("IPv6 adresi", six.map_or(String::from("—"), |a| format!("{}/{}", a.addr, a.prefix))),
                ("Donanım adresi", larp::net::fmt_mac(&i.mac)),
                ("Alınan", format!("{} ({} paket)", human(i.rx_bytes), i.rx_packets)),
                ("Gönderilen", format!("{} ({} paket)", human(i.tx_bytes), i.tx_packets)),
            ];
            let row = 24;
            let card = Rect::new(x, y, r.w - 2 * PAD, 56 + lines.len() as i32 * row);
            c.round_rect(card, 10, SURFACE);
            icons::draw(c, Icon::Network, card.x + 18, card.y + 14, 24);
            c.text(card.x + 52, card.y + 16, &format!("eth{n} — Kablolu"), WHITE, Font::Bold);
            let ok = i.up != 0 && i.ip != [0; 4];
            c.circle(card.right() - 24, card.y + 26, 6, if ok { GREEN } else if i.up != 0 { YELLOW } else { RED });
            let mut ly = card.y + 52;
            for (k, v) in lines.iter() {
                c.text(card.x + 18, ly, k, TEXT_DIM, Font::Regular);
                c.text(card.x + 190, ly, v, TEXT, Font::Regular);
                ly += row;
            }
            y = card.bottom() + 14;
            if n == 0 {
                y = self.paint_net_form(c, Rect::new(x, y, r.w - 2 * PAD, 0));
            }
            n += 1;
            if y > r.bottom() - 100 {
                break;
            }
        }
        if n == 0 {
            let card = Rect::new(x, y, r.w - 2 * PAD, 70);
            c.round_rect(card, 10, SURFACE);
            Self::row_label(c, card.x + 18, card.y, card.h, "Ağ kartı bulunamadı", "Desteklenen kartlar: virtio-net, Intel e1000/e1000e");
        }
    }

    /// eth0'ın DHCP/elle seçimi ve adres alanları; alt kenarı döndürür
    fn paint_net_form(&mut self, c: &mut Canvas, r: Rect) -> i32 {
        let manual = self.net_mode.current == 1;
        let bw = self.b_net.pref_w().max(90);
        if self.net_focus == Some(0) {
            c.round_rect(Rect::new(r.x - 2, r.y - 2, r.w - bw - 12, 36), 8, SURFACE);
        }
        self.net_mode.rect = Rect::new(r.x, r.y, r.w - bw - 12, 32);
        self.net_mode.paint(c);
        self.b_net.rect = Rect::new(r.right() - bw, r.y, bw, 32);
        self.b_net.paint(c);
        if !manual {
            for t in &mut self.net_in {
                t.rect = Rect::default();
            }
            return r.y + 46;
        }
        let w = (r.w - 24) / 3;
        for (i, (t, label)) in self.net_in.iter_mut().zip(["Adres/önek", "Ağ geçidi", "DNS sunucusu"]).enumerate() {
            let x = r.x + i as i32 * (w + 12);
            c.text(x, r.y + 42, label, TEXT_DIM, Font::Small);
            t.rect = Rect::new(x, r.y + 60, w, 34);
            t.paint(c);
        }
        r.y + 108
    }

    fn paint_display(&mut self, c: &mut Canvas, r: Rect) {
        let mut y = Self::header(c, r, "Ekran ve Kilit", "Ekran bilgileri ve kendiliğinden kilitlenme.");
        let x = r.x + PAD;
        let w = r.w - 2 * PAD;
        let res = self.get("ekran").unwrap_or("?").replace('x', " × ");
        let desks = self.get("masaustu").and_then(|v| v.split('/').nth(1)).unwrap_or("4").to_string();
        for (k, v) in [("Çözünürlük", res), ("Sanal masaüstleri", desks), ("Renk derinliği", String::from("32 bit"))] {
            let card = Rect::new(x, y, w, 50);
            c.round_rect(card, 10, SURFACE);
            Self::row_label(c, card.x + 18, card.y, card.h, k, "");
            let vw = Font::Bold.width(&v);
            c.text(card.right() - 18 - vw, card.y + (50 - Font::Bold.height()) / 2, &v, WHITE, Font::Bold);
            y = card.bottom() + 10;
        }
        y += 14;
        c.text(x, y, "Kilit ekranı", TEXT, Font::Bold);
        y += 26;
        c.text(x, y, "Bu kadar süre işlem yapılmazsa ekran kilitlenir:", TEXT_DIM, Font::Regular);
        y += 30;
        self.lock_tabs.rect = Rect::new(x, y, w, 34);
        self.lock_tabs.paint(c);
        y += 52;
        c.text(x, y, "Elle kilitlemek için: Super+L ya da Ctrl+Alt+L", MUTED, Font::Small);
        c.text(x, y + 22, "Ekran görüntüsü: PrintScreen (Alt ile yalnızca etkin pencere)", MUTED, Font::Small);
    }

    fn paint_system(&mut self, c: &mut Canvas, r: Rect) {
        let mut y = Self::header(c, r, "Sistem", "Bilgisayarın adı ve donanım özeti.");
        let x = r.x + PAD;
        let w = r.w - 2 * PAD;
        c.text(x, y, "Makine adı", TEXT_DIM, Font::Small);
        y += 22;
        let bw = self.b_host.pref_w().max(90);
        self.host.rect = Rect::new(x, y, w - bw - 12, 36);
        self.host.paint(c);
        self.b_host.rect = Rect::new(x + w - bw, y + 1, bw, 34);
        self.b_host.paint(c);
        y += 54;
        let mut rows: Vec<(String, String)> = Vec::new();
        if let Ok(si) = larp::system::info() {
            rows.push(("Sürüm".into(), format!("Larp {}", larp::system::cstr(&si.kernel_version))));
            rows.push(("İşlemci".into(), format!("{} ({} çekirdek)", larp::system::cstr(&si.cpu_brand).trim(), si.cpu_count)));
            let used = si.total_memory.saturating_sub(si.free_memory + si.cache_memory);
            rows.push(("Bellek".into(), format!("{} / {} kullanımda", human(used), human(si.total_memory))));
            let up = si.uptime_ns / 1_000_000_000;
            let upt = if up >= 3600 { format!("{} sa {} dk", up / 3600, up % 3600 / 60) } else { format!("{} dk {} sn", up / 60, up % 60) };
            rows.push(("Açık kalma".into(), upt));
        }
        if let Ok(st) = larp::fs::statfs("/")
            && st.total > 0
        {
            let (total, free) = (st.total, st.free);
            rows.push(("Kök dosya sistemi".into(), format!("{} boş / {}", human(free), human(total))));
        }
        let uid = larp::users::uid();
        rows.push(("Kullanıcı".into(), format!("{} (uid {uid})", larp::users::user_name(uid))));
        let row = 30;
        let card = Rect::new(x, y, w, 16 + rows.len() as i32 * row);
        c.round_rect(card, 10, SURFACE);
        let mut ly = card.y + 12;
        for (k, v) in &rows {
            c.text(card.x + 18, ly, k, TEXT_DIM, Font::Regular);
            c.text_fit(card.x + 180, ly, v, TEXT, Font::Regular, card.w - 196);
            ly += row;
        }
        y = card.bottom() + 16;
        let pw = self.b_passwd.pref_w();
        self.b_passwd.rect = Rect::new(x, y, pw, 34);
        self.b_passwd.paint(c);
    }
}

impl App for Settings {
    fn title(&self) -> String {
        String::from("Ayarlar")
    }

    fn icon(&self) -> Icon {
        Icon::Settings
    }

    fn initial_size(&self) -> (i32, i32) {
        (860, 600)
    }

    fn min_size(&self) -> (i32, i32) {
        (700, 520)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.side.set_rect(Rect::new(10, 64, SIDE_W - 20, h - 74));
        self.dirty = true;
    }

    fn focus_changed(&mut self, f: bool) {
        self.focused = f;
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        c.fill(Rect::new(0, 0, self.w, self.h), WIN_BG);
        // Kenar çubuğu
        c.fill(Rect::new(0, 0, SIDE_W, self.h), SURFACE);
        c.vline(SIDE_W - 1, 0, self.h, BORDER);
        icons::draw(c, Icon::Settings, 20, 18, 28);
        c.text(58, 22, "Ayarlar", WHITE, Font::LargeBold);
        self.side.paint(c);
        let r = self.content();
        match self.page {
            Page::Appearance => self.paint_appearance(c, r),
            Page::Sound => self.paint_sound(c, r),
            Page::Keyboard => self.paint_keyboard(c, r),
            Page::Time => self.paint_time(c, r),
            Page::Network => self.paint_network(c, r),
            Page::Display => self.paint_display(c, r),
            Page::System => self.paint_system(c, r),
        }
        self.paint_message(c, r);
        if let Some(d) = &mut self.dialog {
            c.blend(Rect::new(0, 0, self.w, self.h), 0x000000, 120);
            d.paint(c, Rect::new(0, 0, self.w, self.h));
        }
        Some(Rect::new(0, 0, self.w, self.h))
    }

    fn frame_interval(&self) -> Option<u64> {
        if !self.asked || self.thumbs_pending() { Some(15) } else { None }
    }

    fn frame(&mut self, ctx: &mut Ctx) {
        if !self.asked {
            self.asked = true;
            ctx.actions.push(Action::GetSettings);
            return;
        }
        self.load_next_thumb();
    }

    fn settings(&mut self, list: &[(String, String)], _ctx: &mut Ctx) {
        self.conf = list.to_vec();
        self.apply_conf();
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.children.retain(|&p| matches!(larp::process::try_wait(p), Ok(None)));
        if matches!(self.page, Page::Time | Page::Network | Page::System) {
            self.dirty = true;
        }
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        if let Some(d) = &mut self.dialog {
            d.paste(text);
        } else if self.kb_test.focused {
            self.kb_test.paste(text);
        } else if self.host.focused {
            self.host.paste(text);
        } else if let Some(t) = self.net_in.iter_mut().find(|t| t.focused) {
            t.paste(text);
        }
        self.dirty = true;
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        if let Some(d) = &mut self.dialog {
            match d.key(ev, ctx) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    self.set("duvar", &p, ctx);
                }
                DialogEvent::Cancel => self.dialog = None,
                _ => {}
            }
            self.dirty = true;
            return;
        }
        if self.kb_test.focused {
            if self.kb_test.key(ev, ctx) == InputEvent::Cancel {
                self.kb_test.focused = false;
            }
            self.dirty = true;
            return;
        }
        if self.host.focused {
            match self.host.key(ev, ctx) {
                InputEvent::Submit => self.save_host(),
                InputEvent::Cancel => self.host.focused = false,
                _ => {}
            }
            self.dirty = true;
            return;
        }
        if self.page == Page::Network && ev.code == key::TAB {
            let last = if self.net_mode.current == 1 { 3 } else { 0 };
            let next = match self.net_focus {
                None => Some(0),
                Some(i) if i < last => Some(i + 1),
                Some(_) => None,
            };
            self.focus_net(next);
            self.side.focused = next.is_none();
            return;
        }
        if let Some(f) = self.net_focus {
            if ev.code == key::ESC {
                self.focus_net(None);
                self.side.focused = true;
            } else if f == 0 {
                match ev.code {
                    key::LEFT => self.net_mode.current = 0,
                    key::RIGHT => self.net_mode.current = 1,
                    key::ENTER => self.save_net(),
                    _ => {}
                }
            } else if self.net_in[f - 1].key(ev, ctx) == InputEvent::Submit {
                self.save_net();
            }
            self.dirty = true;
            return;
        }
        if ev.ctrl_letter() == Some('w') || ev.code == key::ESC {
            ctx.actions.push(Action::Close);
            return;
        }
        if self.page == Page::Time && ev.code == key::TAB {
            self.zones_focus = !self.zones_focus;
            self.zones.focused = self.zones_focus;
            self.side.focused = !self.zones_focus;
            self.dirty = true;
            return;
        }
        if self.page == Page::Time && self.zones_focus {
            if let ListEvent::Activate(i) = self.zones.key(ev) {
                self.set_zone(i);
            }
            self.dirty = true;
            return;
        }
        match self.side.key(ev) {
            ListEvent::Select(i) | ListEvent::Activate(i) => self.set_page(PAGES[i].0),
            ListEvent::Redraw => self.dirty = true,
            ListEvent::None => {}
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if let Some(d) = &mut self.dialog {
            match d.mouse(ev) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    self.set("duvar", &p, ctx);
                }
                DialogEvent::Cancel => self.dialog = None,
                DialogEvent::Redraw => {}
                DialogEvent::None => return,
            }
            self.dirty = true;
            return;
        }
        if ev.kind == MouseKind::Down {
            if self.msg.as_ref().is_some_and(|(p, _, _)| *p != self.page) {
                self.msg = None;
            }
        }
        match self.side.mouse(ev) {
            ListEvent::Select(i) | ListEvent::Activate(i) => {
                self.set_page(PAGES[i].0);
                return;
            }
            ListEvent::Redraw => self.dirty = true,
            ListEvent::None => {}
        }
        if ev.x < SIDE_W {
            return;
        }
        match self.page {
            Page::Appearance => {
                if let MouseKind::Wheel(d) = ev.kind {
                    let cols = ((self.content().w - 2 * PAD + 16) / (THUMB_W + 16)).max(1) as usize;
                    let rows = self.walls.len().div_ceil(cols) as i32;
                    let max = (rows * (THUMB_H + 36) - (self.h - 180)).max(0);
                    self.wall_scroll = (self.wall_scroll + d * 40).clamp(0, max);
                    self.dirty = true;
                }
                if self.b_pick.mouse(ev) {
                    let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
                    self.dialog = Some(FileDialog::new(FileMode::Open, &format!("{home}/Resimler"), &IMG_EXTS));
                }
                if ev.kind == MouseKind::Up && ev.button & 1 != 0 && ev.y < self.h - 70 && ev.y > 90 {
                    if let Some(w) = self.walls.iter().find(|w| w.rect.contains(ev.x, ev.y)) {
                        let p = w.path.clone();
                        self.set("duvar", &p, ctx);
                    }
                }
            }
            Page::Sound => {
                if self.volume.mouse(ev) {
                    self.vol_drag = true;
                    self.dirty = true;
                }
                if self.vol_drag && (ev.kind == MouseKind::Up || matches!(ev.kind, MouseKind::Wheel(_))) {
                    self.vol_drag = false;
                    let v = self.volume.value.to_string();
                    self.set("ses", &v, ctx);
                }
                if self.sys_sounds.mouse(ev) {
                    let v = if self.sys_sounds.on { "1" } else { "0" };
                    self.set("sistem_sesleri", v, ctx);
                }
                if self.b_test.mouse(ev)
                    && let Ok(c) = larp::process::Command::new("/bin/play").args(["-q", "/usr/share/sounds/bildirim.wav"]).spawn()
                {
                    self.children.push(c.pid);
                }
            }
            Page::Keyboard => {
                if ev.kind == MouseKind::Move {
                    let h = self.kb_rects.iter().position(|r| r.contains(ev.x, ev.y));
                    if h != self.kb_hover {
                        self.kb_hover = h;
                        self.dirty = true;
                    }
                }
                if ev.kind == MouseKind::Up
                    && ev.button & 1 != 0
                    && let Some(i) = self.kb_rects.iter().position(|r| r.contains(ev.x, ev.y))
                {
                    let code = ["tr", "us"][i];
                    self.set("klavye", code, ctx);
                    self.message(format!("Klavye düzeni: {}", ["Türkçe Q", "İngilizce (ABD)"][i]), false);
                }
                if self.kb_test.mouse(ev) != InputEvent::None || ev.kind == MouseKind::Down {
                    self.kb_test.focused = self.kb_test.rect.contains(ev.x, ev.y) || (self.kb_test.focused && ev.kind != MouseKind::Down);
                    self.dirty = true;
                }
            }
            Page::Time => {
                if self.seconds.mouse(ev) {
                    let v = if self.seconds.on { "1" } else { "0" };
                    self.set("saat_saniye", v, ctx);
                }
                match self.zones.mouse(ev) {
                    ListEvent::Select(i) | ListEvent::Activate(i) => {
                        self.zones_focus = true;
                        self.zones.focused = true;
                        self.side.focused = false;
                        self.set_zone(i);
                    }
                    ListEvent::Redraw => self.dirty = true,
                    ListEvent::None => {}
                }
            }
            Page::Network => {
                if self.net_mode.mouse(ev) {
                    self.focus_net(Some(0));
                }
                for i in 0..self.net_in.len() {
                    if self.net_in[i].rect.w > 0 && self.net_in[i].mouse(ev) != InputEvent::None && ev.kind == MouseKind::Down {
                        self.focus_net(Some(i + 1));
                    }
                }
                if self.b_net.mouse(ev) {
                    self.save_net();
                }
            }
            Page::Display => {
                if self.lock_tabs.mouse(ev) {
                    let m = LOCK_MINS[self.lock_tabs.current];
                    self.set("kilit_dk", &m.to_string(), ctx);
                    self.message(
                        if m == 0 { String::from("Kendiliğinden kilitlenme kapalı") } else { format!("Ekran {m} dakika sonra kilitlenecek") },
                        false,
                    );
                }
                if ev.kind == MouseKind::Move {
                    self.dirty = true;
                }
            }
            Page::System => {
                if self.host.mouse(ev) != InputEvent::None || ev.kind == MouseKind::Down {
                    self.host.focused = self.host.rect.contains(ev.x, ev.y) || (self.host.focused && ev.kind != MouseKind::Down);
                    self.dirty = true;
                }
                if self.b_host.mouse(ev) {
                    self.save_host();
                }
                if self.b_passwd.mouse(ev) {
                    ctx.actions.push(Action::Run { cmd: String::from("passwd"), title: String::from("Parola değiştir"), hold: true });
                }
            }
        }
        if ev.kind != MouseKind::Move || self.page == Page::Appearance {
            self.dirty = true;
        }
        // Düğmelerin üzerinde gezinme vurgusu
        if ev.kind == MouseKind::Move {
            self.dirty = true;
        }
    }
}

larp::main!(main);

fn main() -> i32 {
    gui::client::run(Settings::new())
}
