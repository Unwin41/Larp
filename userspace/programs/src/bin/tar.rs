//! /bin/tar — USTAR arşivi oluşturur, açar ve listeler.
//!
//!   tar -c [-z] [-v] -f ARŞİV [-C DİZİN] YOL...
//!   tar -x [-z] [-v] -f ARŞİV [-C DİZİN]
//!   tar -t [-z] [-v] -f ARŞİV
//! `-f -` standart giriş/çıkıştır. Açarken gzip kendiliğinden tanınır.
//! Uzun adlar USTAR önekiyle, sığmazsa GNU "L" kaydıyla yazılır; okurken
//! GNU "L" ve pax "path" kayıtları da anlaşılır. Açarken mutlak yollar ve
//! ".." bileşenleri reddedilir.

#![no_std]
#![no_main]

use larp::{String, Vec, cli, deflate, eprintln, fs, io, println, time};

larp::main!(main);

const BLOCK: usize = 512;

fn octal(field: &mut [u8], v: u64) {
    let w = field.len() - 1;
    let s = larp::format!("{:0w$o}", v, w = w);
    let s = &s.as_bytes()[s.len().saturating_sub(w)..];
    field[..w].copy_from_slice(s);
    field[w] = 0;
}

fn parse_octal(f: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in f {
        match b {
            b'0'..=b'7' => v = v * 8 + (b - b'0') as u64,
            b' ' | 0 if v > 0 => break,
            _ => {}
        }
    }
    v
}

fn cstr(f: &[u8]) -> String {
    let end = f.iter().position(|&b| b == 0).unwrap_or(f.len());
    String::from_utf8_lossy(&f[..end]).into_owned()
}

fn header(name: &str, mode: u32, size: u64, mtime: u64, kind: u8, link: &str) -> [u8; BLOCK] {
    let mut h = [0u8; BLOCK];
    let nb = name.as_bytes();
    if nb.len() <= 100 {
        h[..nb.len()].copy_from_slice(nb);
    } else {
        // önek (155) / ad (100) bölünmesi
        let split = (0..nb.len()).rev().find(|&i| nb[i] == b'/' && i <= 155 && nb.len() - i - 1 <= 100).unwrap_or(0);
        h[345..345 + split].copy_from_slice(&nb[..split]);
        h[..nb.len() - split - 1].copy_from_slice(&nb[split + 1..]);
    }
    octal(&mut h[100..108], (mode & 0o7777) as u64);
    octal(&mut h[108..116], 0);
    octal(&mut h[116..124], 0);
    octal(&mut h[124..136], size);
    octal(&mut h[136..148], mtime);
    h[148..156].fill(b' ');
    h[156] = kind;
    let lb = link.as_bytes();
    h[157..157 + lb.len().min(100)].copy_from_slice(&lb[..lb.len().min(100)]);
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[265..269].copy_from_slice(b"larp");
    h[297..301].copy_from_slice(b"larp");
    let sum: u32 = h.iter().map(|&b| b as u32).sum();
    let s = larp::format!("{:06o}\0 ", sum);
    h[148..156].copy_from_slice(s.as_bytes());
    h
}

fn needs_long(name: &str) -> bool {
    let nb = name.as_bytes();
    nb.len() > 100 && !(0..nb.len()).any(|i| nb[i] == b'/' && i <= 155 && nb.len() - i - 1 <= 100)
}

fn pad(out: &mut Vec<u8>) {
    let r = out.len() % BLOCK;
    if r != 0 {
        out.resize(out.len() + BLOCK - r, 0);
    }
}

fn add(out: &mut Vec<u8>, path: &str, name: &str, verbose: bool) -> bool {
    let Ok(st) = fs::symlink_metadata(path) else {
        cli::error(larp::format!("{path}: bulunamadı"));
        return false;
    };
    let is_link = st.kind == larp::abi::FileType::Symlink as u8;
    let is_dir = st.kind == larp::abi::FileType::Directory as u8;
    let mut name = String::from(name.trim_start_matches('/'));
    if is_dir && !name.ends_with('/') {
        name.push('/');
    }
    let link = if is_link { fs::read_link(path).unwrap_or_default() } else { String::new() };
    for (field, val) in [(b'L', &name), (b'K', &link)] {
        if (field == b'L' && needs_long(val)) || (field == b'K' && val.len() > 100) {
            let mut data = val.clone().into_bytes();
            data.push(0);
            out.extend_from_slice(&header("././@LongLink", 0o644, data.len() as u64, 0, field, ""));
            out.extend_from_slice(&data);
            pad(out);
        }
    }
    if verbose {
        eprintln!("{name}");
    }
    let mut ok = true;
    if is_link {
        out.extend_from_slice(&header(&name, st.mode, 0, st.mtime, b'2', &link));
    } else if is_dir {
        out.extend_from_slice(&header(&name, st.mode, 0, st.mtime, b'5', ""));
        if let Ok(mut entries) = fs::read_dir(path) {
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for e in entries {
                if e.name == "." || e.name == ".." {
                    continue;
                }
                ok &= add(out, &fs::join(path, &e.name), &larp::format!("{name}{}", e.name), verbose);
            }
        }
    } else {
        let data = match fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                cli::error(larp::format!("{path}: {e}"));
                return false;
            }
        };
        out.extend_from_slice(&header(&name, st.mode, data.len() as u64, st.mtime, b'0', ""));
        out.extend_from_slice(&data);
        pad(out);
    }
    ok
}

struct Entry {
    name: String,
    kind: u8,
    mode: u32,
    mtime: u64,
    link: String,
    data_start: usize,
    size: usize,
}

fn entries(ar: &[u8]) -> Result<Vec<Entry>, &'static str> {
    let mut out = Vec::new();
    let mut p = 0;
    let mut long_name: Option<String> = None;
    let mut long_link: Option<String> = None;
    while p + BLOCK <= ar.len() {
        let h = &ar[p..p + BLOCK];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        let stored: u32 = parse_octal(&h[148..156]) as u32;
        let sum: u32 = h.iter().enumerate().map(|(i, &b)| if (148..156).contains(&i) { b' ' as u32 } else { b as u32 }).sum();
        if stored != sum {
            return Err("başlık sağlama toplamı tutmuyor (tar arşivi değil ya da bozuk)");
        }
        let size = parse_octal(&h[124..136]) as usize;
        let data_start = p + BLOCK;
        if data_start + size > ar.len() {
            return Err("arşiv kesilmiş");
        }
        let kind = h[156];
        let data = &ar[data_start..data_start + size];
        p = data_start + size.div_ceil(BLOCK) * BLOCK;
        match kind {
            b'L' => long_name = Some(cstr(data)),
            b'K' => long_link = Some(cstr(data)),
            b'x' => {
                // pax: "uzunluk anahtar=değer\n" kayıtları
                for rec in String::from_utf8_lossy(data).split('\n') {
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
                let mut name = cstr(&h[..100]);
                let prefix = cstr(&h[345..500]);
                if h[257..262] == *b"ustar" && !prefix.is_empty() {
                    name = larp::format!("{prefix}/{name}");
                }
                out.push(Entry {
                    name: long_name.take().unwrap_or(name),
                    kind: if kind == 0 { b'0' } else { kind },
                    mode: parse_octal(&h[100..108]) as u32,
                    mtime: parse_octal(&h[136..148]),
                    link: long_link.take().unwrap_or_else(|| cstr(&h[157..257])),
                    data_start,
                    size,
                });
            }
        }
    }
    Ok(out)
}

/// Açılacak güvenli göreli yol (mutlak ve ".." reddedilir)
fn safe_path(name: &str) -> Option<String> {
    let mut parts = Vec::new();
    for c in name.split('/') {
        match c {
            "" | "." => {}
            ".." => return None,
            c => parts.push(c),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn main() -> i32 {
    let a = cli::parse("fC");
    let mode = ['c', 'x', 't'].into_iter().find(|&m| a.has(m));
    if a.help_requested() || mode.is_none() {
        cli::usage("tar -c|-x|-t [-z] [-v] -f ARŞİV [-C DİZİN] [YOL...]\n  -c  oluştur   -x  aç   -t  listele\n  -z  gzip ile sıkıştır (açarken kendiliğinden tanınır)\n  -v  ayrıntılı   -f  arşiv dosyası (- : standart giriş/çıkış)\n  -C  bu dizinde çalış");
        return if mode.is_none() { 2 } else { 0 };
    }
    let file = a.value('f').unwrap_or("-");
    let verbose = a.has('v');
    let dir = a.value('C');
    match mode.unwrap() {
        'c' => {
            if a.free.is_empty() {
                cli::fail("arşivlenecek yol verilmedi");
            }
            let mut out = Vec::new();
            let mut ok = true;
            for p in &a.free {
                let full = match dir {
                    Some(d) if !p.starts_with('/') => fs::join(d, p),
                    _ => String::from(*p),
                };
                ok &= add(&mut out, &full, p, verbose);
            }
            out.resize(out.len() + 2 * BLOCK, 0);
            let data = if a.has('z') { deflate::gzip(&out, 6, None, time::unix_time() as u32) } else { out };
            let r = if file == "-" { io::write_all(io::STDOUT, &data) } else { fs::write(file, &data) };
            if let Err(e) = r {
                cli::fail(larp::format!("{file}: {e}"));
            }
            if ok { 0 } else { 1 }
        }
        m => {
            let raw = match cli::read_input(if file == "-" { None } else { Some(file) }) {
                Ok(d) => d,
                Err(e) => cli::fail(larp::format!("{file}: {e}")),
            };
            let ar = if raw.starts_with(&[0x1f, 0x8b]) {
                match deflate::gunzip(&raw, 1 << 30) {
                    Ok((d, _)) => d,
                    Err(e) => cli::fail(larp::format!("{file}: {e}")),
                }
            } else {
                raw
            };
            let list = match entries(&ar) {
                Ok(l) => l,
                Err(e) => cli::fail(larp::format!("{file}: {e}")),
            };
            let mut status = 0;
            for e in &list {
                if m == 't' {
                    if verbose {
                        let kind = match e.kind {
                            b'5' => 'd',
                            b'2' => 'l',
                            _ => '-',
                        };
                        let link = if e.kind == b'2' { larp::format!(" -> {}", e.link) } else { String::new() };
                        println!("{kind}{:04o} {:>9} {}{link}", e.mode, e.size, e.name);
                    } else {
                        println!("{}", e.name);
                    }
                    continue;
                }
                let Some(rel) = safe_path(&e.name) else {
                    cli::error(larp::format!("{}: güvensiz yol atlandı", e.name));
                    status = 1;
                    continue;
                };
                let target = match dir {
                    Some(d) => fs::join(d, &rel),
                    None => rel,
                };
                if verbose {
                    eprintln!("{target}");
                }
                if let Some(slash) = target.rfind('/') {
                    let _ = fs::create_dir_all(&target[..slash]);
                }
                let r = match e.kind {
                    b'5' => fs::create_dir_all(&target),
                    b'2' => {
                        let _ = fs::remove(&target);
                        fs::symlink(&e.link, &target)
                    }
                    b'1' => fs::hard_link(&e.link, &target),
                    b'0' | b'7' => fs::write(&target, &ar[e.data_start..e.data_start + e.size]),
                    _ => {
                        cli::error(larp::format!("{}: desteklenmeyen kayıt türü '{}'", e.name, e.kind as char));
                        continue;
                    }
                };
                match r {
                    Ok(()) if e.kind != b'2' => {
                        let _ = larp::users::chmod(&target, e.mode & 0o7777);
                        let _ = fs::set_times(&target, None, Some(e.mtime));
                    }
                    Ok(()) => {}
                    Err(err) => {
                        cli::error(larp::format!("{target}: {err}"));
                        status = 1;
                    }
                }
            }
            status
        }
    }
}
