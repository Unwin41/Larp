//! Saat: analog/dijital saat ve dünya saatleri, takvim, alarm, kronometre
//! ve zamanlayıcı.
//!
//! Alarmlar `~/.config/saat.conf` dosyasında saklanır ve uygulama açıkken
//! (simge durumundayken de) çalar. Kronometre ve zamanlayıcı tekdüze
//! saati kullanır; sistem saati değişse de şaşmaz.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::{Canvas, Font, Rect, Style, mix};
use gui::icons::Icon;
use gui::theme::*;
use gui::widgets::{Button, InputEvent, MessageBox, Switch, Tabs, TextInput};
use larp::time::{self, DateTime};

const TOP: i32 = 58;
const PAD: i32 = 26;

/// Dünya saatleri: (şehir, UTC farkı dakika)
fn world() -> [(&'static str, i32); 6] {
    [(dil!("Londra", "London"), 0), ("Berlin", 60), ("Dubai", 240), ("Tokyo", 540), ("New York", -300), ("Los Angeles", -480)]
}

/// Resmî tatiller (sabit tarihli): (ay, gün, ad)
fn holidays() -> [(u8, u8, &'static str); 7] {
    [
    (1, 1, dil!("Yılbaşı", "New Year's Day")),
    (4, 23, dil!("Ulusal Egemenlik ve Çocuk Bayramı", "National Sovereignty and Children's Day")),
    (5, 1, dil!("Emek ve Dayanışma Günü", "Labour and Solidarity Day")),
    (5, 19, dil!("Atatürk'ü Anma, Gençlik ve Spor Bayramı", "Commemoration of Atatürk, Youth and Sports Day")),
    (7, 15, dil!("Demokrasi ve Millî Birlik Günü", "Democracy and National Unity Day")),
    (8, 30, dil!("Zafer Bayramı", "Victory Day")),
    (10, 29, dil!("Cumhuriyet Bayramı", "Republic Day")),
]
}

fn day_short() -> [&'static str; 7] {
    [dil!("Pzt", "Mon"), dil!("Sal", "Tue"), dil!("Çar", "Wed"), dil!("Per", "Thu"), dil!("Cum", "Fri"), dil!("Cmt", "Sat"), dil!("Paz", "Sun")]
}
/// Ertelenmiş alarmın etiketi mi (alarm dosyası başka dilde yazılmış olabilir)
fn snoozed(label: &str) -> bool {
    label.ends_with("(ertelendi)") || label.ends_with("(snoozed)")
}

fn months() -> [&'static str; 12] {
    [dil!("Ocak", "January"), dil!("Şubat", "February"), dil!("Mart", "March"), dil!("Nisan", "April"), dil!("Mayıs", "May"), dil!("Haziran", "June"), dil!("Temmuz", "July"), dil!("Ağustos", "August"), dil!("Eylül", "September"), dil!("Ekim", "October"), dil!("Kasım", "November"), dil!("Aralık", "December")]
}

fn days_in_month(y: u32, m: u8) -> u8 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// Ayın ilk gününün haftanın kaçıncı günü olduğu (0 = Pazartesi)
fn first_weekday(y: u32, m: u8) -> u8 {
    let d = DateTime { year: y, month: m, day: 1, hour: 12, minute: 0, second: 0, weekday: 0 };
    d.to_unix().map(|t| DateTime::from_unix(t).weekday).unwrap_or(0)
}

fn now_ms() -> u64 {
    time::monotonic_ns() / 1_000_000
}

/// Ses dosyasını arka planda (çıktısız) çalar.
fn play(name: &str, children: &mut Vec<u64>) {
    if !larp::fs::exists("/dev/dsp") {
        return;
    }
    let path = format!("/usr/share/sounds/{name}.wav");
    if let Ok(c) = larp::process::Command::new("/bin/play").args(["-q", path.as_str()]).spawn() {
        children.push(c.pid);
    }
}

fn fmt_ms(ms: u64, centi: bool) -> String {
    let (h, m, s) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
    let mut out = if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") };
    if centi {
        out.push_str(&format!(",{:02}", ms / 10 % 100));
    }
    out
}

struct Alarm {
    hour: u8,
    minute: u8,
    label: String,
    on: bool,
    /// En son çaldığı gün (aynı dakikada tekrar çalmasın)
    last: Option<(u32, u8, u8)>,
    switch: Switch,
    del: Rect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Clock,
    Calendar,
    Alarm,
    Stopwatch,
    Timer,
}

const TABS: [Tab; 5] = [Tab::Clock, Tab::Calendar, Tab::Alarm, Tab::Stopwatch, Tab::Timer];

struct Ringing {
    text: String,
    sound: &'static str,
    next_sound: u64,
    is_alarm: bool,
}

struct ClockApp {
    tabs: Tabs,
    tab: Tab,
    // Takvim
    cal: (u32, u8),
    cal_sel: Option<u8>,
    cal_cells: Vec<(Rect, u8)>,
    b_prev: Button,
    b_next: Button,
    b_today: Button,
    // Alarm
    alarms: Vec<Alarm>,
    a_time: TextInput,
    a_label: TextInput,
    b_add: Button,
    a_err: String,
    // Kronometre
    sw_start: Option<u64>,
    sw_acc: u64,
    laps: Vec<u64>,
    b_sw_main: Button,
    b_sw_lap: Button,
    // Zamanlayıcı
    tm_total: u64,
    tm_left: u64,
    tm_end: Option<u64>,
    b_presets: Vec<(Button, u64)>,
    b_minus: Button,
    b_plus: Button,
    b_tm_main: Button,
    b_tm_reset: Button,
    // Çalan alarm/zamanlayıcı
    ringing: Option<Ringing>,
    ring_box: Option<MessageBox>,
    close_box: Option<MessageBox>,
    children: Vec<u64>,
    w: i32,
    h: i32,
    dirty: bool,
}

fn conf_path() -> String {
    let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
    format!("{home}/.config/saat.conf")
}

fn parse_hm(s: &str) -> Option<(u8, u8)> {
    let s = s.trim();
    let (h, m) = s.split_once([':', '.']).unwrap_or((s, "0"));
    let h: u8 = h.trim().parse().ok()?;
    let m: u8 = m.trim().parse().ok()?;
    (h < 24 && m < 60).then_some((h, m))
}

impl ClockApp {
    fn new() -> ClockApp {
        let t = DateTime::now();
        let mut a = ClockApp {
            tabs: Tabs::new(&[dil!("Saat", "Clock"), dil!("Takvim", "Calendar"), "Alarm", dil!("Kronometre", "Stopwatch"), dil!("Zamanlayıcı", "Timer")]),
            tab: Tab::Clock,
            cal: (t.year, t.month),
            cal_sel: Some(t.day),
            cal_cells: Vec::new(),
            b_prev: Button::new("‹"),
            b_next: Button::new("›"),
            b_today: Button::new(dil!("Bugün", "Today")),
            alarms: Vec::new(),
            a_time: TextInput::new("07:30"),
            a_label: TextInput::new(dil!("Etiket (isteğe bağlı)", "Label (optional)")),
            b_add: Button::new(dil!("Alarm ekle", "Add alarm")).accent(),
            a_err: String::new(),
            sw_start: None,
            sw_acc: 0,
            laps: Vec::new(),
            b_sw_main: Button::new(dil!("Başlat", "Start")).accent(),
            b_sw_lap: Button::new(dil!("Tur", "Lap")),
            tm_total: 5 * 60_000,
            tm_left: 5 * 60_000,
            tm_end: None,
            b_presets: [1u64, 3, 5, 10, 25, 60].iter().map(|&m| (Button::new(&dil!(format!("{m} dk" => "{m} min"))), m * 60_000)).collect(),
            b_minus: Button::new(dil!("− 1 dk", "− 1 min")),
            b_plus: Button::new(dil!("+ 1 dk", "+ 1 min")),
            b_tm_main: Button::new(dil!("Başlat", "Start")).accent(),
            b_tm_reset: Button::new(dil!("Sıfırla", "Reset")),
            ringing: None,
            ring_box: None,
            close_box: None,
            children: Vec::new(),
            w: 0,
            h: 0,
            dirty: true,
        };
        a.load();
        a
    }

    fn load(&mut self) {
        let Ok(text) = larp::fs::read_to_string(&conf_path()) else { return };
        for line in text.lines() {
            // alarm=07:30,1,Etiket
            let Some(v) = line.strip_prefix("alarm=") else { continue };
            let mut parts = v.splitn(3, ',');
            let (Some(hm), Some(on)) = (parts.next(), parts.next()) else { continue };
            let Some((hour, minute)) = parse_hm(hm) else { continue };
            let on = on == "1";
            self.alarms.push(Alarm {
                hour,
                minute,
                label: parts.next().unwrap_or("").to_string(),
                on,
                last: None,
                switch: Switch::new(on),
                del: Rect::default(),
            });
        }
        self.sort_alarms();
    }

    fn save(&self) {
        let mut s = String::from("# Saat uygulamasının alarmları\n");
        for a in &self.alarms {
            s.push_str(&format!("alarm={:02}:{:02},{},{}\n", a.hour, a.minute, if a.on { 1 } else { 0 }, a.label));
        }
        let path = conf_path();
        if let Some((dir, _)) = path.rsplit_once('/') {
            let _ = larp::fs::create_dir_all(dir);
        }
        let _ = larp::fs::write(&path, s.as_bytes());
    }

    fn sort_alarms(&mut self) {
        self.alarms.sort_by_key(|a| (a.hour, a.minute));
    }

    fn stopwatch_ms(&self) -> u64 {
        self.sw_acc + self.sw_start.map(|s| now_ms() - s).unwrap_or(0)
    }

    fn timer_left(&self) -> u64 {
        match self.tm_end {
            Some(e) => e.saturating_sub(now_ms()),
            None => self.tm_left,
        }
    }

    fn ring(&mut self, title: String, text: String, sound: &'static str, is_alarm: bool, ctx: &mut Ctx) {
        ctx.actions.push(Action::Notify { title: title.clone(), body: text.clone() });
        let _ = &title;
        let buttons: &[&str] = if is_alarm { &[dil!("Kapat", "Close"), dil!("5 dk ertele", "Snooze 5 min")] } else { &[dil!("Tamam", "OK")] };
        self.ring_box = Some(MessageBox::new(&title, &text, buttons));
        self.ringing = Some(Ringing { text, sound, next_sound: 0, is_alarm });
        self.dirty = true;
    }

    fn stop_ring(&mut self, snooze: bool) {
        if let Some(r) = self.ringing.take()
            && snooze
            && r.is_alarm
        {
            let t = DateTime::now();
            let total = (t.hour as u32 * 60 + t.minute as u32 + 5) % (24 * 60);
            let label = dil!(format!("{} (ertelendi)" => "{} (snoozed)", r.text.trim_end_matches(" (ertelendi)").trim_end_matches(" (snoozed)")));
            self.alarms.push(Alarm {
                hour: (total / 60) as u8,
                minute: (total % 60) as u8,
                label,
                on: true,
                last: None,
                switch: Switch::new(true),
                del: Rect::default(),
            });
            self.sort_alarms();
            self.save();
        }
        self.ring_box = None;
        self.dirty = true;
    }

    fn check_alarms(&mut self, ctx: &mut Ctx) {
        let t = DateTime::now();
        let today = (t.year, t.month, t.day);
        let mut fire = None;
        for a in self.alarms.iter_mut() {
            if a.on && a.hour == t.hour && a.minute == t.minute && a.last != Some(today) {
                a.last = Some(today);
                // Ertelenmiş alarm tek seferliktir
                if snoozed(&a.label) {
                    a.on = false;
                    a.switch.on = false;
                }
                fire = Some((a.hour, a.minute, a.label.clone()));
            }
        }
        if let Some((h, m, label)) = fire {
            self.alarms.retain(|a| !(snoozed(&a.label) && !a.on));
            self.save();
            let text = if label.is_empty() { String::from("Alarm") } else { label };
            self.ring(format!("Alarm — {h:02}:{m:02}"), text, "alarm", true, ctx);
        }
    }

    fn add_alarm(&mut self) {
        let Some((hour, minute)) = parse_hm(&self.a_time.text) else {
            self.a_err = String::from(dil!("Saati SS:DD biçiminde yazın (ör. 07:30)", "Type the time as HH:MM (e.g. 07:30)"));
            self.dirty = true;
            return;
        };
        let label: String = self.a_label.text.replace(['\n', ','], " ").trim().to_string();
        self.alarms.push(Alarm { hour, minute, label, on: true, last: None, switch: Switch::new(true), del: Rect::default() });
        self.sort_alarms();
        self.save();
        self.a_time.set_text("");
        self.a_label.set_text("");
        self.a_err.clear();
        self.dirty = true;
    }

    fn sw_toggle(&mut self) {
        match self.sw_start.take() {
            Some(s) => self.sw_acc += now_ms() - s,
            None => self.sw_start = Some(now_ms()),
        }
        self.dirty = true;
    }

    fn sw_lap_or_reset(&mut self) {
        if self.sw_start.is_some() {
            self.laps.insert(0, self.stopwatch_ms());
        } else {
            self.sw_acc = 0;
            self.laps.clear();
        }
        self.dirty = true;
    }

    fn tm_toggle(&mut self) {
        match self.tm_end.take() {
            Some(e) => self.tm_left = e.saturating_sub(now_ms()),
            None => {
                if self.tm_left == 0 {
                    self.tm_left = self.tm_total;
                }
                self.tm_end = Some(now_ms() + self.tm_left);
            }
        }
        self.dirty = true;
    }

    fn tm_set(&mut self, ms: u64) {
        self.tm_end = None;
        self.tm_total = ms.clamp(1_000, 24 * 3_600_000);
        self.tm_left = self.tm_total;
        self.dirty = true;
    }

    fn content(&self) -> Rect {
        Rect::new(0, TOP, self.w, self.h - TOP)
    }

    // ───────────────────────── Çizim ─────────────────────────

    fn paint_face(c: &mut Canvas, cx: i32, cy: i32, r: i32, t: &DateTime, sub_ms: u32) {
        c.circle(cx, cy, r + 6, INSET);
        c.circle(cx, cy, r, SURFACE);
        c.circle(cx, cy, r - 3, SURFACE);
        // Çentikler
        for i in 0..60 {
            let a = i as f32 * core::f32::consts::PI / 30.0;
            let (s, co) = (gui::libm::sinf(a), gui::libm::cosf(a));
            let (r0, wq, col) = if i % 5 == 0 { (r as f32 - 18.0, 10, TEXT) } else { (r as f32 - 9.0, 4, MUTED) };
            let r1 = r as f32 - 5.0;
            c.line_q(
                ((cx as f32 + s * r0) * 4.0) as i32,
                ((cy as f32 - co * r0) * 4.0) as i32,
                ((cx as f32 + s * r1) * 4.0) as i32,
                ((cy as f32 - co * r1) * 4.0) as i32,
                wq,
                col,
            );
        }
        // Rakamlar
        for n in 1..=12 {
            let a = n as f32 * core::f32::consts::PI / 6.0;
            let rr = r as f32 - 36.0;
            let s = n.to_string();
            let f = Font::Bold;
            let (tw, th) = (f.width(&s), f.height());
            c.text(
                (cx as f32 + gui::libm::sinf(a) * rr) as i32 - tw / 2,
                (cy as f32 - gui::libm::cosf(a) * rr) as i32 - th / 2,
                &s,
                TEXT_DIM,
                f,
            );
        }
        let sec = t.second as f32 + sub_ms as f32 / 1000.0;
        let min = t.minute as f32 + sec / 60.0;
        let hour = (t.hour % 12) as f32 + min / 60.0;
        let hand = |c: &mut Canvas, frac: f32, len: f32, back: f32, w4: i32, col: u32| {
            let a = frac * 2.0 * core::f32::consts::PI;
            let (s, co) = (gui::libm::sinf(a), gui::libm::cosf(a));
            c.line_q(
                ((cx as f32 - s * back) * 4.0) as i32,
                ((cy as f32 + co * back) * 4.0) as i32,
                ((cx as f32 + s * len) * 4.0) as i32,
                ((cy as f32 - co * len) * 4.0) as i32,
                w4,
                col,
            );
        };
        hand(c, hour / 12.0, r as f32 * 0.5, 10.0, 26, WHITE);
        hand(c, min / 60.0, r as f32 * 0.74, 12.0, 18, TEXT);
        hand(c, sec / 60.0, r as f32 * 0.82, 20.0, 7, ORANGE);
        c.circle(cx, cy, 6, ORANGE);
        c.circle(cx, cy, 2, SURFACE);
    }

    fn paint_clock(&mut self, c: &mut Canvas, r: Rect) {
        let t = DateTime::now();
        let sub = (time::unix_time_ns() / 1_000_000 % 1000) as u32;
        let rad = ((r.h - 60) / 2).min(r.w / 4).clamp(60, 170);
        let cx = r.x + PAD + rad + 10;
        let cy = r.y + r.h / 2;
        Self::paint_face(c, cx, cy, rad, &t, sub);
        // Dijital saat ve tarih
        let x = cx + rad + 44;
        let big = Font::Px(Style::Bold, 56);
        let clock = format!("{:02}:{:02}", t.hour, t.minute);
        c.text(x, r.y + 36, &clock, WHITE, big);
        let cw = big.width(&clock);
        c.text(x + cw + 8, r.y + 36 + big.height() - Font::Large.height() - 8, &format!(":{:02}", t.second), MUTED, Font::Large);
        let date = format!("{} {} {}, {}", t.day, t.month_name(), t.year, t.weekday_name());
        c.text(x, r.y + 36 + big.height() + 4, &date, TEXT_DIM, Font::Regular);
        let tz = time::tz_name(time::tz_offset());
        c.text(x, r.y + 36 + big.height() + 28, &dil!(format!("Yerel saat ({tz})" => "Local time ({tz})")), MUTED, Font::Small);
        // Dünya saatleri
        let mut y = r.y + 36 + big.height() + 64;
        c.text(x, y, dil!("Dünya saatleri", "World clocks"), TEXT, Font::Bold);
        y += 28;
        let utc = time::unix_time() as i64;
        let local_off = time::tz_offset();
        let w = r.right() - PAD - x;
        for (city, off) in world().iter() {
            if y + 34 > r.bottom() - 10 {
                break;
            }
            let wt = DateTime::from_unix((utc + *off as i64 * 60).max(0) as u64);
            let row = Rect::new(x, y, w, 34);
            c.round_rect(row, 8, SURFACE);
            c.text(row.x + 14, row.y + 8, city, TEXT, Font::Regular);
            let diff = (*off as i64 * 60 - local_off) / 60;
            let dtxt = if diff == 0 {
                String::from(dil!("aynı saat", "same time"))
            } else if diff % 60 == 0 {
                dil!(format!("{}{} sa" => "{}{} h", if diff > 0 { "+" } else { "−" }, diff.abs() / 60))
            } else {
                format!("{}{}:{:02}", if diff > 0 { "+" } else { "−" }, diff.abs() / 60, diff.abs() % 60)
            };
            let hm = format!("{:02}:{:02}", wt.hour, wt.minute);
            let hw = Font::Bold.width(&hm);
            c.text(row.right() - 14 - hw, row.y + 8, &hm, WHITE, Font::Bold);
            let dw = Font::Small.width(&dtxt);
            c.text(row.right() - 28 - hw - dw, row.y + 10, &dtxt, MUTED, Font::Small);
            y += 40;
        }
    }

    fn paint_calendar(&mut self, c: &mut Canvas, r: Rect) {
        let (y0, m0) = self.cal;
        let today = DateTime::now();
        let title = format!("{} {}", months()[m0 as usize - 1], y0);
        c.text(r.x + PAD, r.y + 14, &title, WHITE, Font::LargeBold);
        let bx = r.right() - PAD;
        let tw = self.b_today.pref_w();
        self.b_next.rect = Rect::new(bx - 36, r.y + 12, 36, 32);
        self.b_prev.rect = Rect::new(bx - 76, r.y + 12, 36, 32);
        self.b_today.rect = Rect::new(bx - 84 - tw, r.y + 12, tw, 32);
        self.b_prev.paint(c);
        self.b_next.paint(c);
        self.b_today.paint(c);
        let info_w = 250;
        let grid = Rect::new(r.x + PAD, r.y + 62, r.w - 3 * PAD - info_w, r.h - 62 - PAD);
        let cw = grid.w / 7;
        let head_h = 26;
        for (i, d) in day_short().iter().enumerate() {
            let w = Font::SmallBold.width(d);
            c.text(grid.x + i as i32 * cw + (cw - w) / 2, grid.y, d, if i >= 5 { ACCENT_2 } else { MUTED }, Font::SmallBold);
        }
        let ch = ((grid.h - head_h) / 6).min(cw);
        let first = first_weekday(y0, m0) as i32;
        let days = days_in_month(y0, m0) as i32;
        self.cal_cells.clear();
        for d in 1..=days {
            let idx = first + d - 1;
            let (col, row) = (idx % 7, idx / 7);
            let cell = Rect::new(grid.x + col * cw + 2, grid.y + head_h + row * ch + 2, cw - 4, ch - 4);
            self.cal_cells.push((cell, d as u8));
            let is_today = today.year == y0 && today.month == m0 && today.day as i32 == d;
            let sel = self.cal_sel == Some(d as u8);
            let holiday = holidays().iter().any(|(m, dd, _)| *m == m0 && *dd as i32 == d);
            if is_today {
                c.round_rect(cell, 8, ACCENT);
            } else if sel {
                c.round_rect(cell, 8, SELECTION);
            } else {
                c.round_rect(cell, 8, SURFACE);
            }
            let s = d.to_string();
            let f = if is_today { Font::Bold } else { Font::Regular };
            let col_txt = if is_today {
                INSET
            } else if holiday {
                RED
            } else if col >= 5 {
                ACCENT_2
            } else {
                TEXT
            };
            c.text(cell.x + 8, cell.y + 6, &s, col_txt, f);
            if holiday {
                c.circle(cell.right() - 9, cell.bottom() - 9, 3, if is_today { INSET } else { RED });
            }
            if self.alarms.iter().any(|a| a.on) && is_today {
                // Bugün etkin alarm var
                c.circle(cell.x + 10, cell.bottom() - 9, 3, INSET);
            }
        }
        // Sağda seçili gün bilgisi
        let info = Rect::new(r.right() - PAD - info_w, grid.y, info_w, grid.h);
        c.round_rect(info, 12, SURFACE);
        if let Some(d) = self.cal_sel {
            let wd = (first + d as i32 - 1) % 7;
            let names = [dil!("Pazartesi", "Monday"), dil!("Salı", "Tuesday"), dil!("Çarşamba", "Wednesday"), dil!("Perşembe", "Thursday"), dil!("Cuma", "Friday"), dil!("Cumartesi", "Saturday"), dil!("Pazar", "Sunday")];
            c.text(info.x + 18, info.y + 18, &d.to_string(), WHITE, Font::Px(Style::Bold, 48));
            c.text(info.x + 18, info.y + 80, &format!("{} {}", months()[m0 as usize - 1], y0), TEXT, Font::Regular);
            c.text(info.x + 18, info.y + 102, names[wd as usize], TEXT_DIM, Font::Regular);
            let mut y = info.y + 140;
            if let Some((_, _, name)) = holidays().iter().find(|(m, dd, _)| *m == m0 && *dd == d) {
                c.round_rect(Rect::new(info.x + 14, y, info.w - 28, 4), 2, RED);
                y += 14;
                for l in gui::gfx::wrap(name, Font::Regular, info.w - 36) {
                    c.text(info.x + 18, y, &l, TEXT, Font::Regular);
                    y += 22;
                }
                c.text(info.x + 18, y, dil!("Resmî tatil", "Public holiday"), MUTED, Font::Small);
                y += 30;
            }
            // Bugüne uzaklık
            let target = DateTime { year: y0, month: m0, day: d, hour: 12, minute: 0, second: 0, weekday: 0 }.to_unix();
            let now_d = DateTime { year: today.year, month: today.month, day: today.day, hour: 12, minute: 0, second: 0, weekday: 0 }
                .to_unix();
            if let (Some(a), Some(b)) = (target, now_d) {
                let diff = (a as i64 - b as i64) / 86400;
                let s = match diff {
                    0 => String::from(dil!("Bugün", "Today")),
                    1 => String::from(dil!("Yarın", "Tomorrow")),
                    -1 => String::from(dil!("Dün", "Yesterday")),
                    d if d > 0 => dil!(format!("{d} gün sonra" => "in {d} days")),
                    d => dil!(format!("{} gün önce" => "{} days ago", -d)),
                };
                c.text(info.x + 18, y, &s, ACCENT, Font::Bold);
            }
        }
    }

    fn paint_alarm(&mut self, c: &mut Canvas, r: Rect) {
        let x = r.x + PAD;
        let w = r.w - 2 * PAD;
        // Ekleme satırı
        c.text(x, r.y + 14, dil!("Yeni alarm", "New alarm"), TEXT_DIM, Font::Small);
        let y = r.y + 36;
        self.a_time.rect = Rect::new(x, y, 96, 36);
        self.a_time.paint(c);
        let bw = self.b_add.pref_w();
        self.a_label.rect = Rect::new(x + 108, y, w - 108 - bw - 12, 36);
        self.a_label.paint(c);
        self.b_add.rect = Rect::new(x + w - bw, y + 1, bw, 34);
        self.b_add.paint(c);
        let mut ly = y + 46;
        if !self.a_err.is_empty() {
            c.text(x, ly, &self.a_err, RED, Font::Small);
        }
        ly += 24;
        if self.alarms.is_empty() {
            let msg = dil!("Henüz alarm yok", "No alarms yet");
            let mw = Font::Large.width(msg);
            c.text(r.x + (r.w - mw) / 2, ly + 60, msg, MUTED, Font::Large);
            let sub = dil!("Saat uygulaması açıkken (simge durumunda da) alarmlar çalar.", "Alarms ring while the clock app is open, even when minimized.");
            let sw = Font::Small.width(sub);
            c.text(r.x + (r.w - sw) / 2, ly + 92, sub, MUTED, Font::Small);
            return;
        }
        for a in self.alarms.iter_mut() {
            if ly + 64 > r.bottom() {
                break;
            }
            let row = Rect::new(x, ly, w, 64);
            c.round_rect(row, 10, SURFACE);
            let hm = format!("{:02}:{:02}", a.hour, a.minute);
            let big = Font::Px(Style::Bold, 30);
            c.text(row.x + 18, row.y + (64 - big.height()) / 2, &hm, if a.on { WHITE } else { MUTED }, big);
            let lx = row.x + 30 + big.width(&hm);
            let label = if a.label.is_empty() { "Alarm" } else { a.label.as_str() };
            c.text_fit(lx, row.y + 14, label, if a.on { TEXT } else { MUTED }, Font::Regular, row.w - (lx - row.x) - 130);
            c.text(lx, row.y + 36, if a.on { dil!("Her gün", "Every day") } else { dil!("Kapalı", "Off") }, MUTED, Font::Small);
            a.switch.rect = Rect::new(row.right() - 18 - Switch::W - 40, row.y, Switch::W, 64);
            a.switch.paint(c);
            a.del = Rect::new(row.right() - 46, row.y + 18, 28, 28);
            c.round_rect(a.del, 6, SURFACE_2);
            let (dx, dy) = (a.del.x + 14, a.del.y + 14);
            c.line(dx - 5, dy - 5, dx + 5, dy + 5, 2, TEXT_DIM);
            c.line(dx - 5, dy + 5, dx + 5, dy - 5, 2, TEXT_DIM);
            ly += 74;
        }
    }

    fn paint_stopwatch(&mut self, c: &mut Canvas, r: Rect) {
        let ms = self.stopwatch_ms();
        let big = Font::Px(Style::Bold, 72);
        let s = fmt_ms(ms, true);
        let tw = big.width(&s);
        let ty = r.y + 40;
        c.text(r.x + (r.w - tw) / 2, ty, &s, WHITE, big);
        let by = ty + big.height() + 24;
        self.b_sw_main.label = String::from(if self.sw_start.is_some() { dil!("Durdur", "Stop") } else if self.sw_acc > 0 { dil!("Sürdür", "Resume") } else { dil!("Başlat", "Start") });
        self.b_sw_lap.label = String::from(if self.sw_start.is_some() { dil!("Tur", "Lap") } else { dil!("Sıfırla", "Reset") });
        self.b_sw_lap.enabled = self.sw_start.is_some() || self.sw_acc > 0;
        let bw = 130;
        self.b_sw_main.rect = Rect::new(r.x + r.w / 2 - bw - 8, by, bw, 38);
        self.b_sw_lap.rect = Rect::new(r.x + r.w / 2 + 8, by, bw, 38);
        self.b_sw_main.paint(c);
        self.b_sw_lap.paint(c);
        // Turlar
        let mut y = by + 62;
        let lw = 420.min(r.w - 2 * PAD);
        let lx = r.x + (r.w - lw) / 2;
        let n = self.laps.len();
        let deltas: Vec<u64> = (0..n).map(|i| self.laps[i] - self.laps.get(i + 1).copied().unwrap_or(0)).collect();
        let (best, worst) = if n >= 2 {
            (deltas.iter().copied().min(), deltas.iter().copied().max())
        } else {
            (None, None)
        };
        for (i, total) in self.laps.iter().enumerate() {
            if y + 32 > r.bottom() - 8 {
                break;
            }
            let row = Rect::new(lx, y, lw, 32);
            if i % 2 == 0 {
                c.round_rect(row, 6, SURFACE);
            }
            let d = deltas[i];
            let col = if Some(d) == best {
                GREEN
            } else if Some(d) == worst {
                RED
            } else {
                TEXT
            };
            c.text(row.x + 14, row.y + 7, &dil!(format!("Tur {}" => "Lap {}", n - i)), TEXT_DIM, Font::Regular);
            let ds = fmt_ms(d, true);
            c.text(row.x + lw / 2 - Font::Mono.width(&ds) / 2, row.y + 7, &ds, col, Font::Mono);
            let ts = fmt_ms(*total, true);
            c.text(row.right() - 14 - Font::Mono.width(&ts), row.y + 7, &ts, MUTED, Font::Mono);
            y += 34;
        }
    }

    fn paint_timer(&mut self, c: &mut Canvas, r: Rect) {
        let left = self.timer_left();
        let rad = ((r.h - 140) / 2).clamp(70, 140);
        let cx = r.x + r.w / 2;
        let cy = r.y + 24 + rad;
        // Halka: kalan oran
        c.circle(cx, cy, rad, SURFACE_2);
        c.circle(cx, cy, rad - 12, WIN_BG);
        let frac = if self.tm_total > 0 { left as f32 / self.tm_total as f32 } else { 0.0 };
        let steps = 180;
        let rr = rad as f32 - 6.0;
        let lit = (frac * steps as f32) as i32;
        for i in 0..lit {
            let a0 = i as f32 / steps as f32 * 2.0 * core::f32::consts::PI;
            let a1 = (i + 1) as f32 / steps as f32 * 2.0 * core::f32::consts::PI;
            let col = mix(ACCENT, ACCENT_2, (i * 255 / steps) as u32);
            c.line_q(
                ((cx as f32 + gui::libm::sinf(a0) * rr) * 4.0) as i32,
                ((cy as f32 - gui::libm::cosf(a0) * rr) * 4.0) as i32,
                ((cx as f32 + gui::libm::sinf(a1) * rr) * 4.0) as i32,
                ((cy as f32 - gui::libm::cosf(a1) * rr) * 4.0) as i32,
                44,
                col,
            );
        }
        let big = Font::Px(Style::Bold, 52);
        let s = fmt_ms(left + 999, false);
        let tw = big.width(&s);
        c.text(cx - tw / 2, cy - big.height() / 2 - 8, &s, WHITE, big);
        let sub = if self.tm_end.is_some() {
            let end = DateTime::from_unix_local(time::unix_time() + left / 1000);
            dil!(format!("Bitiş {:02}:{:02}" => "Ends {:02}:{:02}", end.hour, end.minute))
        } else {
            dil!(format!("Toplam {}" => "Total {}", fmt_ms(self.tm_total, false)))
        };
        let sw = Font::Small.width(&sub);
        c.text(cx - sw / 2, cy + big.height() / 2, &sub, MUTED, Font::Small);
        // Hazır süreler ve ayar düğmeleri
        let running = self.tm_end.is_some();
        let mut y = cy + rad + 20;
        let total_w: i32 = self.b_presets.iter().map(|(b, _)| b.pref_w() + 8).sum::<i32>() - 8;
        let mut x = cx - total_w / 2;
        for (b, ms) in self.b_presets.iter_mut() {
            let w = b.pref_w();
            b.rect = Rect::new(x, y, w, 32);
            b.active = *ms == self.tm_total;
            b.enabled = !running;
            b.paint(c);
            x += w + 8;
        }
        y += 44;
        let bw = 110;
        let total = 4 * bw + 3 * 10;
        let mut x = cx - total / 2;
        self.b_tm_main_label(running);
        for b in [&mut self.b_minus, &mut self.b_tm_main, &mut self.b_tm_reset, &mut self.b_plus] {
            b.rect = Rect::new(x, y, bw, 36);
            x += bw + 10;
        }
        self.b_minus.enabled = !running;
        self.b_plus.enabled = !running;
        self.b_tm_reset.enabled = running || self.tm_left != self.tm_total;
        self.b_minus.paint(c);
        self.b_tm_main.paint(c);
        self.b_tm_reset.paint(c);
        self.b_plus.paint(c);
    }

    fn b_tm_main_label(&mut self, running: bool) {
        self.b_tm_main.label =
            String::from(if running { dil!("Duraklat", "Pause") } else if self.tm_left != self.tm_total && self.tm_left > 0 { dil!("Sürdür", "Resume") } else { dil!("Başlat", "Start") });
    }
}

impl App for ClockApp {
    fn title(&self) -> String {
        String::from(dil!("Saat", "Clock"))
    }

    fn icon(&self) -> Icon {
        Icon::Clock
    }

    fn initial_size(&self) -> (i32, i32) {
        (820, 560)
    }

    fn min_size(&self) -> (i32, i32) {
        (680, 500)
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
        c.fill(Rect::new(0, 0, self.w, self.h), WIN_BG);
        // Sekmeler ortada
        let tw: i32 = self.tabs.labels.iter().map(|l| Font::Regular.width(l) + 32).sum();
        self.tabs.rect = Rect::new((self.w - tw) / 2, 12, tw, 34);
        c.round_rect(Rect::new(self.tabs.rect.x - 6, 6, tw + 12, 46), 12, SURFACE);
        self.tabs.paint(c);
        let r = self.content();
        match self.tab {
            Tab::Clock => self.paint_clock(c, r),
            Tab::Calendar => self.paint_calendar(c, r),
            Tab::Alarm => self.paint_alarm(c, r),
            Tab::Stopwatch => self.paint_stopwatch(c, r),
            Tab::Timer => self.paint_timer(c, r),
        }
        let full_r = Rect::new(0, 0, self.w, self.h);
        if let Some(b) = &mut self.ring_box {
            c.blend(full_r, 0x000000, 120);
            b.paint(c, full_r);
        } else if let Some(b) = &mut self.close_box {
            c.blend(full_r, 0x000000, 120);
            b.paint(c, full_r);
        }
        Some(full_r)
    }

    fn frame_interval(&self) -> Option<u64> {
        let fast = match self.tab {
            Tab::Stopwatch => self.sw_start.is_some(),
            Tab::Timer => self.tm_end.is_some(),
            Tab::Clock => true,
            _ => false,
        };
        if fast || self.ringing.is_some() || self.tm_end.is_some() {
            Some(if self.tab == Tab::Stopwatch { 40 } else { 100 })
        } else {
            None
        }
    }

    fn frame(&mut self, ctx: &mut Ctx) {
        // Zamanlayıcı bitti mi
        if let Some(e) = self.tm_end
            && now_ms() >= e
        {
            self.tm_end = None;
            self.tm_left = 0;
            let text = dil!(format!("{} doldu" => "{} is up", fmt_ms(self.tm_total, false)));
            self.ring(String::from(dil!("Zamanlayıcı", "Timer")), text, "zamanlayici", false, ctx);
        }
        // Çalan sesi yinele
        if let Some(r) = &mut self.ringing {
            let now = now_ms();
            if now >= r.next_sound {
                r.next_sound = now + if r.is_alarm { 2600 } else { 4000 };
                let s = r.sound;
                play(s, &mut self.children);
            }
        }
        if matches!(self.tab, Tab::Stopwatch | Tab::Timer | Tab::Clock) {
            self.dirty = true;
        }
    }

    fn tick(&mut self, ctx: &mut Ctx) {
        self.children.retain(|&p| matches!(larp::process::try_wait(p), Ok(None)));
        self.check_alarms(ctx);
        if self.tab != Tab::Calendar {
            self.dirty = true;
        }
    }

    fn close_requested(&mut self, ctx: &mut Ctx) {
        if self.alarms.iter().any(|a| a.on) && self.close_box.is_none() {
            self.close_box = Some(MessageBox::new(
                dil!("Saat kapatılsın mı?", "Close the clock?"),
                dil!("Etkin alarmlar var. Pencere kapanırsa alarmlar çalmaz; simge durumuna küçültmek yeterlidir.", "There are active alarms. They will not ring once the window is closed; minimizing it is enough."),
                &[dil!("Yine de kapat", "Close anyway"), dil!("Vazgeç", "Cancel")],
            ));
            self.dirty = true;
        } else {
            ctx.actions.push(Action::Close);
        }
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        if self.a_time.focused {
            self.a_time.paste(text);
        } else if self.a_label.focused {
            self.a_label.paste(text);
        }
        self.dirty = true;
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        if let Some(b) = &mut self.ring_box {
            if let Some(i) = b.key(ev) {
                self.stop_ring(i == 1);
            }
            self.dirty = true;
            return;
        }
        if let Some(b) = &mut self.close_box {
            if let Some(i) = b.key(ev) {
                self.close_box = None;
                if i == 0 {
                    ctx.actions.push(Action::Close);
                }
            }
            self.dirty = true;
            return;
        }
        if self.tab == Tab::Alarm && (self.a_time.focused || self.a_label.focused) {
            if ev.code == key::TAB {
                let t = self.a_time.focused;
                self.a_time.focused = !t;
                self.a_label.focused = t;
            } else {
                let inp = if self.a_time.focused { &mut self.a_time } else { &mut self.a_label };
                match inp.key(ev, ctx) {
                    InputEvent::Submit => self.add_alarm(),
                    InputEvent::Cancel => {
                        self.a_time.focused = false;
                        self.a_label.focused = false;
                    }
                    _ => {}
                }
            }
            self.dirty = true;
            return;
        }
        if ev.ctrl_letter() == Some('w') {
            self.close_requested(ctx);
            return;
        }
        // Ctrl+Tab / F1..F5 ya da 1..5: sekmeler
        let idx = TABS.iter().position(|t| *t == self.tab).unwrap_or(0);
        let new = if ev.code == key::TAB && ev.ctrl() {
            Some((idx + if ev.shift() { 4 } else { 1 }) % 5)
        } else if ev.code == key::LEFT && ev.ctrl() {
            Some((idx + 4) % 5)
        } else if ev.code == key::RIGHT && ev.ctrl() {
            Some((idx + 1) % 5)
        } else {
            match ev.ch {
                Some(c @ '1'..='5') if self.tab != Tab::Alarm || !ev.ctrl() => Some(c as usize - '1' as usize),
                _ => None,
            }
        };
        if let Some(i) = new {
            self.tab = TABS[i];
            self.tabs.current = i;
            self.dirty = true;
            return;
        }
        match self.tab {
            Tab::Stopwatch => match ev.ch {
                Some(' ') => self.sw_toggle(),
                Some('t') | Some('T') | Some('l') => self.sw_lap_or_reset(),
                Some('r') | Some('R') if self.sw_start.is_none() => self.sw_lap_or_reset(),
                _ => {}
            },
            Tab::Timer => match ev.ch {
                Some(' ') => self.tm_toggle(),
                Some('+') if self.tm_end.is_none() => self.tm_set(self.tm_total + 60_000),
                Some('-') if self.tm_end.is_none() => self.tm_set(self.tm_total.saturating_sub(60_000)),
                Some('r') | Some('R') => self.tm_set(self.tm_total),
                _ => {}
            },
            Tab::Calendar => {
                let (y, m) = self.cal;
                match ev.code {
                    key::PAGE_UP => self.cal = if m == 1 { (y - 1, 12) } else { (y, m - 1) },
                    key::PAGE_DOWN => self.cal = if m == 12 { (y + 1, 1) } else { (y, m + 1) },
                    key::HOME => {
                        let t = DateTime::now();
                        self.cal = (t.year, t.month);
                        self.cal_sel = Some(t.day);
                    }
                    key::LEFT | key::RIGHT | key::UP | key::DOWN => {
                        let d = self.cal_sel.unwrap_or(1) as i32;
                        let step = match ev.code {
                            key::LEFT => -1,
                            key::RIGHT => 1,
                            key::UP => -7,
                            _ => 7,
                        };
                        let nd = d + step;
                        let dim = days_in_month(y, m) as i32;
                        if nd < 1 {
                            let (py, pm) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
                            self.cal = (py, pm);
                            self.cal_sel = Some((days_in_month(py, pm) as i32 + nd) as u8);
                        } else if nd > dim {
                            self.cal = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
                            self.cal_sel = Some((nd - dim) as u8);
                        } else {
                            self.cal_sel = Some(nd as u8);
                        }
                    }
                    _ => {}
                }
                if let Some(d) = self.cal_sel {
                    let (y, m) = self.cal;
                    self.cal_sel = Some(d.min(days_in_month(y, m)));
                }
            }
            Tab::Alarm => {
                if ev.code == key::ENTER || ev.code == key::TAB {
                    self.a_time.focused = true;
                }
            }
            Tab::Clock => {}
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if let Some(b) = &mut self.ring_box {
            if let Some(i) = b.mouse(ev) {
                self.stop_ring(i == 1);
            }
            self.dirty = true;
            return;
        }
        if let Some(b) = &mut self.close_box {
            if let Some(i) = b.mouse(ev) {
                self.close_box = None;
                if i == 0 {
                    ctx.actions.push(Action::Close);
                }
            }
            self.dirty = true;
            return;
        }
        if self.tabs.mouse(ev) {
            self.tab = TABS[self.tabs.current];
            self.a_time.focused = false;
            self.a_label.focused = false;
        }
        match self.tab {
            Tab::Clock => {}
            Tab::Calendar => {
                let (y, m) = self.cal;
                if self.b_prev.mouse(ev) {
                    self.cal = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
                    self.cal_sel = None;
                }
                if self.b_next.mouse(ev) {
                    self.cal = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
                    self.cal_sel = None;
                }
                if self.b_today.mouse(ev) {
                    let t = DateTime::now();
                    self.cal = (t.year, t.month);
                    self.cal_sel = Some(t.day);
                }
                if let MouseKind::Wheel(d) = ev.kind {
                    let (y, m) = self.cal;
                    self.cal = if d > 0 {
                        if m == 12 { (y + 1, 1) } else { (y, m + 1) }
                    } else if m == 1 {
                        (y - 1, 12)
                    } else {
                        (y, m - 1)
                    };
                    self.cal_sel = None;
                }
                if ev.kind == MouseKind::Down
                    && ev.button & 1 != 0
                    && let Some((_, d)) = self.cal_cells.iter().find(|(r, _)| r.contains(ev.x, ev.y))
                {
                    self.cal_sel = Some(*d);
                }
            }
            Tab::Alarm => {
                let t1 = self.a_time.mouse(ev);
                let t2 = self.a_label.mouse(ev);
                if ev.kind == MouseKind::Down {
                    self.a_time.focused = self.a_time.rect.contains(ev.x, ev.y);
                    self.a_label.focused = self.a_label.rect.contains(ev.x, ev.y);
                }
                let _ = (t1, t2);
                if self.b_add.mouse(ev) {
                    self.add_alarm();
                }
                let mut changed = false;
                let mut remove = None;
                for (i, a) in self.alarms.iter_mut().enumerate() {
                    if a.switch.mouse(ev) {
                        a.on = a.switch.on;
                        a.last = None;
                        changed = true;
                    }
                    if ev.kind == MouseKind::Up && ev.button & 1 != 0 && a.del.contains(ev.x, ev.y) {
                        remove = Some(i);
                    }
                }
                if let Some(i) = remove {
                    self.alarms.remove(i);
                    changed = true;
                }
                if changed {
                    self.save();
                }
            }
            Tab::Stopwatch => {
                if self.b_sw_main.mouse(ev) {
                    self.sw_toggle();
                }
                if self.b_sw_lap.mouse(ev) {
                    self.sw_lap_or_reset();
                }
            }
            Tab::Timer => {
                let mut set = None;
                for (b, ms) in self.b_presets.iter_mut() {
                    if b.mouse(ev) {
                        set = Some(*ms);
                    }
                }
                if let Some(ms) = set {
                    self.tm_set(ms);
                }
                if self.b_minus.mouse(ev) {
                    self.tm_set(self.tm_total.saturating_sub(60_000));
                }
                if self.b_plus.mouse(ev) {
                    self.tm_set(self.tm_total + 60_000);
                }
                if self.b_tm_main.mouse(ev) {
                    self.tm_toggle();
                }
                if self.b_tm_reset.mouse(ev) {
                    self.tm_set(self.tm_total);
                }
            }
        }
        self.dirty = true;
    }
}

larp::main!(main);

fn main() -> i32 {
    let mut app = ClockApp::new();
    // `saat -z DAKİKA`: zamanlayıcıyla aç; `saat -t`: takvimle aç
    let args = larp::env::args();
    let mut i = 1;
    while i < args.len() {
        match args[i] {
            "-t" => {
                app.tab = Tab::Calendar;
                app.tabs.current = 1;
            }
            "-a" => {
                app.tab = Tab::Alarm;
                app.tabs.current = 2;
            }
            "-k" => {
                app.tab = Tab::Stopwatch;
                app.tabs.current = 3;
            }
            "-z" => {
                app.tab = Tab::Timer;
                app.tabs.current = 4;
                // "-z 5" (dakika) ya da "-z 90s" (saniye): kur ve başlat
                if let Some(v) = args.get(i + 1) {
                    let ms = match v.strip_suffix('s') {
                        Some(sec) => sec.parse::<u64>().ok().map(|s| s * 1000),
                        None => v.parse::<u64>().ok().map(|m| m * 60_000),
                    };
                    if let Some(ms) = ms {
                        app.tm_set(ms);
                        app.tm_toggle();
                        i += 1;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    gui::client::run(app)
}
