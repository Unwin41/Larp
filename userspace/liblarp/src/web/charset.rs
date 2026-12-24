//! Sayfanın karakter kümesini bulma ve UTF-8'e çevirme.

use alloc::string::String;

/// Tek baytlı kümelerin 0x80–0xFF aralığı (her biri 128 karakter)
/// Batı Avrupa
const W1252: &str = "€\u{fffd}‚ƒ„…†‡ˆ‰Š‹Œ\u{fffd}Ž\u{fffd}\u{fffd}‘’“”•–—˜™š›œ\u{fffd}žŸ\u{a0}¡¢£¤¥¦§¨©ª«¬\u{ad}®¯°±²³´µ¶·¸¹º»¼½¾¿ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏÐÑÒÓÔÕÖ×ØÙÚÛÜÝÞßàáâãäåæçèéêëìíîïðñòóôõö÷øùúûüýþÿ";
/// Türkçe
const W1254: &str = "€\u{fffd}‚ƒ„…†‡ˆ‰Š‹Œ\u{fffd}\u{fffd}\u{fffd}\u{fffd}‘’“”•–—˜™š›œ\u{fffd}\u{fffd}Ÿ\u{a0}¡¢£¤¥¦§¨©ª«¬\u{ad}®¯°±²³´µ¶·¸¹º»¼½¾¿ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏĞÑÒÓÔÕÖ×ØÙÚÛÜİŞßàáâãäåæçèéêëìíîïğñòóôõö÷øùúûüışÿ";
/// Orta Avrupa
const W1250: &str = "€\u{fffd}‚\u{fffd}„…†‡\u{fffd}‰Š‹ŚŤŽŹ\u{fffd}‘’“”•–—\u{fffd}™š›śťžź\u{a0}ˇ˘Ł¤Ą¦§¨©Ş«¬\u{ad}®Ż°±˛ł´µ¶·¸ąş»Ľ˝ľżŔÁÂĂÄĹĆÇČÉĘËĚÍÎĎĐŃŇÓÔŐÖ×ŘŮÚŰÜÝŢßŕáâăäĺćçčéęëěíîďđńňóôőö÷řůúűüýţ˙";
/// Orta Avrupa (ISO)
const L2: &str = "\u{80}\u{81}\u{82}\u{83}\u{84}\u{85}\u{86}\u{87}\u{88}\u{89}\u{8a}\u{8b}\u{8c}\u{8d}\u{8e}\u{8f}\u{90}\u{91}\u{92}\u{93}\u{94}\u{95}\u{96}\u{97}\u{98}\u{99}\u{9a}\u{9b}\u{9c}\u{9d}\u{9e}\u{9f}\u{a0}Ą˘Ł¤ĽŚ§¨ŠŞŤŹ\u{ad}ŽŻ°ą˛ł´ľśˇ¸šşťź˝žżŔÁÂĂÄĹĆÇČÉĘËĚÍÎĎĐŃŇÓÔŐÖ×ŘŮÚŰÜÝŢßŕáâăäĺćçčéęëěíîďđńňóôőö÷řůúűüýţ˙";
/// Batı Avrupa (€)
const L15: &str = "\u{80}\u{81}\u{82}\u{83}\u{84}\u{85}\u{86}\u{87}\u{88}\u{89}\u{8a}\u{8b}\u{8c}\u{8d}\u{8e}\u{8f}\u{90}\u{91}\u{92}\u{93}\u{94}\u{95}\u{96}\u{97}\u{98}\u{99}\u{9a}\u{9b}\u{9c}\u{9d}\u{9e}\u{9f}\u{a0}¡¢£€¥Š§š©ª«¬\u{ad}®¯°±²³Žµ¶·ž¹º»ŒœŸ¿ÀÁÂÃÄÅÆÇÈÉÊËÌÍÎÏÐÑÒÓÔÕÖ×ØÙÚÛÜÝÞßàáâãäåæçèéêëìíîïðñòóôõö÷øùúûüýþÿ";
/// Kiril
const W1251: &str = "ЂЃ‚ѓ„…†‡€‰Љ‹ЊЌЋЏђ‘’“”•–—\u{fffd}™љ›њќћџ\u{a0}ЎўЈ¤Ґ¦§Ё©Є«¬\u{ad}®Ї°±Ііґµ¶·ё№є»јЅѕїАБВГДЕЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯабвгдежзийклмнопрстуфхцчшщъыьэюя";
/// Kiril (KOI8-R)
const KOI8R: &str = "─│┌┐└┘├┤┬┴┼▀▄█▌▐░▒▓⌠■∙√≈≤≥\u{a0}⌡°²·÷═║╒ё╓╔╕╖╗╘╙╚╛╜╝╞╟╠╡Ё╢╣╤╥╦╧╨╩╪╫╬©юабцдефгхийклмнопярстужвьызшэщчъЮАБЦДЕФГХИЙКЛМНОПЯРСТУЖВЬЫЗШЭЩЧЪ";
/// Yunanca
const W1253: &str = "€\u{fffd}‚ƒ„…†‡\u{fffd}‰\u{fffd}‹\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{fffd}‘’“”•–—\u{fffd}™\u{fffd}›\u{fffd}\u{fffd}\u{fffd}\u{fffd}\u{a0}΅Ά£¤¥¦§¨©\u{fffd}«¬\u{ad}®―°±²³΄µ¶·ΈΉΊ»Ό½ΎΏΐΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡ\u{fffd}ΣΤΥΦΧΨΩΪΫάέήίΰαβγδεζηθικλμνξοπρςστυφχψωϊϋόύώ\u{fffd}";

/// Tanınan bir küme
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    Utf8,
    Utf16Le,
    Utf16Be,
    Single(&'static str),
}

/// Etiketten küme (`charset=...` değeri). ISO-8859-1/9 etiketleri, tarayıcılarda
/// olduğu gibi Windows karşılıklarıyla çözülür.
pub fn by_label(label: &str) -> Option<Charset> {
    let l = label.trim_matches(|c: char| c.is_ascii_whitespace() || c == '"' || c == '\'').to_ascii_lowercase();
    Some(match l.as_str() {
        "utf-8" | "utf8" | "unicode-1-1-utf-8" => Charset::Utf8,
        "utf-16" | "utf-16le" => Charset::Utf16Le,
        "utf-16be" => Charset::Utf16Be,
        "iso-8859-1" | "iso8859-1" | "latin1" | "l1" | "us-ascii" | "ascii" | "windows-1252" | "cp1252" => Charset::Single(W1252),
        "iso-8859-9" | "iso8859-9" | "latin5" | "l5" | "windows-1254" | "cp1254" | "x-cp1254" => Charset::Single(W1254),
        "iso-8859-2" | "iso8859-2" | "latin2" | "l2" => Charset::Single(L2),
        "iso-8859-15" | "iso8859-15" | "latin9" => Charset::Single(L15),
        "windows-1250" | "cp1250" => Charset::Single(W1250),
        "windows-1251" | "cp1251" => Charset::Single(W1251),
        "windows-1253" | "cp1253" | "iso-8859-7" | "greek" => Charset::Single(W1253),
        "koi8-r" | "koi8" => Charset::Single(KOI8R),
        _ => return None,
    })
}

/// `text/html; charset=...` içindeki küme etiketi
pub fn from_content_type(ct: &str) -> Option<&str> {
    let i = ct.to_ascii_lowercase().find("charset")?;
    let r = ct[i + 7..].trim_start().strip_prefix('=')?.trim_start();
    Some(match r.strip_prefix(['"', '\'']) {
        Some(q) => q.split(['"', '\'']).next().unwrap_or(q),
        None => r.split([';', ' ', ',', '"', '\'', '>', '/']).next().unwrap_or(r),
    })
}

/// Belgenin başındaki `<meta charset>` bildirimi
fn from_meta(data: &[u8]) -> Option<Charset> {
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]).to_ascii_lowercase();
    let mut rest = head.as_str();
    while let Some(i) = rest.find("<meta") {
        rest = &rest[i + 5..];
        let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
        if let Some(cs) = from_content_type(tag).and_then(by_label) {
            // UTF-16 olsaydı bu bildirimi okuyamazdık
            return Some(if matches!(cs, Charset::Utf16Le | Charset::Utf16Be) { Charset::Utf8 } else { cs });
        }
    }
    None
}

/// Bildirim yoksa: geçerli UTF-8 ise UTF-8, değilse Türkçe Windows kümesi
fn guess(data: &[u8]) -> Charset {
    match core::str::from_utf8(data) {
        Ok(_) => Charset::Utf8,
        // Sonda yarım kalan karakter (kesilmiş belge) UTF-8 sayılır
        Err(e) if e.error_len().is_none() => Charset::Utf8,
        Err(_) => Charset::Single(W1254),
    }
}

/// Baytları metne çevirir. Öncelik: BOM, HTTP başlığı, `<meta>`, tahmin.
pub fn decode(data: &[u8], header_label: Option<&str>, html: bool) -> String {
    let (cs, data) = if let Some(d) = data.strip_prefix(b"\xef\xbb\xbf") {
        (Charset::Utf8, d)
    } else if let Some(d) = data.strip_prefix(b"\xff\xfe") {
        (Charset::Utf16Le, d)
    } else if let Some(d) = data.strip_prefix(b"\xfe\xff") {
        (Charset::Utf16Be, d)
    } else {
        let cs = header_label.and_then(by_label).or_else(|| if html { from_meta(data) } else { None });
        (cs.unwrap_or_else(|| guess(data)), data)
    };
    match cs {
        Charset::Utf8 => String::from_utf8_lossy(data).into_owned(),
        Charset::Utf16Le | Charset::Utf16Be => {
            let units = data.chunks_exact(2).map(|p| if cs == Charset::Utf16Le { u16::from_le_bytes([p[0], p[1]]) } else { u16::from_be_bytes([p[0], p[1]]) });
            char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect()
        }
        Charset::Single(table) => {
            let hi: alloc::vec::Vec<char> = table.chars().collect();
            data.iter().map(|&b| if b < 0x80 { b as char } else { hi[b as usize - 0x80] }).collect()
        }
    }
}
