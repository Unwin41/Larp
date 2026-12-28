//! Not Defteri: grafik metin düzenleyici.
//!
//! Menü çubuğu, dosya aç/kaydet pencereleri, geri al/yinele, pano, arama
//! çubuğu, satır numaraları ve durum çubuğu. Kaydedilmemiş değişiklik
//! varken kapatılırsa sorar.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::{Canvas, Font, Rect};
use gui::icons::Icon;
use gui::theme::*;
use gui::widgets::{
    Button, DialogEvent, FileDialog, FileMode, InputEvent, MenuBar, MenuEvent, MenuItem, MessageBox, TextArea, TextInput,
};

const M_NEW: u32 = 1;
const M_OPEN: u32 = 2;
const M_SAVE: u32 = 3;
const M_SAVE_AS: u32 = 4;
const M_CLOSE: u32 = 5;
const M_UNDO: u32 = 10;
const M_REDO: u32 = 11;
const M_CUT: u32 = 12;
const M_COPY: u32 = 13;
const M_PASTE: u32 = 14;
const M_ALL: u32 = 15;
const M_FIND: u32 = 16;
const M_FIND_NEXT: u32 = 17;
const M_LINES: u32 = 20;
const M_MONO: u32 = 21;

const STATUS_H: i32 = 26;
const FIND_H: i32 = 44;

/// Kapatma/yenileme sorusu yanıtlanınca ne yapılacak
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Close,
    New,
    Open,
}

enum Modal {
    None,
    File(FileDialog, Option<After>),
    Ask(MessageBox, After),
    Info(MessageBox),
}

struct Notepad {
    path: Option<String>,
    area: TextArea,
    menu: MenuBar,
    find: TextInput,
    find_next: Button,
    find_close: Button,
    finding: bool,
    status: String,
    modal: Modal,
    w: i32,
    h: i32,
    dirty: bool,
}

impl Notepad {
    fn new(path: Option<&str>) -> Notepad {
        let menu = MenuBar::new(vec![
            (
                dil!("Dosya", "File"),
                vec![
                    MenuItem::new(M_NEW, dil!("Yeni", "New")).key("Ctrl+N"),
                    MenuItem::new(M_OPEN, dil!("Aç…", "Open…")).key("Ctrl+O"),
                    MenuItem::new(M_SAVE, dil!("Kaydet", "Save")).key("Ctrl+S"),
                    MenuItem::new(M_SAVE_AS, dil!("Farklı kaydet…", "Save as…")).key("Ctrl+Shift+S"),
                    MenuItem::separator(),
                    MenuItem::new(M_CLOSE, dil!("Kapat", "Close")).key("Ctrl+W"),
                ],
            ),
            (
                dil!("Düzen", "Edit"),
                vec![
                    MenuItem::new(M_UNDO, dil!("Geri al", "Undo")).key("Ctrl+Z"),
                    MenuItem::new(M_REDO, dil!("Yinele", "Redo")).key("Ctrl+Y"),
                    MenuItem::separator(),
                    MenuItem::new(M_CUT, dil!("Kes", "Cut")).key("Ctrl+X"),
                    MenuItem::new(M_COPY, dil!("Kopyala", "Copy")).key("Ctrl+C"),
                    MenuItem::new(M_PASTE, dil!("Yapıştır", "Paste")).key("Ctrl+V"),
                    MenuItem::new(M_ALL, dil!("Tümünü seç", "Select all")).key("Ctrl+A"),
                    MenuItem::separator(),
                    MenuItem::new(M_FIND, dil!("Bul…", "Find…")).key("Ctrl+F"),
                    MenuItem::new(M_FIND_NEXT, dil!("Sonrakini bul", "Find next")).key("F3"),
                ],
            ),
            (
                dil!("Görünüm", "Appearance"),
                vec![MenuItem::new(M_LINES, dil!("Satır numaraları", "Line numbers")).check(true), MenuItem::new(M_MONO, dil!("Eşaralıklı yazı", "Monospace font")).check(true)],
            ),
        ]);
        let mut n = Notepad {
            path: None,
            area: TextArea::new(),
            menu,
            find: TextInput::new(dil!("Aranacak metin", "Text to find")),
            find_next: Button::new(dil!("Sonraki", "Next")),
            find_close: Button::new(dil!("Kapat", "Close")),
            finding: false,
            status: String::new(),
            modal: Modal::None,
            w: 0,
            h: 0,
            dirty: true,
        };
        if let Some(p) = path {
            n.load(p);
        }
        n
    }

    fn name(&self) -> &str {
        self.path.as_deref().map(larp::fs::file_name).unwrap_or(dil!("Adsız", "Untitled"))
    }

    fn load(&mut self, p: &str) {
        match larp::fs::read(p) {
            Ok(data) => match core::str::from_utf8(&data) {
                Ok(s) => {
                    self.area.set_text(s);
                    self.path = Some(p.to_string());
                    self.status = dil!(format!("{} satır okundu" => "{} lines read", self.area.lines.len()));
                }
                Err(_) => {
                    self.modal = Modal::Info(MessageBox::new(
                        dil!("Açılamadı", "Could not open"),
                        &dil!(format!("{} metin dosyası değil (UTF-8 olarak okunamadı)." => "{} is not a text file (it is not valid UTF-8).", larp::fs::file_name(p))),
                        &[dil!("Tamam", "OK")],
                    ));
                }
            },
            Err(e) if larp::fs::exists(p) => {
                self.modal = Modal::Info(MessageBox::new(dil!("Açılamadı", "Could not open"), &format!("{p}: {e}"), &[dil!("Tamam", "OK")]));
            }
            Err(_) => {
                // Yeni dosya: kaydedilince oluşturulur
                self.area.set_text("");
                self.path = Some(p.to_string());
                self.status = dil!("Yeni dosya", "New file").to_string();
            }
        }
        self.dirty = true;
    }

    /// Kaydeder; başarılıysa `true`
    fn save(&mut self) -> bool {
        let Some(p) = self.path.clone() else {
            self.save_as(None);
            return false;
        };
        let mut text = self.area.text();
        if !text.ends_with('\n') && !text.is_empty() {
            text.push('\n');
        }
        match larp::fs::write(&p, text.as_bytes()) {
            Ok(()) => {
                self.area.modified = false;
                self.status = dil!(format!("Kaydedildi: {p}" => "Saved: {p}"));
                true
            }
            Err(e) => {
                self.modal = Modal::Info(MessageBox::new(dil!("Kaydedilemedi", "Could not save"), &format!("{p}: {e}"), &[dil!("Tamam", "OK")]));
                false
            }
        }
    }

    fn start_dir(&self) -> String {
        match &self.path {
            Some(p) => match p.rfind('/') {
                Some(0) => "/".into(),
                Some(i) => p[..i].into(),
                None => "/home/larp".into(),
            },
            None => "/home/larp".into(),
        }
    }

    fn save_as(&mut self, after: Option<After>) {
        let mut d = FileDialog::new(FileMode::Save, &self.start_dir(), &[]);
        d.set_name(if self.path.is_some() { self.name() } else { dil!("adsız.txt", "untitled.txt") });
        self.modal = Modal::File(d, after);
    }

    /// Değişiklik varsa sorar, yoksa hemen yapar
    fn guard(&mut self, after: After, ctx: &mut Ctx) {
        if self.area.modified {
            self.modal = Modal::Ask(
                MessageBox::new(
                    dil!("Kaydedilmemiş değişiklikler", "Unsaved changes"),
                    &dil!(format!("\"{}\" dosyasındaki değişiklikler kaydedilsin mi?" => "Save the changes to \"{}\"?", self.name())),
                    &[dil!("Kaydet", "Save"), dil!("Kaydetme", "Don't save"), dil!("İptal", "Cancel")],
                ),
                after,
            );
        } else {
            self.finish(after, ctx);
        }
    }

    fn finish(&mut self, after: After, ctx: &mut Ctx) {
        match after {
            After::Close => ctx.actions.push(Action::Close),
            After::New => {
                self.area.set_text("");
                self.path = None;
                self.status = dil!("Yeni belge", "New document").into();
            }
            After::Open => {
                let filter: &[&str] = &[];
                self.modal = Modal::File(FileDialog::new(FileMode::Open, &self.start_dir(), filter), None);
            }
        }
        self.dirty = true;
    }

    fn command(&mut self, id: u32, ctx: &mut Ctx) {
        match id {
            M_NEW => self.guard(After::New, ctx),
            M_OPEN => self.guard(After::Open, ctx),
            M_SAVE => {
                self.save();
            }
            M_SAVE_AS => self.save_as(None),
            M_CLOSE => self.guard(After::Close, ctx),
            M_UNDO => {
                self.area.undo();
                self.area.reveal();
            }
            M_REDO => {
                self.area.redo();
                self.area.reveal();
            }
            M_CUT => {
                if let Some(t) = self.area.cut() {
                    ctx.actions.push(Action::CopyText(t));
                }
            }
            M_COPY => {
                if let Some(t) = self.area.selected_text() {
                    ctx.actions.push(Action::CopyText(t));
                }
            }
            M_PASTE => ctx.actions.push(Action::RequestPaste),
            M_ALL => self.area.select_all(),
            M_FIND => {
                self.finding = true;
                self.find.focused = true;
                self.area.focused = false;
                if let Some(t) = self.area.selected_text()
                    && !t.contains('\n')
                {
                    self.find.set_text(&t);
                }
                self.find.select_all();
                self.layout();
            }
            M_FIND_NEXT => self.do_find(),
            M_LINES => {
                self.area.line_numbers = !self.area.line_numbers;
                let on = self.area.line_numbers;
                if let Some(i) = self.menu.item_mut(M_LINES) {
                    i.checked = Some(on);
                }
            }
            M_MONO => {
                self.area.font = if self.area.font == Font::Mono { Font::Regular } else { Font::Mono };
                let on = self.area.font == Font::Mono;
                if let Some(i) = self.menu.item_mut(M_MONO) {
                    i.checked = Some(on);
                }
                self.area.reveal();
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn do_find(&mut self) {
        let q = self.find.text.clone();
        if q.is_empty() {
            self.command_find_open();
            return;
        }
        self.status = if self.area.find_next(&q) { String::new() } else { dil!(format!("\"{q}\" bulunamadı" => "\"{q}\" not found")) };
        self.dirty = true;
    }

    fn command_find_open(&mut self) {
        self.finding = true;
        self.find.focused = true;
        self.area.focused = false;
        self.layout();
    }

    fn layout(&mut self) {
        let (w, h) = (self.w, self.h);
        self.menu.rect = Rect::new(0, 0, w, MenuBar::H);
        let fh = if self.finding { FIND_H } else { 0 };
        self.area.rect = Rect::new(0, MenuBar::H, w, h - MenuBar::H - STATUS_H - fh);
        let fy = h - STATUS_H - FIND_H;
        self.find.rect = Rect::new(10, fy + 6, (w - 220).max(80), 32);
        self.find_next.rect = Rect::new(self.find.rect.right() + 8, fy + 6, 92, 32);
        self.find_close.rect = Rect::new(self.find_next.rect.right() + 8, fy + 6, 92, 32);
        self.area.reveal();
    }

    fn client(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }
}

impl App for Notepad {
    fn title(&self) -> String {
        dil!(format!("{}{} — Not Defteri" => "{}{} — Notepad", if self.area.modified { "• " } else { "" }, self.name()))
    }

    fn icon(&self) -> Icon {
        Icon::Notepad
    }

    fn initial_size(&self) -> (i32, i32) {
        (720, 520)
    }

    fn min_size(&self) -> (i32, i32) {
        (380, 240)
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
        c.fill(c.bounds(), WIN_BG);
        self.area.focused = focused && !self.find.focused && matches!(self.modal, Modal::None) && !self.menu.is_open();
        self.area.paint(c);
        if self.finding {
            let fy = self.h - STATUS_H - FIND_H;
            c.fill(Rect::new(0, fy, self.w, FIND_H), SURFACE);
            c.hline(0, fy, self.w, BORDER);
            self.find.paint(c);
            self.find_next.paint(c);
            self.find_close.paint(c);
        }
        // Durum çubuğu
        let sy = self.h - STATUS_H;
        c.fill(Rect::new(0, sy, self.w, STATUS_H), INSET);
        c.hline(0, sy, self.w, BORDER);
        let cur = self.area.cursor;
        let col = self.area.lines[cur.line][..cur.col].chars().count() + 1;
        let right = dil!(format!("Satır {}, Sütun {}   ·   {} satır   ·   UTF-8" => "Line {}, Column {}   ·   {} lines   ·   UTF-8", cur.line + 1, col, self.area.lines.len()));
        let rw = Font::Small.width(&right);
        let th = Font::Small.height();
        c.text(self.w - rw - 12, sy + (STATUS_H - th) / 2, &right, MUTED, Font::Small);
        let left = if !self.status.is_empty() {
            self.status.clone()
        } else if self.area.modified {
            dil!("Değiştirildi", "Modified").into()
        } else {
            String::new()
        };
        c.text_fit(10, sy + (STATUS_H - th) / 2, &left, TEXT_DIM, Font::Small, self.w - rw - 40);
        self.menu.paint_bar(c);
        self.menu.paint_menu(c);
        let area = self.client();
        match &mut self.modal {
            Modal::None => {}
            Modal::File(d, _) => d.paint(c, area),
            Modal::Ask(m, _) | Modal::Info(m) => m.paint(c, area),
        }
        Some(c.bounds())
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        self.dirty = true;
        // Kalıcı pencereler
        match core::mem::replace(&mut self.modal, Modal::None) {
            Modal::None => {}
            Modal::File(mut d, after) => {
                match d.key(ev, ctx) {
                    DialogEvent::Done(p) => self.file_chosen(&d, p, after, ctx),
                    DialogEvent::Cancel => {}
                    _ => self.modal = Modal::File(d, after),
                }
                return;
            }
            Modal::Ask(mut m, after) => {
                match m.key(ev) {
                    Some(i) => self.answer(i, after, ctx),
                    None => self.modal = Modal::Ask(m, after),
                }
                return;
            }
            Modal::Info(mut m) => {
                if m.key(ev).is_none() {
                    self.modal = Modal::Info(m);
                }
                return;
            }
        }
        let area = self.client();
        if self.menu.is_open() {
            if let MenuEvent::Chosen(id) = self.menu.key(ev, area) {
                self.command(id, ctx);
            }
            return;
        }
        if let Some(l) = ev.ctrl_letter() {
            let id = match l {
                'n' => Some(M_NEW),
                'o' => Some(M_OPEN),
                's' if ev.shift() => Some(M_SAVE_AS),
                's' => Some(M_SAVE),
                'w' => Some(M_CLOSE),
                'f' => Some(M_FIND),
                _ => None,
            };
            if let Some(id) = id {
                self.command(id, ctx);
                return;
            }
        }
        if ev.code == key::F3 {
            self.do_find();
            return;
        }
        if self.finding && self.find.focused {
            match self.find.key(ev, ctx) {
                InputEvent::Submit => self.do_find(),
                InputEvent::Cancel => {
                    self.finding = false;
                    self.find.focused = false;
                    self.layout();
                }
                _ => {}
            }
            return;
        }
        if ev.code == key::ESC && self.finding {
            self.finding = false;
            self.layout();
            return;
        }
        let was = self.area.modified;
        self.area.focused = true;
        if self.area.key(ev, ctx) {
            self.status.clear();
        }
        if was != self.area.modified {
            self.dirty = true;
        }
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        let area = self.client();
        match core::mem::replace(&mut self.modal, Modal::None) {
            Modal::None => {}
            Modal::File(mut d, after) => {
                match d.mouse(ev) {
                    DialogEvent::Done(p) => self.file_chosen(&d, p, after, ctx),
                    DialogEvent::Cancel => {}
                    DialogEvent::Redraw => {
                        self.modal = Modal::File(d, after);
                    }
                    DialogEvent::None => {
                        self.modal = Modal::File(d, after);
                        return;
                    }
                }
                self.dirty = true;
                return;
            }
            Modal::Ask(mut m, after) => {
                match m.mouse(ev) {
                    Some(i) => self.answer(i, after, ctx),
                    None => self.modal = Modal::Ask(m, after),
                }
                self.dirty = true;
                return;
            }
            Modal::Info(mut m) => {
                if m.mouse(ev).is_none() {
                    self.modal = Modal::Info(m);
                }
                self.dirty = true;
                return;
            }
        }
        match self.menu.mouse(ev, area) {
            MenuEvent::Chosen(id) => {
                self.command(id, ctx);
                return;
            }
            MenuEvent::Redraw | MenuEvent::Closed => {
                self.dirty = true;
                return;
            }
            MenuEvent::None => {}
        }
        if self.menu.is_open() {
            return;
        }
        if self.finding {
            if self.find_next.mouse(ev) {
                self.do_find();
            }
            if self.find_close.mouse(ev) {
                self.finding = false;
                self.find.focused = false;
                self.layout();
            }
            if self.find.mouse(ev) != InputEvent::None {
                self.dirty = true;
            }
            if ev.kind != MouseKind::Move {
                self.dirty = true;
            }
        }
        if self.area.mouse(ev) {
            if ev.kind == MouseKind::Down {
                self.find.focused = false;
            }
            self.dirty = true;
        }
    }

    fn paste(&mut self, text: &str, ctx: &mut Ctx) {
        let _ = ctx;
        match &mut self.modal {
            Modal::File(d, _) => d.paste(text),
            Modal::None => {
                if self.finding && self.find.focused {
                    self.find.paste(text);
                } else {
                    self.area.paste(text);
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn dropped(&mut self, _x: i32, _y: i32, kind: &str, data: &str, ctx: &mut Ctx) {
        if kind != "dosya" {
            return;
        }
        for (i, p) in data.lines().filter(|p| !larp::fs::is_dir(p)).enumerate() {
            // Değişmemiş belgenin yerine ilk dosya açılır, diğerleri yeni pencerede
            if i == 0 && !self.area.modified && matches!(self.modal, Modal::None) {
                self.load(p);
            } else {
                ctx.actions.push(Action::Launch { program: "notdefteri".to_string(), arg: p.to_string() });
            }
        }
        self.dirty = true;
    }

    fn close_requested(&mut self, ctx: &mut Ctx) {
        self.guard(After::Close, ctx);
    }
}

impl Notepad {
    fn file_chosen(&mut self, d: &FileDialog, p: String, after: Option<After>, ctx: &mut Ctx) {
        if d.mode == FileMode::Open {
            self.load(&p);
        } else {
            self.path = Some(p);
            if self.save()
                && let Some(a) = after
            {
                self.finish(a, ctx);
            }
        }
        self.dirty = true;
    }

    fn answer(&mut self, i: usize, after: After, ctx: &mut Ctx) {
        match i {
            0 => {
                if self.path.is_none() {
                    self.save_as(Some(after));
                } else if self.save() {
                    self.finish(after, ctx);
                }
            }
            1 => self.finish(after, ctx),
            _ => {}
        }
        self.dirty = true;
    }
}

larp::main!(main);

fn main() -> i32 {
    let path = larp::env::args().get(1).copied();
    gui::client::run(Notepad::new(path))
}
