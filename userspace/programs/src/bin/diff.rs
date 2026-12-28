//! /bin/diff — iki dosyayı (ya da dizini) satır satır karşılaştırır.
//!
//! Myers'ın O(ND) algoritması, doğrusal bellekli "orta yılan" bölmesiyle.
//! Çıktı biçimleri: olağan (`3c3,4`), birleşik (`-u`, `-U N`) ve kısa (`-q`).
//! `-r` dizinleri özyinelemeli karşılaştırır; `-N` eksik dosyaları boş sayar.
//! `-i` büyük/küçük harfi, `-w` tüm boşlukları, `-b` boşluk miktarını, `-B`
//! boş satırları yok sayar. Çıkış kodu: 0 aynı, 1 farklı, 2 hata.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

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

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

struct Myers<'a> {
    a: &'a [u32],
    b: &'a [u32],
    vf: Vec<isize>,
    vb: Vec<isize>,
    off: isize,
    ops: Vec<Op>,
}

impl Myers<'_> {
    fn middle_snake(&mut self, a0: usize, a1: usize, b0: usize, b1: usize) -> Option<(usize, usize)> {
        let n = (a1 - a0) as isize;
        let m = (b1 - b0) as isize;
        let delta = n - m;
        let odd = delta & 1 != 0;
        let off = self.off;
        let d_max = (n + m + 1) / 2 + 1;
        self.vf[(off + 1) as usize] = 0;
        self.vb[(off + 1) as usize] = 0;
        for d in 0..d_max {
            let mut k = d;
            while k >= -d {
                let i = (off + k) as usize;
                let mut x = if k == -d || (k != d && self.vf[i - 1] < self.vf[i + 1]) { self.vf[i + 1] } else { self.vf[i - 1] + 1 };
                let mut y = x - k;
                let (x0, y0) = (x, y);
                while x < n && y < m && self.a[a0 + x as usize] == self.b[b0 + y as usize] {
                    x += 1;
                    y += 1;
                }
                self.vf[i] = x;
                if odd && (k - delta).abs() <= d - 1 && self.vf[i] + self.vb[(off - (k - delta)) as usize] >= n {
                    return Some((a0 + x0 as usize, b0 + y0 as usize));
                }
                k -= 2;
            }
            let mut k = d;
            while k >= -d {
                let i = (off + k) as usize;
                let mut x = if k == -d || (k != d && self.vb[i - 1] < self.vb[i + 1]) { self.vb[i + 1] } else { self.vb[i - 1] + 1 };
                let mut y = x - k;
                while x < n && y < m && self.a[a0 + (n - x - 1) as usize] == self.b[b0 + (m - y - 1) as usize] {
                    x += 1;
                    y += 1;
                }
                self.vb[i] = x;
                if !odd && (k - delta).abs() <= d && self.vb[i] + self.vf[(off - (k - delta)) as usize] >= n {
                    return Some((a0 + (n - x) as usize, b0 + (m - y) as usize));
                }
                k -= 2;
            }
        }
        None
    }

    fn conquer(&mut self, mut a0: usize, mut a1: usize, mut b0: usize, mut b1: usize) {
        // Ortak önek
        let s = a0;
        while a0 < a1 && b0 < b1 && self.a[a0] == self.b[b0] {
            a0 += 1;
            b0 += 1;
        }
        if a0 > s {
            for k in 0..a0 - s {
                self.ops.push(Op::Equal(s + k, b0 - (a0 - s) + k));
            }
        }
        // Ortak sonek
        let mut suffix = 0;
        while a1 > a0 && b1 > b0 && self.a[a1 - 1] == self.b[b1 - 1] {
            a1 -= 1;
            b1 -= 1;
            suffix += 1;
        }
        if a0 == a1 {
            for j in b0..b1 {
                self.ops.push(Op::Insert(j));
            }
        } else if b0 == b1 {
            for i in a0..a1 {
                self.ops.push(Op::Delete(i));
            }
        } else {
            match self.middle_snake(a0, a1, b0, b1) {
                Some((x, y)) if (x, y) != (a0, b0) && (x, y) != (a1, b1) => {
                    self.conquer(a0, x, b0, y);
                    self.conquer(x, a1, y, b1);
                }
                _ => {
                    for i in a0..a1 {
                        self.ops.push(Op::Delete(i));
                    }
                    for j in b0..b1 {
                        self.ops.push(Op::Insert(j));
                    }
                }
            }
        }
        for k in 0..suffix {
            self.ops.push(Op::Equal(a1 + k, b1 + k));
        }
    }
}

/// Bir değişiklik bloğu: a[a0..a1] yerine b[b0..b1]
#[derive(Clone, Copy)]
struct Change {
    a0: usize,
    a1: usize,
    b0: usize,
    b1: usize,
}

fn diff_lines(a: &Text, b: &Text, o: &Opts) -> Vec<Change> {
    // Satırları kimliklere çevir; sondaki satır sonu eksikliği de farktır.
    let mut ids: BTreeMap<String, u32> = BTreeMap::new();
    let mut intern = |t: &Text| -> Vec<u32> {
        let n = t.lines.len();
        t.lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let mut key = normalize(l, o);
                if t.no_eol && i + 1 == n {
                    key.push('\0');
                }
                let next = ids.len() as u32;
                *ids.entry(key).or_insert(next)
            })
            .collect()
    };
    let ia = intern(a);
    let ib = intern(b);
    let size = ia.len() + ib.len() + 4;
    let mut m = Myers { a: &ia, b: &ib, vf: alloc::vec![0; 2 * size + 2], vb: alloc::vec![0; 2 * size + 2], off: size as isize + 1, ops: Vec::new() };
    m.conquer(0, ia.len(), 0, ib.len());
    // İşlemleri bloklara topla
    let mut out: Vec<Change> = Vec::new();
    let (mut ai, mut bi) = (0, 0);
    let mut cur: Option<Change> = None;
    for op in &m.ops {
        match *op {
            Op::Equal(x, y) => {
                if let Some(c) = cur.take() {
                    out.push(c);
                }
                ai = x + 1;
                bi = y + 1;
            }
            Op::Delete(x) => {
                let c = cur.get_or_insert(Change { a0: x, a1: x, b0: bi, b1: bi });
                c.a1 = x + 1;
                ai = x + 1;
            }
            Op::Insert(y) => {
                let c = cur.get_or_insert(Change { a0: ai, a1: ai, b0: y, b1: y });
                c.b1 = y + 1;
                bi = y + 1;
            }
        }
    }
    if let Some(c) = cur {
        out.push(c);
    }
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
