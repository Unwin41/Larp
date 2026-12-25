//! CSS renkleri: adlar, `#rgb`, `rgb()`, `hsl()`, `hwb()`, `oklch()`, `oklab()`,
//! `lab()`, `lch()`, `color-mix()`. Sonuç 0xAARRGGBB'dir.

use alloc::string::String;
use alloc::vec::Vec;

use super::num;
use super::selector::split_top;

pub const TRANSPARENT: u32 = 0;

/// (ad, 0xRRGGBB), ada göre sıralı
static NAMES: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a), ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c), ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f),
    ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5), ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000),
    ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8), ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

fn pack(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let q = |v: f32| (num::clamp(v, 0.0, 1.0) * 255.0 + 0.5) as u32;
    q(a) << 24 | q(r) << 16 | q(g) << 8 | q(b)
}

fn unpack(c: u32) -> [f32; 4] {
    [16, 8, 0, 24].map(|s| (c >> s & 255) as f32 / 255.0)
}

fn hue(h: f32, s: f32, l: f32) -> [f32; 3] {
    let h = num::rem(h, 360.0);
    [0.0, 8.0, 4.0].map(|n| {
        let k = num::rem(n + h / 30.0, 12.0);
        l - s * l.min(1.0 - l) * num::clamp((k - 3.0).min(9.0 - k), -1.0, 1.0)
    })
}

fn gamma(v: f32) -> f32 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * num::pow(v, 1.0 / 2.4) - 0.055 }
}

fn oklab(l: f32, a: f32, b: f32) -> [f32; 3] {
    let c = |x: f32| x * x * x;
    let (l, m, s) = (c(l + 0.396_337_78 * a + 0.215_803_76 * b), c(l - 0.105_561_346 * a - 0.063_854_17 * b), c(l - 0.089_484_18 * a - 1.291_485_5 * b));
    [4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s, -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s, -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s].map(gamma)
}

fn lab(l: f32, a: f32, b: f32) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let f = |t: f32| if t * t * t > 0.008856 { t * t * t } else { (116.0 * t - 16.0) / 903.3 };
    // D50 beyazından doğrudan sRGB'ye
    let (x, y, z) = (0.9643 * f(fy + a / 500.0), f(fy), 0.8251 * f(fy - b / 200.0));
    [3.1338561 * x - 1.6168667 * y - 0.4906146 * z, -0.9787684 * x + 1.9161415 * y + 0.0334540 * z, 0.0719453 * x - 0.2289914 * y + 1.4052427 * z].map(gamma)
}

/// Sayı ya da yüzde; yüzde `full`'un oranıdır
fn component(s: &str, full: f32) -> Option<f32> {
    if s == "none" {
        return Some(0.0);
    }
    match s.strip_suffix('%') {
        Some(p) => num::parse(p).map(|v| v * full / 100.0),
        None => num::parse(s),
    }
}

fn angle(s: &str) -> Option<f32> {
    for (unit, k) in [("deg", 1.0), ("grad", 0.9), ("rad", 57.295_78), ("turn", 360.0)] {
        if let Some(n) = s.strip_suffix(unit) {
            return num::parse(n).map(|v| v * k);
        }
    }
    if s == "none" { Some(0.0) } else { num::parse(s) }
}

/// Renk bileşenlerindeki `calc(…)` ifadelerini sayıya indirger; yüzde yüzde kalır.
fn fold(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("calc(") {
        out.push_str(&rest[..i]);
        let body = &rest[i + 4..];
        let mut depth = 0;
        let end = body.bytes().position(|b| {
            depth += (b == b'(') as i32 - (b == b')') as i32;
            depth == 0
        })?;
        let (v, pct) = sum(&mut body[..=end].replace("calc", "").as_str(), 0)?;
        out.push_str(&alloc::format!("{v}{}", if pct { "%" } else { "" }));
        rest = &body[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// `a + b - c`; ikinci değer: yüzde mi
fn sum(s: &mut &str, depth: usize) -> Option<(f32, bool)> {
    let (mut v, mut pct) = product(s, depth)?;
    loop {
        *s = s.trim_start();
        let k = match s.bytes().next() {
            Some(b'+') => 1.0,
            Some(b'-') => -1.0,
            _ => return Some((v, pct)),
        };
        *s = &s[1..];
        let (w, p) = product(s, depth)?;
        v += k * w;
        pct |= p;
    }
}

fn product(s: &mut &str, depth: usize) -> Option<(f32, bool)> {
    let (mut v, mut pct) = value(s, depth)?;
    loop {
        *s = s.trim_start();
        let op = s.bytes().next();
        if !matches!(op, Some(b'*' | b'/')) {
            return Some((v, pct));
        }
        *s = &s[1..];
        let (w, p) = value(s, depth)?;
        v = if op == Some(b'*') { v * w } else if w != 0.0 { v / w } else { return None };
        pct |= p;
    }
}

fn value(s: &mut &str, depth: usize) -> Option<(f32, bool)> {
    *s = s.trim_start();
    if let Some(r) = s.strip_prefix('(').filter(|_| depth < 16) {
        *s = r;
        let v = sum(s, depth + 1)?;
        *s = s.trim_start().strip_prefix(')')?;
        return Some(v);
    }
    let sign = s.starts_with(['-', '+']) as usize;
    let end = s[sign..].find(|c: char| !c.is_ascii_digit() && c != '.').map_or(s.len(), |e| e + sign);
    let v = num::parse(&s[..end])?;
    *s = s[end..].strip_prefix("deg").unwrap_or(&s[end..]);
    let pct = s.starts_with('%');
    *s = &s[pct as usize..];
    Some((v, pct))
}

/// Küçük harfli renk değeri; `currentcolor` ve tanınmayanlar None
pub fn parse(v: &str) -> Option<u32> {
    parse_at(v.trim(), 0)
}

fn parse_at(v: &str, depth: usize) -> Option<u32> {
    if let Some(h) = v.strip_prefix('#') {
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u32::from_str_radix(h, 16).ok()?;
        let wide = |n: u32| (0..4).fold(0, |a, i| a | (n >> (i * 4) & 15) * 17 << (i * 8));
        return match h.len() {
            3 => Some(0xff00_0000 | wide(n)),
            4 => Some(wide(n).rotate_right(8)),
            6 => Some(0xff00_0000 | n),
            8 => Some(n.rotate_right(8)),
            _ => None,
        };
    }
    let Some((name, args)) = v.strip_suffix(')').and_then(|v| v.split_once('(')) else {
        if v == "transparent" {
            return Some(TRANSPARENT);
        }
        return NAMES.binary_search_by(|(n, _)| (*n).cmp(v)).ok().map(|i| 0xff00_0000 | NAMES[i].1);
    };
    if depth > 4 {
        return None;
    }
    if name == "color-mix" {
        let parts = split_top(args, b',');
        let one = |s: &str| -> Option<([f32; 4], Option<f32>)> {
            let s = s.trim();
            let (c, p) = match s.rsplit_once(' ').filter(|(_, p)| p.ends_with('%')) {
                Some((c, p)) => (c, component(p, 1.0)),
                None => (s, None),
            };
            Some((unpack(parse_at(c.trim(), depth + 1)?), p))
        };
        let ((a, pa), (b, pb)) = (one(parts.get(1)?)?, one(parts.get(2)?)?);
        let pa = pa.unwrap_or(1.0 - pb.unwrap_or(0.5));
        let pb = pb.unwrap_or(1.0 - pa);
        let t = if pa + pb > 0.0 { pb / (pa + pb) } else { 0.5 };
        let alpha = a[3] * (1.0 - t) + b[3] * t;
        let ch = |i: usize| if alpha > 0.0 { (a[i] * a[3] * (1.0 - t) + b[i] * b[3] * t) / alpha } else { 0.0 };
        return Some(pack(ch(0), ch(1), ch(2), alpha * (pa + pb).min(1.0)));
    }
    if name == "light-dark" {
        return parse_at(split_top(args, b',').first()?.trim(), depth + 1);
    }
    let folded;
    let args = if args.contains("calc(") {
        folded = fold(args)?;
        folded.as_str()
    } else {
        args
    };
    let a: Vec<&str> = args.split([',', ' ', '/']).filter(|s| !s.is_empty()).collect();
    if a.len() < 3 || a[0] == "from" {
        return None;
    }
    let alpha = |i: usize| a.get(i).map_or(Some(1.0), |s| component(s, 1.0));
    let cos = |c: f32, h: f32| (c * num::cos(h * 0.017_453_293), c * num::sin(h * 0.017_453_293));
    let ([r, g, b], alpha) = match name {
        "rgb" | "rgba" => ([component(a[0], 255.0)? / 255.0, component(a[1], 255.0)? / 255.0, component(a[2], 255.0)? / 255.0], alpha(3)?),
        "hsl" | "hsla" => {
            let pct = |s: &str| num::parse(s.trim_end_matches('%')).map(|v| num::clamp(v / 100.0, 0.0, 1.0));
            (hue(angle(a[0])?, pct(a[1])?, pct(a[2])?), alpha(3)?)
        }
        "hwb" => {
            let pct = |s: &str| num::parse(s.trim_end_matches('%')).map(|v| v / 100.0);
            let (w, k) = (pct(a[1])?, pct(a[2])?);
            let c = if w + k >= 1.0 { [w / (w + k); 3] } else { hue(angle(a[0])?, 1.0, 0.5).map(|c| c * (1.0 - w - k) + w) };
            (c, alpha(3)?)
        }
        "oklab" => (oklab(component(a[0], 1.0)?, component(a[1], 0.4)?, component(a[2], 0.4)?), alpha(3)?),
        "oklch" => {
            let (x, y) = cos(component(a[1], 0.4)?, angle(a[2])?);
            (oklab(component(a[0], 1.0)?, x, y), alpha(3)?)
        }
        "lab" => (lab(component(a[0], 100.0)?, component(a[1], 125.0)?, component(a[2], 125.0)?), alpha(3)?),
        "lch" => {
            let (x, y) = cos(component(a[1], 150.0)?, angle(a[2])?);
            (lab(component(a[0], 100.0)?, x, y), alpha(3)?)
        }
        "color" if a.len() >= 4 => ([component(a[1], 1.0)?, component(a[2], 1.0)?, component(a[3], 1.0)?], alpha(4)?),
        _ => return None,
    };
    Some(pack(r, g, b, alpha))
}
