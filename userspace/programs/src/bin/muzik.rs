//! Müzik çalar: WAV ve FLAC.
//!
//! Çalma listesi (varsayılan olarak ~/Müzik), kapak resmi ve etiketler,
//! sürüklenebilir ilerleme çubuğu, karıştırma ve yineleme kipleri, uygulama
//! içi ses düzeyi ve spektrum göstergesi. Ses `/dev/dsp`'ye küçük parçalar
//! hâlinde, ara bellek ~0,3 saniye dolu tutularak yazılır; arayüz hiç
//! beklemez. Dosyalar pencereye sürüklenip bırakılabilir.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::{Canvas, Font, Rect, mix};
use gui::icons::{self, Icon};
use gui::image::{self, Image};
use gui::theme::*;
use gui::widgets::{DialogEvent, FileDialog, FileMode, ListEvent, ListItem, ListView, Slider};
use larp::audio::{self, Frame, Resampler, Track};
use larp::sound::{Dsp, RATE};

const EXTS: [&str; 2] = ["flac", "wav"];
const LIST_W: i32 = 290;
const CTRL_H: i32 = 112;
const COVER: i32 = 220;
/// Ara bellekte tutulacak çalınmamış ses (çerçeve)
const TARGET: usize = RATE as usize * 3 / 10;
const BANDS: usize = 28;
const RING: usize = 16384;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Repeat {
    Off,
    All,
    One,
}

struct Entry {
    path: String,
    title: String,
    artist: String,
    duration_ms: u64,
}

/// Düz denetim düğmesi (yuvarlak, simgeli)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctl {
    Shuffle,
    Prev,
    Play,
    Next,
    Repeat,
    Add,
}

struct Player {
    list: Vec<Entry>,
    view: ListView,
    current: Option<usize>,
    track: Option<Track>,
    rs: Resampler,
    cover: Option<Image>,
    dsp: Option<Dsp>,
    playing: bool,
    /// Son aramadan beri yazılan 48 kHz çerçeve
    written: u64,
    /// Son aramadaki konum (ms)
    base_ms: u64,
    ended: bool,
    shuffle: bool,
    repeat: Repeat,
    rng: u64,
    volume: Slider,
    /// Son çıkan örnekler (spektrum için)
    ring: Vec<f32>,
    ring_pos: usize,
    bands: [f32; BANDS],
    peaks: [f32; BANDS],
    src: Vec<Frame>,
    out: Vec<Frame>,
    // Arayüz
    ctl_rects: Vec<(Ctl, Rect)>,
    hover: Option<Ctl>,
    bar: Rect,
    seeking: Option<u64>,
    dialog: Option<FileDialog>,
    error: String,
    w: i32,
    h: i32,
    dirty: bool,
}

fn fmt_time(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn stem(path: &str) -> String {
    let n = larp::fs::file_name(path);
    n.rsplit_once('.').map(|(a, _)| a).unwrap_or(n).to_string()
}

fn is_audio(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    EXTS.contains(&ext.as_str())
}

/// Yerinde, 2'nin kuvveti uzunlukta karmaşık FFT
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * core::f32::consts::PI / len as f32;
        let (wr, wi) = (gui::libm::cosf(ang), gui::libm::sinf(ang));
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                let ncr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = ncr;
            }
        }
        len <<= 1;
    }
}

impl Player {
    fn new(args: &[&str]) -> Player {
        let mut view = ListView::new();
        view.row_h = 46;
        view.bg = SURFACE;
        let mut p = Player {
            list: Vec::new(),
            view,
            current: None,
            track: None,
            rs: Resampler::new(RATE, RATE),
            cover: None,
            dsp: Dsp::open().ok(),
            playing: false,
            written: 0,
            base_ms: 0,
            ended: false,
            shuffle: false,
            repeat: Repeat::All,
            rng: larp::time::monotonic_ns() | 1,
            volume: Slider::new(0, 100, 100),
            ring: alloc::vec![0.0; RING],
            ring_pos: 0,
            bands: [0.0; BANDS],
            peaks: [0.0; BANDS],
            src: Vec::with_capacity(4096),
            out: Vec::with_capacity(8192),
            ctl_rects: Vec::new(),
            hover: None,
            bar: Rect::default(),
            seeking: None,
            dialog: None,
            error: String::new(),
            w: 0,
            h: 0,
            dirty: true,
        };
        if p.dsp.is_none() {
            p.error = String::from(dil!("Ses kartı bulunamadı: parçalar çalınamaz.", "No sound card found: tracks cannot be played."));
        }
        if args.is_empty() {
            let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
            p.add_dir(&format!("{home}/Müzik"));
            if !p.list.is_empty() {
                p.view.select(Some(0));
            }
        } else {
            for a in args {
                if larp::fs::is_dir(a) {
                    p.add_dir(a);
                } else {
                    p.add(a);
                }
            }
            if !p.list.is_empty() {
                p.play_index(0);
            }
        }
        p
    }

    fn add_dir(&mut self, dir: &str) {
        let Ok(mut es) = larp::fs::read_dir(dir) else { return };
        es.sort_by(|a, b| a.name.cmp(&b.name));
        for e in es {
            if is_audio(&e.name) {
                self.add(&larp::fs::join(dir, &e.name));
            }
        }
    }

    /// Listeye ekler (etiketler için dosyayı kısaca açar)
    fn add(&mut self, path: &str) {
        if self.list.iter().any(|e| e.path == path) {
            return;
        }
        let (title, artist, duration_ms) = match audio::load(path) {
            Ok(t) => (t.title.clone().unwrap_or_else(|| stem(path)), t.artist.clone().unwrap_or_default(), t.duration_ms()),
            Err(_) => (stem(path), String::from(dil!("açılamadı", "could not open")), 0),
        };
        self.list.push(Entry { path: path.to_string(), title, artist, duration_ms });
        self.refresh_view();
    }

    fn refresh_view(&mut self) {
        let sel = self.view.selected;
        let items = self
            .list
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let mut it = ListItem::new(&e.title)
                    .icon(if Some(i) == self.current { Icon::Audio } else { Icon::Music })
                    .detail(&if e.duration_ms > 0 { fmt_time(e.duration_ms) } else { String::new() });
                if Some(i) == self.current {
                    it.color = ACCENT;
                }
                it
            })
            .collect();
        self.view.set_items(items);
        self.view.select(sel.filter(|&s| s < self.list.len()));
        self.dirty = true;
    }

    fn rand(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    fn play_index(&mut self, i: usize) {
        let Some(e) = self.list.get(i) else { return };
        let path = e.path.clone();
        match audio::load(&path) {
            Ok(t) => {
                self.cover = t
                    .cover
                    .as_ref()
                    .and_then(|b| image::decode(b).ok())
                    .map(|img| img.cover(COVER, COVER));
                self.rs = Resampler::new(t.rate, RATE);
                self.track = Some(t);
                self.current = Some(i);
                self.written = 0;
                self.base_ms = 0;
                self.ended = false;
                self.playing = self.dsp.is_some();
                if self.dsp.is_some() {
                    self.error.clear();
                }
            }
            Err(e) => {
                self.error = format!("{}: {e}", larp::fs::file_name(&path));
                self.track = None;
                self.current = Some(i);
                self.playing = false;
                self.cover = None;
            }
        }
        self.view.select(Some(i));
        self.view.reveal(i);
        self.refresh_view();
    }

    fn next(&mut self, manual: bool) {
        let n = self.list.len();
        if n == 0 {
            return;
        }
        let cur = self.current.unwrap_or(0);
        if !manual && self.repeat == Repeat::One {
            self.play_index(cur);
            return;
        }
        let nxt = if self.shuffle && n > 1 {
            let mut r = (self.rand() % n as u64) as usize;
            if r == cur {
                r = (r + 1) % n;
            }
            r
        } else if cur + 1 < n {
            cur + 1
        } else if self.repeat == Repeat::Off && !manual {
            self.playing = false;
            self.ended = true;
            self.dirty = true;
            return;
        } else {
            0
        };
        self.play_index(nxt);
    }

    fn prev(&mut self) {
        // 3 saniyeden sonra: parçanın başına dön
        if self.elapsed_ms() > 3000 || self.list.is_empty() {
            self.seek_ms(0);
            return;
        }
        let cur = self.current.unwrap_or(0);
        let n = self.list.len();
        self.play_index((cur + n - 1) % n);
    }

    fn toggle(&mut self) {
        if self.track.is_none() {
            if let Some(i) = self.view.selected.or(if self.list.is_empty() { None } else { Some(0) }) {
                self.play_index(i);
            }
            return;
        }
        if self.ended {
            let i = self.current.unwrap_or(0);
            self.play_index(i);
            return;
        }
        self.playing = !self.playing && self.dsp.is_some();
        if self.playing {
            // Duraklatmada ara bellek boşaldı: konumu yeniden taban al
            self.base_ms = self.elapsed_ms();
            self.written = 0;
        }
        self.dirty = true;
    }

    fn pending(&self) -> u64 {
        self.dsp.as_ref().map(|d| d.pending_frames() as u64).unwrap_or(0)
    }

    fn elapsed_ms(&self) -> u64 {
        let heard = self.written.saturating_sub(self.pending());
        let ms = self.base_ms + heard * 1000 / RATE as u64;
        self.track.as_ref().map(|t| ms.min(t.duration_ms())).unwrap_or(0)
    }

    fn seek_ms(&mut self, ms: u64) {
        let Some(t) = &mut self.track else { return };
        let ms = ms.min(t.duration_ms());
        let frame = ms * t.rate as u64 / 1000;
        if let Err(e) = t.seek(frame) {
            self.error = String::from(e);
        }
        self.rs.reset();
        // Ara bellekte kalan eski ses (~0,3 sn) de çalınır; yeni konum
        // onun ardından başlar, böylece süre göstergesi ileri atlamaz.
        let pend = self.pending();
        self.base_ms = ms;
        self.written = pend;
        self.ended = false;
        self.dirty = true;
    }

    /// Ara belleği doldurur.
    fn pump(&mut self) {
        if !self.playing {
            return;
        }
        let Some(dsp) = &self.dsp else { return };
        let gain = self.volume.value;
        let mut guard = 0;
        loop {
            let pending = dsp.pending_frames();
            if pending >= TARGET || guard > 16 {
                break;
            }
            guard += 1;
            let Some(t) = &mut self.track else { return };
            self.src.clear();
            let n = match t.read(&mut self.src, 2048) {
                Ok(n) => n,
                Err(e) => {
                    self.error = String::from(e);
                    0
                }
            };
            if n == 0 {
                if pending == 0 {
                    self.next(false);
                }
                return;
            }
            self.out.clear();
            self.rs.process(&self.src, &mut self.out);
            if gain < 100 {
                let g = gain * gain * 256 / 10_000;
                for f in self.out.iter_mut() {
                    f[0] = (f[0] as i32 * g / 256) as i16;
                    f[1] = (f[1] as i32 * g / 256) as i16;
                }
            }
            for f in &self.out {
                self.ring[self.ring_pos] = (f[0] as f32 + f[1] as f32) / 65536.0;
                self.ring_pos = (self.ring_pos + 1) % RING;
            }
            if dsp.write(&self.out).is_err() {
                self.playing = false;
                self.error = String::from(dil!("Ses aygıtına yazılamadı", "Could not write to the sound device"));
                return;
            }
            self.written += self.out.len() as u64;
        }
    }

    /// Spektrum: duyulan konumdaki 1024 örnek
    fn analyse(&mut self) {
        const N: usize = 1024;
        let lag = self.pending() as usize;
        let mut re = [0.0f32; N];
        let mut im = [0.0f32; N];
        let end = (self.ring_pos + RING - lag.min(RING - N)) % RING;
        for (i, v) in re.iter_mut().enumerate() {
            let idx = (end + RING - N + i) % RING;
            // Hann penceresi
            let w = 0.5 - 0.5 * gui::libm::cosf(2.0 * core::f32::consts::PI * i as f32 / N as f32);
            *v = self.ring[idx] * w;
        }
        fft(&mut re, &mut im);
        // Logaritmik bantlar: 40 Hz – 16 kHz
        let (lo, hi) = (40.0f32, 16000.0f32);
        for b in 0..BANDS {
            let f0 = lo * gui::libm::powf(hi / lo, b as f32 / BANDS as f32);
            let f1 = lo * gui::libm::powf(hi / lo, (b + 1) as f32 / BANDS as f32);
            let k0 = ((f0 * N as f32 / RATE as f32) as usize).max(1);
            let k1 = ((f1 * N as f32 / RATE as f32) as usize).max(k0 + 1).min(N / 2);
            let mut e = 0.0f32;
            for k in k0..k1 {
                e = e.max(re[k] * re[k] + im[k] * im[k]);
            }
            let db = 10.0 * gui::libm::log10f(e + 1e-9);
            let v = ((db + 10.0) / 45.0).clamp(0.0, 1.0);
            let playing = self.playing && !self.ended;
            let target = if playing { v } else { 0.0 };
            self.bands[b] = if target > self.bands[b] { target } else { self.bands[b] * 0.82 + target * 0.18 };
            self.peaks[b] = if self.bands[b] > self.peaks[b] { self.bands[b] } else { (self.peaks[b] - 0.012).max(0.0) };
        }
    }

    fn add_dialog(&mut self) {
        let home = larp::env::var("HOME").unwrap_or_else(|| String::from("/home/larp"));
        self.dialog = Some(FileDialog::new(FileMode::Open, &format!("{home}/Müzik"), &EXTS));
        self.dirty = true;
    }

    fn remove_selected(&mut self) {
        let Some(i) = self.view.selected else { return };
        if i >= self.list.len() {
            return;
        }
        self.list.remove(i);
        match self.current {
            Some(c) if c == i => {
                self.track = None;
                self.playing = false;
                self.current = None;
                self.cover = None;
            }
            Some(c) if c > i => self.current = Some(c - 1),
            _ => {}
        }
        self.refresh_view();
    }

    fn ctl_click(&mut self, c: Ctl) {
        match c {
            Ctl::Shuffle => self.shuffle = !self.shuffle,
            Ctl::Prev => self.prev(),
            Ctl::Play => self.toggle(),
            Ctl::Next => self.next(true),
            Ctl::Repeat => {
                self.repeat = match self.repeat {
                    Repeat::Off => Repeat::All,
                    Repeat::All => Repeat::One,
                    Repeat::One => Repeat::Off,
                }
            }
            Ctl::Add => self.add_dialog(),
        }
        self.dirty = true;
    }

    // ───────────────────────── Çizim ─────────────────────────

    fn paint_ctl(c: &mut Canvas, r: Rect, ctl: Ctl, hover: bool, on: bool, playing: bool, repeat: Repeat) {
        let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
        let col = if on { ACCENT } else { TEXT };
        match ctl {
            Ctl::Play => {
                c.circle(cx, cy, r.w / 2, if hover { mix(ACCENT, WHITE, 40) } else { ACCENT });
                let d = INSET;
                if playing {
                    c.round_rect(Rect::new(cx - 9, cy - 11, 6, 22), 2, d);
                    c.round_rect(Rect::new(cx + 3, cy - 11, 6, 22), 2, d);
                } else {
                    // Sağa bakan üçgen
                    for i in 0..22 {
                        let hw = if i < 11 { i } else { 22 - i };
                        c.fill(Rect::new(cx - 6, cy - 11 + i, (hw * 18 / 11).max(1), 1), d);
                    }
                }
            }
            _ => {
                if hover {
                    c.circle(cx, cy, r.w / 2, HOVER);
                }
                match ctl {
                    Ctl::Prev | Ctl::Next => {
                        let dir = if ctl == Ctl::Next { 1 } else { -1 };
                        for i in 0..14 {
                            let hw = if i < 7 { i } else { 14 - i };
                            let y = cy - 7 + i;
                            let len = (hw * 10 / 7).max(1);
                            if dir > 0 {
                                c.fill(Rect::new(cx - 7, y, len, 1), col);
                            } else {
                                c.fill(Rect::new(cx + 5 - len, y, len, 1), col);
                            }
                        }
                        let bx = if dir > 0 { cx + 4 } else { cx - 8 };
                        c.fill(Rect::new(bx, cy - 7, 3, 14), col);
                    }
                    Ctl::Shuffle => {
                        c.line(cx - 9, cy - 5, cx - 3, cy - 5, 2, col);
                        c.line(cx - 3, cy - 5, cx + 3, cy + 5, 2, col);
                        c.line(cx + 3, cy + 5, cx + 8, cy + 5, 2, col);
                        c.line(cx - 9, cy + 5, cx - 3, cy + 5, 2, col);
                        c.line(cx - 3, cy + 5, cx + 3, cy - 5, 2, col);
                        c.line(cx + 3, cy - 5, cx + 8, cy - 5, 2, col);
                        c.line(cx + 5, cy - 8, cx + 9, cy - 5, 2, col);
                        c.line(cx + 5, cy + 8, cx + 9, cy + 5, 2, col);
                    }
                    Ctl::Repeat => {
                        c.round_rect(Rect::new(cx - 9, cy - 6, 18, 12), 5, col);
                        c.round_rect(Rect::new(cx - 7, cy - 4, 14, 8), 3, if hover { HOVER } else { WIN_BG });
                        c.line(cx + 2, cy - 9, cx + 5, cy - 6, 2, col);
                        c.line(cx + 2, cy - 3, cx + 5, cy - 6, 2, col);
                        if repeat == Repeat::One {
                            c.circle(cx + 9, cy + 7, 6, ACCENT);
                            c.text(cx + 6, cy + 1, "1", INSET, Font::SmallBold);
                        }
                    }
                    Ctl::Add => {
                        c.fill(Rect::new(cx - 8, cy - 1, 16, 3), col);
                        c.fill(Rect::new(cx - 1, cy - 8, 3, 16), col);
                    }
                    Ctl::Play => {}
                }
            }
        }
    }

    fn paint_now(&mut self, c: &mut Canvas, r: Rect) {
        // Kapak
        let cx = r.x + (r.w - COVER) / 2;
        let cy = r.y + 28;
        let cr = Rect::new(cx, cy, COVER, COVER);
        c.round_rect_alpha(cr.offset(0, 8), 16, 0x000000, 90);
        match &self.cover {
            Some(img) => {
                c.round_rect(cr, 14, SURFACE);
                c.image(img, cx, cy);
            }
            None => {
                c.round_rect(cr, 14, SURFACE_2);
                for i in 0..COVER {
                    let t = i as u32 * 255 / COVER as u32;
                    c.blend(Rect::new(cx, cy + i, COVER, 1), mix(ACCENT_STRONG, ACCENT_2, t), 60);
                }
                icons::draw(c, Icon::Music, cx + COVER / 2 - 48, cy + COVER / 2 - 48, 96);
            }
        }
        // Başlık ve sanatçı
        let mut y = cy + COVER + 22;
        let (title, artist, info) = match (&self.track, self.current.and_then(|i| self.list.get(i))) {
            (Some(t), Some(e)) => {
                let mut a = e.artist.clone();
                if let Some(al) = &t.album {
                    a = if a.is_empty() { al.clone() } else { format!("{a} — {al}") };
                }
                let info = format!(
                    "{} · {} kHz · {} bit · {}",
                    t.format,
                    if t.rate % 1000 == 0 { format!("{}", t.rate / 1000) } else { format!("{:.1}", t.rate as f32 / 1000.0) },
                    t.bits,
                    if t.channels == 1 { "mono" } else { "stereo" }
                );
                (e.title.clone(), a, info)
            }
            (None, Some(e)) => (e.title.clone(), String::new(), String::new()),
            _ => (String::from(dil!("Çalan parça yok", "Nothing is playing")), String::from(dil!("Listeden bir parça seçin ya da dosya sürükleyin", "Choose a track from the list or drop a file here")), String::new()),
        };
        let tf = Font::LargeBold;
        let tw = tf.width(&title).min(r.w - 40);
        c.text_fit(r.x + (r.w - tw) / 2, y, &title, WHITE, tf, r.w - 40);
        y += tf.height() + 6;
        if !artist.is_empty() {
            let aw = Font::Regular.width(&artist).min(r.w - 40);
            c.text_fit(r.x + (r.w - aw) / 2, y, &artist, TEXT_DIM, Font::Regular, r.w - 40);
            y += Font::Regular.height() + 4;
        }
        if !info.is_empty() {
            let iw = Font::Small.width(&info);
            c.text(r.x + (r.w - iw) / 2, y, &info, MUTED, Font::Small);
            y += Font::Small.height() + 4;
        }
        if !self.error.is_empty() {
            let ew = Font::Small.width(&self.error).min(r.w - 40);
            c.text_fit(r.x + (r.w - ew) / 2, y + 2, &self.error, RED, Font::Small, r.w - 40);
            y += 20;
        }
        // Spektrum
        let sp = Rect::new(r.x + 30, y + 10, r.w - 60, (r.bottom() - y - 20).max(0));
        if sp.h > 20 {
            let bw = sp.w / BANDS as i32;
            for b in 0..BANDS {
                let x = sp.x + b as i32 * bw;
                let hgt = (self.bands[b] * sp.h as f32) as i32;
                let col = mix(ACCENT, ACCENT_2, (b * 255 / BANDS) as u32);
                if hgt > 0 {
                    c.round_rect(Rect::new(x + 2, sp.bottom() - hgt, bw - 4, hgt), 2, col);
                }
                let ph = (self.peaks[b] * sp.h as f32) as i32;
                if ph > 2 {
                    c.fill(Rect::new(x + 2, sp.bottom() - ph - 3, bw - 4, 2), mix(col, WHITE, 120));
                }
                c.fill(Rect::new(x + 2, sp.bottom() - 1, bw - 4, 1), BORDER);
            }
        }
    }

    fn paint_controls(&mut self, c: &mut Canvas, r: Rect) {
        c.fill(r, SURFACE);
        c.hline(r.x, r.y, r.w, BORDER);
        // İlerleme çubuğu
        let dur = self.track.as_ref().map(|t| t.duration_ms()).unwrap_or(0);
        let pos = self.seeking.unwrap_or_else(|| self.elapsed_ms());
        let bx = r.x + 74;
        self.bar = Rect::new(bx, r.y + 16, r.w - 148, 14);
        let track_r = Rect::new(self.bar.x, self.bar.y + 5, self.bar.w, 4);
        c.round_rect(track_r, 2, BORDER_ACTIVE);
        if dur > 0 {
            let fw = (pos.min(dur) as i64 * track_r.w as i64 / dur as i64) as i32;
            c.round_rect(Rect::new(track_r.x, track_r.y, fw.max(4), 4), 2, ACCENT);
            c.circle(track_r.x + fw, track_r.y + 2, if self.seeking.is_some() { 8 } else { 6 }, WHITE);
        }
        let el = fmt_time(pos);
        c.text(r.x + 64 - Font::Small.width(&el), r.y + 15, &el, TEXT_DIM, Font::Small);
        c.text(self.bar.right() + 10, r.y + 15, &fmt_time(dur), TEXT_DIM, Font::Small);
        // Düğmeler
        let cy = r.y + 70;
        let mid = r.x + r.w / 2;
        let items = [
            (Ctl::Shuffle, mid - 150, 40),
            (Ctl::Prev, mid - 80, 40),
            (Ctl::Play, mid, 54),
            (Ctl::Next, mid + 80, 40),
            (Ctl::Repeat, mid + 150, 40),
        ];
        self.ctl_rects.clear();
        for (ctl, x, s) in items {
            let rr = Rect::new(x - s / 2, cy - s / 2, s, s);
            self.ctl_rects.push((ctl, rr));
            let on = match ctl {
                Ctl::Shuffle => self.shuffle,
                Ctl::Repeat => self.repeat != Repeat::Off,
                _ => false,
            };
            Self::paint_ctl(c, rr, ctl, self.hover == Some(ctl), on, self.playing && !self.ended, self.repeat);
        }
        // Ses düzeyi
        let vx = r.right() - 190;
        icons::draw(c, Icon::Audio, vx, cy - 11, 22);
        self.volume.rect = Rect::new(vx + 30, cy - 12, 140, 24);
        self.volume.paint(c);
        // Sol: liste bilgisi
        let n = self.list.len();
        let total: u64 = self.list.iter().map(|e| e.duration_ms).sum();
        let s = dil!(format!("{n} parça · {}" => "{n} tracks · {}", fmt_time(total)));
        c.text(r.x + 20, cy - 8, &s, MUTED, Font::Small);
    }
}

impl App for Player {
    fn title(&self) -> String {
        match self.current.and_then(|i| self.list.get(i)) {
            Some(e) if self.playing => dil!(format!("{} — Müzik" => "{} — Music", e.title)),
            _ => String::from(dil!("Müzik", "Music")),
        }
    }

    fn icon(&self) -> Icon {
        Icon::Music
    }

    fn initial_size(&self) -> (i32, i32) {
        (860, 600)
    }

    fn min_size(&self) -> (i32, i32) {
        (720, 520)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.view.set_rect(Rect::new(8, 52, LIST_W - 16, h - CTRL_H - 60));
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        c.fill(Rect::new(0, 0, self.w, self.h), WIN_BG);
        // Çalma listesi
        let lr = Rect::new(0, 0, LIST_W, self.h - CTRL_H);
        c.fill(lr, SURFACE);
        c.vline(LIST_W - 1, 0, lr.h, BORDER);
        c.text(18, 16, dil!("Çalma listesi", "Playlist"), WHITE, Font::Bold);
        let add = Rect::new(LIST_W - 46, 10, 32, 32);
        self.ctl_rects.retain(|(c, _)| *c != Ctl::Add);
        Self::paint_ctl(c, add, Ctl::Add, self.hover == Some(Ctl::Add), false, false, self.repeat);
        self.view.focused = focused && self.dialog.is_none();
        self.view.paint(c);
        if self.list.is_empty() {
            let m = dil!("Liste boş", "The list is empty");
            c.text((LIST_W - Font::Regular.width(m)) / 2, 120, m, MUTED, Font::Regular);
            let s = dil!("+ ile ekleyin ya da sürükleyin", "Add with + or drop files here");
            c.text((LIST_W - Font::Small.width(s)) / 2, 146, s, MUTED, Font::Small);
        }
        // Çalan parça
        let nr = Rect::new(LIST_W, 0, self.w - LIST_W, self.h - CTRL_H);
        self.paint_now(c, nr);
        self.paint_controls(c, Rect::new(0, self.h - CTRL_H, self.w, CTRL_H));
        self.ctl_rects.push((Ctl::Add, add));
        if let Some(d) = &mut self.dialog {
            c.blend(Rect::new(0, 0, self.w, self.h), 0, 120);
            d.paint(c, Rect::new(0, 0, self.w, self.h));
        }
        Some(Rect::new(0, 0, self.w, self.h))
    }

    fn frame_interval(&self) -> Option<u64> {
        let active = self.playing || self.bands.iter().any(|&b| b > 0.01) || self.peaks.iter().any(|&p| p > 0.01);
        if active { Some(33) } else { None }
    }

    fn frame(&mut self, _ctx: &mut Ctx) {
        self.pump();
        self.analyse();
        self.dirty = true;
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        if self.playing {
            self.dirty = true;
        }
    }

    fn dropped(&mut self, _x: i32, _y: i32, kind: &str, data: &str, _ctx: &mut Ctx) {
        if kind != "dosya" {
            return;
        }
        let first_new = self.list.len();
        for p in data.lines() {
            if larp::fs::is_dir(p) {
                self.add_dir(p);
            } else if is_audio(p) {
                self.add(p);
            }
        }
        if !self.playing && self.list.len() > first_new {
            self.play_index(first_new);
        }
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        if let Some(d) = &mut self.dialog {
            d.paste(text);
            self.dirty = true;
        }
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        if let Some(d) = &mut self.dialog {
            match d.key(ev, ctx) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    let was = self.list.len();
                    self.add(&p);
                    if !self.playing && self.list.len() > was {
                        self.play_index(was);
                    }
                }
                DialogEvent::Cancel => self.dialog = None,
                _ => {}
            }
            self.dirty = true;
            return;
        }
        match ev.ctrl_letter() {
            Some('o') => {
                self.add_dialog();
                return;
            }
            Some('w') | Some('q') => {
                ctx.actions.push(Action::Close);
                return;
            }
            _ => {}
        }
        match ev.code {
            key::LEFT => {
                let e = self.elapsed_ms();
                self.seek_ms(e.saturating_sub(5000));
            }
            key::RIGHT => {
                let e = self.elapsed_ms();
                self.seek_ms(e + 5000);
            }
            key::DELETE => self.remove_selected(),
            key::ENTER => {
                if let Some(i) = self.view.selected.or(if self.list.is_empty() { None } else { Some(0) }) {
                    self.play_index(i);
                }
            }
            _ => match ev.ch {
                Some(' ') => self.toggle(),
                Some('n') | Some('N') => self.next(true),
                Some('p') | Some('P') => self.prev(),
                Some('s') | Some('S') => self.ctl_click(Ctl::Shuffle),
                Some('r') | Some('R') => self.ctl_click(Ctl::Repeat),
                Some('+') | Some('=') => self.volume.value = (self.volume.value + 5).min(100),
                Some('-') => self.volume.value = (self.volume.value - 5).max(0),
                _ => {
                    if let ListEvent::Activate(i) = self.view.key(ev) {
                        self.play_index(i);
                    }
                }
            },
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        let _ = ctx;
        if let Some(d) = &mut self.dialog {
            match d.mouse(ev) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    let was = self.list.len();
                    self.add(&p);
                    if !self.playing && self.list.len() > was {
                        self.play_index(was);
                    }
                }
                DialogEvent::Cancel => self.dialog = None,
                DialogEvent::Redraw => {}
                DialogEvent::None => return,
            }
            self.dirty = true;
            return;
        }
        // İlerleme çubuğunda sürükleme
        let dur = self.track.as_ref().map(|t| t.duration_ms()).unwrap_or(0);
        let hit_bar = Rect::new(self.bar.x - 6, self.bar.y - 6, self.bar.w + 12, self.bar.h + 12);
        let at = |x: i32, bar: Rect| (x - bar.x).clamp(0, bar.w) as u64 * dur / bar.w.max(1) as u64;
        match ev.kind {
            MouseKind::Down if ev.button & 1 != 0 && dur > 0 && hit_bar.contains(ev.x, ev.y) => {
                self.seeking = Some(at(ev.x, self.bar));
                self.dirty = true;
                return;
            }
            MouseKind::Move if self.seeking.is_some() => {
                self.seeking = Some(at(ev.x, self.bar));
                self.dirty = true;
                return;
            }
            MouseKind::Up if self.seeking.is_some() => {
                let ms = self.seeking.take().unwrap_or(0);
                self.seek_ms(ms);
                return;
            }
            _ => {}
        }
        if self.volume.mouse(ev) {
            self.dirty = true;
        }
        let hit = self.ctl_rects.iter().find(|(_, r)| r.contains(ev.x, ev.y)).map(|(c, _)| *c);
        if ev.kind == MouseKind::Move && hit != self.hover {
            self.hover = hit;
            self.dirty = true;
        }
        if ev.kind == MouseKind::Up
            && ev.button & 1 != 0
            && let Some(c) = hit
        {
            self.ctl_click(c);
            return;
        }
        match self.view.mouse(ev) {
            ListEvent::Activate(i) => self.play_index(i),
            ListEvent::Select(_) | ListEvent::Redraw => self.dirty = true,
            ListEvent::None => {}
        }
    }
}

larp::main!(main);

fn main() -> i32 {
    let args: Vec<&str> = larp::env::args().iter().skip(1).copied().collect();
    gui::client::run(Player::new(&args))
}
