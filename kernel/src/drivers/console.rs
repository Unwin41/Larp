//! Framebuffer üzerinde metin konsolu.
//!
//! - Anti-aliased Noto Sans Mono font (Türkçe karakterler dahil)
//! - Satır kaydırma, sekme, geri silme
//! - Hücre ızgarası ve yanıp sönmeyen blok imleç
//! - VT100/xterm alt kümesi: imleç hareketi, silme (J/K/X), satır/karakter
//!   ekleme-silme (L/M/@/P), kaydırma bölgesi, alternatif ekran, 256 renk

use alloc::vec::Vec;
use core::fmt;

use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster, get_raster_width};
use spin::Mutex;

use super::framebuffer::{Color, Framebuffer};

/// Larp renk paleti (koyu tema).
pub mod palette {
    use super::Color;

    pub const BACKGROUND: Color = Color::hex(0x0f111a);
    pub const SURFACE: Color = Color::hex(0x171a26);
    pub const FOREGROUND: Color = Color::hex(0xd8dee9);
    pub const MUTED: Color = Color::hex(0x6c7a96);
    pub const ACCENT: Color = Color::hex(0x7aa2f7);
    pub const ACCENT_2: Color = Color::hex(0xbb9af7);

    /// ANSI 16 renk (normal + parlak).
    pub const ANSI: [Color; 16] = [
        Color::hex(0x1d2030), // siyah
        Color::hex(0xf7768e), // kırmızı
        Color::hex(0x9ece6a), // yeşil
        Color::hex(0xe0af68), // sarı
        Color::hex(0x7aa2f7), // mavi
        Color::hex(0xbb9af7), // mor
        Color::hex(0x7dcfff), // camgöbeği
        Color::hex(0xc0caf5), // beyaz
        Color::hex(0x414868),
        Color::hex(0xff899d),
        Color::hex(0xb9f27c),
        Color::hex(0xffc777),
        Color::hex(0x8db0ff),
        Color::hex(0xc7a9ff),
        Color::hex(0xa4daff),
        Color::hex(0xffffff),
    ];
}

/// Yazı boyu: yüksek çözünürlüklü (≥ 2560 piksel genişlik) ekranlarda iki kat.
fn font_for(width: usize) -> RasterHeight {
    if width >= 2560 { RasterHeight::Size32 } else { RasterHeight::Size16 }
}
const TAB_WIDTH: usize = 4;
/// Ekran kenarlarındaki boşluk (piksel).
const PADDING: usize = 16;

/// Serbest metin çizimi için stil.
#[derive(Clone, Copy)]
pub struct TextStyle {
    pub weight: FontWeight,
    pub size: RasterHeight,
    pub fg: Color,
    pub bg: Color,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EscState {
    Normal,
    Escape,
    Csi,
    /// OSC dizisi (ESC ] ... BEL/ST) — yok sayılır
    Osc,
    /// ESC ( gibi tek karakter alan diziler
    Charset,
}

const ATTR_BOLD: u8 = 1;
const ATTR_DIM: u8 = 2;
const ATTR_REVERSE: u8 = 4;
const ATTR_UNDERLINE: u8 = 8;

/// Ekrandaki bir karakter hücresi.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell {
    ch: char,
    fg: Color,
    bg: Color,
    attr: u8,
}

/// Kaydedilmiş imleç (ESC 7 / CSI s).
#[derive(Clone, Copy)]
struct Saved {
    col: usize,
    row: usize,
    fg: Color,
    bg: Color,
    attr: u8,
}

pub struct Console {
    fb: Framebuffer,
    /// Metin alanının başladığı y koordinatı (üstte başlık çubuğu için yer bırakılabilir).
    top: usize,
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
    cell_w: usize,
    cell_h: usize,
    /// Yazı boyu ve satır aralığı (ekran çözünürlüğüne göre)
    font: RasterHeight,
    line_spacing: usize,
    fg: Color,
    bg: Color,
    default_fg: Color,
    default_bg: Color,
    attr: u8,
    esc: EscState,
    esc_params: [u16; 16],
    esc_count: usize,
    esc_private: bool,
    /// Hücre ızgarası (heap hazır olunca açılır); imleç ve satır içi düzenleme için gerekir.
    grid: Option<Vec<Cell>>,
    /// Alternatif ekran açıkken ana ekranın kopyası
    alt_saved: Option<(Vec<Cell>, Saved)>,
    saved: Saved,
    /// Kaydırma bölgesi (dahil satırlar)
    scroll_top: usize,
    scroll_bottom: usize,
    autowrap: bool,
    cursor_visible: bool,
    /// İmlecin çizili olduğu hücre
    cursor_drawn: Option<(usize, usize)>,
}

impl Console {
    pub fn new(fb: Framebuffer) -> Self {
        let font = font_for(fb.width);
        let line_spacing = font.val() / 8;
        let cell_w = get_raster_width(FontWeight::Regular, font);
        let cell_h = font.val() + line_spacing;
        let mut c = Self {
            fb,
            top: PADDING,
            col: 0,
            row: 0,
            cols: 0,
            rows: 0,
            cell_w,
            cell_h,
            font,
            line_spacing,
            fg: palette::FOREGROUND,
            bg: palette::BACKGROUND,
            default_fg: palette::FOREGROUND,
            default_bg: palette::BACKGROUND,
            attr: 0,
            esc: EscState::Normal,
            esc_params: [0; 16],
            esc_count: 0,
            esc_private: false,
            grid: None,
            alt_saved: None,
            saved: Saved { col: 0, row: 0, fg: palette::FOREGROUND, bg: palette::BACKGROUND, attr: 0 },
            scroll_top: 0,
            scroll_bottom: 0,
            autowrap: true,
            cursor_visible: true,
            cursor_drawn: None,
        };
        c.recompute_grid();
        c
    }

    fn blank(&self) -> Cell {
        Cell { ch: ' ', fg: self.fg, bg: self.bg, attr: 0 }
    }

    fn recompute_grid(&mut self) {
        self.cols = (self.fb.width.saturating_sub(2 * PADDING) / self.cell_w).max(1);
        self.rows = (self.fb.height.saturating_sub(self.top + PADDING) / self.cell_h).max(1);
        self.col = self.col.min(self.cols - 1);
        self.row = self.row.min(self.rows - 1);
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        if self.grid.is_some() {
            self.grid = Some(alloc::vec![self.blank(); self.cols * self.rows]);
        }
    }

    /// Hücre ızgarasını açar (heap gerektirir). İmleç bundan sonra görünür.
    pub fn enable_grid(&mut self) {
        self.grid = Some(alloc::vec![self.blank(); self.cols * self.rows]);
    }

    pub fn framebuffer(&mut self) -> &mut Framebuffer {
        &mut self.fb
    }

    /// Ekranı gölge tampondan yeniden çizer.
    pub fn redraw(&mut self) {
        self.fb.flush_all();
    }

    pub fn width(&self) -> usize {
        self.fb.width
    }

    pub fn height(&self) -> usize {
        self.fb.height
    }

    pub fn size_in_cells(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    /// Metin alanını `top` pikselinden başlatır (üst kısım başlık için ayrılır).
    pub fn set_text_top(&mut self, top: usize) {
        self.top = top;
        self.col = 0;
        self.row = 0;
        self.recompute_grid();
    }

    /// Varsayılan renkleri ayarlar (ANSI sıfırlama bunlara döner).
    pub fn set_colors(&mut self, fg: Color, bg: Color) {
        self.fg = fg;
        self.bg = bg;
        self.default_fg = fg;
        self.default_bg = bg;
    }

    pub fn clear(&mut self) {
        self.fb.clear(self.bg);
        self.fill_cells(0, self.cols * self.rows);
        self.col = 0;
        self.row = 0;
        self.cursor_drawn = None;
    }

    /// Yalnızca metin alanını temizler.
    pub fn clear_text_area(&mut self) {
        let h = self.fb.height - self.top;
        self.fb.fill_rect(0, self.top, self.fb.width, h, self.bg);
        self.fill_cells(0, self.cols * self.rows);
        self.col = 0;
        self.row = 0;
        self.cursor_drawn = None;
    }

    fn fill_cells(&mut self, from: usize, to: usize) {
        let b = self.blank();
        if let Some(g) = self.grid.as_mut() {
            let to = to.min(g.len());
            if from < to {
                g[from..to].fill(b);
            }
        }
    }

    fn cell_origin(&self, col: usize, row: usize) -> (usize, usize) {
        (PADDING + col * self.cell_w, self.top + row * self.cell_h)
    }

    /// Bir karakteri piksel koordinatına çizer; çizilen genişliği döndürür.
    pub fn draw_glyph(
        fb: &mut Framebuffer,
        x: usize,
        y: usize,
        ch: char,
        style: TextStyle,
    ) -> usize {
        Self::draw_glyph_cell(fb, x, y, ch, style, style.size.val())
    }

    /// Bir karakteri `cell_h` yüksekliğindeki hücreye çizer (çizimle üretilen
    /// karakterler satır aralığını da kaplar, böylece dikey çizgiler kesintisiz olur).
    fn draw_glyph_cell(
        fb: &mut Framebuffer,
        x: usize,
        y: usize,
        ch: char,
        style: TextStyle,
        cell_h: usize,
    ) -> usize {
        let TextStyle {
            weight,
            size,
            fg,
            bg,
        } = style;
        let ch = super::glyphs::substitute(ch).unwrap_or(ch);
        if get_raster(ch, weight, size).is_none() {
            if let Some(shape) = super::glyphs::synth(ch) {
                let w = get_raster_width(weight, size);
                for dy in 0..cell_h {
                    for dx in 0..w {
                        let a = shape.coverage(dx, dy, w, cell_h, size.val());
                        fb.put_pixel(x + dx, y + dy, bg.blend(fg, a));
                    }
                }
                return w;
            }
        }
        let glyph = get_raster(ch, weight, size)
            .or_else(|| get_raster('\u{FFFD}', weight, size))
            .or_else(|| get_raster('?', weight, size));
        let Some(glyph) = glyph else { return 0 };
        for (dy, row) in glyph.rows().enumerate() {
            for (dx, &alpha) in row.iter().enumerate() {
                fb.put_pixel(x + dx, y + dy, bg.blend(fg, alpha));
            }
        }
        glyph.width()
    }

    /// Bir metni piksel koordinatına çizer (konsol imlecini etkilemez).
    pub fn draw_text(&mut self, x: usize, y: usize, text: &str, style: TextStyle) -> usize {
        let mut cx = x;
        for ch in text.chars() {
            cx += Self::draw_glyph(&mut self.fb, cx, y, ch, style);
        }
        cx - x
    }

    /// Bir hücreyi verilen içerikle çizer.
    fn render(&mut self, col: usize, row: usize, cell: Cell, cursor: bool) {
        let (x, y) = self.cell_origin(col, row);
        let (mut fg, mut bg) = (cell.fg, cell.bg);
        if cell.attr & ATTR_REVERSE != 0 {
            core::mem::swap(&mut fg, &mut bg);
        }
        if cell.attr & ATTR_DIM != 0 {
            fg = bg.blend(fg, 150);
        }
        if cursor {
            bg = palette::ACCENT;
            fg = palette::BACKGROUND;
        }
        let weight = if cell.attr & ATTR_BOLD != 0 { FontWeight::Bold } else { FontWeight::Regular };
        // Satır aralığını da arka planla doldur.
        let fh = self.font.val();
        self.fb.fill_rect(x, y + fh, self.cell_w, self.line_spacing, bg);
        if cell.ch == ' ' {
            self.fb.fill_rect(x, y, self.cell_w, fh, bg);
        } else {
            let style = TextStyle { weight, size: self.font, fg, bg };
            Self::draw_glyph_cell(&mut self.fb, x, y, cell.ch, style, self.cell_h);
        }
        if cell.attr & ATTR_UNDERLINE != 0 {
            self.fb.fill_rect(x, y + fh - 1, self.cell_w, self.line_spacing.max(1).min(2), fg);
        }
    }

    fn cell_at(&self, col: usize, row: usize) -> Cell {
        match &self.grid {
            Some(g) => g[row * self.cols + col],
            None => self.blank(),
        }
    }

    fn redraw_cell(&mut self, col: usize, row: usize) {
        let c = self.cell_at(col, row);
        self.render(col, row, c, false);
    }

    fn redraw_rows(&mut self, from: usize, to: usize) {
        if self.grid.is_none() {
            return;
        }
        for r in from..to.min(self.rows) {
            for c in 0..self.cols {
                self.redraw_cell(c, r);
            }
        }
    }

    fn put_char_at(&mut self, ch: char, col: usize, row: usize) {
        let cell = Cell { ch, fg: self.fg, bg: self.bg, attr: self.attr };
        if let Some(g) = self.grid.as_mut() {
            g[row * self.cols + col] = cell;
        }
        if self.cursor_drawn == Some((col, row)) {
            self.cursor_drawn = None;
        }
        self.render(col, row, cell, false);
    }

    /// İmleci siler (yazmadan önce).
    pub fn hide_cursor(&mut self) {
        if let Some((c, r)) = self.cursor_drawn.take()
            && c < self.cols
            && r < self.rows
        {
            self.redraw_cell(c, r);
        }
    }

    /// İmleci çizer (yazdıktan sonra).
    pub fn show_cursor(&mut self) {
        if !self.cursor_visible || self.grid.is_none() {
            return;
        }
        let c = self.col.min(self.cols - 1);
        let r = self.row;
        let cell = self.cell_at(c, r);
        self.render(c, r, cell, true);
        self.cursor_drawn = Some((c, r));
    }

    /// Satır aşağı (gerekirse kaydırma bölgesini kaydırır).
    fn linefeed(&mut self) {
        if self.row == self.scroll_bottom {
            self.scroll_region_up(1);
        } else if self.row + 1 < self.rows {
            self.row += 1;
        }
    }

    fn reverse_linefeed(&mut self) {
        if self.row == self.scroll_top {
            self.scroll_region_down(1);
        } else if self.row > 0 {
            self.row -= 1;
        }
    }

    fn newline(&mut self) {
        self.col = 0;
        self.linefeed();
    }

    /// Bölgedeki satırları `n` yukarı kaydırır; alttan boş satır gelir.
    fn scroll_rows_up(&mut self, top: usize, bottom: usize, n: usize) {
        let height = bottom + 1 - top;
        let n = n.min(height);
        if n < height {
            let (_, y_dst) = self.cell_origin(0, top);
            let (_, y_src) = self.cell_origin(0, top + n);
            self.fb.copy_rows(y_src, y_dst, (height - n) * self.cell_h);
            let cols = self.cols;
            if let Some(g) = self.grid.as_mut() {
                g.copy_within((top + n) * cols..(bottom + 1) * cols, top * cols);
            }
        }
        self.blank_rows(bottom + 1 - n, bottom + 1);
        self.cursor_drawn = None;
    }

    /// Bölgedeki satırları `n` aşağı kaydırır; üstten boş satır gelir.
    fn scroll_rows_down(&mut self, top: usize, bottom: usize, n: usize) {
        let height = bottom + 1 - top;
        let n = n.min(height);
        if n < height {
            let (_, y_src) = self.cell_origin(0, top);
            let (_, y_dst) = self.cell_origin(0, top + n);
            self.fb.copy_rows(y_src, y_dst, (height - n) * self.cell_h);
            let cols = self.cols;
            if let Some(g) = self.grid.as_mut() {
                g.copy_within(top * cols..(bottom + 1 - n) * cols, (top + n) * cols);
            }
        }
        self.blank_rows(top, top + n);
        self.cursor_drawn = None;
    }

    fn scroll_region_up(&mut self, n: usize) {
        self.scroll_rows_up(self.scroll_top, self.scroll_bottom, n);
    }

    fn scroll_region_down(&mut self, n: usize) {
        self.scroll_rows_down(self.scroll_top, self.scroll_bottom, n);
    }

    /// [from, to) satırlarını geçerli arka planla temizler.
    fn blank_rows(&mut self, from: usize, to: usize) {
        if from >= to {
            return;
        }
        let (_, y) = self.cell_origin(0, from);
        self.fb.fill_rect(0, y, self.fb.width, (to - from) * self.cell_h, self.bg);
        self.fill_cells(from * self.cols, to * self.cols);
    }

    /// Bir satırdaki [from, to) hücrelerini temizler.
    fn erase_cells(&mut self, row: usize, from: usize, to: usize) {
        let to = to.min(self.cols);
        if from >= to {
            return;
        }
        let (x, y) = self.cell_origin(from, row);
        self.fb.fill_rect(x, y, (to - from) * self.cell_w, self.cell_h, self.bg);
        self.fill_cells(row * self.cols + from, row * self.cols + to);
        if let Some((c, r)) = self.cursor_drawn
            && r == row
            && (from..to).contains(&c)
        {
            self.cursor_drawn = None;
        }
    }

    pub fn write_char(&mut self, ch: char) {
        match self.esc {
            EscState::Escape => {
                self.esc = EscState::Normal;
                match ch {
                    '[' => {
                        self.esc = EscState::Csi;
                        self.esc_params = [0; 16];
                        self.esc_count = 0;
                        self.esc_private = false;
                    }
                    ']' => self.esc = EscState::Osc,
                    '(' | ')' | '*' | '+' => self.esc = EscState::Charset,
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
            EscState::Csi => {
                self.handle_csi(ch);
                return;
            }
            EscState::Osc => {
                if ch == '\x07' || ch == '\\' {
                    self.esc = EscState::Normal;
                } else if ch == '\x1b' {
                    // ST = ESC \ ; sonraki '\' bitirecek
                }
                return;
            }
            EscState::Charset => {
                self.esc = EscState::Normal;
                return;
            }
            EscState::Normal => {}
        }

        match ch {
            '\x1b' => self.esc = EscState::Escape,
            '\n' => self.newline(),
            '\r' => self.col = 0,
            '\x07' => {}
            '\t' => {
                let next = ((self.col / TAB_WIDTH + 1) * TAB_WIDTH).min(self.cols);
                while self.col < next {
                    self.write_char(' ');
                }
            }
            '\x08' => {
                // Geri al (yıkıcı değil; tty "\b \b" yankılar).
                self.col = self.col.min(self.cols).saturating_sub(1);
            }
            c if c.is_control() => {}
            c => {
                if self.col >= self.cols {
                    if self.autowrap {
                        self.newline();
                    } else {
                        self.col = self.cols - 1;
                    }
                }
                self.put_char_at(c, self.col, self.row);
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
        self.fg = self.default_fg;
        self.bg = self.default_bg;
        self.attr = 0;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.autowrap = true;
        self.cursor_visible = true;
        self.clear_text_area();
    }

    /// n. parametre (0 ya da yoksa `default`).
    fn param(&self, i: usize, default: usize) -> usize {
        if i < self.esc_count && self.esc_params[i] != 0 {
            self.esc_params[i] as usize
        } else {
            default
        }
    }

    fn handle_csi(&mut self, ch: char) {
        match ch {
            '0'..='9' => {
                if self.esc_count == 0 {
                    self.esc_count = 1;
                }
                let i = self.esc_count - 1;
                let digit = ch as u16 - '0' as u16;
                self.esc_params[i] = self.esc_params[i].saturating_mul(10).saturating_add(digit);
                return;
            }
            ';' | ':' => {
                if self.esc_count == 0 {
                    self.esc_count = 1;
                }
                self.esc_count = (self.esc_count + 1).min(self.esc_params.len());
                return;
            }
            '?' | '>' | '=' => {
                self.esc_private = true;
                return;
            }
            ' '..='/' => return, // ara karakterler
            _ => {}
        }
        self.esc = EscState::Normal;
        let last_col = self.cols - 1;
        let last_row = self.rows - 1;
        match ch {
            'A' => self.row = self.row.saturating_sub(self.param(0, 1)).max(if self.row >= self.scroll_top { self.scroll_top } else { 0 }),
            'B' | 'e' => {
                let limit = if self.row <= self.scroll_bottom { self.scroll_bottom } else { last_row };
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
                        self.erase_cells(self.row, col, self.cols);
                        self.blank_rows(self.row + 1, self.rows);
                    }
                    1 => {
                        self.blank_rows(0, self.row);
                        self.erase_cells(self.row, 0, col + 1);
                    }
                    _ => {
                        let (r, c) = (self.row, self.col);
                        self.blank_rows(0, self.rows);
                        // ESC[2J imleci taşımaz; ancak eski davranış başa dönmeydi.
                        self.row = r;
                        self.col = c;
                    }
                }
                self.cursor_drawn = None;
            }
            'K' => {
                let col = self.col.min(self.cols);
                match self.param(0, 0) {
                    0 => self.erase_cells(self.row, col, self.cols),
                    1 => self.erase_cells(self.row, 0, col + 1),
                    _ => self.erase_cells(self.row, 0, self.cols),
                }
            }
            'X' => {
                let col = self.col.min(last_col);
                self.erase_cells(self.row, col, col + self.param(0, 1));
            }
            'L' if (self.scroll_top..=self.scroll_bottom).contains(&self.row) => {
                self.scroll_rows_down(self.row, self.scroll_bottom, self.param(0, 1));
            }
            'M' if (self.scroll_top..=self.scroll_bottom).contains(&self.row) => {
                self.scroll_rows_up(self.row, self.scroll_bottom, self.param(0, 1));
            }
            'S' => self.scroll_region_up(self.param(0, 1)),
            'T' => self.scroll_region_down(self.param(0, 1)),
            '@' | 'P' => {
                let col = self.col.min(last_col);
                let n = self.param(0, 1).min(self.cols - col);
                let cols = self.cols;
                let row = self.row;
                let blank = self.blank();
                let changed = match self.grid.as_mut() {
                    Some(g) => {
                        let line = &mut g[row * cols..(row + 1) * cols];
                        if ch == '@' {
                            line.copy_within(col..cols - n, col + n);
                            line[col..col + n].fill(blank);
                        } else {
                            line.copy_within(col + n..cols, col);
                            line[cols - n..].fill(blank);
                        }
                        true
                    }
                    None => false,
                };
                if changed {
                    for c in col..cols {
                        self.redraw_cell(c, row);
                    }
                    if self.cursor_drawn.is_some_and(|(_, r)| r == row) {
                        self.cursor_drawn = None;
                    }
                }
            }
            'r' if !self.esc_private => {
                let top = self.param(0, 1) - 1;
                let bottom = (self.param(1, self.rows) - 1).min(last_row);
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                    self.row = 0;
                    self.col = 0;
                }
            }
            's' if !self.esc_private => self.save_cursor(),
            'u' if !self.esc_private => self.restore_cursor(),
            'm' => self.apply_sgr_all(),
            'h' | 'l' if self.esc_private => {
                let on = ch == 'h';
                for i in 0..self.esc_count.max(1) {
                    match self.esc_params[i] {
                        7 => self.autowrap = on,
                        25 => self.cursor_visible = on,
                        47 | 1047 | 1049 => self.set_alt_screen(on),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn set_alt_screen(&mut self, on: bool) {
        if on {
            if self.alt_saved.is_some() || self.grid.is_none() {
                return;
            }
            self.save_cursor();
            let saved = self.saved;
            let copy = self.grid.clone().unwrap();
            self.alt_saved = Some((copy, saved));
            let (fg, bg, attr) = (self.fg, self.bg, self.attr);
            self.fg = self.default_fg;
            self.bg = self.default_bg;
            self.blank_rows(0, self.rows);
            self.fg = fg;
            self.bg = bg;
            self.attr = attr;
        } else if let Some((grid, saved)) = self.alt_saved.take() {
            self.grid = Some(grid);
            self.cursor_drawn = None;
            self.redraw_rows(0, self.rows);
            self.saved = saved;
            self.restore_cursor();
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        }
    }

    fn apply_sgr_all(&mut self) {
        let n = self.esc_count.max(1);
        let mut i = 0;
        while i < n {
            let code = self.esc_params[i];
            if code == 38 || code == 48 {
                let (color, used) = match self.esc_params.get(i + 1) {
                    Some(5) => (Some(color_256(self.esc_params[i + 2] as usize)), 3),
                    Some(2) => (
                        Some(Color::rgb(
                            self.esc_params[i + 2] as u8,
                            self.esc_params[i + 3] as u8,
                            self.esc_params[(i + 4).min(15)] as u8,
                        )),
                        5,
                    ),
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
            self.apply_sgr(code);
            i += 1;
        }
    }

    fn apply_sgr(&mut self, code: u16) {
        match code {
            0 => {
                self.fg = self.default_fg;
                self.bg = self.default_bg;
                self.attr = 0;
            }
            1 => self.attr |= ATTR_BOLD,
            2 => self.attr |= ATTR_DIM,
            4 => self.attr |= ATTR_UNDERLINE,
            7 => self.attr |= ATTR_REVERSE,
            22 => self.attr &= !(ATTR_BOLD | ATTR_DIM),
            24 => self.attr &= !ATTR_UNDERLINE,
            27 => self.attr &= !ATTR_REVERSE,
            30..=37 => self.fg = palette::ANSI[(code - 30) as usize],
            39 => self.fg = self.default_fg,
            40..=47 => self.bg = palette::ANSI[(code - 40) as usize],
            49 => self.bg = self.default_bg,
            90..=97 => self.fg = palette::ANSI[(code - 90 + 8) as usize],
            100..=107 => self.bg = palette::ANSI[(code - 100 + 8) as usize],
            _ => {}
        }
    }
}

/// xterm 256 renk paleti.
fn color_256(n: usize) -> Color {
    match n {
        0..=15 => palette::ANSI[n],
        16..=231 => {
            let n = n - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            Color::rgb(level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        _ => {
            let v = (8 + (n.min(255) - 232) * 10) as u8;
            Color::rgb(v, v, v)
        }
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            self.write_char(ch);
        }
        Ok(())
    }
}

pub static CONSOLE: Mutex<Option<Console>> = Mutex::new(None);

/// Limine framebuffer'ı ile konsolu başlatır. Framebuffer yoksa `false` döner.
pub fn init() -> bool {
    let Some(resp) = crate::boot::FRAMEBUFFER.response() else {
        return false;
    };
    let Some(fb) = resp
        .framebuffers()
        .first()
        .and_then(|fb| Framebuffer::from_limine(fb))
    else {
        return false;
    };
    let mut console = Console::new(fb);
    console.clear();
    *CONSOLE.lock() = Some(console);
    true
}

/// Konsol kilidini alıp kapanışı çalıştırır (konsol yoksa `None`).
pub fn with<R>(f: impl FnOnce(&mut Console) -> R) -> Option<R> {
    crate::arch::without_interrupts(|| CONSOLE.lock().as_mut().map(f))
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use fmt::Write;
    with(|c| {
        c.hide_cursor();
        let _ = c.write_fmt(args);
        c.show_cursor();
    });
}

/// Panik sırasında kilidi zorla açar (kilit sahibi panik yaşamış olabilir).
///
/// # Güvenlik
/// Yalnızca panik işleyicisinden, sistem durdurulmadan hemen önce çağrılmalı.
pub unsafe fn force_unlock() {
    if CONSOLE.is_locked() {
        unsafe { CONSOLE.force_unlock() };
    }
}

/// Ekrana (ve seri porta) yazar.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {{
        $crate::drivers::console::_print(format_args!($($arg)*));
        $crate::drivers::serial::_print(format_args!($($arg)*));
    }};
}

/// Ekrana (ve seri porta) satır yazar.
#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::print!("{}\n", format_args!($($arg)*)));
}
