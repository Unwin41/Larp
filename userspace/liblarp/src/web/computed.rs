//! `getComputedStyle`: hesaplanmış stili CSS metnine geri yazar.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::css::{Align, Case};
use super::paint::Rect;
use super::style::*;

pub fn color(c: u32) -> String {
    let (a, r, g, b) = (c >> 24, c >> 16 & 255, c >> 8 & 255, c & 255);
    match a {
        255 => format!("rgb({r}, {g}, {b})"),
        _ => format!("rgba({r}, {g}, {b}, {})", number(((a * 1000 + 127) / 255) as f32 / 1000.0)),
    }
}

fn number(v: f32) -> String {
    let v = if v < 0.0 { -((-v * 1000.0 + 0.5) as i64) } else { (v * 1000.0 + 0.5) as i64 };
    let s = format!("{}{}.{:03}", if v < 0 { "-" } else { "" }, v.abs() / 1000, v.abs() % 1000);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn px(v: f32) -> String {
    number(v) + "px"
}

fn len(l: &Len, auto: &str) -> String {
    match l.kind {
        LenKind::MinContent => "min-content".into(),
        LenKind::MaxContent => "max-content".into(),
        LenKind::FitContent => "fit-content".into(),
        _ if l.is_auto() => auto.into(),
        _ if l.pct == 0.0 => px(l.get(None).unwrap_or(0.0)),
        _ if l.px == 0.0 => number(l.pct * 100.0) + "%",
        _ => format!("calc({}% + {}px)", number(l.pct * 100.0), number(l.px)),
    }
}

fn line(l: Line) -> &'static str {
    match l {
        Line::None => "none",
        Line::Solid => "solid",
        Line::Dashed => "dashed",
        Line::Dotted => "dotted",
        Line::Double => "double",
        Line::Inset => "inset",
        Line::Outset => "outset",
    }
}

fn place(p: Place) -> &'static str {
    match p {
        Place::Auto => "auto",
        Place::Normal => "normal",
        Place::Start => "flex-start",
        Place::Center => "center",
        Place::End => "flex-end",
        Place::Stretch => "stretch",
        Place::Baseline => "baseline",
        Place::Between => "space-between",
        Place::Around => "space-around",
        Place::Evenly => "space-evenly",
    }
}

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

fn four(v: [String; 4]) -> String {
    if v[1] != v[3] {
        return v.join(" ");
    }
    let n = if v[0] != v[2] {
        3
    } else if v[0] != v[1] {
        2
    } else {
        1
    };
    v[..n].join(" ")
}

pub fn display(d: Display) -> &'static str {
    match d {
        Display::None => "none",
        Display::Contents => "contents",
        Display::Inline => "inline",
        Display::InlineBlock => "inline-block",
        Display::Block => "block",
        Display::FlowRoot => "flow-root",
        Display::ListItem => "list-item",
        Display::Flex => "flex",
        Display::InlineFlex => "inline-flex",
        Display::Grid => "grid",
        Display::InlineGrid => "inline-grid",
        Display::Table => "table",
        Display::InlineTable => "inline-table",
        Display::RowGroup => "table-row-group",
        Display::HeadGroup => "table-header-group",
        Display::FootGroup => "table-footer-group",
        Display::Row => "table-row",
        Display::Cell => "table-cell",
        Display::Caption => "table-caption",
    }
}

/// Bilinen özelliklerin sırası (`getComputedStyle(…)[i]`)
pub const NAMES: &[&str] = &[
    "align-content",
    "align-items",
    "align-self",
    "aspect-ratio",
    "background-color",
    "background-image",
    "border-bottom-color",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
    "border-bottom-style",
    "border-bottom-width",
    "border-collapse",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-top-color",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-top-style",
    "border-top-width",
    "bottom",
    "box-shadow",
    "box-sizing",
    "clear",
    "color",
    "column-gap",
    "content",
    "cursor",
    "direction",
    "display",
    "fill",
    "flex-basis",
    "flex-direction",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "float",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "height",
    "justify-content",
    "left",
    "letter-spacing",
    "line-height",
    "list-style-type",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "object-fit",
    "opacity",
    "order",
    "outline-width",
    "overflow-x",
    "overflow-y",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "pointer-events",
    "position",
    "right",
    "row-gap",
    "text-align",
    "text-decoration-line",
    "text-indent",
    "text-overflow",
    "text-transform",
    "top",
    "transform",
    "transition-duration",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "word-break",
    "word-spacing",
    "z-index",
];

/// `r`: öğenin kenarlık kutusu (yerleşmediyse None). Bilinmeyen özellik boş dizedir.
pub fn value(s: &Style, name: &str, r: Option<Rect>) -> String {
    if let Some(v) = name.starts_with("--").then(|| s.vars.get(name)) {
        return v.map(|v| v.trim().to_string()).unwrap_or_default();
    }
    if let Some((side, rest)) = SIDES.iter().enumerate().find_map(|(i, n)| Some((i, name.split_once('-').and_then(|(_, r)| r.strip_prefix(n))?))) {
        let e = &s.border[side];
        match (name.split('-').next().unwrap_or(""), rest) {
            ("margin", "") => return len(&s.margin[side], "0px"),
            ("padding", "") => return len(&s.padding[side], "0px"),
            ("border", "-width") => return px(e.used()),
            ("border", "-style") => return line(e.line).into(),
            ("border", "-color") => return color(e.color.unwrap_or(s.color)),
            ("border", "") => return format!("{} {} {}", px(e.used()), line(e.line), color(e.color.unwrap_or(s.color))),
            _ => {}
        }
    }
    let inline = s.display == Display::Inline;
    let (edges, pads) = (s.edges(), [0, 1, 2, 3].map(|i| s.padding[i].or0(0.0)));
    let used = |axis: usize, l: &Len| match r {
        Some(r) if !inline => {
            let whole = if axis == 0 { r.w } else { r.h };
            let (a, b) = if axis == 0 { (1, 3) } else { (0, 2) };
            px(if s.border_box { whole } else { (whole - edges[a] - edges[b] - pads[a] - pads[b]).max(0.0) })
        }
        _ => len(l, "auto"),
    };
    let word = |w: &str| w.to_string();
    let overflow = |clip: bool, scroll: bool| {
        word(if scroll {
            "auto"
        } else if clip {
            "hidden"
        } else {
            "visible"
        })
    };
    match name {
        "display" => word(display(s.display)),
        "position" => word(match s.position {
            Position::Static => "static",
            Position::Relative => "relative",
            Position::Absolute => "absolute",
            Position::Fixed => "fixed",
            Position::Sticky => "sticky",
        }),
        "float" | "css-float" => word(match s.float {
            Float::None => "none",
            Float::Left => "left",
            Float::Right => "right",
        }),
        "clear" => word(match s.clear {
            (false, false) => "none",
            (true, false) => "left",
            (false, true) => "right",
            _ => "both",
        }),
        "width" => used(0, &s.width),
        "height" => used(1, &s.height),
        "min-width" => len(&s.min_w, "auto"),
        "min-height" => len(&s.min_h, "auto"),
        "max-width" => len(&s.max_w, "none"),
        "max-height" => len(&s.max_h, "none"),
        "top" | "right" | "bottom" | "left" => len(&s.inset[SIDES.iter().position(|n| *n == name).unwrap_or(0)], "auto"),
        "margin" => four([0, 1, 2, 3].map(|i| len(&s.margin[i], "0px"))),
        "padding" => four([0, 1, 2, 3].map(|i| len(&s.padding[i], "0px"))),
        "border-width" => four([0, 1, 2, 3].map(|i| px(s.border[i].used()))),
        "border-style" => four([0, 1, 2, 3].map(|i| line(s.border[i].line).into())),
        "border-color" => four([0, 1, 2, 3].map(|i| color(s.border[i].color.unwrap_or(s.color)))),
        "border-radius" => four([0, 1, 2, 3].map(|i| len(&s.radius[i], "0px"))),
        "border-top-left-radius" => len(&s.radius[0], "0px"),
        "border-top-right-radius" => len(&s.radius[1], "0px"),
        "border-bottom-right-radius" => len(&s.radius[2], "0px"),
        "border-bottom-left-radius" => len(&s.radius[3], "0px"),
        "border-collapse" => word(if s.collapse { "collapse" } else { "separate" }),
        "outline-width" => px(s.outline.used()),
        "box-sizing" => word(if s.border_box { "border-box" } else { "content-box" }),
        "aspect-ratio" => s.aspect.map_or(word("auto"), |a| number(a) + " / 1"),
        "color" => color(s.color),
        "background-color" => color(s.bg),
        "background-image" => s.layers.first().map_or(word("none"), |l| match &l.picture {
            Picture::None => word("none"),
            Picture::Url(u) => format!("url(\"{u}\")"),
            Picture::Linear { .. } => word("linear-gradient()"),
            Picture::Radial { .. } => word("radial-gradient()"),
        }),
        "fill" => s.fill.map_or(word("rgb(0, 0, 0)"), color),
        "opacity" => number(s.opacity),
        "visibility" => word(if s.hidden { "hidden" } else { "visible" }),
        "z-index" => s.z.map_or(word("auto"), |z| z.to_string()),
        "overflow-x" => overflow(s.clip_x, s.scroll_x),
        "overflow-y" => overflow(s.clip_y, s.scroll_y),
        "overflow" => {
            let (x, y) = (overflow(s.clip_x, s.scroll_x), overflow(s.clip_y, s.scroll_y));
            if x == y { x } else { format!("{x} {y}") }
        }
        "pointer-events" => word(if s.inert { "none" } else { "auto" }),
        "cursor" => word("auto"),
        "direction" => word("ltr"),
        "font-size" => px(s.font_size),
        "font-weight" => s.weight.to_string(),
        "font-style" => word(if s.italic { "italic" } else { "normal" }),
        "font-family" => super::fonts::get(s.web).map(|f| alloc::format!("\"{}\", ", f.name)).unwrap_or_default() + match s.family {
            Family::Sans => "sans-serif",
            Family::Serif => "serif",
            Family::Mono => "monospace",
            Family::Ui => "system-ui",
        },
        "line-height" => match s.line_height {
            LineHeight::Normal => word("normal"),
            LineHeight::Times(k) => px(k * s.font_size),
            LineHeight::Px(v) => px(v),
        },
        "letter-spacing" => {
            if s.letter == 0.0 {
                word("normal")
            } else {
                px(s.letter)
            }
        }
        "word-spacing" => px(s.word),
        "text-align" => word(if s.justify {
            "justify"
        } else {
            match s.align {
                Align::Left => "start",
                Align::Center => "center",
                Align::Right => "right",
            }
        }),
        "text-indent" => len(&s.indent, "0px"),
        "text-transform" => word(match s.case {
            Case::None => "none",
            Case::Upper => "uppercase",
            Case::Lower => "lowercase",
            Case::Title => "capitalize",
        }),
        "text-overflow" => word(if s.ellipsis { "ellipsis" } else { "clip" }),
        "text-decoration-line" | "text-decoration" => {
            let v: Vec<&str> = [(s.underline, "underline"), (s.overline, "overline"), (s.strike, "line-through")].iter().filter(|x| x.0).map(|x| x.1).collect();
            if v.is_empty() { word("none") } else { v.join(" ") }
        }
        "white-space" => word(match s.space {
            Space::Normal => "normal",
            Space::Nowrap => "nowrap",
            Space::Pre => "pre",
            Space::PreWrap => "pre-wrap",
            Space::PreLine => "pre-line",
        }),
        "word-break" => word(if s.break_all { "break-all" } else { "normal" }),
        "vertical-align" => match s.valign {
            VAlign::Baseline => word("baseline"),
            VAlign::Sub => word("sub"),
            VAlign::Super => word("super"),
            VAlign::Top => word("top"),
            VAlign::Middle => word("middle"),
            VAlign::Bottom => word("bottom"),
            VAlign::TextTop => word("text-top"),
            VAlign::TextBottom => word("text-bottom"),
            VAlign::Shift(v) => px(v),
        },
        "list-style-type" => match s.marker {
            Marker::None => word("none"),
            Marker::Disc => word("disc"),
            Marker::Circle => word("circle"),
            Marker::Square => word("square"),
            _ => word("decimal"),
        },
        "object-fit" => word(match s.fit {
            Fit::Fill => "fill",
            Fit::Contain => "contain",
            Fit::Cover => "cover",
            Fit::None => "none",
            Fit::ScaleDown => "scale-down",
        }),
        "transform" => {
            if let Some(t) = &s.turn {
                let (x, y) = r.map_or((t.t.0, t.t.1), |r| t.offset(r.w, r.h));
                let v: Vec<String> = t.m.iter().chain(&[x, y]).map(|v| number((v * 1e6 + 0.5 * v.signum()) as i64 as f32 / 1e6)).collect();
                return format!("matrix({})", v.join(", ")).into();
            }
            let (x, y) = r.map_or((s.shift.0.or0(0.0), s.shift.1.or0(0.0)), |r| (s.shift.0.or0(r.w), s.shift.1.or0(r.h)));
            if (x, y) == (0.0, 0.0) { word("none") } else { format!("matrix(1, 0, 0, 1, {}, {})", number(x), number(y)) }
        }
        "box-shadow" => s.shadows.first().map_or(word("none"), |h| format!("{} {} {} {} {}", color(h.color.unwrap_or(s.color)), px(h.x), px(h.y), px(h.blur), px(h.spread))),
        "flex-direction" => word(match (s.flex_col, s.reverse) {
            (false, false) => "row",
            (false, true) => "row-reverse",
            (true, false) => "column",
            (true, true) => "column-reverse",
        }),
        "flex-wrap" => word(if s.wrap_reverse {
            "wrap-reverse"
        } else if s.wrap {
            "wrap"
        } else {
            "nowrap"
        }),
        "flex-grow" => number(s.grow),
        "flex-shrink" => number(s.shrink),
        "flex-basis" => len(&s.basis, "auto"),
        "order" => s.order.to_string(),
        "row-gap" => len(&s.gap.0, "normal"),
        "column-gap" => len(&s.gap.1, "normal"),
        "justify-content" => word(place(s.justify_content)),
        "align-content" => word(place(s.align_content)),
        "align-items" => word(place(s.align_items)),
        "align-self" => word(place(s.align_self)),
        "content" => s.content.as_ref().map_or(word("normal"), |c| format!("\"{}\"", c.replace('"', "\\\""))),
        "transition-duration" | "animation-duration" | "transition-delay" | "animation-delay" => word("0s"),
        "animation-name" => word("none"),
        "transition-property" => word("all"),
        "will-change" => word("auto"),
        _ => String::new(),
    }
}

/// `CSS.supports(ad, değer)`; ad ve değer tanınıyorsa doğrudur.
pub fn supports(name: &str, value: &str) -> bool {
    !value.trim().is_empty() && supports_query(&format!("({name}: {value})"))
}
