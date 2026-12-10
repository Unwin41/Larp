//! /bin/stat — dosya bilgisi.

#![no_std]
#![no_main]

use larp::abi::FileType;
use larp::system::Bytes;
use larp::time::DateTime;
use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() {
        cli::usage("yol...");
        return 1;
    }
    let mut status = 0;
    for p in &a.free {
        match fs::symlink_metadata(p) {
            Ok(s) => {
                let kind = match FileType::from_u8(s.kind) {
                    Some(FileType::Directory) => "dizin",
                    Some(FileType::CharDevice) => "karakter aygıtı",
                    Some(FileType::BlockDevice) => "blok aygıtı",
                    Some(FileType::Pipe) => "boru",
                    Some(FileType::Socket) => "soket",
                    Some(FileType::Symlink) => "sembolik bağ",
                    _ => "dosya",
                };
                println!("  Dosya: {p}");
                if s.kind == FileType::Symlink as u8 {
                    println!("    Tür: {kind} -> {}", fs::read_link(p).unwrap_or_default());
                } else {
                    println!("    Tür: {kind}");
                }
                println!("   Kip: {:04o}   Sahip: {}   Grup: {}", s.mode, s.uid, s.gid);
                println!("  Boyut: {} bayt ({})", s.size, Bytes(s.size));
                println!("  Bloklar: {}   Düğüm: {}   Bağ: {}", s.blocks, s.inode, s.nlink);
                if s.mtime > 0 {
                    println!("Değişiklik: {}", DateTime::from_unix_local(s.mtime));
                }
                if s.ctime > 0 {
                    println!(" Oluşturma: {}", DateTime::from_unix_local(s.ctime));
                }
            }
            Err(e) => {
                cli::error(larp::format_args!("{p}: {e}"));
                status = 1;
            }
        }
    }
    status
}
