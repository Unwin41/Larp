//! Terminal penceresi: sözde terminal + VT öykünücüsü + /bin/lsh.

use alloc::string::String;
use alloc::vec::Vec;

use larp::fs::File;
use larp::process::{self, Command};

use super::{Action, App, Ctx, KeyEv, MouseEv, MouseKind, key};
use crate::gfx::{Canvas, Font, Rect, mix};
use crate::icons::Icon;
use crate::theme::*;
use crate::vt::{self, Cell, Vt};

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
    /// Fareyle seçim: (sabit uç, hareketli uç) ekran (satır, sütun) olarak
    sel: Option<((usize, usize), (usize, usize))>,
    selecting: bool,
}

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
            cw: Font::Regular.char_w(),
            w: 0,
            h: 0,
            view_drawn: 0,
            sel: None,
            selecting: false,
        };
        match t.spawn(cmd.as_deref()) {
            Ok(()) => {}
            Err(e) => {
                let msg = alloc::format!("\x1b[31mKabuk başlatılamadı: {}\x1b[0m\n", e.describe());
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
            crate::reap_later(self.pid);
        }
        let code = code.unwrap_or(-1);
        self.exited = Some(code);
        if self.hold {
            let msg = alloc::format!(
                "\n\x1b[90m[program bitti (çıkış kodu {code}) — kapatmak için bir tuşa basın]\x1b[0m"
            );
            self.vt.feed(msg.as_bytes());
        } else {
            ctx.actions.push(Action::Close);
        }
    }

    /// Sıralı seçim aralığı
    fn sel_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = self.sel?;
        if a == b {
            return None;
        }
        Some(if a < b { (a, b) } else { (b, a) })
    }

    fn selected_text(&self) -> Option<String> {
        let (s, e) = self.sel_range()?;
        let mut out = String::new();
        for r in s.0..=e.0 {
            let row = self.vt.display_row(r);
            let from = if r == s.0 { s.1 } else { 0 };
            let to = if r == e.0 { e.1 } else { self.vt.cols };
            let line: String = (from..to).map(|c| row.get(c).map_or(' ', |cell| cell.ch)).collect();
            out.push_str(line.trim_end());
            if r != e.0 {
                out.push('\n');
            }
        }
        Some(out)
    }

    fn cell_at(&self, x: i32, y: i32) -> (usize, usize) {
        let r = ((y - PAD).max(0) / LINE_H).min(self.vt.rows as i32 - 1) as usize;
        let c = ((x - PAD + self.cw / 2).max(0) / self.cw).min(self.vt.cols as i32) as usize;
        (r, c)
    }

    fn mark_sel_rows(&mut self) {
        if let Some((a, b)) = self.sel {
            for r in a.0.min(b.0)..=a.0.max(b.0) {
                if r < self.vt.rows {
                    self.vt.dirty[r] = true;
                }
            }
        }
    }

    fn paste(&mut self) {
        let t = larp::gui::clipboard::get();
        if !t.is_empty() {
            let t = t.replace("\r\n", "\n").replace('\n', "\r");
            self.send(t.as_bytes());
        }
    }

    fn draw_row(&self, c: &mut Canvas, r: usize, cursor: Option<usize>) {
        let sel = self.sel_range();
        let y = PAD + r as i32 * LINE_H;
        let row = self.vt.display_row(r);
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
            let is_cursor = cursor == Some(col);
            if is_cursor && self.focused {
                core::mem::swap(&mut fg, &mut bg);
                if fg == bg {
                    bg = TERM_FG;
                    fg = TERM_BG;
                }
            }
            if let Some((s, e)) = sel
                && (r, col) >= s
                && (r, col) < e
            {
                bg = SELECTION;
            }
            if bg != TERM_BG {
                c.fill(Rect::new(x, y, self.cw, LINE_H), bg);
            }
            if cell.ch != ' ' {
                let font = if cell.attr & vt::BOLD != 0 { Font::Bold } else { Font::Regular };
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
            crate::reap_later(self.pid);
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
        // Ctrl+Shift+C / Ctrl+Shift+V: pano (Ctrl+C kabuğa kesme olarak gider)
        if ev.ctrl() && ev.shift() && ev.code == key::C {
            if let Some(t) = self.selected_text() {
                larp::gui::clipboard::set(&t);
            }
            return;
        }
        if (ev.ctrl() && ev.shift() && ev.code == key::V) || (ev.shift() && ev.code == key::INSERT) {
            self.paste();
            return;
        }
        if self.sel.is_some() {
            self.mark_sel_rows();
            self.sel = None;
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
            if self.vt.view > 0 {
                self.vt.view = 0;
                self.vt.mark_all();
            }
            self.send(&out);
        }
    }

    /// Bırakılan dosyanın yolu (tırnaklı) komut satırına yazılır
    fn drop_file(&mut self, path: &str, _ctx: &mut Ctx) -> bool {
        let mut q = String::from("'");
        q.push_str(&path.replace('\'', "'\\''"));
        q.push_str("' ");
        self.send(q.as_bytes());
        true
    }

    fn mouse(&mut self, ev: &MouseEv, _ctx: &mut Ctx) {
        match ev.kind {
            MouseKind::Wheel(d) => self.vt.scroll_view(-(d as isize) * 3),
            MouseKind::Down if ev.button == 1 => {
                self.mark_sel_rows();
                let p = self.cell_at(ev.x, ev.y);
                self.sel = Some((p, p));
                self.selecting = true;
            }
            MouseKind::Down if ev.button == 4 => self.paste(),
            MouseKind::Move if self.selecting => {
                let p = self.cell_at(ev.x, ev.y);
                if let Some((a, b)) = self.sel
                    && b != p
                {
                    self.mark_sel_rows();
                    self.sel = Some((a, p));
                    self.mark_sel_rows();
                }
            }
            MouseKind::Up if self.selecting => {
                self.selecting = false;
                // Seçilen metin hemen panoya (X'teki gibi)
                match self.selected_text() {
                    Some(t) => larp::gui::clipboard::set(&t),
                    None => self.sel = None,
                }
            }
            _ => {}
        }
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
