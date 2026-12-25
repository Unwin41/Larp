//! `tarayici:` iç sayfaları: başlangıç, yer imleri, geçmiş, indirilenler,
//! sayfa bilgisi, kaynak, hata ve yardım.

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
const KEYS: &[(&str, &str)] = &[
    ("Ctrl+L", "adres çubuğu"),
    ("Ctrl+T, Ctrl+W", "yeni sekme, sekmeyi kapat"),
    ("Ctrl+Tab, Ctrl+1…9", "sekmeler arasında geç"),
    ("Ctrl+Shift+T", "kapatılan sekmeyi geri aç"),
    ("Alt+←, Alt+→", "geri, ileri"),
    ("F5, Ctrl+R", "yenile"),
    ("Esc", "yüklemeyi durdur"),
    ("Ctrl+F, F3", "sayfada bul, sonraki"),
    ("Ctrl+D", "yer imi ekle ya da çıkar"),
    ("Ctrl++, Ctrl+-, Ctrl+0", "yakınlaştır, uzaklaştır, %100"),
    ("Tab, Enter", "bağlantı ve alanlar arasında gez, aç"),
    ("Ctrl+tıklama, orta düğme", "bağlantıyı yeni sekmede aç"),
    ("Boşluk, PgDn, PgUp, Home, End", "kaydır"),
    ("Ctrl+S, Ctrl+U, Ctrl+I", "sayfayı kaydet, kaynağı, bilgisi"),
];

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
        "<p class=soluk>Henüz yer imi yok. Bir sayfada adres çubuğundaki yıldıza basın.".to_string()
    } else {
        let cards: String = v.iter().map(|(u, t)| format!("<a class=kart href=\"{0}\"><b>{1}</b><small>{0}</small></a>", escape(u), escape(t))).collect();
        format!("<div class=izgara>{cards}</div>")
    };
    raw(
        "baslangic",
        "Yeni sekme",
        &format!(
            "<h1>Tarayıcı</h1><form class=kutu action={SCHEME}:git><input name=q placeholder='Adres ya da aranacak sözcükler'><button>Git</button></form>\
             <h2>Yer imleri</h2>{marks}<h2>Bu bilgisayar</h2><div class=izgara>\
             <a class=kart href='file:///home'><b>Dosyalar</b><small>/home</small></a>\
             <a class=kart href='file:///usr/share/yardim'><b>Yardım sayfaları</b><small>/usr/share/yardim</small></a>\
             <a class=kart href='{SCHEME}:yardim'><b>Kısayollar</b><small>tarayıcı yardımı</small></a></div>"
        ),
    )
}

pub fn help() -> Raw {
    let rows: String = KEYS.iter().map(|(k, v)| format!("<tr><th>{k}<td>{v}")).collect();
    raw(
        "yardim",
        "Tarayıcı yardımı",
        &format!(
            "<h1>Tarayıcı</h1><p>Web sayfalarını kendi yazı tipleri, renkleri ve resimleriyle gösterir. http, https (TLS 1.3 ve 1.2), yerel dosya ve dizinleri açar.</p>\
             <h2>Kısayollar</h2><table>{rows}</table><h2>Bilinmesi gerekenler</h2>\
             <p>JavaScript çalıştırılmaz; içeriğini betikle kuran siteler eksik ya da boş görünür. Çerezler yalnızca bellekte tutulur, pencere kapanınca silinir. Yer imleri <code>gez</code> ile ortaktır."
        ),
    )
}

pub fn bookmark_page() -> Raw {
    let v = bookmarks();
    let items: String = v.iter().enumerate().map(|(i, (u, t))| format!("<li>{}<a class=sil href='{SCHEME}:sil?{i}'>Sil</a>", entry(u, t))).collect();
    let body = if v.is_empty() { "<p class=soluk>Henüz yer imi yok.".to_string() } else { format!("<ul class=liste>{items}</ul>") };
    raw("yerimleri", "Yer imleri", &format!("<h1>Yer imleri</h1>{body}"))
}

/// `items`: en eskiden yeniye (adres, başlık)
pub fn history(items: &[(String, String)]) -> Raw {
    let rows: String = items.iter().rev().map(|(u, t)| format!("<li>{}", entry(u, t))).collect();
    raw("gecmis", "Geçmiş", &format!("<h1>Geçmiş</h1><p class=soluk>Yalnızca bu pencerede gezilenler; pencere kapanınca silinir.<ul class=liste>{rows}</ul>"))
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
    let body = if items.is_empty() { "<p class=soluk>Bu pencerede bir şey indirilmedi.".to_string() } else { format!("<ul class=liste>{rows}</ul>") };
    raw("indirilenler", "İndirilenler", &format!("<h1>İndirilenler</h1>{body}"))
}

pub fn info(d: &Doc) -> Raw {
    let mut rows = String::new();
    let mut add = |k: &str, v: &str| rows.push_str(&format!("<tr><th>{}<td>{}", escape(k), escape(v)));
    add("Adres", &d.url.to_string());
    add("Tür", &d.content_type);
    add("Boyut", &gui::app::human(d.source.len() as u64));
    add("Bağlantı, resim, stil", &format!("{}, {}, {}", d.links.len(), d.pictures.len(), d.sheets.len()));
    d.info.iter().for_each(|(k, v)| add(k, v));
    raw("bilgi", &format!("Bilgi: {}", d.title), &format!("<h1>{}</h1><table>{rows}</table>", escape(&d.title)))
}

pub fn source(d: &Doc) -> Raw {
    let text = larp::web::charset::decode(&d.source, larp::web::charset::from_content_type(&d.content_type), true);
    let mut r = raw("kaynak", "", "");
    r.body = format!("<!doctype html><title>{}</title>{CSS}<pre>\n{}</pre>", escape(&format!("Kaynak: {}", d.title)), escape(&text)).into_bytes();
    r
}

pub fn error(url: &Url, msg: &str) -> Raw {
    let hint = if msg.contains("sertifika") {
        "<p class=soluk>Sunucunun kimliği doğrulanamadığı için bağlantı kurulmadı. Saat yanlışsa <code>ntp</code> ile düzeltin."
    } else if msg.contains("protokol sürümü") || msg.contains("el sıkışma") {
        "<p class=soluk>Tarayıcı TLS 1.3 ve 1.2'yi güvenli şifre takımlarıyla konuşur; sunucu yalnızca daha eskisini destekliyor olabilir."
    } else {
        ""
    };
    let mut r = raw("hata", "Açılamadı", &format!("<h1>Sayfa açılamadı</h1><p class=adres>{0}</p><p>{1}{hint}<p><a class=dugme href=\"{0}\">Yeniden dene</a>", escape(&url.to_string()), escape(msg)));
    // Yenile düğmesi asıl adresi denesin
    r.url = url.clone();
    r
}
