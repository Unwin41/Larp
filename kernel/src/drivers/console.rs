//! Framebuffer üzerinde metin konsolu.
//!
//! - Anti-aliased Noto Sans Mono font (Türkçe karakterler dahil)
//! - Satır kaydırma, sekme, geri silme
//! - Temel ANSI kaçış dizileri: `ESC[<n>m` (renkler, kalın), `ESC[2J` (temizle), `ESC[H` (başa git)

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

const FONT_HEIGHT: RasterHeight = RasterHeight::Size16;
const LINE_SPACING: usize = 2;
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
    fg: Color,
    bg: Color,
    default_fg: Color,
    default_bg: Color,
    bold: bool,
    esc: EscState,
    esc_params: [u16; 8],
    esc_count: usize,
}

impl Console {
    pub fn new(fb: Framebuffer) -> Self {
        let cell_w = get_raster_width(FontWeight::Regular, FONT_HEIGHT);
        let cell_h = FONT_HEIGHT.val() + LINE_SPACING;
        let mut c = Self {
            fb,
            top: PADDING,
            col: 0,
            row: 0,
            cols: 0,
            rows: 0,
            cell_w,
            cell_h,
            fg: palette::FOREGROUND,
            bg: palette::BACKGROUND,
            default_fg: palette::FOREGROUND,
            default_bg: palette::BACKGROUND,
            bold: false,
            esc: EscState::Normal,
            esc_params: [0; 8],
            esc_count: 0,
        };
        c.recompute_grid();
        c
    }

    fn recompute_grid(&mut self) {
        self.cols = (self.fb.width.saturating_sub(2 * PADDING) / self.cell_w).max(1);
        self.rows = (self.fb.height.saturating_sub(self.top + PADDING) / self.cell_h).max(1);
        self.col = self.col.min(self.cols - 1);
        self.row = self.row.min(self.rows - 1);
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

    #[allow(dead_code)]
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
        self.col = 0;
        self.row = 0;
    }

    /// Yalnızca metin alanını temizler.
    pub fn clear_text_area(&mut self) {
        let h = self.fb.height - self.top;
        self.fb.fill_rect(0, self.top, self.fb.width, h, self.bg);
        self.col = 0;
        self.row = 0;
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

    fn put_char_at(&mut self, ch: char, col: usize, row: usize) {
        let (x, y) = self.cell_origin(col, row);
        let weight = if self.bold {
            FontWeight::Bold
        } else {
            FontWeight::Regular
        };
        // Satır aralığını da arka planla doldur.
        self.fb
            .fill_rect(x, y + FONT_HEIGHT.val(), self.cell_w, LINE_SPACING, self.bg);
        let style = TextStyle {
            weight,
            size: FONT_HEIGHT,
            fg: self.fg,
            bg: self.bg,
        };
        Self::draw_glyph_cell(&mut self.fb, x, y, ch, style, self.cell_h);
    }

    fn newline(&mut self) {
        self.col = 0;
        if self.row + 1 < self.rows {
            self.row += 1;
        } else {
            self.scroll_up();
        }
    }

    fn scroll_up(&mut self) {
        let text_h = self.rows * self.cell_h;
        // Metin alanını bir satır yukarı kaydır, en alt satırı temizle.
        self.fb
            .copy_rows(self.top + self.cell_h, self.top, text_h - self.cell_h);
        let (_, y) = self.cell_origin(0, self.rows - 1);
        self.fb.fill_rect(0, y, self.fb.width, self.cell_h, self.bg);
    }

    pub fn write_char(&mut self, ch: char) {
        match self.esc {
            EscState::Escape => {
                if ch == '[' {
                    self.esc = EscState::Csi;
                    self.esc_params = [0; 8];
                    self.esc_count = 0;
                } else {
                    self.esc = EscState::Normal;
                }
                return;
            }
            EscState::Csi => {
                self.handle_csi(ch);
                return;
            }
            EscState::Normal => {}
        }

        match ch {
            '\x1b' => self.esc = EscState::Escape,
            '\n' => self.newline(),
            '\r' => self.col = 0,
            '\t' => {
                let next = (self.col / TAB_WIDTH + 1) * TAB_WIDTH;
                while self.col < next.min(self.cols) {
                    self.write_char(' ');
                }
            }
            '\x08' => {
                if self.col > 0 {
                    self.col -= 1;
                    self.put_char_at(' ', self.col, self.row);
                }
            }
            c if c.is_control() => {}
            c => {
                if self.col >= self.cols {
                    self.newline();
                }
                self.put_char_at(c, self.col, self.row);
                self.col += 1;
            }
        }
    }

    fn handle_csi(&mut self, ch: char) {
        match ch {
            '0'..='9' => {
                if self.esc_count == 0 {
                    self.esc_count = 1;
                }
                let i = self.esc_count - 1;
                if i < self.esc_params.len() {
                    let digit = ch as u16 - '0' as u16;
                    self.esc_params[i] =
                        self.esc_params[i].saturating_mul(10).saturating_add(digit);
                }
            }
            ';' => {
                if self.esc_count == 0 {
                    self.esc_count = 1;
                }
                self.esc_count = (self.esc_count + 1).min(self.esc_params.len());
            }
            'm' => {
                let n = self.esc_count.max(1);
                for i in 0..n {
                    self.apply_sgr(self.esc_params[i]);
                }
                self.esc = EscState::Normal;
            }
            'J' => {
                if self.esc_params[0] == 2 {
                    self.clear_text_area();
                }
                self.esc = EscState::Normal;
            }
            'H' => {
                self.row = (self.esc_params[0].max(1) as usize - 1).min(self.rows - 1);
                self.col = (self.esc_params[1].max(1) as usize - 1).min(self.cols - 1);
                self.esc = EscState::Normal;
            }
            _ => self.esc = EscState::Normal,
        }
    }

    fn apply_sgr(&mut self, code: u16) {
        match code {
            0 => {
                self.fg = self.default_fg;
                self.bg = self.default_bg;
                self.bold = false;
            }
            1 => self.bold = true,
            22 => self.bold = false,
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
        let _ = c.write_fmt(args);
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
