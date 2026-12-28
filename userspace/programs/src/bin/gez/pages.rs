//! `gez:` iç sayfaları ve yer imleri.

use larp::dil;
use larp::web::url::Url;
use larp::webnet::{Raw, bookmarks, escape};
use larp::{String, ToString, Vec, format};

use crate::doc::Doc;

fn help_text() -> &'static str {
    dil!("<title>gez yardımı</title><h1>gez</h1>
<p>Larp'ın metin tabanlı web tarayıcısı. HTML sayfaları biçimli metin olarak gösterir; http, https (TLS 1.3 ve 1.2), yerel dosya ve dizinleri açar.
<h2>Gezinme</h2><table>
<tr><th>Tuş<th>İş
<tr><td>↓ ↑<td>sonraki / önceki bağlantı; ekranda yoksa kaydır
<tr><td>Tab, p<td>sonraki, önceki bağlantı ya da alan
<tr><td>Enter, →<td>bağlantıyı aç, alanı düzenle, düğmeye bas
<tr><td>←, Backspace<td>geri
<tr><td>o<td>ileri
<tr><td>Boşluk, PgDn / b, PgUp<td>sayfa aşağı / yukarı
<tr><td>j k<td>satır aşağı / yukarı
<tr><td>Home End<td>sayfanın başı / sonu
<tr><td>0–9<td>numarasıyla bağlantı aç
</table><h2>Sayfalar</h2><table>
<tr><th>Tuş<th>İş
<tr><td>g<td>adrese git ya da web'de ara
<tr><td>e<td>geçerli adresi düzenle
<tr><td>r<td>yenile
<tr><td>/ n N<td>sayfada ara, sonraki, önceki
<tr><td>a, y<td>yer imi ekle, yer imleri
<tr><td>t<td>geçmiş
<tr><td>l<td>sayfadaki bağlantılar
<tr><td>i<td>sayfa bilgisi (sertifika, başlıklar)
<tr><td>v<td>HTML kaynağı
<tr><td>s, S<td>seçili bağlantıyı, sayfayı kaydet
</table><h2>Görünüm</h2><table>
<tr><th>Tuş<th>İş
<tr><td>m<td>resimleri göster / gizle
<tr><td>#<td>bağlantı numaraları
<tr><td>w<td>tam genişlik / okuma genişliği
<tr><td>c<td>sayfanın kendi stilleri
<tr><td>h, ?<td>bu yardım
<tr><td>q<td>çık
</table>
<p>Sayfa yüklenirken Esc durdurur. JavaScript çalıştırılmaz. Çerezler yalnızca bellekte tutulur, gez kapanınca silinir.
<p><a href=gez:baslangic>Başlangıç sayfası</a>", "<title>gez help</title><h1>gez</h1>
<p>Larp's text-mode web browser. It shows HTML pages as formatted text and opens http, https (TLS 1.3 and 1.2), local files and directories.
<h2>Navigation</h2><table>
<tr><th>Key<th>Action
<tr><td>↓ ↑<td>next / previous link; scroll if none is on screen
<tr><td>Tab, p<td>next, previous link or field
<tr><td>Enter, →<td>open the link, edit the field, press the button
<tr><td>←, Backspace<td>back
<tr><td>o<td>forward
<tr><td>Space, PgDn / b, PgUp<td>page down / up
<tr><td>j k<td>line down / up
<tr><td>Home End<td>top / bottom of the page
<tr><td>0–9<td>open a link by its number
</table><h2>Pages</h2><table>
<tr><th>Key<th>Action
<tr><td>g<td>go to an address or search the web
<tr><td>e<td>edit the current address
<tr><td>r<td>reload
<tr><td>/ n N<td>find in page, next, previous
<tr><td>a, y<td>add bookmark, bookmarks
<tr><td>t<td>history
<tr><td>l<td>links on the page
<tr><td>i<td>page information (certificate, headers)
<tr><td>v<td>HTML source
<tr><td>s, S<td>save the selected link, the page
</table><h2>View</h2><table>
<tr><th>Key<th>Action
<tr><td>m<td>show / hide images
<tr><td>#<td>link numbers
<tr><td>w<td>full width / reading width
<tr><td>c<td>the page's own styles
<tr><td>h, ?<td>this help
<tr><td>q<td>quit
</table>
<p>Esc stops a page that is loading. JavaScript is not run. Cookies are kept only in memory and deleted when gez closes.
<p><a href=gez:baslangic>Start page</a>")
}

fn raw(name: &str, html: String) -> Raw {
    Raw { url: Url::parse(&format!("gez:{name}")).unwrap(), content_type: "text/html; charset=utf-8".to_string(), body: html.into_bytes(), info: Vec::new() }
}

fn bookmark_list(delete: bool) -> String {
    let v = bookmarks();
    if v.is_empty() {
        return dil!("<p>Henüz yer imi yok; bir sayfada <b>a</b> tuşu ekler.", "<p>No bookmarks yet; press <b>a</b> on a page to add one.").to_string();
    }
    let items: String = v
        .iter()
        .enumerate()
        .map(|(i, (u, t))| format!("<li><a href=\"{0}\">{1}</a>{2}", escape(u), escape(t), if delete { dil!(format!(" — <a href=\"gez:sil?{i}\">sil</a>" => " — <a href=\"gez:sil?{i}\">delete</a>")) } else { String::new() }))
        .collect();
    format!("<ul>{items}</ul>")
}

pub fn start() -> Raw {
    raw(
        "baslangic",
        dil!(format!(
            "<title>gez</title><h1>gez</h1><form action=gez:git><p>Adres ya da aranacak sözcükler:<br><input name=q size=44 placeholder='lua.org'> <button>Git</button></form>\
             <h2>Yer imleri</h2>{}<h2>Bu bilgisayar</h2><ul><li><a href='file:///home'>Dosyalar</a><li><a href='file:///usr/share/yardim'>Yardım sayfaları</a></ul>\
             <p><b>g</b> adrese git · <b>h</b> yardım · <b>q</b> çık" => "<title>gez</title><h1>gez</h1><form action=gez:git><p>Address or words to search for:<br><input name=q size=44 placeholder='lua.org'> <button>Go</button></form>\
             <h2>Bookmarks</h2>{}<h2>This computer</h2><ul><li><a href='file:///home'>Files</a><li><a href='file:///usr/share/yardim/en'>Help pages</a></ul>\
             <p><b>g</b> go to address · <b>h</b> help · <b>q</b> quit",
            bookmark_list(false)
        )),
    )
}

pub fn help() -> Raw {
    raw("yardim", help_text().to_string())
}

pub fn bookmark_page() -> Raw {
    raw("yerimleri", dil!(format!("<title>Yer imleri</title><h1>Yer imleri</h1>{}" => "<title>Bookmarks</title><h1>Bookmarks</h1>{}", bookmark_list(true))))
}

/// `items`: en eskiden yeniye (adres, başlık)
pub fn history<'a>(items: impl DoubleEndedIterator<Item = (&'a str, &'a str)>) -> Raw {
    let rows: String = items.rev().map(|(u, t)| format!("<li><a href=\"{0}\">{1}</a><br>{0}", escape(u), escape(t))).collect();
    raw("gecmis", dil!(format!("<title>Geçmiş</title><h1>Bu oturumda gezilenler</h1><ul>{rows}</ul>" => "<title>History</title><h1>Visited in this session</h1><ul>{rows}</ul>")))
}

pub fn links(d: &Doc) -> Raw {
    // Uzak sayfanın yerel dosya bağlantıları iç sayfanın yetkisini kazanmasın
    let remote = d.url.is_http();
    let rows: String = d
        .page
        .links
        .iter()
        .enumerate()
        .map(|(i, u)| match u {
            Some(u) => {
                let text: String = d.page.lines.iter().flat_map(|l| &l.spans).filter(|s| s.link == Some(i as u32)).map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
                let shown = escape(&u.to_string());
                let link = if remote && !u.is_http() { shown.clone() } else { format!("<a href=\"{shown}\">{shown}</a>") };
                format!("<li>{}<br>{link}", escape(&text))
            }
            None => dil!("<li>(geçersiz adres)", "<li>(invalid address)").to_string(),
        })
        .collect();
    raw("baglar", dil!(format!("<title>Bağlantılar: {0}</title><h1>{0}</h1><ol>{rows}</ol>" => "<title>Links: {0}</title><h1>{0}</h1><ol>{rows}</ol>", escape(&d.title))))
}

pub fn info(d: &Doc) -> Raw {
    let mut rows = Vec::new();
    let mut add = |k: &str, v: String| rows.push(format!("<tr><td>{}<td>{}", escape(k), escape(&v)));
    add(dil!("Adres", "Address"), d.url.to_string());
    add(dil!("Tür", "Type"), d.content_type.clone());
    add(dil!("Boyut", "Size"), dil!(format!("{} bayt" => "{} bytes", d.source.len())));
    add(dil!("Bağlantı sayısı", "Number of links"), format!("{}", d.page.links.len()));
    d.info.iter().for_each(|(k, v)| add(k, v.clone()));
    raw("bilgi", dil!(format!("<title>Bilgi: {0}</title><h1>{0}</h1><table>{1}</table>" => "<title>Information: {0}</title><h1>{0}</h1><table>{1}</table>", escape(&d.title), rows.concat())))
}

pub fn error(url: &Url, msg: &str) -> Raw {
    let mut hint = String::new();
    if msg.contains("sertifika") {
        hint.push_str(dil!("<p>Sunucunun kimliği doğrulanamadığı için bağlantı kurulmadı. Saat yanlışsa <code>ntp</code> ile düzeltin.", "<p>The connection was not made because the server's identity could not be verified. If the clock is wrong, fix it with <code>ntp</code>."));
    } else if msg.contains(dil!("protokol sürümü", "protocol version")) || msg.contains(dil!("el sıkışma", "handshake")) {
        hint.push_str(dil!("<p>gez TLS 1.3 ve 1.2'yi güvenli şifre takımlarıyla konuşur; sunucu yalnızca daha eskisini destekliyor olabilir.", "<p>gez speaks TLS 1.3 and 1.2 with secure cipher suites; the server may only support something older."));
    }
    let mut r = raw("hata", dil!(format!("<title>Açılamadı</title><h1>Sayfa açılamadı</h1><p><a href=\"{0}\">{0}</a><p>{1}{hint}<p><b>r</b> yeniden dene · <b>←</b> geri" => "<title>Could not open</title><h1>The page could not be opened</h1><p><a href=\"{0}\">{0}</a><p>{1}{hint}<p><b>r</b> try again · <b>←</b> back", escape(&url.to_string()), escape(msg))));
    r.url = url.clone();
    r
}
