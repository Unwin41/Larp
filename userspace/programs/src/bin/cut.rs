//! /bin/cut — satırlardan alan ya da karakter seçer.
//!
//! `cut -f 1,3-5 -d :`, `cut -c 1-10`, `cut -b 3-`. `-s`: ayraç içermeyen
//! satırları atla; `--output-delimiter=X`.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::{cli, fs, io, println};

larp::main!(main);

/// Seçim listesi: (başlangıç, bitiş) 1'den başlayan kapalı aralıklar.
fn parse_list(s: &str) -> Result<Vec<(usize, usize)>, String> {
    let mut out = Vec::new();
    for part in s.split(',') {
        let bad = || dil!(larp::format!("{part}: geçersiz aralık" => "{part}: invalid range"));
        let (lo, hi) = match part.split_once('-') {
            Some(("", "")) => return Err(bad()),
            Some(("", h)) => (1, h.parse().map_err(|_| bad())?),
            Some((l, "")) => (l.parse().map_err(|_| bad())?, usize::MAX),
            Some((l, h)) => (l.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?),
            None => {
                let n = part.parse().map_err(|_| bad())?;
                (n, n)
            }
        };
        if lo == 0 || hi < lo {
            return Err(dil!(larp::format!("{part}: konumlar 1'den başlar" => "{part}: positions start at 1")));
        }
        out.push((lo, hi));
    }
    Ok(out)
}

fn selected(list: &[(usize, usize)], i: usize) -> bool {
    list.iter().any(|&(lo, hi)| lo <= i && i <= hi)
}

fn main() -> i32 {
    let a = cli::parse("fcbd");
    if a.help_requested() {
        cli::usage(dil!("-f LİSTE [-d AYRAÇ] [-s] | -c LİSTE | -b LİSTE [dosya...]", "-f LIST [-d DELIMITER] [-s] | -c LIST | -b LIST [file...]"));
        dil!(println!("  LİSTE: 1,3 · 2-4 · 3- · -2" => "  LIST: 1,3 · 2-4 · 3- · -2"));
        return 0;
    }
    let (mode, list) = match (a.value('f'), a.value('c'), a.value('b')) {
        (Some(l), None, None) => ('f', l),
        (None, Some(l), None) => ('c', l),
        (None, None, Some(l)) => ('b', l),
        _ => cli::fail(dil!("-f, -c ya da -b seçeneklerinden tam olarak biri gerekli", "exactly one of -f, -c and -b is required")),
    };
    let list = parse_list(list).unwrap_or_else(|e| cli::fail(e));
    let delim = a.value('d').unwrap_or("\t");
    let delim_c = delim.chars().next().unwrap_or('\t');
    if delim.chars().count() != 1 {
        cli::fail(dil!("ayraç tek karakter olmalı", "the delimiter must be a single character"));
    }
    let out_delim: String = env_long(&a).unwrap_or_else(|| String::from(delim_c));
    let only_delimited = a.has('s');
    let inputs: Vec<&str> = if a.free.is_empty() { alloc::vec!["-"] } else { a.free.clone() };
    let mut status = 0;
    for p in inputs {
        let fd = if p == "-" {
            io::STDIN
        } else {
            match fs::File::open(p) {
                Ok(f) => f.into_fd(),
                Err(e) => {
                    cli::error(larp::format_args!("{p}: {e}"));
                    status = 1;
                    continue;
                }
            }
        };
        for line in io::lines(fd) {
            match mode {
                'f' => {
                    if !line.contains(delim_c) {
                        if !only_delimited {
                            println!("{line}");
                        }
                        continue;
                    }
                    let fields: Vec<&str> = line.split(delim_c)
                        .enumerate()
                        .filter(|(i, _)| selected(&list, i + 1))
                        .map(|(_, f)| f)
                        .collect();
                    println!("{}", fields.join(&out_delim));
                }
                'c' => {
                    let s: String = line.chars().enumerate().filter(|(i, _)| selected(&list, i + 1)).map(|(_, c)| c).collect();
                    println!("{s}");
                }
                _ => {
                    let b: Vec<u8> = line.bytes().enumerate().filter(|(i, _)| selected(&list, i + 1)).map(|(_, c)| c).collect();
                    println!("{}", String::from_utf8_lossy(&b));
                }
            }
        }
        if fd != io::STDIN {
            let _ = larp::sys::close(fd);
        }
    }
    status
}

/// `--output-delimiter=X`
fn env_long(_a: &cli::Args) -> Option<String> {
    larp::env::args()
        .iter()
        .find_map(|s| s.strip_prefix("--output-delimiter=").map(String::from))
}
