//! Grafik sayfa motoru: seçiciler, stil hesabı, yerleşim, çizim listesi,
//! GIF ve SVG.

use crate::gfx::{Canvas, Rect};
use crate::image;
use crate::svg;
use crate::web::boxes::{self, Img, Target};
use crate::web::html::{self, Document, NodeId};
use crate::web::paint::{self, Item, Page};
use crate::web::selector::{self, Order, Tree};
use crate::web::style::{self, Media, Source, Styles};
use crate::web::{flow, form, url::Url};
use crate::webview::{Fonts, Pictures, View};

const VIEW: (f32, f32) = (800.0, 600.0);

struct Sheeted {
    doc: Document,
    styles: Styles,
    fields: Vec<form::Field>,
    page: Page,
}

fn styled(doc: &Document, view: (f32, f32)) -> Styles {
    let media = Media { width: view.0, height: view.1 };
    let mut sheet = style::Sheet::default();
    for s in style::sources(doc, &media) {
        if let Source::Inline(css) = s {
            sheet.add(&css, &media);
        }
    }
    style::compute(doc, &style::user_agent(&media), &sheet, media)
}

fn open_at(src: &str, view: (f32, f32)) -> Sheeted {
    let doc = html::parse(src);
    let styles = styled(&doc, view);
    let fields = form::collect(&doc);
    let base = Url::parse("http://ornek.com/").unwrap();
    let tree = boxes::build(&boxes::Input { doc: &doc, styles: &styles, base: &base, fields: &fields, image: &|_| Img::Size(40.0, 20.0) });
    let fonts = Fonts { zoom: 1.0 };
    let page = {
        let root = flow::Flow::new(&fonts, &fields, view, tree.blocks).run(&tree.root);
        paint::paint(&doc, &root, view)
    };
    Sheeted { doc, styles, fields, page }
}

fn open(src: &str) -> Sheeted {
    open_at(&format!("<!doctype html><style>body{{margin:0}}</style>{src}"), VIEW)
}

impl Sheeted {
    fn id(&self, id: &str) -> NodeId {
        (0..self.doc.nodes.len()).find(|&n| self.doc.attr(n, "id") == Some(id)).unwrap_or_else(|| panic!("#{id} yok"))
    }

    /// Zemini `color` olan kutunun yeri: (x, y, genişlik, yükseklik)
    fn boxed(&self, color: u32) -> (i32, i32, i32, i32) {
        let d = self.page.draws.iter().find(|d| matches!(&d.item, Item::Box { style, .. } if style.bg == 0xff00_0000 | color)).unwrap_or_else(|| panic!("{color:06x} kutusu yok"));
        let r = |v: f32| (v + 0.5) as i32;
        (r(d.r.x), r(d.r.y), r(d.r.w), r(d.r.h))
    }

    fn texts(&self) -> Vec<String> {
        self.page.draws.iter().filter_map(|d| if let Item::Text { text, .. } = &d.item { Some(text.trim().to_string()) } else { None }).collect()
    }
}

#[test]
fn selectors() {
    let doc = html::parse("<div id=a class='x y'><p>1</p><p class=z>2</p><p lang=tr-TR data-k=Deger>3</p><ul><li><a href=q>b</a></ul></div><div id=b><span>s</span></div>");
    let order = Order::new(&doc);
    let hits = |s: &str| {
        let list = selector::parse_list(s);
        (0..doc.nodes.len()).filter(|&n| !doc.tag(n).is_empty() && list.iter().any(|q| q.matches(Tree { doc: &doc, order: &order }, n))).map(|n| format!("{}{}", doc.tag(n), if doc.tag(n) == "p" { doc.text(n) } else { String::new() })).collect::<Vec<_>>().join(" ")
    };
    for (s, want) in [
        ("#a > p", "p1 p2 p3"),
        (".x.y p.z", "p2"),
        ("p:first-child", "p1"),
        ("p:nth-child(2n+1)", "p1 p3"),
        ("p:nth-last-of-type(1)", "p3"),
        ("p:not(.z, [data-k])", "p1"),
        ("p + p", "p2 p3"),
        ("p.z ~ p", "p3"),
        ("[data-k=deger i]", "p3"),
        ("[lang|=tr]", "p3"),
        ("div:has(> span)", "div"),
        ("ul:has(a)", "ul"),
        (":is(ul, span) a, div:empty", "a"),
        ("p:where(.z)", "p2"),
        ("p:bilinmeyen", ""),
    ] {
        assert_eq!(hits(s), want, "{s}");
    }
    let sp = |s: &str| selector::parse(s).unwrap().specificity();
    assert!(sp("#a") > sp(".x.y.z p") && sp(".x") > sp("div p a") && sp(":where(#a)") == 0 && sp(":is(#a, p)") == sp("#a"));
}

#[test]
fn known_properties() {
    assert!(style::property_list_is_sorted());
}

#[test]
fn cascade() {
    let s = open(
        "<style>:root{--c:#102030;--k:calc(2px * 4)} p{color:red} .a{color:var(--c);padding:var(--k)} #i{color:blue!important} .b{color:var(--yok, #00ff00)}
         @media (min-width:900px){.a{color:#fff}} @media (max-width:900px) and (min-height:100px){.m{color:#010203}}
         @supports (display:grid){.s{color:#040506}} @layer x{.l{color:#111111}} .l{color:#222222}
         .n{color:#333333; &.o{color:#444444}} .q{font-size:2em} .q span{font-size:50%} .w{width:min(50%, 300px)}</style>
         <p id=p1 class=a>x<p id=i style='color:#fff'>x<p id=p3 class=b>x<p id=p4 class=m>x<p id=p5 class=s>x<p id=p6 class=l>x<p id=p7 class='n o'>x<p class=q>a<span id=sp>b</span>",
    );
    let c = |id: &str| s.styles.nodes[s.id(id)].as_ref().unwrap().color & 0xffffff;
    assert_eq!([c("p1"), c("i"), c("p3"), c("p4"), c("p5"), c("p6"), c("p7")], [0x102030, 0x0000ff, 0x00ff00, 0x010203, 0x040506, 0x222222, 0x444444]);
    let st = |id: &str| s.styles.nodes[s.id(id)].clone().unwrap();
    assert_eq!(st("p1").padding[0].px, 8.0);
    assert_eq!(st("sp").font_size, 16.0);
}

#[test]
fn counters_and_details() {
    let s = open(
        "<style>h2{counter-increment:b}h2::before{content:counter(b)'. '}ol{counter-reset:i;list-style:none}li{counter-increment:i}li::before{content:counters(i,'.')' '}
         .akordeon{display:flex}</style><h2>x</h2><h2>y</h2><ol><li>a<ol><li>b<li>c</ol></ol>
         <details>gizli<summary>özet</summary><div class=akordeon>içerik</div></details><details open><summary>s2</summary>görünür</details>",
    );
    let t = s.texts().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
    for w in ["1. x", "2. y", "1 a", "1.1 b", "1.2 c", "özet", "s2 görünür"] {
        assert!(t.contains(w), "{w}: {t}");
    }
    assert!(!t.contains("gizli") && !t.contains("içerik"), "{t}");
}

#[test]
fn blocks_and_floats() {
    // Kenar boşluğu birleşmesi, yüzde genişlik, border-box
    let s = open("<div style='background:#010101;height:10px;margin-bottom:30px'></div><div style='background:#020202;height:10px;margin-top:20px;width:50%;padding:5px;box-sizing:border-box'></div>");
    assert_eq!(s.boxed(0x010101), (0, 0, 800, 10));
    assert_eq!(s.boxed(0x020202), (0, 40, 400, 10));
    // Yüzen kutular yan yana, sığmayan aşağıya; clear altına iner
    let f = "float:left;width:300px;height:50px;background:";
    let s = open(&format!("<div style='{f}#010101'></div><div style='{f}#020202'></div><div style='{f}#030303'></div><div style='clear:both;background:#040404;height:5px'></div>"));
    assert_eq!([s.boxed(0x010101), s.boxed(0x020202), s.boxed(0x030303)], [(0, 0, 300, 50), (300, 0, 300, 50), (0, 50, 300, 50)]);
    assert_eq!(s.boxed(0x040404), (0, 100, 800, 5));
    // Ortalama ve konumlandırma
    let s = open("<div style='position:relative;width:200px;height:100px;margin:0 auto;background:#010101'><i style='position:absolute;right:10px;bottom:20px;width:30px;height:15px;background:#020202'></i></div>");
    assert_eq!(s.boxed(0x010101), (300, 0, 200, 100));
    assert_eq!(s.boxed(0x020202), (460, 65, 30, 15));
}

#[test]
fn flex_and_grid() {
    let s = open("<div style='display:flex;gap:10px;height:40px'><b style='flex:1;background:#010101'></b><b style='flex:2;background:#020202'></b><b style='width:90px;align-self:center;height:20px;background:#030303'></b></div>");
    assert_eq!([s.boxed(0x010101), s.boxed(0x020202), s.boxed(0x030303)], [(0, 0, 230, 40), (240, 0, 460, 40), (710, 10, 90, 20)]);
    let s = open("<div style='display:flex;flex-wrap:wrap;justify-content:space-between'><b style='width:500px;height:10px;background:#010101'></b><b style='width:400px;height:10px;background:#020202'></b></div>");
    assert_eq!(s.boxed(0x020202), (0, 10, 400, 10));
    let s = open(
        "<div style='display:grid;grid-template-columns:100px repeat(2,1fr);gap:20px;grid-auto-rows:30px'><b style='background:#010101'></b><b style='grid-column:span 2;background:#020202'></b><b style='grid-area:2/3;background:#030303'></b></div>",
    );
    assert_eq!([s.boxed(0x010101), s.boxed(0x020202), s.boxed(0x030303)], [(0, 0, 100, 30), (120, 0, 680, 30), (470, 50, 330, 30)]);
}

#[test]
fn narrow_columns() {
    // Kaydırılan ya da min-width:0 içerik ızgara sütununu ve esnek kutuyu genişletmez
    let wide = "<b style='display:block;width:900px;height:9px'></b>";
    for inner in ["overflow:auto", "min-width:0"] {
        let s = open(&format!("<div style='width:300px'><div style='display:grid'><div style='{inner};background:#010101'>{wide}</div></div></div>"));
        assert_eq!(s.boxed(0x010101).2, 300, "{inner}");
        let s = open(&format!("<div style='width:300px;display:flex'><main style='display:flex;background:#010101'><i style='flex:1 0;max-width:200px'>a</i><section style='flex:1;min-width:0'><div style='display:grid'><div style='{inner}'>{wide}</div></div></section></main></div>"));
        assert_eq!(s.boxed(0x010101).2, 300, "{inner}");
    }
    let s = open(&format!("<div style='width:300px;display:grid;grid-template-columns:minmax(0,1fr)'><div style='background:#010101'>{wide}</div></div>"));
    assert_eq!(s.boxed(0x010101).2, 300);
    // Oranı olan konumlu kutu iki kenara gerilmez
    let s = open("<div style='position:relative;width:400px;height:300px'><i style='position:absolute;inset:0;margin:auto;width:100px;aspect-ratio:1;background:#020202'></i></div>");
    assert_eq!(s.boxed(0x020202), (150, 100, 100, 100));
}

#[test]
fn tables_and_text() {
    let s = open("<table style='border-collapse:collapse'><tr><td style='width:100px;height:20px;padding:0;background:#010101'><td style='width:50px;padding:0;background:#020202'><tr><td colspan=2 style='height:10px;padding:0;background:#030303'></table>");
    assert_eq!([s.boxed(0x010101), s.boxed(0x020202), s.boxed(0x030303)], [(0, 0, 100, 20), (100, 0, 50, 20), (0, 20, 150, 10)]);
    // Satır bölme genişliği aşmaz; nowrap ve üç nokta
    let long = "sözcük ".repeat(60);
    let s = open(&format!("<p style='width:200px'>{long}"));
    assert!(s.page.draws.iter().filter(|d| matches!(d.item, Item::Text { .. })).all(|d| d.r.right() <= 201.0));
    assert!(s.page.height > 200.0);
    let s = open(&format!("<p style='width:200px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis'>{long}"));
    assert!(s.texts().concat().ends_with('…'), "{:?}", s.texts());
    // Türkçe büyük harf
    assert_eq!(open("<html lang=tr><p style='text-transform:uppercase'>iı").texts(), ["İI"]);
}

#[test]
fn links_layers_and_sticky() {
    let s = open("<a href=/x>bağ</a><div style='height:3000px'><div style='position:sticky;top:0;height:20px;background:#010101'></div></div><p style='position:fixed;bottom:0;height:10px;width:10px;background:#020202'></p>");
    let hit = s.page.hit(5.0, 10.0, &|_| (0.0, 0.0)).and_then(|d| d.target);
    assert_eq!(hit, Some(Target::Link(0)));
    let k = s.page.layers.iter().find_map(|l| l.sticky).unwrap();
    assert_eq!(k.shift(0.0, 600.0), 0.0);
    assert!((k.shift(500.0, 600.0) - (500.0 - k.y.0)).abs() < 0.01);
    // Kapsayanın sonunda durur
    assert!(k.y.1 + k.shift(9000.0, 600.0) <= k.within.1 + 0.01);
    assert!(s.page.layers.iter().any(|l| l.fixed));
    // Kaydırılabilir kutu
    let s = open("<div style='height:100px;overflow:auto'><div style='height:250px'></div></div>");
    assert!(s.page.layers.iter().any(|l| l.scroll.1 == 150.0) || s.page.draws.is_empty());
    let s = open("<form><input name=a><select><option>b</select></form>");
    assert_eq!(s.page.draws.iter().filter(|d| matches!(d.item, Item::Field { .. })).count(), s.fields.len());
}

struct NoPictures;
impl Pictures for NoPictures {
    fn size(&self, _: &str) -> Option<(f32, f32)> {
        Some((40.0, 20.0))
    }
    fn get(&mut self, _: &str, w: i32, h: i32, _: &style::Style) -> Option<std::rc::Rc<image::Image>> {
        Some(std::rc::Rc::new(image::Image::new(w, h, 0xff33_6699)))
    }
}

fn drawn(s: &Sheeted, w: i32, h: i32) -> Canvas {
    let mut c = Canvas::new(w, h, 0);
    View { page: &s.page, zoom: 1.0, area: Rect::new(0, 0, w, h), scroll: (0.0, 0.0), layers: &|_| (0.0, 0.0), fields: &s.fields, focus: None, field_scroll: &|_| 0, selection: None, marks: &[], mark: 0, base: 0 }.paint(&mut c, &mut NoPictures);
    c
}

#[test]
fn painting() {
    let s = open("<div style='width:100px;height:100px;background:#ff0000;border-radius:50%'></div><img src=a.png style='display:block'><div style='width:100px;height:20px;background:linear-gradient(90deg,#000,#fff)'></div>");
    let c = drawn(&s, 200, 200);
    let at = |x: i32, y: i32| c.px[(y * c.w + x) as usize] & 0xffffff;
    assert_eq!([at(50, 50), at(2, 2), at(150, 50), at(20, 110)], [0xff0000, 0xffffff, 0xffffff, 0x336699]);
    let (l, r) = (at(5, 130) & 0xff, at(95, 130) & 0xff);
    assert!(l < 30 && r > 225, "{l} {r}");
}

#[test]
fn svg_shapes() {
    let doc = html::parse("<svg viewBox='0 0 10 10' width=20 height=20><rect width=5 height=10 fill=red /><path d='M5 0h5v5h-5z' fill='currentColor'/><circle cx=7.5 cy=7.5 r=2.5 fill='#0000ff'/></svg>");
    let n = svg::root(&doc).unwrap();
    assert_eq!(svg::size(&doc, n), (20.0, 20.0));
    let i = svg::render(&doc, n, 40, 40, 0xff00_ff00, None);
    let at = |x: usize, y: usize| i.px[y * 40 + x];
    assert_eq!([at(5, 20), at(30, 5), at(30, 30)], [0xffff_0000, 0xff00_ff00, 0xff00_00ff]);
    assert_eq!(at(21, 39) >> 24, 0);
}

#[test]
fn blurred_box() {
    let s = open("<div style='margin:50px;width:100px;height:100px;background:#000;filter:blur(10px)'></div>");
    let c = drawn(&s, 200, 200);
    let at = |x: i32, y: i32| (c.px[(y * c.w + x) as usize] & 0xff) as i32;
    // Orta dolu, kenar yarı yarıya, uzak boş; simetrik
    assert!(at(100, 100) < 3 && (at(50, 100) - 128).abs() < 12 && at(10, 100) > 250, "{} {} {}", at(100, 100), at(50, 100), at(10, 100));
    assert!((at(40, 100) - at(159, 100)).abs() < 8 && (at(100, 40) - at(40, 100)).abs() < 8);
}

#[test]
fn svg_masks() {
    let doc = html::parse(
        "<svg viewBox='0 0 20 20'><mask id=a style='mask-type:alpha'><rect width=10 height=20 fill-opacity=.5 /></mask><mask id=l><rect width=20 height=20 fill=white /><rect width=20 height=5 fill=black /></mask>
         <clipPath id=c><rect x=15 width=5 height=20 /></clipPath><g mask='url(#a)'><rect width=20 height=10 fill=red /></g><rect y=10 width=10 height=10 fill=blue mask='url(#l)'/><rect width=20 height=20 fill=lime clip-path='url(#c)'/></svg>",
    );
    let i = svg::render(&doc, svg::root(&doc).unwrap(), 20, 20, 0, None);
    let at = |x: usize, y: usize| i.px[y * 20 + x];
    assert!((126..=129).contains(&(at(5, 5) >> 24)) && at(5, 5) & 0xffffff == 0xff0000, "{:x}", at(5, 5));
    assert_eq!([at(12, 5), at(5, 15), at(17, 5)], [0, 0xff00_00ff, 0xff00_ff00]);
    // Kendini maskeleyen maske sonsuza gitmez
    let doc = html::parse("<svg viewBox='0 0 9 9'><mask id=a><rect width=9 height=9 mask='url(#a)'/></mask><rect width=9 height=9 mask='url(#a)'/></svg>");
    svg::render(&doc, svg::root(&doc).unwrap(), 9, 9, 0, None);
}

#[test]
fn text_background() {
    let s = open("<h1 style='margin:0;font-size:60px;background:linear-gradient(#ff0000,#ff0000);-webkit-background-clip:text;-webkit-text-fill-color:transparent'>MMM</h1><p style='margin:0;font-size:40px'>x<span style='color:transparent;background:#00ff00;background-clip:text'>MM</span>");
    let c = drawn(&s, 300, 130);
    let count = |col: u32, y: std::ops::Range<i32>| y.flat_map(|y| (0..300).map(move |x| (x, y))).filter(|&(x, y)| c.px[(y * c.w + x) as usize] & 0xffffff == col).count();
    // Harflerin içi boyalı, arası boş
    let (red, white) = (count(0xff0000, 0..60), count(0xffffff, 0..60));
    assert!(red > 800 && white > 9000, "{red} {white}");
    let green = count(0x00ff00, 68..130);
    assert!(green > 200 && green < 1500, "{green}");
}

#[test]
fn gif_first_frame() {
    // 2×2, dört renk; LZW en az 2 bit
    let g = b"GIF89a\x02\x00\x02\x00\x91\x00\x00\xff\x00\x00\x00\xff\x00\x00\x00\xff\xff\xff\xff\x2c\x00\x00\x00\x00\x02\x00\x02\x00\x00\x02\x03\x44\x34\x05\x00\x3b";
    let i = image::decode(g).unwrap();
    assert_eq!((i.w, i.h), (2, 2));
    assert_eq!(i.px.iter().map(|p| p & 0xffffff).collect::<Vec<_>>(), [0xff0000, 0x00ff00, 0x0000ff, 0xffffff]);
    // Kesik dosyalar çökertmez
    for n in 0..g.len() {
        let _ = image::decode(&g[..n]);
    }
}

#[test]
fn page_fuzz() {
    // Larp'ta ana iş parçacığının yığını da 8 MB'dir
    std::thread::Builder::new().stack_size(8 << 20).spawn(random_pages).unwrap().join().unwrap();
}

fn random_pages() {
    let parts = [
        "<table>", "<tr>", "<td colspan=3>", "<td rowspan=2>", "</table>", "<div class=a>", "<div class=b>", "<div class=c>", "<div class=d>", "<div class=e>", "</div>", "<p>", "<b>", "</b>", "<a href=x>", "</a>", "sözcük ", "uzunuzunuzunuzunsözcük",
        "<br>", "<img src=q>", "<input>", "<textarea>x</textarea>", "<select><option>a</select>", "<ul>", "<li>", "</ul>", "<details>", "<summary>", "</details>", "<svg><path d='M0 0L9 9z'/></svg>", "<span class=a>", "<span class=c>", "</span>", "<pre>", "\n", "</pre>", "日本", "<hr>",
    ];
    let vals = ["flex", "grid", "table", "block", "inline-block", "contents", "table-cell", "inline-flex", "none", "auto", "0", "-5px", "50%", "100vh", "calc(100% - 9px)", "1e9px", "left", "right", "both", "absolute", "relative", "fixed", "sticky", "hidden", "scroll", "nowrap", "1", "repeat(auto-fill,minmax(10px,1fr))", "span 2", "min-content", "wrap", "column", "baseline", "center", "var(--x)", "1 2 0", "#abc", "url(z)", "linear-gradient(red,blue)"];
    let props = ["display", "width", "height", "min-width", "max-height", "float", "clear", "position", "top", "left", "overflow", "white-space", "flex", "flex-wrap", "flex-direction", "grid-template-columns", "grid-column", "margin", "padding", "border", "align-items", "justify-content", "vertical-align", "background", "font-size", "line-height", "z-index", "--x", "gap", "aspect-ratio", "text-indent"];
    let mut s: u64 = 7;
    let mut rnd = |n: usize| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % n as u64) as usize
    };
    for i in 0..1500 {
        let mut css = String::new();
        for c in ["a", "b", "c", "d", "e"] {
            css += &format!(".{c}{{");
            for _ in 0..rnd(6) {
                css += &format!("{}:{};", props[rnd(props.len())], vals[rnd(vals.len())]);
            }
            css += "}";
        }
        let body: String = (0..1 + rnd(50)).map(|_| parts[rnd(parts.len())]).collect();
        let s = open_at(&format!("<style>{css}</style>{body}"), (1.0 + rnd(900) as f32, 300.0));
        assert!(s.page.width.is_finite() && s.page.height.is_finite(), "{i}: {css}{body}");
        drawn(&s, 120, 90);
        s.page.hit(10.0, 10.0, &|_| (0.0, 0.0));
    }
    // Çok derin iç içelik
    open(&"<div style='display:flex'>".repeat(3000));
}

#[test]
fn transforms() {
    let draw = |css: &str, inner: &str| {
        let s = open(&format!("<div style='position:absolute;left:50px;top:50px;width:40px;height:20px;background:#f00;{css}'>{inner}</div>"));
        let mut c = Canvas::new(150, 150, 0);
        View { page: &s.page, zoom: 1.0, area: Rect::new(0, 0, 150, 150), scroll: (0.0, 0.0), layers: &|_| (0.0, 0.0), fields: &s.fields, focus: None, field_scroll: &|_| 0, selection: None, marks: &[], mark: 0, base: 0 }.paint(&mut c, &mut NoPictures);
        (c, s)
    };
    let px = |c: &Canvas, x: i32, y: i32| c.px[(y * 150 + x) as usize] & 0xffffff;
    // Kutunun kapladığı alan (sol, üst, sağ, alt)
    let area = |c: &Canvas| {
        let on = |x: i32, y: i32| px(c, x, y) == 0xff0000;
        let all: Vec<(i32, i32)> = (0..150).flat_map(|y| (0..150).map(move |x| (x, y))).filter(|p| on(p.0, p.1)).collect();
        (all.iter().map(|p| p.0).min().unwrap(), all.iter().map(|p| p.1).min().unwrap(), all.iter().map(|p| p.0).max().unwrap() + 1, all.iter().map(|p| p.1).max().unwrap() + 1)
    };
    for (css, want) in [
        ("", (50, 50, 90, 70)),
        ("transform:translate(10px,-50%)", (60, 40, 100, 60)),
        ("transform:scale(2)", (30, 40, 110, 80)),
        ("transform:scale(.5,2)", (60, 40, 80, 80)),
        ("transform:rotate(90deg)", (60, 40, 80, 80)),
        ("transform:rotate(.5turn) translate(10px,0)", (40, 50, 80, 70)),
        ("transform:rotate(90deg);transform-origin:0 0", (30, 50, 50, 90)),
        ("transform:scale(2);transform-origin:left top", (50, 50, 130, 90)),
        ("rotate:90deg;translate:20px 0", (80, 40, 100, 80)),
        ("scale:2 1", (30, 50, 110, 70)),
        ("transform:matrix(1,0,0,1,5,6)", (55, 56, 95, 76)),
        ("transform:scaleX(-1)", (50, 50, 90, 70)),
        // Dıştaki kırpma dönüşümden sonra, içteki önce uygulanır
        ("transform:rotate(90deg);clip-path:none;overflow:hidden", (60, 40, 80, 80)),
    ] {
        let (c, _) = draw(css, "");
        let got = area(&c);
        let near = |a: i32, b: i32| (a - b).abs() <= 1;
        assert!(near(got.0, want.0) && near(got.1, want.1) && near(got.2, want.2) && near(got.3, want.3), "{css}: {got:?}, beklenen {want:?}");
        assert_eq!(px(&c, 5, 5), 0xffffff);
    }
    // İç içe dönüşüm ve isabet
    let (c, s) = draw("transform:rotate(90deg)", "<b id=ic style='position:absolute;left:0;top:0;width:10px;height:10px;background:#00f;transform:scale(.5)'></b>");
    assert_eq!((px(&c, 74, 44), px(&c, 78, 41)), (0x0000ff, 0xff0000));
    let hit = |x: f32, y: f32| s.page.hit(x, y, &|_| (0.0, 0.0)).map(|d| d.node);
    assert_eq!(hit(75.0, 45.0), Some(s.id("ic")));
    assert_ne!(hit(65.0, 75.0), hit(55.0, 55.0));
    assert!(hit(65.0, 75.0).is_some());
    // Yarı saydamlık dönüşümde de korunur
    let (c, _) = draw("transform:rotate(180deg);opacity:.5", "");
    let p = px(&c, 70, 60);
    assert!((p >> 16) >= 0xfd && (p & 0xff).abs_diff(0x7f) < 3, "{p:06x}");
}

#[test]
fn states() {
    let mut s = open("<style>a:hover{color:#010203}li:hover>ul{display:block}ul ul{display:none}.x:not(:hover){color:#040506}input:focus{color:#070809}p:active{color:#0a0b0c}div:focus-within{color:#0d0e0f}</style><ul><li id=l>x<ul id=u><li>y</ul></ul><a id=a href=q>b</a><i class=x id=x>i</i><div id=d><input id=n></div><p id=p>");
    let color = |s: &Sheeted, id: &str| styled(&s.doc, VIEW).nodes[s.id(id)].as_ref().map(|s| (s.color & 0xffffff, s.display == style::Display::None));
    assert_eq!((color(&s, "u").unwrap().1, color(&s, "x").unwrap().0), (true, 0x040506));
    let set = |s: &mut Sheeted, hover: &str, active: &str, focus: &str| {
        let id = |i: &str| if i.is_empty() { html::NONE } else { s.id(i) };
        s.doc.states = html::States { hover: id(hover), active: id(active), focus: id(focus), ..Default::default() };
    };
    set(&mut s, "a", "p", "n");
    assert_eq!(["a", "p", "n", "d"].map(|i| color(&s, i).unwrap().0), [0x010203, 0x0a0b0c, 0x070809, 0x0d0e0f]);
    set(&mut s, "l", "", "");
    assert!(!color(&s, "u").unwrap().1);
    set(&mut s, "x", "", "");
    assert_ne!(color(&s, "x").unwrap().0, 0x040506);
    let mut sheet = style::Sheet::default();
    sheet.add("a:hover{color:red} .x:not(:hover){color:red} p b{color:red}", &Media { width: 800.0, height: 600.0 });
    let r = |i: &str| sheet.reacts(&s.doc, &[s.id(i)]);
    assert_eq!([r("a"), r("x"), r("p"), r("l")], [true, true, false, false]);
}

#[test]
fn motions() {
    use crate::web::motion::{Ease, Motions, Step};
    for (e, t, want) in [("ease", 0.5, 0.8024), ("ease-in-out", 0.25, 0.1291), ("linear", 0.3, 0.3), ("steps(4)", 0.6, 0.5), ("steps(4,start)", 0.6, 0.75), ("cubic-bezier(.5,-1,.5,2)", 0.5, 0.5)] {
        let v = Ease::parse(e).unwrap().at(t);
        assert!((v - want).abs() < 0.002, "{e}: {v}");
    }
    let media = Media { width: 800.0, height: 600.0 };
    let mut sheet = style::Sheet::default();
    sheet.add(
        "@keyframes don{to{transform:rotate(1turn)}}@keyframes renk{0%{background:#000}50%{background:#f00}100%{background:#fff}}
        #a{animation:don 1s linear infinite}#b{animation:renk 1s linear 1 .5s both}#c{transition:background-color 1s linear,left 1s;background:#000;left:0}#c.x{background:#ffffff;left:100px}
        #d{animation:don 1s infinite paused}#e{transition:none}#f{transition:color 1s linear}#f.x{color:#fff}",
        &media,
    );
    let mut doc = html::parse("<div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div><p id=f><b id=g>x</b></p>");
    let ua = style::user_agent(&media);
    let id = |d: &Document, i: &str| (0..d.nodes.len()).find(|&n| d.attr(n, "id") == Some(i)).unwrap();
    let ids: Vec<NodeId> = ["a", "b", "c", "f", "g"].iter().map(|i| id(&doc, i)).collect();
    let mut m = Motions::default();
    let run = |d: &Document, m: &mut Motions| style::compute_at(d, &ua, &sheet, media, Some(m));
    let at = |s: &Styles, i: usize| s.nodes[ids[i]].clone().unwrap();
    let s = run(&doc, &mut m);
    assert_eq!((at(&s, 1).bg, at(&s, 2).bg), (0xff000000, 0xff000000));
    // Yalnızca dönen öğe: çizim listesi yeter
    let Step::Draw(l) = m.advance(250.0) else { panic!() };
    assert_eq!(l[0].key, (ids[0], 0));
    let t = l[0].new.turn.clone().unwrap();
    assert!(t.m[0].abs() < 1e-3 && (t.m[1] - 1.0).abs() < 1e-3, "{t:?}");
    assert_eq!(m.wake(), Some(0.0));
    // Sınıf değişince geçiş başlar
    for i in [2, 3] {
        doc.set_attr(ids[i], "class", "x".into());
    }
    let s = run(&doc, &mut m);
    assert_eq!(at(&s, 2).bg, 0xff000000);
    let Step::Patch(l) = m.advance(750.0) else { panic!() };
    let new = |n: usize| l.iter().find(|m| m.key.0 == ids[n]).unwrap().new.clone();
    assert_eq!((new(2).bg, new(1).bg, new(3).color & 0xffffff), (0xff808080, 0xff800000, 0x808080));
    assert!(new(2).inset[3].px > 70.0);
    // Kalıtan öğe de yarı yolda
    let s = run(&doc, &mut m);
    assert_eq!(at(&s, 4).color & 0xffffff, 0x808080);
    m.advance(1000.0);
    assert!(matches!(m.advance(1300.0), Step::Full));
    let s = run(&doc, &mut m);
    assert_eq!((at(&s, 2).bg, at(&s, 2).inset[3].px, at(&s, 4).color), (0xffffffff, 100.0, 0xffffffff));
    m.advance(1600.0);
    let s = run(&doc, &mut m);
    assert_eq!(at(&s, 1).bg, 0xffffffff);
    let kinds: Vec<_> = m.told.iter().map(|t| (t.kind, t.key.0 == ids[1])).collect();
    assert!(kinds.contains(&("animationend", true)) && kinds.contains(&("transitionend", false)) && kinds.contains(&("animationiteration", false)), "{kinds:?}");
    // Yalnızca dönen kalınca yine ucuz yol
    assert!(matches!(m.advance(1700.0), Step::Draw(_)));
}
