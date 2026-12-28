//! /bin/kur — Larp'ı bir diske kurar.
//!
//! Disk baştan bölümlenir (GPT): 64 MiB EFI sistem bölümü (FAT32: Limine +
//! çekirdek), 1 MiB BIOS önyükleme bölümü ve kalan alanda ext2 kök bölümü. Çalışan sistemin bütün
//! dosyaları (/dev, /proc, /tmp, /mnt dışında) köke kopyalanır; açılışta
//! çekirdek `root=PARTUUID=…` ile kökü diskten bağlar. UEFI ile açılır;
//! `limine bios-install` başarılı olursa eski BIOS'lu bilgisayarlarda da.
//!
//! Diskteki her şey silinir: kullanıcı "evet" yazarak onaylamalıdır.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use larp::abi::FileType;
use larp::disk::{self, Gpt, SECTOR};
use larp::process::Command;
use larp::system::Bytes;
use larp::{cli, fs, io, print, println, users};

larp::main!(main);

const ESP_SIZE: u64 = 64 * 1024 * 1024;
const EFI_MNT: &str = "/mnt/kur-efi";
const ROOT_MNT: &str = "/mnt/kur-kok";
/// Köke kopyalanmayan (sanal ya da geçici) üst dizinler
const SKIP: [&str; 5] = ["dev", "proc", "tmp", "mnt", "sys"];
/// Çekirdeğin rastgele üreteç tohumu (kernel/src/rng): her kuruluma ayrı üretilir
const SEED: &str = "etc/rastgele-tohum";

#[derive(Default)]
struct Stats {
    files: u64,
    dirs: u64,
    links: u64,
    bytes: u64,
}

fn step(msg: &str) {
    println!("\x1b[1;36m==>\x1b[0m {msg}");
}

fn die(msg: impl core::fmt::Display) -> ! {
    // Yarım kalan bağlamaları bırak.
    let _ = fs::unmount(EFI_MNT);
    let _ = fs::unmount(ROOT_MNT);
    cli::fail(dil!(larp::format!("kurulum başarısız: {msg}" => "installation failed: {msg}")))
}

fn disk_of_partition(part: &str) -> String {
    // vda2 → vda, nvme0n1p2 → nvme0n1
    let t = part.trim_end_matches(|c: char| c.is_ascii_digit());
    if t.ends_with('p') && t[..t.len() - 1].ends_with(|c: char| c.is_ascii_digit()) {
        String::from(&t[..t.len() - 1])
    } else {
        String::from(t)
    }
}

fn copy_file(src: &str, dst: &str, stats: &mut Stats) -> larp::Result<()> {
    let i = fs::File::open(src)?;
    let o = fs::File::create(dst)?;
    let mut buf = alloc::vec![0u8; 128 * 1024];
    loop {
        let n = i.read(&mut buf)?;
        if n == 0 {
            break;
        }
        o.write_all(&buf[..n])?;
        stats.bytes += n as u64;
    }
    Ok(())
}

/// Sahip, kip ve zamanı korur (chown setuid bitini düşürdüğü için önce o).
fn copy_attrs(dst: &str, st: &larp::abi::Stat) -> larp::Result<()> {
    users::chown(dst, Some(st.uid), Some(st.gid))?;
    users::chmod(dst, st.mode)?;
    fs::set_times(dst, Some(st.mtime), Some(st.mtime))
}

fn copy_tree(src: &str, dst: &str, top: bool, stats: &mut Stats) -> larp::Result<()> {
    for e in fs::read_dir(src)? {
        if top && SKIP.contains(&e.name.as_str()) {
            continue;
        }
        let s = fs::join(src, &e.name);
        let d = fs::join(dst, &e.name);
        // Çalışan sistemin tohumu kopyalanırsa iki makine aynı tohumla açılır.
        if s.trim_start_matches('/') == SEED {
            continue;
        }
        let st = fs::symlink_metadata(&s)?;
        match FileType::from_u8(st.kind) {
            Some(FileType::Symlink) => {
                fs::symlink(&fs::read_link(&s)?, &d)?;
                stats.links += 1;
            }
            Some(FileType::Directory) => {
                fs::create_dir(&d)?;
                copy_tree(&s, &d, false, stats)?;
                copy_attrs(&d, &st)?;
                stats.dirs += 1;
            }
            Some(FileType::File) => {
                copy_file(&s, &d, stats)?;
                copy_attrs(&d, &st)?;
                stats.files += 1;
                if stats.files % 50 == 0 {
                    dil!(print!("\r    {} dosya, {}   " => "\r    {} files, {}   ", stats.files, Bytes(stats.bytes)));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn write_file(path: &str, data: &[u8]) {
    if let Err(e) = fs::write(path, data) {
        die(larp::format_args!("{path}: {e}"));
    }
}

/// İlk açılışın da saklanmış bir tohumu olsun: 32 bayt ve "hazır üreteçten"
/// işareti (biçim kernel/src/rng ile aynı; /dev/random hazır olmadan yanıt vermez).
fn write_seed(path: &str) -> larp::Result<()> {
    let mut b = [0u8; 33];
    if !larp::crypto::random_bytes(&mut b[..32]) {
        return Ok(());
    }
    b[32] = 1;
    fs::File::create_private(path)?.write_all(&b)
}

fn limine_conf(partuuid: &str) -> String {
    let entry = |title: &str, extra: &str| {
        larp::format!(
            "{title}\n    protocol: limine\n{extra}    kernel_path: boot():/boot/larp-kernel\n    cmdline: root=PARTUUID={partuuid}\n"
        )
    };
    let mut s = String::from(
        "# Larp önyükleme menüsü (kur tarafından oluşturuldu)\ntimeout: 3\ninterface_branding: Larp\ninterface_branding_colour: 6\n\n",
    );
    s += &entry("/Larp", "");
    s += "\n# Ekran sorun çıkarırsa bir çözünürlük seçin.\n/Larp (ekran cozunurlugu sec)\n";
    for r in ["1920x1080", "1366x768", "1024x768"] {
        s += &entry(&larp::format!("//{r}"), &larp::format!("    resolution: {r}\n"));
    }
    s
}

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.len() != 1 || a.help_requested() {
        cli::usage(dil!("disk   ör: kur vda   (diskteki HER ŞEY silinir)", "disk   e.g. kur vda   (EVERYTHING on the disk is erased)"));
        dil!(println!("Diskleri görmek için: bolum" => "To list the disks: bolum"));
        return 1;
    }
    if !users::is_root() {
        cli::fail(dil!("kurulum için kök yetkisi gerekir (su -c 'kur …')", "installing needs root (su -c 'kur …')"));
    }
    let name = a.free[0].trim_start_matches("/dev/");
    let path = larp::format!("/dev/{name}");
    let dev = match fs::File::open_with(&path, fs::flags::READ | fs::flags::WRITE) {
        Ok(f) => f,
        Err(e) => cli::fail(larp::format_args!("{path}: {e}")),
    };
    let size = disk::device_size(&dev).unwrap_or(0);
    if size < ESP_SIZE + 256 * 1024 * 1024 {
        cli::fail(dil!(larp::format!("{name}: disk çok küçük ({}); en az 320 MiB gerekir" => "{name}: disk too small ({}); at least 320 MiB is required", Bytes(size))));
    }
    // Disk bölüm değil, bütün disk olmalı; bağlı bölümü olmamalı.
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    for l in mounts.lines() {
        let mut f = l.split_whitespace();
        let (Some(src), Some(mp)) = (f.next(), f.next()) else { continue };
        if src == name || disk_of_partition(src) == name {
            if mp == "/" {
                cli::fail(dil!(larp::format!("{name}: çalışan sistemin kökü bu diskte" => "{name}: the running system's root is on this disk")));
            }
            cli::fail(dil!(larp::format!("{src} {mp} noktasına bağlı; önce: umount {mp}" => "{src} is mounted on {mp}; first: umount {mp}")));
        }
    }
    let kernel = fs::read("/proc/cekirdek").unwrap_or_default();
    if kernel.len() < 4096 || &kernel[..4] != b"\x7fELF" {
        cli::fail(dil!("çekirdek dosyası okunamadı (/proc/cekirdek)", "could not read the kernel file (/proc/cekirdek)"));
    }
    let efi = fs::read("/usr/share/larp/BOOTX64.EFI").unwrap_or_else(|e| cli::fail(larp::format_args!("BOOTX64.EFI: {e}")));

    println!();
    dil!(println!("\x1b[1mLarp kurulumu\x1b[0m" => "\x1b[1mLarp installation\x1b[0m"));
    dil!(println!("  Hedef disk : /dev/{name} ({})" => "  Target disk: /dev/{name} ({})", Bytes(size)));
    dil!(println!("  Bölümler   : {} EFI (FAT32) + {} Larp kökü (ext2)" => "  Partitions : {} EFI (FAT32) + {} Larp root (ext2)", Bytes(ESP_SIZE), Bytes(size - ESP_SIZE - 2 * 1024 * 1024)));
    dil!(println!("\x1b[1;31m  UYARI: /dev/{name} üzerindeki BÜTÜN veriler silinecek!\x1b[0m" => "\x1b[1;31m  WARNING: ALL data on /dev/{name} will be erased!\x1b[0m"));
    dil!(print!("Devam etmek için 'evet' yazın: " => "Type 'yes' to continue: "));
    if !io::read_line().is_some_and(|s| cli::is_yes(&s)) {
        dil!(println!("vazgeçildi, diske dokunulmadı" => "canceled, the disk was not touched"));
        return 1;
    }

    // 1) Bölümleme
    step(dil!("Disk bölümleniyor (GPT)", "Partitioning the disk (GPT)"));
    let sectors = size / SECTOR;
    let mut g = Gpt::new(sectors);
    if let Err(e) = disk::zero_range(&dev, 0, 1024 * 1024).and(disk::zero_range(&dev, (sectors - 2048) * SECTOR, 2048 * SECTOR)) {
        die(e);
    }
    let esp_idx = g.add(Some(ESP_SIZE), disk::TYPE_EFI, "EFI").unwrap_or_else(|e| die(e));
    // Limine'nin BIOS 2. aşaması için küçük bölüm (dosya sistemi yok)
    let bios_idx = g.add(Some(1024 * 1024), disk::TYPE_BIOS_BOOT, "BIOS").unwrap_or_else(|e| die(e));
    let root_idx = g.add(None, disk::TYPE_LINUX, "Larp").unwrap_or_else(|e| die(e));
    if let Err(e) = g.write(&dev) {
        die(e);
    }
    fs::sync();
    if let Err(e) = fs::rescan_partitions(name) {
        die(dil!(larp::format!("bölüm tablosu yeniden okunamadı: {e}" => "could not re-read the partition table: {e}")));
    }
    let esp = disk::part_name(name, esp_idx);
    let root = disk::part_name(name, root_idx);
    let esp_part = g.parts.iter().find(|p| p.index == esp_idx).unwrap().clone();
    let root_uuid = disk::guid_to_string(&g.parts.iter().find(|p| p.index == root_idx).unwrap().uuid);
    dil!(println!("    /dev/{esp}: EFI, /dev/{root}: kök (PARTUUID={root_uuid})" => "    /dev/{esp}: EFI, /dev/{root}: root (PARTUUID={root_uuid})"));

    // 2) Biçimlendirme
    step(dil!("Dosya sistemleri oluşturuluyor", "Creating the file systems"));
    let open_rw = |p: &str| {
        fs::File::open_with(&larp::format!("/dev/{p}"), fs::flags::READ | fs::flags::WRITE)
            .unwrap_or_else(|e| die(larp::format_args!("/dev/{p}: {e}")))
    };
    if let Err(e) = disk::mkfs_fat32(&open_rw(&esp), "LARP-EFI", esp_part.first as u32) {
        die(larp::format_args!("FAT32: {e}"));
    }
    match disk::mkfs_ext2(&open_rw(&root), "larp", (0, 0)) {
        Ok(i) => dil!(println!("    ext2: {} blok × {}, {} inode" => "    ext2: {} blocks × {}, {} inodes", i.blocks, Bytes(i.block_size as u64), i.inodes)),
        Err(e) => die(larp::format_args!("ext2: {e}")),
    }
    for m in [EFI_MNT, ROOT_MNT] {
        let _ = fs::create_dir(m);
    }
    if let Err(e) = fs::mount(&esp, EFI_MNT) {
        die(dil!(larp::format!("{esp} bağlanamadı: {e}" => "could not mount {esp}: {e}")));
    }
    if let Err(e) = fs::mount(&root, ROOT_MNT) {
        die(dil!(larp::format!("{root} bağlanamadı: {e}" => "could not mount {root}: {e}")));
    }
    // Kopyalanan dosyalar (ör. /etc/shadow) kendi izinlerini içerikten sonra
    // alır: o arada kimse okuyamasın diye kök dizin iş bitene dek kapalı.
    if let Err(e) = users::chmod(ROOT_MNT, 0o700) {
        die(larp::format_args!("{ROOT_MNT}: {e}"));
    }

    // 3) Önyükleyici ve çekirdek
    step(dil!("Önyükleyici ve çekirdek kopyalanıyor", "Copying the boot loader and the kernel"));
    for d in ["EFI", "EFI/BOOT", "boot", "boot/limine"] {
        let _ = fs::create_dir(&fs::join(EFI_MNT, d));
    }
    write_file(&fs::join(EFI_MNT, "EFI/BOOT/BOOTX64.EFI"), &efi);
    write_file(&fs::join(EFI_MNT, "boot/larp-kernel"), &kernel);
    write_file(&fs::join(EFI_MNT, "boot/limine/limine.conf"), limine_conf(&root_uuid).as_bytes());
    if let Ok(sys) = fs::read("/usr/share/larp/limine-bios.sys") {
        write_file(&fs::join(EFI_MNT, "boot/limine/limine-bios.sys"), &sys);
    }
    dil!(println!("    çekirdek {}, Limine (UEFI)" => "    kernel {}, Limine (UEFI)", Bytes(kernel.len() as u64)));

    // 4) Kök dosya sistemi
    step(dil!("Sistem dosyaları kopyalanıyor", "Copying the system files"));
    let mut stats = Stats::default();
    if let Err(e) = copy_tree("/", ROOT_MNT, true, &mut stats) {
        println!();
        die(e);
    }
    dil!(println!(
        "\r    {} dosya, {} dizin, {} bağ, toplam {}" => "\r    {} files, {} directories, {} links, {} in total",
        stats.files,
        stats.dirs,
        stats.links,
        Bytes(stats.bytes)
    ));
    for d in ["dev", "proc", "mnt", "tmp"] {
        let _ = fs::create_dir(&fs::join(ROOT_MNT, d));
    }
    let _ = users::chmod(&fs::join(ROOT_MNT, "tmp"), 0o1777);
    let date = larp::time::DateTime::now();
    let note = larp::format!(
        "Larp {date} tarihinde /dev/{name} diskine kuruldu.\nkök: PARTUUID={root_uuid}\n"
    );
    write_file(&fs::join(ROOT_MNT, "etc/kurulum"), note.as_bytes());
    if let Err(e) = write_seed(&fs::join(ROOT_MNT, SEED)) {
        die(larp::format_args!("{SEED}: {e}"));
    }

    // 5) Bitir
    step(dil!("Diske yazılıyor", "Writing to disk"));
    if let Err(e) = users::chmod(ROOT_MNT, 0o755) {
        die(larp::format_args!("{ROOT_MNT}: {e}"));
    }
    fs::sync();
    if let Err(e) = fs::unmount(EFI_MNT) {
        die(larp::format_args!("{EFI_MNT}: {e}"));
    }
    if let Err(e) = fs::unmount(ROOT_MNT) {
        die(larp::format_args!("{ROOT_MNT}: {e}"));
    }
    let _ = fs::remove(EFI_MNT);
    let _ = fs::remove(ROOT_MNT);
    drop(dev);

    // 6) BIOS önyükleme kodu (isteğe bağlı)
    let bios = fs::exists("/bin/limine")
        && Command::new("/bin/limine")
            .args(["bios-install", path.as_str(), &larp::format!("{bios_idx}"), "--quiet"])
            .status()
            .is_ok_and(|c| c == 0);
    fs::sync();
    println!();
    dil!(println!("\x1b[1;32mKurulum tamamlandı.\x1b[0m" => "\x1b[1;32mInstallation complete.\x1b[0m"));
    dil!(println!(
        "Bilgisayarı yeniden başlatın ve /dev/{name} diskinden açın ({})." => "Restart the computer and boot from /dev/{name} ({}).",
        if bios { dil!("UEFI ya da BIOS", "UEFI or BIOS") } else { "UEFI" }
    ));
    0
}
