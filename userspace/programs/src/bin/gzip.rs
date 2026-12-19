//! /bin/gzip — gzip biçiminde sıkıştırır ya da açar (DEFLATE: liblarp::deflate).
//!
//!   gzip [-d] [-c] [-k] [-f] [-1..-9] [DOSYA...]
//! Dosya verilmezse standart girişten standart çıkışa çalışır.

#![no_std]
#![no_main]

use larp::{cli, deflate, eprintln, fs, io, time};

larp::main!(main);

/// Açarken en çok 1 GiB (sıkıştırma bombasına karşı)
const LIMIT: usize = 1 << 30;

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        cli::usage("gzip [-d] [-c] [-k] [-f] [-1..-9] [DOSYA...]\n  -d  aç (gunzip)\n  -c  standart çıkışa yaz, dosyaları değiştirme\n  -k  özgün dosyayı silme\n  -f  var olan çıktının üzerine yaz\n  -1..-9  sıkıştırma düzeyi (öntanımlı 6)");
        return 0;
    }
    let decompress = a.has('d') || larp::env::program_name() == "gunzip";
    let level = (1..=9).rev().find(|d| a.has(char::from_digit(*d, 10).unwrap())).unwrap_or(6);
    if a.free.is_empty() {
        let data = match cli::read_input(None) {
            Ok(d) => d,
            Err(e) => cli::fail(e),
        };
        let out = if decompress {
            match deflate::gunzip(&data, LIMIT) {
                Ok((d, _)) => d,
                Err(e) => cli::fail(larp::format!("standart giriş: {e}")),
            }
        } else {
            deflate::gzip(&data, level, None, time::unix_time() as u32)
        };
        let _ = io::write_all(io::STDOUT, &out);
        return 0;
    }
    let mut status = 0;
    for path in &a.free {
        let data = match fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                cli::error(larp::format!("{path}: {e}"));
                status = 1;
                continue;
            }
        };
        let (out, target) = if decompress {
            let Some(stem) = path.strip_suffix(".gz").or_else(|| path.strip_suffix(".tgz").map(|_| "")) else {
                cli::error(larp::format!("{path}: .gz uzantısı yok"));
                status = 1;
                continue;
            };
            let target = if path.ends_with(".tgz") { larp::format!("{}.tar", &path[..path.len() - 4]) } else { larp::String::from(stem) };
            match deflate::gunzip(&data, LIMIT) {
                Ok((d, _)) => (d, target),
                Err(e) => {
                    cli::error(larp::format!("{path}: {e}"));
                    status = 1;
                    continue;
                }
            }
        } else {
            if path.ends_with(".gz") {
                cli::error(larp::format!("{path}: zaten .gz"));
                status = 1;
                continue;
            }
            let mtime = fs::metadata(path).map(|s| s.mtime as u32).unwrap_or(0);
            (deflate::gzip(&data, level, Some(fs::file_name(path)), mtime), larp::format!("{path}.gz"))
        };
        if a.has('c') {
            let _ = io::write_all(io::STDOUT, &out);
            continue;
        }
        if fs::exists(&target) && !a.has('f') {
            cli::error(larp::format!("{target}: zaten var (-f ile üzerine yazılır)"));
            status = 1;
            continue;
        }
        if let Err(e) = fs::write(&target, &out) {
            cli::error(larp::format!("{target}: {e}"));
            status = 1;
            continue;
        }
        if let Ok(st) = fs::metadata(path) {
            let _ = fs::set_times(&target, None, Some(st.mtime));
            let _ = larp::users::chmod(&target, st.mode & 0o7777);
        }
        if !a.has('k') && fs::remove(path).is_err() {
            eprintln!("gzip: {path}: silinemedi");
        }
    }
    status
}
