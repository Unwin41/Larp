//! Belge ağacının betiklere açılan yerel işlevleri.
//!
//! Düğümler betikte `Kind::Host(NODE, numara)` nesneleridir; aynı düğüm hep
//! aynı nesneyi verir. Burada yalnızca sık çağrılan ilkeller vardır, geri
//! kalan her şey (olaylar, yansıyan öznitelikler, gözlemciler) `dom.js`tedir.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use js::heap::EXOTIC;
use js::heap::NativeFn;
use js::{Args, JsStr, Key, Kind as K, Obj, Res, Value, Vm};
use larp::web::html::{self, BODY, DOCUMENT, Document, HEAD, HTML, Kind, NodeId};
use larp::web::selector::{self, Selector};

use super::{St, State};

pub const NODE: u32 = 1;
/// `children`
const ELEMENTS: u32 = EXOTIC;
/// `childNodes`
const NODES: u32 = EXOTIC + 1;
/// Belgeyle birlikte değişen arama sonucu: `St::lists` sırası
const LIST: u32 = EXOTIC + 2;
/// Kimliği olan öğelere genel ad olarak ulaşma (`window.kimlik`)
const NAMED: u32 = EXOTIC + 3;
/// `classList`: sayısal özellikleri sınıf adlarıdır
const TOKENS: u32 = EXOTIC + 4;

#[derive(Clone, PartialEq)]
pub enum Query {
    Tag(String),
    Class(Vec<String>),
    /// `name` özniteliği
    Name(String),
    Links,
    Images,
    Forms,
    Scripts,
    Options,
    /// Formun alanları
    Controls,
    Rows,
    Cells,
}

pub fn state(vm: &Vm) -> Rc<State> {
    vm.user.clone().and_then(|u| u.downcast::<State>().ok()).expect("betik durumu")
}

/// Durum ve ağaçla çalışır. İçeride betik çağrılamaz.
pub fn with<R>(vm: &Vm, f: impl FnOnce(&mut St) -> R) -> R {
    f(&mut state(vm).0.borrow_mut())
}

pub fn text(vm: &mut Vm, v: &Value) -> Res<String> {
    Ok(vm.to_str(v)?.to_string())
}

pub fn arg(vm: &mut Vm, a: &Args, i: usize) -> Res<String> {
    let v = a.get(i);
    text(vm, &v)
}

/// Değer bir düğümse numarası
pub fn as_node(vm: &Vm, v: &Value) -> Option<NodeId> {
    match v {
        Value::Obj(o) => match vm.heap.get(*o).kind {
            K::Host(NODE, n) => Some(n as NodeId),
            _ => None,
        },
        _ => None,
    }
}

pub fn node(vm: &mut Vm, v: &Value) -> Res<NodeId> {
    match as_node(vm, v) {
        Some(n) => Ok(n),
        None => Err(vm.type_error("value is not a node")),
    }
}

fn this(vm: &mut Vm, a: &Args) -> Res<NodeId> {
    match as_node(vm, &a.this) {
        Some(n) => Ok(n),
        None => Err(vm.type_error("Illegal invocation")),
    }
}

/// Düğümün betikteki nesnesi
pub fn wrap(vm: &mut Vm, n: NodeId) -> Value {
    let (old, proto) = with(vm, |s| {
        if s.wrappers.len() <= n {
            s.wrappers.resize(n + 1, 0);
        }
        (s.wrappers[n], if s.wrappers[n] == 0 { Some(s.proto_of(n)) } else { None })
    });
    let Some(proto) = proto else { return Value::Obj(Obj(old - 1)) };
    let o = vm.add(proto, K::Host(NODE, n as u32));
    with(vm, |s| s.wrappers[n] = o.0 + 1);
    o.into()
}

pub fn wrap_opt(vm: &mut Vm, n: Option<NodeId>) -> Value {
    n.map_or(Value::Null, |n| wrap(vm, n))
}

pub fn wrap_list(vm: &mut Vm, v: Vec<NodeId>) -> Value {
    let list = v.into_iter().map(|n| wrap(vm, n)).collect();
    vm.array(list).into()
}

fn string(s: &str) -> Value {
    Value::Str(JsStr::new(s))
}

/// Küçük harfle saklanan karışık yazımlı SVG adları
const SVG_NAMES: [&str; 27] = [
    "linearGradient",
    "radialGradient",
    "clipPath",
    "foreignObject",
    "textPath",
    "animateTransform",
    "animateMotion",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feDropShadow",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "feTurbulence",
];

fn is_svg_name(n: &str) -> bool {
    matches!(n, "g" | "defs" | "symbol" | "marker" | "mask" | "pattern" | "path" | "text" | "tspan" | "use") || SVG_NAMES.iter().any(|s| s.eq_ignore_ascii_case(n))
}

impl St {
    pub fn tree(&self) -> &Document {
        self.view.as_ref().expect("sayfa").tree()
    }

    /// Ağacı değiştirmek için: yerleşim ve arama sonuçları eskir.
    pub fn edit(&mut self) -> &mut Document {
        self.version += 1;
        self.changed = true;
        self.view.as_mut().expect("sayfa").tree_mut()
    }

    pub fn is_svg(&self, n: NodeId) -> bool {
        if self.foreign.contains(&n) {
            return true;
        }
        let t = self.tree();
        if t.tag(n) == "svg" {
            return true;
        }
        let mut p = t.nodes[n].parent;
        while p != html::NONE {
            match t.tag(p) {
                "svg" => return true,
                "foreignobject" => return false,
                _ => p = t.nodes[p].parent,
            }
        }
        false
    }

    fn proto_of(&self, n: NodeId) -> Obj {
        let key = match &self.tree().nodes[n].kind {
            Kind::Text(_) => "#text",
            Kind::Comment(_) => "#comment",
            Kind::Fragment if n == DOCUMENT || self.docs.contains(&n) => "#document",
            Kind::Fragment => "#fragment",
            Kind::Element { tag, .. } => {
                if !matches!(tag.as_str(), "div" | "span" | "p" | "li" | "ul" | "td" | "tr" | "input" | "img" | "button") && self.is_svg(n) {
                    if tag == "svg" { "#svg" } else { "#svgel" }
                } else if self.protos.contains_key(tag.as_str()) {
                    tag
                } else if tag.contains('-') || html::is_known(tag) {
                    "#html"
                } else {
                    "#unknown"
                }
            }
        };
        self.protos.get(key).copied().unwrap_or(Obj(0))
    }

    /// Yerel ad (SVG'de özgün yazımıyla)
    fn name(&self, n: NodeId) -> String {
        let tag = self.tree().tag(n);
        if self.is_svg(n) { SVG_NAMES.iter().find(|s| s.eq_ignore_ascii_case(tag)).map_or(tag, |s| s).to_string() } else { tag.to_string() }
    }

    fn node_name(&self, n: NodeId) -> String {
        match &self.tree().nodes[n].kind {
            Kind::Text(_) => "#text".into(),
            Kind::Comment(_) => "#comment".into(),
            Kind::Fragment if n == DOCUMENT || self.docs.contains(&n) => "#document".into(),
            Kind::Fragment => "#document-fragment".into(),
            Kind::Element { tag, .. } => {
                if self.is_svg(n) {
                    self.name(n)
                } else {
                    tag.to_ascii_uppercase()
                }
            }
        }
    }

    fn selectors(&mut self, s: &str) -> Option<Rc<Vec<Selector>>> {
        if let Some(l) = self.selectors.get(s) {
            return Some(l.clone());
        }
        let l = Rc::new(selector::parse_strict(s)?);
        if self.selectors.len() > 400 {
            self.selectors.clear();
        }
        self.selectors.insert(s.to_string(), l.clone());
        Some(l)
    }

    pub fn by_id(&mut self, id: &str) -> Option<NodeId> {
        if self.ids.0 != self.version || self.ids.1.is_empty() {
            let t = self.view.as_ref().expect("sayfa").tree();
            let mut map = BTreeMap::new();
            for n in t.descendants(DOCUMENT) {
                if let Some(i) = t.attr(n, "id") {
                    map.entry(i.to_string()).or_insert(n);
                }
            }
            self.ids = (self.version, map);
        }
        self.ids.1.get(id).copied()
    }

    /// Canlı listenin o anki öğeleri
    fn items(&mut self, class: u32, i: u32) -> &[NodeId] {
        if self.cache.0 != (class, i, self.version) {
            let t = self.view.as_ref().expect("sayfa").tree();
            let v: Vec<NodeId> = match class {
                NODES => t.children(i as usize).to_vec(),
                ELEMENTS => t.children(i as usize).iter().copied().filter(|&c| t.is_element(c)).collect(),
                _ => {
                    let (root, q) = &self.lists[i as usize];
                    find(t, *root, q)
                }
            };
            self.cache = ((class, i, self.version), v);
        }
        &self.cache.1
    }
}

/// Öğenin bağlı olduğu form
pub fn form_of(t: &Document, n: NodeId) -> Option<NodeId> {
    if let Some(id) = t.attr(n, "form") {
        return t.descendants(DOCUMENT).find(|&f| t.tag(f) == "form" && t.attr(f, "id") == Some(id));
    }
    let mut p = t.nodes[n].parent;
    while p != html::NONE {
        if t.tag(p) == "form" {
            return Some(p);
        }
        p = t.nodes[p].parent;
    }
    None
}

fn find(t: &Document, root: NodeId, q: &Query) -> Vec<NodeId> {
    let has = |n: NodeId, c: &String| t.attr(n, "class").is_some_and(|v| v.split_ascii_whitespace().any(|x| x == c));
    let top = || t.root(root);
    match q {
        Query::Controls => t
            .descendants(top())
            .filter(|&n| {
                matches!(t.tag(n), "input" | "button" | "select" | "textarea" | "fieldset" | "output" | "object")
                    && t.attr(n, "type") != Some("image")
                    && form_of(t, n) == Some(root)
            })
            .collect(),
        Query::Rows => {
            let part = |tag: &str| {
                t.children(root)
                    .iter()
                    .copied()
                    .filter(|&c| t.tag(c) == tag)
                    .flat_map(|c| t.children(c).iter().copied().filter(|&r| t.tag(r) == "tr").collect::<Vec<_>>())
                    .collect::<Vec<_>>()
            };
            let own = t.children(root).iter().copied().filter(|&c| t.tag(c) == "tr");
            [part("thead"), own.collect(), part("tbody"), part("tfoot")].concat()
        }
        Query::Cells => t.children(root).iter().copied().filter(|&c| matches!(t.tag(c), "td" | "th")).collect(),
        _ => t
            .descendants(root)
            .filter(|&n| {
                t.is_element(n)
                    && match q {
                        Query::Tag(x) => x == "*" || t.tag(n) == x,
                        Query::Class(l) => l.iter().all(|c| has(n, c)),
                        Query::Name(x) => t.attr(n, "name") == Some(x),
                        Query::Links => matches!(t.tag(n), "a" | "area") && t.attr(n, "href").is_some(),
                        Query::Images => t.tag(n) == "img",
                        Query::Forms => t.tag(n) == "form",
                        Query::Scripts => t.tag(n) == "script",
                        Query::Options => t.tag(n) == "option",
                        _ => false,
                    }
            })
            .collect(),
    }
}

fn live(vm: &mut Vm, class: u32, i: u32) -> Value {
    let name = if class == NODES || matches!(with(vm, |s| s.lists.get(i as usize).map(|l| matches!(l.1, Query::Name(_)))), Some(true)) && class == LIST {
        "#nodes"
    } else {
        "#collection"
    };
    let proto = with(vm, |s| s.protos.get(name).copied()).unwrap_or(vm.p.object);
    vm.add(proto, K::Host(class, i)).into()
}

fn list(vm: &mut Vm, root: NodeId, q: Query) -> Value {
    let i = with(vm, |s| match s.lists.iter().position(|l| l.0 == root && l.1 == q) {
        Some(i) => i,
        None => {
            s.lists.push((root, q));
            s.lists.len() - 1
        }
    });
    live(vm, LIST, i as u32)
}

pub fn exotic_get(vm: &mut Vm, class: u32, i: u32, k: Key) -> Option<Value> {
    if class == TOKENS {
        let at = k.as_int()? as usize;
        return with(vm, |s| s.tree().attr(i as usize, "class").and_then(|c| c.split_ascii_whitespace().nth(at)).map(string));
    }
    let name = |vm: &Vm| k.as_atom().map(|a| vm.names.get(a).to_string()).filter(|n| !n.is_empty());
    if class == NAMED {
        let name = name(vm)?;
        let n = with(vm, |s| if s.view.is_some() { s.by_id(&name) } else { None })?;
        return Some(wrap(vm, n));
    }
    if let Some(at) = k.as_int() {
        let n = with(vm, |s| s.items(class, i).get(at as usize).copied())?;
        return Some(wrap(vm, n));
    }
    if class == NODES {
        return None;
    }
    // Kimlik ya da `name` ile
    let name = name(vm)?;
    let n = with(vm, |s| {
        let v = s.items(class, i).to_vec();
        let t = s.tree();
        v.into_iter().find(|&n| t.attr(n, "id") == Some(&name) || t.attr(n, "name") == Some(&name))
    })?;
    Some(wrap(vm, n))
}

pub fn exotic_len(vm: &mut Vm, class: u32, i: u32) -> usize {
    match class {
        NAMED => 0,
        TOKENS => with(vm, |s| s.tree().attr(i as usize, "class").map_or(0, |c| c.split_ascii_whitespace().count())),
        _ => with(vm, |s| s.items(class, i).len()),
    }
}

/// Seçici geçersizse betikte yakalanabilen `SyntaxError`
fn query(vm: &mut Vm, root: NodeId, sel: &str, first: bool) -> Res<Vec<NodeId>> {
    let scoped = sel.contains(":scope");
    let owned;
    let sel = if scoped {
        owned = sel.replace(":scope", "[larp-scope]");
        &owned
    } else {
        sel
    };
    let r = with(vm, |s| {
        let l = s.selectors(sel)?;
        if scoped {
            s.view.as_mut().expect("sayfa").tree_mut().set_attr(root, "larp-scope", String::new());
        }
        // `:scope`un kendisi arananların dışındadır ama eşleşmede bulunur
        let v = s.tree().query(root, &l, first);
        if scoped {
            s.view.as_mut().expect("sayfa").tree_mut().remove_attr(root, "larp-scope");
        }
        Some(v)
    });
    match r {
        Some(v) => Ok(v),
        None => Err(bad_selector(vm, sel)),
    }
}

fn bad_selector(vm: &mut Vm, sel: &str) -> Value {
    let g = vm.global;
    let m = Value::from(JsStr::from(format!("'{sel}' is not a valid selector")));
    match vm.get_name(g, "DOMException").and_then(|c| vm.construct(&c, &[m, "SyntaxError".into()], None)) {
        Ok(v) | Err(v) => v,
    }
}

fn adjacent(s: &St, n: NodeId, forward: bool, elements: bool) -> Option<NodeId> {
    let t = s.tree();
    let i = t.index(n)?;
    let kids = t.children(t.nodes[n].parent);
    let ok = |&&c: &&NodeId| !elements || t.is_element(c);
    if forward { kids[i + 1..].iter().find(ok).copied() } else { kids[..i].iter().rev().find(ok).copied() }
}

fn getter(vm: &mut Vm, o: Obj, name: &str, f: NativeFn) {
    vm.getter(o, name, f);
}

/// Ortak ilkörneklere eklenecek özellikler: betik `N.node` ve `N.element`i kopyalar.
pub fn install(vm: &mut Vm, natives: Obj) {
    let p = vm.plain();
    vm.def_name(natives, "node", p);
    getter(vm, p, "nodeType", |vm, a| {
        let n = this(vm, a)?;
        Ok(with(vm, |s| match &s.tree().nodes[n].kind {
            Kind::Element { .. } => 1usize,
            Kind::Text(_) => 3,
            Kind::Comment(_) => 8,
            Kind::Fragment if n == DOCUMENT || s.docs.contains(&n) => 9,
            Kind::Fragment => 11,
        })
        .into())
    });
    getter(vm, p, "nodeName", |vm, a| {
        let n = this(vm, a)?;
        Ok(string(&with(vm, |s| s.node_name(n))))
    });
    getter(vm, p, "parentNode", |vm, a| {
        let n = this(vm, a)?;
        let p = with(vm, |s| s.tree().nodes[n].parent);
        Ok(wrap_opt(vm, (p != html::NONE).then_some(p)))
    });
    getter(vm, p, "parentElement", |vm, a| {
        let n = this(vm, a)?;
        let p = with(vm, |s| Some(s.tree().nodes[n].parent).filter(|&p| p != html::NONE && s.tree().is_element(p)));
        Ok(wrap_opt(vm, p))
    });
    getter(vm, p, "firstChild", |vm, a| {
        let n = this(vm, a)?;
        let c = with(vm, |s| s.tree().children(n).first().copied());
        Ok(wrap_opt(vm, c))
    });
    getter(vm, p, "lastChild", |vm, a| {
        let n = this(vm, a)?;
        let c = with(vm, |s| s.tree().children(n).last().copied());
        Ok(wrap_opt(vm, c))
    });
    getter(vm, p, "nextSibling", |vm, a| {
        let n = this(vm, a)?;
        let c = with(vm, |s| adjacent(s, n, true, false));
        Ok(wrap_opt(vm, c))
    });
    getter(vm, p, "previousSibling", |vm, a| {
        let n = this(vm, a)?;
        let c = with(vm, |s| adjacent(s, n, false, false));
        Ok(wrap_opt(vm, c))
    });
    getter(vm, p, "childNodes", |vm, a| {
        let n = this(vm, a)?;
        Ok(live(vm, NODES, n as u32))
    });
    getter(vm, p, "isConnected", |vm, a| {
        let n = this(vm, a)?;
        Ok(with(vm, |s| s.tree().connected(n)).into())
    });
    vm.method(p, "hasChildNodes", 0, |vm, a| {
        let n = this(vm, a)?;
        Ok(with(vm, |s| !s.tree().children(n).is_empty()).into())
    });
    vm.method(p, "contains", 1, |vm, a| {
        let n = this(vm, a)?;
        let Some(o) = as_node(vm, &a.get(0)) else { return Ok(false.into()) };
        Ok(with(vm, |s| s.tree().inside(o, n)).into())
    });
    vm.method(p, "compareDocumentPosition", 1, |vm, a| {
        let n = this(vm, a)?;
        let o = a.get(0);
        let o = node(vm, &o)?;
        Ok(with(vm, |s| {
            let t = s.tree();
            if n == o {
                0usize
            } else if t.root(n) != t.root(o) {
                1 | 32 | if o > n { 4 } else { 2 }
            } else if t.inside(o, n) {
                16 | 4
            } else if t.inside(n, o) {
                8 | 2
            } else if t.precedes(n, o) {
                4
            } else {
                2
            }
        })
        .into())
    });
    vm.method(p, "getRootNode", 0, |vm, a| {
        let n = this(vm, a)?;
        let r = with(vm, |s| s.tree().root(n));
        Ok(wrap(vm, r))
    });

    let e = vm.plain();
    vm.def_name(natives, "element", e);
    getter(vm, e, "tagName", |vm, a| {
        let n = this(vm, a)?;
        Ok(string(&with(vm, |s| s.node_name(n))))
    });
    getter(vm, e, "localName", |vm, a| {
        let n = this(vm, a)?;
        Ok(string(&with(vm, |s| s.name(n))))
    });
    getter(vm, e, "namespaceURI", |vm, a| {
        let n = this(vm, a)?;
        Ok(with(vm, |s| if s.is_svg(n) { "http://www.w3.org/2000/svg" } else { "http://www.w3.org/1999/xhtml" }).into())
    });
    getter(vm, e, "nextElementSibling", |vm, a| {
        let n = this(vm, a)?;
        let c = with(vm, |s| adjacent(s, n, true, true));
        Ok(wrap_opt(vm, c))
    });
    getter(vm, e, "previousElementSibling", |vm, a| {
        let n = this(vm, a)?;
        let c = with(vm, |s| adjacent(s, n, false, true));
        Ok(wrap_opt(vm, c))
    });
    getter(vm, e, "innerHTML", |vm, a| {
        let n = this(vm, a)?;
        Ok(string(&with(vm, |s| s.tree().inner_html(n))))
    });
    getter(vm, e, "outerHTML", |vm, a| {
        let n = this(vm, a)?;
        Ok(string(&with(vm, |s| s.tree().outer_html(n))))
    });
    vm.method(e, "getAttribute", 1, |vm, a| {
        let n = this(vm, a)?;
        let k = arg(vm, a, 0)?.to_ascii_lowercase();
        Ok(with(vm, |s| s.tree().attr(n, &k).map_or(Value::Null, string)))
    });
    vm.method(e, "hasAttribute", 1, |vm, a| {
        let n = this(vm, a)?;
        let k = arg(vm, a, 0)?.to_ascii_lowercase();
        Ok(with(vm, |s| s.tree().attr(n, &k).is_some()).into())
    });
    vm.method(e, "hasAttributes", 0, |vm, a| {
        let n = this(vm, a)?;
        Ok(with(vm, |s| !s.tree().attrs(n).is_empty()).into())
    });
    vm.method(e, "getAttributeNames", 0, |vm, a| {
        let n = this(vm, a)?;
        let v = with(vm, |s| s.tree().attrs(n).iter().map(|x| string(&x.0)).collect());
        Ok(vm.array(v).into())
    });
    vm.method(e, "matches", 1, |vm, a| {
        let n = this(vm, a)?;
        let q = arg(vm, a, 0)?;
        match with(vm, |s| s.selectors(&q).map(|l| s.tree().matches(n, &l))) {
            Some(b) => Ok(b.into()),
            None => Err(bad_selector(vm, &q)),
        }
    });
    vm.method(e, "closest", 1, |vm, a| {
        let n = this(vm, a)?;
        let q = arg(vm, a, 0)?;
        let r = with(vm, |s| {
            let l = s.selectors(&q)?;
            let t = s.tree();
            let mut n = n;
            loop {
                if !t.is_element(n) {
                    return Some(None);
                }
                if t.matches(n, &l) {
                    return Some(Some(n));
                }
                n = t.nodes[n].parent;
                if n == html::NONE {
                    return Some(None);
                }
            }
        });
        match r {
            Some(n) => Ok(wrap_opt(vm, n)),
            None => Err(bad_selector(vm, &q)),
        }
    });

    // Belge, parça ve öğelerde ortak olanlar
    let q = vm.plain();
    vm.def_name(natives, "parent", q);
    getter(vm, q, "children", |vm, a| {
        let n = this(vm, a)?;
        Ok(live(vm, ELEMENTS, n as u32))
    });
    getter(vm, q, "childElementCount", |vm, a| {
        let n = this(vm, a)?;
        Ok(with(vm, |s| s.items(ELEMENTS, n as u32).len()).into())
    });
    getter(vm, q, "firstElementChild", |vm, a| {
        let n = this(vm, a)?;
        let c = with(vm, |s| s.tree().children(n).iter().copied().find(|&c| s.tree().is_element(c)));
        Ok(wrap_opt(vm, c))
    });
    getter(vm, q, "lastElementChild", |vm, a| {
        let n = this(vm, a)?;
        let c = with(vm, |s| s.tree().children(n).iter().rev().copied().find(|&c| s.tree().is_element(c)));
        Ok(wrap_opt(vm, c))
    });
    vm.method(q, "querySelector", 1, |vm, a| {
        let n = this(vm, a)?;
        let q = arg(vm, a, 0)?;
        let v = query(vm, n, &q, true)?;
        Ok(wrap_opt(vm, v.first().copied()))
    });
    vm.method(q, "querySelectorAll", 1, |vm, a| {
        let n = this(vm, a)?;
        let q = arg(vm, a, 0)?;
        let v = query(vm, n, &q, false)?;
        let len = v.len();
        let proto = with(vm, |s| s.protos.get("#nodes").copied()).unwrap_or(vm.p.object);
        let o = vm.add(proto, K::Plain);
        for (i, n) in v.into_iter().enumerate() {
            let w = wrap(vm, n);
            let k = vm.key_int(i as u32);
            vm.def(o, k, w, js::heap::ALL);
        }
        let k = vm.named_key("length");
        vm.def(o, k, len.into(), js::heap::C);
        Ok(o.into())
    });
    vm.method(q, "getElementsByTagName", 1, |vm, a| {
        let n = this(vm, a)?;
        let t = arg(vm, a, 0)?.to_ascii_lowercase();
        Ok(list(vm, n, Query::Tag(t)))
    });
    vm.method(q, "getElementsByClassName", 1, |vm, a| {
        let n = this(vm, a)?;
        let t = arg(vm, a, 0)?.split_ascii_whitespace().map(String::from).collect();
        Ok(list(vm, n, Query::Class(t)))
    });
    vm.method(q, "getElementById", 1, |vm, a| {
        let n = this(vm, a)?;
        let id = arg(vm, a, 0)?;
        let r = with(vm, |s| if n == DOCUMENT { s.by_id(&id) } else { s.tree().descendants(n).find(|&c| s.tree().attr(c, "id") == Some(&id)) });
        Ok(wrap_opt(vm, r))
    });

    install_functions(vm, natives);
}

fn install_functions(vm: &mut Vm, o: Obj) {
    /// Metin düğümünün içeriği; ötekilerde null
    fn data(vm: &mut Vm, a: &Args) -> Res<Value> {
        let v = a.get(0);
        let n = node(vm, &v)?;
        Ok(with(vm, |s| if let Kind::Text(t) | Kind::Comment(t) = &s.tree().nodes[n].kind { string(t) } else { Value::Null }))
    }
    vm.method(o, "data", 1, data);
    vm.method(o, "setData", 2, |vm, a| {
        let (v, t) = (a.get(0), arg(vm, a, 1)?);
        let n = node(vm, &v)?;
        with(vm, |s| {
            if matches!(&s.tree().nodes[n].kind, Kind::Text(o) if *o != t) || matches!(s.tree().nodes[n].kind, Kind::Comment(_)) {
                if let Kind::Text(o) | Kind::Comment(o) = &mut s.edit().nodes[n].kind {
                    *o = t;
                }
            }
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "text", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        Ok(string(&with(vm, |s| s.tree().text_content(n))))
    });
    // Görünen metin: betikler ve gizli öğeler dışında
    vm.method(o, "shown", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let s = state(vm);
        super::gorunum::fresh(vm);
        let t = super::gorunum::inner_text(&s.0.borrow(), n);
        Ok(string(&t))
    });
    vm.method(o, "setText", 2, |vm, a| {
        let (v, t) = (a.get(0), arg(vm, a, 1)?);
        let n = node(vm, &v)?;
        with(vm, |s| {
            let d = s.edit();
            for c in d.children(n).to_vec() {
                d.detach(c);
            }
            if !t.is_empty() {
                let c = d.create(Kind::Text(t));
                d.insert(n, c, None);
            }
        });
        Ok(Value::Undefined)
    });
    // (tür, ad ya da metin): 0 HTML öğesi, 1 SVG öğesi, 2 metin, 3 yorum, 4 parça, 5 belge
    vm.method(o, "create", 2, |vm, a| {
        let k = vm.to_num(&a.get(0))? as u32;
        let t = if k >= 4 { String::new() } else { arg(vm, a, 1)? };
        let n = with(vm, |s| {
            let kind = match k {
                0 | 1 => Kind::Element { tag: t.to_ascii_lowercase(), attrs: Vec::new() },
                2 => Kind::Text(t),
                3 => Kind::Comment(t),
                _ => Kind::Fragment,
            };
            let d = s.view.as_mut().expect("sayfa").tree_mut();
            let n = d.create(kind);
            if k == 0 && d.tag(n) == "template" {
                let f = d.create(Kind::Fragment);
                d.contents.insert(n, f);
            }
            if k == 1 {
                s.foreign.insert(n);
            }
            if k == 5 {
                s.docs.insert(n);
            }
            s.made += 1;
            n
        });
        Ok(wrap(vm, n))
    });
    // Dönen: -1 geçersiz; bitler: 1 çalışacak betik var, 2 yüklenecek kaynak var, 4 özel öğe var
    vm.method(o, "insert", 3, |vm, a| {
        let (p, c, b) = (a.get(0), a.get(1), a.get(2));
        let (p, c) = (node(vm, &p)?, node(vm, &c)?);
        let b = if b.is_nullish() { None } else { Some(node(vm, &b)?) };
        Ok(Value::Num(with(vm, |s| {
            let skeleton = c <= HEAD;
            let Some(v) = (!skeleton).then(|| s.edit().insert(p, c, b)).flatten() else { return -1.0 };
            let t = s.tree();
            if !t.connected(p) {
                return 0.0;
            }
            let mut bits = 0;
            let mut handlers = Vec::new();
            for &x in &v {
                for y in core::iter::once(x).chain(t.descendants(x)) {
                    match t.tag(y) {
                        "script" => bits |= 1,
                        "img" | "link" | "iframe" | "style" => bits |= 2,
                        g if g.contains('-') => bits |= 4,
                        _ => {}
                    }
                    handlers.extend(t.attrs(y).iter().filter(|x| x.0.starts_with("on")).map(|x| x.0[2..].to_string()));
                }
            }
            for h in handlers {
                *s.heard.entry(h).or_default() += 1;
            }
            bits as f64
        })))
    });
    vm.method(o, "remove", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        Ok(with(vm, |s| s.edit().detach(n)).into())
    });
    vm.method(o, "copy", 2, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let deep = a.get(1).truthy();
        let c = with(vm, |s| {
            let svg = s.is_svg(n);
            let d = s.view.as_mut().expect("sayfa").tree_mut();
            let c = d.copy(n, deep);
            if svg {
                s.foreign.insert(c);
            }
            s.made += 1;
            c
        });
        Ok(wrap(vm, c))
    });
    // (metin, bağlam etiketi) → parça
    vm.method(o, "parse", 2, |vm, a| {
        let (t, c) = (arg(vm, a, 0)?, arg(vm, a, 1)?);
        let n = with(vm, |s| {
            s.made += t.len() / 40;
            let f = html::parse_into(s.view.as_mut().expect("sayfa").tree_mut(), &c.to_ascii_lowercase(), &t);
            if c.eq_ignore_ascii_case("svg") || c != "foreignObject" && is_svg_name(&c) {
                let v = s.tree().children(f).to_vec();
                s.foreign.extend(v);
            }
            f
        });
        Ok(wrap(vm, n))
    });
    vm.method(o, "content", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let c = with(vm, |s| s.tree().contents.get(&n).copied());
        Ok(wrap_opt(vm, c))
    });
    // Eski değeri (yoksa null) döndürür
    vm.method(o, "setAttr", 3, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let (k, t) = (arg(vm, a, 1)?.to_ascii_lowercase(), arg(vm, a, 2)?);
        Ok(with(vm, |s| {
            let old = s.tree().attr(n, &k).map(String::from);
            if old.as_deref() != Some(t.as_str()) {
                s.edit().set_attr(n, &k, t);
            }
            old.map_or(Value::Null, |o| string(&o))
        }))
    });
    vm.method(o, "delAttr", 2, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let k = arg(vm, a, 1)?.to_ascii_lowercase();
        Ok(with(vm, |s| {
            let Some(old) = s.tree().attr(n, &k).map(string) else { return Value::Null };
            s.edit().remove_attr(n, &k);
            old
        }))
    });
    vm.method(o, "tokens", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let proto = with(vm, |s| s.protos.get("#tokens").copied()).unwrap_or(vm.p.object);
        Ok(vm.add(proto, K::Host(TOKENS, n as u32)).into())
    });
    vm.method(o, "tokenCount", 1, |vm, a| {
        let Value::Obj(l) = a.get(0) else { return Ok(Value::Undefined) };
        let K::Host(TOKENS, n) = vm.heap.get(l).kind else { return Ok(Value::Undefined) };
        Ok(exotic_len(vm, TOKENS, n).into())
    });
    // (liste, işlem, sınıf): 0 var mı, 1 ekle, 2 çıkar → sonuç, değiştiyse öğe
    vm.method(o, "token", 3, |vm, a| {
        let Value::Obj(l) = a.get(0) else { return Ok(Value::Undefined) };
        let K::Host(TOKENS, n) = vm.heap.get(l).kind else { return Err(vm.type_error("Illegal invocation")) };
        let n = n as usize;
        let (op, name) = (vm.to_num(&a.get(1))? as u32, arg(vm, a, 2)?);
        Ok(with(vm, |s| {
            let cur = s.tree().attr(n, "class").unwrap_or("");
            let has = cur.split_ascii_whitespace().any(|c| c == name);
            match op {
                0 => return has,
                1 if !has => {
                    let v = if cur.trim().is_empty() { name } else { format!("{} {name}", cur.trim_end()) };
                    s.edit().set_attr(n, "class", v);
                    return true;
                }
                2 if has => {
                    let v = cur.split_ascii_whitespace().filter(|c| *c != name).collect::<Vec<_>>().join(" ");
                    s.edit().set_attr(n, "class", v);
                    return true;
                }
                _ => {}
            }
            false
        })
        .into())
    });
    vm.method(o, "tokenNode", 1, |vm, a| {
        let Value::Obj(l) = a.get(0) else { return Ok(Value::Undefined) };
        let K::Host(TOKENS, n) = vm.heap.get(l).kind else { return Err(vm.type_error("Illegal invocation")) };
        Ok(wrap(vm, n as usize))
    });
    vm.method(o, "count", 1, |vm, a| {
        let Value::Obj(l) = a.get(0) else { return Ok(Value::Undefined) };
        match vm.heap.get(l).kind {
            K::Host(c, i) if c >= EXOTIC => Ok(exotic_len(vm, c, i).into()),
            _ => Ok(Value::Undefined),
        }
    });
    vm.method(o, "list", 3, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let q = match arg(vm, a, 1)?.as_str() {
            "name" => Query::Name(arg(vm, a, 2)?),
            "links" => Query::Links,
            "images" => Query::Images,
            "forms" => Query::Forms,
            "scripts" => Query::Scripts,
            "options" => Query::Options,
            "controls" => Query::Controls,
            "rows" => Query::Rows,
            _ => Query::Cells,
        };
        Ok(list(vm, n, q))
    });
    // Adresi kullanan resimler ya da stil bağlantıları
    vm.method(o, "usersOf", 2, |vm, a| {
        let (url, sheet) = (arg(vm, a, 0)?, a.get(1).truthy());
        let v = with(vm, |s| {
            let base = s.base();
            let t = s.tree();
            let same = |v: Option<&str>| v.and_then(|v| base.join(v.trim())).is_some_and(|u| u.to_string() == url);
            let first = |v: &str| v.split([',', ' ']).find(|x| !x.is_empty()).map(String::from);
            t.descendants(DOCUMENT)
                .filter(|&n| match t.tag(n) {
                    "img" => !sheet && (same(t.attr(n, "src")) || t.attr(n, "src").is_none() && same(t.attr(n, "srcset").and_then(first).as_deref())),
                    "link" => sheet && same(t.attr(n, "href")),
                    _ => false,
                })
                .collect()
        });
        Ok(wrap_list(vm, v))
    });
    vm.method(o, "form", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let f = with(vm, |s| form_of(s.tree(), n));
        Ok(wrap_opt(vm, f))
    });
    vm.method(o, "named", 0, |vm, _| {
        let p = vm.p.object;
        Ok(vm.add(p, K::Host(NAMED, 0)).into())
    });
    vm.method(o, "isNode", 1, |vm, a| Ok(as_node(vm, &a.get(0)).is_some().into()));
    // Olayın uğrayacağı düğümler: nesnesi ya da `on…` özniteliği olanlar, içten dışa
    vm.method(o, "path", 2, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let ty = format!("on{}", arg(vm, a, 1)?);
        let v = with(vm, |s| {
            let t = s.tree();
            let mut out = Vec::new();
            let mut n = n;
            while n != html::NONE {
                if s.wrappers.get(n).is_some_and(|w| *w != 0) || t.attr(n, &ty).is_some() {
                    out.push(n);
                }
                n = t.nodes[n].parent;
            }
            out
        });
        Ok(wrap_list(vm, v))
    });
    vm.method(o, "protos", 1, |vm, a| {
        let Value::Obj(t) = a.get(0) else { return Ok(Value::Undefined) };
        for k in vm.own_keys(t)? {
            if let Value::Obj(p) = vm.get(t, k)? {
                let name = vm.key_text(k);
                vm.root(p.into());
                with(vm, |s| s.protos.insert(name, p));
            }
        }
        Ok(Value::Undefined)
    });
    for (name, n) in [("document", DOCUMENT), ("html", HTML), ("head", HEAD), ("body", BODY)] {
        // İlkörnekler hazır olunca istenmeli
        let f = vm.native_fn(name, 0, false, (n).into(), |vm, a| {
            let K::Native { data: Value::Num(n), .. } = vm.heap.get(a.func).kind else { return Ok(Value::Null) };
            Ok(wrap(vm, n as usize))
        });
        vm.def_name(o, name, f);
    }

    // Alanların o anki değerleri
    vm.method(o, "value", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        Ok(string(&with(vm, |s| {
            let t = s.tree();
            t.values.get(&n).cloned().unwrap_or_else(|| if t.tag(n) == "textarea" { t.text_content(n) } else { t.attr(n, "value").unwrap_or("").to_string() })
        })))
    });
    vm.method(o, "setValue", 2, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let t = arg(vm, a, 1)?;
        with(vm, |s| {
            if s.tree().values.get(&n) != Some(&t) {
                s.edit().values.insert(n, t);
                s.fields = true;
            }
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "resetValue", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        with(vm, |s| {
            let t = s.edit();
            t.values.remove(&n);
            t.checks.remove(&n);
            s.fields = true;
        });
        Ok(Value::Undefined)
    });
    vm.method(o, "checked", 1, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        Ok(with(vm, |s| s.tree().is_checked(n)).into())
    });
    vm.method(o, "setChecked", 2, |vm, a| {
        let v = a.get(0);
        let n = node(vm, &v)?;
        let b = a.get(1).truthy();
        with(vm, |s| {
            if s.tree().is_checked(n) != b {
                s.edit().checks.insert(n, b);
                s.fields = true;
            }
        });
        Ok(Value::Undefined)
    });
}
