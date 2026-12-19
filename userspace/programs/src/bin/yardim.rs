//! /bin/yardim — Türkçe kılavuz sayfalarını gösterir (/usr/share/man).
//!
//!   yardim            bütün sayfalar, kısa açıklamalarıyla
//!   yardim KONU       sayfayı gösterir (terminaldeyse less ile)
//!   yardim -k SÖZCÜK  sayfalarda arar
//! Sayfalar düz metindir; satır başındaki büyük harfli satırlar bölüm başlığıdır.

#![no_std]
#![no_main]

use larp::process::Command;
use larp::{String, Vec, cli, fs, io, println, tty};

larp::main!(main);

const DIR: &str = "/usr/share/man";

fn pages() -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(DIR)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|e| e.name.strip_suffix(".txt").map(String::from))
        .collect();
    v.sort();
    v
}

/// "AD" bölümündeki tek satır
fn summary(text: &str) -> String {
    let mut lines = text.lines();
    while let Some(l) = lines.next() {
        if l == "AD" {
            return String::from(lines.next().unwrap_or("").trim());
        }
    }
    String::new()
}

/// Başlıkları kalın, seçenekleri renkli yapar.
fn colorize(text: &str) -> String {
    let mut out = String::new();
    let mut section = "";
    for l in text.lines() {
        if !l.is_empty() && !l.starts_with(' ') && l.chars().all(|c| !c.is_lowercase()) {
            section = l;
            out.push_str(&larp::format!("\x1b[1m{l}\x1b[0m\n"));
        } else if section == "SEÇENEKLER" && l.trim_start().starts_with('-') {
            let t = l.trim_start();
            let (opt, rest) = t.split_once("  ").unwrap_or((t, ""));
            out.push_str(&larp::format!("    \x1b[32m{opt}\x1b[0m  {}\n", rest.trim_start()));
        } else if section == "ÖRNEKLER" && !l.trim().is_empty() {
            out.push_str(&larp::format!("    \x1b[36m{}\x1b[0m\n", l.trim_start()));
        } else {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// Damerau-Levenshtein uzaklığı (yer değiştiren iki harf tek hata)
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let w = b.len() + 1;
    let mut d = larp::vec![0usize; (a.len() + 1) * w];
    for i in 0..=a.len() {
        d[i * w] = i;
    }
    for j in 0..=b.len() {
        d[j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = (a[i - 1] != b[j - 1]) as usize;
            let mut v = (d[(i - 1) * w + j] + 1).min(d[i * w + j - 1] + 1).min(d[(i - 1) * w + j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[(i - 2) * w + j - 2] + 1);
            }
            d[i * w + j] = v;
        }
    }
    d[a.len() * w + b.len()]
}

/// Yazım hatası önerisi: en çok 2 düzenleme uzaklıktaki adlar
fn suggest(name: &str, all: &[String]) -> Vec<String> {
    let mut s: Vec<(usize, &String)> = all.iter().map(|p| (distance(name, p), p)).filter(|(d, _)| *d <= 2).collect();
    s.sort();
    s.into_iter().take(4).map(|(_, p)| p.clone()).collect()
}

fn main() -> i32 {
    let a = cli::parse("k");
    if a.help_requested() {
        cli::usage("yardim [KONU] | yardim -k SÖZCÜK\n  Türkçe kılavuz sayfaları. Konular: komut adları, lsh, betik, masaustu, giris.");
        return 0;
    }
    let all = pages();
    if let Some(word) = a.value('k') {
        let w = word.to_lowercase();
        let mut found = 0;
        for p in &all {
            let text = fs::read_to_string(&fs::join(DIR, &larp::format!("{p}.txt"))).unwrap_or_default();
            if p.contains(&w) || text.to_lowercase().contains(&w) {
                println!("\x1b[1m{:<12}\x1b[0m {}", p, summary(&text).split_once('—').map(|(_, s)| s.trim()).unwrap_or(""));
                found += 1;
            }
        }
        if found == 0 {
            cli::error(larp::format!("'{word}' hiçbir sayfada yok"));
            return 1;
        }
        return 0;
    }
    let Some(topic) = a.free.first() else {
        println!("Kılavuz sayfaları (yardim KONU ile açın; konular: lsh, betik, masaustu, giris):\n");
        for p in &all {
            let text = fs::read_to_string(&fs::join(DIR, &larp::format!("{p}.txt"))).unwrap_or_default();
            println!("  \x1b[1m{:<12}\x1b[0m {}", p, summary(&text).split_once('—').map(|(_, s)| s.trim()).unwrap_or(""));
        }
        return 0;
    };
    let path = fs::join(DIR, &larp::format!("{topic}.txt"));
    let Ok(text) = fs::read_to_string(&path) else {
        let s = suggest(topic, &all);
        if s.is_empty() {
            cli::error(larp::format!("'{topic}' için sayfa yok (yardim -k {topic} ile arayın)"));
        } else {
            cli::error(larp::format!("'{topic}' için sayfa yok; şunlardan biri mi: {}", s.join(", ")));
        }
        return 1;
    };
    let shown = colorize(&text);
    let rows = tty::size().1;
    if tty::is_tty(io::STDOUT) && shown.lines().count() + 1 > rows as usize && fs::exists("/bin/less") {
        // Uzun sayfa: geçici dosya üzerinden sayfalayıcıyla
        let tmp = larp::format!("/tmp/.yardim-{}", larp::process::getpid());
        if fs::write(&tmp, shown.as_bytes()).is_ok() {
            let _ = Command::new("/bin/less").arg(&tmp).inherit_stdio().status();
            let _ = fs::remove(&tmp);
            return 0;
        }
    }
    let _ = io::write_all(io::STDOUT, shown.as_bytes());
    0
}
