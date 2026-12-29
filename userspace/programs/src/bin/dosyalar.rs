//! Dosyalar: kenar çubuklu dosya yöneticisi.
//!
//! Liste ve ızgara görünümü (resimlerde küçük önizleme), çoklu seçim,
//! kopyala/kes/yapıştır, yeniden adlandırma, silme, yeni klasör, özellikler,
//! arama süzgeci, sürükle-bırak (masaüstüne, başka uygulamalara, klasörlere)
//! ve dosyaları uygun uygulamayla açma.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, button, human, key, program_for};
use gui::gfx::{Canvas, Font, Rect};
use gui::icons::{self, Icon};
use gui::image::Image;
use gui::theme::*;
use gui::widgets::{InputEvent, Menu, MenuEvent, MenuItem, MessageBox, TextInput, file_icon};

const TOOLBAR_H: i32 = 48;
const STATUS_H: i32 = 26;
const SIDEBAR_W: i32 = 180;
const HEADER_H: i32 = 26;
const ROW_H: i32 = 28;
const CELL_W: i32 = 108;
const CELL_H: i32 = 100;
const THUMB_W: i32 = 72;
const THUMB_H: i32 = 54;

// Tarama kodları (küme 1)
const K_A: u16 = 0x1E;
const K_C: u16 = 0x2E;
const K_X: u16 = 0x2D;
const K_V: u16 = 0x2F;
const K_H: u16 = 0x23;
const K_L: u16 = 0x26;
const K_F: u16 = 0x21;
const K_N: u16 = 0x31;
const K_F2: u16 = 0x3C;

// Menü komutları
const M_OPEN: u32 = 1;
const M_NOTEPAD: u32 = 2;
const M_TERMINAL: u32 = 3;
const M_CUT: u32 = 4;
const M_COPY: u32 = 5;
const M_PASTE: u32 = 6;
const M_RENAME: u32 = 7;
const M_DELETE: u32 = 8;
const M_COPY_PATH: u32 = 9;
const M_PROPS: u32 = 10;
const M_NEW_DIR: u32 = 11;
const M_NEW_FILE: u32 = 12;
const M_HIDDEN: u32 = 13;
const M_REFRESH: u32 = 14;
const M_VIEW: u32 = 15;
const M_SELECT_ALL: u32 = 16;

#[derive(Clone)]
struct Entry {
    name: String,
    dir: bool,
    link: bool,
    size: u64,
    mtime: u64,
    mode: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    List,
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Size,
    Date,
}

struct Place {
    label: String,
    path: String,
    icon: Icon,
    /// Bölüm başlığı (tıklanamaz)
    header: bool,
}

/// İleti kutusu kapanınca yapılacak iş
enum Pending {
    Delete(Vec<String>),
    OpenUnknown(String),
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    List,
    Search,
    Path,
    Rename,
}

pub struct Files {
    path: String,
    entries: Vec<Entry>,
    /// Görünen girdiler (`entries` indeksleri; süzgeç ve gizli dosyalar sonrası)
    view_idx: Vec<usize>,
    selected: Vec<bool>,
    cursor: Option<usize>,
    anchor: Option<usize>,
    scroll: i32,
    back: Vec<String>,
    forward: Vec<String>,
    view: View,
    sort: SortBy,
    ascending: bool,
    show_hidden: bool,
    places: Vec<Place>,
    w: i32,
    h: i32,
    dirty: bool,
    hover: Option<usize>,
    hover_place: Option<usize>,
    pressed_btn: Option<usize>,
    error: Option<String>,
    status_msg: Option<(String, u8)>,
    search: TextInput,
    path_input: TextInput,
    rename: TextInput,
    renaming: Option<usize>,
    focus: Focus,
    menu: Menu,
    modal: Option<(MessageBox, Pending)>,
    /// Dosya panosu: (yollar, kes mi)
    clip: Option<(Vec<String>, bool)>,
    crumbs: Vec<(Rect, String)>,
    /// Sol düğme basılı: (x, y, öğe)
    press: Option<(i32, i32, Option<usize>)>,
    dragging: bool,
    band: Option<(i32, i32, i32, i32)>,
    drop_target: Option<usize>,
    /// Sürüklerken altında olunan kenar çubuğu yeri
    drop_place: Option<usize>,
    thumbs: BTreeMap<String, Option<Image>>,
    /// Çizimde önizlemesi henüz yüklenmemiş bir resim görüldü
    thumb_pending: bool,
    signature: u64,
    ticks: u32,
    typeahead: String,
    typeahead_tick: u32,
    home: String,
    /// Fare olayları değiştirici taşımadığı için tuşlardan izlenir
    ctrl_held: bool,
    shift_held: bool,
}

impl Files {
    pub fn new(path: &str) -> Files {
        let home = larp::env::var("HOME").filter(|h| !h.is_empty()).unwrap_or_else(|| String::from("/home/larp"));
        let mut search = TextInput::new(dil!("Ara…", "Search…"));
        search.font = Font::Regular;
        let mut f = Files {
            path: String::new(),
            entries: Vec::new(),
            view_idx: Vec::new(),
            selected: Vec::new(),
            cursor: None,
            anchor: None,
            scroll: 0,
            back: Vec::new(),
            forward: Vec::new(),
            view: View::Grid,
            sort: SortBy::Name,
            ascending: true,
            show_hidden: false,
            places: Vec::new(),
            w: 0,
            h: 0,
            dirty: true,
            hover: None,
            hover_place: None,
            pressed_btn: None,
            error: None,
            status_msg: None,
            search,
            path_input: TextInput::new(dil!("Yol yazın ve Enter'a basın", "Type a path and press Enter")),
            rename: TextInput::new(""),
            renaming: None,
            focus: Focus::List,
            menu: Menu::new(Vec::new()),
            modal: None,
            clip: None,
            crumbs: Vec::new(),
            press: None,
            dragging: false,
            band: None,
            drop_target: None,
            drop_place: None,
            thumbs: BTreeMap::new(),
            thumb_pending: false,
            signature: 0,
            ticks: 0,
            typeahead: String::new(),
            typeahead_tick: 0,
            home,
            ctrl_held: false,
            shift_held: false,
        };
        f.build_places();
        f.load(path);
        f
    }

    // ───────────────────────── Veri ─────────────────────────

    fn build_places(&mut self) {
        let mut p = Vec::new();
        let mut add = |label: &str, path: String, icon: Icon, header: bool| {
            p.push(Place { label: String::from(label), path, icon, header });
        };
        add(dil!("Yerler", "Places"), String::new(), Icon::Folder, true);
        add(dil!("Ev", "Home"), self.home.clone(), Icon::Folder, false);
        for (label, sub, icon) in [(dil!("Müzik", "Music"), "Müzik", Icon::Music), (dil!("Resimler", "Pictures"), "Resimler", Icon::Image), (dil!("Belgeler", "Documents"), dil!("Belgeler", "Documents"), Icon::TextFile)] {
            let full = larp::fs::join(&self.home, sub);
            if larp::fs::is_dir(&full) {
                add(label, full, icon, false);
            }
        }
        add(dil!("Sistem", "System"), String::new(), Icon::Folder, true);
        add(dil!("Kök klasör", "Root folder"), String::from("/"), Icon::Monitor, false);
        add(dil!("Programlar", "Programs"), String::from("/bin"), Icon::Program, false);
        add(dil!("Duvar kâğıtları", "Wallpapers"), String::from("/usr/share/duvar"), Icon::Image, false);
        add(dil!("Geçici", "Temporary"), String::from("/tmp"), Icon::Folder, false);
        // Bağlı diskler (/proc/mounts: kaynak yol dosya-sistemi toplam boş)
        let mut disks = Vec::new();
        if let Ok(text) = larp::fs::read_to_string("/proc/mounts") {
            for line in text.lines() {
                let f: Vec<&str> = line.split(' ').collect();
                if f.len() < 3 {
                    continue;
                }
                let (src, path, fs) = (f[0], f[1], f[2]);
                if path == "/" || ["devfs", "procfs", "ramfs", "tarfs", "tmpfs"].contains(&fs) || !src.starts_with("/dev") {
                    continue;
                }
                disks.push((alloc::format!("{} ({fs})", larp::fs::file_name(path)), String::from(path)));
            }
        }
        if !disks.is_empty() {
            add(dil!("Diskler", "Disks"), String::new(), Icon::Folder, true);
            for (l, path) in disks {
                add(&l, path, Icon::Monitor, false);
            }
        }
        self.places = p;
    }

    fn full(&self, name: &str) -> String {
        larp::fs::join(&self.path, name)
    }

    fn read_entries(path: &str) -> Result<Vec<Entry>, String> {
        let list = larp::fs::read_dir(path).map_err(|e| alloc::format!("{path}: {}", e.describe()))?;
        Ok(list
            .into_iter()
            .filter(|e| e.name != "." && e.name != "..")
            .map(|e| {
                let full = larp::fs::join(path, &e.name);
                let link = larp::fs::is_symlink(&full);
                let st = larp::fs::metadata(&full).ok();
                let dir = e.is_dir() || st.as_ref().map(|s| s.kind == 2).unwrap_or(false);
                Entry {
                    name: e.name.clone(),
                    dir,
                    link,
                    size: if dir { 0 } else { st.as_ref().map(|s| s.size).unwrap_or(0) },
                    mtime: st.as_ref().map(|s| s.mtime).unwrap_or(0),
                    mode: st.as_ref().map(|s| s.mode).unwrap_or(0),
                }
            })
            .collect())
    }

    fn sign(entries: &[Entry]) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for e in entries {
            for b in e.name.bytes() {
                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            }
            h = (h ^ e.size ^ e.mtime.rotate_left(17)).wrapping_mul(0x100000001b3);
        }
        h ^ entries.len() as u64
    }

    fn load(&mut self, path: &str) {
        let path = if path.is_empty() { "/" } else { path };
        let path = larp::fs::canonicalize(path).unwrap_or_else(|_| String::from(path));
        match Self::read_entries(&path) {
            Ok(entries) => {
                let changed_dir = path != self.path;
                self.signature = Self::sign(&entries);
                self.entries = entries;
                self.path = path;
                self.error = None;
                if changed_dir {
                    self.search.set_text("");
                    self.thumbs.clear();
                    self.scroll = 0;
                    self.renaming = None;
                    if self.focus == Focus::Rename {
                        self.focus = Focus::List;
                    }
                }
                self.rebuild(&[]);
                if changed_dir {
                    self.cursor = if self.view_idx.is_empty() { None } else { Some(0) };
                    self.anchor = self.cursor;
                }
            }
            Err(e) => self.error = Some(e),
        }
        self.dirty = true;
    }

    /// Sıralar, süzer; `keep` adlarını seçili tutar.
    fn rebuild(&mut self, keep: &[String]) {
        let (sort, asc) = (self.sort, self.ascending);
        self.entries.sort_by(|a, b| {
            let o = match sort {
                SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortBy::Size => a.size.cmp(&b.size).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
                SortBy::Date => a.mtime.cmp(&b.mtime).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            };
            b.dir.cmp(&a.dir).then(if asc { o } else { o.reverse() })
        });
        let q = self.search.text.to_lowercase();
        self.view_idx = (0..self.entries.len())
            .filter(|&i| {
                let n = &self.entries[i].name;
                (self.show_hidden || !n.starts_with('.')) && (q.is_empty() || n.to_lowercase().contains(&q))
            })
            .collect();
        self.selected = self.view_idx.iter().map(|&i| keep.contains(&self.entries[i].name)).collect();
        let n = self.view_idx.len();
        if let Some(first) = self.selected.iter().position(|&s| s) {
            self.cursor = Some(first);
        } else if self.cursor.is_some_and(|c| c >= n) {
            self.cursor = n.checked_sub(1);
        }
        if n == 0 {
            self.cursor = None;
        }
        self.dirty = true;
    }

    fn entry(&self, vi: usize) -> &Entry {
        &self.entries[self.view_idx[vi]]
    }

    fn selected_names(&self) -> Vec<String> {
        let mut v: Vec<String> =
            (0..self.view_idx.len()).filter(|&i| self.selected[i]).map(|i| self.entry(i).name.clone()).collect();
        if v.is_empty()
            && let Some(c) = self.cursor
        {
            v.push(self.entry(c).name.clone());
        }
        v
    }

    fn selected_paths(&self) -> Vec<String> {
        self.selected_names().iter().map(|n| self.full(n)).collect()
    }

    fn sel_count(&self) -> usize {
        self.selected.iter().filter(|&&s| s).count()
    }

    fn refresh(&mut self) {
        let keep: Vec<String> =
            (0..self.view_idx.len()).filter(|&i| self.selected[i]).map(|i| self.entry(i).name.clone()).collect();
        let cur = self.cursor.map(|c| self.entry(c).name.clone());
        let p = self.path.clone();
        if let Ok(entries) = Self::read_entries(&p) {
            self.signature = Self::sign(&entries);
            self.entries = entries;
            self.rebuild(&keep);
            if let Some(n) = cur
                && let Some(i) = self.find(&n)
            {
                self.cursor = Some(i);
            }
        } else {
            // Klasör silindiyse üst klasöre çık
            let parent = self.parent();
            self.load(&parent);
        }
        self.dirty = true;
    }

    fn find(&self, name: &str) -> Option<usize> {
        (0..self.view_idx.len()).find(|&i| self.entry(i).name == name)
    }

    fn select_only(&mut self, name: &str) {
        if let Some(i) = self.find(name) {
            for s in self.selected.iter_mut() {
                *s = false;
            }
            self.selected[i] = true;
            self.cursor = Some(i);
            self.anchor = Some(i);
            self.ensure_visible();
        }
    }

    fn navigate(&mut self, path: &str) {
        let old = self.path.clone();
        self.load(path);
        if self.error.is_none() && old != self.path && !old.is_empty() {
            self.back.push(old);
            self.forward.clear();
        }
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            let cur = self.path.clone();
            self.load(&p);
            self.forward.push(cur);
        }
    }

    fn go_forward(&mut self) {
        if let Some(p) = self.forward.pop() {
            let cur = self.path.clone();
            self.load(&p);
            self.back.push(cur);
        }
    }

    fn parent(&self) -> String {
        let p = self.path.trim_end_matches('/');
        match p.rfind('/') {
            Some(0) | None => String::from("/"),
            Some(i) => String::from(&p[..i]),
        }
    }

    fn go_up(&mut self) {
        let child = String::from(larp::fs::file_name(&self.path));
        let p = self.parent();
        self.navigate(&p);
        if !child.is_empty() {
            self.select_only(&child);
        }
    }

    fn flash(&mut self, msg: String) {
        self.status_msg = Some((msg, 4));
        self.dirty = true;
    }

    // ───────────────────────── Açma ─────────────────────────

    fn open(&mut self, vi: usize, ctx: &mut Ctx) {
        let e = self.entry(vi).clone();
        let full = self.full(&e.name);
        if e.dir {
            self.navigate(&full);
            return;
        }
        open_path(&full, e.mode, ctx, |p| {
            self.modal = Some((
                MessageBox::new(
                    dil!("Nasıl açılsın?", "How should this be opened?"),
                    &dil!(alloc::format!("\"{}\" türünü tanıyan bir uygulama yok." => "No application recognizes the type of \"{}\".", e.name)),
                    &[dil!("Not Defteri ile aç", "Open with Notepad"), dil!("İptal", "Cancel")],
                ),
                Pending::OpenUnknown(p),
            ));
        });
        self.dirty = true;
    }

    fn open_selection(&mut self, ctx: &mut Ctx) {
        let sel: Vec<usize> = (0..self.view_idx.len()).filter(|&i| self.selected[i]).collect();
        if sel.len() <= 1 {
            if let Some(c) = sel.first().copied().or(self.cursor) {
                self.open(c, ctx);
            }
            return;
        }
        // Birden çok dosya: her birini kendi uygulamasıyla aç (klasörler hariç)
        for i in sel {
            let e = self.entry(i).clone();
            if !e.dir {
                let full = self.full(&e.name);
                open_path(&full, e.mode, ctx, |_| {});
            }
        }
    }

    // ───────────────────────── Dosya işlemleri ─────────────────────────

    fn copy_selection(&mut self, cut: bool, ctx: &mut Ctx) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        ctx.actions.push(Action::CopyText(paths.join("\n")));
        let n = paths.len();
        self.clip = Some((paths, cut));
        self.flash(dil!(alloc::format!("{n} öğe {}" => "{n} items {}", if cut { dil!("kesildi", "interrupted") } else { dil!("kopyalandı", "copied") })));
    }

    fn paste_into(&mut self, dir: &str, paths: &[String], cut: bool) {
        let mut ok = 0;
        let mut last = String::new();
        let mut err: Option<String> = None;
        for src in paths {
            let name = larp::fs::file_name(src);
            if name.is_empty() {
                continue;
            }
            if larp::fs::is_real_dir(src) && (dir == src || dir.starts_with(&alloc::format!("{}/", src.trim_end_matches('/')))) {
                err = Some(dil!(alloc::format!("{name}: klasör kendi içine taşınamaz" => "{name}: a folder cannot be moved into itself")));
                continue;
            }
            let same_dir = parent_of(src) == dir;
            if cut && same_dir {
                continue;
            }
            let dst = unique_name(dir, name);
            let r = if cut { move_path(src, &dst) } else { copy_tree(src, &dst) };
            match r {
                Ok(()) => {
                    ok += 1;
                    last = String::from(larp::fs::file_name(&dst));
                }
                Err(e) => err = Some(alloc::format!("{name}: {e}")),
            }
        }
        if dir == self.path {
            self.refresh();
            if ok == 1 {
                self.select_only(&last);
            }
        } else {
            self.refresh();
        }
        match err {
            Some(e) => self.flash(e),
            None if ok > 0 => self.flash(dil!(alloc::format!("{ok} öğe {}" => "{ok} items {}", if cut { dil!("taşındı", "moved") } else { dil!("kopyalandı", "copied") }))),
            None => {}
        }
    }

    fn paste(&mut self) {
        let Some((paths, cut)) = self.clip.clone() else { return };
        let dir = self.path.clone();
        self.paste_into(&dir, &paths, cut);
        if cut {
            self.clip = None;
        }
    }

    fn ask_delete(&mut self) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let text = if paths.len() == 1 {
            let n = larp::fs::file_name(&paths[0]);
            if larp::fs::is_real_dir(&paths[0]) {
                dil!(alloc::format!("\"{n}\" klasörü ve içindeki her şey kalıcı olarak silinecek." => "The folder \"{n}\" and everything in it will be permanently deleted."))
            } else {
                dil!(alloc::format!("\"{n}\" kalıcı olarak silinecek." => "\"{n}\" will be permanently deleted."))
            }
        } else {
            dil!(alloc::format!("{} öğe kalıcı olarak silinecek." => "{} items will be permanently deleted.", paths.len()))
        };
        self.modal = Some((MessageBox::new(dil!("Silinsin mi?", "Delete?"), &text, &[dil!("Sil", "Delete"), dil!("Vazgeç", "Cancel")]), Pending::Delete(paths)));
        self.dirty = true;
    }

    fn delete(&mut self, paths: &[String]) {
        let mut n = 0;
        let mut err = None;
        for p in paths {
            match remove_tree(p) {
                Ok(()) => n += 1,
                Err(e) => err = Some(alloc::format!("{}: {e}", larp::fs::file_name(p))),
            }
        }
        self.refresh();
        match err {
            Some(e) => self.flash(e),
            None => self.flash(dil!(alloc::format!("{n} öğe silindi" => "{n} items deleted"))),
        }
    }

    fn new_item(&mut self, dir: bool) {
        let base = if dir { dil!("Yeni klasör", "New folder") } else { dil!("Yeni belge.txt", "New document.txt") };
        let dst = unique_name(&self.path, base);
        let r = if dir { larp::fs::create_dir(&dst) } else { larp::fs::write(&dst, b"") };
        match r {
            Ok(()) => {
                let name = String::from(larp::fs::file_name(&dst));
                self.search.set_text("");
                self.refresh();
                self.select_only(&name);
                self.start_rename();
            }
            Err(e) => self.flash(dil!(alloc::format!("Oluşturulamadı: {}" => "Could not create: {}", e.describe()))),
        }
    }

    fn start_rename(&mut self) {
        let Some(c) = self.cursor else { return };
        let name = self.entry(c).name.clone();
        self.rename.set_text(&name);
        self.rename.select_all();
        // Uzantıyı seçimin dışında bırakmak için imleci sona koymak yeterli;
        // tümü seçili gelir, yazmaya başlayınca yeni ad yazılır.
        self.rename.focused = true;
        self.renaming = Some(c);
        self.focus = Focus::Rename;
        self.ensure_visible();
        self.dirty = true;
    }

    fn finish_rename(&mut self, commit: bool) {
        let Some(c) = self.renaming.take() else { return };
        self.focus = Focus::List;
        self.rename.focused = false;
        self.dirty = true;
        if !commit || c >= self.view_idx.len() {
            return;
        }
        let old = self.entry(c).name.clone();
        let new = self.rename.text.trim().to_string();
        if new == old || new.is_empty() {
            return;
        }
        if new.contains('/') || new == "." || new == ".." {
            self.flash(String::from(dil!("Geçersiz ad: \"/\" içeremez", "Invalid name: cannot contain \"/\"")));
            return;
        }
        let dst = self.full(&new);
        if larp::fs::symlink_metadata(&dst).is_ok() {
            self.flash(dil!(alloc::format!("\"{new}\" zaten var" => "\"{new}\" already exists")));
            return;
        }
        match larp::fs::rename(&self.full(&old), &dst) {
            Ok(()) => {
                self.refresh();
                self.select_only(&new);
            }
            Err(e) => self.flash(dil!(alloc::format!("Yeniden adlandırılamadı: {}" => "Could not rename: {}", e.describe()))),
        }
    }

    fn show_props(&mut self) {
        let paths = self.selected_paths();
        let text = if paths.len() == 1 {
            props_text(&paths[0])
        } else if paths.is_empty() {
            props_text(&self.path)
        } else {
            let mut files = 0;
            let mut bytes = 0;
            for p in &paths {
                let (f, b) = tree_size(p, 0);
                files += f;
                bytes += b;
            }
            dil!(alloc::format!("{} öğe seçili\nToplam: {} ({files} dosya)\nKonum: {}" => "{} items selected\nTotal: {} ({files} files)\nLocation: {}", paths.len(), human(bytes), self.path))
        };
        let title = if paths.len() == 1 { larp::fs::file_name(&paths[0]).to_string() } else { String::from(dil!("Özellikler", "Properties")) };
        self.modal = Some((MessageBox::new(&title, &text, &[dil!("Tamam", "OK")]), Pending::Info));
        self.dirty = true;
    }

    fn open_terminal(&mut self, dir: &str, ctx: &mut Ctx) {
        let cmd = alloc::format!("cd {} && lsh", quote(dir));
        ctx.actions.push(Action::Run { cmd, title: alloc::format!("Terminal — {}", larp::fs::file_name(dir)), hold: false });
    }

    // ───────────────────────── Yerleşim ─────────────────────────

    fn main_rect(&self) -> Rect {
        Rect::new(SIDEBAR_W, TOOLBAR_H, self.w - SIDEBAR_W, self.h - TOOLBAR_H - STATUS_H)
    }

    /// Öğelerin çizildiği alan (liste görünümünde başlık satırı hariç)
    fn items_rect(&self) -> Rect {
        let m = self.main_rect();
        if self.view == View::List { Rect::new(m.x, m.y + HEADER_H, m.w, m.h - HEADER_H) } else { m }
    }

    fn cols(&self) -> usize {
        ((self.items_rect().w - 12) / CELL_W).max(1) as usize
    }

    fn content_h(&self) -> i32 {
        let n = self.view_idx.len() as i32;
        match self.view {
            View::List => n * ROW_H + 8,
            View::Grid => {
                let cols = self.cols() as i32;
                (n + cols - 1) / cols * CELL_H + 12
            }
        }
    }

    fn max_scroll(&self) -> i32 {
        (self.content_h() - self.items_rect().h).max(0)
    }

    fn item_rect(&self, vi: usize) -> Rect {
        let r = self.items_rect();
        match self.view {
            View::List => Rect::new(r.x + 6, r.y + 4 + vi as i32 * ROW_H - self.scroll, r.w - 12, ROW_H - 2),
            View::Grid => {
                let cols = self.cols();
                let used = cols as i32 * CELL_W;
                let x0 = r.x + (r.w - used) / 2;
                let (cx, cy) = ((vi % cols) as i32, (vi / cols) as i32);
                Rect::new(x0 + cx * CELL_W + 3, r.y + 6 + cy * CELL_H - self.scroll, CELL_W - 6, CELL_H - 6)
            }
        }
    }

    fn item_at(&self, x: i32, y: i32) -> Option<usize> {
        let r = self.items_rect();
        if !r.contains(x, y) {
            return None;
        }
        match self.view {
            View::List => {
                let i = (y - r.y - 4 + self.scroll) / ROW_H;
                (i >= 0 && (i as usize) < self.view_idx.len() && x >= r.x + 6 && x < r.right() - 6).then_some(i as usize)
            }
            View::Grid => {
                // Görünür satırları tara (az sayıda)
                let cols = self.cols();
                let row = ((y - r.y - 6 + self.scroll) / CELL_H).max(0) as usize;
                for vi in row * cols..((row + 1) * cols).min(self.view_idx.len()) {
                    if self.item_rect(vi).contains(x, y) {
                        return Some(vi);
                    }
                }
                None
            }
        }
    }

    fn ensure_visible(&mut self) {
        let Some(c) = self.cursor else { return };
        if c >= self.view_idx.len() {
            return;
        }
        let r = self.items_rect();
        let ir = self.item_rect(c);
        if ir.y < r.y + 4 {
            self.scroll -= r.y + 4 - ir.y;
        } else if ir.bottom() > r.bottom() - 4 {
            self.scroll += ir.bottom() - (r.bottom() - 4);
        }
        self.scroll = self.scroll.clamp(0, self.max_scroll());
        self.dirty = true;
    }

    fn buttons(&self) -> [Rect; 4] {
        [
            Rect::new(10, 10, 32, 28),
            Rect::new(46, 10, 32, 28),
            Rect::new(82, 10, 32, 28),
            // Görünüm düğmesi (aramanın solunda)
            Rect::new(self.w - 8 - self.search_w() - 8 - 36, 10, 36, 28),
        ]
    }

    fn search_w(&self) -> i32 {
        if self.w > 760 { 200 } else { 150 }
    }

    fn path_rect(&self) -> Rect {
        let b = self.buttons()[3];
        Rect::new(124, 10, (b.x - 8 - 124).max(40), 28)
    }

    fn place_rects(&self) -> Vec<Rect> {
        let mut y = TOOLBAR_H + 8;
        let mut v = Vec::new();
        for p in &self.places {
            let h = if p.header { 26 } else { 30 };
            v.push(Rect::new(6, y, SIDEBAR_W - 12, h));
            y += h;
        }
        v
    }

    fn place_at(&self, x: i32, y: i32) -> Option<usize> {
        if x >= SIDEBAR_W {
            return None;
        }
        self.place_rects().iter().position(|r| r.contains(x, y)).filter(|&i| !self.places[i].header)
    }

    fn header_cols(&self) -> (i32, i32, bool) {
        // (boyut sütunu sağ kenarı, tarih sütunu x'i, tarih görünür mü)
        let m = self.main_rect();
        let show_date = m.w > 460;
        let date_x = m.right() - 150;
        let size_r = if show_date { date_x - 16 } else { m.right() - 16 };
        (size_r, date_x, show_date)
    }

    // ───────────────────────── Çizim ─────────────────────────

    fn paint_toolbar(&mut self, c: &mut Canvas) {
        let w = self.w;
        c.fill(Rect::new(0, 0, w, TOOLBAR_H), SURFACE);
        c.hline(0, TOOLBAR_H - 1, w, BORDER);
        let b = self.buttons();
        let labels = ["←", "→", "↑"];
        let enabled = [!self.back.is_empty(), !self.forward.is_empty(), self.path != "/"];
        for i in 0..3 {
            let state = if self.pressed_btn == Some(i) { 2 } else { 0 };
            button(c, b[i], labels[i], state, false);
            if !enabled[i] {
                c.blend(b[i], SURFACE, 150);
            }
        }
        // Görünüm düğmesi: liste/ızgara simgesi
        let vb = b[3];
        button(c, vb, "", if self.pressed_btn == Some(3) { 2 } else { 0 }, false);
        let (cx, cy) = (vb.x + vb.w / 2, vb.y + vb.h / 2);
        if self.view == View::Grid {
            // Izgaradayken liste simgesi göster (tıklayınca listeye geçer)
            for k in 0..3 {
                c.fill(Rect::new(cx - 8, cy - 6 + k * 5, 3, 3), TEXT);
                c.fill(Rect::new(cx - 3, cy - 6 + k * 5, 11, 3), TEXT);
            }
        } else {
            for (dx, dy) in [(-8, -7), (1, -7), (-8, 1), (1, 1)] {
                c.round_rect(Rect::new(cx + dx, cy + dy, 7, 7), 2, TEXT);
            }
        }

        // Yol: düzenleme kutusu ya da tıklanabilir parçalar
        let pr = self.path_rect();
        self.crumbs.clear();
        if self.focus == Focus::Path {
            self.path_input.rect = pr;
            self.path_input.paint(c);
        } else {
            c.round_rect(pr, 6, INSET);
            let mut parts: Vec<(String, String)> = vec![(String::from("/"), String::from("/"))];
            let mut acc = String::new();
            for seg in self.path.split('/').filter(|s| !s.is_empty()) {
                acc.push('/');
                acc.push_str(seg);
                parts.push((String::from(seg), acc.clone()));
            }
            // Sığmazsa baştan kırp
            let sep_w = Font::Regular.width("›") + 10;
            let widths: Vec<i32> = parts.iter().map(|(l, _)| Font::Regular.width(l) + 14).collect();
            let mut start = 0;
            while start + 1 < parts.len() && widths[start..].iter().sum::<i32>() + sep_w * (parts.len() - start) as i32 + 30 > pr.w {
                start += 1;
            }
            let mut x = pr.x + 4;
            if start > 0 {
                c.text(x + 2, pr.y + 6, "…", MUTED, Font::Regular);
                x += Font::Regular.width("…") + 8;
            }
            for (k, (label, full)) in parts.iter().enumerate().skip(start) {
                let last = k + 1 == parts.len();
                let r = Rect::new(x, pr.y + 3, widths[k], pr.h - 6);
                if r.right() > pr.right() - 2 {
                    break;
                }
                if last {
                    c.round_rect(r, 4, SURFACE_2);
                }
                c.text(r.x + 7, pr.y + 6, label, if last { TEXT } else { TEXT_DIM }, if last { Font::Bold } else { Font::Regular });
                self.crumbs.push((r, full.clone()));
                x = r.right();
                if !last && k > 0 {
                    c.text(x + 3, pr.y + 6, "›", MUTED, Font::Regular);
                    x += sep_w;
                } else if !last {
                    x += 2;
                }
            }
        }

        // Arama kutusu
        let sw = self.search_w();
        self.search.rect = Rect::new(w - 8 - sw, 10, sw, 28);
        self.search.focused = self.focus == Focus::Search;
        self.search.paint(c);
    }

    fn paint_sidebar(&self, c: &mut Canvas) {
        let h = self.h;
        c.fill(Rect::new(0, TOOLBAR_H, SIDEBAR_W, h - TOOLBAR_H - STATUS_H), TITLE_INACTIVE);
        c.vline(SIDEBAR_W - 1, TOOLBAR_H, h - TOOLBAR_H - STATUS_H, BORDER);
        for (i, (p, r)) in self.places.iter().zip(self.place_rects()).enumerate() {
            if r.bottom() > h - STATUS_H {
                break;
            }
            if p.header {
                c.text(r.x + 8, r.y + 8, &p.label, MUTED, Font::Small);
                continue;
            }
            let active = self.path == p.path;
            if self.drop_place == Some(i) {
                c.round_rect(r, 6, BORDER_ACTIVE);
            } else if active {
                c.round_rect(r, 6, SELECTION);
            } else if self.hover_place == Some(i) {
                c.round_rect(r, 6, SURFACE);
            }
            icons::draw(c, p.icon, r.x + 8, r.y + 6, 18);
            c.text_fit(r.x + 34, r.y + 7, &p.label, if active { WHITE } else { TEXT_DIM }, Font::Regular, r.w - 40);
        }
    }

    fn paint_items(&mut self, c: &mut Canvas) {
        let m = self.main_rect();
        c.fill(m, WIN_BG);
        let r = self.items_rect();
        if self.view == View::List {
            // Başlık satırı
            let hr = Rect::new(m.x, m.y, m.w, HEADER_H);
            c.fill(hr, SURFACE);
            c.hline(m.x, hr.bottom() - 1, m.w, BORDER);
            let (size_r, date_x, show_date) = self.header_cols();
            let col = |c: &mut Canvas, label: &str, x: i32, right: bool, by: SortBy| {
                let tw = Font::Small.width(label);
                let tx = if right { x - tw } else { x };
                let color = if self.sort == by { TEXT } else { MUTED };
                c.text(tx, hr.y + 6, label, color, Font::Small);
                if self.sort == by {
                    let ax = if right { tx - 12 } else { tx + tw + 6 };
                    tri(c, ax, hr.y + 13, self.ascending, color);
                }
            };
            col(c, dil!("Ad", "Name"), m.x + 44, false, SortBy::Name);
            col(c, dil!("Boyut", "Size"), size_r, true, SortBy::Size);
            if show_date {
                col(c, dil!("Değiştirilme", "Modified"), date_x, false, SortBy::Date);
            }
        }
        c.set_clip(r);
        if let Some(err) = &self.error {
            c.text_fit(r.x + 16, r.y + 14, err, RED, Font::Regular, r.w - 32);
        }
        if self.view_idx.is_empty() && self.error.is_none() {
            let msg = if !self.search.text.is_empty() { dil!("Aramayla eşleşen öğe yok", "Nothing matches the search") } else { dil!("Bu klasör boş", "This folder is empty") };
            c.text_center(r, msg, MUTED, Font::Regular);
        }
        let in_bin = self.path == "/bin";
        let (size_r, date_x, show_date) = self.header_cols();
        let cut_set: Vec<String> = match &self.clip {
            Some((p, true)) => p.clone(),
            _ => Vec::new(),
        };
        let mut want_thumb = false;
        for vi in 0..self.view_idx.len() {
            let ir = self.item_rect(vi);
            if ir.bottom() < r.y || ir.y > r.bottom() {
                continue;
            }
            let e = self.entry(vi).clone();
            let sel = self.selected[vi];
            let full = self.full(&e.name);
            let dim = cut_set.contains(&full);
            let bg = if self.drop_target == Some(vi) {
                Some(BORDER_ACTIVE)
            } else if sel {
                Some(SELECTION)
            } else if self.hover == Some(vi) {
                Some(SURFACE)
            } else {
                None
            };
            if let Some(b) = bg {
                c.round_rect(ir, 6, b);
            }
            if self.cursor == Some(vi) && self.focus == Focus::List && !sel {
                c.round_rect(ir, 6, BORDER);
                c.round_rect(ir.inset(1), 5, bg.unwrap_or(WIN_BG));
            }
            let icon = icon_for(&e, in_bin);
            let renaming = self.renaming == Some(vi);
            match self.view {
                View::List => {
                    icons::draw(c, icon, ir.x + 8, ir.y + 4, 20);
                    if e.link {
                        c.text(ir.x + 24, ir.y + 12, "↗", ACCENT, Font::Small);
                    }
                    let size_txt = if e.dir { String::new() } else { human(e.size) };
                    let name_w = size_r - 90 - (ir.x + 38);
                    if renaming {
                        self.rename.rect = Rect::new(ir.x + 34, ir.y + 1, (name_w + 40).max(120), ir.h - 2);
                    } else {
                        let color = if dim { MUTED } else if e.dir { TEXT } else { TEXT_DIM };
                        c.text_fit(ir.x + 38, ir.y + 5, &e.name, color, Font::Regular, name_w);
                    }
                    let sw = Font::Regular.width(&size_txt);
                    c.text(size_r - sw, ir.y + 5, &size_txt, MUTED, Font::Regular);
                    if show_date && e.mtime > 0 {
                        c.text(date_x, ir.y + 5, &fmt_time(e.mtime), MUTED, Font::Regular);
                    }
                }
                View::Grid => {
                    let ix = ir.x + (ir.w - THUMB_W) / 2;
                    let iy = ir.y + 6;
                    let mut drawn = false;
                    if !e.dir && is_image(&e.name) {
                        match self.thumbs.get(&e.name) {
                            Some(Some(img)) => {
                                let x = ir.x + (ir.w - img.w) / 2;
                                let y = iy + (THUMB_H - img.h) / 2;
                                c.fill(Rect::new(x - 1, y - 1, img.w + 2, img.h + 2), BORDER);
                                c.image(img, x, y);
                                drawn = true;
                            }
                            Some(None) => {}
                            None => want_thumb = true,
                        }
                    }
                    if !drawn {
                        icons::draw(c, icon, ix + (THUMB_W - 48) / 2, iy + (THUMB_H - 48) / 2, 48);
                    }
                    if dim {
                        c.blend(Rect::new(ix, iy, THUMB_W, THUMB_H), WIN_BG, 140);
                    }
                    if e.link {
                        c.text(ix + THUMB_W - 14, iy + THUMB_H - 16, "↗", ACCENT, Font::Small);
                    }
                    let ty = iy + THUMB_H + 6;
                    if renaming {
                        self.rename.rect = Rect::new(ir.x - 10, ty - 2, ir.w + 20, 26);
                    } else {
                        let lines = gui::gfx::wrap(&e.name, Font::Small, ir.w - 8);
                        let color = if dim { MUTED } else if sel { WHITE } else { TEXT };
                        for (k, l) in lines.iter().take(2).enumerate() {
                            let mut l = l.clone();
                            if k == 1 && lines.len() > 2 {
                                while !l.is_empty() && Font::Small.width(&l) + Font::Small.width("…") > ir.w - 8 {
                                    l.pop();
                                }
                                l.push('…');
                            }
                            let lw = Font::Small.width(&l).min(ir.w - 8);
                            c.text_fit(ir.x + (ir.w - lw) / 2, ty + k as i32 * 15, &l, color, Font::Small, ir.w - 8);
                        }
                    }
                }
            }
        }
        // Seçim dikdörtgeni
        if let Some((x0, y0, x1, y1)) = self.band {
            let b = band_rect(x0, y0, x1, y1);
            c.blend(b, ACCENT, 50);
            c.hline(b.x, b.y, b.w, ACCENT);
            c.hline(b.x, b.bottom() - 1, b.w, ACCENT);
            c.vline(b.x, b.y, b.h, ACCENT);
            c.vline(b.right() - 1, b.y, b.h, ACCENT);
        }
        if self.renaming.is_some() {
            self.rename.paint(c);
        }
        c.set_clip(c.bounds());
        // Kaydırma çubuğu
        let ch = self.content_h();
        if ch > r.h {
            let track = r.h - 8;
            let bar = (track * r.h / ch).max(20);
            let y = r.y + 4 + (track - bar) * self.scroll / self.max_scroll().max(1);
            c.round_rect(Rect::new(r.right() - 6, y, 4, bar), 2, MUTED);
        }
        if want_thumb {
            self.thumb_pending = true;
        }
    }

    fn paint_status(&self, c: &mut Canvas) {
        let (w, h) = (self.w, self.h);
        c.fill(Rect::new(0, h - STATUS_H, w, STATUS_H), SURFACE);
        c.hline(0, h - STATUS_H, w, BORDER);
        let text = if let Some((m, _)) = &self.status_msg {
            m.clone()
        } else {
            let n = self.view_idx.len();
            let sc = self.sel_count();
            let mut s = dil!(alloc::format!("{n} öğe" => "{n} items"));
            if sc > 0 {
                let bytes: u64 = (0..n).filter(|&i| self.selected[i]).map(|i| self.entry(i).size).sum();
                if bytes > 0 {
                    s.push_str(&dil!(alloc::format!("  ·  {sc} seçili ({})" => "  ·  {sc} selected ({})", human(bytes))));
                } else {
                    s.push_str(&dil!(alloc::format!("  ·  {sc} seçili" => "  ·  {sc} selected")));
                }
            }
            if let Ok(fs) = larp::fs::statfs(&self.path)
                && fs.total > 0
            {
                s.push_str(&dil!(alloc::format!("  ·  boş alan {}" => "  ·  free space {}", human(fs.free))));
            }
            s
        };
        let color = if self.status_msg.is_some() { ACCENT } else { MUTED };
        c.text_fit(10, h - STATUS_H + 5, &text, color, Font::Regular, w - 20);
    }
}

/// Küçük üçgen (sıralama yönü)
fn tri(c: &mut Canvas, x: i32, y: i32, up: bool, color: u32) {
    for k in 0..4 {
        let row = if up { y - 2 + k } else { y + 1 - k };
        c.hline(x + 3 - k, row, 1 + 2 * k, color);
    }
}

fn band_rect(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
    Rect::new(x0.min(x1), y0.min(y1), (x0 - x1).abs() + 1, (y0 - y1).abs() + 1)
}

fn is_image(name: &str) -> bool {
    let l = name.to_lowercase();
    [".png", ".jpg", ".jpeg", ".bmp", ".ppm", ".gif", ".webp"].iter().any(|e| l.ends_with(e))
}

fn icon_for(e: &Entry, in_bin: bool) -> Icon {
    if e.dir {
        Icon::Folder
    } else if in_bin || (e.mode & 0o111 != 0 && !e.name.contains('.')) {
        Icon::Program
    } else {
        match file_icon(&e.name) {
            Icon::File if !e.name.contains('.') => Icon::TextFile,
            i => i,
        }
    }
}

fn fmt_time(t: u64) -> String {
    let d = larp::time::DateTime::from_unix_local(t);
    alloc::format!("{:02}.{:02}.{} {:02}:{:02}", d.day, d.month, d.year, d.hour, d.minute)
}

fn mode_str(mode: u32, dir: bool) -> String {
    let mut s = String::from(if dir { "d" } else { "-" });
    for shift in [6, 3, 0] {
        let b = (mode >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(if b & 1 != 0 { 'x' } else { '-' });
    }
    s
}

fn kind_name(path: &str, dir: bool, mode: u32) -> &'static str {
    if dir {
        return dil!("Klasör", "Folder");
    }
    match program_for(path) {
        Some("resim") => dil!("Resim", "Image"),
        Some("pdf") => dil!("PDF belgesi", "PDF document"),
        Some("tarayici") if path.to_lowercase().ends_with("html") || path.to_lowercase().ends_with("htm") => dil!("Web sayfası", "Web page"),
        Some("tarayici") => dil!("Resim", "Image"),
        Some("muzik") => dil!("Ses", "Sound"),
        Some("notdefteri") => dil!("Metin belgesi", "Text document"),
        _ if mode & 0o111 != 0 => "Program",
        _ => dil!("Dosya", "File"),
    }
}

fn props_text(path: &str) -> String {
    let Ok(st) = larp::fs::metadata(path) else {
        return dil!(alloc::format!("{path}: okunamadı" => "could not read {path}"));
    };
    let dir = st.kind == 2;
    let mut s = String::new();
    s.push_str(&dil!(alloc::format!("Tür: {}\n" => "Type: {}\n", kind_name(path, dir, st.mode))));
    s.push_str(&dil!(alloc::format!("Konum: {}\n" => "Location: {}\n", parent_of(path))));
    if dir {
        let (files, bytes) = tree_size(path, 0);
        s.push_str(&dil!(alloc::format!("Boyut: {} ({files} dosya)\n" => "Size: {} ({files} files)\n", human(bytes))));
    } else {
        s.push_str(&dil!(alloc::format!("Boyut: {} ({} bayt)\n" => "Size: {} ({} bytes)\n", human(st.size), st.size)));
    }
    if larp::fs::is_symlink(path)
        && let Ok(t) = larp::fs::read_link(path)
    {
        s.push_str(&dil!(alloc::format!("Bağlantı hedefi: {t}\n" => "Link target: {t}\n")));
    }
    s.push_str(&dil!(alloc::format!("İzinler: {} ({:o})\n" => "Permissions: {} ({:o})\n", mode_str(st.mode, dir), st.mode & 0o7777)));
    s.push_str(&dil!(alloc::format!(
        "Sahip: {} / {}\n" => "Owner: {} / {}\n",
        larp::users::user_name(st.uid),
        larp::users::group_name(st.gid)
    )));
    if st.mtime > 0 {
        s.push_str(&dil!(alloc::format!("Değiştirilme: {}" => "Modified: {}", fmt_time(st.mtime))));
    }
    s
}

/// (dosya sayısı, toplam bayt); derinlik sınırlı
fn tree_size(path: &str, depth: u32) -> (u64, u64) {
    if larp::fs::is_real_dir(path) {
        if depth > 32 {
            return (0, 0);
        }
        let mut f = 0;
        let mut b = 0;
        if let Ok(list) = larp::fs::read_dir(path) {
            for e in list.iter().filter(|e| e.name != "." && e.name != "..") {
                let (x, y) = tree_size(&larp::fs::join(path, &e.name), depth + 1);
                f += x;
                b += y;
            }
        }
        (f, b)
    } else {
        (1, larp::fs::symlink_metadata(path).map(|s| s.size).unwrap_or(0))
    }
}

fn parent_of(path: &str) -> String {
    let p = path.trim_end_matches('/');
    match p.rfind('/') {
        Some(0) | None => String::from("/"),
        Some(i) => String::from(&p[..i]),
    }
}

/// `dir` içinde çakışmayan bir ad: "ad.txt", "ad (2).txt", ...
fn unique_name(dir: &str, name: &str) -> String {
    let first = larp::fs::join(dir, name);
    if larp::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 2..1000 {
        let cand = larp::fs::join(dir, &alloc::format!("{stem} ({n}){ext}"));
        if larp::fs::symlink_metadata(&cand).is_err() {
            return cand;
        }
    }
    first
}

fn copy_file(src: &str, dst: &str) -> Result<(), String> {
    let from = larp::fs::File::open(src).map_err(|e| String::from(e.describe()))?;
    let to = larp::fs::File::create(dst).map_err(|e| String::from(e.describe()))?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = from.read(&mut buf).map_err(|e| String::from(e.describe()))?;
        if n == 0 {
            break;
        }
        to.write_all(&buf[..n]).map_err(|e| String::from(e.describe()))?;
    }
    if let Ok(st) = from.stat() {
        let _ = larp::users::chmod(dst, st.mode & 0o777);
    }
    Ok(())
}

fn copy_tree(src: &str, dst: &str) -> Result<(), String> {
    if larp::fs::is_symlink(src) {
        let t = larp::fs::read_link(src).map_err(|e| String::from(e.describe()))?;
        return larp::fs::symlink(&t, dst).map_err(|e| String::from(e.describe()));
    }
    if larp::fs::is_real_dir(src) {
        larp::fs::create_dir(dst).map_err(|e| String::from(e.describe()))?;
        let list = larp::fs::read_dir(src).map_err(|e| String::from(e.describe()))?;
        for e in list.iter().filter(|e| e.name != "." && e.name != "..") {
            copy_tree(&larp::fs::join(src, &e.name), &larp::fs::join(dst, &e.name))?;
        }
        return Ok(());
    }
    copy_file(src, dst)
}

fn remove_tree(path: &str) -> Result<(), String> {
    if larp::fs::is_real_dir(path) {
        let list = larp::fs::read_dir(path).map_err(|e| String::from(e.describe()))?;
        for e in list.iter().filter(|e| e.name != "." && e.name != "..") {
            remove_tree(&larp::fs::join(path, &e.name))?;
        }
    }
    larp::fs::remove(path).map_err(|e| String::from(e.describe()))
}

fn move_path(src: &str, dst: &str) -> Result<(), String> {
    match larp::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        // Farklı dosya sistemleri arasında: kopyala ve sil
        Err(_) => {
            copy_tree(src, dst)?;
            remove_tree(src)
        }
    }
}

/// Dosyayı türüne uygun uygulamayla açar; bilinmiyorsa `unknown` çağrılır.
fn open_path(full: &str, mode: u32, ctx: &mut Ctx, unknown: impl FnOnce(String)) {
    if let Some(p) = program_for(full) {
        ctx.actions.push(Action::Launch { program: String::from(p), arg: String::from(full) });
        return;
    }
    let head = read_head(full);
    if head.starts_with(b"\x7fELF") {
        if mode & 0o111 != 0 {
            ctx.actions.push(Action::Run { cmd: quote(full), title: String::from(larp::fs::file_name(full)), hold: true });
        } else {
            unknown(String::from(full));
        }
    } else if head.starts_with(b"#!") && mode & 0o111 != 0 {
        ctx.actions.push(Action::Run { cmd: quote(full), title: String::from(larp::fs::file_name(full)), hold: true });
    } else if looks_text(&head) {
        ctx.actions.push(Action::Launch { program: String::from("notdefteri"), arg: String::from(full) });
    } else {
        unknown(String::from(full));
    }
}

fn read_head(path: &str) -> Vec<u8> {
    let mut buf = vec![0u8; 1024];
    match larp::fs::File::open(path).and_then(|f| f.read(&mut buf)) {
        Ok(n) => {
            buf.truncate(n);
            buf
        }
        Err(_) => Vec::new(),
    }
}

fn looks_text(b: &[u8]) -> bool {
    if b.contains(&0) {
        return false;
    }
    // Yarım kalmış son UTF-8 dizisini sayma
    let cut = b.len().saturating_sub(4);
    core::str::from_utf8(b).is_ok() || core::str::from_utf8(&b[..cut]).is_ok() || b.is_empty()
}

/// Kabuk için tek tırnaklı alıntı.
fn quote(s: &str) -> String {
    let mut o = String::from("'");
    for ch in s.chars() {
        if ch == '\'' {
            o.push_str("'\\''");
        } else {
            o.push(ch);
        }
    }
    o.push('\'');
    o
}

// ───────────────────────── Olaylar ─────────────────────────

impl Files {
    fn item_menu(&self, vi: usize) -> Vec<MenuItem> {
        let e = self.entry(vi);
        let multi = self.sel_count() > 1;
        let mut v = vec![MenuItem::new(M_OPEN, dil!("Aç", "Open")).key("Enter")];
        if !e.dir && !multi {
            v.push(MenuItem::new(M_NOTEPAD, dil!("Not Defteri ile aç", "Open with Notepad")));
        }
        if e.dir && !multi {
            v.push(MenuItem::new(M_TERMINAL, dil!("Terminalde aç", "Open in Terminal")));
        }
        v.push(MenuItem::separator());
        v.push(MenuItem::new(M_CUT, dil!("Kes", "Cut")).key("Ctrl+X"));
        v.push(MenuItem::new(M_COPY, dil!("Kopyala", "Copy")).key("Ctrl+C"));
        let paste = MenuItem::new(M_PASTE, dil!("Yapıştır", "Paste")).key("Ctrl+V");
        v.push(if self.clip.is_some() { paste } else { paste.disabled() });
        v.push(MenuItem::separator());
        let ren = MenuItem::new(M_RENAME, dil!("Yeniden adlandır", "Rename")).key("F2");
        v.push(if multi { ren.disabled() } else { ren });
        v.push(MenuItem::new(M_DELETE, dil!("Sil", "Delete")).key("Delete"));
        v.push(MenuItem::separator());
        v.push(MenuItem::new(M_COPY_PATH, dil!("Yolu kopyala", "Copy path")));
        v.push(MenuItem::new(M_PROPS, dil!("Özellikler", "Properties")));
        v
    }

    fn folder_menu(&self) -> Vec<MenuItem> {
        let paste = MenuItem::new(M_PASTE, dil!("Yapıştır", "Paste")).key("Ctrl+V");
        vec![
            MenuItem::new(M_NEW_DIR, dil!("Yeni klasör", "New folder")).key("Ctrl+Shift+N"),
            MenuItem::new(M_NEW_FILE, dil!("Yeni metin belgesi", "New text document")),
            MenuItem::separator(),
            if self.clip.is_some() { paste } else { paste.disabled() },
            MenuItem::new(M_SELECT_ALL, dil!("Tümünü seç", "Select all")).key("Ctrl+A"),
            MenuItem::separator(),
            MenuItem::new(M_VIEW, dil!("Liste görünümü", "List view")).check(self.view == View::List),
            MenuItem::new(M_HIDDEN, dil!("Gizli dosyaları göster", "Show hidden files")).key("Ctrl+H").check(self.show_hidden),
            MenuItem::new(M_REFRESH, dil!("Yenile", "Refresh")).key("F5"),
            MenuItem::separator(),
            MenuItem::new(M_TERMINAL, dil!("Burada terminal aç", "Open terminal here")),
            MenuItem::new(M_PROPS, dil!("Klasör özellikleri", "Folder properties")),
        ]
    }

    fn command(&mut self, id: u32, ctx: &mut Ctx) {
        match id {
            M_OPEN => self.open_selection(ctx),
            M_NOTEPAD => {
                if let Some(p) = self.selected_paths().first() {
                    ctx.actions.push(Action::Launch { program: String::from("notdefteri"), arg: p.clone() });
                }
            }
            M_TERMINAL => {
                let dir = match self.cursor {
                    Some(c) if self.sel_count() > 0 && self.entry(c).dir => self.full(&self.entry(c).name.clone()),
                    _ => self.path.clone(),
                };
                self.open_terminal(&dir, ctx);
            }
            M_CUT => self.copy_selection(true, ctx),
            M_COPY => self.copy_selection(false, ctx),
            M_PASTE => self.paste(),
            M_RENAME => self.start_rename(),
            M_DELETE => self.ask_delete(),
            M_COPY_PATH => {
                let p = self.selected_paths();
                let text = if p.is_empty() { self.path.clone() } else { p.join("\n") };
                ctx.actions.push(Action::CopyText(text));
                self.flash(String::from(dil!("Yol panoya kopyalandı", "Path copied to the clipboard")));
            }
            M_PROPS => self.show_props(),
            M_NEW_DIR => self.new_item(true),
            M_NEW_FILE => self.new_item(false),
            M_HIDDEN => {
                self.show_hidden = !self.show_hidden;
                let keep = self.selected_names();
                self.rebuild(&keep);
                self.flash(String::from(if self.show_hidden { dil!("Gizli dosyalar gösteriliyor", "Showing hidden files") } else { dil!("Gizli dosyalar gizlendi", "Hidden files are hidden") }));
            }
            M_REFRESH => self.refresh(),
            M_VIEW => {
                self.view = if self.view == View::List { View::Grid } else { View::List };
                self.scroll = 0;
                self.ensure_visible();
            }
            M_SELECT_ALL => {
                for s in self.selected.iter_mut() {
                    *s = true;
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn modal_done(&mut self, i: usize, ctx: &mut Ctx) {
        let Some((_, pending)) = self.modal.take() else { return };
        match pending {
            Pending::Delete(paths) if i == 0 => self.delete(&paths),
            Pending::OpenUnknown(p) if i == 0 => {
                ctx.actions.push(Action::Launch { program: String::from("notdefteri"), arg: p });
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn move_cursor(&mut self, to: usize, shift: bool) {
        let n = self.view_idx.len();
        if n == 0 {
            return;
        }
        let to = to.min(n - 1);
        self.cursor = Some(to);
        if shift {
            let a = self.anchor.unwrap_or(to);
            let (lo, hi) = (a.min(to), a.max(to));
            for (i, s) in self.selected.iter_mut().enumerate() {
                *s = i >= lo && i <= hi;
            }
        } else {
            for s in self.selected.iter_mut() {
                *s = false;
            }
            self.selected[to] = true;
            self.anchor = Some(to);
        }
        self.ensure_visible();
    }

    fn update_band(&mut self) {
        let Some((x0, y0, x1, y1)) = self.band else { return };
        let b = band_rect(x0, y0, x1, y1);
        for vi in 0..self.view_idx.len() {
            let r = self.item_rect(vi);
            let hit = r.x < b.right() && r.right() > b.x && r.y < b.bottom() && r.bottom() > b.y;
            self.selected[vi] = hit;
            if hit {
                self.cursor = Some(vi);
            }
        }
    }

    fn start_drag(&mut self, vi: usize, ctx: &mut Ctx) {
        if !self.selected[vi] {
            for s in self.selected.iter_mut() {
                *s = false;
            }
            self.selected[vi] = true;
            self.cursor = Some(vi);
        }
        let paths = self.selected_paths();
        let label = if paths.len() == 1 {
            String::from(larp::fs::file_name(&paths[0]))
        } else {
            dil!(alloc::format!("{} öğe" => "{} items", paths.len()))
        };
        ctx.actions.push(Action::DragStart { kind: String::from("dosya"), data: paths.join("\n"), label });
        self.dragging = true;
    }

    fn load_one_thumb(&mut self) {
        let r = self.items_rect();
        for vi in 0..self.view_idx.len() {
            let ir = self.item_rect(vi);
            if ir.bottom() < r.y || ir.y > r.bottom() {
                continue;
            }
            let e = self.entry(vi);
            if e.dir || !is_image(&e.name) || self.thumbs.contains_key(&e.name) {
                continue;
            }
            let name = e.name.clone();
            let size = e.size;
            let full = self.full(&name);
            let img = if size <= 16 * 1024 * 1024 {
                gui::image::load(&full).ok().map(|img| {
                    let (w, h) = img.fit(THUMB_W, THUMB_H);
                    img.scaled(w.max(1), h.max(1))
                })
            } else {
                None
            };
            self.thumbs.insert(name, img);
            self.dirty = true;
            return;
        }
    }
}

impl App for Files {
    fn title(&self) -> String {
        let name = larp::fs::file_name(&self.path);
        dil!(alloc::format!("Dosyalar — {}" => "Files — {}", if name.is_empty() { "/" } else { name }))
    }

    fn icon(&self) -> Icon {
        Icon::Folder
    }

    fn initial_size(&self) -> (i32, i32) {
        (820, 520)
    }

    fn min_size(&self) -> (i32, i32) {
        (520, 300)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.scroll = self.scroll.clamp(0, self.max_scroll());
        self.ensure_visible();
        self.dirty = true;
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !self.dirty && !full {
            return None;
        }
        self.dirty = false;
        self.thumb_pending = false;
        c.fill(c.bounds(), WIN_BG);
        self.paint_items(c);
        self.paint_sidebar(c);
        self.paint_toolbar(c);
        self.paint_status(c);
        if self.menu.open {
            self.menu.paint(c);
        }
        if let Some((mb, _)) = &mut self.modal {
            mb.paint(c, c.bounds());
        }
        Some(c.bounds())
    }

    fn frame_interval(&self) -> Option<u64> {
        (self.thumb_pending && self.view == View::Grid).then_some(20)
    }

    fn frame(&mut self, _ctx: &mut Ctx) {
        self.load_one_thumb();
        self.thumb_pending = false;
        self.dirty = true;
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.ticks += 1;
        if let Some((_, t)) = &mut self.status_msg {
            *t = t.saturating_sub(1);
            if *t == 0 {
                self.status_msg = None;
                self.dirty = true;
            }
        }
        if self.ticks.wrapping_sub(self.typeahead_tick) > 1 {
            self.typeahead.clear();
        }
        // Klasör dışarıdan değiştiyse yenile
        if self.ticks % 2 == 0
            && self.focus != Focus::Rename
            && self.modal.is_none()
            && !self.dragging
            && self.press.is_none()
            && let Ok(entries) = Self::read_entries(&self.path)
            && Self::sign(&entries) != self.signature
        {
            self.refresh();
        }
    }

    fn focus_changed(&mut self, _focused: bool) {
        self.ctrl_held = false;
        self.shift_held = false;
        self.dirty = true;
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        match ev.code {
            0x1D | 0x11D => self.ctrl_held = ev.pressed,
            0x2A | 0x36 => self.shift_held = ev.pressed,
            _ => {}
        }
        if !ev.pressed {
            return;
        }
        if let Some((mb, _)) = &mut self.modal {
            if let Some(i) = mb.key(ev) {
                self.modal_done(i, ctx);
            }
            return;
        }
        if self.menu.open {
            match self.menu.key(ev) {
                MenuEvent::Chosen(id) => self.command(id, ctx),
                MenuEvent::None => {}
                _ => self.dirty = true,
            }
            self.dirty = true;
            return;
        }
        match self.focus {
            Focus::Rename => {
                match self.rename.key(ev, ctx) {
                    InputEvent::Submit => self.finish_rename(true),
                    InputEvent::Cancel => self.finish_rename(false),
                    _ => {}
                }
                self.dirty = true;
                return;
            }
            Focus::Path => {
                match self.path_input.key(ev, ctx) {
                    InputEvent::Submit => {
                        let p = self.path_input.text.trim().to_string();
                        self.focus = Focus::List;
                        self.path_input.focused = false;
                        let p = if p.starts_with('~') { alloc::format!("{}{}", self.home, &p[1..]) } else { p };
                        if larp::fs::is_dir(&p) {
                            self.navigate(&p);
                        } else if larp::fs::exists(&p) {
                            let name = String::from(larp::fs::file_name(&p));
                            self.navigate(&parent_of(&p));
                            self.select_only(&name);
                        } else {
                            self.flash(dil!(alloc::format!("{p}: böyle bir yer yok" => "{p}: no such place")));
                        }
                    }
                    InputEvent::Cancel => {
                        self.focus = Focus::List;
                        self.path_input.focused = false;
                    }
                    _ => {}
                }
                self.dirty = true;
                return;
            }
            Focus::Search => {
                match ev.code {
                    key::ESC => {
                        if self.search.text.is_empty() {
                            self.focus = Focus::List;
                        } else {
                            self.search.set_text("");
                            self.rebuild(&[]);
                            self.cursor = if self.view_idx.is_empty() { None } else { Some(0) };
                        }
                    }
                    key::DOWN | key::ENTER | key::KP_ENTER | key::TAB => {
                        self.focus = Focus::List;
                        if self.cursor.is_none() && !self.view_idx.is_empty() {
                            self.move_cursor(0, false);
                        }
                    }
                    _ => {
                        if self.search.key(ev, ctx) == InputEvent::Changed {
                            self.scroll = 0;
                            self.rebuild(&[]);
                            self.cursor = if self.view_idx.is_empty() { None } else { Some(0) };
                        }
                    }
                }
                self.dirty = true;
                return;
            }
            Focus::List => {}
        }

        let n = self.view_idx.len();
        let cols = if self.view == View::Grid { self.cols() } else { 1 };
        let cur = self.cursor.unwrap_or(0);
        let page = ((self.items_rect().h / if self.view == View::Grid { CELL_H } else { ROW_H }).max(1) as usize) * cols;
        let shift = ev.shift();
        if ev.ctrl() {
            match ev.code {
                K_A => self.command(M_SELECT_ALL, ctx),
                K_C => self.copy_selection(false, ctx),
                K_X => self.copy_selection(true, ctx),
                K_V => {
                    if self.clip.is_some() {
                        self.paste();
                    } else {
                        ctx.actions.push(Action::RequestPaste);
                    }
                }
                K_H => self.command(M_HIDDEN, ctx),
                K_L => {
                    self.path_input.set_text(&self.path.clone());
                    self.path_input.select_all();
                    self.path_input.focused = true;
                    self.focus = Focus::Path;
                }
                K_F => self.focus = Focus::Search,
                K_N if shift => self.new_item(true),
                _ => return,
            }
            self.dirty = true;
            return;
        }
        if ev.alt() {
            match ev.code {
                key::LEFT => self.go_back(),
                key::RIGHT => self.go_forward(),
                key::UP => self.go_up(),
                _ => return,
            }
            self.dirty = true;
            return;
        }
        match ev.code {
            key::UP if n > 0 => self.move_cursor(cur.saturating_sub(cols), shift),
            key::DOWN if n > 0 => {
                let to = if self.cursor.is_none() { 0 } else if cur + cols < n { cur + cols } else { cur };
                self.move_cursor(to, shift)
            }
            key::LEFT if n > 0 && self.view == View::Grid => self.move_cursor(cur.saturating_sub(1), shift),
            key::RIGHT if n > 0 && self.view == View::Grid => self.move_cursor(cur + 1, shift),
            key::HOME if n > 0 => self.move_cursor(0, shift),
            key::END if n > 0 => self.move_cursor(n - 1, shift),
            key::PAGE_UP if n > 0 => self.move_cursor(cur.saturating_sub(page), shift),
            key::PAGE_DOWN if n > 0 => self.move_cursor(cur + page, shift),
            key::ENTER | key::KP_ENTER => self.open_selection(ctx),
            key::BACKSPACE => self.go_up(),
            key::DELETE => self.ask_delete(),
            K_F2 => self.start_rename(),
            key::F5 => self.refresh(),
            key::ESC => {
                for s in self.selected.iter_mut() {
                    *s = false;
                }
            }
            _ => {
                // Yazarak atlama: adı yazılan harflerle başlayan ilk öğe
                let Some(ch) = ev.ch.filter(|c| !c.is_control()) else { return };
                if ch == ' ' && self.typeahead.is_empty() {
                    return;
                }
                self.typeahead.extend(ch.to_lowercase());
                self.typeahead_tick = self.ticks;
                let q = self.typeahead.clone();
                if let Some(i) = (0..n).find(|&i| self.entry(i).name.to_lowercase().starts_with(&q)) {
                    self.move_cursor(i, false);
                }
            }
        }
        self.dirty = true;
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        match self.focus {
            Focus::Search => {
                if self.search.paste(text) == InputEvent::Changed {
                    self.rebuild(&[]);
                }
            }
            Focus::Path => {
                self.path_input.paste(text);
            }
            Focus::Rename => {
                self.rename.paste(text);
            }
            Focus::List => {
                let paths: Vec<String> =
                    text.lines().map(|l| l.trim()).filter(|l| l.starts_with('/') && larp::fs::exists(l)).map(String::from).collect();
                if paths.is_empty() {
                    self.flash(String::from(dil!("Panoda yapıştırılacak dosya yok", "There are no files to paste")));
                } else {
                    let dir = self.path.clone();
                    self.paste_into(&dir, &paths, false);
                }
            }
        }
        self.dirty = true;
    }

    fn dropped(&mut self, x: i32, y: i32, kind: &str, data: &str, _ctx: &mut Ctx) {
        if kind != "dosya" {
            return;
        }
        let target = match (self.item_at(x, y), self.place_at(x, y)) {
            (Some(vi), _) if self.entry(vi).dir => self.full(&self.entry(vi).name.clone()),
            (_, Some(i)) => self.places[i].path.clone(),
            _ => self.path.clone(),
        };
        let paths: Vec<String> = data
            .lines()
            .filter(|p| larp::fs::symlink_metadata(p).is_ok() && parent_of(p) != target)
            .map(String::from)
            .collect();
        if !paths.is_empty() {
            self.paste_into(&target, &paths, false);
        }
        self.dirty = true;
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if let Some((mb, _)) = &mut self.modal {
            if let Some(i) = mb.mouse(ev) {
                self.modal_done(i, ctx);
            }
            self.dirty = true;
            return;
        }
        if self.menu.open {
            match self.menu.mouse(ev) {
                MenuEvent::Chosen(id) => self.command(id, ctx),
                MenuEvent::Redraw | MenuEvent::Closed => self.dirty = true,
                MenuEvent::None => {}
            }
            return;
        }
        let (x, y) = (ev.x, ev.y);
        match ev.kind {
            MouseKind::Wheel(d) => {
                if x >= SIDEBAR_W {
                    self.scroll = (self.scroll + d as i32 * 48).clamp(0, self.max_scroll());
                    self.dirty = true;
                }
            }
            MouseKind::Move => {
                if self.focus == Focus::Rename {
                    self.rename.mouse(ev);
                }
                if self.focus == Focus::Search && self.search.mouse(ev) != InputEvent::None {
                    self.dirty = true;
                }
                if let Some((px, py, item)) = self.press {
                    let far = (x - px).abs() + (y - py).abs() > 6;
                    if self.dragging {
                        let t = self.item_at(x, y).filter(|&vi| self.entry(vi).dir && !self.selected[vi]);
                        let pl = self.place_at(x, y).filter(|&i| self.places[i].path != self.path);
                        if t != self.drop_target || pl != self.drop_place {
                            self.drop_target = t;
                            self.drop_place = pl;
                            self.dirty = true;
                        }
                    } else if far && self.band.is_none() {
                        match item {
                            Some(vi) => self.start_drag(vi, ctx),
                            None => self.band = Some((px, py, x, y)),
                        }
                        self.dirty = true;
                    }
                    let r = self.items_rect();
                    if let Some(b) = &mut self.band {
                        b.2 = x.clamp(r.x, r.right() - 1);
                        b.3 = y.clamp(r.y, r.bottom() - 1);
                        self.update_band();
                        self.dirty = true;
                    }
                    return;
                }
                let h = self.item_at(x, y);
                let hp = self.place_rects().iter().position(|r| r.contains(x, y)).filter(|&i| !self.places[i].header);
                if h != self.hover || hp != self.hover_place {
                    self.hover = h;
                    self.hover_place = hp;
                    self.dirty = true;
                }
            }
            MouseKind::Down if ev.button == 1 => {
                self.dirty = true;
                // Ad değiştirme kutusu
                if self.focus == Focus::Rename {
                    if self.rename.rect.contains(x, y) {
                        self.rename.mouse(ev);
                        return;
                    }
                    self.finish_rename(true);
                }
                if self.search.rect.contains(x, y) {
                    self.focus = Focus::Search;
                    self.search.focused = true;
                    self.search.mouse(ev);
                    return;
                }
                if self.focus == Focus::Search {
                    self.focus = Focus::List;
                }
                if self.path_rect().contains(x, y) {
                    if self.focus == Focus::Path {
                        self.path_input.mouse(ev);
                        return;
                    }
                    if let Some((_, p)) = self.crumbs.iter().find(|(r, _)| r.contains(x, y)).cloned() {
                        if p != self.path {
                            self.navigate(&p);
                        }
                    } else {
                        self.path_input.set_text(&self.path.clone());
                        self.path_input.select_all();
                        self.path_input.focused = true;
                        self.focus = Focus::Path;
                    }
                    return;
                }
                if self.focus == Focus::Path {
                    self.focus = Focus::List;
                    self.path_input.focused = false;
                }
                if let Some(b) = self.buttons().iter().position(|r| r.contains(x, y)) {
                    self.pressed_btn = Some(b);
                    match b {
                        0 => self.go_back(),
                        1 => self.go_forward(),
                        2 => self.go_up(),
                        _ => self.command(M_VIEW, ctx),
                    }
                    return;
                }
                if x < SIDEBAR_W {
                    if let Some(i) = self.place_rects().iter().position(|r| r.contains(x, y))
                        && !self.places[i].header
                    {
                        let p = self.places[i].path.clone();
                        self.navigate(&p);
                    }
                    return;
                }
                let m = self.main_rect();
                if self.view == View::List && y >= m.y && y < m.y + HEADER_H {
                    let (size_r, date_x, show_date) = self.header_cols();
                    let by = if show_date && x >= date_x {
                        SortBy::Date
                    } else if x >= size_r - 90 {
                        SortBy::Size
                    } else {
                        SortBy::Name
                    };
                    if self.sort == by {
                        self.ascending = !self.ascending;
                    } else {
                        self.sort = by;
                        self.ascending = by == SortBy::Name;
                    }
                    let keep = self.selected_names();
                    self.rebuild(&keep);
                    return;
                }
                if !self.items_rect().contains(x, y) {
                    return;
                }
                self.focus = Focus::List;
                match self.item_at(x, y) {
                    Some(vi) => {
                        if ev.double {
                            self.press = None;
                            self.open(vi, ctx);
                            return;
                        }
                        let ctrl = self.ctrl_held;
                        let shift = self.shift_held;
                        if ctrl {
                            self.selected[vi] = !self.selected[vi];
                            self.cursor = Some(vi);
                            self.anchor = Some(vi);
                        } else if shift {
                            self.move_cursor(vi, true);
                        } else if !self.selected[vi] {
                            self.move_cursor(vi, false);
                        }
                        self.press = Some((x, y, Some(vi)));
                    }
                    None => {
                        if !self.ctrl_held {
                            for s in self.selected.iter_mut() {
                                *s = false;
                            }
                        }
                        self.press = Some((x, y, None));
                    }
                }
            }
            MouseKind::Down if ev.button == 2 => {
                if self.focus == Focus::Rename {
                    self.finish_rename(true);
                }
                if !self.items_rect().contains(x, y) {
                    return;
                }
                let items = match self.item_at(x, y) {
                    Some(vi) => {
                        if !self.selected[vi] {
                            self.move_cursor(vi, false);
                        }
                        self.item_menu(vi)
                    }
                    None => {
                        for s in self.selected.iter_mut() {
                            *s = false;
                        }
                        self.folder_menu()
                    }
                };
                self.menu = Menu::new(items);
                self.menu.open_at(x, y, Rect::new(0, 0, self.w, self.h));
                self.dirty = true;
            }
            MouseKind::Up => {
                if self.focus == Focus::Search {
                    self.search.mouse(ev);
                }
                if self.focus == Focus::Rename {
                    self.rename.mouse(ev);
                }
                if self.pressed_btn.take().is_some() {
                    self.dirty = true;
                }
                let press = self.press.take();
                if self.dragging {
                    self.dragging = false;
                    if let Some(t) = self.drop_target.take() {
                        let target = self.full(&self.entry(t).name.clone());
                        let paths = self.selected_paths();
                        self.paste_into(&target, &paths, true);
                    } else if let Some(i) = self.drop_place.take() {
                        let target = self.places[i].path.clone();
                        let paths = self.selected_paths();
                        self.paste_into(&target, &paths, true);
                    }
                    self.dirty = true;
                } else if self.band.take().is_some() {
                    self.dirty = true;
                } else if let Some((_, _, Some(vi))) = press
                    && ev.button == 1
                    && !self.ctrl_held
                    && !self.shift_held
                    && vi < self.view_idx.len()
                    && self.sel_count() > 1
                {
                    // Seçili bir öğeye tıklanıp sürüklenmediyse yalnız onu seç
                    self.move_cursor(vi, false);
                    self.dirty = true;
                }
            }
            _ => {}
        }
    }
}

larp::main!(main);

fn main() -> i32 {
    let arg = larp::env::args().get(1).map(|s| String::from(*s));
    let home = larp::env::var("HOME").filter(|h| !h.is_empty()).unwrap_or_else(|| String::from("/home/larp"));
    let start = arg.unwrap_or(home);
    if larp::fs::exists(&start) && !larp::fs::is_dir(&start) {
        let mut f = Files::new(&parent_of(&start));
        f.select_only(larp::fs::file_name(&start));
        return gui::client::run(f);
    }
    gui::client::run(Files::new(&start))
}
