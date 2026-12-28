//! `<canvas>`: `CanvasRenderingContext2D`nin yerel yarısı. Bağlamlar burada,
//! yüzeyler (pikseller) belgeyle birlikte durur; çizimi `gui::tuval` yapar.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use gui::image::{Image, encode_png};
use gui::text::Family;
use gui::tuval::{Blend, Cap, Context, Ink, Matrix, Mode, Shape, Tile};
use gui::webview::type_of;
use js::{Args, Obj, Res, Value, Vm};
use larp::web::boxes::canvas_size;
use larp::web::color;
use larp::web::html::NodeId;
use larp::web::style::{self, Media, Style};
use larp::web::url::Url;

use super::dugum::{arg, as_node, node, with};
use super::{St, origin};

pub type Surfaces = Rc<RefCell<BTreeMap<NodeId, Rc<Image>>>>;

/// Bir yüzeyin ve hepsinin en çok pikseli
const ONE_MAX: u64 = 16 << 20;
const ALL_MAX: usize = 48 << 20;
/// Saklanan desen sayısı
const TILES_MAX: usize = 512;

#[derive(Default)]
pub struct Drawing {
    c: Context,
    /// Başka sitenin resmi çizildi: pikseller okunamaz
    tainted: bool,
}

/// Rengin betikte görünen yazılışı
fn name(c: u32) -> String {
    let (a, r, g, b) = (c >> 24, c >> 16 & 0xff, c >> 8 & 0xff, c & 0xff);
    if a == 255 {
        return format!("#{r:02x}{g:02x}{b:02x}");
    }
    // Sekiz bite geri dönen en kısa saydamlık
    let k = (a * 1000 + 127) / 255;
    let short = (k + 5) / 10;
    let t = if (short * 255 + 50) / 100 == a { format!("{:03}", short * 10) } else { format!("{k:03}") };
    let t = t.trim_end_matches('0');
    if t.is_empty() { format!("rgba({r}, {g}, {b}, 0)") } else { format!("rgba({r}, {g}, {b}, 0.{t})") }
}

impl St {
    /// Bağlam ve yüzeyiyle çalışır; yüzey ilk çizimde ayrılır.
    fn draw<R>(&mut self, n: NodeId, f: impl FnOnce(&mut Drawing, &mut Image) -> R) -> Option<R> {
        let view = self.view.as_ref()?;
        let map = view.surfaces();
        let mut map = map.borrow_mut();
        if !map.contains_key(&n) {
            let (w, h) = canvas_size(view.tree(), n);
            let area = w as u64 * h as u64;
            let used: usize = map.values().map(|i| i.px.len()).sum();
            if area == 0 || area > ONE_MAX || w > 32767 || h > 32767 {
                return None;
            }
            if used + area as usize > ALL_MAX / 2 {
                // Kullanılmayan öğeler bu girişin sonunda atılsın
                self.made = usize::MAX / 2;
            }
            if used + area as usize > ALL_MAX {
                return None;
            }
            map.insert(n, Rc::new(Image::new(w as i32, h as i32, 0)));
        }
        let d = self.contexts.entry(n).or_default();
        Some(f(d, Rc::make_mut(map.get_mut(&n)?)))
    }

    /// Resim kaynağı: yüzey ya da yüklenmiş resim; (resim, doğal boyut, yabancı mı)
    fn source(&mut self, v: &Value, n: Option<NodeId>) -> Option<(Rc<Image>, (f32, f32), bool)> {
        if let Some(n) = n {
            self.draw(n, |_, _| ())?;
            let map = self.view.as_ref()?.surfaces();
            let img = map.borrow().get(&n)?.clone();
            let size = (img.w as f32, img.h as f32);
            return Some((img, size, self.contexts.get(&n).is_some_and(|d| d.tainted)));
        }
        let Value::Str(url) = v else { return None };
        let url = format!("{url}");
        let foreign = Url::parse(&url).is_none_or(|u| u.scheme != "data" && (origin(&u) != origin(&self.setup.url) || !u.is_http()));
        let (img, w, h) = self.view.as_mut()?.bitmap(&url)?;
        Some((img, (w, h), foreign))
    }
}

fn list(vm: &mut Vm, v: &[f32]) -> Value {
    let v = v.iter().map(|x| Value::Num(*x as f64)).collect();
    vm.array(v).into()
}

fn numbers<const K: usize>(vm: &mut Vm, a: &Args, from: usize) -> Res<[f32; K]> {
    let mut v = [0.0; K];
    for (i, x) in v.iter_mut().enumerate() {
        *x = match a.get(from + i) {
            Value::Num(n) => n as f32,
            Value::Undefined => 0.0,
            o => vm.to_num(&o)? as f32,
        };
    }
    Ok(v)
}

fn cap(v: f32) -> Cap {
    [Cap::Butt, Cap::Round, Cap::Square][(v as usize).min(2)]
}

pub fn install(vm: &mut Vm, o: Obj) {
    // Sık kullanılan sayısal işlemler tek işlevden geçer (dom.js: `OP`)
    vm.method(o, "cv", 12, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let op = vm.to_num(&a.get(1))? as u32;
        let v = numbers::<14>(vm, a, 2)?;
        if op == 0 {
            // Boyut değişti: yüzey ve bağlam baştan
            with(vm, |s| {
                if let Some(v) = &s.view {
                    v.surfaces().borrow_mut().remove(&n);
                }
                s.contexts.remove(&n);
                s.painted.insert(n);
            });
            return Ok(Value::Undefined);
        }
        let slot = v[0] as usize & 1;
        let r = with(vm, |s| {
            if matches!(op, 20 | 21 | 30..=32) {
                s.painted.insert(n);
            }
            s.draw(n, |d, img| {
                let c = &mut d.c;
                let st = &mut c.st;
                match op {
                    1 => c.save(),
                    2 => return c.restore().into(),
                    10 => c.move_to(slot, (v[1], v[2])),
                    11 => c.line_to(slot, (v[1], v[2])),
                    12 => c.quad_to(slot, (v[1], v[2]), (v[3], v[4])),
                    13 => c.cubic_to(slot, (v[1], v[2]), (v[3], v[4]), (v[5], v[6])),
                    14 => c.rect(slot, v[1], v[2], v[3], v[4]),
                    15 => c.ellipse(slot, (v[1], v[2]), v[3], v[4], v[5], v[6], v[7], v[8] != 0.0),
                    16 => c.arc_to(slot, (v[1], v[2]), (v[3], v[4]), v[5]),
                    17 => c.close(slot),
                    18 => c.begin(slot),
                    19 => c.round_rect(slot, v[1], v[2], v[3], v[4], [(v[5], v[6]), (v[7], v[8]), (v[9], v[10]), (v[11], v[12])]),
                    20 => c.fill(img, slot, v[1] != 0.0),
                    21 => c.stroke(img, slot),
                    22 => c.clip(img, slot, v[1] != 0.0),
                    23 => return c.hit(slot, (v[1], v[2]), v[3] != 0.0, v[4] != 0.0).into(),
                    30 => c.fill_rect(img, v[0], v[1], v[2], v[3]),
                    31 => c.stroke_rect(img, v[0], v[1], v[2], v[3]),
                    32 => c.clear_rect(img, v[0], v[1], v[2], v[3]),
                    40 => st.m = Matrix([v[0], v[1], v[2], v[3], v[4], v[5]]),
                    41 => st.m = st.m.then(Matrix([v[0], v[1], v[2], v[3], v[4], v[5]])),
                    50 => st.alpha = v[0],
                    51 => st.width = v[0],
                    52 => st.cap = cap(v[0]),
                    53 => st.join = cap(v[0]),
                    54 => st.miter = v[0],
                    55 => st.shift = v[0],
                    56 => st.blur = v[0],
                    57 => st.offset = (v[0], v[1]),
                    58 => st.smooth = v[0] != 0.0,
                    59 => st.align = v[0] as u8,
                    60 => st.base = v[0] as u8,
                    _ => {}
                }
                Value::Undefined
            })
        });
        Ok(r.unwrap_or(Value::Undefined))
    });
    vm.method(o, "cvMatrix", 1, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let m = with(vm, |s| s.contexts.get(&n).map_or(Matrix::ID, |d| d.c.st.m));
        Ok(list(vm, &m.0))
    });
    // SVG yol metni geçici yola eklenir
    vm.method(o, "cvData", 2, |vm, a| {
        let (n, t) = (node(vm, &a.get(0))?, arg(vm, a, 1)?);
        with(vm, |s| s.draw(n, |d, _| d.c.data(1, &t)));
        Ok(Value::Undefined)
    });
    vm.method(o, "cvDash", 2, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let v: Vec<f32> = vm.list_from(&a.get(1))?.iter().map(|v| if let Value::Num(x) = v { *x as f32 } else { 0.0 }).collect();
        with(vm, |s| s.draw(n, |d, _| d.c.st.dash = v));
        Ok(Value::Undefined)
    });
    vm.method(o, "cvMode", 2, |vm, a| {
        let (n, m) = (node(vm, &a.get(0))?, arg(vm, a, 1)?);
        let Some(i) = Mode::named(&m) else { return Ok(false.into()) };
        with(vm, |s| s.draw(n, |d, _| d.c.st.mode = Mode::from(i)));
        Ok(true.into())
    });
    // Renk metni → sayı, yazılış; tanınmazsa null
    vm.method(o, "color", 1, |vm, a| {
        let t = arg(vm, a, 0)?;
        let t = t.trim().to_ascii_lowercase();
        let c = if t == "currentcolor" { Some(0xff00_0000) } else { color::parse(&t) };
        let Some(c) = c else { return Ok(Value::Null) };
        let v = Vec::from([Value::Num(c as f64), Value::str(&name(c))]);
        Ok(vm.array(v).into())
    });
    // (düğüm, 0 dolgu 1 çizgi 2 gölge, renk)
    vm.method(o, "cvInk", 3, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let [k, c] = [vm.to_num(&a.get(1))?, vm.to_num(&a.get(2))?].map(|v| v as u32);
        with(vm, |s| {
            s.draw(n, |d, _| match k {
                0 => d.c.st.fill = Ink::Color(c),
                1 => d.c.st.stroke = Ink::Color(c),
                _ => d.c.st.shadow = c,
            })
        });
        Ok(Value::Undefined)
    });
    // (düğüm, hangisi, tür, sayılar, [konum, renk, …])
    vm.method(o, "cvBlend", 5, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let [k, t] = [vm.to_num(&a.get(1))?, vm.to_num(&a.get(2))?].map(|v| v as u32);
        let mut nums = [Vec::new(), Vec::new()];
        for (i, l) in nums.iter_mut().enumerate() {
            *l = vm.list_from(&a.get(3 + i))?.iter().map(|v| if let Value::Num(x) = v { *x } else { 0.0 }).collect::<Vec<f64>>();
        }
        let g = |i: usize| nums[0].get(i).copied().unwrap_or(0.0) as f32;
        let shape = match t {
            0 => Shape::Linear([g(0), g(1), g(2), g(3)]),
            1 => Shape::Radial([g(0), g(1), g(2), g(3), g(4), g(5)]),
            _ => Shape::Conic([g(0), g(1), g(2)]),
        };
        let stops = nums[1].chunks_exact(2).map(|p| (p[0] as f32, p[1] as u32)).collect();
        let ink = Ink::Blend(Rc::new(Blend::new(shape, stops)));
        with(vm, |s| s.draw(n, |d, _| if k == 0 { d.c.st.fill = ink } else { d.c.st.stroke = ink }));
        Ok(Value::Undefined)
    });
    // Desen için resmin o anki hali saklanır: numara ya da null
    vm.method(o, "cvPattern", 1, |vm, a| {
        let v = a.get(0);
        let n = as_node(vm, &v);
        Ok(with(vm, |s| {
            let Some((img, size, foreign)) = s.source(&v, n) else { return Value::Null };
            let img = if (img.w as f32, img.h as f32) == size { img } else { Rc::new(img.scaled(size.0 as i32, size.1 as i32)) };
            if s.tiles.len() >= TILES_MAX {
                return Value::Null;
            }
            s.tiles.push(img);
            Value::Num((s.tiles.len() * 2 + foreign as usize) as f64)
        }))
    });
    // (düğüm, hangisi, desen, yatay, dikey, dönüşüm…)
    vm.method(o, "cvTile", 11, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let v = numbers::<10>(vm, a, 1)?;
        let id = v[1] as usize;
        with(vm, |s| {
            let Some(img) = s.tiles.get((id / 2).wrapping_sub(1)).cloned() else { return };
            let ink = Ink::Tile(Rc::new(Tile { img, across: v[2] != 0.0, down: v[3] != 0.0, m: Matrix([v[4], v[5], v[6], v[7], v[8], v[9]]) }));
            s.draw(n, |d, _| {
                d.tainted |= id & 1 == 1;
                if v[0] == 0.0 { d.c.st.fill = ink } else { d.c.st.stroke = ink }
            });
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "cvFont", 2, |vm, a| {
        let (n, t) = (node(vm, &a.get(0))?, arg(vm, a, 1)?);
        let (w, h) = with(vm, |s| s.view.as_ref().map_or((0.0, 0.0), |v| v.viewport()));
        let names = with(vm, |s| s.view.as_ref().map(|v| v.fonts()).unwrap_or_default());
        let base = Style { font_size: 10.0, ..Style::initial() };
        let Some(f) = style::font_of(&t, &base, &Media { width: w, height: h }, &names) else { return Ok(Value::Null) };
        let t = type_of(&f, 1.0);
        with(vm, |s| s.draw(n, |d, _| (d.c.st.px, d.c.st.family, d.c.st.style, d.c.st.web, d.c.st.weight) = (f.font_size, t.family, t.style, t.web, t.weight)));
        let family = match t.family {
            Family::Serif => "serif",
            Family::Mono => "monospace",
            _ => "sans-serif",
        };
        let px = format!("{}{}{}px {family}", if f.italic { "italic " } else { "" }, if f.bold() { "bold " } else { "" }, f.font_size);
        Ok(Value::str(&px))
    });
    // (yazı tipi, metin): gereken ailelerin bilinip bilinmediği ve gelmemiş dosyaları; metin verilmezse bütün eksikler
    vm.method(o, "fontNeeds", 2, |vm, a| {
        super::gorunum::fresh(vm);
        let names = with(vm, |s| s.view.as_ref().map(|v| v.fonts()).unwrap_or_default());
        let mut known: Vec<String> = names.values().filter_map(|i| larp::web::fonts::get(*i)).flat_map(|s| s.faces.iter().flat_map(|f| f.src.clone()).collect::<Vec<_>>()).collect();
        if !a.get(0).is_nullish() {
            let (t, text) = (arg(vm, a, 0)?, arg(vm, a, 1)?);
            let base = Style { font_size: 10.0, ..Style::initial() };
            let Some(f) = style::font_of(&t, &base, &Media { width: 0.0, height: 0.0 }, &names) else { return Ok(Value::Null) };
            let Some(set) = larp::web::fonts::get(f.web) else { return Ok(false.into()) };
            let old = gui::text::missing();
            gui::text::forget_missing();
            type_of(&f, 1.0).width(&text);
            let now = gui::text::missing();
            old.iter().for_each(|u| gui::text::still_missing(u));
            known.retain(|u| now.contains(u) && set.faces.iter().any(|f| f.src.contains(u)));
        } else {
            let now = gui::text::missing();
            known.retain(|u| now.contains(u));
        }
        known.sort();
        known.dedup();
        let v = known.iter().map(|u| Value::str(u)).collect();
        Ok(vm.array(v).into())
    });
    // (adres, baytlar | null): yazı tipini tanıtır; okunabildiyse `true`
    vm.method(o, "addFont", 2, |vm, a| {
        let (u, v) = (arg(vm, a, 0)?, a.get(1));
        let face = vm.bytes_of(&v).and_then(|b| gui::ttf::Face::parse(b.to_vec()));
        let ok = face.is_some();
        gui::text::add_web(&u, face);
        with(vm, |s| s.out.push(super::Command::Fonts));
        Ok(ok.into())
    });
    vm.method(o, "cvText", 6, |vm, a| {
        let (n, t) = (node(vm, &a.get(0))?, arg(vm, a, 1)?);
        let [x, y, line] = numbers::<3>(vm, a, 2)?;
        let most = match a.get(5) {
            Value::Undefined => None,
            v => Some(vm.to_num(&v)? as f32),
        };
        with(vm, |s| {
            s.painted.insert(n);
            s.draw(n, |d, img| d.c.text(img, &t, (x, y), line != 0.0, most))
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "cvMeasure", 2, |vm, a| {
        let (n, t) = (node(vm, &a.get(0))?, arg(vm, a, 1)?);
        let v = with(vm, |s| s.draw(n, |d, _| d.c.measure(&t))).unwrap_or_default();
        Ok(list(vm, &v))
    });
    // Kaynağın boyutu ya da null
    vm.method(o, "cvSize", 1, |vm, a| {
        let v = a.get(0);
        let n = as_node(vm, &v);
        match with(vm, |s| s.source(&v, n)) {
            Some((_, (w, h), _)) => Ok(list(vm, &[w, h])),
            None => Ok(Value::Null),
        }
    });
    // (düğüm, kaynak, sx sy sw sh, dx dy dw dh)
    vm.method(o, "cvDraw", 10, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let v = a.get(1);
        let from = as_node(vm, &v);
        let p = numbers::<8>(vm, a, 2)?;
        with(vm, |s| {
            let Some((img, (w, h), foreign)) = s.source(&v, from) else { return };
            let (kx, ky) = (img.w as f32 / w, img.h as f32 / h);
            s.painted.insert(n);
            s.draw(n, |d, to| {
                d.tainted |= foreign;
                d.c.image(to, &img, [p[0] * kx, p[1] * ky, p[2] * kx, p[3] * ky], [p[4], p[5], p[6], p[7]]);
            });
        });
        Ok(Value::Undefined)
    });
    // (düğüm, x y w h) → RGBA; yabancı resim çizilmişse null
    vm.method(o, "cvGet", 5, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let [x, y, w, h] = numbers::<4>(vm, a, 1)?.map(|v| v as i32);
        let size = w as i64 * h as i64;
        if !(1..=ONE_MAX as i64).contains(&size) {
            return Err(vm.range_error("Out of memory at ImageData creation"));
        }
        let mut out = alloc::vec![0u8; size as usize * 4];
        let clean = with(vm, |s| {
            s.draw(n, |d, img| {
                for j in (0..h).filter(|j| (0..img.h).contains(&y.saturating_add(*j))) {
                    for i in (0..w).filter(|i| (0..img.w).contains(&x.saturating_add(*i))) {
                        let p = img.px[((y + j) * img.w + x + i) as usize];
                        let at = ((j * w + i) * 4) as usize;
                        out[at..at + 4].copy_from_slice(&p.rotate_left(8).to_be_bytes());
                    }
                }
                !d.tainted
            })
        });
        if clean == Some(false) { Ok(Value::Null) } else { Ok(vm.buffer(out).into()) }
    });
    // (düğüm, RGBA, genişlik, yükseklik, dx dy, sx sy sw sh)
    vm.method(o, "cvPut", 10, |vm, a| {
        let n = node(vm, &a.get(0))?;
        let v = a.get(1);
        let [w, h, dx, dy, sx, sy, sw, sh] = numbers::<8>(vm, a, 2)?.map(|v| v as i32);
        let Some(data) = vm.bytes_of(&v).filter(|b| b.len() as i64 >= w as i64 * h as i64 * 4) else { return Ok(Value::Undefined) };
        with(vm, |s| {
            s.painted.insert(n);
            s.draw(n, |_, img| {
                for j in sy.max(0)..sy.saturating_add(sh).min(h) {
                    for i in sx.max(0)..sx.saturating_add(sw).min(w) {
                        let (x, y) = (dx.saturating_add(i), dy.saturating_add(j));
                        if x >= 0 && y >= 0 && x < img.w && y < img.h {
                            let at = ((j * w + i) * 4) as usize;
                            let p = u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
                            img.px[(y * img.w + x) as usize] = p.rotate_right(8);
                        }
                    }
                }
            })
        });
        Ok(Value::Undefined)
    });
    // PNG; yabancı resim çizilmişse null, yüzey yoksa undefined
    vm.method(o, "cvPng", 1, |vm, a| {
        let n = node(vm, &a.get(0))?;
        match with(vm, |s| s.draw(n, |d, img| (!d.tainted).then(|| encode_png(img)))) {
            None => Ok(Value::Undefined),
            Some(None) => Ok(Value::Null),
            Some(Some(b)) => Ok(vm.buffer(b).into()),
        }
    });
}
