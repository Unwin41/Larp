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
        match fs::metadata(p) {
            Ok(s) => {
                let kind = match FileType::from_u8(s.kind) {
                    Some(FileType::Directory) => "dizin",
                    Some(FileType::CharDevice) => "karakter aygıtı",
                    Some(FileType::BlockDevice) => "blok aygıtı",
                    Some(FileType::Pipe) => "boru",
                    Some(FileType::Socket) => "soket",
                    _ => "dosya",
                };
                println!("  Dosya: {p}");
                println!("    Tür: {kind}");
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
