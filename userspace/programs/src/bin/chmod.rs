//! /bin/chmod — dosya izinlerini değiştirir.
//!
//!   chmod 755 dosya          sekizli
//!   chmod u+x,g-w dosya      simgesel (u g o a, + - =, r w x s t)
//!   chmod -R a+r dizin       özyinelemeli

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use larp::users;
use larp::{cli, fs};

larp::main!(main);

/// Simgesel ya da sekizli kipi uygular.
fn apply(spec: &str, old: u32, is_dir: bool) -> Option<u32> {
    if let Ok(m) = u32::from_str_radix(spec, 8) {
        return (m <= 0o7777).then_some(m);
    }
    let mut mode = old & 0o7777;
    for clause in spec.split(',') {
        let opos = clause.find(['+', '-', '='])?;
        let (who, rest) = clause.split_at(opos);
        let mut mask = 0u32;
        for c in who.chars() {
            mask |= match c {
                'u' => 0o4700,
                'g' => 0o2070,
                'o' => 0o1007,
                'a' => 0o7777,
                _ => return None,
            };
        }
        if who.is_empty() {
            mask = 0o7777;
        }
        let op = rest.chars().next()?;
        let mut bits = 0u32;
        for c in rest[1..].chars() {
            bits |= match c {
                'r' => 0o444,
                'w' => 0o222,
                'x' => 0o111,
                // X: dizinlerde ya da zaten çalıştırılabilirse x
                'X' if is_dir || old & 0o111 != 0 => 0o111,
                'X' => 0,
                's' => 0o6000,
                't' => 0o1000,
                _ => return None,
            };
        }
        bits &= mask;
        match op {
            '+' => mode |= bits,
            '-' => mode &= !bits,
            _ => mode = (mode & !(mask & 0o777)) | bits,
        }
    }
    Some(mode)
}

fn change(path: &str, spec: &str, recursive: bool, status: &mut i32) {
    let Ok(st) = fs::metadata(path) else {
        cli::error(dil!(larp::format!("{path}: bulunamadı" => "{path}: not found")));
        *status = 1;
        return;
    };
    let is_dir = st.kind == larp::abi::FileType::Directory as u8;
    match apply(spec, st.mode, is_dir) {
        Some(m) => {
            if let Err(e) = users::chmod(path, m) {
                cli::error(larp::format_args!("{path}: {e}"));
                *status = 1;
            }
        }
        None => {
            cli::error(dil!(larp::format!("geçersiz kip: {spec}" => "invalid mode: {spec}")));
            *status = 2;
            return;
        }
    }
    if recursive && is_dir && fs::is_real_dir(path) {
        for e in fs::read_dir(path).unwrap_or_default() {
            // Bağların gösterdiği dosyalar değiştirilmez.
            if e.kind == larp::abi::FileType::Symlink {
                continue;
            }
            change(&fs::join(path, &e.name), spec, true, status);
        }
    }
}

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() || a.free.len() < 2 {
        cli::usage(dil!("[-R] kip dosya...   (kip: 755, u+x, go-w, a=r...)", "[-R] mode file...   (mode: 755, u+x, go-w, a=r...)"));
        return if a.help_requested() { 0 } else { 2 };
    }
    let mut status = 0;
    for p in &a.free[1..] {
        change(p, a.free[0], a.has('R'), &mut status);
    }
    status
}
