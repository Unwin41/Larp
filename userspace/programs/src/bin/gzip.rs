//! /bin/gzip, /bin/gunzip, /bin/zcat — gzip biçiminde sıkıştırma ve açma.
//!
//! `gzip dosya` → `dosya.gz` (özgün dosya silinir, `-k` ile kalır),
//! `gzip -d dosya.gz` ya da `gunzip dosya.gz` → `dosya`, `zcat dosya.gz`,
//! `-c` standart çıktıya yazar, `-1`…`-9` sıkıştırma düzeyi (öntanımlı 6),
//! `-t` bütünlüğü sınar, `-l` boyutları listeler, `-v` oranı gösterir.
//! Dosya verilmezse standart girdiden standart çıktıya çalışır.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::deflate;
use larp::{cli, env, fs, io, time};

larp::main!(main);

struct Opts {
    decompress: bool,
    stdout: bool,
    keep: bool,
    force: bool,
    list: bool,
    test: bool,
    verbose: bool,
    level: u32,
    no_name: bool,
}

const SUFFIXES: [(&str, &str); 4] = [(".gz", ""), (".tgz", ".tar"), (".taz", ".tar"), (".z", "")];

fn strip_suffix(name: &str) -> Option<String> {
    for (s, r) in SUFFIXES {
        if let Some(base) = name.strip_suffix(s)
            && !base.is_empty()
            && !base.ends_with('/')
        {
            return Some(larp::format!("{base}{r}"));
        }
    }
    None
}

fn ratio(orig: usize, comp: usize) -> String {
    if orig == 0 {
        return String::from("0.0%");
    }
    let saved = (orig as i64 - comp as i64) * 1000 / orig as i64;
    let sign = if saved < 0 { "-" } else { "" };
    let s = saved.abs();
    larp::format!("{sign}{}.{}%", s / 10, s % 10)
}

fn process(path: Option<&str>, o: &Opts) -> i32 {
    let shown = path.unwrap_or("stdin");
    let data = match path {
        None => io::read_to_end(io::STDIN),
        Some(p) => {
            if fs::is_dir(p) {
                cli::error(dil!(larp::format!("{p}: bir dizin; atlandı" => "{p}: is a directory; skipped")));
                return 1;
            }
            fs::read(p)
        }
    };
    let data = match data {
        Ok(d) => d,
        Err(e) => {
            cli::error(larp::format_args!("{shown}: {e}"));
            return 1;
        }
    };

    if o.list {
        if !deflate::is_gzip(&data) || data.len() < 18 {
            cli::error(dil!(larp::format!("{shown}: gzip biçiminde değil" => "{shown}: not in gzip format")));
            return 1;
        }
        let n = data.len();
        let orig = u32::from_le_bytes([data[n - 4], data[n - 3], data[n - 2], data[n - 1]]) as usize;
        let name = path.map(|p| strip_suffix(p).unwrap_or_else(|| String::from(p))).unwrap_or_default();
        larp::println!("{:>12} {:>12} {:>7} {}", n, orig, ratio(orig, n), name);
        return 0;
    }

    if o.decompress || o.test {
        let out = match deflate::gunzip(&data) {
            Ok(d) => d,
            Err(e) => {
                cli::error(larp::format_args!("{shown}: {e}"));
                return 1;
            }
        };
        if o.test {
            if o.verbose {
                dil!(larp::eprintln!("{shown}: tamam" => "{shown}: OK"));
            }
            return 0;
        }
        let target = match path {
            Some(p) if !o.stdout => match strip_suffix(p) {
                Some(t) => Some(t),
                None => {
                    cli::error(dil!(larp::format!("{p}: bilinmeyen sonek; atlandı" => "{p}: unknown suffix; skipped")));
                    return 1;
                }
            },
            _ => None,
        };
        return finish(path, target, &out, data.len(), out.len(), o, false);
    }

    if path.is_some() && !o.force && !o.stdout && strip_suffix(path.unwrap()).is_some() {
        cli::error(dil!(larp::format!("{shown}: zaten .gz soneki var; atlandı" => "{shown}: already has a .gz suffix; skipped")));
        return 1;
    }
    let (name, mtime) = match path {
        Some(p) if !o.no_name => {
            let m = fs::metadata(p).map(|s| s.mtime as u32).unwrap_or(0);
            (Some(fs::file_name(p)), m)
        }
        _ => (None, if o.no_name { 0 } else { time::unix_time() as u32 }),
    };
    let out = deflate::gzip(&data, o.level, name, mtime);
    let target = match path {
        Some(p) if !o.stdout => Some(larp::format!("{p}.gz")),
        _ => None,
    };
    finish(path, target, &out, data.len(), out.len(), o, true)
}

fn finish(src: Option<&str>, target: Option<String>, out: &[u8], before: usize, after: usize, o: &Opts, compress: bool) -> i32 {
    let shown = src.unwrap_or("stdin");
    match target {
        None => {
            if let Err(e) = io::write_all(io::STDOUT, out) {
                cli::error(dil!(larp::format!("yazılamadı: {e}" => "could not write: {e}")));
                return 1;
            }
        }
        Some(t) => {
            if fs::exists(&t) && !o.force {
                cli::error(dil!(larp::format!("{t}: zaten var; atlandı (üzerine yazmak için -f)" => "{t}: already exists; skipped (use -f to overwrite)")));
                return 1;
            }
            if let Err(e) = fs::write(&t, out) {
                cli::error(larp::format_args!("{t}: {e}"));
                return 1;
            }
            if let Some(s) = src
                && let Ok(st) = fs::metadata(s)
            {
                let _ = fs::set_times(&t, None, Some(st.mtime));
                let _ = larp::users::chmod(&t, st.mode);
                if !o.keep {
                    let _ = fs::remove(s);
                }
            }
            if o.verbose {
                let (orig, comp) = if compress { (before, after) } else { (after, before) };
                dil!(larp::eprintln!("{shown}:\t{} -- {} olarak değiştirildi" => "{shown}:\t{} -- replaced with {}", ratio(orig, comp), t));
            }
        }
    }
    0
}

fn main() -> i32 {
    let prog = env::program_name();
    let mut o = Opts {
        decompress: prog == "gunzip" || prog == "zcat",
        stdout: prog == "zcat",
        keep: false,
        force: false,
        list: false,
        test: false,
        verbose: false,
        level: 6,
        no_name: false,
    };
    let mut files: Vec<&str> = Vec::new();
    let mut only_files = false;
    for &a in &env::args()[1..] {
        if only_files || !a.starts_with('-') || a == "-" {
            files.push(a);
            continue;
        }
        match a {
            "--" => only_files = true,
            "--decompress" | "--uncompress" => o.decompress = true,
            "--stdout" | "--to-stdout" => o.stdout = true,
            "--keep" => o.keep = true,
            "--force" => o.force = true,
            "--list" => o.list = true,
            "--test" => o.test = true,
            "--verbose" => o.verbose = true,
            "--fast" => o.level = 1,
            "--best" => o.level = 9,
            "--no-name" => o.no_name = true,
            "--help" => {
                cli::usage(dil!("[-d] [-c] [-k] [-f] [-t] [-l] [-v] [-1..-9] [dosya...]", "[-d] [-c] [-k] [-f] [-t] [-l] [-v] [-1..-9] [file...]"));
                dil!(larp::println!("Ayrıca: gunzip (= gzip -d), zcat (= gzip -dc)" => "Also: gunzip (= gzip -d), zcat (= gzip -dc)"));
                return 0;
            }
            _ => {
                for c in a[1..].chars() {
                    match c {
                        'd' => o.decompress = true,
                        'c' => o.stdout = true,
                        'k' => o.keep = true,
                        'f' => o.force = true,
                        'l' => o.list = true,
                        't' => o.test = true,
                        'v' => o.verbose = true,
                        'n' => o.no_name = true,
                        'N' => o.no_name = false,
                        'q' => o.verbose = false,
                        'h' => {
                            cli::usage(dil!("[-d] [-c] [-k] [-f] [-t] [-l] [-v] [-1..-9] [dosya...]", "[-d] [-c] [-k] [-f] [-t] [-l] [-v] [-1..-9] [file...]"));
                            return 0;
                        }
                        d @ '0'..='9' => o.level = d as u32 - '0' as u32,
                        _ => cli::fail(dil!(larp::format!("-{c}: bilinmeyen seçenek" => "-{c}: unknown option"))),
                    }
                }
            }
        }
    }
    if o.list {
        larp::println!("{:>12} {:>12} {:>7} {}", dil!("sıkışık", "compressed"), dil!("özgün", "original"), dil!("oran", "ratio"), dil!("ad", "name"));
    }
    if files.is_empty() {
        if !o.decompress && !o.test && !o.list && larp::tty::is_tty(io::STDOUT) && !o.force {
            cli::fail(dil!("sıkıştırılmış veri uçbirime yazılmaz (-f ile zorlayın)", "compressed data is not written to a terminal (force with -f)"));
        }
        return process(None, &o);
    }
    let mut status = 0;
    for f in files {
        let r = if f == "-" { process(None, &o) } else { process(Some(f), &o) };
        status = status.max(r);
    }
    status
}
