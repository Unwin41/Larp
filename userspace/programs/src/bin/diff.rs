//! /bin/diff — iki dosyayı satır satır karşılaştırır (birleşik biçim).
//!
//!   diff [-u] [-U N] [-q] [-r] ESKİ YENİ
//! Myers'ın O(ND) algoritması. Çıkış kodu: 0 aynı, 1 farklı, 2 hata.
//! `-r` ile dizinler özyinelemeli karşılaştırılır.

#![no_std]
#![no_main]

use larp::{String, Vec, cli, fs, println, time};

larp::main!(main);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Keep,
    Del,
    Ins,
}

/// En kısa düzenleme dizisi (Myers)
fn myers(a: &[&str], b: &[&str]) -> Vec<Op> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let off = max as isize;
    let mut v = larp::vec![0isize; 2 * max + 2];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    'outer: for d in 0..=max as isize {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let idx = (k + off) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) { v[idx + 1] } else { v[idx - 1] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                break 'outer;
            }
            k += 2;
        }
    }
    // Geri izle
    let mut ops = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (0..trace.len() as isize).rev() {
        let v = &trace[d as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && v[(k - 1 + off) as usize] < v[(k + 1 + off) as usize]) { k + 1 } else { k - 1 };
        let prev_x = v[(prev_k + off) as usize];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            ops.push(Op::Keep);
            x -= 1;
            y -= 1;
        }
        if d > 0 {
            ops.push(if x == prev_x { Op::Ins } else { Op::Del });
        }
        x = prev_x;
        y = prev_y;
    }
    ops.reverse();
    ops
}

fn lines(data: &str) -> Vec<&str> {
    if data.is_empty() {
        return Vec::new();
    }
    data.strip_suffix('\n').unwrap_or(data).split('\n').collect()
}

fn stamp(path: &str) -> String {
    let t = fs::metadata(path).map(|s| s.mtime).unwrap_or(0);
    let d = time::DateTime::from_unix(t);
    larp::format!("{path}\t{d}")
}

/// Birleşik çıktı; fark varsa true
fn unified(pa: &str, pb: &str, ta: &str, tb: &str, ctx: usize, quiet: bool) -> bool {
    let (a, b) = (lines(ta), lines(tb));
    let ops = myers(&a, &b);
    if ops.iter().all(|&o| o == Op::Keep) && ta.ends_with('\n') == tb.ends_with('\n') {
        return false;
    }
    if quiet {
        println!("{pa} ve {pb} farklı");
        return true;
    }
    println!("--- {}", stamp(pa));
    println!("+++ {}", stamp(pb));
    // Değişiklik kümeleri (hunk): bağlamla birleşen aralıklar
    let changes: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| **o != Op::Keep).map(|(i, _)| i).collect();
    let mut i = 0;
    while i < changes.len() {
        let start = changes[i].saturating_sub(ctx);
        let mut end = (changes[i] + ctx + 1).min(ops.len());
        let mut j = i + 1;
        while j < changes.len() && changes[j] <= end + ctx {
            end = (changes[j] + ctx + 1).min(ops.len());
            j += 1;
        }
        // Konumlar
        let (mut ai, mut bi) = (0usize, 0usize);
        for o in &ops[..start] {
            match o {
                Op::Keep => {
                    ai += 1;
                    bi += 1;
                }
                Op::Del => ai += 1,
                Op::Ins => bi += 1,
            }
        }
        let a_len = ops[start..end].iter().filter(|o| **o != Op::Ins).count();
        let b_len = ops[start..end].iter().filter(|o| **o != Op::Del).count();
        let r = |s: usize, l: usize| if l == 0 { larp::format!("{},0", s) } else if l == 1 { larp::format!("{}", s + 1) } else { larp::format!("{},{}", s + 1, l) };
        println!("\x1b[36m@@ -{} +{} @@\x1b[0m", r(ai, a_len), r(bi, b_len));
        for o in &ops[start..end] {
            match o {
                Op::Keep => {
                    println!(" {}", a[ai]);
                    ai += 1;
                    bi += 1;
                }
                Op::Del => {
                    println!("\x1b[31m-{}\x1b[0m", a[ai]);
                    if ai + 1 == a.len() && !ta.ends_with('\n') {
                        println!("\\ Dosya sonunda satır sonu yok");
                    }
                    ai += 1;
                }
                Op::Ins => {
                    println!("\x1b[32m+{}\x1b[0m", b[bi]);
                    if bi + 1 == b.len() && !tb.ends_with('\n') {
                        println!("\\ Dosya sonunda satır sonu yok");
                    }
                    bi += 1;
                }
            }
        }
        i = j;
    }
    true
}

fn compare(pa: &str, pb: &str, ctx: usize, quiet: bool, recursive: bool) -> i32 {
    match (fs::is_dir(pa), fs::is_dir(pb)) {
        (true, true) if recursive => {
            let names = |p: &str| -> Vec<String> {
                let mut v: Vec<String> = fs::read_dir(p).unwrap_or_default().into_iter().map(|e| e.name).filter(|n| n != "." && n != "..").collect();
                v.sort();
                v
            };
            let (na, nb) = (names(pa), names(pb));
            let mut status = 0;
            for n in &na {
                if !nb.contains(n) {
                    println!("Yalnızca {pa} içinde: {n}");
                    status = 1;
                }
            }
            for n in &nb {
                if !na.contains(n) {
                    println!("Yalnızca {pb} içinde: {n}");
                    status = 1;
                }
            }
            for n in na.iter().filter(|n| nb.contains(n)) {
                status = status.max(compare(&fs::join(pa, n), &fs::join(pb, n), ctx, quiet, true));
            }
            status
        }
        (true, _) | (_, true) if recursive => {
            println!("{pa} ve {pb}: biri dizin, diğeri değil");
            1
        }
        (true, _) | (_, true) => {
            cli::error("dizinler için -r gerekli");
            2
        }
        _ => {
            let (Ok(da), Ok(db)) = (fs::read(pa), fs::read(pb)) else {
                cli::error(larp::format!("{pa} ya da {pb} okunamadı"));
                return 2;
            };
            if da == db {
                return 0;
            }
            let (ta, tb) = (String::from_utf8_lossy(&da), String::from_utf8_lossy(&db));
            if da.contains(&0) || db.contains(&0) {
                println!("İkili dosyalar {pa} ve {pb} farklı");
                return 1;
            }
            if unified(pa, pb, &ta, &tb, ctx, quiet) { 1 } else { 0 }
        }
    }
}

fn main() -> i32 {
    let a = cli::parse("U");
    if a.help_requested() || a.free.len() != 2 {
        cli::usage("diff [-u] [-U N] [-q] [-r] ESKİ YENİ\n  -u    birleşik biçim (öntanımlı)\n  -U N  bağlam satırı (öntanımlı 3)\n  -q    yalnızca farklı olup olmadığını söyle\n  -r    dizinleri özyinelemeli karşılaştır");
        return 2;
    }
    let ctx = a.value('U').and_then(|v| v.parse().ok()).unwrap_or(3);
    compare(a.free[0], a.free[1], ctx, a.has('q'), a.has('r'))
}
