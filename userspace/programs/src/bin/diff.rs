//! /bin/diff — iki dosyayı (ya da dizini) satır satır karşılaştırır.
//!
//! Karşılaştırma `larp::linediff`tedir (Myers).
//! Çıktı biçimleri: olağan (`3c3,4`), birleşik (`-u`, `-U N`) ve kısa (`-q`).
//! `-r` dizinleri özyinelemeli karşılaştırır; `-N` eksik dosyaları boş sayar.
//! `-i` büyük/küçük harfi, `-w` tüm boşlukları, `-b` boşluk miktarını, `-B`
//! boş satırları yok sayar. Çıkış kodu: 0 aynı, 1 farklı, 2 hata.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::linediff::{self, Change};
use larp::{cli, fs, io};

larp::main!(main);

struct Opts {
    unified: Option<usize>,
    brief: bool,
    recursive: bool,
    new_file: bool,
    icase: bool,
    all_space: bool,
    space_change: bool,
    blank: bool,
    color: bool,
}

struct Text {
    lines: Vec<String>,
    /// Son satırın sonunda `\n` yok
    no_eol: bool,
}

fn split(data: &[u8]) -> Text {
    let s = String::from_utf8_lossy(data);
    let mut lines: Vec<String> = s.split('\n').map(String::from).collect();
    let no_eol = !s.ends_with('\n') && !s.is_empty();
    if !no_eol {
        lines.pop(); // sondaki boş parça
    }
    Text { lines, no_eol }
}

fn normalize(l: &str, o: &Opts) -> String {
    let mut s = String::from(l);
    if o.all_space {
        s = s.chars().filter(|c| !c.is_whitespace()).collect();
    } else if o.space_change {
        let mut t = String::new();
        let mut sp = false;
        for c in s.trim_end().chars() {
            if c.is_whitespace() {
                sp = true;
            } else {
                if sp {
                    t.push(' ');
                }
                sp = false;
                t.push(c);
            }
        }
        s = t;
    }
    if o.icase {
        s = s.to_lowercase();
    }
    s
}

fn diff_lines(a: &Text, b: &Text, o: &Opts) -> Vec<Change> {
    // Sondaki satır sonu eksikliği de farktır.
    let keys = |t: &Text| -> Vec<String> {
        let mut v: Vec<String> = t.lines.iter().map(|l| normalize(l, o)).collect();
        if let Some(l) = v.last_mut().filter(|_| t.no_eol) {
            l.push('\0');
        }
        v
    };
    let (x, y) = linediff::number(keys(a).into_iter(), keys(b).into_iter());
    let mut out = linediff::changes(&x, &y);
    if o.blank {
        out.retain(|c| {
            !(a.lines[c.a0..c.a1].iter().all(|l| l.trim().is_empty()) && b.lines[c.b0..c.b1].iter().all(|l| l.trim().is_empty()))
        });
    }
    out
}

struct Out {
    buf: String,
}

impl Out {
    fn line(&mut self, s: &str) {
        self.buf.push_str(s);
        self.buf.push('\n');
        if self.buf.len() > 32 * 1024 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        let _ = io::write_all(io::STDOUT, self.buf.as_bytes());
        self.buf.clear();
    }
}

fn paint(o: &Opts, code: &str, s: &str) -> String {
    if o.color { larp::format!("\x1b[{code}m{s}\x1b[0m") } else { String::from(s) }
}

fn emit_line(out: &mut Out, o: &Opts, prefix: &str, color: &str, t: &Text, i: usize) {
    let s = larp::format!("{prefix}{}", t.lines[i]);
    out.line(&paint(o, color, &s));
    if t.no_eol && i + 1 == t.lines.len() {
        out.line(dil!("\\ Satır sonu yok (No newline at end of file)", "\\ No newline at end of file"));
    }
}

fn range(a: usize, b: usize) -> String {
    // 1 tabanlı, kapsayıcı
    if b - a <= 1 { larp::format!("{}", a + 1) } else { larp::format!("{},{}", a + 1, b) }
}

fn normal(out: &mut Out, o: &Opts, a: &Text, b: &Text, ch: &[Change]) {
    for c in ch {
        let head = if c.a0 == c.a1 {
            larp::format!("{}a{}", c.a0, range(c.b0, c.b1))
        } else if c.b0 == c.b1 {
            larp::format!("{}d{}", range(c.a0, c.a1), c.b0)
        } else {
            larp::format!("{}c{}", range(c.a0, c.a1), range(c.b0, c.b1))
        };
        out.line(&paint(o, "36", &head));
        for i in c.a0..c.a1 {
            emit_line(out, o, "< ", "31", a, i);
        }
        if c.a0 != c.a1 && c.b0 != c.b1 {
            out.line("---");
        }
        for j in c.b0..c.b1 {
            emit_line(out, o, "> ", "32", b, j);
        }
    }
}

fn hunk_range(start: usize, len: usize) -> String {
    match len {
        0 => larp::format!("{start},0"),
        1 => larp::format!("{}", start + 1),
        n => larp::format!("{},{n}", start + 1),
    }
}

fn unified(out: &mut Out, o: &Opts, ctx: usize, a: &Text, b: &Text, ch: &[Change], na: &str, nb: &str) {
    out.line(&paint(o, "1", &larp::format!("--- {na}")));
    out.line(&paint(o, "1", &larp::format!("+++ {nb}")));
    let mut i = 0;
    while i < ch.len() {
        // Bağlamları birleşen blokları tek parçada topla
        let mut j = i;
        while j + 1 < ch.len() && ch[j + 1].a0 - ch[j].a1 <= 2 * ctx {
            j += 1;
        }
        let a_start = ch[i].a0.saturating_sub(ctx);
        let a_end = (ch[j].a1 + ctx).min(a.lines.len());
        let b_start = ch[i].b0 - (ch[i].a0 - a_start);
        let b_end = ch[j].b1 + (a_end - ch[j].a1);
        out.line(&paint(
            o,
            "36",
            &larp::format!("@@ -{} +{} @@", hunk_range(a_start, a_end - a_start), hunk_range(b_start, b_end - b_start)),
        ));
        let mut ap = a_start;
        for c in &ch[i..=j] {
            while ap < c.a0 {
                emit_line(out, o, " ", "0", a, ap);
                ap += 1;
            }
            for x in c.a0..c.a1 {
                emit_line(out, o, "-", "31", a, x);
            }
            for y in c.b0..c.b1 {
                emit_line(out, o, "+", "32", b, y);
            }
            ap = c.a1;
        }
        while ap < a_end {
            emit_line(out, o, " ", "0", a, ap);
            ap += 1;
        }
        i = j + 1;
    }
}

/// İki dosyayı karşılaştırır: 0 aynı, 1 farklı, 2 hata
fn diff_files(pa: &str, pb: &str, o: &Opts, out: &mut Out) -> i32 {
    let load = |p: &str| -> Option<Vec<u8>> {
        if p == "-" {
            return io::read_to_end(io::STDIN).ok();
        }
        match fs::read(p) {
            Ok(d) => Some(d),
            Err(_) if o.new_file && !fs::exists(p) => Some(Vec::new()),
            Err(e) => {
                cli::error(larp::format_args!("{p}: {e}"));
                None
            }
        }
    };
    let (Some(da), Some(db)) = (load(pa), load(pb)) else { return 2 };
    if da == db {
        return 0;
    }
    if o.brief {
        out.line(&dil!(larp::format!("{pa} ve {pb} dosyaları farklı" => "Files {pa} and {pb} differ")));
        return 1;
    }
    if da.contains(&0) || db.contains(&0) {
        out.line(&dil!(larp::format!("İkili dosyalar {pa} ve {pb} farklı" => "Binary files {pa} and {pb} differ")));
        return 1;
    }
    let (a, b) = (split(&da), split(&db));
    let ch = diff_lines(&a, &b, o);
    if ch.is_empty() {
        return 0;
    }
    match o.unified {
        Some(ctx) => unified(out, o, ctx, &a, &b, &ch, pa, pb),
        None => normal(out, o, &a, &b, &ch),
    }
    1
}

fn diff_dirs(pa: &str, pb: &str, o: &Opts, out: &mut Out) -> i32 {
    let names = |p: &str| -> Vec<(String, bool)> {
        fs::read_dir(p).map(|v| v.into_iter().map(|e| (e.name.clone(), e.is_dir())).collect()).unwrap_or_default()
    };
    let (ea, eb) = (names(pa), names(pb));
    let mut all: Vec<&String> = ea.iter().map(|(n, _)| n).chain(eb.iter().map(|(n, _)| n)).collect();
    all.sort();
    all.dedup();
    let mut status = 0;
    for name in all {
        let a = ea.iter().find(|(n, _)| n == name);
        let b = eb.iter().find(|(n, _)| n == name);
        let (fa, fb) = (fs::join(pa, name), fs::join(pb, name));
        let r = match (a, b) {
            (Some((_, true)), Some((_, true))) => {
                if o.recursive {
                    diff_dirs(&fa, &fb, o, out)
                } else {
                    out.line(&dil!(larp::format!("Ortak alt dizinler: {fa} ve {fb}" => "Common subdirectories: {fa} and {fb}")));
                    0
                }
            }
            (Some((_, false)), Some((_, false))) => {
                let r = diff_files(&fa, &fb, o, out);
                if r == 1 && !o.brief && o.unified.is_none() {
                    // olağan biçimde hangi dosya olduğu belli olsun
                }
                r
            }
            (Some((_, da)), Some((_, _))) => {
                let (d, f) = (dil!("dizin", "directory"), dil!("dosya", "regular file"));
                let (k1, k2) = if *da { (d, f) } else { (f, d) };
                out.line(&dil!(larp::format!("{fa} bir {k1}, {fb} ise bir {k2}" => "{fa} is a {k1} while {fb} is a {k2}")));
                1
            }
            (Some((_, false)), None) if o.new_file => diff_files(&fa, &fb, o, out),
            (None, Some((_, false))) if o.new_file => diff_files(&fa, &fb, o, out),
            (Some(_), None) => {
                out.line(&dil!(larp::format!("Yalnızca {pa} içinde: {name}" => "Only in {pa}: {name}")));
                1
            }
            (None, Some(_)) => {
                out.line(&dil!(larp::format!("Yalnızca {pb} içinde: {name}" => "Only in {pb}: {name}")));
                1
            }
            (None, None) => 0,
        };
        status = status.max(r);
    }
    status
}

fn main() -> i32 {
    let args = cli::parse("U");
    if args.help_requested() || args.free.len() != 2 {
        cli::usage(dil!("[-u | -U N] [-q] [-r] [-N] [-i] [-w] [-b] [-B] [--color] eski yeni", "[-u | -U N] [-q] [-r] [-N] [-i] [-w] [-b] [-B] [--color] old new"));
        return if args.help_requested() { 0 } else { 2 };
    }
    let unified = if let Some(v) = args.value('U') {
        Some(v.parse().unwrap_or_else(|_| cli::fail(dil!(larp::format!("-U: geçersiz sayı: {v}" => "-U: invalid number: {v}")))))
    } else if args.has('u') {
        Some(3)
    } else {
        None
    };
    let o = Opts {
        unified,
        brief: args.has('q') || args.has_long("brief"),
        recursive: args.has('r'),
        new_file: args.has('N'),
        icase: args.has('i'),
        all_space: args.has('w'),
        space_change: args.has('b'),
        blank: args.has('B'),
        color: args.has_long("color"),
    };
    let (mut pa, mut pb) = (String::from(args.free[0]), String::from(args.free[1]));
    let (da, db) = (pa != "-" && fs::is_dir(&pa), pb != "-" && fs::is_dir(&pb));
    let mut out = Out { buf: String::new() };
    let status = match (da, db) {
        (true, true) => diff_dirs(&pa, &pb, &o, &mut out),
        (true, false) => {
            pa = fs::join(&pa, fs::file_name(&pb));
            diff_files(&pa, &pb, &o, &mut out)
        }
        (false, true) => {
            pb = fs::join(&pb, fs::file_name(&pa));
            diff_files(&pa, &pb, &o, &mut out)
        }
        (false, false) => diff_files(&pa, &pb, &o, &mut out),
    };
    out.flush();
    status
}
