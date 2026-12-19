//! Ayarlar: görünüm, ses, klavye, ağ, saat ve ekran.
//!
//! Solda bölüm listesi, sağda o bölümün bileşenleri (`larp::gui::widgets`).
//! Kullanıcıya ait ayarlar (duvar kâğıdı, ses, klavye) hemen uygulanır.
//! Sistem dosyalarına yazan ayarlar (`/etc/timezone`, `/etc/ntp`, `/etc/ekran`)
//! kök izni ister: "Kaydet" bunları `su -c` ile bir terminal penceresinde
//! çalıştırır, parola orada sorulur. Girişler yalnızca güvenli karakterleri
//! kabul eder, bu yüzden komuta tırnak ya da başka komut sızamaz.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::Ordering::Relaxed;

use larp::gui::widgets::{ListView, Radio, Slider, Switch, TextBox};
use larp::time::DateTime;
use larp::{fs, tty};

use super::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, button, focus_ring, key, next_focus};
use crate::gfx::{Canvas, Font, Rect, mix};
use crate::icons::Icon;
use crate::theme::*;
use crate::{WALL_TONES, shared};

const SECTIONS: [&str; 6] = ["Görünüm", "Ses", "Klavye", "Ağ", "Saat ve tarih", "Ekran"];
const SEC_NET: usize = 3;
const SEC_TIME: usize = 4;
const NAV_W: i32 = 176;
const PAD: i32 = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Nav,
    Wall,
    WallImg,
    Volume,
    Mute,
    Layout,
    NetMode,
    NetIp,
    NetGw,
    NetDns,
    NetApply,
    NetTest,
    Tz,
    Ntp,
    SaveTime,
    Scale,
    SaveScale,
}

pub struct Settings {
    w: i32,
    h: i32,
    dirty: bool,
    nav: ListView,
    focus: usize,
    wall: Radio,
    /// Duvar kâğıdı resmi: "Yok" + hazır resimler (+ başka yerden seçilmiş olan)
    wall_img: Radio,
    wall_paths: Vec<Option<String>>,
    /// Seçili resmin önizlemesi (yol, küçük tuval)
    preview: Option<(String, Canvas)>,
    volume: Slider,
    mute: Switch,
    layout: Radio,
    tz: TextBox,
    ntp: TextBox,
    scale: Radio,
    /// Basılı düğme (çizim için)
    pressed: Option<Field>,
    clock: String,
    note: Option<String>,
    /// Ağ bölümündeki düğmeler (arayüz sayısına göre çizimde yerleşir)
    net_btn: Rect,
    net_apply_btn: Rect,
    net_mode: Radio,
    net_ip: TextBox,
    net_gw: TextBox,
    net_dns: TextBox,
}

fn tz_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | ':')
}

fn host_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
}

fn first_line(path: &str) -> Option<String> {
    let t = fs::read_to_string(path).ok()?;
    t.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(String::from)
}

impl Settings {
    pub fn new() -> Settings {
        let mut nav = ListView::new(36);
        nav.len = SECTIONS.len();
        nav.sel = Some(0);
        let mut tz = TextBox::new(&first_line("/etc/timezone").unwrap_or_default());
        tz.allowed = Some(tz_char);
        tz.max_len = 16;
        let mut ntp = TextBox::new(&first_line("/etc/ntp").unwrap_or_else(|| String::from("pool.ntp.org")));
        ntp.allowed = Some(host_char);
        ntp.max_len = 64;
        let scale = match fs::read_to_string("/etc/ekran").unwrap_or_default().lines().map(str::trim).find(|l| l.starts_with("olcek=")) {
            Some("olcek=1") => 1,
            Some("olcek=2") => 2,
            _ => 0,
        };
        let mut s = Settings {
            w: 0,
            h: 0,
            dirty: true,
            nav,
            focus: 0,
            wall: Radio::new(&WALL_TONES.map(|t| t.0), shared::WALL_TONE.load(Relaxed) as usize),
            wall_img: Radio::new(&[], 0),
            wall_paths: Vec::new(),
            preview: None,
            volume: Slider::new(0, 100, shared::VOLUME.load(Relaxed) as i32),
            mute: Switch::new(shared::MUTED.load(Relaxed)),
            layout: Radio::new(&["Türkçe Q", "ABD (İngilizce)"], tty::keyboard_layout().unwrap_or(0)),
            tz,
            ntp,
            scale: Radio::new(&["Otomatik (2560×1440 ve üstünde 2×)", "1× (ölçeksiz)", "2× (her şey iki kat)"], scale),
            pressed: None,
            clock: String::new(),
            note: None,
            net_btn: Rect::default(),
            net_apply_btn: Rect::default(),
            net_mode: Radio::new(&["DHCP (otomatik)", "Elle"], 0),
            net_ip: TextBox::new(""),
            net_gw: TextBox::new(""),
            net_dns: TextBox::new(""),
        };
        s.load_net();
        s.load_wallpapers();
        s.volume.step = 5;
        s.update_clock();
        s
    }

    /// Hazır duvar kâğıtları (`/usr/share/duvar`) ve şu an seçili olan
    fn load_wallpapers(&mut self) {
        let current = crate::conf_get("duvar_resmi").filter(|p| !p.is_empty());
        let mut names: Vec<String> = fs::read_dir(crate::WALLPAPER_DIR)
            .map(|l| l.into_iter().filter(|e| larp::image::is_image_name(&e.name)).map(|e| e.name).collect())
            .unwrap_or_default();
        names.sort();
        let mut labels = alloc::vec![String::from("Yok (yalnızca ton)")];
        let mut paths = alloc::vec![None];
        for n in names {
            let stem = n.rsplit_once('.').map_or(n.as_str(), |x| x.0);
            // Dosya adları ASCII; görünen ad Türkçe karakterlerle
            let label = match stem {
                "kiyi" => String::from("Kıyı"),
                _ => {
                    let mut c = stem.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                }
            };
            labels.push(label);
            paths.push(Some(fs::join(crate::WALLPAPER_DIR, &n)));
        }
        if let Some(cur) = &current
            && !paths.iter().any(|p| p.as_deref() == Some(cur.as_str()))
        {
            labels.push(String::from(cur.rsplit('/').next().unwrap_or(cur)));
            paths.push(Some(cur.clone()));
        }
        let sel = paths.iter().position(|p| *p == current).unwrap_or(0);
        let refs: Vec<&str> = labels.iter().map(|l| l.as_str()).collect();
        self.wall_img = Radio::new(&refs, sel);
        self.wall_paths = paths;
    }

    /// Seçili resmin önizleme tuvali (gerekirse çözülür)
    fn preview_of(&mut self, w: i32, h: i32) -> Option<&Canvas> {
        let path = self.wall_paths.get(self.wall_img.sel)?.clone()?;
        if self.preview.as_ref().is_none_or(|p| p.0 != path) {
            let img = fs::read(&path).ok().and_then(|d| larp::image::decode(&d).ok())?;
            let small = img.cover(w as usize, h as usize);
            let mut c = Canvas::new(w, h, 0);
            for (o, p) in c.px.iter_mut().zip(small.pixels.iter()) {
                *o = p & 0xff_ffff;
            }
            self.preview = Some((path, c));
        }
        self.preview.as_ref().map(|p| &p.1)
    }

    /// Ağ alanlarının ilk değerleri: /etc/ag'de eth0 için elle ayar varsa o,
    /// yoksa arayüzün şu anki (DHCP) ayarı.
    fn load_net(&mut self) {
        fn ipc(c: char) -> bool {
            c.is_ascii_digit() || c == '.' || c == '/'
        }
        for t in [&mut self.net_ip, &mut self.net_gw, &mut self.net_dns] {
            t.allowed = Some(ipc);
            t.max_len = 18;
        }
        let ag = fs::read_to_string("/etc/ag").unwrap_or_default();
        if let Some(line) = ag.lines().map(str::trim).find(|l| l.starts_with("eth0 ") && !l.contains("dhcp")) {
            let w: Vec<&str> = line.split_whitespace().collect();
            self.net_mode.sel = 1;
            self.net_ip.set_text(w.get(1).copied().unwrap_or(""));
            for (k, box_) in [("gw", 0), ("dns", 1)] {
                if let Some(i) = w.iter().position(|x| *x == k) {
                    let v = w.get(i + 1).copied().unwrap_or("");
                    let t = if box_ == 0 { &mut self.net_gw } else { &mut self.net_dns };
                    t.set_text(v);
                }
            }
        } else if let Ok(i) = larp::net::interface(0)
            && i.ip != [0; 4]
        {
            let bits = u32::from_be_bytes(i.netmask).leading_ones();
            let ip = larp::net::fmt_ip;
            for (t, v) in [(&mut self.net_ip, alloc::format!("{}/{bits}", ip(&i.ip))), (&mut self.net_gw, ip(&i.gateway)), (&mut self.net_dns, ip(&i.dns))] {
                t.set_text(&v);
            }
        }
    }

    fn section(&self) -> usize {
        self.nav.sel.unwrap_or(0)
    }

    /// Bu bölümde Tab ile dolaşılan alanlar (ilki her zaman bölüm listesi)
    fn fields(&self) -> Vec<Field> {
        let mut f = alloc::vec![Field::Nav];
        match self.section() {
            0 => f.extend([Field::Wall, Field::WallImg]),
            1 => f.extend([Field::Volume, Field::Mute]),
            2 => f.push(Field::Layout),
            SEC_NET => {
                f.push(Field::NetMode);
                if self.net_mode.sel == 1 {
                    f.extend([Field::NetIp, Field::NetGw, Field::NetDns]);
                }
                f.extend([Field::NetApply, Field::NetTest]);
            }
            SEC_TIME => f.extend([Field::Tz, Field::Ntp, Field::SaveTime]),
            _ => f.extend([Field::Scale, Field::SaveScale]),
        }
        f
    }

    fn focused_field(&self) -> Field {
        let f = self.fields();
        f[self.focus.min(f.len() - 1)]
    }

    /// Sağ bölmenin içerik başlangıcı
    fn pane(&self) -> Rect {
        Rect::new(NAV_W + PAD, PAD, self.w - NAV_W - 2 * PAD, self.h - 2 * PAD)
    }

    /// Bileşenlerin yerlerini hesaplar.
    fn layout(&mut self) {
        let p = self.pane();
        self.nav.rect = Rect::new(8, 8, NAV_W - 16, self.h - 16);
        // Başlık (32) + alt başlık (16) + bölümler arası boşluk
        let row = p.y + 80;
        self.wall.rect = Rect::new(p.x, row + 24, 200, self.wall.height());
        self.wall_img.rect = Rect::new(p.x, self.wall.rect.bottom() + 48, 200, self.wall_img.height());
        self.volume.rect = Rect::new(p.x, row + 24, (p.w - 64).min(360), 24);
        self.mute.rect = Rect::new(p.x, row + 72, 36, 24);
        self.layout.rect = Rect::new(p.x, row + 24, p.w, self.layout.height());
        let fw = (p.w).min(320);
        self.tz.rect = Rect::new(p.x, row + 24, fw, 32);
        self.ntp.rect = Rect::new(p.x, row + 104, fw, 32);
        self.scale.rect = Rect::new(p.x, row + 24, p.w, self.scale.height());
    }

    fn save_time_rect(&self) -> Rect {
        Rect::new(self.tz.rect.x, self.ntp.rect.bottom() + 24, 176, 32)
    }

    fn net_test_rect(&self) -> Rect {
        self.net_btn
    }

    fn save_scale_rect(&self) -> Rect {
        Rect::new(self.scale.rect.x, self.scale.rect.bottom() + 24, 120, 32)
    }

    fn update_clock(&mut self) {
        let now = DateTime::now();
        let t = alloc::format!("{now}");
        if t != self.clock {
            self.clock = t;
            // Saat ve ağ sayaçları her saniye yenilenir
            if matches!(self.section(), SEC_NET | SEC_TIME) {
                self.dirty = true;
            }
        }
    }

    fn apply(&mut self, f: Field, ctx: &mut Ctx) {
        match f {
            Field::Wall => ctx.actions.push(Action::SetWallpaper(self.wall.sel)),
            Field::WallImg => ctx.actions.push(Action::SetWallpaperImage(self.wall_paths.get(self.wall_img.sel).cloned().flatten())),
            Field::Volume => {
                if self.mute.on {
                    self.mute.on = false;
                }
                ctx.actions.push(Action::SetVolume(self.volume.value as u32));
            }
            Field::Mute => ctx.actions.push(Action::Mute(self.mute.on)),
            Field::Layout => {
                self.note = match tty::set_keyboard_layout(self.layout.sel) {
                    Ok(()) => None,
                    Err(e) => Some(alloc::format!("Klavye düzeni değiştirilemedi: {}", e.describe())),
                };
            }
            Field::SaveTime => {
                let (tz, srv) = (self.tz.text.trim(), self.ntp.text.trim());
                if srv.is_empty() {
                    self.note = Some(String::from("NTP sunucusu boş olamaz"));
                    return;
                }
                // Girişler tz_char / host_char ile süzüldüğünden tırnak içinde güvenle kullanılır.
                let tz_cmd = if tz.is_empty() { String::from("rm -f /etc/timezone") } else { alloc::format!("echo {tz} > /etc/timezone") };
                let cmd = alloc::format!("su -c '{tz_cmd}; echo {srv} > /etc/ntp; ntp {srv}'");
                ctx.actions.push(Action::Run { cmd, title: String::from("Saat ayarları"), hold: true });
                self.note = Some(String::from("Parolanızı açılan terminale yazın"));
            }
            Field::NetApply => {
                let cmd = if self.net_mode.sel == 0 {
                    String::from("su -c 'ifconfig eth0 dhcp && rm -f /etc/ag' && echo 'DHCP yeniden başlatıldı.'")
                } else {
                    let (ip, gw, dns) = (self.net_ip.text.trim(), self.net_gw.text.trim(), self.net_dns.text.trim());
                    let (addr, prefix) = ip.split_once('/').unwrap_or((ip, "24"));
                    let ok = |a: &str| larp::net::parse_ip(a).is_some();
                    if !ok(addr) || !prefix.parse::<u32>().is_ok_and(|b| (1..=32).contains(&b)) {
                        self.note = Some(String::from("Adres 192.168.1.20/24 biçiminde olmalı"));
                        return;
                    }
                    let mut spec = alloc::format!("eth0 {addr}/{prefix}");
                    for (k, v) in [("gw", gw), ("dns", dns)] {
                        if !v.is_empty() {
                            if !ok(v) {
                                self.note = Some(alloc::format!("{v}: geçersiz adres"));
                                return;
                            }
                            spec.push_str(&alloc::format!(" {k} {v}"));
                        }
                    }
                    // Girdiler yalnızca rakam, nokta ve / içerir: tırnağa güvenle konur
                    alloc::format!("su -c 'ifconfig {spec} && echo \"{spec}\" > /etc/ag' && echo 'Ayar uygulandı ve /etc/ag'\''ye yazıldı.'")
                };
                ctx.actions.push(Action::Run { cmd, title: String::from("Ağ ayarı"), hold: true });
                self.note = Some(String::from("Parolanızı açılan terminale yazın"));
            }
            Field::NetTest => {
                let gw = larp::net::interface(0).ok().map(|i| larp::net::fmt_ip(&i.gateway)).unwrap_or_default();
                let cmd = if gw.is_empty() || gw == "0.0.0.0" {
                    String::from("ifconfig")
                } else {
                    alloc::format!("ifconfig && ping -c 3 {gw} && host pool.ntp.org")
                };
                ctx.actions.push(Action::Run { cmd, title: String::from("Bağlantı sınaması"), hold: true });
            }
            Field::SaveScale => {
                let v = ["otomatik", "1", "2"][self.scale.sel.min(2)];
                let cmd = alloc::format!("su -c 'echo olcek={v} > /etc/ekran' && echo 'Masaüstünü yeniden açınca geçerli olur.'");
                ctx.actions.push(Action::Run { cmd, title: String::from("Ekran ölçeği"), hold: true });
                self.note = Some(String::from("Parolanızı açılan terminale yazın"));
            }
            _ => {}
        }
    }

    fn draw_heading(c: &mut Canvas, p: Rect, title: &str, sub: &str) {
        c.text(p.x, p.y, title, TEXT, Font::Large);
        c.text(p.x, p.y + 32, sub, MUTED, Font::Regular);
    }

    fn label(c: &mut Canvas, r: Rect, text: &str) {
        c.text(r.x, r.y - 24, text, TEXT_DIM, Font::Regular);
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
        (660, 520)
    }

    fn min_size(&self) -> (i32, i32) {
        (520, 380)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.layout();
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        self.layout();
        c.fill(c.bounds(), WIN_BG);
        // Bölüm listesi
        c.fill(Rect::new(0, 0, NAV_W, self.h), SURFACE);
        c.vline(NAV_W, 0, self.h, HAIRLINE);
        let f = if focused { Some(self.focused_field()) } else { None };
        let nav_focus = f == Some(Field::Nav);
        self.nav.draw(c, nav_focus, |c, i, r, sel| {
            c.text(r.x + 12, r.y + (r.h - 16) / 2, SECTIONS[i], if sel { TEXT } else { TEXT_DIM }, Font::Regular);
        });

        let p = self.pane();
        match self.section() {
            0 => {
                Self::draw_heading(c, p, "Görünüm", "Masaüstü duvar kâğıdının tonu ve resmi");
                Self::label(c, self.wall.rect, "Ton");
                self.wall.draw(c, f == Some(Field::Wall));
                Self::label(c, self.wall_img.rect, "Resim");
                self.wall_img.draw(c, f == Some(Field::WallImg));
                // Önizleme: seçili resim ya da tonun küçük bir kopyası
                let pv = Rect::new(self.wall.rect.right() + 16, self.wall.rect.y - 4, 160, 100);
                if pv.right() < self.w - PAD {
                    let (_, a, b) = WALL_TONES[self.wall.sel];
                    c.round_rect(pv, 12, BORDER);
                    if let Some(img) = self.preview_of(pv.w - 2, pv.h - 2) {
                        c.blit(img, 0, 0, pv.inset(1));
                    } else {
                        for y in 1..pv.h - 1 {
                            c.fill(Rect::new(pv.x + 1, pv.y + y, pv.w - 2, 1), mix(a, b, (y * 255 / pv.h) as u32));
                        }
                    }
                    c.round_rect(Rect::new(pv.x + 1, pv.y + 1, pv.w - 2, 12), 11, PANEL_BG);
                    c.round_rect(Rect::new(pv.x + 24, pv.y + 28, 88, 52), 6, WIN_BG);
                    c.fill(Rect::new(pv.x + 24, pv.y + 28 + 10, 88, 1), HAIRLINE);
                }
            }
            1 => {
                Self::draw_heading(c, p, "Ses", "Çıkış düzeyi; panel simgesinde tekerlek de kullanılabilir");
                if !shared::HAS_SOUND.load(Relaxed) {
                    c.text(p.x, p.y + 72, "Ses aygıtı bulunamadı", MUTED, Font::Regular);
                } else {
                    Self::label(c, self.volume.rect, "Ses düzeyi");
                    self.volume.draw(c, f == Some(Field::Volume));
                    let v = alloc::format!("%{}", self.volume.value);
                    c.text(self.volume.rect.right() + 16, self.volume.rect.y + 4, &v, TEXT, Font::Regular);
                    self.mute.draw(c, f == Some(Field::Mute));
                    c.text(self.mute.rect.right() + 12, self.mute.rect.y + 4, "Sessiz", TEXT, Font::Regular);
                }
            }
            2 => {
                Self::draw_heading(c, p, "Klavye", "Hem masaüstünde hem metin konsolunda geçerli");
                Self::label(c, self.layout.rect, "Düzen");
                self.layout.draw(c, f == Some(Field::Layout));
            }
            SEC_NET => {
                Self::draw_heading(c, p, "Ağ", "Arayüz durumu ve eth0 yapılandırması");
                let mut y = p.y + 64;
                let mut n = 0;
                while let Ok(i) = larp::net::interface(n) {
                    let (state, col) = if i.ip != [0; 4] {
                        ("bağlı", GREEN)
                    } else if i.up != 0 {
                        ("adres bekleniyor", YELLOW)
                    } else {
                        ("kapalı", MUTED)
                    };
                    c.text(p.x, y, &alloc::format!("eth{n}"), TEXT, Font::Regular);
                    c.circle(p.x + 56, y + 8, 4, col);
                    c.text(p.x + 68, y, state, TEXT_DIM, Font::Regular);
                    let ip = larp::net::fmt_ip;
                    let bits = u32::from_be_bytes(i.netmask).leading_ones();
                    c.text_fit(p.x + 220, y, &larp::net::fmt_mac(&i.mac), MUTED, Font::Regular, p.w - 220);
                    y += 24;
                    let line = alloc::format!("{}/{bits} · ağ geçidi {} · DNS {}", ip(&i.ip), ip(&i.gateway), ip(&i.dns));
                    c.text_fit(p.x, y, &line, TEXT, Font::Regular, p.w);
                    y += 32;
                    n += 1;
                }
                if n == 0 {
                    c.text(p.x, y, "Ağ kartı bulunamadı", MUTED, Font::Regular);
                    y += 32;
                }
                // Yapılandırma
                y += 8;
                c.text(p.x, y, "eth0 adresi", TEXT_DIM, Font::Regular);
                y += 24;
                self.net_mode.rect = Rect::new(p.x, y, p.w, self.net_mode.height());
                self.net_mode.draw(c, f == Some(Field::NetMode));
                y += self.net_mode.height() + 8;
                if self.net_mode.sel == 1 {
                    let labels = ["Adres/önek", "Ağ geçidi", "DNS"];
                    let widths = [148, 128, 128];
                    let mut x = p.x;
                    for (k, (t, fld)) in [(&mut self.net_ip, Field::NetIp), (&mut self.net_gw, Field::NetGw), (&mut self.net_dns, Field::NetDns)].into_iter().enumerate() {
                        c.text(x, y, labels[k], MUTED, Font::Regular);
                        t.rect = Rect::new(x, y + 20, widths[k], 32);
                        t.draw(c, f == Some(fld));
                        x += widths[k] + 12;
                    }
                    y += 64;
                }
                self.net_apply_btn = Rect::new(p.x, y + 8, 120, 32);
                let br = self.net_apply_btn;
                if f == Some(Field::NetApply) {
                    focus_ring(c, br, 8, WIN_BG);
                }
                button(c, br, "Uygula", if self.pressed == Some(Field::NetApply) { 2 } else { 0 }, true);
                self.net_btn = Rect::new(br.right() + 12, y + 8, 176, 32);
                let bt = self.net_btn;
                if f == Some(Field::NetTest) {
                    focus_ring(c, bt, 8, WIN_BG);
                }
                button(c, bt, "Bağlantıyı sına", if self.pressed == Some(Field::NetTest) { 2 } else { 0 }, false);
            }
            SEC_TIME => {
                Self::draw_heading(c, p, "Saat ve tarih", &self.clock.clone());
                Self::label(c, self.tz.rect, "Saat dilimi (ör. UTC+3, +03:00)");
                self.tz.draw(c, f == Some(Field::Tz));
                Self::label(c, self.ntp.rect, "NTP sunucusu");
                self.ntp.draw(c, f == Some(Field::Ntp));
                let br = self.save_time_rect();
                if f == Some(Field::SaveTime) {
                    focus_ring(c, br, 8, WIN_BG);
                }
                button(c, br, "Kaydet ve eşitle", if self.pressed == Some(Field::SaveTime) { 2 } else { 0 }, true);
                c.text(br.right() + 12, br.y + 8, "kök parolası ister", MUTED, Font::Regular);
            }
            _ => {
                let (sw, sh, sc) = (shared::SCREEN_W.load(Relaxed), shared::SCREEN_H.load(Relaxed), shared::SCALE.load(Relaxed));
                let info = alloc::format!("Şu an {}×{}, ölçek {}×", sw * sc, sh * sc, sc);
                Self::draw_heading(c, p, "Ekran", &info);
                Self::label(c, self.scale.rect, "Ölçek");
                self.scale.draw(c, f == Some(Field::Scale));
                let br = self.save_scale_rect();
                if f == Some(Field::SaveScale) {
                    focus_ring(c, br, 8, WIN_BG);
                }
                button(c, br, "Kaydet", if self.pressed == Some(Field::SaveScale) { 2 } else { 0 }, true);
                c.text_fit(br.x, br.bottom() + 12, "Kök parolası ister; masaüstü yeniden açılınca geçerli olur", MUTED, Font::Regular, p.w);
            }
        }
        if let Some(n) = &self.note {
            c.text(p.x, self.h - PAD - 16, n, TEXT_DIM, Font::Regular);
        }
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        if ev.code == key::TAB {
            self.focus = next_focus(self.focus, self.fields().len(), ev);
            self.dirty = true;
            return;
        }
        let f = self.focused_field();
        let changed = match f {
            Field::Nav => {
                let c = self.nav.key(ev);
                if c {
                    self.note = None;
                }
                c
            }
            Field::Wall => self.wall.key(ev),
            Field::WallImg => self.wall_img.key(ev),
            Field::Volume => self.volume.key(ev),
            Field::Mute => self.mute.key(ev),
            Field::Layout => self.layout.key(ev),
            Field::Tz => self.tz.key(ev),
            Field::Ntp => self.ntp.key(ev),
            Field::Scale => self.scale.key(ev),
            Field::NetMode => self.net_mode.key(ev),
            Field::NetIp => self.net_ip.key(ev),
            Field::NetGw => self.net_gw.key(ev),
            Field::NetDns => self.net_dns.key(ev),
            Field::SaveTime | Field::SaveScale | Field::NetTest | Field::NetApply => {
                if matches!(ev.code, key::ENTER | key::KP_ENTER | key::SPACE) {
                    self.apply(f, ctx);
                    self.dirty = true;
                }
                false
            }
        };
        if changed {
            if !matches!(f, Field::Tz | Field::Ntp | Field::Scale | Field::Nav | Field::NetMode | Field::NetIp | Field::NetGw | Field::NetDns) {
                self.apply(f, ctx);
            }
            self.dirty = true;
        } else if matches!(f, Field::NetIp | Field::NetGw | Field::NetDns) && matches!(ev.code, key::ENTER | key::KP_ENTER) {
            self.apply(Field::NetApply, ctx);
            self.dirty = true;
        } else if matches!(f, Field::Tz | Field::Ntp) && matches!(ev.code, key::ENTER | key::KP_ENTER) {
            self.apply(Field::SaveTime, ctx);
            self.dirty = true;
        }
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if self.nav.mouse(ev) {
            self.note = None;
            self.focus = 0;
            self.dirty = true;
            return;
        }
        let fields = self.fields();
        let mut hit: Option<(Field, bool)> = None;
        for &f in &fields {
            let changed = match f {
                Field::Wall => self.wall.mouse(ev),
                Field::WallImg => self.wall_img.mouse(ev),
                Field::Volume => self.volume.mouse(ev),
                Field::Mute => self.mute.mouse(ev),
                Field::Layout => self.layout.mouse(ev),
                Field::Tz => self.tz.mouse(ev),
                Field::Ntp => self.ntp.mouse(ev),
                Field::Scale => self.scale.mouse(ev),
                Field::NetMode => self.net_mode.mouse(ev),
                Field::NetIp => self.net_ip.mouse(ev),
                Field::NetGw => self.net_gw.mouse(ev),
                Field::NetDns => self.net_dns.mouse(ev),
                Field::SaveTime | Field::SaveScale | Field::NetTest | Field::NetApply => {
                    let r = match f {
                        Field::SaveTime => self.save_time_rect(),
                        Field::NetTest => self.net_test_rect(),
                        Field::NetApply => self.net_apply_btn,
                        _ => self.save_scale_rect(),
                    };
                    let down = matches!(ev.kind, MouseKind::Down) && ev.button == 1 && r.contains(ev.x, ev.y);
                    if down {
                        self.pressed = Some(f);
                    }
                    down
                }
                Field::Nav => false,
            };
            if changed {
                hit = Some((f, true));
                break;
            }
        }
        if let Some((f, _)) = hit {
            if matches!(ev.kind, MouseKind::Down) {
                self.focus = fields.iter().position(|&x| x == f).unwrap_or(0);
            }
            if !matches!(f, Field::Tz | Field::Ntp | Field::Scale | Field::NetMode | Field::NetIp | Field::NetGw | Field::NetDns) {
                self.apply(f, ctx);
            }
            self.dirty = true;
        }
        if matches!(ev.kind, MouseKind::Up) && self.pressed.take().is_some() {
            self.dirty = true;
        }
        if matches!(ev.kind, MouseKind::Move) && self.nav.hover.is_some() {
            self.dirty = true;
        }
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.update_clock();
        // Ses panelden ya da `volume` komutuyla değişmiş olabilir.
        let (v, m) = (shared::VOLUME.load(Relaxed) as i32, shared::MUTED.load(Relaxed));
        if self.section() == 1 && self.focused_field() != Field::Volume && (v != self.volume.value && !m || m != self.mute.on) {
            if !m {
                self.volume.value = v;
            }
            self.mute.on = m;
            self.dirty = true;
        }
    }
}
