//! Form alanları: belgeden çıkarma, değerler ve gönderim.

use crate::dil;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::html::{Document, NodeId};
use super::url::{Url, form_encode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    /// text, search, email, url, tel, number, date…
    Text,
    Password,
    TextArea,
    Checkbox,
    Radio,
    Select { multiple: bool },
    Submit,
    Reset,
    /// Yalnızca betikle çalışan düğme
    Button,
    Hidden,
    File,
}

#[derive(Debug, Clone)]
pub struct Choice {
    pub label: String,
    pub value: String,
    pub selected: bool,
    pub disabled: bool,
    pub node: NodeId,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub node: NodeId,
    /// Bağlı olduğu form düğümü
    pub form: Option<NodeId>,
    pub kind: FieldKind,
    pub name: String,
    pub value: String,
    pub checked: bool,
    pub choices: Vec<Choice>,
    pub placeholder: String,
    pub size: usize,
    /// Yazılmışsa `size` (metin kutusunun karakter genişliği)
    pub cols: Option<usize>,
    /// textarea satır sayısı
    pub rows: usize,
    pub max_length: Option<usize>,
    pub disabled: bool,
    pub readonly: bool,
    /// Sıfırlamada dönülecek ilk durum
    initial: (String, bool, Vec<bool>),
}

impl Field {
    /// Düğmenin üzerindeki yazı ya da alanın görünen değeri
    pub fn display(&self) -> String {
        match self.kind {
            FieldKind::Select { .. } => {
                let s: Vec<&str> = self.choices.iter().filter(|c| c.selected).map(|c| c.label.as_str()).collect();
                s.join(", ")
            }
            FieldKind::Password => "*".repeat(self.value.chars().count()),
            _ => self.value.clone(),
        }
    }

    pub fn is_editable_text(&self) -> bool {
        matches!(self.kind, FieldKind::Text | FieldKind::Password | FieldKind::TextArea)
    }

    /// Yazılan değeri HTML kurallarına göre süzer.
    pub fn set_text(&mut self, v: &str) {
        let keep = |c: &char| self.kind == FieldKind::TextArea && matches!(c, '\n' | '\t') || !c.is_control();
        self.value = v.chars().filter(keep).take(self.max_length.unwrap_or(usize::MAX)).collect();
    }
}

fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Belgedeki bütün alanlar, belge sırasında
pub fn collect(doc: &Document) -> Vec<Field> {
    let mut out = Vec::new();
    walk(doc, 0, None, false, &mut out);
    // form="kimlik" özniteliği ata formdan üstündür
    for f in out.iter_mut() {
        if let Some(id) = doc.attr(f.node, "form") {
            f.form = (0..doc.nodes.len()).find(|&n| doc.tag(n) == "form" && doc.attr(n, "id") == Some(id));
        }
    }
    out
}

fn walk(doc: &Document, n: NodeId, form: Option<NodeId>, disabled: bool, out: &mut Vec<Field>) {
    for &c in doc.children(n) {
        let tag = doc.tag(c);
        let form = if tag == "form" { Some(c) } else { form };
        let disabled = disabled || tag == "fieldset" && doc.attr(c, "disabled").is_some();
        if tag == "template" || tag == "datalist" {
            continue;
        }
        if let Some(f) = field(doc, c, form, disabled) {
            out.push(f);
        }
        walk(doc, c, form, disabled, out);
    }
}

fn field(doc: &Document, n: NodeId, form: Option<NodeId>, disabled: bool) -> Option<Field> {
    let attr = |k: &str| doc.attr(n, k);
    let mut value = attr("value").unwrap_or("").to_string();
    let mut choices = Vec::new();
    let ty = attr("type").unwrap_or("").to_ascii_lowercase();
    let kind = match doc.tag(n) {
        "input" => match ty.as_str() {
            "hidden" => FieldKind::Hidden,
            "password" => FieldKind::Password,
            "checkbox" => FieldKind::Checkbox,
            "radio" => FieldKind::Radio,
            "submit" => FieldKind::Submit,
            "image" => FieldKind::Submit,
            "reset" => FieldKind::Reset,
            "button" => FieldKind::Button,
            "file" => FieldKind::File,
            _ => FieldKind::Text,
        },
        "button" => match ty.as_str() {
            "reset" => FieldKind::Reset,
            "button" => FieldKind::Button,
            _ => FieldKind::Submit,
        },
        "textarea" => {
            value = doc.text(n).replace("\r\n", "\n");
            FieldKind::TextArea
        }
        "select" => {
            options(doc, n, false, &mut choices);
            let multiple = attr("multiple").is_some();
            if !multiple {
                settle_choice(&mut choices);
            }
            FieldKind::Select { multiple }
        }
        _ => return None,
    };
    let first_choice: Vec<bool> = choices.iter().map(|c| c.selected).collect();
    if let FieldKind::Select { multiple } = kind {
        for c in choices.iter_mut() {
            c.selected = doc.checks.get(&c.node).copied().unwrap_or(c.selected);
        }
        if !multiple {
            settle_choice(&mut choices);
        }
    }
    let checked = attr("checked").is_some();
    if matches!(kind, FieldKind::Checkbox | FieldKind::Radio) && attr("value").is_none() {
        value = "on".to_string();
    }
    let first = |s: Option<&str>, d: &str| s.map(squeeze).filter(|s| !s.is_empty()).unwrap_or_else(|| d.to_string());
    let placeholder = match kind {
        // Düğmelerde görünen yazı burada durur (gönderilen değer farklı olabilir)
        FieldKind::Submit | FieldKind::Reset | FieldKind::Button => {
            let inner = if doc.tag(n) == "button" { doc.text(n) } else { String::new() };
            let d = match kind {
                FieldKind::Submit => dil!("Gönder", "Send"),
                FieldKind::Reset => dil!("Sıfırla", "Reset"),
                _ => dil!("Düğme", "Button"),
            };
            let own = if doc.tag(n) == "input" && ty != "image" { attr("value") } else { None };
            first(Some(inner.as_str()).filter(|s| !s.trim().is_empty()).or(own).or(attr("alt")).or(attr("aria-label")).or(attr("title")), d)
        }
        _ => first(attr("placeholder"), ""),
    };
    Some(Field {
        node: n,
        form,
        kind,
        name: attr("name").unwrap_or("").to_string(),
        initial: (value.clone(), checked, first_choice),
        value: doc.values.get(&n).cloned().unwrap_or(value),
        checked: doc.checks.get(&n).copied().unwrap_or(checked),
        choices,
        placeholder,
        size: attr(if doc.tag(n) == "textarea" { "cols" } else { "size" }).and_then(|s| s.parse().ok()).unwrap_or(24usize).clamp(3, 50),
        cols: attr("size").and_then(|s| s.trim().parse().ok()).filter(|n| (1..=500).contains(n)),
        rows: attr("rows").and_then(|s| s.trim().parse().ok()).unwrap_or(2usize).clamp(1, 100),
        max_length: attr("maxlength").and_then(|s| s.parse().ok()),
        disabled: disabled || attr("disabled").is_some(),
        readonly: attr("readonly").is_some(),
    })
}

/// Birden çok seçili varsa sonuncusu; hiç yoksa ilk kullanılabilir seçenek
fn settle_choice(choices: &mut [Choice]) {
    let pick = choices.iter().rposition(|c| c.selected).or_else(|| choices.iter().position(|c| !c.disabled));
    for (i, c) in choices.iter_mut().enumerate() {
        c.selected = Some(i) == pick;
    }
}

/// Alanların o anki durumunu belgeye yazar: betikler ve yeniden toplama
/// ([`collect`]) oradan okur.
pub fn store(doc: &mut Document, fields: &[Field]) {
    for f in fields {
        match f.kind {
            FieldKind::Checkbox | FieldKind::Radio => {
                if doc.is_checked(f.node) != f.checked {
                    doc.checks.insert(f.node, f.checked);
                }
            }
            FieldKind::Select { .. } => {
                for c in &f.choices {
                    if doc.is_checked(c.node) != c.selected {
                        doc.checks.insert(c.node, c.selected);
                    }
                }
            }
            FieldKind::Text | FieldKind::Password | FieldKind::TextArea => {
                let old = doc.values.get(&f.node).unwrap_or(&f.initial.0);
                if *old != f.value {
                    doc.values.insert(f.node, f.value.clone());
                }
            }
            _ => {}
        }
    }
}

fn options(doc: &Document, n: NodeId, disabled: bool, out: &mut Vec<Choice>) {
    for &c in doc.children(n) {
        let disabled = disabled || doc.attr(c, "disabled").is_some();
        if doc.tag(c) == "option" {
            let text = squeeze(&doc.text(c));
            out.push(Choice {
                value: doc.attr(c, "value").map(String::from).unwrap_or_else(|| text.clone()),
                label: doc.attr(c, "label").map(squeeze).unwrap_or(text),
                selected: doc.attr(c, "selected").is_some(),
                disabled,
                node: c,
            });
        } else {
            options(doc, c, disabled, out);
        }
    }
}

/// Radyo düğmesini seçer, aynı gruptakileri bırakır.
pub fn select_radio(fields: &mut [Field], i: usize) {
    let (form, name) = (fields[i].form, fields[i].name.clone());
    for (k, f) in fields.iter_mut().enumerate() {
        if f.kind == FieldKind::Radio && f.form == form && (k == i || !name.is_empty() && f.name == name) {
            f.checked = k == i;
        }
    }
}

/// Formu ilk durumuna döndürür.
pub fn reset(fields: &mut [Field], form: Option<NodeId>) {
    for f in fields.iter_mut().filter(|f| f.form == form && !matches!(f.kind, FieldKind::Hidden | FieldKind::Submit)) {
        f.value = f.initial.0.clone();
        f.checked = f.initial.1;
        for (c, s) in f.choices.iter_mut().zip(&f.initial.2) {
            c.selected = *s;
        }
    }
}

/// Gönderilecek istek
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    pub url: Url,
    /// POST gövdesi ve içerik türü; None: GET
    pub body: Option<(String, Vec<u8>)>,
}

/// Gönderilecek (ad, değer) çiftleri. `button`: basılan düğmenin sırası.
fn pairs(doc: &Document, fields: &[Field], form: NodeId, button: Option<usize>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        if f.form != Some(form) || f.disabled {
            continue;
        }
        if f.kind == FieldKind::Submit && button == Some(i) && doc.attr(f.node, "type").is_some_and(|t| t.eq_ignore_ascii_case("image")) {
            // Resimli düğme tıklanan noktayı gönderir
            let p = if f.name.is_empty() { String::new() } else { alloc::format!("{}.", f.name) };
            out.push((alloc::format!("{p}x"), "0".to_string()));
            out.push((alloc::format!("{p}y"), "0".to_string()));
            continue;
        }
        if f.name.is_empty() {
            continue;
        }
        match f.kind {
            FieldKind::Checkbox | FieldKind::Radio if !f.checked => {}
            FieldKind::Submit if button != Some(i) => {}
            FieldKind::Reset | FieldKind::Button => {}
            FieldKind::Select { .. } => out.extend(f.choices.iter().filter(|c| c.selected && !c.disabled).map(|c| (f.name.clone(), c.value.clone()))),
            FieldKind::File => out.push((f.name.clone(), String::new())),
            _ => out.push((f.name.clone(), f.value.replace('\n', "\r\n"))),
        }
    }
    out
}

/// Formu gönderir. `base`: göreli `action` için; `button`: basılan düğme (Enter'da
/// formun ilk gönder düğmesi seçilir).
pub fn submit(doc: &Document, fields: &[Field], form: NodeId, button: Option<usize>, base: &Url, page: &Url) -> Option<Submission> {
    let button = button.or_else(|| fields.iter().position(|f| f.form == Some(form) && f.kind == FieldKind::Submit && !f.disabled));
    let attr = |k: &str| {
        let over = button.and_then(|b| doc.attr(fields[b].node, &alloc::format!("form{k}")));
        over.or_else(|| doc.attr(form, k)).unwrap_or("")
    };
    let action = attr("action");
    // Boş action: sayfanın kendisi
    let mut url = if action.trim().is_empty() { page.without_fragment() } else { base.join(action)? };
    let data = pairs(doc, fields, form, button);
    let encoded = || data.iter().map(|(k, v)| alloc::format!("{}={}", form_encode(k), form_encode(v))).collect::<Vec<_>>().join("&");
    if !attr("method").eq_ignore_ascii_case("post") {
        url.query = Some(encoded());
        return Some(Submission { url, body: None });
    }
    let body = if attr("enctype").eq_ignore_ascii_case("multipart/form-data") {
        // Sınır, verinin hiçbir yerinde geçmemeli
        let mut n = 0u64;
        let boundary = loop {
            let b = alloc::format!("----gez-sinir-{n:016x}");
            if !data.iter().any(|(k, v)| k.contains(&b) || v.contains(&b)) {
                break b;
            }
            n += 1;
        };
        let mut out = String::new();
        let esc = |s: &str| s.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A");
        for (k, v) in &data {
            let file = fields.iter().any(|f| f.kind == FieldKind::File && f.name == *k && f.form == Some(form));
            let extra = if file { "; filename=\"\"\r\nContent-Type: application/octet-stream" } else { "" };
            out.push_str(&alloc::format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"{extra}\r\n\r\n{v}\r\n", esc(k)));
        }
        out.push_str(&alloc::format!("--{boundary}--\r\n"));
        (alloc::format!("multipart/form-data; boundary={boundary}"), out.into_bytes())
    } else {
        ("application/x-www-form-urlencoded".to_string(), encoded().into_bytes())
    };
    Some(Submission { url, body: Some(body) })
}
