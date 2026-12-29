//! PDF okuyucu: kesintisiz kaydırma, yakınlaştırma, arama, metin seçip
//! kopyalama, içindekiler, bağlantılar, parolalı belgeler ve tam ekran.
//!
//! Belgeyi ayrı bir iş parçacığı açar ve çizer: ağır bir sayfa çizilirken
//! pencere takılmaz, görünürden çıkan sayfanın çizimi yarıda kesilir.
//! `-i`, `-m` ve `-o` masaüstü olmadan da çalışır.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::{Canvas, Font, Rect};
use gui::icons::Icon;
use gui::image::Image;
use gui::libm;
use gui::pdf::{Doc, Entry, Fail, Link, Target, text};
use gui::theme::*;
use gui::widgets::{Button, DialogEvent, FileDialog, FileMode, InputEvent, ListEvent, ListItem, ListView, ScrollBar, TextInput};
use larp::dil;
use larp::fs::File;
use larp::sync::{Condvar, Mutex};

const BAR_H: i32 = 46;
const STATUS_H: i32 = 26;
const SIDE_W: i32 = 260;
const GAP: i32 = 14;
/// %100'de bir noktanın piksel karşılığı (96 dpi)
const UNIT: f32 = 96.0 / 72.0;
/// Bir sayfanın en çok bu kadar pikseli çizilir; ötesi büyütülerek gösterilir
const MAX_AREA: f32 = 20.0e6;
/// Bellekte tutulan sayfaların toplam pikseli
const KEEP_AREA: i64 = 48_000_000;

// ─────────────────────────────── Çizen iş parçacığı ───────────────────────────────

struct Info {
    sizes: Vec<(f32, f32)>,
    outline: Vec<Entry>,
    title: Option<String>,
}

/// Bir sayfanın seçilebilir metni ve bağlantıları
struct Words {
    lines: Vec<text::Line>,
    links: Vec<Link>,
}

/// Aramada bulunan yer: sayfa ve metindeki harf aralığı
#[derive(Clone, Copy, PartialEq)]
struct Hit {
    page: usize,
    from: usize,
    to: usize,
}

enum Out {
    Open(Result<Info, Fail>),
    Page(usize, f32, Image),
    Words(usize, Words),
    /// Aramanın sırası, bulunanlar ve taranan sayfa sayısı
    Hits(u32, Vec<Hit>, usize),
}

#[derive(Default)]
struct Jobs {
    /// Görünen sayfalar ve ölçekleri, öncelik sırasıyla
    pages: Vec<(usize, f32)>,
    words: VecDeque<usize>,
    find: Option<(u32, String, usize)>,
    /// Kilitli belge için denenecek parola
    password: Option<String>,
    quit: bool,
    out: Vec<Out>,
}

struct Shared {
    jobs: Mutex<Jobs>,
    wake: Condvar,
    /// Pencereyi uyandıran borunun yazma ucu
    bell: Mutex<File>,
}

impl Shared {
    fn send(&self, o: Out) {
        let mut j = self.jobs.lock();
        let first = j.out.is_empty();
        j.out.push(o);
        drop(j);
        if first {
            let _ = self.bell.lock().write_all(b"!");
        }
    }
}

fn worker(sh: Arc<Shared>, data: Vec<u8>) {
    let mut password = String::new();
    let doc = loop {
        // Parola yanlışsa belge yeniden açılacağından veri saklanır
        match Doc::open(data.clone(), password.as_bytes()) {
            Ok(d) => break d,
            Err(e) => {
                let locked = e == Fail::Password;
                sh.send(Out::Open(Err(e)));
                if !locked {
                    return;
                }
            }
        }
        let mut j = sh.jobs.lock();
        loop {
            if j.quit {
                return;
            }
            if let Some(p) = j.password.take() {
                password = p;
                break;
            }
            j = sh.wake.wait(j);
        }
    };
    drop(data);
    sh.send(Out::Open(Ok(Info { sizes: (0..doc.pages.len()).map(|i| doc.size(i)).collect(), outline: doc.outline(), title: doc.info("Title") })));

    let words = |i: usize| text::lines(&doc.letters(i));
    let mut finding: Option<(u32, Vec<char>, usize, usize)> = None;
    loop {
        enum Job {
            Page(usize, f32),
            Words(usize),
            Find,
        }
        let job = {
            let mut j = sh.jobs.lock();
            loop {
                if j.quit {
                    return;
                }
                if let Some((id, s, from)) = j.find.take() {
                    finding = Some((id, text::fold(&s), from, 0));
                }
                if !j.pages.is_empty() {
                    let (i, s) = j.pages[0];
                    break Job::Page(i, s);
                }
                if let Some(i) = j.words.pop_front() {
                    break Job::Words(i);
                }
                if finding.is_some() {
                    break Job::Find;
                }
                j = sh.wake.wait(j);
            }
        };
        match job {
            Job::Page(i, s) => {
                let gone = || {
                    let j = sh.jobs.lock();
                    j.quit || !j.pages.contains(&(i, s))
                };
                let img = doc.render(i, s, Some(&gone));
                sh.jobs.lock().pages.retain(|p| *p != (i, s));
                if let Some(img) = img {
                    sh.send(Out::Page(i, s, img));
                }
            }
            Job::Words(i) => sh.send(Out::Words(i, Words { lines: words(i), links: doc.links(i) })),
            Job::Find => {
                let Some((id, what, from, done)) = &mut finding else { continue };
                let i = (*from + *done) % doc.pages.len();
                let hits = text::search(&words(i), what).into_iter().map(|(a, b)| Hit { page: i, from: a, to: b }).collect();
                *done += 1;
                sh.send(Out::Hits(*id, hits, *done));
                if *done == doc.pages.len() {
                    finding = None;
                }
            }
        }
    }
}

// ─────────────────────────────── Pencere ───────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    Width,
    Page,
    Scale(f32),
}

/// Metinde bir yer: sayfa ve harf sırası
type Spot = (usize, usize);

struct Reader {
    path: Option<String>,
    sh: Option<Arc<Shared>>,
    bell: Option<File>,
    info: Option<Info>,
    error: String,
    zoom: Zoom,
    /// Kaydırma (piksel): yatayda ortadan sapma, dikeyde baştan
    pan: i32,
    bar: ScrollBar,
    /// Sayfaların geçerli ölçekteki üst kenarları; sonuncusu toplam boy
    tops: Vec<i32>,
    shown: BTreeMap<usize, (f32, Image)>,
    words: BTreeMap<usize, Words>,
    asked: Vec<usize>,
    /// Geçerli sayfaya basılı tutulan yer: içeriği sürükleme
    drag: Option<(i32, i32, i32, i32)>,
    select: Option<(Spot, Spot)>,
    selecting: bool,
    hover: Option<Target>,
    finding: bool,
    find: TextInput,
    find_id: u32,
    hits: Vec<Hit>,
    hit: Option<usize>,
    scanned: usize,
    /// Aramanın ilk sonucuna gidilecek
    jump: bool,
    side: bool,
    list: ListView,
    at: TextInput,
    password: Option<TextInput>,
    dialog: Option<FileDialog>,
    full: bool,
    invert: bool,
    ctrl: bool,
    buttons: [Button; 9],
    b_find: [Button; 3],
    b_unlock: Button,
    w: i32,
    h: i32,
    dirty: bool,
    /// Geri dönülecek yerler (bağlantıya basılınca)
    back: Vec<i32>,
}

/// Araç çubuğundaki yerleri
mod b {
    pub const OPEN: usize = 0;
    pub const SIDE: usize = 1;
    pub const PREV: usize = 2;
    pub const NEXT: usize = 3;
    pub const OUT: usize = 4;
    pub const IN: usize = 5;
    pub const WIDTH: usize = 6;
    pub const PAGE: usize = 7;
    pub const FIND: usize = 8;
}

impl Reader {
    fn new(path: Option<&str>) -> Reader {
        let mut at = TextInput::new("");
        at.font = Font::Regular;
        let mut r = Reader {
            path: None,
            sh: None,
            bell: None,
            info: None,
            error: String::new(),
            zoom: Zoom::Width,
            pan: 0,
            bar: ScrollBar::new(),
            tops: Vec::new(),
            shown: BTreeMap::new(),
            words: BTreeMap::new(),
            asked: Vec::new(),
            drag: None,
            select: None,
            selecting: false,
            hover: None,
            finding: false,
            find: TextInput::new(dil!("Belgede bul", "Find in document")),
            find_id: 0,
            hits: Vec::new(),
            hit: None,
            scanned: 0,
            jump: false,
            side: false,
            list: ListView::new(),
            at,
            password: None,
            dialog: None,
            full: false,
            invert: false,
            ctrl: false,
            buttons: [
                Button::new(dil!("Aç", "Open")).with_icon(Icon::Folder),
                Button::new(dil!("İçindekiler", "Contents")),
                Button::new("‹"),
                Button::new("›"),
                Button::new("−"),
                Button::new("+"),
                Button::new(dil!("Genişlik", "Width")),
                Button::new(dil!("Sayfa", "Page")),
                Button::new(dil!("Bul", "Find")),
            ],
            b_find: [Button::new("‹"), Button::new("›"), Button::new("×")],
            b_unlock: Button::new(dil!("Aç", "Open")).accent(),
            w: 0,
            h: 0,
            dirty: true,
            back: Vec::new(),
        };
        if let Some(p) = path {
            r.load(p);
        }
        r
    }

    fn close(&mut self) {
        if let Some(sh) = self.sh.take() {
            sh.jobs.lock().quit = true;
            sh.wake.notify_all();
        }
        self.bell = None;
        self.info = None;
        self.shown.clear();
        self.words.clear();
        self.asked.clear();
        self.tops.clear();
        self.hits.clear();
        self.hit = None;
        self.back.clear();
        (self.select, self.hover, self.password) = (None, None, None);
        self.finding = false;
        self.side = false;
        self.pan = 0;
        self.bar.pos = 0;
        self.error.clear();
    }

    fn load(&mut self, p: &str) {
        self.close();
        self.path = Some(p.to_string());
        self.dirty = true;
        let start = || -> larp::Result<(Arc<Shared>, File)> {
            let data = larp::fs::read(p)?;
            let (rx, tx) = larp::fs::pipe()?;
            let sh = Arc::new(Shared { jobs: Mutex::new(Jobs::default()), wake: Condvar::new(), bell: Mutex::new(tx) });
            let s = sh.clone();
            larp::thread::Builder::new().stack_size(8 << 20).spawn(move || worker(s, data))?;
            Ok((sh, rx))
        };
        match start() {
            Ok((sh, rx)) => (self.sh, self.bell) = (Some(sh), Some(rx)),
            Err(e) => self.error = e.describe().to_string(),
        }
    }

    fn tell(&self, f: impl FnOnce(&mut Jobs)) {
        if let Some(sh) = &self.sh {
            f(&mut sh.jobs.lock());
            sh.wake.notify_all();
        }
    }

    // ───────────────────────── Yerleşim ─────────────────────────

    fn view(&self) -> Rect {
        if self.full {
            return Rect::new(0, 0, self.w, self.h);
        }
        let x = if self.side { SIDE_W } else { 0 };
        Rect::new(x, BAR_H, self.w - x - ScrollBar::W, self.h - BAR_H - STATUS_H)
    }

    fn sizes(&self) -> &[(f32, f32)] {
        self.info.as_ref().map_or(&[], |i| &i.sizes)
    }

    fn gap(&self) -> i32 {
        if self.full { 0 } else { GAP }
    }

    /// Bir noktanın piksel karşılığı
    fn scale(&self) -> f32 {
        let v = self.view();
        let s = self.sizes();
        let Some(first) = s.first() else { return UNIT };
        let w = s.iter().map(|s| s.0).fold(1.0, f32::max);
        let z = match self.zoom {
            Zoom::Scale(z) => z * UNIT,
            Zoom::Width => ((v.w - 2 * self.gap()) as f32 / w).min(2.5 * UNIT),
            Zoom::Page => {
                let (w, h) = s.get(self.page()).unwrap_or(first);
                ((v.w - 2 * self.gap()) as f32 / w).min((v.h - 2 * self.gap()) as f32 / h)
            }
        };
        z.clamp(0.05, 12.0)
    }

    /// Sayfanın gerçekte çizildiği ölçek
    fn real(&self, i: usize, s: f32) -> f32 {
        let (w, h) = self.sizes()[i];
        let area = w * h * s * s;
        if area > MAX_AREA { s * libm::sqrtf(MAX_AREA / area) } else { s }
    }

    /// Sayfaların yerini hesaplar; ekranın üstündeki yer sayfada aynı kalır.
    fn arrange(&mut self) {
        let keep = self.top_place();
        let s = self.scale();
        let (v, gap) = (self.view(), self.gap());
        let mut y = gap;
        let mut tops = Vec::with_capacity(self.sizes().len() + 1);
        for (_, h) in self.sizes() {
            let h = (h * s + 0.5) as i32;
            // Tam ekranda her sayfa bir ekrandır
            let room = if self.full { (v.h - h).max(0) } else { 0 };
            tops.push(y + room / 2);
            y += h + gap + room;
        }
        tops.push(y);
        self.tops = tops;
        self.bar.rect = Rect::new(v.right(), v.y, ScrollBar::W, v.h);
        self.bar.total = y;
        self.bar.page = v.h;
        if let Some((p, f)) = keep {
            self.bar.pos = self.place(p, f);
        }
        self.bar.clamp();
        self.list.set_rect(Rect::new(0, BAR_H, SIDE_W, self.h - BAR_H - STATUS_H));
        self.dirty = true;
    }

    /// Görünümün üst kenarının sayfadaki yeri (sayfa boyuna oranla)
    fn top_place(&self) -> Option<(usize, f32)> {
        let i = self.tops.partition_point(|t| *t <= self.bar.pos + 1).checked_sub(1)?.min(self.tops.len().checked_sub(2)?);
        let h = self.tops[i + 1] - self.tops[i];
        Some((i, (self.bar.pos - self.tops[i]) as f32 / h.max(1) as f32))
    }

    fn place(&self, page: usize, part: f32) -> i32 {
        let Some(h) = self.tops.get(page + 1).map(|b| b - self.tops[page]) else { return 0 };
        self.tops[page] + (part * h as f32) as i32
    }

    /// Ekranda en çok yer kaplayan sayfa
    fn page(&self) -> usize {
        let mid = self.bar.pos + self.view().h / 3;
        self.tops.partition_point(|t| *t <= mid).saturating_sub(1).min(self.sizes().len().saturating_sub(1))
    }

    /// Sayfanın penceredeki yeri
    fn sheet(&self, i: usize, s: f32) -> Rect {
        let v = self.view();
        let (w, h) = self.sizes()[i];
        let (w, h) = ((w * s + 0.5) as i32, (h * s + 0.5) as i32);
        Rect::new(v.x + (v.w - w) / 2 + self.pan, v.y + self.tops[i] - self.bar.pos, w, h)
    }

    fn visible(&self) -> core::ops::Range<usize> {
        let n = self.sizes().len();
        if n == 0 || self.tops.len() != n + 1 {
            return 0..0;
        }
        let a = self.tops.partition_point(|t| *t <= self.bar.pos).saturating_sub(1).min(n - 1);
        let b = self.tops.partition_point(|t| *t < self.bar.pos + self.view().h).clamp(a + 1, n);
        a..b
    }

    /// Görünen ve komşu sayfaları iş parçacığından ister.
    fn ask(&mut self) {
        let r = self.visible();
        if r.is_empty() {
            return;
        }
        let s = self.scale();
        let n = self.sizes().len();
        let mut want: Vec<usize> = r.clone().collect();
        want.push(r.end);
        if r.start > 0 {
            want.push(r.start - 1);
        }
        want.retain(|i| *i < n);
        let mut left = KEEP_AREA;
        let mut keep = Vec::new();
        for &i in &want {
            let (w, h) = self.sizes()[i];
            let k = self.real(i, s);
            left -= (w * h * k * k) as i64;
            if left < 0 && !r.contains(&i) {
                continue;
            }
            keep.push((i, k));
        }
        self.shown.retain(|i, _| keep.iter().any(|k| k.0 == *i));
        let pages: Vec<(usize, f32)> = keep.iter().filter(|(i, k)| self.shown.get(i).is_none_or(|p| p.0 != *k)).copied().collect();
        let words: Vec<usize> = r.filter(|i| !self.words.contains_key(i) && !self.asked.contains(i)).collect();
        self.asked.extend(&words);
        self.tell(|j| {
            j.pages = pages;
            j.words.extend(words);
        });
    }

    fn scroll_to(&mut self, y: i32) {
        self.bar.pos = y;
        self.bar.clamp();
        self.dirty = true;
    }

    fn go(&mut self, page: usize) {
        if let Some(&t) = self.tops.get(page.min(self.sizes().len().saturating_sub(1))) {
            let room = if self.full { (self.view().h - (self.sizes()[page.min(self.sizes().len() - 1)].1 * self.scale()) as i32).max(0) / 2 } else { self.gap() };
            self.scroll_to(t - room);
        }
    }

    fn set_zoom(&mut self, z: Zoom) {
        self.zoom = match z {
            Zoom::Scale(z) => Zoom::Scale(z.clamp(0.1, 8.0)),
            z => z,
        };
        self.pan = 0;
        self.arrange();
    }

    fn zoom_by(&mut self, k: f32) {
        let z = self.scale() / UNIT * k;
        self.set_zoom(Zoom::Scale(z));
    }

    fn pan_by(&mut self, dx: i32) {
        let w = self.visible().map(|i| (self.sizes()[i].0 * self.scale()) as i32).max().unwrap_or(0);
        let most = ((w - self.view().w) / 2 + self.gap()).max(0);
        self.pan = if w > self.view().w { (self.pan + dx).clamp(-most, most) } else { 0 };
        self.dirty = true;
    }

    fn set_full(&mut self, on: bool, ctx: &mut Ctx) {
        self.full = on;
        self.finding = false;
        self.zoom = if on { Zoom::Page } else { Zoom::Width };
        ctx.actions.push(Action::Fullscreen(on));
        let p = self.page();
        self.arrange();
        self.go(p);
    }

    // ───────────────────────── Metin ─────────────────────────

    fn glyphs(&self, page: usize) -> impl Iterator<Item = (usize, usize, &text::Glyph)> {
        self.words.get(&page).into_iter().flat_map(|w| w.lines.iter().enumerate().flat_map(|(l, x)| x.glyphs.iter().map(move |g| (l, g)))).enumerate().map(|(i, (l, g))| (i, l, g))
    }

    /// Penceredeki noktanın sayfası ve sayfadaki yeri
    fn point(&self, x: i32, y: i32) -> Option<(usize, (f32, f32))> {
        let s = self.scale();
        let r = self.visible();
        let i = r.clone().find(|&i| y < self.sheet(i, s).bottom()).or(r.last())?;
        let f = self.sheet(i, s);
        Some((i, ((x - f.x) as f32 / s, (y - f.y) as f32 / s)))
    }

    /// Noktaya en yakın harf; `near`: üstünde olması gerekmez
    fn spot(&self, x: i32, y: i32, near: bool) -> Option<Spot> {
        let (page, p) = self.point(x, y)?;
        let mut best: Option<(f32, usize)> = None;
        for (i, _, g) in self.glyphs(page) {
            let (x0, y0, x1, y1) = bounds(&g.quad);
            let dx = (x0 - p.0).max(p.0 - x1).max(0.0);
            let dy = (y0 - p.1).max(p.1 - y1).max(0.0);
            // Aynı satır, yandaki sütundan önce gelir
            let d = dx + dy * 6.0;
            if d < best.map_or(f32::MAX, |b| b.0) {
                // Harfin sağ yarısı bir sonraki yer demektir
                let after = near && p.0 > (x0 + x1) / 2.0;
                best = Some((d, i + after as usize));
            }
        }
        best.filter(|b| near || b.0 <= 0.0).map(|b| (page, b.1))
    }

    fn range(&self) -> Option<(Spot, Spot)> {
        let (a, b) = self.select?;
        if a == b { None } else { Some((a.min(b), a.max(b))) }
    }

    fn selected_text(&self) -> String {
        let Some((a, b)) = self.range() else { return String::new() };
        let mut out = String::new();
        for page in a.0..=b.0 {
            let mut last = None;
            for (i, l, g) in self.glyphs(page) {
                if (page, i) < a || (page, i) >= b {
                    continue;
                }
                if last != Some(l) && !out.is_empty() {
                    out.push('\n');
                }
                last = Some(l);
                out.push_str(&g.text);
            }
        }
        out
    }

    fn copy(&mut self, ctx: &mut Ctx) {
        let t = self.selected_text();
        if !t.is_empty() {
            ctx.actions.push(Action::CopyText(t));
        }
    }

    /// Çift tıklanan sözcüğü seçer.
    fn pick_word(&mut self, x: i32, y: i32) {
        let Some((page, at)) = self.spot(x, y, false) else { return };
        let all: Vec<(usize, bool)> = self.glyphs(page).map(|(_, l, g)| (l, g.text.chars().all(char::is_alphanumeric))).collect();
        let same = |i: &usize| all[*i] == (all[at].0, true);
        let a = (0..=at).rev().take_while(same).last().unwrap_or(at);
        let b = (at..all.len()).take_while(same).last().unwrap_or(at);
        self.select = Some(((page, a), (page, b + 1)));
    }

    // ───────────────────────── Arama ─────────────────────────

    fn start_find(&mut self) {
        self.find_id += 1;
        self.hits.clear();
        self.hit = None;
        self.scanned = 0;
        self.jump = true;
        let (id, what, from) = (self.find_id, self.find.text.clone(), self.page());
        if what.trim().is_empty() {
            self.scanned = usize::MAX;
            // Süren arama boş bir aramayla durdurulur
            self.tell(|j| j.find = Some((id, String::new(), 0)));
            return;
        }
        self.tell(|j| j.find = Some((id, what, from)));
    }

    fn open_find(&mut self) {
        self.finding = true;
        self.at.focused = false;
        self.find.focused = true;
        self.find.select_all();
        self.dirty = true;
    }

    fn show_hit(&mut self, i: usize) {
        self.hit = Some(i);
        let h = self.hits[i];
        self.jump = false;
        self.dirty = true;
        // Metni daha gelmemiş sayfada önce sayfanın başına gidilir
        let y = self.glyphs(h.page).nth(h.from).map(|(_, _, g)| bounds(&g.quad));
        let s = self.scale();
        let v = self.view();
        match y {
            Some((x0, y0, x1, y1)) => {
                let f = self.sheet(h.page, s);
                let (top, low) = (f.y + (y0 * s) as i32, f.y + (y1 * s) as i32);
                if top < v.y + 40 || low > v.bottom() - 40 {
                    self.scroll_to(self.bar.pos + top - v.y - v.h / 3);
                }
                let (l, r) = (f.x + (x0 * s) as i32, f.x + (x1 * s) as i32);
                if l < v.x || r > v.right() {
                    self.pan_by(v.x + v.w / 2 - l);
                }
            }
            None => {
                self.go(h.page);
                self.jump = true;
            }
        }
    }

    fn next_hit(&mut self, back: bool) {
        let n = self.hits.len();
        if n > 0 {
            let i = self.hit.map_or(0, |i| if back { (i + n - 1) % n } else { (i + 1) % n });
            self.show_hit(i);
        }
    }

    // ───────────────────────── Gelen sonuçlar ─────────────────────────

    fn take(&mut self, o: Out) {
        match o {
            Out::Open(Ok(mut i)) => {
                self.password = None;
                self.list.set_items(i.outline.iter().map(|e| ListItem::new(&format!("{}{}", "    ".repeat(e.depth.min(6)), e.title.trim()))).collect());
                self.side = !i.outline.is_empty() && self.w > 900;
                i.title = i.title.filter(|t| t.trim().chars().count() > 2);
                self.info = Some(i);
                self.arrange();
            }
            Out::Open(Err(Fail::Password)) => {
                let again = self.password.is_some();
                self.error = if again { dil!("Parola yanlış", "Wrong password").into() } else { String::new() };
                let mut t = TextInput::new(dil!("Parola", "Password"));
                (t.password, t.focused) = (true, true);
                self.password = Some(t);
            }
            Out::Open(Err(e)) => {
                self.error = why(&e).into();
            }
            Out::Page(i, s, mut img) => {
                if self.invert {
                    invert(&mut img);
                }
                self.shown.insert(i, (s, img));
            }
            Out::Words(i, w) => {
                self.words.insert(i, w);
                if self.jump
                    && let Some(h) = self.hit
                    && self.hits.get(h).is_some_and(|x| x.page == i)
                {
                    self.show_hit(h);
                }
            }
            Out::Hits(id, hits, done) if id == self.find_id => {
                let cur = self.hit.map(|i| self.hits[i]);
                self.hits.extend(hits);
                self.hits.sort_by_key(|h| (h.page, h.from));
                self.hit = cur.and_then(|c| self.hits.iter().position(|h| *h == c));
                self.scanned = done;
                if self.jump && self.hit.is_none() && !self.hits.is_empty() {
                    let p = self.page();
                    let i = self.hits.iter().position(|h| h.page >= p).unwrap_or(0);
                    self.show_hit(i);
                }
            }
            Out::Hits(..) => {}
        }
        self.dirty = true;
    }

    fn follow(&mut self, t: &Target, ctx: &mut Ctx) {
        match t {
            Target::Page(p, y) => {
                self.back.push(self.bar.pos);
                if self.full {
                    return self.go(*p);
                }
                let y = (y * self.scale()) as i32;
                if let Some(&t) = self.tops.get(*p) {
                    self.scroll_to(t + y - self.gap());
                }
            }
            // Belge başka türden bir şey çalıştıramaz
            Target::Web(u) if u.starts_with("http://") || u.starts_with("https://") => ctx.actions.push(Action::Launch { program: "tarayici".into(), arg: u.clone() }),
            Target::Web(_) => {}
        }
    }

    fn open_dialog(&mut self) {
        let dir = self.path.as_ref().and_then(|p| p.rfind('/').map(|i| if i == 0 { "/".to_string() } else { p[..i].to_string() })).unwrap_or_else(|| "/home/larp".to_string());
        self.dialog = Some(FileDialog::new(FileMode::Open, &dir, &["pdf"]));
        self.dirty = true;
    }

    fn press(&mut self, i: usize) {
        match i {
            b::OPEN => self.open_dialog(),
            b::SIDE => {
                self.side = !self.side;
                self.arrange();
            }
            b::PREV => self.go(self.page().saturating_sub(1)),
            b::NEXT => self.go(self.page() + 1),
            b::OUT => self.zoom_by(1.0 / 1.25),
            b::IN => self.zoom_by(1.25),
            b::WIDTH => self.set_zoom(Zoom::Width),
            b::PAGE => {
                let p = self.page();
                self.set_zoom(Zoom::Page);
                self.go(p);
            }
            b::FIND if self.finding => {
                self.finding = false;
                self.arrange();
            }
            _ => self.open_find(),
        }
        self.dirty = true;
    }

    fn layout(&mut self) {
        let mut x = 10;
        let mut put = |b: &mut Button, w: i32| {
            b.rect = Rect::new(x, 7, w, 32);
            x += w + 6;
        };
        let [open, side, prev, next, out, zin, width, page, find] = &mut self.buttons;
        put(open, 72);
        let w = side.pref_w();
        put(side, w);
        put(prev, 32);
        let mut at = Button::new("");
        put(&mut at, 104);
        self.at.rect = Rect::new(at.rect.x, 7, 48, 32);
        put(next, 32);
        put(out, 32);
        let mut z = Button::new("");
        put(&mut z, 50);
        put(zin, 32);
        let w = width.pref_w();
        put(width, w);
        let w = page.pref_w();
        put(page, w);
        let w = find.pref_w();
        find.rect = Rect::new((self.w - w - 10).max(x), 7, w, 32);
        // Arama kutusu
        let r = self.find_box();
        self.find.rect = Rect::new(r.x + 8, r.y + 8, r.w - 200, 32);
        for (i, b) in self.b_find.iter_mut().enumerate() {
            b.rect = Rect::new(r.right() - 112 + i as i32 * 36, r.y + 8, 32, 32);
        }
    }

    fn find_box(&self) -> Rect {
        let w = 420.min(self.w - 20);
        Rect::new(self.w - w - 20, BAR_H + 8, w, 48)
    }

    fn lock_box(&self) -> Rect {
        let w = 380.min(self.w - 20);
        Rect::new((self.w - w) / 2, (self.h - 190) / 2, w, 190)
    }

    // ───────────────────────── Çizim ─────────────────────────

    fn draw_pages(&mut self, c: &mut Canvas) {
        let v = self.view();
        let old = c.clip;
        c.set_clip(v.intersect(&old));
        let s = self.scale();
        for i in self.visible() {
            let f = self.sheet(i, s);
            let paper = if self.invert { 0x16171b } else { WHITE };
            match self.shown.get(&i) {
                Some((_, img)) if (img.w - f.w).abs() <= 1 && (img.h - f.h).abs() <= 1 => c.image(img, f.x, f.y),
                // Yeni ölçekte çizilene kadar eldeki resim büyütülür ya da küçültülür
                Some((_, img)) => stretch(c, img, f),
                None => c.fill(f, paper),
            }
            if !self.shown.contains_key(&i) && f.h > 80 {
                let y = (f.y + f.h / 2).clamp(v.y + 20, v.bottom() - 40).clamp(f.y, f.bottom() - 20);
                c.text_center(Rect::new(f.x, y, f.w, 20), dil!("Çiziliyor…", "Drawing…"), MUTED, Font::Small);
            }
            let area = |q: &[(f32, f32); 4]| {
                let (x0, y0, x1, y1) = bounds(q);
                let (a, b) = (f.x + libm::floorf(x0 * s) as i32, f.y + libm::floorf(y0 * s) as i32);
                Rect::new(a, b, (f.x + libm::ceilf(x1 * s) as i32 - a).max(1), (f.y + libm::ceilf(y1 * s) as i32 - b).max(1))
            };
            if self.finding && !self.hits.is_empty() {
                let from = self.hits.partition_point(|h| h.page < i);
                for (k, h) in self.hits.iter().enumerate().skip(from).take_while(|(_, h)| h.page == i) {
                    let (col, a) = if self.hit == Some(k) { (0xff8c1a, 130) } else { (0xffd84d, 100) };
                    self.mark(c, i, h.from, h.to, &area, col, a);
                }
            }
            if let Some((a, b)) = self.range()
                && a.0 <= i
                && i <= b.0
            {
                let from = if a.0 == i { a.1 } else { 0 };
                let to = if b.0 == i { b.1 } else { usize::MAX };
                self.mark(c, i, from, to, &area, 0x3d7bff, 90);
            }
        }
        c.clip = old;
    }

    /// Aynı satırdaki harfleri tek parça işaretler.
    fn mark(&self, c: &mut Canvas, page: usize, from: usize, to: usize, area: &dyn Fn(&[(f32, f32); 4]) -> Rect, col: u32, alpha: u32) {
        let mut run: Option<(usize, Rect)> = None;
        for (i, l, g) in self.glyphs(page).skip(from) {
            if i >= to {
                break;
            }
            let r = area(&g.quad);
            run = match run {
                Some((k, u)) if k == l => Some((l, u.union(&r))),
                last => {
                    if let Some((_, u)) = last {
                        self.tint(c, u, col, alpha);
                    }
                    Some((l, r))
                }
            };
        }
        if let Some((_, u)) = run {
            self.tint(c, u, col, alpha);
        }
    }

    /// Fosforlu kalem gibi: kâğıt boyanır, yazı koyu kalır.
    fn tint(&self, c: &mut Canvas, r: Rect, col: u32, alpha: u32) {
        if self.invert {
            return c.blend(r, col, alpha);
        }
        let r = r.intersect(&c.clip);
        let by = [16, 8, 0].map(|s| 255 - (255 - (col >> s & 255)) * (alpha + 60).min(255) / 255);
        for y in r.y..r.bottom() {
            for p in &mut c.px[(y * c.w + r.x) as usize..][..r.w.max(0) as usize] {
                *p = (*p >> 16 & 255) * by[0] / 255 << 16 | (*p >> 8 & 255) * by[1] / 255 << 8 | (*p & 255) * by[2] / 255;
            }
        }
    }

    fn draw_bar(&mut self, c: &mut Canvas) {
        c.fill(Rect::new(0, 0, self.w, BAR_H), SURFACE);
        c.hline(0, BAR_H - 1, self.w, BORDER);
        let has = self.info.is_some();
        for (i, b) in self.buttons.iter_mut().enumerate() {
            b.enabled = has || i == b::OPEN;
        }
        self.buttons[b::SIDE].enabled = !self.list.items.is_empty() && has;
        self.buttons[b::SIDE].active = self.side;
        self.buttons[b::WIDTH].active = has && self.zoom == Zoom::Width;
        self.buttons[b::PAGE].active = has && self.zoom == Zoom::Page;
        self.buttons[b::FIND].active = self.finding;
        for b in &self.buttons {
            b.paint(c);
        }
        if has {
            if !self.at.focused {
                self.at.set_text(&(self.page() + 1).to_string());
            }
            self.at.paint(c);
            let y = 7 + (32 - Font::Regular.height()) / 2;
            c.text_fit(self.at.rect.right() + 5, y, &format!("/ {}", self.sizes().len()), TEXT_DIM, Font::Regular, 52);
            let r = Rect::new(self.buttons[b::OUT].rect.right(), 7, self.buttons[b::IN].rect.x - self.buttons[b::OUT].rect.right(), 32);
            c.text_center(r, &dil!(format!("%{}" => "{}%", (self.scale() / UNIT * 100.0 + 0.5) as i32)), TEXT, Font::Small);
        }
    }

    fn draw_find(&mut self, c: &mut Canvas) {
        let r = self.find_box();
        c.round_rect(r, 10, BORDER_ACTIVE);
        c.round_rect(r.inset(1), 9, SURFACE);
        self.find.paint(c);
        let done = self.scanned >= self.sizes().len();
        let t = match self.hit {
            Some(i) => format!("{} / {}{}", i + 1, self.hits.len(), if done { "" } else { "…" }),
            None if self.find.text.trim().is_empty() => String::new(),
            None if done => dil!("Yok", "None").into(),
            None => dil!("Aranıyor…", "Searching…").into(),
        };
        let x = self.find.rect.right() + 4;
        let col = if done && self.hits.is_empty() { RED } else { TEXT_DIM };
        c.text_center(Rect::new(x, r.y + 8, self.b_find[0].rect.x - x - 4, 32), &t, col, Font::Small);
        for b in &mut self.b_find[..2] {
            b.enabled = !self.hits.is_empty();
        }
        for b in &self.b_find {
            b.paint(c);
        }
    }

    fn draw_status(&self, c: &mut Canvas) {
        let y = self.h - STATUS_H;
        c.fill(Rect::new(0, y, self.w, STATUS_H), INSET);
        c.hline(0, y, self.w, BORDER);
        let t = match (&self.hover, &self.info, &self.path) {
            (Some(Target::Web(u)), ..) => u.clone(),
            (Some(Target::Page(p, _)), ..) => dil!(format!("Sayfa {}" => "Page {}", p + 1)),
            (None, Some(i), Some(p)) => {
                let (w, h) = i.sizes[self.page()];
                let mm = |v: f32| (v * 25.4 / 72.0 + 0.5) as i32;
                dil!(format!("{}   ·   {} sayfa   ·   {} × {} mm" => "{}   ·   {} pages   ·   {} × {} mm", larp::fs::file_name(p), i.sizes.len(), mm(w), mm(h)))
            }
            _ => String::new(),
        };
        c.text_fit(10, y + (STATUS_H - Font::Small.height()) / 2, &t, TEXT_DIM, Font::Small, self.w - 20);
    }

    fn draw_lock(&mut self, c: &mut Canvas) {
        let r = self.lock_box();
        let Some(t) = &mut self.password else { return };
        c.round_rect(r, 12, BORDER_ACTIVE);
        c.round_rect(r.inset(1), 11, SURFACE);
        c.text(r.x + 20, r.y + 18, dil!("Belge parolayla korunuyor", "This document is password protected"), WHITE, Font::Bold);
        if !self.error.is_empty() {
            c.text(r.x + 20, r.y + 50, &self.error, RED, Font::Small);
        }
        t.rect = Rect::new(r.x + 20, r.y + 78, r.w - 40, 34);
        t.paint(c);
        self.b_unlock.rect = Rect::new(r.right() - 120, r.bottom() - 52, 100, 34);
        self.b_unlock.paint(c);
    }

    fn unlock(&mut self) {
        if let Some(t) = &self.password {
            let p = t.text.clone();
            self.error.clear();
            self.tell(|j| j.password = Some(p));
        }
    }
}

fn bounds(q: &[(f32, f32); 4]) -> (f32, f32, f32, f32) {
    q.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, p| (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1)))
}

/// Koyu görünüm: açıklık ters çevrilir, renk tonu kalır.
fn invert(img: &mut Image) {
    for p in &mut img.px {
        let [r, g, b] = [16, 8, 0].map(|s| (*p >> s & 255) as i32);
        let shift = 255 - r.max(g).max(b) - r.min(g).min(b);
        // Tam siyah yerine pencerenin koyusu
        let ch = |v: i32| 22 + (v + shift).clamp(0, 255) * 210 / 255;
        *p = 0xff00_0000 | (ch(r) as u32) << 16 | (ch(g) as u32) << 8 | ch(b) as u32;
    }
}

fn stretch(c: &mut Canvas, img: &Image, f: Rect) {
    let r = f.intersect(&c.clip);
    for y in r.y..r.bottom() {
        let sy = ((y - f.y) as i64 * img.h as i64 / f.h.max(1) as i64) as i32;
        let row = &img.px[(sy.min(img.h - 1) * img.w) as usize..][..img.w as usize];
        let at = (y * c.w) as usize;
        for x in r.x..r.right() {
            let sx = ((x - f.x) as i64 * img.w as i64 / f.w.max(1) as i64) as usize;
            c.px[at + x as usize] = row[sx.min(row.len() - 1)] & 0xff_ffff;
        }
    }
}

fn why(e: &Fail) -> &'static str {
    match e {
        Fail::Password => dil!("belge parolayla korunuyor", "the document is password protected"),
        Fail::Locked => dil!("şifreleme türü desteklenmiyor", "unsupported encryption"),
        Fail::Broken => dil!("PDF değil ya da dosya bozuk", "not a PDF, or the file is damaged"),
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.close();
    }
}

impl App for Reader {
    fn title(&self) -> String {
        let name = match (&self.info, &self.path) {
            (Some(Info { title: Some(t), .. }), _) => t.trim(),
            (_, Some(p)) => larp::fs::file_name(p),
            _ => return dil!("PDF Okuyucu", "PDF Reader").to_string(),
        };
        dil!(format!("{} — PDF Okuyucu" => "{} — PDF Reader", name))
    }

    fn icon(&self) -> Icon {
        Icon::Pdf
    }

    fn initial_size(&self) -> (i32, i32) {
        (860, 680)
    }

    fn min_size(&self) -> (i32, i32) {
        (680, 320)
    }

    fn resize(&mut self, w: i32, h: i32) {
        (self.w, self.h) = (w, h);
        self.layout();
        self.arrange();
    }

    fn poll_fd(&self) -> Option<usize> {
        self.bell.as_ref().map(|f| f.fd())
    }

    fn readable(&mut self, _ctx: &mut Ctx) {
        let mut buf = [0u8; 16];
        let gone = self.bell.as_mut().is_none_or(|f| f.read(&mut buf).unwrap_or(0) == 0);
        if gone {
            self.bell = None;
        }
        let Some(sh) = &self.sh else { return };
        let out = core::mem::take(&mut sh.jobs.lock().out);
        for o in out {
            self.take(o);
        }
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        self.ask();
        c.fill(c.bounds(), if self.full { BLACK } else { INSET });
        if self.info.is_some() {
            self.draw_pages(c);
        } else {
            let v = self.view();
            let (msg, col) = if self.password.is_some() {
                (String::new(), TEXT_DIM)
            } else if !self.error.is_empty() {
                (dil!(format!("Açılamadı: {}" => "Could not open: {}", self.error)), RED)
            } else if self.sh.is_some() {
                (dil!("Açılıyor…", "Opening…").to_string(), TEXT_DIM)
            } else {
                (dil!("Bir PDF açın ya da buraya sürükleyip bırakın", "Open a PDF or drop one here").to_string(), TEXT_DIM)
            };
            if !msg.is_empty() {
                let cy = v.y + v.h / 2;
                gui::icons::draw(c, Icon::Pdf, v.x + v.w / 2 - 32, cy - 60, 64);
                c.text_center(Rect::new(v.x + 10, cy + 12, v.w - 20, 24), &msg, col, Font::Regular);
            }
        }
        if !self.full {
            if self.info.is_some() {
                self.bar.paint(c);
            }
            if self.side {
                self.list.paint(c);
                c.vline(SIDE_W - 1, BAR_H, self.h - BAR_H - STATUS_H, BORDER);
            }
            self.draw_bar(c);
            self.draw_status(c);
            if self.finding {
                self.draw_find(c);
            }
        }
        self.draw_lock(c);
        if let Some(d) = &mut self.dialog {
            d.paint(c, Rect::new(0, 0, self.w, self.h));
        }
        Some(c.bounds())
    }

    fn focus_changed(&mut self, _focused: bool) {
        self.ctrl = false;
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        // Tekerlek olayı değiştirici taşımaz; Ctrl basılıysa yakınlaştırır
        self.ctrl = ev.ctrl();
        if !ev.pressed {
            return;
        }
        if let Some(d) = &mut self.dialog {
            self.dirty = true;
            match d.key(ev, ctx) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    self.load(&p);
                }
                DialogEvent::Cancel => self.dialog = None,
                _ => {}
            }
            return;
        }
        if ev.ctrl_letter() == Some('o') {
            return self.open_dialog();
        }
        if let Some(t) = &mut self.password {
            self.dirty = true;
            if t.key(ev, ctx) == InputEvent::Submit {
                self.unlock();
            }
            return;
        }
        if self.info.is_none() {
            return;
        }
        self.dirty = true;
        if self.at.focused {
            match self.at.key(ev, ctx) {
                InputEvent::Submit => {
                    self.at.focused = false;
                    if let Ok(n) = self.at.text.trim().parse::<usize>() {
                        self.go(n.saturating_sub(1));
                    }
                }
                InputEvent::Cancel => self.at.focused = false,
                _ => {}
            }
            return;
        }
        match (ev.ctrl_letter(), ev.code) {
            (Some('f'), _) => return self.open_find(),
            (_, key::F3) => return self.next_hit(ev.shift()),
            _ => {}
        }
        if self.finding && self.find.focused && !matches!(ev.code, key::PAGE_UP | key::PAGE_DOWN | key::UP | key::DOWN) {
            match self.find.key(ev, ctx) {
                InputEvent::Changed => self.start_find(),
                InputEvent::Submit => self.next_hit(ev.shift()),
                InputEvent::Cancel => self.finding = false,
                _ => {}
            }
            return;
        }
        let page = self.view().h - 40;
        match ev.code {
            key::ESC if self.full => self.set_full(false, ctx),
            key::ESC if self.finding => self.finding = false,
            key::ESC => self.select = None,
            0x57 => self.set_full(!self.full, ctx),
            key::BACKSPACE => {
                if let Some(y) = self.back.pop() {
                    self.scroll_to(y);
                }
            }
            key::LEFT if ev.alt() => {
                if let Some(y) = self.back.pop() {
                    self.scroll_to(y);
                }
            }
            key::PAGE_DOWN | key::DOWN | key::RIGHT | key::SPACE if self.full => self.go(self.page() + 1),
            key::PAGE_UP | key::UP | key::LEFT if self.full => self.go(self.page().saturating_sub(1)),
            key::SPACE if ev.shift() => self.scroll_to(self.bar.pos - page),
            key::PAGE_DOWN | key::SPACE => self.scroll_to(self.bar.pos + page),
            key::PAGE_UP => self.scroll_to(self.bar.pos - page),
            key::DOWN => self.scroll_to(self.bar.pos + 60),
            key::UP => self.scroll_to(self.bar.pos - 60),
            key::HOME => self.scroll_to(0),
            key::END => self.scroll_to(i32::MAX / 2),
            key::LEFT | key::RIGHT => {
                let right = ev.code == key::RIGHT;
                let wide = self.visible().any(|i| (self.sizes()[i].0 * self.scale()) as i32 > self.view().w);
                match (wide, right) {
                    (true, _) => self.pan_by(if right { -60 } else { 60 }),
                    (_, true) => self.go(self.page() + 1),
                    _ => self.go(self.page().saturating_sub(1)),
                }
            }
            _ => match (ev.ctrl_letter(), ev.ch) {
                (Some('c'), _) => self.copy(ctx),
                (Some('a'), _) => {
                    let p = self.page();
                    self.select = Some(((p, 0), (p, self.glyphs(p).count())));
                }
                (Some('g'), _) => {
                    self.at.focused = true;
                    self.at.select_all();
                }
                (Some(_), _) => {}
                (_, Some('+' | '=')) => self.zoom_by(1.25),
                (_, Some('-')) => self.zoom_by(1.0 / 1.25),
                (_, Some('0')) => self.set_zoom(Zoom::Width),
                (_, Some('1')) => self.set_zoom(Zoom::Scale(1.0)),
                (_, Some('9')) => self.press(b::PAGE),
                (_, Some('/')) => self.open_find(),
                (_, Some('k' | 'K')) => {
                    self.invert = !self.invert;
                    self.shown.clear();
                }
                _ => {}
            },
        }
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if let Some(d) = &mut self.dialog {
            match d.mouse(ev) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    self.load(&p);
                }
                DialogEvent::Cancel => self.dialog = None,
                DialogEvent::Redraw => {}
                DialogEvent::None => return,
            }
            self.dirty = true;
            return;
        }
        if let Some(t) = &mut self.password {
            t.mouse(ev);
            self.dirty = true;
            if self.b_unlock.mouse(ev) {
                self.unlock();
            }
            if ev.y >= BAR_H {
                return;
            }
        }
        let left = ev.button & 1 != 0;
        if !self.full {
            if ev.kind != MouseKind::Move || ev.y < BAR_H + 2 {
                self.dirty = true;
            }
            let hit = (0..self.buttons.len()).fold(None, |h, i| if self.buttons[i].mouse(ev) { Some(i) } else { h });
            if let Some(i) = hit {
                return self.press(i);
            }
            if self.info.is_none() {
                return;
            }
            let was = self.at.focused;
            self.at.mouse(ev);
            if self.at.focused && !was {
                self.at.select_all();
                self.find.focused = false;
            }
            if self.finding && !self.selecting && self.find_box().contains(ev.x, ev.y) {
                self.dirty = true;
                self.find.mouse(ev);
                for i in 0..3 {
                    if self.b_find[i].mouse(ev) {
                        match i {
                            2 => self.finding = false,
                            _ => self.next_hit(i == 0),
                        }
                    }
                }
                return;
            }
            if ev.kind == MouseKind::Down {
                self.find.focused = false;
            }
            if self.bar.mouse(ev) {
                self.dirty = true;
                return;
            }
            if self.bar.dragging() || ev.y < BAR_H && self.drag.is_none() && !self.selecting {
                return;
            }
            if self.side && ev.x < SIDE_W && !self.selecting && self.drag.is_none() {
                match self.list.mouse(ev) {
                    ListEvent::Select(i) | ListEvent::Activate(i) => {
                        if let Some(t) = self.info.as_ref().and_then(|x| x.outline.get(i)?.to.clone()) {
                            self.follow(&t, ctx);
                        }
                    }
                    ListEvent::Redraw => {}
                    ListEvent::None => return,
                }
                self.dirty = true;
                return;
            }
        }
        if self.info.is_none() {
            return;
        }
        match ev.kind {
            MouseKind::Wheel(d) if self.ctrl => self.zoom_by(if d < 0 { 1.15 } else { 1.0 / 1.15 }),
            MouseKind::Wheel(d) if self.full => self.go(if d > 0 { self.page() + 1 } else { self.page().saturating_sub(1) }),
            MouseKind::Wheel(d) => self.scroll_to(self.bar.pos + d * 80),
            MouseKind::Down if left && ev.double => {
                self.pick_word(ev.x, ev.y);
                self.dirty = true;
            }
            MouseKind::Down if left => {
                self.select = None;
                self.dirty = true;
                if let Some(t) = self.link_at(ev.x, ev.y) {
                    return self.follow(&t, ctx);
                }
                match self.spot(ev.x, ev.y, false).and_then(|_| self.spot(ev.x, ev.y, true)) {
                    Some(s) => {
                        self.select = Some((s, s));
                        self.selecting = true;
                    }
                    // Boş yerden tutulunca sayfa sürüklenir
                    None => self.drag = Some((ev.x, ev.y, self.pan, self.bar.pos)),
                }
            }
            MouseKind::Move if self.selecting => {
                let v = self.view();
                if ev.y < v.y {
                    self.scroll_to(self.bar.pos - 30);
                } else if ev.y >= v.bottom() {
                    self.scroll_to(self.bar.pos + 30);
                }
                if let (Some(s), Some((a, _))) = (self.spot(ev.x, ev.y, true), self.select) {
                    self.select = Some((a, s));
                    self.dirty = true;
                }
            }
            MouseKind::Move => {
                if let Some((x, y, _, top)) = self.drag {
                    self.scroll_to(top - (ev.y - y));
                    let dx = ev.x - x;
                    self.pan_by(dx);
                    if let Some(d) = &mut self.drag {
                        d.0 = ev.x;
                    }
                    return;
                }
                let h = self.link_at(ev.x, ev.y);
                if h != self.hover {
                    self.hover = h;
                    self.dirty = true;
                }
            }
            MouseKind::Up => {
                self.selecting = false;
                self.drag = None;
            }
            _ => {}
        }
    }

    fn dropped(&mut self, _x: i32, _y: i32, kind: &str, data: &str, _ctx: &mut Ctx) {
        if kind == "dosya"
            && let Some(p) = data.lines().next()
        {
            self.load(p);
        }
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        self.dirty = true;
        if let Some(d) = &mut self.dialog {
            d.paste(text);
        } else if let Some(t) = &mut self.password {
            t.paste(text);
        } else if self.finding && self.find.paste(text) == InputEvent::Changed {
            self.start_find();
        }
    }
}

impl Reader {
    fn link_at(&self, x: i32, y: i32) -> Option<Target> {
        if !self.view().contains(x, y) {
            return None;
        }
        let (page, p) = self.point(x, y)?;
        let l = self.words.get(&page)?.links.iter().rev().find(|l| l.area[0] <= p.0 && p.0 <= l.area[2] && l.area[1] <= p.1 && p.1 <= l.area[3])?;
        Some(l.to.clone())
    }
}

// ─────────────────────────────── Komut satırı ───────────────────────────────

/// `1,3-5` gibi bir sayfa listesi
fn parse_pages(s: &str, n: usize) -> Option<Vec<usize>> {
    let mut out = Vec::new();
    for part in s.split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        let a = if a.is_empty() { 1 } else { a.trim().parse().ok()? };
        let b = if b.is_empty() { n } else { b.trim().parse().ok()? };
        if a == 0 || b < a || a > n {
            return None;
        }
        out.extend(a - 1..b.min(n));
    }
    Some(out)
}

fn command(a: &larp::cli::Args) -> i32 {
    use larp::cli;
    let mut status = 0;
    for f in &a.free {
        let doc = larp::fs::read(f).map_err(|e| e.describe()).and_then(|d| Doc::open(d, a.value('p').unwrap_or("").as_bytes()).map_err(|e| why(&e)));
        let doc = match doc {
            Ok(d) => d,
            Err(e) => {
                larp::eprintln!("pdf: {f}: {e}");
                status = 1;
                continue;
            }
        };
        let n = doc.pages.len();
        let pages = match a.value('s').map(|s| parse_pages(s, n)) {
            Some(None) => cli::fail(dil!(format!("böyle bir sayfa yok (belge {} sayfa)" => "no such page (the document has {} pages)", n))),
            Some(Some(p)) => p,
            None if a.value('o').is_some() => alloc::vec![0],
            None => (0..n).collect(),
        };
        if let Some(out) = a.value('o') {
            let dpi = a.num('d', 96).clamp(10, 600) as f32;
            for &i in &pages {
                let Some(img) = doc.render(i, dpi / 72.0, None) else { continue };
                // Birden çok sayfada ada sayfa numarası eklenir
                let name = match out.rsplit_once('.') {
                    Some((a, e)) if pages.len() > 1 => format!("{a}-{}.{e}", i + 1),
                    _ => out.to_string(),
                };
                if let Err(e) = larp::fs::write(&name, &gui::image::encode_png(&img)) {
                    cli::fail(format!("{name}: {}", e.describe()));
                }
            }
        } else if a.has('m') {
            for (k, &i) in pages.iter().enumerate() {
                if k > 0 {
                    larp::println!("\n");
                }
                let t = text::plain(&text::lines(&doc.letters(i)));
                larp::println!("{}", t.replace(|c: char| c.is_control() && c != '\n', ""));
            }
        } else {
            let (w, h) = doc.size(0);
            let mm = |v: f32| (v * 25.4 / 72.0 + 0.5) as i32;
            dil!(larp::println!("{}: {} sayfa, {} × {} mm" => "{}: {} pages, {} × {} mm", f, n, mm(w), mm(h)));
            for (k, name) in [
                ("Title", dil!("Başlık", "Title")),
                ("Author", dil!("Yazar", "Author")),
                ("Subject", dil!("Konu", "Subject")),
                ("Creator", dil!("Oluşturan", "Creator")),
                ("Producer", dil!("Üreten", "Producer")),
            ] {
                if let Some(v) = doc.info(k) {
                    // Belgeden gelen denetim karakterleri uçbirime gitmesin
                    let v: String = v.chars().filter(|c| !c.is_control()).collect();
                    larp::println!("  {name}: {v}");
                }
            }
        }
    }
    status
}

fn main() -> i32 {
    let a = larp::cli::parse("opsd");
    let quiet = a.has('i') || a.has('m') || a.value('o').is_some();
    if a.help_requested() || quiet && a.free.is_empty() || a.value('o').is_some() && a.free.len() != 1 {
        larp::cli::usage(dil!(
            "pdf [DOSYA] | pdf -i|-m [-s SAYFALAR] [-p PAROLA] DOSYA... | pdf -o ÇIKTI.png [-s SAYFALAR] [-d DPI] DOSYA\n  Belgeyi masaüstünde açar; -i bilgi, -m metin yazar, -o sayfayı PNG'ye çizer.",
            "pdf [FILE] | pdf -i|-m [-s PAGES] [-p PASSWORD] FILE... | pdf -o OUTPUT.png [-s PAGES] [-d DPI] FILE\n  Opens the document on the desktop; -i prints information, -m prints text, -o draws a page to PNG."
        ));
        return if a.help_requested() { 0 } else { 2 };
    }
    if quiet {
        return command(&a);
    }
    gui::client::run(Reader::new(a.free.first().copied()))
}

larp::main!(main);
