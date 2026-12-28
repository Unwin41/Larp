//! Ekran görüntüsü aracı.
//!
//! Tüm ekran, etkin pencere ya da fareyle seçilen bölge; isteğe bağlı
//! gecikme. Çekimi masaüstü yapar ([`Action::Capture`]): bu pencere çekim
//! sırasında simge durumuna küçülür ve sonra geri gelir. Görüntü
//! ~/Resimler/ekran-*.png olarak kaydedilir; burada önizlenir, başka bir
//! yere kaydedilebilir, Resim'de açılabilir ya da silinebilir.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::{Canvas, Font, Rect};
use gui::icons::{self, Icon};
use gui::image::{self, Image};
use gui::theme::*;
use gui::widgets::{Button, DialogEvent, FileDialog, FileMode, Tabs};

fn modes() -> [(&'static str, &'static str); 3] {
    [
    (dil!("Tüm ekran", "Whole screen"), dil!("Bütün masaüstü", "The entire desktop")),
    (dil!("Etkin pencere", "Active window"), dil!("Bu araçtan önce kullandığınız pencere", "The window you used before this tool")),
    (dil!("Bölge seç", "Select area"), dil!("Fareyle bir dikdörtgen çizin (Esc: vazgeç)", "Draw a rectangle with the mouse (Esc: cancel)")),
]
}
const DELAYS: [u8; 4] = [0, 3, 5, 10];

struct Shot {
    mode: usize,
    mode_rects: [Rect; 3],
    hover: Option<usize>,
    delay: Tabs,
    b_take: Button,
    // Son çekim
    path: Option<String>,
    preview: Option<Image>,
    info: String,
    b_save: Button,
    b_open: Button,
    b_copy: Button,
    b_delete: Button,
    b_new: Button,
    dialog: Option<FileDialog>,
    msg: String,
    waiting: bool,
    w: i32,
    h: i32,
    dirty: bool,
}

impl Shot {
    fn new() -> Shot {
        Shot {
            mode: 0,
            mode_rects: [Rect::default(); 3],
            hover: None,
            delay: Tabs::new(&[dil!("Hemen", "Now"), dil!("3 sn", "3 s"), dil!("5 sn", "5 s"), dil!("10 sn", "10 s")]),
            b_take: Button::new(dil!("Ekran görüntüsü al", "Take screenshot")).accent().with_icon(Icon::Screenshot),
            path: None,
            preview: None,
            info: String::new(),
            b_save: Button::new(dil!("Farklı kaydet…", "Save as…")),
            b_open: Button::new(dil!("Resim'de aç", "Open in Image Viewer")).with_icon(Icon::Image),
            b_copy: Button::new(dil!("Yolu kopyala", "Copy path")),
            b_delete: Button::new(dil!("Sil", "Delete")),
            b_new: Button::new(dil!("Yeni çekim", "New capture")).accent(),
            dialog: None,
            msg: String::new(),
            waiting: false,
            w: 0,
            h: 0,
            dirty: true,
        }
    }

    fn take(&mut self, ctx: &mut Ctx) {
        self.waiting = true;
        self.msg.clear();
        ctx.actions.push(Action::Capture { mode: self.mode as u8, delay: DELAYS[self.delay.current] });
        self.dirty = true;
    }

    fn preview_rect(&self) -> Rect {
        Rect::new(24, 24, self.w - 48, self.h - 24 - 104)
    }

    fn load_preview(&mut self) {
        self.preview = None;
        self.info.clear();
        let Some(p) = &self.path else { return };
        match image::load(p) {
            Ok(img) => {
                let size = larp::fs::metadata(p).map(|m| m.size).unwrap_or(0);
                self.info = format!("{} · {} × {} · {}", larp::fs::file_name(p), img.w, img.h, gui::app::human(size));
                let pr = self.preview_rect();
                let (w, h) = img.fit(pr.w - 16, pr.h - 16);
                self.preview = Some(if (w, h) == (img.w, img.h) { img } else { img.scaled(w, h) });
            }
            Err(e) => self.msg = dil!(format!("Önizleme açılamadı: {e}" => "Could not open the preview: {e}")),
        }
    }

    fn reset(&mut self) {
        self.path = None;
        self.preview = None;
        self.msg.clear();
        self.dirty = true;
    }
}

impl App for Shot {
    fn title(&self) -> String {
        String::from(dil!("Ekran Görüntüsü", "Screenshot"))
    }

    fn icon(&self) -> Icon {
        Icon::Screenshot
    }

    fn initial_size(&self) -> (i32, i32) {
        (660, 470)
    }

    fn min_size(&self) -> (i32, i32) {
        (620, 430)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        if self.path.is_some() {
            self.load_preview();
        }
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        let all = Rect::new(0, 0, self.w, self.h);
        c.fill(all, WIN_BG);
        if self.path.is_some() {
            // Önizleme
            let pr = self.preview_rect();
            c.round_rect(pr, 12, INSET);
            if let Some(img) = &self.preview {
                let x = pr.x + (pr.w - img.w) / 2;
                let y = pr.y + (pr.h - img.h) / 2;
                c.round_rect_alpha(Rect::new(x + 2, y + 6, img.w, img.h), 6, 0, 120);
                c.image(img, x, y);
                c.outline(Rect::new(x - 1, y - 1, img.w + 2, img.h + 2), BORDER_ACTIVE);
            }
            let ty = pr.bottom() + 12;
            c.text_fit(24, ty, &self.info, TEXT_DIM, Font::Small, self.w - 48);
            let by = self.h - 50;
            let mut x = 24;
            for b in [&mut self.b_save, &mut self.b_open, &mut self.b_copy, &mut self.b_delete] {
                let w = b.pref_w();
                b.rect = Rect::new(x, by, w, 34);
                b.paint(c);
                x += w + 8;
            }
            let nw = self.b_new.pref_w();
            self.b_new.rect = Rect::new(self.w - 24 - nw, by, nw, 34);
            self.b_new.paint(c);
            if !self.msg.is_empty() {
                c.text_fit(24, ty + 18, &self.msg, GREEN, Font::Small, self.w - 48);
            }
        } else {
            c.text(24, 20, dil!("Ne çekilsin?", "What should be captured?"), WHITE, Font::LargeBold);
            let mut y = 62;
            let icons_ = [Icon::Monitor, Icon::Program, Icon::Screenshot];
            for i in 0..3 {
                let r = Rect::new(24, y, self.w - 48, 62);
                self.mode_rects[i] = r;
                let sel = self.mode == i;
                if sel {
                    c.round_rect(r, 10, ACCENT);
                    c.round_rect(r.inset(2), 8, SURFACE);
                } else {
                    c.round_rect(r, 10, if self.hover == Some(i) { HOVER } else { SURFACE });
                }
                icons::draw(c, icons_[i], r.x + 16, r.y + 15, 32);
                c.text(r.x + 64, r.y + 12, modes()[i].0, if sel { WHITE } else { TEXT }, Font::Bold);
                c.text(r.x + 64, r.y + 34, modes()[i].1, MUTED, Font::Small);
                // Seçim düğmesi
                let (cx, cy) = (r.right() - 26, r.y + 31);
                c.circle(cx, cy, 9, if sel { ACCENT } else { BORDER_ACTIVE });
                c.circle(cx, cy, if sel { 4 } else { 7 }, if sel { INSET } else { SURFACE });
                y += 72;
            }
            y += 6;
            c.text(24, y + 8, dil!("Gecikme", "Delay"), TEXT_DIM, Font::Regular);
            self.delay.rect = Rect::new(110, y, self.w - 134, 34);
            self.delay.paint(c);
            let bw = self.b_take.pref_w();
            self.b_take.rect = Rect::new((self.w - bw) / 2, self.h - 56, bw, 38);
            self.b_take.enabled = !self.waiting;
            self.b_take.paint(c);
            let hint = dil!("Kısayol: PrintScreen (Alt+PrintScreen: etkin pencere)", "Shortcut: PrintScreen (Alt+PrintScreen: active window)");
            if !self.msg.is_empty() {
                c.text_fit(24, self.h - 84, &self.msg, RED, Font::Small, self.w - 48);
            } else {
                let hw = Font::Small.width(hint);
                c.text((self.w - hw) / 2, self.h - 82, hint, MUTED, Font::Small);
            }
        }
        if let Some(d) = &mut self.dialog {
            c.blend(all, 0, 120);
            d.paint(c, all);
        }
        Some(all)
    }

    fn captured(&mut self, path: Option<&str>, _ctx: &mut Ctx) {
        self.waiting = false;
        match path {
            Some(p) => {
                self.path = Some(p.to_string());
                self.msg = String::from(dil!("Kaydedildi.", "Saved."));
                self.load_preview();
            }
            None => self.msg = String::from(dil!("Çekim iptal edildi.", "Capture canceled.")),
        }
        self.dirty = true;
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
                    self.save_as(&p);
                }
                DialogEvent::Cancel => self.dialog = None,
                _ => {}
            }
            self.dirty = true;
            return;
        }
        if ev.ctrl_letter() == Some('w') || (ev.code == key::ESC && self.path.is_none()) {
            ctx.actions.push(Action::Close);
            return;
        }
        if self.path.is_some() {
            match (ev.code, ev.ctrl_letter()) {
                (_, Some('s')) => self.open_save(),
                (_, Some('c')) => self.copy_path(ctx),
                (key::ENTER, _) | (key::ESC, _) => self.reset(),
                (key::DELETE, _) => self.delete(),
                _ => {}
            }
        } else {
            match ev.code {
                key::UP => self.mode = (self.mode + 2) % 3,
                key::DOWN => self.mode = (self.mode + 1) % 3,
                key::LEFT => self.delay.current = self.delay.current.saturating_sub(1),
                key::RIGHT => self.delay.current = (self.delay.current + 1).min(DELAYS.len() - 1),
                key::ENTER => {
                    if !self.waiting {
                        self.take(ctx);
                    }
                }
                _ => match ev.ch {
                    Some(c @ '1'..='3') => self.mode = c as usize - '1' as usize,
                    _ => {}
                },
            }
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if let Some(d) = &mut self.dialog {
            match d.mouse(ev) {
                DialogEvent::Done(p) => {
                    self.dialog = None;
                    self.save_as(&p);
                }
                DialogEvent::Cancel => self.dialog = None,
                DialogEvent::Redraw => {}
                DialogEvent::None => return,
            }
            self.dirty = true;
            return;
        }
        if self.path.is_some() {
            if self.b_save.mouse(ev) {
                self.open_save();
            }
            if self.b_open.mouse(ev)
                && let Some(p) = &self.path
            {
                ctx.actions.push(Action::Launch { program: String::from("resim"), arg: p.clone() });
            }
            if self.b_copy.mouse(ev) {
                self.copy_path(ctx);
            }
            if self.b_delete.mouse(ev) {
                self.delete();
            }
            if self.b_new.mouse(ev) {
                self.reset();
            }
            // Önizlemeyi sürükleyip başka pencereye bırakma
            if ev.kind == MouseKind::Down
                && ev.button & 1 != 0
                && self.preview_rect().contains(ev.x, ev.y)
                && let Some(p) = &self.path
            {
                ctx.actions.push(Action::DragStart {
                    kind: String::from("dosya"),
                    data: p.clone(),
                    label: larp::fs::file_name(p).to_string(),
                });
            }
        } else {
            if ev.kind == MouseKind::Move {
                let h = self.mode_rects.iter().position(|r| r.contains(ev.x, ev.y));
                if h != self.hover {
                    self.hover = h;
                }
            }
            if ev.kind == MouseKind::Down
                && ev.button & 1 != 0
                && let Some(i) = self.mode_rects.iter().position(|r| r.contains(ev.x, ev.y))
            {
                self.mode = i;
            }
            self.delay.mouse(ev);
            if self.b_take.mouse(ev) && !self.waiting {
                self.take(ctx);
            }
        }
        self.dirty = true;
    }
}

impl Shot {
    fn open_save(&mut self) {
        let Some(p) = &self.path else { return };
        let dir = p.rsplit_once('/').map(|(d, _)| d).unwrap_or("/");
        let mut d = FileDialog::new(FileMode::Save, dir, &["png"]);
        d.set_name(larp::fs::file_name(p));
        self.dialog = Some(d);
        self.dirty = true;
    }

    fn save_as(&mut self, dest: &str) {
        let Some(src) = self.path.clone() else { return };
        let dest = if dest.to_ascii_lowercase().ends_with(".png") { dest.to_string() } else { format!("{dest}.png") };
        if dest == src {
            return;
        }
        match larp::fs::read(&src).and_then(|d| larp::fs::write(&dest, &d)) {
            Ok(()) => {
                self.msg = dil!(format!("{} olarak kaydedildi." => "Saved as {}.", dest));
                self.path = Some(dest);
                self.load_preview();
            }
            Err(e) => self.msg = dil!(format!("Kaydedilemedi: {e}" => "Could not save: {e}")),
        }
        self.dirty = true;
    }

    fn copy_path(&mut self, ctx: &mut Ctx) {
        if let Some(p) = &self.path {
            ctx.actions.push(Action::CopyText(p.clone()));
            self.msg = String::from(dil!("Dosya yolu panoya kopyalandı.", "File path copied to the clipboard."));
            self.dirty = true;
        }
    }

    fn delete(&mut self) {
        if let Some(p) = self.path.take() {
            let _ = larp::fs::remove(&p);
            self.preview = None;
            self.msg = dil!(format!("{} silindi." => "{} deleted.", larp::fs::file_name(&p)));
            self.dirty = true;
        }
    }
}

larp::main!(main);

fn main() -> i32 {
    let mut s = Shot::new();
    // `ekrangoruntusu -b`: bölge kipiyle aç
    let args: Vec<&str> = larp::env::args().iter().skip(1).copied().collect();
    if args.contains(&"-b") {
        s.mode = 2;
    } else if args.contains(&"-p") {
        s.mode = 1;
    }
    gui::client::run(s)
}
