//! /bin/chown — dosya sahibini değiştirir (yalnızca kök).
//!
//!   chown ali dosya       chown ali:ogrenci dosya     chown :ogrenci dosya
//!   chown -R ali dizin

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use larp::users;
use larp::{cli, fs};

larp::main!(main);

fn change(path: &str, uid: Option<u32>, gid: Option<u32>, recursive: bool, status: &mut i32) {
    if let Err(e) = users::chown(path, uid, gid) {
        cli::error(larp::format_args!("{path}: {e}"));
        *status = 1;
        return;
    }
    if recursive && fs::is_real_dir(path) {
        for e in fs::read_dir(path).unwrap_or_default() {
            // Bağların gösterdiği dosyalar değiştirilmez.
            if e.kind == larp::abi::FileType::Symlink {
                continue;
            }
            change(&fs::join(path, &e.name), uid, gid, true, status);
        }
    }
}

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() || a.free.len() < 2 {
        cli::usage(dil!("[-R] kullanıcı[:grup] dosya...", "[-R] user[:group] file..."));
        return if a.help_requested() { 0 } else { 2 };
    }
    let (u, g) = match a.free[0].split_once(':') {
        Some((u, g)) => (u, Some(g)),
        None => (a.free[0], None),
    };
    let uid = if u.is_empty() {
        None
    } else {
        match users::parse_uid(u) {
            Some(x) => Some(x),
            None => {
                cli::error(dil!(larp::format!("{u}: böyle bir kullanıcı yok" => "{u}: no such user")));
                return 1;
            }
        }
    };
    let gid = match g.filter(|g| !g.is_empty()) {
        None => None,
        Some(g) => match users::parse_gid(g) {
            Some(x) => Some(x),
            None => {
                cli::error(dil!(larp::format!("{g}: böyle bir grup yok" => "{g}: no such group")));
                return 1;
            }
        },
    };
    let mut status = 0;
    for p in &a.free[1..] {
        change(p, uid, gid, a.has('R'), &mut status);
    }
    status
}
