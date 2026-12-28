//! Yerleşimle ilgili sorular: öğelerin yeri, kaydırma, hesaplanmış stil.
//! Ağaç son yerleşimden beri değiştiyse önce yeniden yerleştirilir.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use js::{Args, Obj, Res, Value, Vm};
use larp::web::computed;
use larp::web::html::{BODY, HTML, Kind, NONE, NodeId};
use larp::web::motion::{Ease, Timing};
use larp::web::paint::Rect;
use larp::web::style::{self, Display, Position, Space, Style};

use super::dugum::{arg, node, with, wrap_opt};
use super::{LAYOUT_MS, St};

/// Yerleşimi tazeler; bir girişte çok uzarsa eskisi kullanılır.
pub fn fresh(vm: &Vm) {
    with(vm, |s| {
        if s.laid == s.version || s.spent > LAYOUT_MS {
            return;
        }
        let t = s.clock.uptime();
        if let Some(v) = &mut s.view {
            v.layout();
        }
        s.spent += s.clock.uptime() - t;
        s.laid = s.version;
    });
}

impl St {
    /// Kenarlık kutusu, sayfa koordinatında (kaydırmalar uygulanmış) ve katmanı
    fn place(&self, n: NodeId) -> Option<(Rect, usize)> {
        self.view.as_ref()?.page().places.get(&n).map(|p| (p.r, p.layer))
    }

    /// Pencereye göre yeri
    pub fn rect(&self, n: NodeId) -> Option<Rect> {
        let (r, l) = self.place(n)?;
        Some(self.view.as_ref()?.map(l).bound(&r))
    }

    pub fn style(&self, n: NodeId) -> Option<Rc<Style>> {
        self.view.as_ref()?.style(n)
    }

    /// Öğenin kendi kaydırma katmanı ve en çok kaydırması
    fn scroller(&self, n: NodeId) -> Option<(f32, f32)> {
        self.view.as_ref()?.page().layers.iter().skip(1).find(|l| l.node == n && l.scroll != (0.0, 0.0)).map(|l| l.scroll)
    }
}

/// `innerText`: görünen metin, satırlara bölünmüş
pub fn inner_text(s: &St, n: NodeId) -> String {
    fn walk(s: &St, n: NodeId, out: &mut String, pre: bool) {
        let t = s.tree();
        match &t.nodes[n].kind {
            Kind::Text(x) if pre => out.push_str(x),
            Kind::Text(x) => {
                for c in x.chars() {
                    let c = if c.is_ascii_whitespace() { ' ' } else { c };
                    if c != ' ' || !out.is_empty() && !out.ends_with([' ', '\n']) {
                        out.push(c);
                    }
                }
            }
            Kind::Comment(_) => {}
            Kind::Fragment => t.children(n).iter().for_each(|&c| walk(s, c, out, pre)),
            Kind::Element { tag, .. } => {
                if tag == "br" {
                    out.push('\n');
                    return;
                }
                let st = s.style(n);
                let (d, pre) = match &st {
                    Some(st) => (st.display, matches!(st.space, Space::Pre | Space::PreWrap | Space::PreLine)),
                    None if t.connected(n) || matches!(tag.as_str(), "script" | "style" | "template") => return,
                    None => (Display::Inline, pre),
                };
                if d == Display::None {
                    return;
                }
                let block =
                    !matches!(d, Display::Inline | Display::InlineBlock | Display::Contents | Display::Cell | Display::InlineFlex | Display::InlineGrid | Display::InlineTable);
                let gap = |out: &mut String, k: usize| {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    if !out.is_empty() {
                        let have = out.len() - out.trim_end_matches('\n').len();
                        (have..k).for_each(|_| out.push('\n'));
                    }
                };
                let k = if tag == "p" { 2 } else { 1 };
                if block {
                    gap(out, k);
                }
                t.children(n).iter().for_each(|&c| walk(s, c, out, pre));
                if block {
                    gap(out, k);
                } else if d == Display::Cell {
                    out.push('\t');
                }
            }
        }
    }
    let mut out = String::new();
    let t = s.tree();
    let hidden = t.connected(n) && s.style(n).is_none_or(|x| x.display == Display::None);
    if hidden {
        return t.text_content(n);
    }
    t.children(n).iter().for_each(|&c| walk(s, c, &mut out, false));
    out.truncate(out.trim_end().len());
    out
}

fn numbers(vm: &mut Vm, v: &[f32]) -> Value {
    // Yarım piksel gürültüsü olmasın
    let v = v.iter().map(|x| Value::Num(((*x as f64) * 1000.0 + if *x < 0.0 { -0.5 } else { 0.5 }) as i64 as f64 / 1000.0)).collect();
    vm.array(v).into()
}

/// Öğenin `offsetParent`i
fn offset_parent(s: &St, n: NodeId) -> Option<NodeId> {
    let st = s.style(n)?;
    if n <= HTML || n == BODY || st.position == Position::Fixed || s.place(n).is_none() {
        return None;
    }
    let t = s.tree();
    let mut p = t.nodes[n].parent;
    while p != NONE {
        if p == BODY || s.style(p).is_some_and(|x| x.position != Position::Static) || st.position == Position::Static && matches!(t.tag(p), "td" | "th" | "table") {
            return t.is_element(p).then_some(p);
        }
        p = t.nodes[p].parent;
    }
    None
}

/// [clientLeft, clientTop, clientWidth, clientHeight, scrollWidth, scrollHeight, scrollLeft, scrollTop,
///  offsetWidth, offsetHeight, offsetLeft, offsetTop]
fn metrics(s: &St, n: NodeId) -> [f32; 12] {
    let Some(v) = &s.view else { return [0.0; 12] };
    let (vw, vh) = v.viewport();
    let p = v.page();
    let scroll = v.scroll();
    let r = s.rect(n).unwrap_or_default();
    let (mut ox, mut oy) = (r.x + scroll.0, r.y + scroll.1);
    if let Some(o) = offset_parent(s, n)
        && o != BODY
        && let (Some(q), Some(st)) = (s.rect(o), s.style(o))
    {
        let e = st.edges();
        (ox, oy) = (r.x - q.x - e[3], r.y - q.y - e[0]);
        let own = v.layer_scroll(o);
        (ox, oy) = (ox + own.0, oy + own.1);
    }
    if n == HTML {
        return [0.0, 0.0, vw, vh, p.width.max(vw), p.height.max(vh), scroll.0, scroll.1, r.w, r.h, 0.0, 0.0];
    }
    let Some(st) = s.style(n).filter(|x| x.display != Display::Inline && r != Rect::default()) else {
        return [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, r.w, r.h, ox, oy];
    };
    let e = st.edges();
    let (cw, ch) = ((r.w - e[1] - e[3]).max(0.0), (r.h - e[0] - e[2]).max(0.0));
    let (mx, my) = s.scroller(n).unwrap_or((0.0, 0.0));
    let (sx, sy) = v.layer_scroll(n);
    let (mut sw, mut sh) = (cw + mx, ch + my);
    if (mx, my) == (0.0, 0.0) {
        // Kaydırılmayan kutunun taşan içeriği
        let t = s.tree();
        let base = s.place(n).map(|x| x.0).unwrap_or_default();
        for c in t.descendants(n).take(3000) {
            if let Some(q) = p.places.get(&c) {
                sw = sw.max(q.r.right() - base.x - e[3]);
                sh = sh.max(q.r.bottom() - base.y - e[0]);
            }
        }
    }
    [e[3], e[0], cw, ch, sw, sh, sx, sy, r.w, r.h, ox, oy]
}

pub fn install(vm: &mut Vm, o: Obj) {
    fn target(vm: &mut Vm, a: &Args) -> Res<NodeId> {
        let v = a.get(0);
        node(vm, &v)
    }
    vm.method(o, "rect", 1, |vm, a| {
        let n = target(vm, a)?;
        fresh(vm);
        let r = with(vm, |s| s.rect(n)).unwrap_or_default();
        Ok(numbers(vm, &[r.x, r.y, r.w, r.h]))
    });
    vm.method(o, "hasBox", 1, |vm, a| {
        let n = target(vm, a)?;
        fresh(vm);
        Ok(with(vm, |s| s.rect(n).is_some()).into())
    });
    vm.method(o, "metric", 2, |vm, a| {
        let n = target(vm, a)?;
        let i = vm.to_num(&a.get(1))? as usize;
        fresh(vm);
        let v = with(vm, |s| metrics(s, n)[i.min(11)]);
        // Kaydırma dışındakiler tam sayıdır
        Ok(Value::Num(if matches!(i, 6 | 7) { v as f64 } else { (v + if v < 0.0 { -0.5 } else { 0.5 }) as i32 as f64 }))
    });
    vm.method(o, "offsetParent", 1, |vm, a| {
        let n = target(vm, a)?;
        fresh(vm);
        let p = with(vm, |s| offset_parent(s, n));
        Ok(wrap_opt(vm, p))
    });
    // [genişlik, yükseklik, ölçek, kaydırma x, y]
    vm.method(o, "view", 0, |vm, _| {
        let v = with(vm, |s| {
            let v = s.view.as_ref().expect("sayfa");
            let (a, b, c) = (v.viewport(), v.zoom(), v.scroll());
            [a.0, a.1, b, c.0, c.1]
        });
        Ok(numbers(vm, &v))
    });
    vm.method(o, "scrollPage", 2, |vm, a| {
        let (x, y) = (vm.to_num(&a.get(0))? as f32, vm.to_num(&a.get(1))? as f32);
        fresh(vm);
        with(vm, |s| s.view.as_mut().expect("sayfa").set_scroll((x, y)));
        Ok(Value::Undefined)
    });
    // (öğe, kareler, süre, gecikme, yumuşatma, tekrar, yön, dolgu, kareler arası) → numara
    vm.method(o, "animate", 9, |vm, a| {
        let n = target(vm, a)?;
        let css = arg(vm, a, 1)?;
        let mut num = [0f32; 7];
        for (i, v) in num.iter_mut().enumerate() {
            if i != 2 {
                *v = vm.to_num(&a.get(i + 2))? as f32;
            }
        }
        let ease = |s: &str| Ease::parse(s.trim()).unwrap_or(Ease::Linear);
        let (whole, each) = (arg(vm, a, 4)?, arg(vm, a, 8)?);
        let fill = num[5] as u32;
        let t = Timing { time: num[0].max(0.0), wait: num[1], ease: ease(&each), whole: ease(&whole), count: num[3].max(0.0), flip: num[4] as u8, fill: (fill & 1 != 0, fill & 2 != 0), paused: false };
        fresh(vm);
        Ok(Value::Num(with(vm, |s| {
            let now = s.clock.uptime();
            s.edit();
            let m = s.view.as_mut().expect("sayfa").motions();
            m.now = now;
            m.start(n, style::keyframes(&css), t)
        }) as f64))
    });
    // (numara, işlem, değer): bkz. `Motions::control`
    vm.method(o, "animation", 3, |vm, a| {
        let (id, op, v) = (vm.to_num(&a.get(0))? as u64, vm.to_num(&a.get(1))? as u32, vm.to_num(&a.get(2))?);
        with(vm, |s| {
            let now = s.clock.uptime();
            s.edit();
            let m = s.view.as_mut().expect("sayfa").motions();
            m.now = now;
            m.control(id, op, v);
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "animationTime", 1, |vm, a| {
        let id = vm.to_num(&a.get(0))? as u64;
        Ok(with(vm, |s| {
            let now = s.clock.uptime();
            let m = s.view.as_mut().expect("sayfa").motions();
            m.now = now;
            m.time_of(id)
        })
        .map_or(Value::Null, Value::Num))
    });
    vm.method(o, "scrollNode", 3, |vm, a| {
        let n = target(vm, a)?;
        let (x, y) = (vm.to_num(&a.get(1))? as f32, vm.to_num(&a.get(2))? as f32);
        fresh(vm);
        Ok(with(vm, |s| {
            let Some(m) = s.scroller(n) else { return false };
            let v = s.view.as_mut().expect("sayfa");
            let to = (x.min(m.0).max(0.0), y.min(m.1).max(0.0));
            let moved = v.layer_scroll(n) != to;
            v.set_layer_scroll(n, to);
            moved
        })
        .into())
    });
    // (öğe, sözde öğe, özellik)
    vm.method(o, "computed", 3, |vm, a| {
        let n = target(vm, a)?;
        let (pseudo, name) = (arg(vm, a, 1)?, arg(vm, a, 2)?);
        // Yalnızca boyut soruları yerleşim ister, ama stiller de onunla hesaplanır
        fresh(vm);
        Ok(Value::str(&with(vm, |s| {
            let pseudo = pseudo.trim_start_matches(':');
            let st = match pseudo {
                "" => s.style(n),
                p => s.view.as_ref().and_then(|v| v.pseudo(n, p == "after")),
            };
            let r = if pseudo.is_empty() { s.place(n).map(|p| p.0) } else { None };
            match st {
                Some(st) => computed::value(&st, &name, r),
                // Çizilmeyen (display: none altındaki) öğeler
                None if s.tree().connected(n) && name == "display" => "none".into(),
                None => String::new(),
            }
        })))
    });
    vm.method(o, "styleNames", 0, |vm, _| {
        let v = computed::NAMES.iter().map(|n| Value::str(n)).collect();
        Ok(vm.array(v).into())
    });
    vm.method(o, "supports", 2, |vm, a| {
        let (k, v) = (arg(vm, a, 0)?, a.get(1));
        Ok(if v.is_undefined() {
            style::supports_query(&k)
        } else {
            let v = super::dugum::text(vm, &v)?;
            computed::supports(&k, &v)
        }
        .into())
    });
    vm.method(o, "media", 1, |vm, a| {
        let q = arg(vm, a, 0)?;
        Ok(with(vm, |s| {
            let (width, height) = s.view.as_ref().expect("sayfa").viewport();
            style::media_matches(&q, &style::Media { width, height })
        })
        .into())
    });
    // (öğe, kurallar): `insertRule` ile eklenen stil
    vm.method(o, "rules", 2, |vm, a| {
        let n = target(vm, a)?;
        let t = arg(vm, a, 1)?;
        with(vm, |s| {
            if t.is_empty() {
                s.edit().rules.remove(&n);
            } else {
                s.edit().rules.insert(n, t);
            }
        });
        Ok(Value::Undefined)
    });
    // Stil metnini üst düzey kurallarına böler
    vm.method(o, "splitRules", 1, |vm, a| {
        let t = arg(vm, a, 0)?;
        let v = split_rules(&t).into_iter().map(Value::str).collect();
        Ok(vm.array(v).into())
    });
    vm.method(o, "at", 2, |vm, a| {
        let (x, y) = (vm.to_num(&a.get(0))? as f32, vm.to_num(&a.get(1))? as f32);
        fresh(vm);
        let n = with(vm, |s| hit(s, x, y));
        Ok(wrap_opt(vm, n))
    });
    vm.method(o, "picture", 1, |vm, a| {
        let u = arg(vm, a, 0)?;
        // undefined: yüklenmedi, null: yüklenemedi
        match with(vm, |s| s.view.as_ref().expect("sayfa").picture(&u)) {
            None => Ok(Value::Undefined),
            Some(None) => Ok(Value::Null),
            Some(Some((w, h))) => Ok(numbers(vm, &[w, h])),
        }
    });
}

/// Pencere noktasındaki öğe
pub fn hit(s: &St, x: f32, y: f32) -> Option<NodeId> {
    let v = s.view.as_ref()?;
    let (vw, vh) = v.viewport();
    if x < 0.0 || y < 0.0 || x >= vw || y >= vh {
        return None;
    }
    let p = v.page();
    let d = p.draws.iter().rev().find(|d| {
        !(d.inert || d.alpha == 0.0 || d.node == NONE) && p.reaches(d, x, y, &|l| v.map(l))
    });
    Some(d.map_or(HTML, |d| d.node))
}

fn split_rules(css: &str) -> Vec<&str> {
    let b = css.as_bytes();
    let (mut out, mut from, mut depth, mut i) = (Vec::new(), 0, 0i32, 0);
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = css[i + 2..].find("*/").map_or(b.len(), |k| i + 2 + k + 2);
                if css[from..i.min(b.len())].trim_start().starts_with("/*") && depth == 0 {
                    from = i.min(b.len());
                }
                continue;
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += 1 + (b[i] == b'\\') as usize;
                }
            }
            b'\\' => i += 1,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth <= 0 {
                    depth = 0;
                    out.push(css[from..=i].trim());
                    from = i + 1;
                }
            }
            b';' if depth == 0 => {
                let r = css[from..=i].trim();
                if r.starts_with('@') {
                    out.push(r);
                }
                from = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out
}
