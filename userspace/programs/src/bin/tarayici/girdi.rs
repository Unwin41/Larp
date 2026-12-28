//! Klavye ve fare: kısayollar, bağlantılar, form alanlarını düzenleme,
//! metin seçme, sayfada arama, menüler.

use larp::dil;
use gui::app::{Action, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::gfx::Rect;
use gui::webview::{self, Caret, EditLayout, Point};
use gui::widgets::{DialogEvent, InputEvent, ListEvent, ListItem, ListView, MenuEvent, MenuItem, MessageBox};
use larp::web::boxes::Target;
use larp::web::form::{self, Field, FieldKind};
use larp::web::html::{Kind, NONE, States};
use larp::web::paint::{Draw, Item};
use larp::{String, ToString, Vec, format, time};

use crate::cizim::Spot;
use crate::sayfa::Doc;
use crate::{After, Browser, Drag, Modal, SCHEME, icsayfa};

const LINE: i32 = 60;
const WHEEL: i32 = 90;
const F1: u16 = 0x3B;
const F3: u16 = 0x3D;
const F5: u16 = 0x3F;
const F6: u16 = 0x40;
const F12: u16 = 0x58;

const M_NEW: u32 = 1;
const M_BOOKMARKS: u32 = 2;
const M_HISTORY: u32 = 3;
const M_DOWNLOADS: u32 = 4;
const M_FIND: u32 = 5;
const M_IN: u32 = 6;
const M_OUT: u32 = 7;
const M_FULL: u32 = 8;
const M_SAVE: u32 = 9;
const M_SOURCE: u32 = 10;
const M_INFO: u32 = 11;
const M_HELP: u32 = 12;
const M_BACK: u32 = 13;
const M_FORWARD: u32 = 14;
const M_RELOAD: u32 = 15;
const M_COPY: u32 = 16;
const M_ALL: u32 = 17;
const M_LINK_TAB: u32 = 20;
const M_LINK_COPY: u32 = 21;
const M_LINK_SAVE: u32 = 22;
const M_CUT: u32 = 23;
const M_PASTE: u32 = 24;
const M_CONSOLE: u32 = 25;

/// Aramada harf eşleme: büyük/küçük ve ı/i ayrımı yapılmaz
fn fold(c: char) -> char {
    match c {
        'I' | 'ı' | 'İ' => 'i',
        '\u{a0}' => ' ',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

fn prev(s: &str, at: usize) -> usize {
    s[..at].char_indices().next_back().map_or(0, |c| c.0)
}

fn next(s: &str, at: usize) -> usize {
    s[at..].chars().next().map_or(at, |c| at + c.len_utf8())
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_word(s: &str, at: usize) -> usize {
    let t = s[..at].trim_end_matches(|c| !is_word(c));
    t.trim_end_matches(is_word).len()
}

fn next_word(s: &str, at: usize) -> usize {
    let t = s[at..].trim_start_matches(is_word);
    s.len() - t.trim_start_matches(|c| !is_word(c)).len()
}

/// Konumu içeren sözcük
fn word(s: &str, at: usize) -> (usize, usize) {
    let a = s[..at].trim_end_matches(is_word).len();
    let b = s.len() - s[at..].trim_start_matches(is_word).len();
    if a == b { (at, next(s, at)) } else { (a, b) }
}

/// Ardışık iki yazı öğesinin arasına kopyalarken ve ararken ne girer
fn joint(a: &Draw, b: &Draw) -> &'static str {
    let (Item::Text { base: p, text: s, style, .. }, Item::Text { base: q, text: t, .. }) = (&a.item, &b.item) else { return "\n" };
    if (p - q).abs() > style.font_size * 0.6 {
        "\n"
    } else if b.r.x - a.r.right() > style.font_size * 0.15 && !s.ends_with(' ') && !t.starts_with(' ') {
        " "
    } else {
        ""
    }
}

fn selected_text(d: &Doc) -> Option<String> {
    let (a, b) = d.selection.filter(|(a, b)| a != b)?;
    let mut out = String::new();
    let mut last: Option<&Draw> = None;
    for (i, x) in d.page.draws.iter().enumerate().take(b.0 + 1).skip(a.0) {
        let Item::Text { text, .. } = &x.item else { continue };
        if let Some(l) = last {
            out.push_str(joint(l, x));
        }
        let from = if i == a.0 { a.1.min(text.len()) } else { 0 };
        let to = if i == b.0 { b.1.min(text.len()) } else { text.len() };
        out.push_str(text.get(from..to).unwrap_or(""));
        last = Some(x);
    }
    (!out.is_empty()).then_some(out)
}

impl Browser {
    // ───────────────────────────── Klavye ─────────────────────────────

    pub fn on_key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if self.modal_key(ev, ctx) {
            return;
        }
        if self.menu.open {
            match self.menu.key(ev) {
                MenuEvent::Chosen(id) => self.command(id, ctx),
                MenuEvent::None => {}
                _ => self.dirty = true,
            }
            return;
        }
        // Sayfa, tarayıcının kendine ayırdıkları dışındaki kısayolları alabilir
        let reserved = ev.ctrl() && !ev.alt() && (ev.code == key::TAB || matches!(ev.ctrl_letter(), Some('t' | 'w' | 'l'))) || matches!(ev.code, F5 | F6 | F12);
        if !reserved && self.page_has_keys() && !self.key_event(ev) {
            return;
        }
        if self.shortcut(ev, ctx) {
            return;
        }
        if self.addr.focused {
            return self.address_key(ev, ctx);
        }
        if self.finding && self.find.focused {
            match self.find.key(ev, ctx) {
                InputEvent::Submit => self.find_next(!ev.shift()),
                InputEvent::Cancel => self.close_find(),
                InputEvent::Changed => self.search(),
                InputEvent::None => {}
                InputEvent::Moved => self.dirty = true,
            }
            return;
        }
        if self.doc().is_some_and(|d| d.caret.is_some()) && self.edit_key(ev, ctx) {
            return;
        }
        self.page_key(ev, ctx);
    }

    /// Tuşlar sayfaya mı gidiyor
    pub fn page_has_keys(&self) -> bool {
        matches!(self.modal, Modal::None) && !self.menu.open && !self.addr.focused && !(self.finding && self.find.focused)
    }

    fn shortcut(&mut self, ev: &KeyEv, ctx: &mut Ctx) -> bool {
        if ev.alt() && !ev.ctrl() {
            match ev.code {
                key::LEFT => self.travel(true),
                key::RIGHT => self.travel(false),
                key::HOME => self.go_home(),
                _ => return false,
            }
            return true;
        }
        match ev.code {
            F1 => self.open_internal("yardim"),
            F3 if self.finding => self.find_next(!ev.shift()),
            F3 => self.open_find(),
            F5 => self.reload(false),
            F6 => self.focus_address(),
            F12 => self.open_console(),
            key::TAB if ev.ctrl() => {
                let n = self.tabs.len();
                self.switch(if ev.shift() { (self.cur + n - 1) % n } else { (self.cur + 1) % n });
            }
            // Sayısal tuş takımındaki + ve -
            0x4E if ev.ctrl() => self.set_zoom(self.zoom + 1),
            0x4A if ev.ctrl() => self.set_zoom(self.zoom.saturating_sub(1)),
            _ if ev.ctrl() && !ev.alt() => {
                match ev.ch {
                    Some('+' | '=') => self.set_zoom(self.zoom + 1),
                    Some('-') => self.set_zoom(self.zoom.saturating_sub(1)),
                    Some('0') => self.set_zoom(5),
                    Some('9') => self.switch(self.tabs.len() - 1),
                    Some(c @ '1'..='8') => self.switch(c as usize - '1' as usize),
                    _ => match ev.ctrl_letter() {
                        Some('t') if ev.shift() => {
                            if let Some(u) = self.closed.pop() {
                                self.new_tab(Some(u), None, false);
                            }
                        }
                        Some('t') => self.new_tab(None, None, false),
                        Some('w') => self.close_tab(self.cur, ctx),
                        Some('l') => self.focus_address(),
                        Some('r') => self.reload(false),
                        Some('f') => self.open_find(),
                        Some('d') => self.toggle_bookmark(),
                        Some('b') => self.open_internal("yerimleri"),
                        Some('h') if ev.code != key::BACKSPACE => self.open_internal("gecmis"),
                        Some('j') => self.open_internal("indirilenler"),
                        Some('s') => self.save_page(),
                        Some('u') => self.command(M_SOURCE, ctx),
                        Some('i') => self.command(M_INFO, ctx),
                        _ => return false,
                    },
                }
            }
            _ => return false,
        }
        true
    }

    fn page_key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        let page = (self.area().h - LINE).max(LINE);
        match ev.code {
            key::UP => self.scroll_by(0, -LINE),
            key::DOWN => self.scroll_by(0, LINE),
            key::LEFT => self.scroll_by(-LINE, 0),
            key::RIGHT => self.scroll_by(LINE, 0),
            key::PAGE_UP => self.scroll_by(0, -page),
            key::PAGE_DOWN => self.scroll_by(0, page),
            key::SPACE if self.doc().is_some_and(|d| matches!(d.focus, Some(Target::Field(_)))) => self.enter(ctx),
            key::SPACE => self.scroll_by(0, if ev.shift() { -page } else { page }),
            key::HOME => self.scroll_by(0, i32::MIN / 2),
            key::END => self.scroll_by(0, i32::MAX / 2),
            key::TAB => self.step_focus(!ev.shift()),
            key::ENTER | key::KP_ENTER => self.enter(ctx),
            key::ESC => {
                if self.tab().load.is_some() || !self.parts.is_empty() {
                    self.tab_mut().stop();
                    self.show_address();
                } else if self.finding {
                    self.close_find();
                } else if let Some(d) = self.tab_mut().doc_mut() {
                    d.selection = None;
                    d.focus = None;
                }
                self.dirty = true;
            }
            _ => match ev.ctrl_letter() {
                Some('c') => self.copy(ctx),
                Some('a') => self.select_all(),
                _ => {}
            },
        }
    }

    /// Klavyeyle odaklanmış öğeyi etkinleştirir.
    fn enter(&mut self, ctx: &mut Ctx) {
        if self.click_key(ctx) {
            return;
        }
        if let Some(t) = self.doc().and_then(|d| d.focus) {
            self.activate(t, false, ctx);
        }
    }

    fn go_home(&mut self) {
        self.leave_field();
        let u = larp::web::url::Url::parse(&format!("{SCHEME}:baslangic")).unwrap();
        self.open(self.cur, larp::webnet::Request { url: u, body: None }, None, false);
    }

    // ───────────────────────────── Adres çubuğu ─────────────────────────────

    fn focus_address(&mut self) {
        self.leave_field();
        self.find.focused = false;
        self.addr.focused = true;
        self.addr.select_all();
        self.dirty = true;
    }

    fn address_key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        self.dirty = true;
        if let Some(l) = &mut self.suggest
            && matches!(ev.code, key::UP | key::DOWN)
        {
            l.focused = true;
            if let ListEvent::Select(i) = l.key(ev) {
                let u = self.suggested[i].clone();
                self.addr.set_text(&u);
            }
            return;
        }
        match self.addr.key(ev, ctx) {
            InputEvent::Submit => {
                let s = self.addr.text.clone();
                self.go(&s);
            }
            InputEvent::Cancel => {
                self.addr.focused = false;
                self.suggest = None;
                self.show_address();
            }
            InputEvent::Changed => self.update_suggestions(),
            _ => {}
        }
    }

    /// Yazılana uyan yer imleri ve gezilen sayfalar
    fn update_suggestions(&mut self) {
        let q: String = self.addr.text.trim().chars().map(fold).collect();
        self.suggested.clear();
        self.suggest = None;
        if q.is_empty() {
            return;
        }
        let mut items = Vec::new();
        for (u, t) in self.marks.iter().chain(self.log.iter().rev()) {
            let hay: String = u.chars().chain([' ']).chain(t.chars()).map(fold).collect();
            if hay.contains(&q) && !self.suggested.contains(u) && items.len() < 7 {
                items.push(ListItem::new(t).detail(&u.chars().take(60).collect::<String>()));
                self.suggested.push(u.clone());
            }
        }
        if !items.is_empty() {
            let mut l = ListView::new();
            l.set_items(items);
            self.suggest = Some(l);
        }
    }

    // ───────────────────────────── Alanlar ─────────────────────────────

    pub fn leave_field(&mut self) {
        if let Some(d) = self.tab_mut().doc_mut() {
            d.caret = None;
        }
        self.dirty = true;
    }

    /// Alanın çizim öğesi
    fn field_draw(d: &Doc, i: usize) -> Option<&Draw> {
        d.page.draws.iter().find(|x| matches!(x.item, Item::Field { index, .. } if index as usize == i))
    }

    /// Alanın ekrandaki yeri ve satır yerleşimi
    fn field_layout(&self, i: usize) -> Option<(Rect, EditLayout)> {
        let d = self.doc()?;
        let x = Self::field_draw(d, i)?;
        let Item::Field { style, .. } = &x.item else { return None };
        let r = self.with_view(|v| v.rect(&x.r, x.layer))?;
        Some((r, EditLayout::new(&d.fields[i], style, r.w, r.h, self.zoomed())))
    }

    /// Alandaki noktanın bayt konumu
    fn field_index(&self, i: usize, x: i32, y: i32) -> usize {
        let Some((r, lay)) = self.field_layout(i) else { return 0 };
        let d = self.doc().unwrap();
        let f = &d.fields[i];
        let at = d.caret.filter(|c| c.field == i).map(|c| lay.map(f, c.at));
        let (dx, dy) = lay.scroll(at, r.w, r.h, d.field_scroll.get(&i).copied().unwrap_or(0));
        lay.index(f, x - r.x + dx, y - r.y + dy)
    }

    /// İmleç çok satırlı alanda görünür kalsın
    fn reveal_caret(&mut self) {
        self.dirty = true;
        let Some(c) = self.doc().and_then(|d| d.caret) else { return };
        let Some((r, lay)) = self.field_layout(c.field) else { return };
        let Some(d) = self.tab_mut().doc_mut() else { return };
        if let Some(c) = &mut d.caret {
            c.on = true;
        }
        let f = &d.fields[c.field];
        if f.kind != FieldKind::TextArea {
            return;
        }
        let y = lay.caret(f, c.at).1;
        let old = d.field_scroll.get(&c.field).copied().unwrap_or(0);
        let new = old.max(y + lay.line_h - r.h).min(y).clamp(0, (lay.height() - r.h).max(0));
        d.field_scroll.insert(c.field, new);
    }

    pub fn focus_field(&mut self, i: usize, at: usize, anchor: usize) {
        self.addr.focused = false;
        self.find.focused = false;
        if let Some(d) = self.tab_mut().doc_mut() {
            d.caret = Some(Caret { field: i, at, anchor, on: true });
            d.focus = Some(Target::Field(i as u32));
            d.selection = None;
        }
        self.reveal_caret();
    }

    /// Odaktaki alanın seçili metni
    fn field_selection(&self) -> Option<String> {
        let d = self.doc()?;
        let c = d.caret?;
        let f = &d.fields[c.field];
        (c.at != c.anchor && f.kind != FieldKind::Password).then(|| f.value[c.at.min(c.anchor)..c.at.max(c.anchor)].to_string())
    }

    /// Seçimin yerine metin koyar.
    fn replace(&mut self, text: &str) {
        let Some(d) = self.tab_mut().doc_mut() else { return };
        let Some(c) = &mut d.caret else { return };
        let f = &mut d.fields[c.field];
        if f.readonly || f.disabled {
            return;
        }
        let text: String = if f.kind == FieldKind::TextArea { text.replace('\r', "") } else { text.replace(['\r', '\n', '\t'], " ") };
        let (a, b) = (c.at.min(c.anchor), c.at.max(c.anchor));
        let mut v = f.value.clone();
        v.replace_range(a..b, &text);
        f.set_text(&v);
        let mut at = (a + text.len()).min(f.value.len());
        while !f.value.is_char_boundary(at) {
            at -= 1;
        }
        c.at = at;
        c.anchor = at;
        self.reveal_caret();
    }

    /// Kullanıcının yaptığı değişiklik: sayfa engelleyebilir ya da izleyebilir.
    fn edit(&mut self, text: &str, how: &'static str) {
        let data = (!text.is_empty()).then_some(text);
        let open = self.doc().is_some_and(|d| d.caret.is_some_and(|c| !d.fields[c.field].readonly && !d.fields[c.field].disabled));
        if open && self.before_typing(data, how) {
            self.replace(text);
            self.typed(data, how);
        }
    }

    pub fn on_paste(&mut self, text: &str) {
        self.dirty = true;
        match &mut self.modal {
            Modal::Save(d, _) => return d.paste(text),
            Modal::None => {}
            _ => return,
        }
        if self.addr.focused {
            self.addr.paste(text);
            self.update_suggestions();
        } else if self.finding && self.find.focused {
            self.find.paste(text);
            self.search();
        } else {
            let n = self.active_node();
            let i = crate::betik::Input { data: Some(text.to_string()), ..Default::default() };
            if self.fire("paste", Some(n), &i) {
                self.edit(text, "insertFromPaste");
            }
        }
    }

    /// Metin alanındaki tuş; işlenmediyse `false`
    fn edit_key(&mut self, ev: &KeyEv, ctx: &mut Ctx) -> bool {
        let Some(d) = self.doc() else { return false };
        let Some(c) = d.caret else { return false };
        let f = d.fields[c.field].clone();
        let area = f.kind == FieldKind::TextArea;
        let v = &f.value;
        let (ctrl, shift) = (ev.ctrl(), ev.shift());
        let selected = c.at != c.anchor;
        let vertical = |down: bool| -> Option<usize> {
            let (r, lay) = self.field_layout(c.field)?;
            let (x, _) = lay.caret(&f, c.at);
            let l = lay.line_of(&f, c.at);
            let to = if down { l + 1 } else { l.checked_sub(1)? };
            let line = lay.lines.get(to)?;
            let _ = r;
            Some(lay.index(&f, x, line.y))
        };
        let to = match ev.code {
            key::ESC => {
                self.leave_field();
                return true;
            }
            key::TAB => {
                self.leave_field();
                self.step_focus(!shift);
                return true;
            }
            key::ENTER | key::KP_ENTER if area => {
                self.edit("\n", "insertLineBreak");
                return true;
            }
            key::ENTER | key::KP_ENTER => {
                self.enter_field(f.form, ctx);
                return true;
            }
            key::LEFT if selected && !shift && !ctrl => c.at.min(c.anchor),
            key::RIGHT if selected && !shift && !ctrl => c.at.max(c.anchor),
            key::LEFT => if ctrl { prev_word(v, c.at) } else { prev(v, c.at) },
            key::RIGHT => if ctrl { next_word(v, c.at) } else { next(v, c.at) },
            key::UP if area => vertical(false).unwrap_or(0),
            key::DOWN if area => vertical(true).unwrap_or(v.len()),
            key::HOME if area && !ctrl => v[..c.at].rfind('\n').map_or(0, |i| i + 1),
            key::END if area && !ctrl => v[c.at..].find('\n').map_or(v.len(), |i| c.at + i),
            key::HOME => 0,
            key::END => v.len(),
            key::BACKSPACE | key::DELETE => {
                if !selected {
                    let to = match (ev.code == key::BACKSPACE, ctrl) {
                        (true, true) => prev_word(v, c.at),
                        (true, false) => prev(v, c.at),
                        (false, true) => next_word(v, c.at),
                        (false, false) => next(v, c.at),
                    };
                    if let Some(c) = self.tab_mut().doc_mut().and_then(|d| d.caret.as_mut()) {
                        c.anchor = to;
                    }
                }
                self.edit("", if ev.code == key::BACKSPACE { "deleteContentBackward" } else { "deleteContentForward" });
                return true;
            }
            _ => {
                match ev.ctrl_letter() {
                    Some('a') => {
                        self.focus_field(c.field, v.len(), 0);
                        return true;
                    }
                    Some(l @ ('c' | 'x')) => {
                        if let Some(s) = self.field_selection() {
                            ctx.actions.push(Action::CopyText(s));
                            if l == 'x' {
                                self.edit("", "deleteByCut");
                            }
                        }
                        return true;
                    }
                    Some('v') => {
                        ctx.actions.push(Action::RequestPaste);
                        return true;
                    }
                    _ => {}
                }
                // AltGr (Ctrl+Alt) ile yazılan karakterler de metindir
                let Some(ch) = ev.ch.filter(|c| !c.is_control() && (!ctrl || ev.alt())) else { return false };
                self.edit(ch.encode_utf8(&mut [0; 4]), "insertText");
                return true;
            }
        };
        self.focus_field(c.field, to, if shift { c.anchor } else { to });
        true
    }

    /// Belgedeki `checked` özniteliğini alanla eşitler (`:checked` kuralları için).
    fn sync_checked(&mut self) {
        let Some(d) = self.tab_mut().doc_mut() else { return };
        let mut changed = false;
        let tree = alloc::rc::Rc::make_mut(&mut d.tree);
        for f in d.fields.iter().filter(|f| matches!(f.kind, FieldKind::Checkbox | FieldKind::Radio)) {
            let Kind::Element { attrs, .. } = &mut tree.nodes[f.node].kind else { continue };
            let at = attrs.iter().position(|(k, _)| k == "checked");
            match (at, f.checked) {
                (Some(i), false) => drop(attrs.remove(i)),
                (None, true) => attrs.push(("checked".to_string(), String::new())),
                _ => continue,
            }
            changed = true;
        }
        if changed {
            d.restyle();
            self.relayout();
        }
    }

    fn use_field(&mut self, i: usize) {
        let Some(f) = self.doc().and_then(|d| d.fields.get(i)).cloned() else { return };
        if f.disabled {
            return;
        }
        self.dirty = true;
        match f.kind {
            FieldKind::Checkbox | FieldKind::Radio => {
                if let Some(d) = self.tab_mut().doc_mut() {
                    match f.kind {
                        FieldKind::Radio => form::select_radio(&mut d.fields, i),
                        _ => d.fields[i].checked = !f.checked,
                    }
                }
                self.sync_checked();
            }
            FieldKind::Reset => {
                if let Some(d) = self.tab_mut().doc_mut() {
                    form::reset(&mut d.fields, f.form);
                }
                self.sync_checked();
            }
            FieldKind::Submit => self.submit(f.form, Some(i)),
            FieldKind::Button => self.say(dil!("Bu düğmenin yaptığı bir iş yok", "This button does nothing")),
            FieldKind::File => self.say(dil!("Dosya gönderme desteklenmiyor", "Uploading files is not supported")),
            FieldKind::Select { .. } => self.pick(i),
            FieldKind::Hidden => {}
            FieldKind::Text | FieldKind::Password | FieldKind::TextArea => self.focus_field(i, f.value.len(), if f.kind == FieldKind::TextArea { f.value.len() } else { 0 }),
        }
    }

    fn choose(&mut self, field: usize, k: usize, keep_open: bool) {
        let Some(f) = self.tab_mut().doc_mut().and_then(|d| d.fields.get_mut(field)) else { return };
        if f.choices.get(k).is_none_or(|c| c.disabled) {
            return;
        }
        let multiple = matches!(f.kind, FieldKind::Select { multiple: true });
        for (j, c) in f.choices.iter_mut().enumerate() {
            c.selected = if multiple { c.selected != (j == k) } else { j == k };
        }
        let node = f.node;
        self.modal = Modal::None;
        self.dirty = true;
        self.chosen(node);
        if multiple && keep_open {
            self.pick(field);
            if let Modal::Pick(l, _) = &mut self.modal {
                l.select(Some(k));
            }
        }
    }

    // ───────────────────────────── Etkinleştirme ─────────────────────────────

    pub fn activate(&mut self, t: Target, new_tab: bool, _ctx: &mut Ctx) {
        match t {
            Target::Link(i) => match self.doc().and_then(|d| d.links.get(i as usize).cloned()).flatten() {
                Some(u) => self.follow(u, new_tab),
                None => self.say(dil!("Bağlantının adresi geçersiz", "The link's address is invalid")),
            },
            Target::Field(i) => self.use_field(i as usize),
            Target::Toggle(n) => {
                if let Some(d) = self.tab_mut().doc_mut() {
                    d.toggle(n);
                }
                self.relayout();
            }
        }
    }

    /// Klavyeyle sonraki/önceki bağlantı ya da alana geçer.
    fn step_focus(&mut self, forward: bool) {
        let Some(d) = self.doc() else { return };
        let mut all: Vec<(Target, usize)> = Vec::new();
        for (i, x) in d.page.draws.iter().enumerate() {
            let Some(t) = x.target else { continue };
            let usable = match t {
                Target::Field(k) => d.fields.get(k as usize).is_some_and(|f| !f.disabled) && !all.iter().any(|(o, _)| *o == t),
                _ => all.last().is_none_or(|(o, _)| *o != t) && !all.iter().any(|(o, _)| *o == t),
            };
            if usable {
                all.push((t, i));
            }
        }
        let n = all.len();
        if n == 0 {
            return;
        }
        let at = d.focus.and_then(|f| all.iter().position(|(t, _)| *t == f));
        // Odak yoksa ekranda görünen ilk öğeden başlanır
        let area = self.area();
        let seen = |i: usize| self.with_view(|v| v.rect(&d.page.draws[i].r, d.page.draws[i].layer)).is_some_and(|r| r.intersects(&area));
        let to = match (at, forward) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => all.iter().position(|(_, i)| seen(*i)).unwrap_or(0),
            (None, false) => all.iter().rposition(|(_, i)| seen(*i)).unwrap_or(n - 1),
        };
        let (t, i) = all[to];
        let r = d.page.draws[i].r;
        let fixed = d.page.is_fixed(d.page.draws[i].layer);
        let editable = matches!(t, Target::Field(k) if d.fields[k as usize].is_editable_text());
        if let Some(d) = self.tab_mut().doc_mut() {
            d.focus = Some(t);
            d.caret = None;
        }
        self.ring = true;
        if !fixed {
            self.reveal(r.y, r.bottom());
        }
        if let (true, Target::Field(k)) = (editable, t) {
            self.use_field(k as usize);
        }
        self.dirty = true;
    }

    /// Belgenin [y0, y1] aralığını görünür yapar.
    pub fn reveal(&mut self, y0: f32, y1: f32) {
        let (z, h) = (self.zoomed(), self.area().h);
        let Some((x, y)) = self.tab().entry().map(|e| e.scroll) else { return };
        let (a, b) = ((y0 * z) as i32, (y1 * z) as i32);
        if a < y + 20 || b > y + h - 20 {
            self.tab_mut().goal = None;
            self.scroll_to(self.cur, x, a - h / 3);
        }
    }

    // ───────────────────────────── Seçim ve arama ─────────────────────────────

    fn copy(&mut self, ctx: &mut Ctx) {
        if let Some(s) = self.field_selection().or_else(|| self.doc().and_then(selected_text)) {
            ctx.actions.push(Action::CopyText(s));
        }
    }

    fn select_all(&mut self) {
        if let Some(d) = self.tab_mut().doc_mut() {
            d.selection = Some(((0, 0), (d.page.draws.len(), 0)));
        }
        self.dirty = true;
    }

    /// Ekran noktasına en yakın yazı konumu
    fn text_at(&self, x: i32, y: i32) -> Option<Point> {
        let (d, z) = (self.doc()?, self.zoomed());
        self.with_view(|v| {
            let mut best: Option<(i64, usize, Rect)> = None;
            for (i, t) in d.page.draws.iter().enumerate() {
                if !matches!(t.item, Item::Text { .. }) {
                    continue;
                }
                let r = v.rect(&t.r, t.layer);
                let dy = (r.y - y).max(y - r.bottom() + 1).max(0) as i64;
                let dx = (r.x - x).max(x - r.right() + 1).max(0) as i64;
                let far = dy * 10_000 + dx;
                if best.as_ref().is_none_or(|b| far < b.0) && v.clip(t.layer).intersects(&r) {
                    best = Some((far, i, r));
                }
            }
            best.map(|(_, i, r)| (i, webview::text_index(&d.page.draws[i], (x - r.x) as f32, z)))
        })?
    }

    pub fn refind(&mut self) {
        if self.finding {
            self.collect_marks();
        }
    }

    /// Aranan metnin sayfadaki bütün yerleri
    fn collect_marks(&mut self) {
        let q: Vec<char> = self.find.text.chars().map(fold).collect();
        let Some(d) = self.tab_mut().doc_mut() else { return };
        d.marks.clear();
        d.mark = 0;
        if q.is_empty() {
            return;
        }
        let mut hay: Vec<(char, Point)> = Vec::new();
        let mut last: Option<&Draw> = None;
        for (i, x) in d.page.draws.iter().enumerate() {
            let Item::Text { text, .. } = &x.item else { continue };
            if let Some(l) = last {
                // Satır sonunda bölünen sözcük grupları da bulunsun
                if !joint(l, x).is_empty() && hay.last().is_some_and(|h| h.0 != ' ') {
                    hay.push((' ', (i, 0)));
                }
            }
            hay.extend(text.char_indices().map(|(b, c)| (fold(c), (i, b))));
            last = Some(x);
        }
        let mut i = 0;
        while i + q.len() <= hay.len() {
            if hay[i].0 == q[0] && q.iter().zip(&hay[i..]).all(|(a, b)| *a == b.0) {
                let (_, end) = hay[i + q.len() - 1];
                let Item::Text { text, .. } = &d.page.draws[end.0].item else { break };
                d.marks.push((hay[i].1, (end.0, next(text, end.1))));
                i += q.len();
            } else {
                i += 1;
            }
        }
    }

    fn search(&mut self) {
        self.collect_marks();
        self.dirty = true;
        // Görünen yerden sonraki ilk eşleşme
        let z = self.zoomed();
        let top = self.tab().entry().map_or(0.0, |e| e.scroll.1 as f32 / z);
        let Some(d) = self.tab_mut().doc_mut() else { return };
        d.mark = d.marks.iter().position(|(a, _)| d.page.draws[a.0].r.y >= top).unwrap_or(0);
        self.show_mark();
    }

    fn show_mark(&mut self) {
        self.dirty = true;
        let Some(d) = self.doc() else { return };
        if let Some((a, _)) = d.marks.get(d.mark) {
            let r = d.page.draws[a.0].r;
            self.reveal(r.y, r.bottom());
        }
    }

    pub fn find_next(&mut self, forward: bool) {
        let Some(d) = self.tab_mut().doc_mut() else { return };
        let n = d.marks.len();
        if n > 0 {
            d.mark = if forward { (d.mark + 1) % n } else { (d.mark + n - 1) % n };
        }
        self.show_mark();
    }

    fn open_find(&mut self) {
        let sel = self.doc().and_then(selected_text).filter(|s| !s.contains('\n') && s.len() < 80);
        self.leave_field();
        self.addr.focused = false;
        self.finding = true;
        self.find.focused = true;
        if let Some(s) = sel {
            self.find.set_text(&s);
        }
        self.find.select_all();
        self.search();
    }

    pub fn close_find(&mut self) {
        self.finding = false;
        self.find.focused = false;
        for d in self.tabs.iter_mut().filter_map(|t| t.doc_mut()) {
            d.marks.clear();
        }
        self.dirty = true;
    }

    // ───────────────────────────── Menüler ─────────────────────────────

    fn show_menu(&mut self, items: Vec<MenuItem>, x: i32, y: i32) {
        self.menu = gui::widgets::Menu::new(items);
        self.menu.open_at(x, y, Rect::new(0, 0, self.w, self.h));
        self.dirty = true;
    }

    fn main_menu(&mut self) {
        let zoom = dil!(format!("Yakınlaştırma: %{}" => "Zoom: {}%", (self.zoomed() * 100.0 + 0.5) as i32));
        let items = alloc::vec![
            MenuItem::new(M_NEW, dil!("Yeni sekme", "New tab")).key("Ctrl+T"),
            MenuItem::separator(),
            MenuItem::new(M_BOOKMARKS, dil!("Yer imleri", "Bookmarks")).key("Ctrl+B"),
            MenuItem::new(M_HISTORY, dil!("Geçmiş", "History")).key("Ctrl+H"),
            MenuItem::new(M_DOWNLOADS, dil!("İndirilenler", "Downloads")).key("Ctrl+J"),
            MenuItem::separator(),
            MenuItem::new(M_FIND, dil!("Sayfada bul…", "Find in page…")).key("Ctrl+F"),
            MenuItem::new(M_IN, dil!("Yakınlaştır", "Zoom in")).key("Ctrl++"),
            MenuItem::new(M_OUT, dil!("Uzaklaştır", "Zoom out")).key("Ctrl+-"),
            MenuItem::new(M_FULL, &zoom).key("Ctrl+0"),
            MenuItem::separator(),
            MenuItem::new(M_SAVE, dil!("Sayfayı kaydet…", "Save page…")).key("Ctrl+S"),
            MenuItem::new(M_SOURCE, dil!("Sayfa kaynağı", "Page source")).key("Ctrl+U"),
            MenuItem::new(M_INFO, dil!("Sayfa bilgisi", "Page information")).key("Ctrl+I"),
            MenuItem::new(M_CONSOLE, dil!("Betik konsolu", "Script console")).key("F12"),
            MenuItem::separator(),
            MenuItem::new(M_HELP, dil!("Yardım", "Help")).key("F1"),
        ];
        self.show_menu(items, self.w, crate::TABS_H + crate::BAR_H - 2);
    }

    fn page_menu(&mut self, x: i32, y: i32) {
        self.menu_target = None;
        let hit = self.hit(x, y);
        let mut v = Vec::new();
        let Some(d) = self.doc() else { return };
        let on = |m: MenuItem, ok: bool| if ok { m } else { m.disabled() };
        if let Some(Target::Field(i)) = hit.and_then(|h| h.target)
            && d.fields[i as usize].is_editable_text()
        {
            let i = i as usize;
            if d.caret.is_none_or(|c| c.field != i) {
                self.use_field(i);
            }
            let sel = self.field_selection().is_some();
            v.push(on(MenuItem::new(M_CUT, dil!("Kes", "Cut")).key("Ctrl+X"), sel));
            v.push(on(MenuItem::new(M_COPY, dil!("Kopyala", "Copy")).key("Ctrl+C"), sel));
            v.push(MenuItem::new(M_PASTE, dil!("Yapıştır", "Paste")).key("Ctrl+V"));
            return self.show_menu(v, x, y);
        }
        let link = hit.and_then(|h| if let Some(Target::Link(i)) = h.target { d.links.get(i as usize).cloned().flatten() } else { None });
        let image = hit.and_then(|h| if let Item::Image { url, .. } = &h.item { larp::web::url::Url::parse(url).filter(|u| u.scheme != "svg") } else { None });
        let sel = selected_text(d).is_some();
        let (what, target) = match (link, image) {
            (Some(u), _) => (dil!("Bağlantıyı", "link"), Some(u)),
            (None, Some(u)) => (dil!("Resmi", "image"), Some(u)),
            _ => ("", None),
        };
        if target.is_some() {
            v.push(MenuItem::new(M_LINK_TAB, &dil!(format!("{what} yeni sekmede aç" => "Open {what} in new tab"))));
            v.push(MenuItem::new(M_LINK_SAVE, &dil!(format!("{what} kaydet…" => "Save {what}…"))));
            v.push(MenuItem::new(M_LINK_COPY, dil!("Adresi kopyala", "Copy address")));
            v.push(MenuItem::separator());
        }
        if sel || target.is_none() {
            v.push(on(MenuItem::new(M_COPY, dil!("Kopyala", "Copy")).key("Ctrl+C"), sel));
        }
        if target.is_none() {
            let t = self.tab();
            v.push(MenuItem::new(M_ALL, dil!("Tümünü seç", "Select all")).key("Ctrl+A"));
            v.push(MenuItem::separator());
            v.push(on(MenuItem::new(M_BACK, dil!("Geri", "Back")).key("Alt+←"), t.pos > 0));
            v.push(on(MenuItem::new(M_FORWARD, dil!("İleri", "Forward")).key("Alt+→"), t.pos + 1 < t.hist.len()));
            v.push(MenuItem::new(M_RELOAD, dil!("Yenile", "Refresh")).key("F5"));
            v.push(MenuItem::separator());
        }
        v.push(MenuItem::new(M_SOURCE, dil!("Sayfa kaynağı", "Page source")).key("Ctrl+U"));
        v.push(MenuItem::new(M_INFO, dil!("Sayfa bilgisi", "Page information")).key("Ctrl+I"));
        self.menu_target = target;
        self.show_menu(v, x, y);
    }

    fn command(&mut self, id: u32, ctx: &mut Ctx) {
        self.dirty = true;
        let target = self.menu_target.take();
        match id {
            M_NEW => self.new_tab(None, None, false),
            M_BOOKMARKS => self.open_internal("yerimleri"),
            M_HISTORY => self.open_internal("gecmis"),
            M_DOWNLOADS => self.open_internal("indirilenler"),
            M_HELP => self.open_internal("yardim"),
            M_FIND => self.open_find(),
            M_IN => self.set_zoom(self.zoom + 1),
            M_OUT => self.set_zoom(self.zoom.saturating_sub(1)),
            M_FULL => self.set_zoom(5),
            M_SAVE => self.save_page(),
            M_SOURCE | M_INFO => {
                if let Some(d) = self.doc() {
                    let raw = if id == M_SOURCE { icsayfa::source(d) } else { icsayfa::info(d) };
                    self.open_raw(raw);
                }
            }
            M_CONSOLE => self.open_console(),
            M_BACK => self.travel(true),
            M_FORWARD => self.travel(false),
            M_RELOAD => self.reload(false),
            M_COPY => self.copy(ctx),
            M_CUT => {
                self.copy(ctx);
                self.edit("", "deleteByCut");
            }
            M_PASTE => ctx.actions.push(Action::RequestPaste),
            M_ALL => self.select_all(),
            M_LINK_TAB | M_LINK_COPY | M_LINK_SAVE => {
                let Some(u) = target else { return };
                match id {
                    M_LINK_TAB => self.follow(u, true),
                    M_LINK_COPY => ctx.actions.push(Action::CopyText(u.to_string())),
                    _ => self.download(u),
                }
            }
            _ => {}
        }
    }

    // ───────────────────────────── Pencereler ─────────────────────────────

    fn modal_key(&mut self, ev: &KeyEv, ctx: &mut Ctx) -> bool {
        match &mut self.modal {
            Modal::None => return false,
            Modal::Save(d, _) => {
                let e = d.key(ev, ctx);
                self.dialog(e);
            }
            Modal::Ask(m, _) | Modal::Info(m) => {
                // Esc hiçbir soruda onay sayılmaz (MessageBox son düğmeyi seçerdi)
                if ev.pressed && ev.code == key::ESC {
                    self.modal = Modal::None;
                } else if let Some(i) = m.key(ev) {
                    self.answer(i);
                }
            }
            Modal::Pick(l, i) => {
                let i = *i;
                match (ev.code, l.key(ev)) {
                    (key::ESC, _) => self.modal = Modal::None,
                    (key::SPACE, _) => {
                        if let Some(k) = l.selected {
                            self.choose(i, k, true);
                        }
                    }
                    (_, ListEvent::Activate(k)) => self.choose(i, k, false),
                    _ => {
                        // Yazılan harfle başlayan sonraki seçenek
                        if let Some(c) = ev.ch.filter(|c| c.is_alphanumeric()).map(fold) {
                            let n = l.items.len();
                            let from = l.selected.map_or(0, |s| s + 1);
                            if let Some(k) = (0..n).map(|k| (from + k) % n).find(|&k| l.items[k].text.chars().next().map(fold) == Some(c)) {
                                l.select(Some(k));
                            }
                        }
                    }
                }
            }
        }
        self.dirty = true;
        true
    }

    fn dialog(&mut self, e: DialogEvent) {
        match e {
            DialogEvent::None => return,
            DialogEvent::Redraw => {}
            DialogEvent::Cancel => self.modal = Modal::None,
            DialogEvent::Done(p) => {
                if let Modal::Save(_, data) = core::mem::replace(&mut self.modal, Modal::None) {
                    if larp::fs::exists(&p) {
                        let text = dil!(format!("{p} zaten var. Üzerine yazılsın mı?" => "{p} already exists. Overwrite it?"));
                        self.modal = Modal::Ask(MessageBox::new(dil!("Dosya var", "File exists"), &text, &[dil!("Üzerine yaz", "Overwrite"), dil!("Vazgeç", "Cancel")]), After::Overwrite(p, data));
                    } else {
                        self.write_download(&p, &data);
                    }
                }
            }
        }
        self.dirty = true;
    }

    fn answer(&mut self, i: usize) {
        self.dirty = true;
        if let Modal::Ask(_, after) = core::mem::replace(&mut self.modal, Modal::None) {
            match after {
                After::Submit(s) if i == 1 => self.send_form(s),
                After::Overwrite(p, data) if i == 0 => self.write_download(&p, &data),
                After::Reload if i == 0 => self.reload(true),
                _ => {}
            }
        }
    }

    fn modal_mouse(&mut self, ev: &MouseEv) -> bool {
        match &mut self.modal {
            Modal::None => return false,
            Modal::Save(d, _) => {
                let e = d.mouse(ev);
                self.dialog(e);
            }
            Modal::Ask(m, _) | Modal::Info(m) => {
                if let Some(i) = m.mouse(ev) {
                    self.answer(i);
                }
                self.dirty = true;
            }
            Modal::Pick(l, i) => {
                let i = *i;
                let inside = l.rect.contains(ev.x, ev.y);
                match l.mouse(ev) {
                    _ if ev.kind == MouseKind::Down && !inside => self.modal = Modal::None,
                    ListEvent::Select(k) | ListEvent::Activate(k) => self.choose(i, k, true),
                    ListEvent::None => return true,
                    ListEvent::Redraw => {}
                }
                self.dirty = true;
            }
        }
        true
    }

    // ───────────────────────────── Fare ─────────────────────────────

    pub fn on_mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if self.modal_mouse(ev) {
            return;
        }
        if self.menu.open {
            match self.menu.mouse(ev) {
                MenuEvent::Chosen(id) => self.command(id, ctx),
                MenuEvent::None => {}
                _ => self.dirty = true,
            }
            return;
        }
        if let Some(l) = &mut self.suggest {
            let inside = l.rect.contains(ev.x, ev.y);
            match l.mouse(ev) {
                ListEvent::Select(i) | ListEvent::Activate(i) => {
                    let u = self.suggested[i].clone();
                    return self.go(&u);
                }
                ListEvent::Redraw => self.dirty = true,
                ListEvent::None => {}
            }
            if inside {
                return;
            }
        }
        let was = self.bar.pos;
        if self.drag == Drag::None && self.bar.mouse(ev) {
            self.dirty = true;
            if self.bar.pos != was {
                let d = self.bar.pos - was;
                self.scroll_by(0, d);
            }
            return;
        }
        if self.bar.dragging() {
            return;
        }
        let spot = self.spot(ev.x, ev.y);
        if spot != self.hover {
            self.hover = spot;
            self.dirty = true;
        }
        let was = self.addr.focused;
        match self.addr.mouse(ev) {
            InputEvent::None => {}
            _ => {
                self.dirty = true;
                if self.addr.focused {
                    self.leave_field();
                    self.find.focused = false;
                    if !was {
                        self.addr.select_all();
                    }
                } else {
                    self.suggest = None;
                    self.show_address();
                }
            }
        }
        if self.finding && self.find.mouse(ev) != InputEvent::None {
            self.dirty = true;
            if self.find.focused {
                self.leave_field();
            }
        }
        if ev.kind == MouseKind::Down
            && let Some(s) = spot
        {
            return self.press_spot(s, ev, ctx);
        }
        self.page_mouse(ev, ctx);
        // Yazı seçerken ve alan içinde sürüklerken altındaki öğe değişmez
        if matches!(self.drag, Drag::None | Drag::Press(_)) {
            self.under = self.node_at(ev.x, ev.y).unwrap_or(NONE);
        }
        match ev.kind {
            MouseKind::Down => (self.held, self.ring) = (if ev.button == 1 { self.under } else { NONE }, false),
            MouseKind::Up => self.held = NONE,
            _ => {}
        }
        self.sense();
    }

    /// `:hover`, `:active` ve `:focus` durumlarını sayfaya bildirir.
    pub fn sense(&mut self) {
        let (hover, active, ring) = (self.under, self.held, self.ring);
        let Some(d) = self.tab_mut().doc_mut() else { return };
        let script = d.script.as_ref().and_then(|s| s.state().focus);
        let (focus, typing) = (d.focus_node().or(script).unwrap_or(NONE), d.caret.is_some());
        let old = d.tree.states;
        // Çıpa yalnızca adres değişince aranır
        let target = if d.targeted != d.url.fragment {
            d.targeted = d.url.fragment.clone();
            d.target()
        } else {
            old.target
        };
        if d.set_states(States { hover, active, focus, ring: ring || typing, target }) {
            self.relayout();
        }
    }

    fn press_spot(&mut self, s: Spot, ev: &MouseEv, ctx: &mut Ctx) {
        if ev.button == 4 {
            if let Spot::Tab(i) | Spot::CloseTab(i) = s {
                self.close_tab(i, ctx);
            }
            return;
        }
        if ev.button != 1 {
            return;
        }
        match s {
            Spot::Tab(i) => self.switch(i),
            Spot::CloseTab(i) => self.close_tab(i, ctx),
            Spot::NewTab => self.new_tab(None, None, false),
            Spot::Back => self.travel(true),
            Spot::Forward => self.travel(false),
            Spot::Reload => {
                if self.tab().load.is_some() {
                    self.tab_mut().stop();
                    self.show_address();
                } else {
                    self.reload(false);
                }
            }
            Spot::Home => self.go_home(),
            Spot::Star => self.toggle_bookmark(),
            Spot::Menu => self.main_menu(),
            Spot::FindPrev => self.find_next(false),
            Spot::FindNext => self.find_next(true),
            Spot::FindClose => self.close_find(),
        }
        self.dirty = true;
    }

    fn page_mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        let inside = self.area().contains(ev.x, ev.y);
        match ev.kind {
            MouseKind::Wheel(n) if inside => {
                if self.mods & larp::fb::input_mods::CTRL != 0 {
                    return self.set_zoom(if n < 0 { self.zoom + 1 } else { self.zoom.saturating_sub(1) });
                }
                let i = crate::betik::Input { delta: (0.0, (n * WHEEL) as f32 / self.zoomed()), ..self.mouse_input(ev) };
                if self.fire("wheel", self.node_at(ev.x, ev.y), &i) {
                    self.wheel(ev.x, ev.y, n * WHEEL);
                }
            }
            MouseKind::Move => {
                self.point(ev);
                self.track(ev, inside);
            }
            MouseKind::Down if inside && !self.waiting() => {
                let node = self.node_at(ev.x, ev.y);
                self.pressed = node.map(|n| (n, ev.button, ev.double));
                let i = self.mouse_input(ev);
                let go = self.fire("mousedown", node, &i);
                let target = self.hit(ev.x, ev.y).and_then(|h| h.target);
                match ev.button {
                    1 if go => {
                        self.press(ev, target);
                        if self.scripted(self.cur) {
                            self.press_focus(node);
                        }
                    }
                    2 if self.fire("contextmenu", node, &i) => self.page_menu(ev.x, ev.y),
                    4 if go => {
                        if let Some(t @ Target::Link(_)) = target {
                            self.activate(t, true, ctx);
                        }
                    }
                    _ => {}
                }
            }
            MouseKind::Up => {
                let drag = core::mem::replace(&mut self.drag, Drag::None);
                let pressed = self.pressed.take();
                if self.scripted(self.cur) {
                    let Some((from, button, double)) = pressed else { return };
                    let n = self.node_at(ev.x, ev.y);
                    let i = crate::betik::Input { detail: if double { 2.0 } else { 1.0 }, ..self.mouse_input(ev) };
                    self.fire("mouseup", Some(n.unwrap_or(from)), &i);
                    // Basılan ve bırakılan yerin ortak atası tıklanmış sayılır
                    let Some(to) = n.and_then(|n| self.common(from, n)) else { return };
                    match button {
                        1 => {
                            self.click(to, &i, ctx);
                            if double {
                                self.fire("dblclick", Some(to), &i);
                            }
                        }
                        4 => drop(self.fire("auxclick", Some(to), &i)),
                        _ => {}
                    }
                    return;
                }
                if let Drag::Press(t) = drag
                    && inside
                    && self.hit(ev.x, ev.y).and_then(|h| h.target) == Some(t)
                {
                    self.activate(t, self.mods & larp::fb::input_mods::CTRL != 0, ctx);
                }
            }
            _ => {}
        }
    }

    fn press(&mut self, ev: &MouseEv, target: Option<Target>) {
        self.dirty = true;
        if let Some(d) = self.tab_mut().doc_mut() {
            d.selection = None;
            d.focus = None;
        }
        if let Some(Target::Field(i)) = target {
            let i = i as usize;
            let on_field = matches!(self.hit(ev.x, ev.y).map(|h| &h.item), Some(Item::Field { .. }));
            let Some(f) = self.doc().and_then(|d| d.fields.get(i)) else { return };
            if f.is_editable_text() && !f.disabled {
                let at = if on_field { self.field_index(i, ev.x, ev.y) } else { f.value.len() };
                let (a, b) = if ev.double && f.kind != FieldKind::Password { word(&f.value, at) } else { (at, at) };
                self.focus_field(i, b, a);
                self.drag = Drag::Field;
                return;
            }
        }
        self.leave_field();
        if let Some(t) = target {
            self.drag = Drag::Press(t);
            return;
        }
        if let Some(p) = self.text_at(ev.x, ev.y) {
            let Some(d) = self.tab_mut().doc_mut() else { return };
            let Item::Text { text, .. } = &d.page.draws[p.0].item else { return };
            let (a, b) = if ev.double { word(text, p.1) } else { (p.1, p.1) };
            d.selection = Some(((p.0, a), (p.0, b)));
            self.anchor = (p.0, a);
            self.drag = Drag::Text;
        }
    }

    fn track(&mut self, ev: &MouseEv, inside: bool) {
        match self.drag {
            Drag::Text => {
                let a = self.area();
                // Kenarın dışına çekilince sayfa kayar
                if ev.y < a.y {
                    self.scroll_by(0, (ev.y - a.y).max(-LINE));
                } else if ev.y >= a.bottom() {
                    self.scroll_by(0, (ev.y - a.bottom()).clamp(4, LINE));
                }
                if let Some(p) = self.text_at(ev.x, ev.y) {
                    let from = self.anchor;
                    if let Some(d) = self.tab_mut().doc_mut() {
                        d.selection = Some((from.min(p), from.max(p)));
                    }
                    self.dirty = true;
                }
            }
            Drag::Field => {
                if let Some(c) = self.doc().and_then(|d| d.caret) {
                    let at = self.field_index(c.field, ev.x, ev.y);
                    self.focus_field(c.field, at, c.anchor);
                }
            }
            _ => {
                let hint = if inside { self.hit(ev.x, ev.y).and_then(|h| h.target).map(|t| self.describe(t)).unwrap_or_default() } else { String::new() };
                if hint != self.hint {
                    self.hint = hint;
                    self.dirty = true;
                }
            }
        }
    }

    /// Üzerinde durulan öğenin durum satırındaki açıklaması
    fn describe(&self, t: Target) -> String {
        match t {
            Target::Link(i) => match self.doc().and_then(|d| d.links.get(i as usize)) {
                Some(Some(u)) if u.scheme == SCHEME => String::new(),
                Some(Some(u)) => u.to_string(),
                _ => dil!("geçersiz adres", "invalid address").to_string(),
            },
            _ => String::new(),
        }
    }

    /// Tekerlek: önce altındaki kaydırılabilir kutu, sonra sayfa
    fn wheel(&mut self, x: i32, y: i32, dy: i32) {
        let shift = self.mods & larp::fb::input_mods::SHIFT != 0;
        let z = self.zoomed();
        if let Some(h) = self.hit(x, y) {
            let mut l = h.layer;
            let field = if let Item::Field { index, .. } = &h.item { Some(*index as usize) } else { None };
            if let Some(i) = field
                && self.wheel_field(i, dy)
            {
                return;
            }
            let Some(d) = self.tab_mut().doc_mut() else { return };
            while l != 0 {
                let (node, max, up) = (d.page.layers[l].node, d.page.layers[l].scroll, d.page.layers[l].parent);
                let old = d.layer_scroll.get(&node).copied().unwrap_or((0.0, 0.0));
                let step = dy as f32 / z;
                let to = if shift { ((old.0 + step).clamp(0.0, max.0.max(0.0)), old.1) } else { (old.0, (old.1 + step).clamp(0.0, max.1.max(0.0))) };
                if to != old {
                    d.layer_scroll.insert(node, to);
                    self.painted = None;
                    self.dirty = true;
                    self.with_script(self.cur, |s| s.scrolled(Some(node)));
                    return;
                }
                l = up;
            }
        }
        if shift { self.scroll_by(dy, 0) } else { self.scroll_by(0, dy) }
    }

    fn wheel_field(&mut self, i: usize, dy: i32) -> bool {
        let is_area = |f: &Field| f.kind == FieldKind::TextArea;
        if !self.doc().is_some_and(|d| is_area(&d.fields[i])) {
            return false;
        }
        let Some((r, lay)) = self.field_layout(i) else { return false };
        let Some(d) = self.tab_mut().doc_mut() else { return false };
        let old = d.field_scroll.get(&i).copied().unwrap_or(0);
        let to = (old + dy).clamp(0, (lay.height() - r.h).max(0));
        d.field_scroll.insert(i, to);
        self.dirty |= to != old;
        to != old
    }

    /// Yanıp sönen imleç, ilerleme çizgisi, süresi dolan ileti
    pub fn animate(&mut self) {
        let now = time::uptime_ms();
        if self.waiting() {
            self.was_waiting = true;
        } else if core::mem::take(&mut self.was_waiting) {
            self.dirty = true;
        }
        if self.tab().load.is_some() {
            self.dirty = true;
        }
        if self.notice.1 != 0 && now >= self.notice.1 {
            self.notice = (String::new(), 0);
            self.dirty = true;
        }
        let Some(i) = self.doc().and_then(|d| d.caret).map(|c| c.field) else { return };
        if now - self.blinked < 500 {
            return;
        }
        self.blinked = now;
        let r = self.field_layout(i).map(|f| f.0);
        if let Some(c) = self.tab_mut().doc_mut().and_then(|d| d.caret.as_mut()) {
            c.on = !c.on;
        }
        self.dirty_rect = match (self.dirty_rect, r) {
            (Some(a), Some(b)) => Some(a.union(&b)),
            (a, b) => a.or(b),
        };
    }
}
