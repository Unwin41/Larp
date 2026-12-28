//! /bin/yardim — Türkçe kılavuz sayfaları.
//!
//!   yardim              bütün sayfaları kısa açıklamalarıyla listeler
//!   yardim ls           `ls` sayfasını gösterir (uzunsa sayfalayıcıyla)
//!   yardim -k arşiv     ad ya da açıklamasında "arşiv" geçen sayfalar
//!   yardim -a desen     bütün sayfaların içinde arar
//!
//! Sayfalar `/usr/share/yardim/<komut>` dosyalarıdır: başı boşluksuz satırlar
//! bölüm başlığıdır (AD, KULLANIM, AÇIKLAMA, SEÇENEKLER, ÖRNEKLER, BAKINIZ),
//! `ters tırnak` içindeki metin vurgulanır. Sayfası olmayan komut için
//! `komut --help` çıktısı gösterilir.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::process::Command;
use larp::{cli, env, fs, io, tty};

larp::main!(main);

const DIR: &str = "/usr/share/yardim";

/// Sayfaların dizini: İngilizceleri `en` altındadır.
fn dir() -> &'static str {
    dil!(DIR, "/usr/share/yardim/en")
}

/// Sayfanın AD bölümündeki tek satırlık açıklama: "ls - dizin içeriğini listeler"
fn summary(text: &str) -> String {
    let mut lines = text.lines();
    while let Some(l) = lines.next() {
        if matches!(l.trim(), "AD" | "NAME") {
            for l in lines.by_ref() {
                if !l.trim().is_empty() {
                    return String::from(l.trim());
                }
            }
        }
    }
    String::new()
}

fn pages() -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir())
        .map(|es| es.into_iter().filter(|e| !e.is_dir()).map(|e| e.name).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn read_page(name: &str) -> Option<String> {
    if name.contains('/') {
        return None;
    }
    fs::read_to_string(&fs::join(dir(), name)).or_else(|_| fs::read_to_string(&fs::join(DIR, name))).ok()
}

/// Başlıkları kalın, `kod`u renkli yapar.
fn render(text: &str, color: bool) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let heading = !line.is_empty() && !line.starts_with(' ') && !line.starts_with('\t');
        if heading && color {
            out.push_str("\x1b[1;33m");
            out.push_str(line);
            out.push_str("\x1b[0m\n");
            continue;
        }
        if !color {
            out.push_str(&line.replace('`', ""));
            out.push('\n');
            continue;
        }
        let mut code = false;
        for c in line.chars() {
            if c == '`' {
                code = !code;
                out.push_str(if code { "\x1b[36m" } else { "\x1b[0m" });
            } else {
                out.push(c);
            }
        }
        if code {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
    }
    out
}

/// Uçbirimde ve ekrandan uzunsa sayfalayıcıyla, yoksa doğrudan yazar.
fn show(text: &str) {
    let rows = tty::size().1;
    if tty::is_tty(io::STDOUT) && text.lines().count() >= rows {
        let path = larp::format!("/tmp/.yardim-{}", larp::sys::getpid());
        if fs::write(&path, text.as_bytes()).is_ok() {
            let r = Command::new("/bin/less").arg(&path).inherit_stdio().status();
            let _ = fs::remove(&path);
            if r.is_ok() {
                return;
            }
        }
    }
    let _ = io::write_all(io::STDOUT, text.as_bytes());
}

fn list(filter: Option<&str>, full_text: bool) -> i32 {
    let names = pages();
    let needle = filter.map(|f| f.to_lowercase());
    let mut found = 0;
    let color = tty::is_tty(io::STDOUT);
    let mut out = String::new();
    if filter.is_none() {
        out.push_str(dil!("Larp kılavuzu — bir sayfayı açmak için: yardim KOMUT\n", "Larp manual — to open a page: yardim COMMAND\n"));
        out.push_str(dil!("Arama: yardim -k SÖZCÜK (ad ve açıklama), yardim -a SÖZCÜK (bütün metin)\n\n", "Search: yardim -k WORD (names and descriptions), yardim -a WORD (full text)\n\n"));
    }
    for n in &names {
        let text = read_page(n).unwrap_or_default();
        let sum = summary(&text);
        if let Some(k) = &needle {
            let hay = if full_text { text.to_lowercase() } else { sum.to_lowercase() };
            if !hay.contains(k.as_str()) && !n.contains(k.as_str()) {
                continue;
            }
        }
        found += 1;
        let desc = sum.split_once(" - ").map(|(_, d)| d).unwrap_or(&sum);
        if color {
            out.push_str(&larp::format!("  \x1b[1m{n:<12}\x1b[0m {desc}\n"));
        } else {
            out.push_str(&larp::format!("  {n:<12} {desc}\n"));
        }
    }
    if found == 0 {
        dil!(larp::eprintln!("yardim: \"{}\" ile ilgili sayfa yok" => "yardim: no page about \"{}\"", filter.unwrap_or("")));
        return 1;
    }
    show(&out);
    0
}

fn main() -> i32 {
    let args = &env::args()[1..];
    match args {
        [] => list(None, false),
        ["-h" | "--help"] => {
            cli::usage(dil!("[KOMUT | -k SÖZCÜK | -a SÖZCÜK]", "[COMMAND | -k WORD | -a WORD]"));
            0
        }
        ["-k", k] => list(Some(k), false),
        ["-a", k] => list(Some(k), true),
        [name] => match read_page(name) {
            Some(text) => {
                show(&render(&text, tty::is_tty(io::STDOUT)));
                0
            }
            None => {
                // Sayfası yok: programın kendi yardımı
                let path = larp::format!("/bin/{name}");
                if !name.contains('/') && fs::exists(&path) {
                    dil!(larp::eprintln!("yardim: {name} için kılavuz sayfası yok; programın kendi yardımı:\n" => "yardim: no manual page for {name}; the program's own help:\n"));
                    let _ = Command::new(&path).arg("--help").inherit_stdio().status();
                    0
                } else {
                    dil!(larp::eprintln!("yardim: \"{name}\" diye bir komut ya da sayfa yok (liste için: yardim)" => "yardim: no command or page called \"{name}\" (for a list: yardim)"));
                    1
                }
            }
        },
        _ => {
            cli::usage(dil!("[KOMUT | -k SÖZCÜK | -a SÖZCÜK]", "[COMMAND | -k WORD | -a WORD]"));
            2
        }
    }
}
