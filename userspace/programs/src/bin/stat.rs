//! /bin/stat — dosya bilgisi.

#![no_std]
#![no_main]

use larp::dil;
use larp::abi::FileType;
use larp::system::Bytes;
use larp::time::DateTime;
use larp::{cli, fs, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() {
        cli::usage(dil!("yol...", "path..."));
        return 1;
    }
    let mut status = 0;
    for p in &a.free {
        match fs::symlink_metadata(p) {
            Ok(s) => {
                let kind = match FileType::from_u8(s.kind) {
                    Some(FileType::Directory) => dil!("dizin", "directory"),
                    Some(FileType::CharDevice) => dil!("karakter aygıtı", "character device"),
                    Some(FileType::BlockDevice) => dil!("blok aygıtı", "block device"),
                    Some(FileType::Pipe) => dil!("boru", "pipe"),
                    Some(FileType::Socket) => dil!("soket", "socket"),
                    Some(FileType::Symlink) => dil!("sembolik bağ", "symbolic link"),
                    _ => dil!("dosya", "regular file"),
                };
                dil!(println!("  Dosya: {p}" => "   File: {p}"));
                if s.kind == FileType::Symlink as u8 {
                    dil!(println!("    Tür: {kind} -> {}" => "   Type: {kind} -> {}", fs::read_link(p).unwrap_or_default()));
                } else {
                    dil!(println!("    Tür: {kind}" => "   Type: {kind}"));
                }
                dil!(println!("   Kip: {:04o}   Sahip: {}   Grup: {}" => "   Mode: {:04o}   Owner: {}   Group: {}", s.mode, s.uid, s.gid));
                dil!(println!("  Boyut: {} bayt ({})" => "   Size: {} bytes ({})", s.size, Bytes(s.size)));
                dil!(println!("  Bloklar: {}   Düğüm: {}   Bağ: {}" => " Blocks: {}   Inode: {}   Links: {}", s.blocks, s.inode, s.nlink));
                if s.mtime > 0 {
                    dil!(println!("Değişiklik: {}" => "Modified: {}", DateTime::from_unix_local(s.mtime)));
                }
                if s.ctime > 0 {
                    dil!(println!(" Oluşturma: {}" => " Created: {}", DateTime::from_unix_local(s.ctime)));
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
