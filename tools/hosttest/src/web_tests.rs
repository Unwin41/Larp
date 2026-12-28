//! liblarp::web: adresler, karakter kümeleri, HTML ağacı, stiller, yerleşim,
//! formlar ve çerezler.

use crate::web::cookie::{Jar, parse_date};
use crate::web::css::Sheet;
use crate::web::form::{self, FieldKind};
use crate::web::html::{self, Document, decode_entities};
use crate::web::layout::{Options, Page, layout};
use crate::web::url::{Url, form_encode, parse_data};
use crate::web::charset;

fn page_with(src: &str, width: usize, size: &dyn Fn(&str) -> Option<(usize, usize)>) -> (Document, Page) {
    let doc = html::parse(src);
    let fields = form::collect(&doc);
    let base = Url::parse("http://larp.org/dizin/sayfa.html").unwrap();
    let sheet = Sheet::from_document(&doc, width as u32 * 8);
    let p = layout(&doc, &sheet, &Options { width, base: &base, fields: &fields, styles: true, numbers: false, picture_size: size });
    for l in &p.lines {
        assert!(l.text().chars().count() <= width, "satır taştı ({width}): {:?}", l.text());
        assert!(!l.text().contains(|c: char| c.is_control()), "denetim karakteri: {:?}", l.text());
    }
    (doc, p)
}

fn page(src: &str, width: usize) -> Page {
    page_with(src, width, &|_| None).1
}

fn text(src: &str, width: usize) -> String {
    page(src, width).to_text(false)
}

#[test]
fn urls() {
    let b = Url::parse("HTTP://User:pw@Larp.org:80/a/b/c?x=1#y").unwrap();
    assert_eq!(b.to_string(), "http://larp.org/a/b/c?x=1#y");
    for (rel, want) in [
        ("d", "http://larp.org/a/b/d"),
        ("./d/", "http://larp.org/a/b/d/"),
        ("../d", "http://larp.org/a/d"),
        ("../../../d", "http://larp.org/d"),
        ("..", "http://larp.org/a/"),
        (".", "http://larp.org/a/b/"),
        ("/", "http://larp.org/"),
        ("//b.org:8080", "http://b.org:8080/"),
        ("?q=a b", "http://larp.org/a/b/c?q=a%20b"),
        ("#z", "http://larp.org/a/b/c?x=1#z"),
        ("", "http://larp.org/a/b/c?x=1"),
        ("https://c.org", "https://c.org/"),
        ("çay/ş?ğ", "http://larp.org/a/b/%C3%A7ay/%C5%9F?%C4%9F"),
        ("a%20b", "http://larp.org/a/b/a%20b"),
        (" x\n y ", "http://larp.org/a/b/x%20y"),
        ("mailto:a@b.c", "mailto:a@b.c"),
        ("\\k\\l", "http://larp.org/k/l"),
        ("a:b", "a:b"),
    ] {
        assert_eq!(b.join(rel).unwrap().to_string(), want, "{rel:?}");
    }
    assert_eq!(Url::parse("https://çiçek.com.tr/").unwrap().host, "xn--iek-1lab.com.tr");
    assert_eq!(Url::parse("http://bücher.de").unwrap().host, "xn--bcher-kva.de");
    assert!(Url::parse("http://a b/").is_none());
    assert!(Url::parse("http:///").is_none());
    assert!(Url::parse("http://a:99999/").is_none());
    assert!(Url::parse("yalnız/göreli").is_none());
    let user = |s: &str| Url::from_user(s).map(|u| u.to_string());
    assert_eq!(user("lua.org").as_deref(), Some("https://lua.org/"));
    assert_eq!(user("10.0.2.2:8080/x").as_deref(), Some("http://10.0.2.2:8080/x"));
    assert_eq!(user("localhost").as_deref(), Some("http://localhost/"));
    assert_eq!(user("/tmp/a b?.html").as_deref(), Some("file:///tmp/a%20b%3F.html"));
    assert_eq!(Url::from_user("/tmp/a b?.html").unwrap().file_path(), "/tmp/a b?.html");
    assert_eq!(user("hava durumu"), None);
    assert_eq!(user("kelime"), None);
    assert_eq!(form_encode("a b&ç=*"), "a+b%26%C3%A7%3D*");
    assert_eq!(parse_data("text/html;base64,PGI+").unwrap(), ("text/html".into(), b"<b>".to_vec()));
    assert_eq!(parse_data(",a%20b").unwrap(), ("text/plain".into(), b"a b".to_vec()));
}

#[test]
fn charsets() {
    assert_eq!(charset::decode(b"\xfe\xfd\xf0\xde\xdd\xd0", Some("iso-8859-9"), true), "şığŞİĞ");
    assert_eq!(charset::decode(b"<meta charset=windows-1254>\xfe", None, true), "<meta charset=windows-1254>ş");
    assert_eq!(charset::decode(b"<META http-equiv=content-type content=\"text/html; charset=ISO-8859-2\">\xb1", None, true).chars().last(), Some('ą'));
    assert_eq!(charset::decode("ğ".as_bytes(), None, true), "ğ");
    assert_eq!(charset::decode(b"\xfe", None, true), "ş");
    assert_eq!(charset::decode(b"\xff\xfea\0\x1f\x01", Some("utf-8"), true), "ağ");
    assert_eq!(charset::decode(b"\x80\x93", Some("latin1"), true), "€“");
    assert_eq!(charset::from_content_type("text/html; Charset=\"UTF-8\""), Some("UTF-8"));
}

#[test]
fn entities() {
    assert_eq!(decode_entities("a &lt; b &amp;&amp; c &gt d", false), "a < b && c > d");
    assert_eq!(decode_entities("&#305;&#x131;&#X131 &#150; &#0;", false), "ııı – \u{fffd}");
    assert_eq!(decode_entities("&notit; &notin; &CounterClockwiseContourIntegral;", false), "¬it; ∉ ∳");
    assert_eq!(decode_entities("?a=1&copy=2&lt=3&amp;b", true), "?a=1&copy=2&lt=3&b");
    assert_eq!(decode_entities("& &; &yok; &#; &#x; AT&T", false), "& &; &yok; &#; &#x; AT&T");
    assert_eq!(decode_entities("&zwnj;&AElig;&zwj;&Gbreve;&scedil;", false), "\u{200c}Æ\u{200d}Ğş");
}

#[test]
fn layout_blocks_links_and_wrap() {
    let p = page(
        "<title> Deneme \n sayfası </title><h1>Başlık</h1><p>Bir <a href=x.html>iki üç</a> dört beş altı yedi.<p>Son <b>kalın</b><br>satır",
        20,
    );
    assert_eq!(p.to_text(false), "Başlık\n══════\n\nBir iki üç dört beş\naltı yedi.\n\nSon kalın\nsatır\n");
    assert_eq!(p.links[0].as_ref().unwrap().to_string(), "http://larp.org/dizin/x.html");
    let linked: String = p.lines.iter().flat_map(|l| &l.spans).filter(|s| s.link == Some(0)).map(|s| s.text.as_str()).collect();
    assert_eq!(linked, "iki üç");
    assert!(p.lines.iter().flat_map(|l| &l.spans).any(|s| s.text == "kalın" && s.style.bold));
    // Satır sonuna denk gelen bağlantı iki satıra bölünür, numarası aynı kalır
    let p = page("<a href=/>aaaa bbbb</a>", 5);
    assert_eq!(p.lines.len(), 2);
    assert!(p.lines.iter().all(|l| l.spans[0].link == Some(0)));
    // Uzun sözcük bölünür; bölünmez boşluk bölünmez
    assert_eq!(text("abcdefghij", 4), "abcd\nefgh\nij\n");
    assert_eq!(text("aa b&nbsp;c", 5), "aa\nb c\n");
    // Kenar boşlukları birleşir, boş bloklar yer kaplamaz
    assert_eq!(text("<div><p>a</p></div><div></div><p></p><div><p>b</div>c", 10), "a\n\nb\n\nc\n");
    assert_eq!(text("a<br><br>b<hr>c", 5), "a\n\nb\n─────\nc\n");
}

#[test]
fn lists_quotes_pre() {
    assert_eq!(text("<ul><li>bir<li>iki<ul><li>alt satır uzun</ul><li><p>üç</ul>son", 14), "• bir\n• iki\n  ○ alt satır\n    uzun\n• üç\n\nson\n");
    assert_eq!(text("<ol start=9><li>a<li>b<li value=20>c</ol>", 20), " 9. a\n10. b\n20. c\n");
    assert_eq!(text("<ol type=a><li>x<li>y</ol><ol type=I><li>x<li>y</ol><ol reversed><li>x<li>y</ol>", 20), "a. x\nb. y\n\n I. x\nII. y\n\n2. x\n1. y\n");
    assert_eq!(text("a<blockquote><p>b c<p>d</blockquote>e", 5), "a\n\nb c\n\nd\n\ne\n");
    assert_eq!(text("a<blockquote><p>b c<p>d</blockquote>e", 12), "a\n\n│ b c\n│\n│ d\n\ne\n");
    assert_eq!(text("<pre>\n  a\tb\n\n    c  d</pre>", 40), "  a     b\n\n    c  d\n");
    assert_eq!(text("<dl><dt>Ad<dd>Açıklama<dt>B<dd>C</dl>", 30), "Ad\n    Açıklama\nB\n    C\n");
    assert_eq!(text("x<sup>2</sup> y<sup>n+1</sup> k<sup>[3]</sup> <q>s</q>", 40), "x² y^n+1 k[3] “s”\n");
    assert_eq!(text("<li>a<li>b", 10), "• a\n• b\n");
}

#[test]
fn malformed_html() {
    // Kapanışı bloğu aşan biçim öğeleri
    let p = page("<b>bir<p>iki</b> üç</p>dört", 40);
    let bold = |p: &Page, t: &str| p.lines.iter().flat_map(|l| &l.spans).find(|s| s.text.contains(t)).unwrap_or_else(|| panic!("{t} yok")).style.bold;
    assert!(bold(&p, "bir") && bold(&p, "iki") && !bold(&p, "üç") && !bold(&p, "dört"));
    let p = page("<p><b>bir<p>iki</b> üç", 40);
    assert!(bold(&p, "bir") && bold(&p, "iki") && !bold(&p, "üç"));
    let p = page("<b><div><p>x1</b>x2</p>x3</div>x4", 40);
    assert!(bold(&p, "x1") && !bold(&p, "x2") && !bold(&p, "x3") && !bold(&p, "x4"));
    // Kapanmamış bağlantı yeni bağlantıda biter
    let p = page("<a href=1>a <a href=2>b</a> c", 40);
    let l: Vec<_> = p.lines[0].spans.iter().map(|s| (s.text.trim().to_string(), s.link)).filter(|s| !s.0.is_empty()).collect();
    assert_eq!(l, [("a".into(), Some(0)), ("b".into(), Some(1)), ("c".into(), None)]);
    assert_eq!(text("<script>if (a</b) '<p>'</script>x<!-- <p> --><style>p{}</style>y<!-->z", 40), "xyz\n");
    assert_eq!(text("a < b <3 </> <p", 40), "a < b <3\n");
    assert_eq!(text("<textarea><b>x</b></textarea>", 40), "[<b>x</b>________________]\n");
    // Kaçış dizileri terminale sızmaz
    assert_eq!(text("a\u{1b}[31mb\u{9b}c&#27;[2J<pre>\u{1b}]0;x\u{7}</pre>", 40), "a[31mbc[2J\n\n]0;x\n");
    // Derin iç içelik yığını taşırmaz
    let deep = format!("{}dip{}", "<div>".repeat(50_000), "</div>".repeat(50_000));
    assert_eq!(text(&deep, 40), "dip\n");
    let deep = format!("{}dip", "<table><tr><td>".repeat(3000));
    assert!(text(&deep, 40).contains("dip"));
    assert!(text(&"<blockquote><ul><li>".repeat(500), 20).len() < 100_000);
    // g + birleşen kısa = ğ, simge yazı tipi ve ten rengi atılır
    assert_eq!(text("dag\u{306} \u{e900}x\u{200b}y", 40), "dağ xy\n");
}

#[test]
fn tables() {
    let t = "<table border=1><tr><th>Ad<th>Sayı<tr><td>elma<td align=right>3<tr><td>armut<td align=right>12</table>";
    assert_eq!(text(t, 40), "Ad    │ Sayı\n──────┼─────\nelma  │    3\narmut │   12\n");
    // Yerleşim tablosu çizgisizdir; colspan ve rowspan
    assert_eq!(text("<table><tr><td>a<td>b<tr><td colspan=2>uzun hücre</table>", 40), "a     b\nuzun hücre\n");
    assert_eq!(text("<table><tr><td rowspan=2>x<br>y<br>z<td>1<tr><td>2</table>", 40), "x  1\ny  2\nz\n");
    // Dar ekranda sütunlar daralır, sığmazsa alt alta yazılır
    let w = "<table border=1><tr><th>Başlık<th>Açıklama<tr><td>birinci<td>uzunca bir açıklama metni burada</table>";
    let s = text(w, 30);
    assert!(s.lines().all(|l| l.chars().count() <= 30) && s.contains("birinci │ "), "{s}");
    assert_eq!(text(w, 9), "Başlık:\nbirinci\nAçıklama:\nuzunca\nbir\naçıklama\nmetni\nburada\n");
    // İç içe tablolar
    let n = "<table><tr><td><table><tr><td>a<td>b</table><td><table border=1><tr><td>c<td>d</table></table>";
    assert_eq!(text(n, 40), "a  b  c │ d\n");
    assert_eq!(text("<table><caption>Ad</caption><tr><td>tek</table>", 40), "Ad\ntek\n");
    // Hücredeki bağlantı ve kimlik korunur
    let p = page("<table><tr><td>a<td id=h><a href=q>b</a></table>", 40);
    assert_eq!(p.anchor("h"), Some(0));
    assert!(p.lines[0].spans.iter().any(|s| s.link == Some(0) && s.text == "b"));
    // Satır dışındaki içerik kaybolmaz
    assert!(text("<table><form action=/><tr><td>a<td>b</tr></form>dış</table>", 40).contains("a  b"));
}

#[test]
fn styles() {
    let s = "<style>/* x */ .gizli, #yok > b { display:none } @media (max-width: 400px) { .dar { display:none } } \
             @media print { p { display:none } } p.sag { text-align: right } em { font-weight: bold !important } \
             a:hover { display: none } ul.menu li { display: inline } h2 { text-transform: uppercase }</style>";
    assert_eq!(text(&format!("{s}<div class='a gizli'>1</div><div id=yok><b>2</b><i><b>3</b></i></div><p>4</p><a href=/>5</a>"), 100), "3\n\n4\n\n5\n");
    assert_eq!(text(&format!("{s}<span class=dar>x</span>y"), 40), "y\n");
    assert_eq!(text(&format!("{s}<span class=dar>x</span>y"), 60), "xy\n");
    assert_eq!(text(&format!("{s}<p class=sag>ab"), 6), "    ab\n");
    assert_eq!(text(&format!("{s}<ul class=menu><li>a<li>b</ul>"), 20), "a b\n");
    assert_eq!(text(&format!("{s}<h2>istanbul ışık</h2>"), 20), "İSTANBUL IŞIK\n");
    assert_eq!(text(&format!("<html lang=en>{s}<h2>istanbul</h2>"), 20), "ISTANBUL\n");
    assert_eq!(text("<p hidden>a</p><p style='display:none'>b</p><p style='visibility:hidden'>c<b style='visibility:visible'>d</b></p>", 20), "d\n");
    let p = page("<p style='color:#c00'>kırmızı <font color=#222>siyah</font>", 40);
    let c: Vec<_> = p.lines[0].spans.iter().map(|s| s.style.color.is_some()).collect();
    assert_eq!(c, [true, false]);
    // Bozuk stiller
    for bad in ["{", "}", "a{", "@media", "@media{", "a{b", "/*", "a[", "a[b='{'{}", ">{}", "a>{color:red}", "\"{"] {
        assert_eq!(text(&format!("<style>{bad}</style>x"), 10), "x\n");
    }
}

#[test]
fn images() {
    assert_eq!(text("<img src=a.png alt='Bir  kedi'> <img src=/k/b.png> <img src=c.png alt=''><img src=p.gif width=1 height=1 alt=iz>", 40), "[Bir kedi] [b.png]\n");
    // Yalnızca simge içeren bağlantı ad kazanır
    assert_eq!(text("<a href=/ev aria-label='Ana sayfa'><svg><title>x</title></svg></a> <a href=/yol/sepet><img src=i.png alt=''></a>", 60), "[Ana sayfa] [sepet]\n");
    let size = |u: &str| (u == "http://larp.org/dizin/a.png").then_some((80, 40));
    let (_, p) = page_with("önce <a href=b><img src=a.png></a> sonra", 40, &size);
    assert_eq!((p.pictures[0].cols, p.pictures[0].rows), (20, 5));
    assert_eq!(p.lines.len(), 7);
    assert_eq!(p.lines[2].spans[0].picture, Some((0, 1)));
    assert_eq!(p.lines[2].spans[0].link, Some(0));
    let (_, p) = page_with("<table><tr><td><img src=a.png><td>yan</table>", 40, &size);
    assert_eq!(p.lines.len(), 5, "{}", p.to_text(false));
    assert!(p.lines[0].text().ends_with("yan"));
}

#[test]
fn forms() {
    let src = "<form id=f action='/ara?eski=1' ><input name=q value='a b' size=10><input type=hidden name=h value=ü>\
        <input type=checkbox name=c checked><input type=checkbox name=d><input type=radio name=r value=1><input type=radio name=r value=2 checked>\
        <select name=s><option>bir<option value=2 selected>iki</select><textarea name=t>\nx\ny</textarea>\
        <input type=submit name=git value=Ara><button name=b value=v>Öteki</button><input name=kapali disabled value=z></form>\
        <input form=f name=dis value=1><input name=yetim>";
    let doc = html::parse(src);
    let mut f = form::collect(&doc);
    let base = Url::parse("http://larp.org/x/").unwrap();
    let id = f[0].form.unwrap();
    let go = |f: &[form::Field], b| form::submit(&doc, f, id, b, &base, &base).unwrap();
    assert_eq!(go(&f, None).url.to_string(), "http://larp.org/ara?q=a+b&h=%C3%BC&c=on&r=2&s=2&t=x%0D%0Ay&git=Ara&dis=1");
    let b = f.iter().position(|x| x.name == "b").unwrap();
    assert!(go(&f, Some(b)).url.to_string().contains("&b=v&") && !go(&f, Some(b)).url.to_string().contains("git="));
    let r1 = f.iter().position(|x| x.kind == FieldKind::Radio).unwrap();
    form::select_radio(&mut f, r1);
    f[0].set_text("yeni\n değer");
    assert_eq!(f[0].value, "yeni değer");
    assert!(go(&f, None).url.to_string().contains("q=yeni+de%C4%9Fer") && go(&f, None).url.to_string().contains("&r=1&"));
    form::reset(&mut f, Some(id));
    assert!(go(&f, None).url.to_string().contains("q=a+b") && go(&f, None).url.to_string().contains("&r=2&"));
    assert_eq!(text(src, 200), "[a b_______] [x] [ ] ( ) (•) [iki ▾] [x …_____________________] [ Ara ] [ Öteki ] [z_______________________]\n[1_______________________] [________________________]\n");
    // Betik düğmeleri düz metindir; bitişik bağlantılar ayrılır
    assert_eq!(text("<button type=button>Menü</button><a href=1>a</a><a href=2>b</a>c<pre>x<button>y</button>()</pre>", 40), "Menü a bc\n\nxy()\n");
    // POST ve çok parçalı
    let doc = html::parse("<form method=POST action=p><input name=a value='1&2'><button>ok</button></form><form method=post enctype=multipart/form-data><input name='x\"y' value=v><input type=file name=d></form>");
    let f = form::collect(&doc);
    let s = form::submit(&doc, &f, f[0].form.unwrap(), None, &base, &base).unwrap();
    assert_eq!((s.url.to_string().as_str(), s.body), ("http://larp.org/x/p", Some(("application/x-www-form-urlencoded".into(), b"a=1%262".to_vec()))));
    let s = form::submit(&doc, &f, f[2].form.unwrap(), None, &base, &base).unwrap();
    let (ty, body) = s.body.unwrap();
    let bnd = ty.split("boundary=").nth(1).unwrap();
    let body = String::from_utf8(body).unwrap();
    assert!(body.starts_with(&format!("--{bnd}\r\nContent-Disposition: form-data; name=\"x%22y\"\r\n\r\nv\r\n--{bnd}\r\n")) && body.ends_with(&format!("--{bnd}--\r\n")), "{body}");
}

#[test]
fn document_info() {
    let d = html::parse("<html lang=tr><head><title>A &amp; B</title><base href='/k/'><meta http-equiv=Refresh content=\"5; URL='y.html'\"></head><body><svg><title>x</title></svg>");
    assert_eq!(d.title().as_deref(), Some("A & B"));
    assert_eq!(d.base_href(), Some("/k/"));
    assert_eq!(d.refresh(), Some((5, "y.html".into())));
    assert_eq!(html::parse("<svg><title>x</title></svg>").title(), None);
    let p = page("<p>a<p id=iki>b<p><a name=uc>c</a><div id=son></div>", 20);
    assert_eq!((p.anchor("iki"), p.anchor("uc"), p.anchor("son"), p.anchor("yok")), (Some(2), Some(4), Some(4), None));
    assert!(page("<a href=/a>x</a>", 20).to_text(true).contains("x\n\nBağlantılar:\n   1. http://larp.org/a\n"));
}

#[test]
fn cookies() {
    let u = |s: &str| Url::parse(s).unwrap();
    let mut j = Jar::default();
    let now = 1_000_000_000;
    j.set(&u("http://www.larp.org/a/b"), "s=1", now);
    j.set(&u("http://www.larp.org/a/b"), "genel=2; Domain=.larp.org; Path=/", now);
    assert_eq!(j.header(&u("http://www.larp.org/a/c"), now).as_deref(), Some("s=1; genel=2"));
    assert_eq!(j.header(&u("http://www.larp.org/ab"), now).as_deref(), Some("genel=2"));
    assert_eq!(j.header(&u("http://larp.org/a"), now).as_deref(), Some("genel=2"));
    assert_eq!(j.header(&u("http://kotularp.org/a"), now), None);
    // Başkasının alanına ya da ortak soneke çerez konamaz
    let before = j.cookies.len();
    for bad in ["x=1; Domain=baska.org", "x=1; Domain=org", "x=1; Domain=alt.www.larp.org", "x=1; Secure", "__Host-x=1; Path=/", "=1", "yok", "x=\u{1}"] {
        j.set(&u("http://www.larp.org/"), bad, now);
    }
    j.set(&u("https://a.com.tr/"), "x=1; Domain=com.tr", now);
    assert_eq!(j.cookies.len(), before);
    // Süre
    j.set(&u("https://larp.org/"), "k=1; Secure; Max-Age=10; Path=/", now);
    assert_eq!(j.header(&u("https://larp.org/"), now + 9).as_deref(), Some("genel=2; k=1"));
    assert_eq!(j.header(&u("https://larp.org/"), now + 11).as_deref(), Some("genel=2"));
    assert_eq!(j.header(&u("http://larp.org/"), now).as_deref(), Some("genel=2"));
    j.set(&u("http://larp.org/"), "genel=; Domain=larp.org; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT", now);
    assert_eq!(j.header(&u("http://larp.org/"), now), None);
    assert_eq!(parse_date("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
    assert_eq!(parse_date("Sunday, 06-Nov-94 08:49:37 GMT"), Some(784_111_777));
    assert_eq!(parse_date("Tue, 29 Feb 2028 12:00:00 GMT"), Some(1_835_438_400));
    assert_eq!(parse_date("saçma"), None);
}

/// Bozulmuş girdiler: panik yok, satırlar genişliği aşmaz.
#[test]
fn fuzz() {
    let parts = [
        "<table>", "</table>", "<tr>", "<td colspan=3>", "<th rowspan=2>", "<td>", "<p>", "</p>", "<b>", "</b>", "<a href=x>", "</a>", "<ul>", "<li>", "</ul>", "<ol>", "<pre>", "</pre>", "\n", " ",
        "sözcük", "uzunuzunuzunuzunuzunsözcük", "<br>", "<hr>", "<div style='text-align:center'>", "</div>", "<input>", "<select><option>a", "</select>", "<blockquote>", "</blockquote>", "<!--", "-->", "&", "&amp;",
        "<", ">", "\"", "='", "<img src=a.png>", "<h1>", "</h1>", "<svg/>", "<svg>", "</svg>", "<dd>", "<caption>", "日本語", "<i>", "</i>", "<textarea>", "<title>", "\t", "<style>", "a{display:none}", "</style>", "<form>", "</form>", "<center>",
    ];
    let mut s: u64 = 42;
    let mut rnd = |n: usize| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % n as u64) as usize
    };
    for _ in 0..4000 {
        let n = 1 + rnd(60);
        let src: String = (0..n).map(|_| parts[rnd(parts.len())]).collect();
        let w = 1 + rnd(90);
        let size = |_: &str| Some((100, 60));
        page_with(&src, w, &size);
        page(&src, w);
    }
}

/// Betiklerin yaptığı ağaç işlemleri
#[test]
fn tree_operations() {
    use crate::web::html::{BODY, HEAD, Kind, Options as Parse, parse_into, parse_with};
    use crate::web::selector::parse_list;
    let mut d = parse_with("<!doctype html><title>t</title><!--n--><p id=a>1</p><noscript><b>x</b></noscript><template><i>şablon</i></template><ul id=l><li>1<li>2</ul>", Parse { scripting: true });
    let find = |d: &Document, s: &str| d.query(crate::web::html::DOCUMENT, &parse_list(s), true).first().copied();
    assert!(find(&d, "head > title").is_some() && find(&d, "body > p#a").is_some());
    // Betik açıkken <noscript> metindir, <template> içeriği ayrı ağaçtadır
    assert!(find(&d, "noscript b").is_none() && find(&d, "i").is_none());
    let t = find(&d, "template").unwrap();
    assert_eq!(d.inner_html(t), "<i>şablon</i>");

    let (l, a) = (find(&d, "#l").unwrap(), find(&d, "#a").unwrap());
    let f = parse_into(&mut d, "ul", "<li>3</li><li>4 &amp; 5</li>");
    let first = d.children(l)[0];
    assert_eq!(d.insert(l, f, Some(first)).unwrap().len(), 2);
    assert_eq!(d.inner_html(l), "<li>3</li><li>4 &amp; 5</li><li>1</li><li>2</li>");
    // Kendi içine taşınamaz, iskelet koparılamaz
    assert!(d.insert(first, l, None).is_none() && !d.detach(BODY) && !d.detach(HEAD));
    // Kendinin önüne koymak yerini değiştirmez
    assert!(d.insert(l, first, Some(first)).is_some());
    assert_eq!(d.index(first), Some(2));
    d.set_attr(a, "title", "\"<x>\"".into());
    assert_eq!(d.outer_html(a), "<p id=\"a\" title=\"&quot;<x>&quot;\">1</p>");
    assert!(d.remove_attr(a, "title") && !d.remove_attr(a, "title"));
    let c = d.copy(l, true);
    assert!(!d.connected(c) && d.text_content(c) == "34 & 512" && d.precedes(a, l));
    d.detach(l);
    let n = d.create(Kind::Text("yeni".into()));
    d.insert(a, n, None);
    assert_eq!(d.text_content(a), "1yeni");
    // Yalnızca ulaşılabilen kopuk ağaçlar kalır
    d.free(&|n| n == c);
    assert_eq!((d.text_content(c).as_str(), d.text_content(l).as_str()), ("34 & 512", ""));
    assert_eq!(d.text_content(a), "1yeni");
}
