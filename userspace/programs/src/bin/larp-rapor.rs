//! /bin/larp-rapor — donanım raporu.
//!
//! Gerçek bir bilgisayarda Larp'ın neyi gördüğünü ve neyi göremediğini
//! anlamak için gereken her şeyi tek bir dizine yazar: çekirdek günlüğü, PCI
//! ve USB aygıtları, diskler, ağ, ses codec dökümü, ACPI tablo listesi ve ham
//! ACPI tabloları (DSDT/SSDT dahil). Varsayılan hedef takılı USB bellektir;
//! dizin bulunamazsa /tmp kullanılır. Rapor, geliştiricilere gönderilmek
//! üzere tasarlanmıştır; kişisel dosya içermez.

#![no_std]
#![no_main]

use larp::{String, Vec, cli, format, fs, println, system, time};

larp::main!(main);

/// (dosya adı, kaynak)
const SOURCES: &[(&str, &str)] = &[
    ("surum.txt", "/proc/version"),
    ("islemci.txt", "/proc/cpuinfo"),
    ("bellek.txt", "/proc/meminfo"),
    ("pci.txt", "/proc/pci"),
    ("usb.txt", "/proc/usb"),
    ("diskler.txt", "/proc/disks"),
    ("baglamalar.txt", "/proc/mounts"),
    ("ag.txt", "/proc/net"),
    ("ses.txt", "/proc/sound"),
    ("codec.txt", "/proc/codec"),
    ("acpi.txt", "/proc/acpi"),
    ("aml.txt", "/proc/aml"),
    ("pil.txt", "/proc/pil"),
    ("kesmeler.txt", "/proc/interrupts"),
    ("gorevler.txt", "/proc/tasks"),
    ("gunluk.txt", "/proc/kmsg"),
    ("acpi.bin", "/proc/acpi.bin"),
];

/// Takılı USB belleğin bağlama noktası (yoksa ilk /mnt bağlaması).
fn default_target() -> String {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut any = None;
    for line in mounts.lines() {
        let mut f = line.split_whitespace();
        let (Some(src), Some(path)) = (f.next(), f.next()) else { continue };
        if !path.starts_with("/mnt/") {
            continue;
        }
        if src.starts_with("usb") {
            return String::from(path);
        }
        any.get_or_insert(String::from(path));
    }
    any.unwrap_or_else(|| String::from("/tmp"))
}

fn main() -> i32 {
    let args = cli::parse("");
    if args.help_requested() {
        cli::usage(
            "larp-rapor [DİZİN]\n  Donanım raporunu DİZİN/larp-rapor-ZAMAN altına yazar (varsayılan: takılı USB bellek, yoksa /tmp).\n  Rapor; günlük, PCI/USB aygıtları, diskler, ağ, ses codec'i ve ACPI tablolarını içerir.",
        );
        return 0;
    }
    let base = args.free.first().map(|s| String::from(*s)).unwrap_or_else(default_target);
    let t = time::DateTime::now();
    let dir = fs::join(
        &base,
        &format!("larp-rapor-{:04}{:02}{:02}-{:02}{:02}{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second),
    );
    if let Err(e) = fs::create_dir_all(&dir) {
        cli::fail(format!("{dir}: {e}"));
    }
    let mut written: Vec<(&str, usize)> = Vec::new();
    let mut failed = 0;
    for &(name, src) in SOURCES {
        match fs::read(src).and_then(|data| fs::write(&fs::join(&dir, name), &data).map(|_| data.len())) {
            Ok(n) => written.push((name, n)),
            Err(e) => {
                failed += 1;
                println!("  {name}: {e}");
            }
        }
    }
    // Özet: hangi sürücüler neyi buldu.
    let info = system::info().unwrap_or_default();
    let mut summary = format!(
        "Larp donanım raporu\nİşlemci sayısı: {}\nBellek: {} MiB\nSüreç: {}\n\n",
        info.cpu_count,
        info.total_memory / (1024 * 1024),
        info.process_count
    );
    let log = fs::read_to_string("/proc/kmsg").unwrap_or_default();
    for key in ["HATA", "UYARI", "desteklenmeyen", "bulunamadı", "başlatılamadı", "zaman aşımı"] {
        let n = log.lines().filter(|l| l.contains(key)).count();
        if n > 0 {
            summary.push_str(&format!("günlükte \"{key}\": {n} satır\n"));
        }
    }
    let _ = fs::write(&fs::join(&dir, "ozet.txt"), summary.as_bytes());
    let total: usize = written.iter().map(|(_, n)| n).sum();
    let _ = larp::process::Command::new("/bin/sync").spawn().and_then(|c| c.wait());
    println!("Rapor yazıldı: {dir} ({} dosya, {} KiB){}", written.len() + 1, total.div_ceil(1024), if failed > 0 { " — bazı bölümler alınamadı" } else { "" });
    if base == "/tmp" {
        println!("Not: USB bellek bulunamadı; raporu kopyalamak için bir bellek takıp yeniden çalıştırın.");
    }
    0
}
