//! `gez:` iç sayfaları ve yer imleri.

use larp::users::write_private;
use larp::web::url::Url;
use larp::{String, ToString, Vec, env, format, fs};

use crate::doc::{Doc, Raw, escape};

pub const HELP: &str = "<title>gez yardımı</title><h1>gez</h1>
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
<p><a href=gez:baslangic>Başlangıç sayfası</a>";

fn dir() -> Option<String> {
    env::var("HOME").map(|h| fs::join(&h, ".gez"))
}

/// (adres, başlık)
pub fn bookmarks() -> Vec<(String, String)> {
    let text = dir().and_then(|d| fs::read_to_string(&fs::join(&d, "yerimleri")).ok()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('\t')).map(|(u, t)| (u.to_string(), t.to_string())).collect()
}

pub fn save_bookmarks(v: &[(String, String)]) -> Result<(), String> {
    let d = dir().ok_or("HOME tanımlı değil")?;
    if !fs::is_dir(&d) {
        fs::create_dir(&d).map_err(|e| format!("{d}: {e}"))?;
    }
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let text: String = v.iter().map(|(u, t)| format!("{}\t{}\n", clean(u), clean(t))).collect();
    let p = fs::join(&d, "yerimleri");
    write_private(&p, text.as_bytes()).map_err(|e| format!("{p}: {e}"))
}

fn raw(name: &str, html: String) -> Raw {
    Raw { url: Url::parse(&format!("gez:{name}")).unwrap(), content_type: "text/html; charset=utf-8".to_string(), body: html.into_bytes(), info: Vec::new() }
}

fn bookmark_list(delete: bool) -> String {
    let v = bookmarks();
    if v.is_empty() {
        return "<p>Henüz yer imi yok; bir sayfada <b>a</b> tuşu ekler.".to_string();
    }
    let items: String = v
        .iter()
        .enumerate()
        .map(|(i, (u, t))| format!("<li><a href=\"{0}\">{1}</a>{2}", escape(u), escape(t), if delete { format!(" — <a href=\"gez:sil?{i}\">sil</a>") } else { String::new() }))
        .collect();
    format!("<ul>{items}</ul>")
}

pub fn start() -> Raw {
    raw(
        "baslangic",
        format!(
            "<title>gez</title><h1>gez</h1><form action=gez:git><p>Adres ya da aranacak sözcükler:<br><input name=q size=44 placeholder='lua.org'> <button>Git</button></form>\
             <h2>Yer imleri</h2>{}<h2>Bu bilgisayar</h2><ul><li><a href='file:///home'>Dosyalar</a><li><a href='file:///usr/share/yardim'>Yardım sayfaları</a></ul>\
             <p><b>g</b> adrese git · <b>h</b> yardım · <b>q</b> çık",
            bookmark_list(false)
        ),
    )
}

pub fn help() -> Raw {
    raw("yardim", HELP.to_string())
}

pub fn bookmark_page() -> Raw {
    raw("yerimleri", format!("<title>Yer imleri</title><h1>Yer imleri</h1>{}", bookmark_list(true)))
}

/// `items`: en eskiden yeniye (adres, başlık)
pub fn history<'a>(items: impl DoubleEndedIterator<Item = (&'a str, &'a str)>) -> Raw {
    let rows: String = items.rev().map(|(u, t)| format!("<li><a href=\"{0}\">{1}</a><br>{0}", escape(u), escape(t))).collect();
    raw("gecmis", format!("<title>Geçmiş</title><h1>Bu oturumda gezilenler</h1><ul>{rows}</ul>"))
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
            None => "<li>(geçersiz adres)".to_string(),
        })
        .collect();
    raw("baglar", format!("<title>Bağlantılar: {0}</title><h1>{0}</h1><ol>{rows}</ol>", escape(&d.title)))
}

pub fn info(d: &Doc) -> Raw {
    let mut rows = Vec::new();
    let mut add = |k: &str, v: String| rows.push(format!("<tr><td>{}<td>{}", escape(k), escape(&v)));
    add("Adres", d.url.to_string());
    add("Tür", d.content_type.clone());
    add("Boyut", format!("{} bayt", d.source.len()));
    add("Bağlantı sayısı", format!("{}", d.page.links.len()));
    d.info.iter().for_each(|(k, v)| add(k, v.clone()));
    raw("bilgi", format!("<title>Bilgi: {0}</title><h1>{0}</h1><table>{1}</table>", escape(&d.title), rows.concat()))
}

pub fn error(url: &Url, msg: &str) -> Raw {
    let mut hint = String::new();
    if msg.contains("sertifika") {
        hint.push_str("<p>Sunucunun kimliği doğrulanamadığı için bağlantı kurulmadı. Saat yanlışsa <code>ntp</code> ile düzeltin.");
    } else if msg.contains("protokol sürümü") || msg.contains("el sıkışma") {
        hint.push_str("<p>gez TLS 1.3 ve 1.2'yi güvenli şifre takımlarıyla konuşur; sunucu yalnızca daha eskisini destekliyor olabilir.");
    }
    let mut r = raw("hata", format!("<title>Açılamadı</title><h1>Sayfa açılamadı</h1><p><a href=\"{0}\">{0}</a><p>{1}{hint}<p><b>r</b> yeniden dene · <b>←</b> geri", escape(&url.to_string()), escape(msg)));
    r.url = url.clone();
    r
}
