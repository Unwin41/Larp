//! /bin/ls — dizin içeriğini listeler.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::abi::{FileType, Stat};
use larp::system::Bytes;
use larp::time::DateTime;
use larp::{cli, fs, print, println, tty};

larp::main!(main);

struct Entry {
    name: String,
    stat: Option<Stat>,
    kind: FileType,
    /// Sembolik bağ hedefi (yalnızca -l)
    link: Option<String>,
}

fn kind_char(k: FileType) -> char {
    match k {
        FileType::Directory => 'd',
        FileType::CharDevice => 'c',
        FileType::BlockDevice => 'b',
        FileType::Pipe => 'p',
        FileType::Socket => 's',
        FileType::File => '-',
        FileType::Symlink => 'l',
    }
}

fn colored(e: &Entry, color: bool, in_bin: bool) -> String {
    let suffix = if e.kind == FileType::Directory { "/" } else { "" };
    if !color {
        return larp::format!("{}{suffix}", e.name);
    }
    let code = match e.kind {
        FileType::Directory => "1;34",
        FileType::CharDevice | FileType::BlockDevice => "1;33",
        FileType::Pipe | FileType::Socket => "35",
        FileType::Symlink => "1;36",
        FileType::File if in_bin => "1;32",
        FileType::File => {
            let lower = e.name.to_lowercase();
            if [".txt", ".md", ".conf"].iter().any(|x| lower.ends_with(x)) {
                "0"
            } else if [".tar", ".gz", ".zip", ".img", ".iso"].iter().any(|x| lower.ends_with(x)) {
                "31"
            } else if [".png", ".bmp", ".ppm", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|x| lower.ends_with(x)) {
                "35"
            } else if [".sh", ".lsh"].iter().any(|x| lower.ends_with(x)) {
                "32"
            } else {
                "0"
            }
        }
    };
    larp::format!("\x1b[{code}m{}\x1b[0m{suffix}", e.name)
}

/// "rwxr-sr-t" biçiminde izinler
fn mode_string(m: u32) -> String {
    let mut s = String::new();
    for (i, who) in [(6, 0o4000), (3, 0o2000), (0, 0o1000)] {
        let bits = (m >> i) & 7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        let x = bits & 1 != 0;
        let special = m & who != 0;
        s.push(match (i, special, x) {
            (0, true, true) => 't',
            (0, true, false) => 'T',
            (_, true, true) => 's',
            (_, true, false) => 'S',
            (_, false, true) => 'x',
            _ => '-',
        });
    }
    s
}

fn print_long(entries: &[Entry], human: bool, color: bool, in_bin: bool) {
    // Ad tabloları bir kez okunur.
    let users = larp::users::users();
    let groups = larp::users::groups();
    let uname = |u: u32| users.iter().find(|x| x.uid == u).map(|x| x.name.clone()).unwrap_or_else(|| larp::format!("{u}"));
    let gname = |g: u32| groups.iter().find(|x| x.gid == g).map(|x| x.name.clone()).unwrap_or_else(|| larp::format!("{g}"));
    let owners: Vec<(String, String)> = entries
        .iter()
        .map(|e| e.stat.map(|s| (uname(s.uid), gname(s.gid))).unwrap_or_default())
        .collect();
    let uw = owners.iter().map(|o| o.0.chars().count()).max().unwrap_or(1);
    let gw = owners.iter().map(|o| o.1.chars().count()).max().unwrap_or(1);
    let sizes: Vec<String> = entries
        .iter()
        .map(|e| {
            let s = e.stat.map(|s| s.size).unwrap_or(0);
            if human { larp::format!("{}", Bytes(s)) } else { larp::format!("{s}") }
        })
        .collect();
    let w = sizes.iter().map(|s| s.len()).max().unwrap_or(1);
    for ((e, size), (on, gn)) in entries.iter().zip(sizes).zip(owners) {
        let date = match e.stat {
            Some(s) if s.mtime > 0 => {
                let d = DateTime::from_unix_local(s.mtime);
                larp::format!("{:02}.{:02}.{} {:02}:{:02}", d.day, d.month, d.year, d.hour, d.minute)
            }
            _ => String::from("                "),
        };
        let mode = e.stat.map(|s| mode_string(s.mode)).unwrap_or_else(|| String::from("?????????"));
        let exe = e.kind == FileType::File && e.stat.is_some_and(|s| s.mode & 0o111 != 0);
        let target = e.link.as_ref().map(|t| larp::format!(" -> {t}")).unwrap_or_default();
        println!(
            "{}{mode} {on:<uw$} {gn:<gw$} {size:>w$}  {date}  {}{target}",
            kind_char(e.kind),
            colored(e, color, in_bin || exe)
        );
    }
}

fn print_columns(entries: &[Entry], color: bool, in_bin: bool) {
    if entries.is_empty() {
        return;
    }
    let cols = tty::size().0.max(20);
    let width = entries.iter().map(|e| e.name.chars().count() + (e.kind == FileType::Directory) as usize).max().unwrap_or(1) + 2;
    let per_row = (cols / width).max(1);
    let rows = entries.len().div_ceil(per_row);
    for r in 0..rows {
        for c in 0..per_row {
            let i = c * rows + r;
            let Some(e) = entries.get(i) else { break };
            let w = e.name.chars().count() + (e.kind == FileType::Directory) as usize;
            print!("{}", colored(e, color, in_bin));
            if (c + 1) * rows + r < entries.len() {
                for _ in w..width {
                    print!(" ");
                }
            }
        }
        println!();
    }
}

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        cli::usage(dil!("[-l] [-a] [-d (dizinin kendisi)] [-1] [-H (okunabilir boyut)] [yol...]", "[-l] [-a] [-d (the directory itself)] [-1] [-H (readable sizes)] [path...]"));
        return 0;
    }
    let long = a.has('l');
    let all = a.has('a');
    let human = a.has('H') || a.has('h');
    let is_tty = tty::is_tty(1);
    let one = a.has('1') || !is_tty;
    let color = is_tty;
    let paths: Vec<&str> = if a.free.is_empty() { alloc::vec!["."] } else { a.free.clone() };
    let mut status = 0;

    let mut files: Vec<Entry> = Vec::new();
    let mut dirs: Vec<&str> = Vec::new();
    for p in &paths {
        // -l ile bağın kendisi gösterilir (hedef dizin olsa da).
        if long && fs::is_symlink(p) {
            let st = fs::symlink_metadata(p).ok();
            files.push(Entry {
                name: String::from(*p),
                stat: st,
                kind: FileType::Symlink,
                link: fs::read_link(p).ok(),
            });
            continue;
        }
        match fs::metadata(p) {
            Ok(st) if st.kind == FileType::Directory as u8 && !a.has('d') => dirs.push(p),
            Ok(st) => files.push(Entry {
                name: String::from(*p),
                stat: Some(st),
                kind: FileType::from_u8(st.kind).unwrap_or(FileType::File),
                link: None,
            }),
            Err(e) => {
                cli::error(larp::format_args!("{p}: {e}"));
                status = 1;
            }
        }
    }
    let show = |entries: &[Entry], in_bin: bool| {
        if long {
            print_long(entries, human, color, in_bin);
        } else if one {
            for e in entries {
                println!("{}", colored(e, color, in_bin));
            }
        } else {
            print_columns(entries, color, in_bin);
        }
    };
    show(&files, false);
    let multiple = paths.len() > 1;
    for (i, d) in dirs.iter().enumerate() {
        if multiple {
            if i > 0 || !files.is_empty() {
                println!();
            }
            println!("{d}:");
        }
        let list = match fs::read_dir(d) {
            Ok(l) => l,
            Err(e) => {
                cli::error(larp::format_args!("{d}: {e}"));
                status = 1;
                continue;
            }
        };
        let entries: Vec<Entry> = list
            .into_iter()
            .filter(|e| all || !e.name.starts_with('.'))
            .map(|e| {
                let full = fs::join(d, &e.name);
                let stat = if long { fs::symlink_metadata(&full).ok() } else { None };
                let link = (long && e.kind == FileType::Symlink).then(|| fs::read_link(&full).ok()).flatten();
                Entry { name: e.name, stat, kind: e.kind, link }
            })
            .collect();
        let in_bin = fs::join(&larp::env::current_dir().unwrap_or_default(), d).trim_end_matches(['/', '.']) == "/bin" || *d == "/bin";
        show(&entries, in_bin);
    }
    status
}
