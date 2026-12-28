//! /bin/rm — dosya ve dizinleri siler.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs};

larp::main!(main);

fn remove(path: &str, recursive: bool, verbose: bool) -> larp::Result<()> {
    if recursive && fs::is_real_dir(path) {
        for e in fs::read_dir(path)? {
            remove(&fs::join(path, &e.name), true, verbose)?;
        }
    }
    fs::remove(path)?;
    if verbose {
        dil!(larp::println!("silindi: {path}" => "deleted: {path}"));
    }
    Ok(())
}

fn main() -> i32 {
    let a = cli::parse("");
    if a.free.is_empty() || a.help_requested() {
        cli::usage(dil!("[-r (dizinlerle birlikte)] [-f (hataları yok say)] [-v] yol...", "[-r (with directories)] [-f (ignore errors)] [-v] path..."));
        return 1;
    }
    let recursive = a.has('r') || a.has('R');
    let force = a.has('f');
    let mut status = 0;
    for p in &a.free {
        let p = p.trim_end_matches('/');
        if p.is_empty() || p == "." || p == ".." {
            cli::error(dil!(larp::format!("'{p}' silinemez" => "'{p}' cannot be deleted")));
            status = 1;
            continue;
        }
        if fs::symlink_metadata(p).is_err() {
            if !force {
                cli::error(dil!(larp::format!("{p}: böyle bir dosya ya da dizin yok" => "{p}: no such file or directory")));
                status = 1;
            }
            continue;
        }
        if fs::is_real_dir(p) && !recursive {
            cli::error(dil!(larp::format!("{p}: bir dizin (-r kullanın)" => "{p}: is a directory (use -r)")));
            status = 1;
            continue;
        }
        if let Err(e) = remove(p, recursive, a.has('v')) {
            if !force {
                cli::error(larp::format_args!("{p}: {e}"));
                status = 1;
            }
        }
    }
    status
}
