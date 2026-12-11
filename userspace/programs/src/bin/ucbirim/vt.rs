//! Terminal öykünücüsü: metin konsoluyla aynı VT100/xterm alt kümesini anlar
//! (imleç hareketleri, silme, kaydırma bölgesi, 256 renk/gerçek renk,
//! alternatif ekran). Ekran dışına kayan satırlar geri kaydırma geçmişinde tutulur.

use alloc::collections::VecDeque;
use alloc::vec;
use alloc::vec::Vec;

use gui::theme::{ANSI, TERM_BG, TERM_FG};

pub const BOLD: u8 = 1;
pub const DIM: u8 = 2;
pub const REVERSE: u8 = 4;
pub const UNDERLINE: u8 = 8;

const TAB: usize = 4;
const SCROLLBACK: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub fg: u32,
    pub bg: u32,
    pub attr: u8,
}

impl Cell {
    pub const BLANK: Cell = Cell { ch: ' ', fg: TERM_FG, bg: TERM_BG, attr: 0 };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Esc {
    Normal,
    Escape,
    Csi,
    Osc,
    OscEsc,
    Charset,
}

#[derive(Clone, Copy)]
struct Saved {
    col: usize,
    row: usize,
    fg: u32,
    bg: u32,
    attr: u8,
}

pub struct Vt {
    pub cols: usize,
    pub rows: usize,
    grid: Vec<Cell>,
    pub scrollback: VecDeque<Vec<Cell>>,
    pub col: usize,
    pub row: usize,
    fg: u32,
    bg: u32,
    attr: u8,
    esc: Esc,
    params: [u16; 16],
    count: usize,
    private: bool,
    top: usize,
    bottom: usize,
    autowrap: bool,
    pub cursor_visible: bool,
    saved: Saved,
    alt: Option<(Vec<Cell>, Saved)>,
    /// Değişen ekran satırları
    pub dirty: Vec<bool>,
    utf8: [u8; 4],
    utf8_len: usize,
    utf8_need: usize,
    /// Geri kaydırma: kaç satır yukarıda bakılıyor (0 = en alt)
    pub view: usize,
    /// Programa geri gönderilecek yanıtlar (imleç konumu sorgusu gibi)
    pub responses: Vec<u8>,
    /// Geri kaydırmadan atılan satır sayısı (mutlak satır numaraları için)
    pub dropped: usize,
}

impl Vt {
    pub fn new(cols: usize, rows: usize) -> Vt {
        let (cols, rows) = (cols.max(2), rows.max(2));
        Vt {
            cols,
            rows,
            grid: vec![Cell::BLANK; cols * rows],
            scrollback: VecDeque::new(),
            col: 0,
            row: 0,
            fg: TERM_FG,
            bg: TERM_BG,
            attr: 0,
            esc: Esc::Normal,
            params: [0; 16],
            count: 0,
            private: false,
            top: 0,
            bottom: rows - 1,
            autowrap: true,
            cursor_visible: true,
            saved: Saved { col: 0, row: 0, fg: TERM_FG, bg: TERM_BG, attr: 0 },
            alt: None,
            dirty: vec![true; rows],
            utf8: [0; 4],
            utf8_len: 0,
            utf8_need: 0,
            view: 0,
            responses: Vec::new(),
            dropped: 0,
        }
    }

    pub fn mark_all(&mut self) {
        self.dirty.iter_mut().for_each(|d| *d = true);
    }

    fn blank(&self) -> Cell {
        Cell { ch: ' ', fg: self.fg, bg: self.bg, attr: 0 }
    }

    /// Ekrandaki `r`. satır (geri kaydırma hesaba katılarak).
    pub fn display_row(&self, r: usize) -> &[Cell] {
        let view = self.view.min(self.scrollback.len());
        if view > 0 {
            let idx = self.scrollback.len() - view + r;
            if idx < self.scrollback.len() {
                return &self.scrollback[idx];
            }
            let gr = idx - self.scrollback.len();
            return &self.grid[gr * self.cols..(gr + 1) * self.cols];
        }
        &self.grid[r * self.cols..(r + 1) * self.cols]
    }

    /// Ekran satırının mutlak numarası (geçmiş + ekran boyunca sabit)
    pub fn abs_of_row(&self, r: usize) -> usize {
        let view = self.view.min(self.scrollback.len());
        self.dropped + self.scrollback.len() - view + r
    }

    /// Mutlak numarası verilen satır (geçmişten atıldıysa `None`)
    pub fn line_abs(&self, abs: usize) -> Option<&[Cell]> {
        let idx = abs.checked_sub(self.dropped)?;
        if idx < self.scrollback.len() {
            return Some(&self.scrollback[idx]);
        }
        let gr = idx - self.scrollback.len();
        (gr < self.rows).then(|| &self.grid[gr * self.cols..(gr + 1) * self.cols])
    }

    pub fn scroll_view(&mut self, delta: isize) {
        let max = if self.alt.is_some() { 0 } else { self.scrollback.len() };
        let v = (self.view as isize + delta).clamp(0, max as isize) as usize;
        if v != self.view {
            self.view = v;
            self.mark_all();
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(2), rows.max(2));
        if cols == self.cols && rows == self.rows {
            return;
        }
        let shift = if self.row >= rows { self.row + 1 - rows } else { 0 };
        let mut g = vec![Cell::BLANK; cols * rows];
        for r in 0..rows {
            let src = r + shift;
            if src >= self.rows {
                break;
            }
            let n = cols.min(self.cols);
            g[r * cols..r * cols + n].copy_from_slice(&self.grid[src * self.cols..src * self.cols + n]);
        }
        if self.alt.is_none() {
            for r in 0..shift {
                let line = self.grid[r * self.cols..(r + 1) * self.cols].to_vec();
                self.push_scrollback(line);
            }
        }
        if let Some((saved, s)) = self.alt.as_mut() {
            let mut ng = vec![Cell::BLANK; cols * rows];
            for r in 0..rows.min(self.rows) {
                let n = cols.min(self.cols);
                ng[r * cols..r * cols + n].copy_from_slice(&saved[r * self.cols..r * self.cols + n]);
            }
            *saved = ng;
            s.row = s.row.min(rows - 1);
            s.col = s.col.min(cols);
        }
        self.grid = g;
        self.row -= shift;
        self.cols = cols;
        self.rows = rows;
        self.col = self.col.min(cols);
        self.top = 0;
        self.bottom = rows - 1;
        self.dirty = vec![true; rows];
        self.view = 0;
    }

    fn push_scrollback(&mut self, line: Vec<Cell>) {
        if self.scrollback.len() >= SCROLLBACK {
            self.scrollback.pop_front();
            self.dropped += 1;
        }
        self.scrollback.push_back(line);
    }

    // ─────────────────────────── Girdi ───────────────────────────

    pub fn feed(&mut self, data: &[u8]) {
        for &b in data {
            if self.utf8_need > 0 {
                if b & 0xC0 == 0x80 {
                    self.utf8[self.utf8_len] = b;
                    self.utf8_len += 1;
                    if self.utf8_len == self.utf8_need {
                        let s = core::str::from_utf8(&self.utf8[..self.utf8_len]).ok().and_then(|s| s.chars().next());
                        self.utf8_need = 0;
                        self.write_char(s.unwrap_or('\u{FFFD}'));
                    }
                    continue;
                }
                self.utf8_need = 0;
                self.write_char('\u{FFFD}');
            }
            match b {
                0x00..=0x7F => self.write_char(b as char),
                0xC0..=0xDF => self.start_utf8(b, 2),
                0xE0..=0xEF => self.start_utf8(b, 3),
                0xF0..=0xF7 => self.start_utf8(b, 4),
                _ => self.write_char('\u{FFFD}'),
            }
        }
    }

    fn start_utf8(&mut self, b: u8, n: usize) {
        self.utf8[0] = b;
        self.utf8_len = 1;
        self.utf8_need = n;
    }

    fn set(&mut self, col: usize, row: usize, c: Cell) {
        self.grid[row * self.cols + col] = c;
        self.dirty[row] = true;
    }

    fn linefeed(&mut self) {
        if self.row == self.bottom {
            self.scroll_up(self.top, self.bottom, 1);
        } else if self.row + 1 < self.rows {
            self.row += 1;
        }
    }

    fn reverse_linefeed(&mut self) {
        if self.row == self.top {
            self.scroll_down(self.top, self.bottom, 1);
        } else if self.row > 0 {
            self.row -= 1;
        }
    }

    fn newline(&mut self) {
        self.col = 0;
        self.linefeed();
    }

    fn scroll_up(&mut self, top: usize, bottom: usize, n: usize) {
        self.scroll_up_ex(top, bottom, n, true);
    }

    /// `history`: üstten çıkan satırlar geri kaydırma geçmişine yazılsın mı.
    fn scroll_up_ex(&mut self, top: usize, bottom: usize, n: usize, history: bool) {
        let height = bottom + 1 - top;
        let n = n.min(height);
        let cols = self.cols;
        if history && top == 0 && self.alt.is_none() {
            for r in 0..n {
                let line = self.grid[r * cols..(r + 1) * cols].to_vec();
                self.push_scrollback(line);
            }
            if self.view > 0 {
                self.view = (self.view + n).min(self.scrollback.len());
            }
        }
        if n < height {
            self.grid.copy_within((top + n) * cols..(bottom + 1) * cols, top * cols);
        }
        let b = self.blank();
        self.grid[(bottom + 1 - n) * cols..(bottom + 1) * cols].fill(b);
        for r in top..=bottom {
            self.dirty[r] = true;
        }
    }

    fn scroll_down(&mut self, top: usize, bottom: usize, n: usize) {
        let height = bottom + 1 - top;
        let n = n.min(height);
        let cols = self.cols;
        if n < height {
            self.grid.copy_within(top * cols..(bottom + 1 - n) * cols, (top + n) * cols);
        }
        let b = self.blank();
        self.grid[top * cols..(top + n) * cols].fill(b);
        for r in top..=bottom {
            self.dirty[r] = true;
        }
    }

    fn erase(&mut self, row: usize, from: usize, to: usize) {
        let to = to.min(self.cols);
        if from >= to {
            return;
        }
        let b = self.blank();
        let cols = self.cols;
        self.grid[row * cols + from..row * cols + to].fill(b);
        self.dirty[row] = true;
    }

    fn erase_rows(&mut self, from: usize, to: usize) {
        for r in from..to.min(self.rows) {
            self.erase(r, 0, self.cols);
        }
    }

    pub fn write_char(&mut self, ch: char) {
        match self.esc {
            Esc::Escape => {
                self.esc = Esc::Normal;
                match ch {
                    '[' => {
                        self.esc = Esc::Csi;
                        self.params = [0; 16];
                        self.count = 0;
                        self.private = false;
                    }
                    ']' => self.esc = Esc::Osc,
                    '(' | ')' | '*' | '+' => self.esc = Esc::Charset,
                    '7' => self.save_cursor(),
                    '8' => self.restore_cursor(),
                    'D' => self.linefeed(),
                    'E' => self.newline(),
                    'M' => self.reverse_linefeed(),
                    'c' => self.reset(),
                    _ => {}
                }
                return;
            }
            Esc::Csi => {
                self.csi(ch);
                return;
            }
            Esc::Osc => {
                match ch {
                    '\x07' => self.esc = Esc::Normal,
                    '\x1b' => self.esc = Esc::OscEsc,
                    _ => {}
                }
                return;
            }
            Esc::OscEsc => {
                self.esc = if ch == '\\' { Esc::Normal } else { Esc::Osc };
                return;
            }
            Esc::Charset => {
                self.esc = Esc::Normal;
                return;
            }
            Esc::Normal => {}
        }
        match ch {
            '\x1b' => self.esc = Esc::Escape,
            '\n' | '\x0b' | '\x0c' => self.newline(),
            '\r' => self.col = 0,
            '\x07' => {}
            '\t' => {
                let next = ((self.col / TAB + 1) * TAB).min(self.cols);
                while self.col < next {
                    self.write_char(' ');
                }
            }
            '\x08' => self.col = self.col.min(self.cols).saturating_sub(1),
            c if c.is_control() => {}
            c => {
                if self.col >= self.cols {
                    if self.autowrap {
                        self.newline();
                    } else {
                        self.col = self.cols - 1;
                    }
                }
                let cell = Cell { ch: c, fg: self.fg, bg: self.bg, attr: self.attr };
                self.set(self.col, self.row, cell);
                self.col += 1;
            }
        }
    }

    fn save_cursor(&mut self) {
        self.saved = Saved { col: self.col, row: self.row, fg: self.fg, bg: self.bg, attr: self.attr };
    }

    fn restore_cursor(&mut self) {
        let s = self.saved;
        self.col = s.col.min(self.cols);
        self.row = s.row.min(self.rows - 1);
        self.fg = s.fg;
        self.bg = s.bg;
        self.attr = s.attr;
    }

    fn reset(&mut self) {
        self.fg = TERM_FG;
        self.bg = TERM_BG;
        self.attr = 0;
        self.top = 0;
        self.bottom = self.rows - 1;
        self.autowrap = true;
        self.cursor_visible = true;
        self.erase_rows(0, self.rows);
        self.row = 0;
        self.col = 0;
    }

    fn param(&self, i: usize, default: usize) -> usize {
        if i < self.count && self.params[i] != 0 { self.params[i] as usize } else { default }
    }

    fn csi(&mut self, ch: char) {
        match ch {
            '0'..='9' => {
                if self.count == 0 {
                    self.count = 1;
                }
                let i = self.count - 1;
                self.params[i] = self.params[i].saturating_mul(10).saturating_add(ch as u16 - '0' as u16);
                return;
            }
            ';' | ':' => {
                if self.count == 0 {
                    self.count = 1;
                }
                self.count = (self.count + 1).min(self.params.len());
                return;
            }
            '?' | '>' | '=' => {
                self.private = true;
                return;
            }
            ' '..='/' => return,
            _ => {}
        }
        self.esc = Esc::Normal;
        let last_col = self.cols - 1;
        let last_row = self.rows - 1;
        match ch {
            'A' => {
                let min = if self.row >= self.top { self.top } else { 0 };
                self.row = self.row.saturating_sub(self.param(0, 1)).max(min);
            }
            'B' | 'e' => {
                let limit = if self.row <= self.bottom { self.bottom } else { last_row };
                self.row = (self.row + self.param(0, 1)).min(limit);
            }
            'C' | 'a' => self.col = (self.col + self.param(0, 1)).min(last_col),
            'D' => self.col = self.col.min(self.cols).saturating_sub(self.param(0, 1)),
            'E' => {
                self.row = (self.row + self.param(0, 1)).min(last_row);
                self.col = 0;
            }
            'F' => {
                self.row = self.row.saturating_sub(self.param(0, 1));
                self.col = 0;
            }
            'G' | '`' => self.col = (self.param(0, 1) - 1).min(last_col),
            'd' => self.row = (self.param(0, 1) - 1).min(last_row),
            'H' | 'f' => {
                self.row = (self.param(0, 1) - 1).min(last_row);
                self.col = (self.param(1, 1) - 1).min(last_col);
            }
            'J' => {
                let col = self.col.min(self.cols);
                match self.param(0, 0) {
                    0 => {
                        self.erase(self.row, col, self.cols);
                        self.erase_rows(self.row + 1, self.rows);
                    }
                    1 => {
                        self.erase_rows(0, self.row);
                        self.erase(self.row, 0, col + 1);
                    }
                    _ => self.erase_rows(0, self.rows),
                }
            }
            'K' => {
                let col = self.col.min(self.cols);
                match self.param(0, 0) {
                    0 => self.erase(self.row, col, self.cols),
                    1 => self.erase(self.row, 0, col + 1),
                    _ => self.erase(self.row, 0, self.cols),
                }
            }
            'X' => {
                let col = self.col.min(last_col);
                self.erase(self.row, col, col + self.param(0, 1));
            }
            'L' if (self.top..=self.bottom).contains(&self.row) => {
                self.scroll_down(self.row, self.bottom, self.param(0, 1));
            }
            'M' if (self.top..=self.bottom).contains(&self.row) => {
                self.scroll_up_ex(self.row, self.bottom, self.param(0, 1), false);
            }
            'S' => self.scroll_up(self.top, self.bottom, self.param(0, 1)),
            'T' => self.scroll_down(self.top, self.bottom, self.param(0, 1)),
            '@' | 'P' => {
                let col = self.col.min(last_col);
                let n = self.param(0, 1).min(self.cols - col);
                let cols = self.cols;
                let row = self.row;
                let b = self.blank();
                let line = &mut self.grid[row * cols..(row + 1) * cols];
                if ch == '@' {
                    line.copy_within(col..cols - n, col + n);
                    line[col..col + n].fill(b);
                } else {
                    line.copy_within(col + n..cols, col);
                    line[cols - n..].fill(b);
                }
                self.dirty[row] = true;
            }
            'r' if !self.private => {
                let top = self.param(0, 1) - 1;
                let bottom = (self.param(1, self.rows) - 1).min(last_row);
                if top < bottom {
                    self.top = top;
                    self.bottom = bottom;
                    self.row = 0;
                    self.col = 0;
                }
            }
            's' if !self.private => self.save_cursor(),
            'u' if !self.private => self.restore_cursor(),
            'm' => self.sgr_all(),
            'n' if self.param(0, 0) == 6 => {
                let s = alloc::format!("\x1b[{};{}R", self.row + 1, self.col.min(last_col) + 1);
                self.responses.extend_from_slice(s.as_bytes());
            }
            'h' | 'l' if self.private => {
                let on = ch == 'h';
                for i in 0..self.count.max(1) {
                    match self.params[i] {
                        7 => self.autowrap = on,
                        25 => self.cursor_visible = on,
                        47 | 1047 | 1049 => self.set_alt(on),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn set_alt(&mut self, on: bool) {
        if on {
            if self.alt.is_some() {
                return;
            }
            self.save_cursor();
            self.alt = Some((self.grid.clone(), self.saved));
            let b = Cell::BLANK;
            self.grid.fill(b);
            self.view = 0;
            self.mark_all();
        } else if let Some((grid, saved)) = self.alt.take() {
            self.grid = grid;
            self.saved = saved;
            self.restore_cursor();
            self.top = 0;
            self.bottom = self.rows - 1;
            self.mark_all();
        }
    }

    fn sgr_all(&mut self) {
        let n = self.count.max(1);
        let mut i = 0;
        while i < n {
            let code = self.params[i];
            if code == 38 || code == 48 {
                let (color, used) = match self.params.get(i + 1) {
                    Some(5) => (Some(color_256(self.params[(i + 2).min(15)] as usize)), 3),
                    Some(2) => {
                        let p = |k: usize| (self.params[(i + k).min(15)] as u32).min(255);
                        (Some((p(2) << 16) | (p(3) << 8) | p(4)), 5)
                    }
                    _ => (None, 1),
                };
                if let Some(c) = color {
                    if code == 38 {
                        self.fg = c;
                    } else {
                        self.bg = c;
                    }
                }
                i += used;
                continue;
            }
            match code {
                0 => {
                    self.fg = TERM_FG;
                    self.bg = TERM_BG;
                    self.attr = 0;
                }
                1 => self.attr |= BOLD,
                2 => self.attr |= DIM,
                4 => self.attr |= UNDERLINE,
                7 => self.attr |= REVERSE,
                22 => self.attr &= !(BOLD | DIM),
                24 => self.attr &= !UNDERLINE,
                27 => self.attr &= !REVERSE,
                30..=37 => self.fg = ANSI[(code - 30) as usize],
                39 => self.fg = TERM_FG,
                40..=47 => self.bg = ANSI[(code - 40) as usize],
                49 => self.bg = TERM_BG,
                90..=97 => self.fg = ANSI[(code - 90 + 8) as usize],
                100..=107 => self.bg = ANSI[(code - 100 + 8) as usize],
                _ => {}
            }
            i += 1;
        }
    }
}

fn color_256(n: usize) -> u32 {
    match n {
        0..=15 => ANSI[n],
        16..=231 => {
            let n = n - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u32 };
            (level(n / 36) << 16) | (level((n / 6) % 6) << 8) | level(n % 6)
        }
        _ => {
            let v = (8 + (n.min(255) - 232) * 10) as u32;
            (v << 16) | (v << 8) | v
        }
    }
}
