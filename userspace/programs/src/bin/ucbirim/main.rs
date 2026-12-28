//! Terminal penceresi: sözde terminal + VT öykünücüsü + /bin/lsh.

#![no_std]
#![no_main]

extern crate alloc;

mod vt;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::fs::File;
use larp::process::{self, Command};

use gui::app::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use gui::widgets::{Menu, MenuEvent, MenuItem};
use gui::gfx::{Canvas, Font, Rect, mix};
use gui::icons::Icon;
use gui::theme::*;
use crate::vt::{Cell, Vt};

const PAD: i32 = 6;
const LINE_H: i32 = 18;

pub struct Terminal {
    vt: Vt,
    master: Option<File>,
    pid: u64,
    title: String,
    hold: bool,
    exited: Option<i32>,
    focused: bool,
    cursor_drawn: Option<(usize, usize)>,
    cw: i32,
    w: i32,
    h: i32,
    view_drawn: usize,
    /// Seçim: (mutlak satır, sütun) çapası ve ucu
    sel: Option<((usize, usize), (usize, usize))>,
    selecting: bool,
    menu: Menu,
    menu_drawn: bool,
}

const M_COPY: u32 = 1;
const M_PASTE: u32 = 2;
const M_ALL: u32 = 3;

impl Terminal {
    /// `cmd` verilirse `lsh -c cmd` çalıştırılır, yoksa etkileşimli kabuk.
    pub fn new(cmd: Option<String>, title: String, hold: bool) -> Terminal {
        let mut t = Terminal {
            vt: Vt::new(80, 24),
            master: None,
            pid: 0,
            title,
            hold,
            exited: None,
            focused: true,
            cursor_drawn: None,
            cw: Font::Mono.char_w(),
            w: 0,
            h: 0,
            view_drawn: 0,
            sel: None,
            selecting: false,
            menu: Menu::new(alloc::vec![]),
            menu_drawn: false,
        };
        match t.spawn(cmd.as_deref()) {
            Ok(()) => {}
            Err(e) => {
                let msg = dil!(alloc::format!("\x1b[31mKabuk başlatılamadı: {}\x1b[0m\n" => "\x1b[31mCould not start the shell: {}\x1b[0m\n", e.describe()));
                t.vt.feed(msg.as_bytes());
                t.exited = Some(-1);
                t.hold = true;
            }
        }
        t
    }

    fn spawn(&mut self, cmd: Option<&str>) -> larp::Result<()> {
        let (master, slave) = larp::tty::openpty()?;
        larp::tty::set_size(master.fd(), self.vt.cols, self.vt.rows)?;
        let mut c = Command::new("/bin/lsh");
        if let Some(cmd) = cmd {
            c.arg("-c").arg(cmd);
        }
        c.fd(0, slave.fd()).fd(1, slave.fd()).fd(2, slave.fd());
        let child = c.spawn()?;
        drop(slave); // uç artık yalnızca çocukta açık
        self.pid = child.pid;
        self.master = Some(master);
        Ok(())
    }

    fn send(&mut self, data: &[u8]) {
        if let Some(m) = &self.master {
            let _ = m.write_all(data);
        }
    }

    fn grid_size(&self) -> (usize, usize) {
        let cols = ((self.w - 2 * PAD) / self.cw).max(10) as usize;
        let rows = ((self.h - 2 * PAD) / LINE_H).max(3) as usize;
        (cols, rows)
    }

    fn child_exited(&mut self, ctx: &mut Ctx) {
        self.master = None;
        // Uç kapandı: çocuk bitti ya da bitmek üzere.
        let mut code = None;
        for _ in 0..50 {
            if let Ok(Some((_, c))) = process::try_wait(self.pid) {
                code = Some(c);
                break;
            }
            larp::time::sleep_ms(2);
        }
        if code.is_none() {
            let _ = process::kill(self.pid);
            reap_later(self.pid);
        }
        let code = code.unwrap_or(-1);
        self.exited = Some(code);
        if self.hold {
            let msg = dil!(alloc::format!(
                "\n\x1b[90m[program bitti (çıkış kodu {code}) — kapatmak için bir tuşa basın]\x1b[0m" => "\n\x1b[90m[program finished (exit code {code}) — press a key to close]\x1b[0m"
            ));
            self.vt.feed(msg.as_bytes());
        } else {
            ctx.actions.push(Action::Close);
        }
    }

    /// Fare konumundaki hücre (mutlak satır, sütun)
    fn cell_at(&self, x: i32, y: i32) -> (usize, usize) {
        let r = ((y - PAD) / LINE_H).clamp(0, self.vt.rows as i32 - 1) as usize;
        let c = ((x - PAD + self.cw / 2) / self.cw).clamp(0, self.vt.cols as i32) as usize;
        (self.vt.abs_of_row(r), c)
    }

    /// Sıralı seçim aralığı: [başlangıç, bitiş)
    fn sel_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = self.sel?;
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        (s != e).then_some((s, e))
    }

    fn selected(&self, abs: usize, col: usize) -> bool {
        match self.sel_range() {
            Some((s, e)) => (abs, col) >= s && (abs, col) < e,
            None => false,
        }
    }

    fn line_text(&self, abs: usize, from: usize, to: usize) -> String {
        let mut s = String::new();
        if let Some(line) = self.vt.line_abs(abs) {
            for cell in line.iter().take(to.min(line.len())).skip(from) {
                s.push(cell.ch);
            }
        }
        String::from(s.trim_end())
    }

    fn selection_text(&self) -> Option<String> {
        let ((sa, sc), (ea, ec)) = self.sel_range()?;
        let mut out = String::new();
        for abs in sa..=ea {
            let from = if abs == sa { sc } else { 0 };
            let to = if abs == ea { ec } else { usize::MAX };
            out.push_str(&self.line_text(abs, from, to));
            if abs != ea {
                out.push('\n');
            }
        }
        Some(out)
    }

    fn screen_text(&self) -> String {
        let mut lines: Vec<String> = (0..self.vt.rows).map(|r| self.line_text(self.vt.abs_of_row(r), 0, usize::MAX)).collect();
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    fn copy(&mut self, ctx: &mut Ctx) {
        let text = self.selection_text().unwrap_or_else(|| self.screen_text());
        ctx.actions.push(Action::CopyText(text));
    }

    fn select_word(&mut self, abs: usize, col: usize) {
        let Some(line) = self.vt.line_abs(abs) else { return };
        let is_word = |c: char| !c.is_whitespace() && !"\"'()[]{}<>|;,`".contains(c);
        let col = col.min(line.len().saturating_sub(1));
        if !line.get(col).is_some_and(|c| is_word(c.ch)) {
            return;
        }
        let mut s = col;
        while s > 0 && is_word(line[s - 1].ch) {
            s -= 1;
        }
        let mut e = col;
        while e < line.len() && is_word(line[e].ch) {
            e += 1;
        }
        self.sel = Some(((abs, s), (abs, e)));
    }

    fn clear_sel(&mut self) {
        if self.sel.take().is_some() {
            self.vt.mark_all();
        }
    }

    fn draw_row(&self, c: &mut Canvas, r: usize, cursor: Option<usize>) {
        let y = PAD + r as i32 * LINE_H;
        let row = self.vt.display_row(r);
        let abs = self.vt.abs_of_row(r);
        let any_sel = self.sel_range().is_some_and(|((sa, _), (ea, _))| abs >= sa && abs <= ea);
        // Sağdaki boşluk da arka plan rengiyle
        c.fill(Rect::new(0, y, self.w, LINE_H), TERM_BG);
        for col in 0..self.vt.cols {
            let cell = row.get(col).copied().unwrap_or(Cell::BLANK);
            let x = PAD + col as i32 * self.cw;
            let (mut fg, mut bg) = (cell.fg, cell.bg);
            if cell.attr & vt::REVERSE != 0 {
                core::mem::swap(&mut fg, &mut bg);
            }
            if cell.attr & vt::DIM != 0 {
                fg = mix(fg, bg, 110);
            }
            if any_sel && self.selected(abs, col) {
                bg = SELECTION;
                fg = WHITE;
            }
            let is_cursor = cursor == Some(col);
            if is_cursor && self.focused {
                core::mem::swap(&mut fg, &mut bg);
                if fg == bg {
                    bg = TERM_FG;
                    fg = TERM_BG;
                }
            }
            if bg != TERM_BG {
                c.fill(Rect::new(x, y, self.cw, LINE_H), bg);
            }
            if cell.ch != ' ' {
                let font = if cell.attr & vt::BOLD != 0 { Font::MonoBold } else { Font::Mono };
                c.glyph(x, y + 1, cell.ch, fg, font);
            }
            if cell.attr & vt::UNDERLINE != 0 {
                c.fill(Rect::new(x, y + LINE_H - 2, self.cw, 1), fg);
            }
            if is_cursor && !self.focused {
                c.outline(Rect::new(x, y, self.cw, LINE_H), ACCENT);
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.master.is_some() && self.exited.is_none() && self.pid != 0 {
            let _ = process::kill(self.pid);
            reap_later(self.pid);
        }
    }
}

impl App for Terminal {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn icon(&self) -> Icon {
        Icon::Terminal
    }

    fn initial_size(&self) -> (i32, i32) {
        (80 * self.cw + 2 * PAD, 24 * LINE_H + 2 * PAD)
    }

    fn min_size(&self) -> (i32, i32) {
        (20 * self.cw + 2 * PAD, 4 * LINE_H + 2 * PAD)
    }

    fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        let (cols, rows) = self.grid_size();
        if cols != self.vt.cols || rows != self.vt.rows {
            self.vt.resize(cols, rows);
            if let Some(m) = &self.master {
                let _ = larp::tty::set_size(m.fd(), cols, rows);
            }
        }
        self.cursor_drawn = None;
    }

    fn paint(&mut self, c: &mut Canvas, focused: bool, full: bool) -> Option<Rect> {
        self.focused = focused;
        if full {
            c.fill(c.bounds(), TERM_BG);
            self.vt.mark_all();
        }
        if self.view_drawn != self.vt.view {
            self.vt.mark_all();
        }
        let cursor = if self.vt.cursor_visible && self.vt.view == 0 && self.exited.is_none() {
            Some((self.vt.col.min(self.vt.cols - 1), self.vt.row))
        } else {
            None
        };
        if cursor != self.cursor_drawn {
            if let Some((_, r)) = self.cursor_drawn
                && r < self.vt.rows
            {
                self.vt.dirty[r] = true;
            }
            if let Some((_, r)) = cursor {
                self.vt.dirty[r] = true;
            }
            self.cursor_drawn = cursor;
        }
        let mut dmg: Option<Rect> = if full { Some(c.bounds()) } else { None };
        for r in 0..self.vt.rows {
            if !self.vt.dirty[r] {
                continue;
            }
            self.vt.dirty[r] = false;
            let cur_col = cursor.filter(|&(_, cr)| cr == r).map(|(cc, _)| cc);
            self.draw_row(c, r, cur_col);
            let rr = Rect::new(0, PAD + r as i32 * LINE_H, self.w, LINE_H);
            dmg = Some(dmg.map_or(rr, |d| d.union(&rr)));
        }
        if self.menu.open || self.menu_drawn {
            // Menü açıkken ya da yeni kapandığında her şeyi yeniden çiz
            if !self.menu.open {
                self.menu_drawn = false;
                self.vt.mark_all();
                for r in 0..self.vt.rows {
                    self.vt.dirty[r] = false;
                    let cur_col = cursor.filter(|&(_, cr)| cr == r).map(|(cc, _)| cc);
                    self.draw_row(c, r, cur_col);
                }
            } else {
                self.menu_drawn = true;
                self.menu.paint(c);
            }
            dmg = Some(c.bounds());
        }
        if self.view_drawn != self.vt.view || (full && self.vt.view > 0) {
            self.view_drawn = self.vt.view;
            if self.vt.view > 0 {
                // Geri kaydırma göstergesi
                let total = (self.vt.scrollback.len() + self.vt.rows) as i32;
                let track = self.h - 2 * PAD;
                let bar_h = (track * self.vt.rows as i32 / total).max(20);
                let pos = (self.vt.scrollback.len() - self.vt.view) as i32;
                let y = PAD + (track - bar_h) * pos / (total - self.vt.rows as i32).max(1);
                c.round_rect(Rect::new(self.w - 5, y, 3, bar_h), 1, MUTED);
            }
            dmg = Some(c.bounds());
        }
        dmg
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        if self.exited.is_some() {
            if self.hold {
                ctx.actions.push(Action::Close);
            }
            return;
        }
        if self.menu.open {
            if let MenuEvent::Chosen(id) = self.menu.key(ev) {
                self.command(id, ctx);
            }
            self.vt.mark_all();
            return;
        }
        if ev.ctrl() && ev.shift() {
            match ev.code {
                0x2E => {
                    self.copy(ctx);
                    return;
                }
                0x2F => {
                    ctx.actions.push(Action::RequestPaste);
                    return;
                }
                0x1E => {
                    self.command(M_ALL, ctx);
                    return;
                }
                _ => {}
            }
        }
        if ev.shift() && ev.code == key::INSERT {
            ctx.actions.push(Action::RequestPaste);
            return;
        }
        if ev.shift() && (ev.code == key::PAGE_UP || ev.code == key::PAGE_DOWN) {
            let step = (self.vt.rows / 2) as isize;
            self.vt.scroll_view(if ev.code == key::PAGE_UP { step } else { -step });
            return;
        }
        let seq: &[u8] = match ev.code {
            key::UP => b"\x1b[A",
            key::DOWN => b"\x1b[B",
            key::RIGHT => b"\x1b[C",
            key::LEFT => b"\x1b[D",
            key::HOME => b"\x1b[H",
            key::END => b"\x1b[F",
            key::DELETE => b"\x1b[3~",
            key::INSERT => b"\x1b[2~",
            key::PAGE_UP => b"\x1b[5~",
            key::PAGE_DOWN => b"\x1b[6~",
            0x3B => b"\x1bOP",
            0x3C => b"\x1bOQ",
            0x3D => b"\x1bOR",
            0x3E => b"\x1bOS",
            _ => b"",
        };
        let mut out: Vec<u8> = Vec::new();
        if !seq.is_empty() {
            out.extend_from_slice(seq);
        } else if let Some(ch) = ev.ch {
            let mut b = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut b).as_bytes());
        }
        if !out.is_empty() {
            self.clear_sel();
            if self.vt.view > 0 {
                self.vt.view = 0;
                self.vt.mark_all();
            }
            self.send(&out);
        }
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        if self.menu.open {
            match self.menu.mouse(ev) {
                MenuEvent::Chosen(id) => self.command(id, ctx),
                MenuEvent::None => return,
                _ => {}
            }
            self.vt.mark_all();
            return;
        }
        match ev.kind {
            MouseKind::Wheel(d) => self.vt.scroll_view(-(d as isize) * 3),
            MouseKind::Down if ev.button == 1 => {
                let p = self.cell_at(ev.x, ev.y);
                self.clear_sel();
                if ev.double {
                    self.select_word(p.0, p.1);
                    self.selecting = false;
                } else {
                    self.sel = Some((p, p));
                    self.selecting = true;
                }
                self.vt.mark_all();
            }
            MouseKind::Move if self.selecting => {
                // Kenara sürüklenince geçmişte kaydır
                if ev.y < PAD {
                    self.vt.scroll_view(1);
                } else if ev.y > self.h - PAD {
                    self.vt.scroll_view(-1);
                }
                let p = self.cell_at(ev.x, ev.y);
                if let Some((a, b)) = self.sel
                    && b != p
                {
                    self.sel = Some((a, p));
                    self.vt.mark_all();
                }
            }
            MouseKind::Up if ev.button == 1 => {
                self.selecting = false;
                if self.sel_range().is_none() && !ev.double {
                    self.sel = None;
                }
            }
            // Orta düğme: yapıştır
            MouseKind::Down if ev.button == 4 => ctx.actions.push(Action::RequestPaste),
            MouseKind::Down if ev.button == 2 => {
                let mut copy = MenuItem::new(M_COPY, dil!("Kopyala", "Copy")).key("Ctrl+Shift+C");
                if self.sel_range().is_none() {
                    copy = MenuItem::new(M_COPY, dil!("Ekranı kopyala", "Copy screen")).key("Ctrl+Shift+C");
                }
                self.menu = Menu::new(alloc::vec![
                    copy,
                    MenuItem::new(M_PASTE, dil!("Yapıştır", "Paste")).key("Ctrl+Shift+V"),
                    MenuItem::separator(),
                    MenuItem::new(M_ALL, dil!("Tümünü seç", "Select all")).key("Ctrl+Shift+A"),
                ]);
                self.menu.open_at(ev.x, ev.y, Rect::new(0, 0, self.w, self.h));
                self.vt.mark_all();
            }
            _ => {}
        }
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        if self.exited.is_some() || text.is_empty() {
            return;
        }
        // Satır sonları Enter olarak gider
        let data: String = text.replace("\r\n", "\r").replace('\n', "\r");
        self.clear_sel();
        if self.vt.view > 0 {
            self.vt.view = 0;
            self.vt.mark_all();
        }
        self.send(data.as_bytes());
    }

    fn dropped(&mut self, _x: i32, _y: i32, kind: &str, data: &str, _ctx: &mut Ctx) {
        if kind != "dosya" || self.exited.is_some() {
            return;
        }
        // Bırakılan dosya yollarını tırnaklı olarak yaz
        let mut s = String::new();
        for p in data.lines().filter(|l| !l.is_empty()) {
            s.push_str(&quote(p));
            s.push(' ');
        }
        self.send(s.as_bytes());
    }

    fn poll_fd(&self) -> Option<usize> {
        self.master.as_ref().map(|m| m.fd())
    }

    fn readable(&mut self, ctx: &mut Ctx) {
        let Some(m) = &self.master else { return };
        let mut buf = [0u8; 8192];
        match m.read(&mut buf) {
            Ok(0) => self.child_exited(ctx),
            Ok(n) => {
                self.vt.feed(&buf[..n]);
                if !self.vt.responses.is_empty() {
                    let r = core::mem::take(&mut self.vt.responses);
                    self.send(&r);
                }
            }
            Err(_) => {}
        }
    }

    fn focus_changed(&mut self, focused: bool) {
        self.focused = focused;
        self.cursor_drawn = None;
        if let Some((_, r)) = self.cursor_drawn {
            self.vt.dirty[r] = true;
        }
        self.vt.dirty[self.vt.row.min(self.vt.rows - 1)] = true;
    }
}

impl Terminal {
    fn command(&mut self, id: u32, ctx: &mut Ctx) {
        match id {
            M_COPY => self.copy(ctx),
            M_PASTE => ctx.actions.push(Action::RequestPaste),
            M_ALL => {
                let first = self.vt.dropped;
                let mut last = self.vt.abs_of_row(0) + self.vt.view.min(self.vt.scrollback.len()) + self.vt.rows - 1;
                while last > first && self.line_text(last, 0, usize::MAX).is_empty() {
                    last -= 1;
                }
                self.sel = Some(((first, 0), (last, self.vt.cols)));
                self.vt.mark_all();
            }
            _ => {}
        }
    }
}

/// Kabuk için alıntı (gerekmiyorsa olduğu gibi)
fn quote(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-+=:,".contains(&b)) {
        return String::from(s);
    }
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

larp::main!(main);

/// Pencere kapanırken sonlandırılan çocuk süreç: bu süreç de bitince
/// init toplar.
fn reap_later(_pid: u64) {}

fn main() -> i32 {
    let args = larp::env::args();
    let mut title = String::from("Terminal");
    let mut hold = false;
    let mut cmd: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i] {
            "-t" if i + 1 < args.len() => {
                title = String::from(args[i + 1]);
                i += 1;
            }
            "-k" => hold = true,
            "-h" | "--help" => {
                dil!(larp::println!("kullanım: ucbirim [-t BAŞLIK] [-k] [-- KOMUT ...]\n  -k  komut bitince pencere açık kalsın" => "usage: ucbirim [-t TITLE] [-k] [-- COMMAND ...]\n  -k  keep the window open when the command ends"));
                return 0;
            }
            "--" => {
                cmd = Some(args[i + 1..].join(" "));
                break;
            }
            a => {
                cmd = Some(args[i..].join(" "));
                let _ = a;
                break;
            }
        }
        i += 1;
    }
    gui::client::run(Terminal::new(cmd.filter(|c| !c.is_empty()), title, hold))
}
