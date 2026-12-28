//! `alert`, `confirm` ve `prompt` penceresi. Betik yanıtı beklerken durduğu
//! için ayrı süreçte çalışır; yanıtı standart çıktıya yazar (`+metin`: tamam).

use larp::dil;
use gui::app::{Action, App, Ctx, KeyEv, MouseEv, key};
use gui::gfx::{Canvas, Font, Rect, wrap};
use gui::icons::Icon;
use gui::theme::*;
use gui::widgets::{Button, InputEvent, TextInput};
use larp::{String, ToString, Vec, format, print};

const W: i32 = 440;
const MAX_LINES: usize = 16;

struct Ask {
    kind: u32,
    title: String,
    lines: Vec<String>,
    input: TextInput,
    buttons: Vec<Button>,
    dirty: bool,
}

impl Ask {
    fn finish(&mut self, ok: bool, ctx: &mut Ctx) {
        if ok {
            print!("+{}", self.input.text);
        }
        ctx.actions.push(Action::Close);
    }

    fn height(&self) -> i32 {
        24 + self.lines.len() as i32 * Font::Regular.height() + if self.kind == 2 { 52 } else { 0 } + 70
    }
}

impl App for Ask {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn icon(&self) -> Icon {
        Icon::Globe
    }

    fn initial_size(&self) -> (i32, i32) {
        (W, self.height())
    }

    fn paint(&mut self, c: &mut Canvas, _focused: bool, full: bool) -> Option<Rect> {
        if !full && !core::mem::take(&mut self.dirty) {
            return None;
        }
        let all = Rect::new(0, 0, c.w, c.h);
        c.fill(all, SURFACE);
        let mut y = 24;
        for l in &self.lines {
            c.text(20, y, l, TEXT, Font::Regular);
            y += Font::Regular.height();
        }
        if self.kind == 2 {
            self.input.rect = Rect::new(20, y + 10, c.w - 40, 34);
            self.input.paint(c);
        }
        let mut x = c.w - 20;
        for b in &mut self.buttons {
            let w = b.pref_w().max(90);
            x -= w;
            b.rect = Rect::new(x, c.h - 50, w, 34);
            x -= 10;
            b.paint(c);
        }
        Some(all)
    }

    fn key(&mut self, ev: &KeyEv, ctx: &mut Ctx) {
        if !ev.pressed {
            return;
        }
        self.dirty = true;
        match ev.code {
            key::ESC => self.finish(self.kind == 0, ctx),
            key::ENTER | key::KP_ENTER => self.finish(true, ctx),
            _ if self.kind == 2 => {
                if self.input.key(ev, ctx) == InputEvent::Cancel {
                    self.finish(false, ctx);
                }
            }
            _ => {}
        }
    }

    fn mouse(&mut self, ev: &MouseEv, ctx: &mut Ctx) {
        self.dirty = true;
        if self.kind == 2 {
            self.input.mouse(ev);
        }
        let hit = self.buttons.iter_mut().position(|b| b.mouse(ev));
        if let Some(i) = hit {
            self.finish(i == 0, ctx);
        }
    }

    fn paste(&mut self, text: &str, _ctx: &mut Ctx) {
        self.input.paste(text);
        self.dirty = true;
    }
}

/// `args`: tür (0 bilgi, 1 onay, 2 metin), site, ileti, ilk değer
pub fn run(args: &[&str]) -> i32 {
    let [kind, host, text, default] = args else { return 2 };
    let kind = kind.parse().unwrap_or(0);
    let mut lines: Vec<String> = text.lines().flat_map(|l| wrap(l, Font::Regular, W - 40)).map(|l| l.to_string()).collect();
    if lines.len() > MAX_LINES {
        lines.truncate(MAX_LINES);
        lines.push("…".to_string());
    }
    let mut input = TextInput::new("");
    input.set_text(default);
    input.select_all();
    input.focused = true;
    let mut ok = Button::new(dil!("Tamam", "OK"));
    ok.accent = true;
    let mut buttons = alloc::vec![ok];
    if kind != 0 {
        buttons.push(Button::new(dil!("Vazgeç", "Cancel")));
    }
    let title = if host.is_empty() { dil!("Bu sayfa diyor ki", "This page says").to_string() } else { dil!(format!("{host} diyor ki" => "{host} says")) };
    gui::client::run(Ask { kind, title, lines, input, buttons, dirty: true })
}
