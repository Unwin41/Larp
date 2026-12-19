//! Müzik çalar: WAV ve FLAC (`larp::audio`). Çalma ayrı bir iş parçacığında
//! yürür; arayüz yalnızca paylaşılan durumu okur ve komut bırakır.
//! Parça listesi `~/Müzik` (yoksa `/usr/share/muzik`) klasöründen.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use larp::audio::{self, Resampler};
use larp::gui::widgets::ListView;
use larp::sound::{Dsp, RATE};
use larp::sync::Mutex;

use super::{App, Ctx, KeyEv, MouseEv, MouseKind, button, key};
use crate::gfx::{Canvas, Font, Rect};
use crate::icons::Icon;
use crate::theme::*;

pub const MUSIC_DIR: &str = "/usr/share/muzik";
const ROW_H: i32 = 30;
const TOP_H: i32 = 128;

/// İş parçacığıyla paylaşılan durum
struct Shared {
    /// Çalınacak dosya (iş parçacığı alınca None yapar)
    request: Mutex<Option<String>>,
    paused: AtomicBool,
    stop: AtomicBool,
    /// Pencere kapandı: iş parçacığı bitsin
    quit: AtomicBool,
    /// Atlama isteği (binde; u32::MAX: yok)
    seek: AtomicU32,
    /// Çalınan konum ve toplam (48 kHz çerçeve)
    pos: AtomicU64,
    total: AtomicU64,
    playing: AtomicBool,
    /// Parça bitti (arayüz sonrakine geçsin)
    finished: AtomicBool,
    error: Mutex<Option<String>>,
}

fn player(sh: Arc<Shared>) {
    let Ok(dsp) = Dsp::open() else {
        *sh.error.lock() = Some(String::from("Ses aygıtı açılamadı"));
        return;
    };
    let mut buf: Vec<[i16; 2]> = Vec::with_capacity(8192);
    loop {
        let req = sh.request.lock().take();
        let Some(path) = req else {
            if sh.quit.load(Relaxed) {
                return;
            }
            larp::thread::sleep_ms(50);
            continue;
        };
        let data = match larp::fs::read(&path) {
            Ok(d) => d,
            Err(e) => {
                *sh.error.lock() = Some(alloc::format!("{path}: {}", e.describe()));
                continue;
            }
        };
        let mut src = match audio::open(&data) {
            Ok(s) => s,
            Err(e) => {
                *sh.error.lock() = Some(alloc::format!("{e}"));
                continue;
            }
        };
        let info = src.info();
        let to_out = |f: u64| f * RATE as u64 / info.rate.max(1) as u64;
        sh.total.store(to_out(info.frames), Relaxed);
        sh.pos.store(0, Relaxed);
        sh.stop.store(false, Relaxed);
        sh.playing.store(true, Relaxed);
        let mut rs = Resampler::new(info.rate, RATE);
        let mut written: u64 = 0;
        loop {
            if sh.stop.load(Relaxed) || sh.quit.load(Relaxed) || sh.request.lock().is_some() {
                break;
            }
            let s = sh.seek.swap(u32::MAX, Relaxed);
            if s != u32::MAX {
                let f = src.seek(s as f32 / 1000.0);
                written = to_out(f);
                rs = Resampler::new(info.rate, RATE);
            }
            if sh.paused.load(Relaxed) {
                larp::thread::sleep_ms(50);
                continue;
            }
            let Some(block) = src.next_block() else {
                let _ = dsp.drain();
                sh.finished.store(true, Relaxed);
                break;
            };
            let Ok(block) = block else {
                *sh.error.lock() = Some(String::from("Dosya bozuk"));
                break;
            };
            buf.clear();
            rs.process(&block, &info, 256, &mut buf);
            if dsp.write(&buf).is_err() {
                break;
            }
            written += buf.len() as u64;
            sh.pos.store(written.saturating_sub(dsp.pending_frames() as u64), Relaxed);
        }
        sh.playing.store(false, Relaxed);
    }
}

pub struct Music {
    dir: String,
    tracks: Vec<String>,
    list: ListView,
    current: Option<usize>,
    sh: Arc<Shared>,
    started: bool,
    w: i32,
    h: i32,
    dirty: bool,
    pressed: Option<usize>,
}

fn is_audio(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".wav") || l.ends_with(".flac")
}

fn mmss(frames: u64) -> String {
    let s = frames / RATE as u64;
    alloc::format!("{}:{:02}", s / 60, s % 60)
}

impl Music {
    pub fn new(path: Option<&str>) -> Music {
        let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
        let user = larp::fs::join(&home, "Müzik");
        let (dir, pick) = match path {
            Some(p) if larp::fs::is_dir(p) => (String::from(p), None),
            Some(p) => {
                let (d, n) = p.rsplit_once('/').unwrap_or((".", p));
                (String::from(if d.is_empty() { "/" } else { d }), Some(String::from(n)))
            }
            None if larp::fs::is_dir(&user) => (user, None),
            None => (String::from(MUSIC_DIR), None),
        };
        let mut tracks: Vec<String> = larp::fs::read_dir(&dir)
            .map(|l| l.into_iter().filter(|e| !e.is_dir() && is_audio(&e.name)).map(|e| e.name).collect())
            .unwrap_or_default();
        tracks.sort_by_key(|n| n.to_lowercase());
        let mut list = ListView::new(ROW_H);
        list.len = tracks.len();
        list.sel = if tracks.is_empty() { None } else { Some(0) };
        let sh = Arc::new(Shared {
            request: Mutex::new(None),
            paused: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            seek: AtomicU32::new(u32::MAX),
            pos: AtomicU64::new(0),
            total: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            error: Mutex::new(None),
        });
        let mut m = Music { dir, tracks, list, current: None, sh, started: false, w: 0, h: 0, dirty: true, pressed: None };
        if let Some(n) = pick
            && let Some(i) = m.tracks.iter().position(|t| *t == n)
        {
            m.play(i);
        }
        m
    }

    fn play(&mut self, i: usize) {
        if i >= self.tracks.len() {
            return;
        }
        if !self.started {
            let sh = self.sh.clone();
            if larp::thread::Builder::new().stack_size(256 * 1024).spawn(move || player(sh)).is_err() {
                *self.sh.error.lock() = Some(String::from("İş parçacığı başlatılamadı"));
                return;
            }
            self.started = true;
        }
        *self.sh.error.lock() = None;
        self.sh.paused.store(false, Relaxed);
        self.sh.finished.store(false, Relaxed);
        *self.sh.request.lock() = Some(larp::fs::join(&self.dir, &self.tracks[i]));
        self.current = Some(i);
        self.list.sel = Some(i);
        self.list.ensure_visible();
        self.dirty = true;
    }

    fn toggle(&mut self) {
        match self.current {
            Some(_) if self.sh.playing.load(Relaxed) => {
                let p = self.sh.paused.load(Relaxed);
                self.sh.paused.store(!p, Relaxed);
            }
            _ => self.play(self.list.sel.unwrap_or(0)),
        }
        self.dirty = true;
    }

    fn step(&mut self, d: isize) {
        if self.tracks.is_empty() {
            return;
        }
        let n = self.tracks.len() as isize;
        let cur = self.current.or(self.list.sel).unwrap_or(0) as isize;
        self.play((cur + d).rem_euclid(n) as usize);
    }

    fn buttons(&self) -> [Rect; 3] {
        let cx = self.w / 2;
        [Rect::new(cx - 92, 76, 48, 36), Rect::new(cx - 36, 72, 72, 44), Rect::new(cx + 44, 76, 48, 36)]
    }

    fn bar(&self) -> Rect {
        Rect::new(64, 52, self.w - 128, 6)
    }
}

impl Drop for Music {
    fn drop(&mut self) {
        // İş parçacığı çalmayı bırakır ve biter
        self.sh.stop.store(true, Relaxed);
        self.sh.quit.store(true, Relaxed);
    }
}

impl App for Music {
    fn drop_file(&mut self, path: &str, _ctx: &mut Ctx) -> bool {
        if !is_audio(path) {
            return false;
        }
        let (d, n) = path.rsplit_once('/').unwrap_or((".", path));
        if d != self.dir {
            return false;
        }
        match self.tracks.iter().position(|t| t == n) {
            Some(i) => {
                self.play(i);
                true
            }
            None => false,
        }
    }

    fn title(&self) -> String {
        match self.current {
            Some(i) => alloc::format!("{} — Müzik", self.tracks[i]),
            None => String::from("Müzik"),
        }
    }

    fn icon(&self) -> Icon {
        Icon::Music
    }

    fn initial_size(&self) -> (i32, i32) {
        (460, 400)
    }

    fn min_size(&self) -> (i32, i32) {
        (360, 260)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.list.rect = Rect::new(4, TOP_H + 4, w - 8, h - TOP_H - 8);
        self.dirty = true;
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        if self.sh.finished.swap(false, Relaxed) {
            // Sonraki parça (listenin sonunda dur)
            if let Some(i) = self.current
                && i + 1 < self.tracks.len()
            {
                self.play(i + 1);
            }
        }
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        let w = self.w;
        c.fill(c.bounds(), WIN_BG);
        c.fill(Rect::new(0, 0, w, TOP_H), SURFACE);
        c.hline(0, TOP_H - 1, w, BORDER);
        let title = match (self.current, self.sh.error.lock().clone()) {
            (_, Some(e)) => e,
            (Some(i), None) => self.tracks[i].clone(),
            (None, None) if self.tracks.is_empty() => alloc::format!("{} klasöründe WAV ya da FLAC yok", self.dir),
            (None, None) => String::from("Bir parça seçin"),
        };
        c.text_center(Rect::new(16, 14, w - 32, 22), &title, TEXT, Font::Regular);
        let (pos, total) = (self.sh.pos.load(Relaxed), self.sh.total.load(Relaxed));
        let bar = self.bar();
        c.round_rect(bar, 3, INSET);
        if total > 0 && self.current.is_some() {
            let fw = (bar.w as u64 * pos.min(total) / total) as i32;
            c.round_rect(Rect::new(bar.x, bar.y, fw.max(6), bar.h), 3, ACCENT);
            c.text(16, 47, &mmss(pos), MUTED, Font::Regular);
            let t = mmss(total);
            c.text(w - 16 - Font::Regular.width(&t), 47, &t, MUTED, Font::Regular);
        }
        let playing = self.sh.playing.load(Relaxed) && !self.sh.paused.load(Relaxed);
        for (i, (r, l)) in self.buttons().iter().zip(["◀◀", if playing { "||" } else { "▶" }, "▶▶"]).enumerate() {
            button(c, *r, l, if self.pressed == Some(i) { 2 } else { 0 }, i == 1);
        }
        let (tracks, cur) = (&self.tracks, self.current);
        self.list.draw(c, focused, |c, i, r, _| {
            let col = if cur == Some(i) { ACCENT } else { TEXT };
            c.text_fit(r.x + 12, r.y + (r.h - 16) / 2, &tracks[i], col, Font::Regular, r.w - 24);
        });
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, _ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        match ev.code {
            key::SPACE => self.toggle(),
            key::ENTER | key::KP_ENTER => {
                if let Some(i) = self.list.sel {
                    self.play(i);
                }
            }
            key::LEFT if self.current.is_some() => {
                let (pos, total) = (self.sh.pos.load(Relaxed), self.sh.total.load(Relaxed).max(1));
                let to = pos.saturating_sub(10 * RATE as u64) * 1000 / total;
                self.sh.seek.store(to as u32, Relaxed);
            }
            key::RIGHT if self.current.is_some() => {
                let (pos, total) = (self.sh.pos.load(Relaxed), self.sh.total.load(Relaxed).max(1));
                let to = ((pos + 10 * RATE as u64) * 1000 / total).min(999);
                self.sh.seek.store(to as u32, Relaxed);
            }
            key::PAGE_UP => self.step(-1),
            key::PAGE_DOWN => self.step(1),
            _ => {
                self.list.key(ev);
            }
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Down if ev.button == 1 => {
                if let Some(b) = self.buttons().iter().position(|r| r.contains(ev.x, ev.y)) {
                    self.pressed = Some(b);
                    match b {
                        0 => self.step(-1),
                        1 => self.toggle(),
                        _ => self.step(1),
                    }
                } else if self.bar().inset(-6).contains(ev.x, ev.y) && self.current.is_some() {
                    let f = ((ev.x - self.bar().x).clamp(0, self.bar().w) * 1000 / self.bar().w.max(1)) as u32;
                    self.sh.seek.store(f.min(999), Relaxed);
                } else {
                    self.list.mouse(ev);
                    if ev.double
                        && let Some(i) = self.list.row_at(ev.y)
                    {
                        self.play(i);
                    }
                }
                self.dirty = true;
            }
            MouseKind::Up => {
                if self.pressed.take().is_some() {
                    self.dirty = true;
                }
            }
            _ => {
                if self.list.mouse(ev) {
                    self.dirty = true;
                }
            }
        }
    }
}
