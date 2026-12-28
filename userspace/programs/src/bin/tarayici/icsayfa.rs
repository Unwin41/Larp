//! `tarayici:` iç sayfaları: başlangıç, yer imleri, geçmiş, indirilenler,
//! sayfa bilgisi, kaynak, hata ve yardım.

use larp::dil;
use larp::web::url::Url;
use larp::webnet::{Raw, bookmarks, escape};
use larp::{String, ToString, Vec, format};

use crate::SCHEME;
use crate::sayfa::Doc;

const CSS: &str = "<style>
:root{color-scheme:dark}
*{box-sizing:border-box}
body{margin:0;background:#16171b;color:#e4e6eb;font:15px/1.6 sans-serif}
main{max-width:760px;margin:0 auto;padding:40px 24px}
h1{font-size:28px;margin:0 0 20px;font-weight:600}
h2{font-size:12px;margin:32px 0 10px;color:#80848f;text-transform:uppercase;letter-spacing:.06em}
a{color:#7aa2f7;text-decoration:none}
code{background:#222329;padding:1px 5px;border-radius:4px;font-size:13px}
.kutu{display:flex;gap:8px}
.kutu input{flex:1;min-width:0;background:#222329;color:#e4e6eb;border:1px solid #3a3d45;border-radius:10px;padding:10px 14px;font:16px sans-serif}
.kutu input::placeholder{color:#80848f}
button,.dugme{background:#3d63c4;color:#fff;border:0;border-radius:10px;padding:10px 18px;font:15px sans-serif;display:inline-block}
.izgara{display:grid;grid-template-columns:repeat(auto-fill,minmax(210px,1fr));gap:10px}
.kart{display:block;background:#1b1c21;border:1px solid #2a2c32;border-radius:10px;padding:12px 14px;color:#e4e6eb;overflow:hidden}
.kart b{display:block;font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.kart small,.adres{color:#80848f;font-size:12px;display:block;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
ul.liste{list-style:none;margin:0;padding:0}
ul.liste li{display:flex;gap:16px;align-items:center;border-bottom:1px solid #24262b;padding:9px 0}
ul.liste li>div{flex:1;min-width:0}
.sil{color:#e5484d;font-size:13px}
table{border-collapse:collapse;width:100%}
td,th{border-bottom:1px solid #24262b;padding:7px 12px 7px 0;text-align:left;vertical-align:top;overflow-wrap:anywhere}
th{color:#a3a7b1;font-weight:400;white-space:nowrap;width:1%}
.soluk{color:#80848f}
pre{margin:0;padding:16px;white-space:pre-wrap;overflow-wrap:anywhere;font-size:13px;line-height:1.45}
</style>";

/// Kısayol tablosu; yardım sayfası ve menü aynı tuşları gösterir
fn keys() -> [(&'static str, &'static str); 15] {
    [
    ("Ctrl+L", dil!("adres çubuğu", "address bar")),
    ("Ctrl+T, Ctrl+W", dil!("yeni sekme, sekmeyi kapat", "new tab, close tab")),
    ("Ctrl+Tab, Ctrl+1…9", dil!("sekmeler arasında geç", "switch between tabs")),
    ("Ctrl+Shift+T", dil!("kapatılan sekmeyi geri aç", "reopen closed tab")),
    ("Alt+←, Alt+→", dil!("geri, ileri", "back, forward")),
    ("F5, Ctrl+R", "yenile"),
    ("Esc", dil!("yüklemeyi durdur", "stop loading")),
    ("Ctrl+F, F3", dil!("sayfada bul, sonraki", "find in page, next")),
    ("Ctrl+D", dil!("yer imi ekle ya da çıkar", "add or remove bookmark")),
    ("Ctrl++, Ctrl+-, Ctrl+0", dil!("yakınlaştır, uzaklaştır, %100", "zoom in, zoom out, 100%")),
    ("Tab, Enter", dil!("bağlantı ve alanlar arasında gez, aç", "move between links and fields, open")),
    (dil!("Ctrl+tıklama, orta düğme", "Ctrl+click, middle button"), dil!("bağlantıyı yeni sekmede aç", "open link in new tab")),
    (dil!("Boşluk, PgDn, PgUp, Home, End", "Space, PgDn, PgUp, Home, End"), dil!("kaydır", "scroll")),
    ("Ctrl+S, Ctrl+U, Ctrl+I", dil!("sayfayı kaydet, kaynağı, bilgisi", "save page, its source, its information")),
    ("F12", dil!("betik konsolu", "script console")),
]
}

fn raw(name: &str, title: &str, body: &str) -> Raw {
    let html = format!("<!doctype html><title>{}</title>{CSS}<main>{body}</main>", escape(title));
    Raw { url: Url::parse(&format!("{SCHEME}:{name}")).unwrap(), content_type: "text/html; charset=utf-8".to_string(), body: html.into_bytes(), info: Vec::new() }
}

/// Bağlantı ve altında adresi
fn entry(url: &str, title: &str) -> String {
    format!("<div><a href=\"{0}\">{1}</a><span class=adres>{0}</span></div>", escape(url), escape(title))
}

pub fn start() -> Raw {
    let v = bookmarks();
    let marks: String = if v.is_empty() {
        dil!("<p class=soluk>Henüz yer imi yok. Bir sayfada adres çubuğundaki yıldıza basın.", "<p class=soluk>No bookmarks yet. Press the star in the address bar on any page.").to_string()
    } else {
        let cards: String = v.iter().map(|(u, t)| format!("<a class=kart href=\"{0}\"><b>{1}</b><small>{0}</small></a>", escape(u), escape(t))).collect();
        format!("<div class=izgara>{cards}</div>")
    };
    raw(
        "baslangic",
        dil!("Yeni sekme", "New tab"),
        &dil!(format!(
            "<h1>Tarayıcı</h1><form class=kutu action={SCHEME}:git><input name=q placeholder='Adres ya da aranacak sözcükler'><button>Git</button></form>\
             <h2>Yer imleri</h2>{marks}<h2>Bu bilgisayar</h2><div class=izgara>\
             <a class=kart href='file:///home'><b>Dosyalar</b><small>/home</small></a>\
             <a class=kart href='file:///usr/share/yardim'><b>Yardım sayfaları</b><small>/usr/share/yardim</small></a>\
             <a class=kart href='{SCHEME}:yardim'><b>Kısayollar</b><small>tarayıcı yardımı</small></a></div>" => "<h1>Browser</h1><form class=kutu action={SCHEME}:git><input name=q placeholder='Address or words to search for'><button>Go</button></form>\
             <h2>Bookmarks</h2>{marks}<h2>This computer</h2><div class=izgara>\
             <a class=kart href='file:///home'><b>Files</b><small>/home</small></a>\
             <a class=kart href='file:///usr/share/yardim/en'><b>Help pages</b><small>/usr/share/yardim/en</small></a>\
             <a class=kart href='{SCHEME}:yardim'><b>Shortcuts</b><small>browser help</small></a></div>"
        )),
    )
}

pub fn help() -> Raw {
    let rows: String = keys().iter().map(|(k, v)| format!("<tr><th>{k}<td>{v}")).collect();
    raw(
        "yardim",
        dil!("Tarayıcı yardımı", "Browser help"),
        &format!(
            "<h1>{}</h1><p>{}</p><h2>{}</h2><table>{rows}</table><h2>{}</h2><p>{}",
            dil!("Tarayıcı", "Browser"),
            dil!("Web sayfalarını kendi yazı tipleri, renkleri ve resimleriyle gösterir. http, https (TLS 1.3 ve 1.2), yerel dosya ve dizinleri açar.", "Shows web pages with their own fonts, colours and pictures. Opens http, https (TLS 1.3 and 1.2), local files and directories."),
            dil!("Kısayollar", "Shortcuts"),
            dil!("Bilinmesi gerekenler", "Good to know"),
            dil!("Sayfaların JavaScript'i Larp'ın kendi motoruyla çalışır. Çerçeve, video, canvas ve WebAssembly desteklenmez; bunlara dayanan siteler eksik görünür. Çerezler yalnızca bellekte tutulur, pencere kapanınca silinir; sitelerin yerel deposu <code>~/.gez/yerel</code> içindedir. Yer imleri <code>gez</code> ile ortaktır.", "The JavaScript of pages runs in Larp's own engine. Frames, video, canvas and WebAssembly are not supported, so sites that rely on them look incomplete. Cookies are kept only in memory and disappear when the window is closed; the local storage of sites is in <code>~/.gez/yerel</code>. Bookmarks are shared with <code>gez</code>."),
        ),
    )
}

pub fn bookmark_page() -> Raw {
    let v = bookmarks();
    let items: String = v.iter().enumerate().map(|(i, (u, t))| dil!(format!("<li>{}<a class=sil href='{SCHEME}:sil?{i}'>Sil</a>" => "<li>{}<a class=sil href='{SCHEME}:sil?{i}'>Delete</a>", entry(u, t)))).collect();
    let body = if v.is_empty() { dil!("<p class=soluk>Henüz yer imi yok.", "<p class=soluk>No bookmarks yet.").to_string() } else { format!("<ul class=liste>{items}</ul>") };
    raw("yerimleri", dil!("Yer imleri", "Bookmarks"), &dil!(format!("<h1>Yer imleri</h1>{body}" => "<h1>Bookmarks</h1>{body}")))
}

/// `items`: en eskiden yeniye (adres, başlık)
pub fn history(items: &[(String, String)]) -> Raw {
    let rows: String = items.iter().rev().map(|(u, t)| format!("<li>{}", entry(u, t))).collect();
    raw("gecmis", dil!("Geçmiş", "History"), &dil!(format!("<h1>Geçmiş</h1><p class=soluk>Yalnızca bu pencerede gezilenler; pencere kapanınca silinir.<ul class=liste>{rows}</ul>" => "<h1>History</h1><p class=soluk>Only pages visited in this window; cleared when the window closes.<ul class=liste>{rows}</ul>")))
}

pub fn downloads(items: &[(String, usize)]) -> Raw {
    let rows: String = items
        .iter()
        .rev()
        .map(|(p, n)| {
            let href = Url::from_user(p).map(|u| u.to_string()).unwrap_or_default();
            format!("<li><div><a href=\"{}\">{}</a><span class=adres>{}</span></div><span class=soluk>{}</span>", escape(&href), escape(larp::fs::file_name(p)), escape(p), gui::app::human(*n as u64))
        })
        .collect();
    let body = if items.is_empty() { dil!("<p class=soluk>Bu pencerede bir şey indirilmedi.", "<p class=soluk>Nothing has been downloaded in this window.").to_string() } else { format!("<ul class=liste>{rows}</ul>") };
    raw("indirilenler", dil!("İndirilenler", "Downloads"), &dil!(format!("<h1>İndirilenler</h1>{body}" => "<h1>Downloads</h1>{body}")))
}

pub fn info(d: &Doc) -> Raw {
    let mut rows = String::new();
    let mut add = |k: &str, v: &str| rows.push_str(&format!("<tr><th>{}<td>{}", escape(k), escape(v)));
    add(dil!("Adres", "Address"), &d.url.to_string());
    add(dil!("Tür", "Type"), &d.content_type);
    add(dil!("Boyut", "Size"), &gui::app::human(d.source.len() as u64));
    add(dil!("Bağlantı, resim, stil", "Links, images, styles"), &format!("{}, {}, {}", d.links.len(), d.pictures.len(), d.sheets.len()));
    d.info.iter().for_each(|(k, v)| add(k, v));
    raw("bilgi", &dil!(format!("Bilgi: {}" => "Information: {}", d.title)), &format!("<h1>{}</h1><table>{rows}</table>", escape(&d.title)))
}

pub fn source(d: &Doc) -> Raw {
    let text = larp::web::charset::decode(&d.source, larp::web::charset::from_content_type(&d.content_type), true);
    let mut r = raw("kaynak", "", "");
    r.body = format!("<!doctype html><title>{}</title>{CSS}<pre>\n{}</pre>", escape(&dil!(format!("Kaynak: {}" => "Source: {}", d.title))), escape(&text)).into_bytes();
    r
}

pub fn error(url: &Url, msg: &str) -> Raw {
    let hint = if msg.contains("sertifika") {
        dil!("<p class=soluk>Sunucunun kimliği doğrulanamadığı için bağlantı kurulmadı. Saat yanlışsa <code>ntp</code> ile düzeltin.", "<p class=soluk>The connection was not made because the server's identity could not be verified. If the clock is wrong, fix it with <code>ntp</code>.")
    } else if msg.contains(dil!("protokol sürümü", "protocol version")) || msg.contains(dil!("el sıkışma", "handshake")) {
        dil!("<p class=soluk>Tarayıcı TLS 1.3 ve 1.2'yi güvenli şifre takımlarıyla konuşur; sunucu yalnızca daha eskisini destekliyor olabilir.", "<p class=soluk>The browser speaks TLS 1.3 and 1.2 with secure cipher suites; the server may only support something older.")
    } else {
        ""
    };
    let mut r = raw("hata", dil!("Açılamadı", "Could not open"), &dil!(format!("<h1>Sayfa açılamadı</h1><p class=adres>{0}</p><p>{1}{hint}<p><a class=dugme href=\"{0}\">Yeniden dene</a>" => "<h1>The page could not be opened</h1><p class=adres>{0}</p><p>{1}{hint}<p><a class=dugme href=\"{0}\">Try again</a>", escape(&url.to_string()), escape(msg))));
    // Yenile düğmesi asıl adresi denesin
    r.url = url.clone();
    r
}

/// Betiklerin yazdıkları. `log` yoksa sayfada betik yoktur.
pub fn console(title: &str, log: Option<&[(char, String)]>) -> Raw {
    let rows: String = log
        .unwrap_or_default()
        .iter()
        .map(|(k, s)| {
            let color = match k {
                '!' => "#f7768e",
                '?' | 'w' => "#e0af68",
                '>' => "#7aa2f7",
                '<' => "#9ece6a",
                _ => "#c8ccd4",
            };
            let sign = if matches!(k, '>' | '<') { format!("{k} ") } else { String::new() };
            format!("<div style='color:{color}'>{}{}</div>", escape(&sign), escape(s))
        })
        .collect();
    let empty = match log {
        None => dil!("Bu sayfada betik çalışmıyor.", "No scripts are running on this page."),
        Some([]) => dil!("Betikler henüz bir şey yazmadı.", "The scripts have not written anything yet."),
        _ => "",
    };
    let form = if log.is_none() {
        String::new()
    } else {
        dil!(format!("<form class=kutu action={SCHEME}:konsol><input name=k autofocus placeholder='Denenecek ifade'><button>Çalıştır</button></form>" => "<form class=kutu action={SCHEME}:konsol><input name=k autofocus placeholder='Expression to try'><button>Run</button></form>"))
    };
    raw("konsol", dil!("Betik konsolu", "Script console"), &format!("<h1>{}</h1><p class=soluk>{} {empty}</p>{form}<pre style='padding:16px 0'>{rows}</pre>", dil!("Betik konsolu", "Script console"), escape(title)))
}
