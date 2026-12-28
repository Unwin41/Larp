//! /bin/tar — ustar arşivleri oluşturur, açar ve listeler.
//!
//! `tar -cvf arsiv.tar dizin/`, `tar -czf arsiv.tar.gz dosyalar...`,
//! `tar -xf arsiv.tar [-C hedef]`, `tar -tvf arsiv.tar.gz`.
//! gzip'li arşivler açarken/listelerken kendiliğinden tanınır.
//! Uzun adlar ustar önekiyle ya da GNU `L` kaydıyla yazılır; okumada GNU
//! `L`/`K` ve pax `path`/`linkpath` kayıtları da anlaşılır. Güvenlik için
//! mutlak yollardaki baştaki `/` atılır ve `..` içeren girdiler atlanır.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::abi::FileType;
use larp::deflate;
use larp::{cli, env, fs, io, users};

larp::main!(main);

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Create,
    Extract,
    List,
}

struct Opts {
    verbose: bool,
    gzip: bool,
    keep: bool,
    to_stdout: bool,
    strip: usize,
    exclude: Vec<String>,
}

// ───────────────────────────── Yazma ─────────────────────────────

fn octal(field: &mut [u8], v: u64) {
    let w = field.len() - 1;
    let s = larp::format!("{:0w$o}", v, w = w);
    let b = s.as_bytes();
    if b.len() > w {
        // Sığmıyor: GNU ikili (base-256) biçimi
        field.fill(0);
        field[0] = 0x80;
        let mut x = v;
        for i in (1..field.len()).rev() {
            field[i] = x as u8;
            x >>= 8;
        }
        return;
    }
    field[..w].copy_from_slice(b);
    field[w] = 0;
}

fn put_str(field: &mut [u8], s: &str) {
    let b = s.as_bytes();
    let n = b.len().min(field.len());
    field[..n].copy_from_slice(&b[..n]);
}

fn checksum(h: &mut [u8; 512]) {
    h[148..156].fill(b' ');
    let sum: u32 = h.iter().map(|&b| b as u32).sum();
    let s = larp::format!("{:06o}\0 ", sum);
    h[148..156].copy_from_slice(s.as_bytes());
}

struct Entry<'a> {
    name: &'a str,
    kind: u8,
    mode: u32,
    uid: u32,
    gid: u32,
    size: u64,
    mtime: u64,
    link: &'a str,
}

fn header(out: &mut Vec<u8>, e: &Entry) {
    // Uzun ad: önce ustar önekiyle bölmeyi dene, olmazsa GNU `L` kaydı
    let (mut prefix, mut name) = ("", e.name);
    if e.name.len() > 100 {
        let split = e.name.char_indices().filter(|&(i, c)| c == '/' && i <= 155 && e.name.len() - i - 1 <= 100).map(|(i, _)| i).next();
        match split {
            Some(i) if i > 0 => {
                prefix = &e.name[..i];
                name = &e.name[i + 1..];
            }
            _ => {
                long_record(out, b'L', e.name);
                name = &e.name[..100.min(e.name.len())];
                // Bölünemeyen UTF-8 karakteri kesme
                while !e.name.is_char_boundary(name.len()) {
                    name = &name[..name.len() - 1];
                }
            }
        }
    }
    if e.link.len() > 100 {
        long_record(out, b'K', e.link);
    }
    let mut h = [0u8; 512];
    put_str(&mut h[0..100], name);
    octal(&mut h[100..108], (e.mode & 0o7777) as u64);
    octal(&mut h[108..116], e.uid as u64);
    octal(&mut h[116..124], e.gid as u64);
    octal(&mut h[124..136], e.size);
    octal(&mut h[136..148], e.mtime);
    h[156] = e.kind;
    put_str(&mut h[157..257], e.link);
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    put_str(&mut h[265..297], &users::user_name(e.uid));
    put_str(&mut h[297..329], &users::group_name(e.gid));
    put_str(&mut h[345..500], prefix);
    checksum(&mut h);
    out.extend_from_slice(&h);
}

fn long_record(out: &mut Vec<u8>, kind: u8, text: &str) {
    let mut data = Vec::from(text.as_bytes());
    data.push(0);
    header(
        out,
        &Entry { name: "././@LongLink", kind, mode: 0o644, uid: 0, gid: 0, size: data.len() as u64, mtime: 0, link: "" },
    );
    pad_data(out, &data);
}

fn pad_data(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(data);
    let r = data.len() % 512;
    if r != 0 {
        out.resize(out.len() + 512 - r, 0);
    }
}

fn excluded(path: &str, o: &Opts) -> bool {
    let base = fs::file_name(path);
    o.exclude.iter().any(|p| larp::glob::matches(p, base) || larp::glob::matches(p, path))
}

fn add(out: &mut Vec<u8>, path: &str, arc: &str, o: &Opts, status: &mut i32) {
    if excluded(path, o) {
        return;
    }
    let st = match fs::symlink_metadata(path) {
        Ok(s) => s,
        Err(e) => {
            cli::error(larp::format_args!("{path}: {e}"));
            *status = 2;
            return;
        }
    };
    // Arşivdeki ad: baştaki `/` ve `./` atılır
    let mut name = String::from(arc.trim_start_matches('/'));
    while let Some(r) = name.strip_prefix("./") {
        name = String::from(r);
    }
    if name.is_empty() {
        name = String::from(".");
    }
    let base = Entry { name: "", kind: b'0', mode: st.mode, uid: st.uid, gid: st.gid, size: 0, mtime: st.mtime, link: "" };
    if st.kind == FileType::Directory as u8 {
        let dname = if name.ends_with('/') { name.clone() } else { larp::format!("{name}/") };
        if name != "." {
            header(out, &Entry { name: &dname, kind: b'5', ..base });
            if o.verbose {
                larp::eprintln!("{dname}");
            }
        }
        match fs::read_dir(path) {
            Ok(entries) => {
                for e in entries {
                    if e.name == "." || e.name == ".." {
                        continue;
                    }
                    let child_arc = if name == "." { e.name.clone() } else { larp::format!("{}/{}", name.trim_end_matches('/'), e.name) };
                    add(out, &fs::join(path, &e.name), &child_arc, o, status);
                }
            }
            Err(e) => {
                cli::error(larp::format_args!("{path}: {e}"));
                *status = 2;
            }
        }
    } else if st.kind == FileType::Symlink as u8 {
        let target = fs::read_link(path).unwrap_or_default();
        header(out, &Entry { name: &name, kind: b'2', link: &target, ..base });
        if o.verbose {
            larp::eprintln!("{name} -> {target}");
        }
    } else if st.kind == FileType::File as u8 {
        match fs::read(path) {
            Ok(data) => {
                header(out, &Entry { name: &name, size: data.len() as u64, ..base });
                pad_data(out, &data);
                if o.verbose {
                    larp::eprintln!("{name}");
                }
            }
            Err(e) => {
                cli::error(larp::format_args!("{path}: {e}"));
                *status = 2;
            }
        }
    } else {
        cli::error(dil!(larp::format!("{path}: özel dosya; atlandı" => "{path}: special file; skipped")));
    }
}

// ───────────────────────────── Okuma ─────────────────────────────

fn parse_num(f: &[u8]) -> Option<u64> {
    if f.first().is_some_and(|&b| b & 0x80 != 0) {
        let mut v: u64 = (f[0] & 0x7f) as u64;
        for &b in &f[1..] {
            v = (v << 8) | b as u64;
        }
        return Some(v);
    }
    let s: &[u8] = &f[..f.iter().position(|&b| b == 0).unwrap_or(f.len())];
    let s = core::str::from_utf8(s).ok()?.trim();
    if s.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(s, 8).ok()
}

fn cstr(f: &[u8]) -> String {
    String::from_utf8_lossy(&f[..f.iter().position(|&b| b == 0).unwrap_or(f.len())]).into_owned()
}

struct Member {
    name: String,
    link: String,
    kind: u8,
    mode: u32,
    uid: u32,
    gid: u32,
    uname: String,
    gname: String,
    mtime: u64,
    data_off: usize,
    size: usize,
}

/// Arşivi üyelerine ayırır; uzun ad/pax kayıtları sonraki üyeye uygulanır.
fn members(data: &[u8]) -> Result<Vec<Member>, String> {
    let mut out = Vec::new();
    let mut p = 0;
    let (mut long_name, mut long_link): (Option<String>, Option<String>) = (None, None);
    while p + 512 <= data.len() {
        let h = &data[p..p + 512];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        let stored: u32 = parse_num(&h[148..156]).ok_or(dil!("bozuk sağlama alanı", "corrupt checksum field"))? as u32;
        let sum: u32 = h.iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { b' ' as u32 } else { b as u32 }).sum();
        if sum != stored {
            return Err(dil!(larp::format!("{p}. baytta başlık sağlaması tutmuyor (tar arşivi değil mi?)" => "header checksum mismatch at byte {p} (not a tar archive?)")));
        }
        let size = parse_num(&h[124..136]).ok_or(dil!("bozuk boyut", "corrupt size"))? as usize;
        let kind = h[156];
        let data_off = p + 512;
        let next = data_off + size.div_ceil(512) * 512;
        if data_off + size > data.len() {
            return Err(String::from(dil!("arşiv yarıda kesilmiş", "the archive is truncated")));
        }
        let body = &data[data_off..data_off + size];
        match kind {
            b'L' => long_name = Some(cstr(body)),
            b'K' => long_link = Some(cstr(body)),
            b'x' => {
                // pax: "uzunluk anahtar=değer\n"
                let text = String::from_utf8_lossy(body);
                for rec in text.split('\n') {
                    if let Some((_, kv)) = rec.split_once(' ')
                        && let Some((k, v)) = kv.split_once('=')
                    {
                        match k {
                            "path" => long_name = Some(String::from(v)),
                            "linkpath" => long_link = Some(String::from(v)),
                            _ => {}
                        }
                    }
                }
            }
            b'g' => {}
            _ => {
                let mut name = cstr(&h[0..100]);
                if &h[257..262] == b"ustar" {
                    let prefix = cstr(&h[345..500]);
                    if !prefix.is_empty() {
                        name = larp::format!("{prefix}/{name}");
                    }
                }
                out.push(Member {
                    name: long_name.take().unwrap_or(name),
                    link: long_link.take().unwrap_or_else(|| cstr(&h[157..257])),
                    kind: if kind == 0 { b'0' } else { kind },
                    mode: parse_num(&h[100..108]).unwrap_or(0o644) as u32,
                    uid: parse_num(&h[108..116]).unwrap_or(0) as u32,
                    gid: parse_num(&h[116..124]).unwrap_or(0) as u32,
                    uname: cstr(&h[265..297]),
                    gname: cstr(&h[297..329]),
                    mtime: parse_num(&h[136..148]).unwrap_or(0),
                    data_off,
                    size,
                });
            }
        }
        p = next;
    }
    Ok(out)
}

fn mode_string(kind: u8, mode: u32) -> String {
    let mut s = String::from(match kind {
        b'5' => 'd',
        b'2' => 'l',
        b'1' => 'h',
        _ => '-',
    });
    for (i, c) in "rwxrwxrwx".chars().enumerate() {
        s.push(if mode & (0o400 >> i) != 0 { c } else { '-' });
    }
    s
}

/// Güvenli hedef yol: baştaki `/` atılır, `..` bileşeni varsa reddedilir.
fn safe_path(name: &str, strip: usize) -> Option<String> {
    let parts: Vec<&str> = name.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.contains(&"..") || parts.len() <= strip {
        return None;
    }
    Some(parts[strip..].join("/"))
}

fn extract(data: &[u8], list: &[Member], filters: &[&str], o: &Opts, mode: Mode) -> i32 {
    let mut status = 0;
    let root = users::is_root();
    let mut dirs: Vec<(String, u32, u64)> = Vec::new();
    let mut matched = alloc::vec![false; filters.len()];
    for m in list {
        if !filters.is_empty() {
            let name = m.name.trim_end_matches('/');
            let hit = filters.iter().position(|f| {
                let f = f.trim_end_matches('/');
                name == f || name.starts_with(&larp::format!("{f}/")) || larp::glob::matches(f, name)
            });
            match hit {
                Some(i) => matched[i] = true,
                None => continue,
            }
        }
        if excluded(&m.name, o) {
            continue;
        }
        if mode == Mode::List {
            if o.verbose {
                let owner = if m.uname.is_empty() { larp::format!("{}/{}", m.uid, m.gid) } else { larp::format!("{}/{}", m.uname, m.gname) };
                let when = larp::time::DateTime::from_unix_local(m.mtime);
                let mut line = larp::format!(
                    "{} {:<12} {:>9} {:04}-{:02}-{:02} {:02}:{:02} {}",
                    mode_string(m.kind, m.mode),
                    owner,
                    m.size,
                    when.year,
                    when.month,
                    when.day,
                    when.hour,
                    when.minute,
                    m.name
                );
                match m.kind {
                    b'2' => line.push_str(&larp::format!(" -> {}", m.link)),
                    b'1' => line.push_str(&dil!(larp::format!(" bağlantı: {}" => " link: {}", m.link))),
                    _ => {}
                }
                larp::println!("{line}");
            } else {
                larp::println!("{}", m.name);
            }
            continue;
        }
        let body = &data[m.data_off..m.data_off + m.size];
        if o.to_stdout {
            if m.kind == b'0' || m.kind == b'7' {
                let _ = io::write_all(io::STDOUT, body);
            }
            continue;
        }
        let Some(path) = safe_path(&m.name, o.strip) else {
            if o.strip == 0 || m.name.split('/').any(|p| p == "..") {
                cli::error(dil!(larp::format!("{}: güvensiz yol; atlandı" => "{}: unsafe path; skipped", m.name)));
                status = 2;
            }
            continue;
        };
        if o.verbose {
            larp::println!("{path}");
        }
        if let Some(parent) = path.rsplit_once('/').map(|(p, _)| p) {
            let _ = fs::create_dir_all(parent);
        }
        let r = match m.kind {
            b'5' => {
                let r = if fs::is_dir(&path) { Ok(()) } else { fs::create_dir_all(&path) };
                dirs.push((path.clone(), m.mode, m.mtime));
                r
            }
            b'2' => {
                if fs::symlink_metadata(&path).is_ok() {
                    let _ = fs::remove(&path);
                }
                fs::symlink(&m.link, &path)
            }
            b'1' => {
                let target = safe_path(&m.link, o.strip).unwrap_or_default();
                if fs::exists(&path) {
                    let _ = fs::remove(&path);
                }
                fs::hard_link(&target, &path).or_else(|_| fs::read(&target).and_then(|d| fs::write(&path, &d)))
            }
            b'0' | b'7' => {
                if o.keep && fs::exists(&path) {
                    dil!(larp::eprintln!("tar: {path}: zaten var; atlandı" => "tar: {path}: already exists; skipped"));
                    continue;
                }
                if fs::symlink_metadata(&path).is_ok_and(|s| s.kind == FileType::Symlink as u8) {
                    let _ = fs::remove(&path);
                }
                fs::write(&path, body)
            }
            k => {
                cli::error(dil!(larp::format!("{}: desteklenmeyen tür `{}`; atlandı" => "{}: unsupported type `{}`; skipped", m.name, k as char)));
                continue;
            }
        };
        if let Err(e) = r {
            cli::error(larp::format_args!("{path}: {e}"));
            status = 2;
            continue;
        }
        if m.kind == b'0' || m.kind == b'7' {
            let _ = users::chmod(&path, m.mode & 0o7777);
            let _ = fs::set_times(&path, None, Some(m.mtime));
            if root {
                let _ = users::chown(&path, Some(m.uid), Some(m.gid));
            }
        }
    }
    // Dizin izin ve zamanları en sonda (içine yazıldıktan sonra)
    for (d, mode, mtime) in dirs.iter().rev() {
        let _ = users::chmod(d, mode & 0o7777);
        let _ = fs::set_times(d, None, Some(*mtime));
    }
    for (i, f) in filters.iter().enumerate() {
        if !matched[i] {
            cli::error(dil!(larp::format!("{f}: arşivde yok" => "{f}: not in the archive")));
            status = 2;
        }
    }
    status
}

fn usage() -> &'static str {
    dil!("-c|-x|-t [-v] [-z] [-f arşiv] [-C dizin] [-k] [-O] [--strip-components=N] [--exclude=desen] [dosya...]", "-c|-x|-t [-v] [-z] [-f archive] [-C directory] [-k] [-O] [--strip-components=N] [--exclude=pattern] [file...]")
}

fn main() -> i32 {
    let all = env::args();
    let mut mode: Option<Mode> = None;
    let mut o = Opts { verbose: false, gzip: false, keep: false, to_stdout: false, strip: 0, exclude: Vec::new() };
    let mut file: Option<&str> = None;
    let mut dir: Option<&str> = None;
    let mut rest: Vec<&str> = Vec::new();
    let mut i = 1;
    let set_mode = |m: Mode, mode: &mut Option<Mode>| {
        if mode.is_some_and(|x| x != m) {
            cli::fail(dil!("-c, -x ve -t birlikte kullanılamaz", "-c, -x and -t cannot be combined"));
        }
        *mode = Some(m);
    };
    while i < all.len() {
        let a = all[i];
        i += 1;
        if let Some(long) = a.strip_prefix("--") {
            let (k, v) = long.split_once('=').map(|(k, v)| (k, Some(v))).unwrap_or((long, None));
            match k {
                "" => {
                    rest.extend(&all[i..]);
                    break;
                }
                "create" => set_mode(Mode::Create, &mut mode),
                "extract" | "get" => set_mode(Mode::Extract, &mut mode),
                "list" => set_mode(Mode::List, &mut mode),
                "verbose" => o.verbose = true,
                "gzip" | "gunzip" => o.gzip = true,
                "keep-old-files" => o.keep = true,
                "to-stdout" => o.to_stdout = true,
                "file" => file = v,
                "directory" => dir = v,
                "strip-components" => {
                    o.strip = v.and_then(|v| v.parse().ok()).unwrap_or_else(|| cli::fail(dil!("--strip-components=N bekleniyordu", "expected --strip-components=N")))
                }
                "exclude" => o.exclude.push(String::from(v.unwrap_or_else(|| cli::fail(dil!("--exclude=desen bekleniyordu", "expected --exclude=pattern"))))),
                "help" => {
                    cli::usage(usage());
                    dil!(larp::println!("Örnekler: tar -czf yedek.tar.gz belgeler/  ·  tar -xf yedek.tar.gz -C /tmp  ·  tar -tvf yedek.tar" => "Examples: tar -czf backup.tar.gz documents/  ·  tar -xf backup.tar.gz -C /tmp  ·  tar -tvf backup.tar"));
                    return 0;
                }
                _ => cli::fail(dil!(larp::format!("--{k}: bilinmeyen seçenek" => "--{k}: unknown option"))),
            }
            continue;
        }
        // İlk argüman tiresiz de olabilir: `tar xzf a.tgz`
        let flags = if let Some(f) = a.strip_prefix('-') {
            f
        } else if i == 2 && mode.is_none() {
            a
        } else {
            rest.push(a);
            continue;
        };
        for c in flags.chars() {
            match c {
                'c' => set_mode(Mode::Create, &mut mode),
                'x' => set_mode(Mode::Extract, &mut mode),
                't' => set_mode(Mode::List, &mut mode),
                'v' => o.verbose = true,
                'z' => o.gzip = true,
                'k' => o.keep = true,
                'O' => o.to_stdout = true,
                'p' => {}
                'f' | 'C' => {
                    let v = *all.get(i).unwrap_or_else(|| cli::fail(dil!(larp::format!("-{c} bir değer ister" => "-{c} requires a value"))));
                    i += 1;
                    if c == 'f' { file = Some(v) } else { dir = Some(v) }
                }
                'h' => {
                    cli::usage(usage());
                    return 0;
                }
                _ => cli::fail(dil!(larp::format!("-{c}: bilinmeyen seçenek" => "-{c}: unknown option"))),
            }
        }
    }
    let Some(mode) = mode else {
        cli::usage(usage());
        return 2;
    };
    let file = file.filter(|f| *f != "-");

    if mode == Mode::Create {
        if rest.is_empty() {
            cli::fail(dil!("arşivlenecek dosya verilmedi (boş arşiv oluşturulmaz)", "no files to archive (an empty archive is not created)"));
        }
        if file.is_none() && larp::tty::is_tty(io::STDOUT) {
            cli::fail(dil!("arşiv uçbirime yazılmaz (-f arşiv kullanın)", "the archive is not written to a terminal (use -f archive)"));
        }
        let gz = o.gzip || file.is_some_and(|f| f.ends_with(".gz") || f.ends_with(".tgz"));
        let mut out = Vec::new();
        let mut status = 0;
        for p in &rest {
            let src = match dir {
                Some(d) if !p.starts_with('/') => fs::join(d, p),
                _ => String::from(*p),
            };
            add(&mut out, &src, p, &o, &mut status);
        }
        out.resize(out.len() + 1024, 0); // iki boş kayıt
        // Kayıt boyutu: 10 KiB'ın katı (geleneksel blok)
        let r = out.len() % 10240;
        if r != 0 {
            out.resize(out.len() + 10240 - r, 0);
        }
        let bytes = if gz { deflate::gzip(&out, 6, None, larp::time::unix_time() as u32) } else { out };
        let w = match file {
            Some(f) => fs::write(f, &bytes),
            None => io::write_all(io::STDOUT, &bytes),
        };
        if let Err(e) = w {
            cli::fail(larp::format_args!("{}: {e}", file.unwrap_or("stdout")));
        }
        return status;
    }

    let raw = match file {
        Some(f) => fs::read(f),
        None => io::read_to_end(io::STDIN),
    };
    let raw = raw.unwrap_or_else(|e| cli::fail(larp::format_args!("{}: {e}", file.unwrap_or("stdin"))));
    let data = if deflate::is_gzip(&raw) {
        deflate::gunzip(&raw).unwrap_or_else(|e| cli::fail(larp::format_args!("{}: {e}", file.unwrap_or("stdin"))))
    } else {
        if o.gzip {
            cli::fail(dil!(larp::format!("{}: gzip biçiminde değil" => "{}: not in gzip format", file.unwrap_or("stdin"))));
        }
        raw
    };
    let list = members(&data).unwrap_or_else(|e| cli::fail(larp::format_args!("{}: {e}", file.unwrap_or("stdin"))));
    if let Some(d) = dir
        && mode == Mode::Extract
    {
        if let Err(e) = larp::env::set_current_dir(d) {
            cli::fail(larp::format_args!("{d}: {e}"));
        }
    }
    let status = extract(&data, &list, &rest, &o, mode);
    io::flush();
    status
}
