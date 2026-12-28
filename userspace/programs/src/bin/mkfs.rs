//! /bin/mkfs — bir bölümü biçimlendirir: `mkfs -t ext2|fat [-L etiket] aygıt`.
//!
//! `mkfs.ext2` ve `mkfs.fat` adlarıyla (bağ) çağrıldığında tür addan alınır.
//! Aygıtta zaten bir dosya sistemi varsa `-f` olmadan onay istenir; bağlı
//! aygıtlar biçimlendirilmez.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use larp::system::Bytes;
use larp::{cli, disk, env, fs, io, print, println, users};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("tL");
    let prog = env::program_name();
    let kind = match prog.split_once('.') {
        Some((_, k)) => k,
        None => a.value('t').unwrap_or("ext2"),
    };
    let kind = match kind {
        "ext2" | "ext" => "ext2",
        "fat" | "fat32" | "vfat" => "fat32",
        other => cli::fail(dil!(larp::format!("bilinmeyen dosya sistemi türü: {other} (ext2 ya da fat)" => "unknown file system type: {other} (ext2 or fat)"))),
    };
    if a.free.len() != 1 || a.help_requested() {
        cli::usage(dil!("[-t ext2|fat] [-L etiket] [-f (sormadan)] aygıt   ör: mkfs -t ext2 -L veri vdb1", "[-t ext2|fat] [-L label] [-f (do not ask)] device   e.g. mkfs -t ext2 -L data vdb1"));
        return 1;
    }
    let name = a.free[0].trim_start_matches("/dev/");
    let path = larp::format!("/dev/{name}");
    // Bağlı aygıt biçimlendirilmez.
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    if mounts.lines().any(|l| l.split_whitespace().next() == Some(name)) {
        cli::fail(dil!(larp::format!("{name} bağlı; önce umount ile ayırın" => "{name} is mounted; unmount it with umount first")));
    }
    let dev = match fs::File::open_with(&path, fs::flags::READ | fs::flags::WRITE) {
        Ok(f) => f,
        Err(e) => cli::fail(larp::format_args!("{path}: {e}")),
    };
    let size = disk::device_size(&dev).unwrap_or(0);
    if let Some(old) = disk::detect_fs(&dev) {
        if !a.has('f') {
            dil!(print!("{path} üzerinde {old} dosya sistemi var; içindekiler silinecek. Devam edilsin mi? (evet/hayır) " => "{path} contains a {old} file system; its contents will be erased. Continue? (yes/no) "));
            let ans = io::read_line().unwrap_or_default();
            if !cli::is_yes(&ans) {
                dil!(println!("vazgeçildi" => "canceled"));
                return 1;
            }
        }
    }
    let label = String::from(a.value('L').unwrap_or(""));
    match kind {
        "ext2" => match disk::mkfs_ext2(&dev, &label, (users::euid(), users::egid())) {
            Ok(i) => {
                dil!(println!(
                    "{path}: ext2, {} ({} blok × {}), {} grup, {} inode" => "{path}: ext2, {} ({} blocks × {}), {} groups, {} inodes",
                    Bytes(size),
                    i.blocks,
                    Bytes(i.block_size as u64),
                    i.groups,
                    i.inodes
                ));
                println!("UUID: {}", disk::guid_to_string(&i.uuid));
            }
            Err(e) => cli::fail(larp::format_args!("{path}: {e}")),
        },
        _ => match disk::mkfs_fat32(&dev, &label, 0) {
            Ok(i) => dil!(println!(
                "{path}: FAT32, {} ({} küme × {})" => "{path}: FAT32, {} ({} clusters × {})",
                Bytes(size),
                i.clusters,
                Bytes(i.cluster_size as u64)
            )),
            Err(e) if e.0 == larp::abi::errno::ENOSPC => {
                cli::fail(dil!(larp::format!("{path}: FAT32 için çok küçük (en az 33 MiB)" => "{path}: too small for FAT32 (at least 33 MiB)")))
            }
            Err(e) => cli::fail(larp::format_args!("{path}: {e}")),
        },
    }
    fs::sync();
    0
}
