//! İki dosya kümesinin farkı: değişen yollar, yeniden adlandırma ve yama metni.

use super::object::{Id, Kind, Res, mode};
use super::os;
use super::repo::{Repo, join};
use super::ui::{Out, quote};
use crate::linediff::{self, Change};
use alloc::borrow::Cow;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub type Files = BTreeMap<String, (u32, Id)>;

/// Değişikliğin bir yanı. Kimliği sıfır olan içerik çalışma ağacındadır.
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub path: String,
    pub mode: u32,
    pub id: Id,
}

#[derive(Clone, Debug)]
pub struct Delta {
    pub old: Option<Side>,
    pub new: Option<Side>,
    /// Benzerlik yüzdesi (yalnızca yeniden adlandırmada)
    pub score: Option<u32>,
}

impl Delta {
    pub fn path(&self) -> &str {
        self.new.as_ref().or(self.old.as_ref()).map_or("", |s| &s.path)
    }

    /// `A` `D` `M` `R` `T`
    pub fn letter(&self) -> char {
        match (&self.old, &self.new) {
            (None, _) => 'A',
            (_, None) => 'D',
            _ if self.score.is_some() => 'R',
            (Some(a), Some(b)) if a.mode & 0o170000 != b.mode & 0o170000 => 'T',
            _ => 'M',
        }
    }
}

pub fn compare(a: &Files, b: &Files) -> Vec<Delta> {
    let mut out = Vec::new();
    let side = |p: &str, e: Option<&(u32, Id)>| e.map(|e| Side { path: p.into(), mode: e.0, id: e.1 });
    let names: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    for p in names {
        let (x, y) = (a.get(p), b.get(p));
        if x != y {
            out.push(Delta { old: side(p, x), new: side(p, y), score: None });
        }
    }
    out
}

pub fn load(repo: &Repo, s: &Side) -> Res<Vec<u8>> {
    if s.mode == mode::COMMIT {
        return Ok(format!("Subproject commit {}\n", s.id).into_bytes());
    }
    if s.id.is_zero() {
        let p = join(repo.work()?, &s.path);
        return if s.mode == mode::LINK { os::read_link(&p).map(String::into_bytes) } else { os::read(&p) };
    }
    Ok(repo.read_as(&s.id, Kind::Blob)?.to_vec())
}

pub fn is_binary(d: &[u8]) -> bool {
    d[..d.len().min(8000)].contains(&0)
}

/// İçeriğin parçaları (satır ya da en çok 64 bayt) ve toplam boyları
fn pieces(d: &[u8]) -> BTreeMap<u64, usize> {
    let mut m: BTreeMap<u64, usize> = BTreeMap::new();
    let mut i = 0;
    while i < d.len() {
        let end = d[i..].iter().take(64).position(|b| *b == b'\n').map_or((i + 64).min(d.len()), |n| i + n + 1);
        let h = d[i..end].iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3));
        *m.entry(h).or_default() += end - i;
        i = end;
    }
    m
}

fn similarity(a: &(BTreeMap<u64, usize>, usize), b: &(BTreeMap<u64, usize>, usize)) -> u32 {
    let copied: usize = a.0.iter().filter_map(|(h, n)| b.0.get(h).map(|m| *n.min(m))).sum();
    (copied * 100 / a.1.max(b.1).max(1)) as u32
}

/// Silinip eklenen benzer dosyaları yeniden adlandırma olarak eşler.
pub fn find_renames(repo: &Repo, l: &mut Vec<Delta>) {
    let gone: Vec<usize> = (0..l.len()).filter(|&i| l[i].new.is_none() && l[i].old.as_ref().is_some_and(|s| s.mode != mode::COMMIT)).collect();
    let came: Vec<usize> = (0..l.len()).filter(|&i| l[i].old.is_none() && l[i].new.as_ref().is_some_and(|s| s.mode != mode::COMMIT)).collect();
    if gone.is_empty() || came.is_empty() {
        return;
    }
    let name = |s: &Option<Side>| s.as_ref().map(|s| s.path.rsplit('/').next().unwrap_or("").to_string());
    let id = |s: &Option<Side>| -> Option<(u32, Id)> {
        let s = s.as_ref()?;
        let id = if s.id.is_zero() { Id::of(Kind::Blob, &load(repo, s).ok()?) } else { s.id };
        Some((s.mode & 0o170000, id))
    };
    let (gi, ci): (Vec<_>, Vec<_>) = (gone.iter().map(|&g| id(&l[g].old)).collect(), came.iter().map(|&c| id(&l[c].new)).collect());
    // (puan, ad aynı mı, silinen, eklenen)
    let mut pairs: Vec<(u32, bool, usize, usize)> = Vec::new();
    let empty = Id::of(Kind::Blob, b"");
    for (g, a) in gone.iter().zip(&gi) {
        for (c, b) in came.iter().zip(&ci) {
            if a.is_some() && a == b && a.unwrap().1 != empty {
                pairs.push((100, name(&l[*g].old) == name(&l[*c].new), *g, *c));
            }
        }
    }
    let mut used = BTreeSet::new();
    let mut found = Vec::new();
    let mut choose = |pairs: &mut Vec<(u32, bool, usize, usize)>, used: &mut BTreeSet<usize>| {
        pairs.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)).then((a.2, a.3).cmp(&(b.2, b.3))));
        for (s, _, g, c) in pairs.drain(..) {
            if !used.contains(&g) && !used.contains(&c) {
                used.extend([g, c]);
                found.push((g, c, s));
            }
        }
    };
    choose(&mut pairs, &mut used);
    let (gone, came): (Vec<usize>, Vec<usize>) = (gone.into_iter().filter(|g| !used.contains(g)).collect(), came.into_iter().filter(|c| !used.contains(c)).collect());
    if gone.len() * came.len() <= 200_000 {
        let prepare = |s: &Option<Side>| -> Option<(BTreeMap<u64, usize>, usize)> {
            let s = s.as_ref().filter(|s| s.mode != mode::LINK)?;
            let d = load(repo, s).ok().filter(|d| !d.is_empty() && d.len() < 8 << 20)?;
            Some((pieces(&d), d.len()))
        };
        let a: Vec<_> = gone.iter().map(|&g| prepare(&l[g].old)).collect();
        let b: Vec<_> = came.iter().map(|&c| prepare(&l[c].new)).collect();
        for (g, x) in gone.iter().zip(&a) {
            for (c, y) in came.iter().zip(&b) {
                if let (Some(x), Some(y)) = (x, y)
                    && x.1.min(y.1) * 2 >= x.1.max(y.1)
                {
                    let s = similarity(x, y);
                    if s >= 50 {
                        pairs.push((s, name(&l[*g].old) == name(&l[*c].new), *g, *c));
                    }
                }
            }
        }
        choose(&mut pairs, &mut used);
    }
    for (g, c, s) in &found {
        l[*c].old = l[*g].old.clone();
        l[*c].score = Some(*s);
    }
    let mut i = 0;
    l.retain(|_| {
        i += 1;
        !found.iter().any(|f| f.0 == i - 1)
    });
}

/// Satırlar, satır sonlarıyla
pub fn split(d: &[u8]) -> Vec<&[u8]> {
    d.split_inclusive(|b| *b == b'\n').collect()
}

pub fn line_changes(a: &[&[u8]], b: &[&[u8]]) -> Vec<Change> {
    let (x, y) = linediff::number(a.iter(), b.iter());
    linediff::tidy(&x, &y, &|i| linediff::indent(a[i]), &|i| linediff::indent(b[i]))
}

/// Boşluklar yok sayılırken karşılaştırılacak metin
fn squash(l: &[u8], all: bool) -> Vec<u8> {
    if all {
        return l.iter().filter(|b| !b.is_ascii_whitespace()).copied().collect();
    }
    let mut v = Vec::new();
    for w in l.split(|b| b.is_ascii_whitespace()).enumerate().filter(|(i, w)| *i == 0 || !w.is_empty()).map(|x| x.1) {
        v.extend_from_slice(w);
        v.push(b' ');
    }
    v
}

#[derive(Clone, Copy, PartialEq)]
pub enum Space {
    Exact,
    /// `-b`
    Amount,
    /// `-w`
    All,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub context: usize,
    pub space: Space,
    /// Sözcük farkı yok; yalnızca yama
    pub full_index: bool,
}

impl Default for Style {
    fn default() -> Style {
        Style { context: 3, space: Space::Exact, full_index: false }
    }
}

fn changes_for(a: &[&[u8]], b: &[&[u8]], s: Space) -> Vec<Change> {
    if s == Space::Exact {
        return line_changes(a, b);
    }
    let key = |v: &[&[u8]]| -> Vec<Vec<u8>> { v.iter().map(|l| squash(l, s == Space::All)).collect() };
    let (ka, kb) = (key(a), key(b));
    let (x, y) = linediff::number(ka.iter(), kb.iter());
    linediff::tidy(&x, &y, &|i| linediff::indent(a[i]), &|i| linediff::indent(b[i]))
}

/// `@@` satırının sonundaki işlev adı
pub fn heading(a: &[&[u8]], before: usize) -> String {
    let start = |l: &&&[u8]| l.first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_' || *c == b'$');
    let Some(l) = a[..before].iter().rev().find(start) else { return String::new() };
    let l = &l[..l.len().min(80)];
    let mut n = l.len();
    while n > 0 && core::str::from_utf8(&l[..n]).is_err() && l.len() - n < 4 {
        n -= 1;
    }
    format!(" {}", String::from_utf8_lossy(&l[..n]).trim_end())
}

fn range(start: usize, len: usize) -> String {
    match len {
        0 => format!("{start},0"),
        1 => format!("{}", start + 1),
        n => format!("{},{n}", start + 1),
    }
}

pub fn hunks(out: &mut Out, a: &[&[u8]], b: &[&[u8]], ch: &[Change], ctx: usize) {
    let mut i = 0;
    while i < ch.len() {
        let mut j = i;
        while j + 1 < ch.len() && ch[j + 1].a0 - ch[j].a1 <= 2 * ctx {
            j += 1;
        }
        let a0 = ch[i].a0.saturating_sub(ctx);
        let a1 = (ch[j].a1 + ctx).min(a.len());
        let b0 = ch[i].b0 - (ch[i].a0 - a0).min(ch[i].b0);
        let b1 = (ch[j].b1 + a1 - ch[j].a1).min(b.len());
        out.paint("36", &format!("@@ -{} +{} @@", range(a0, a1 - a0), range(b0, b1 - b0)));
        out.line(&heading(a, a0));
        let mut at = a0;
        for c in &ch[i..=j] {
            for l in &a[at..c.a0] {
                out.content("", " ", l);
            }
            for l in &a[c.a0..c.a1] {
                out.content("31", "-", l);
            }
            for l in &b[c.b0..c.b1] {
                out.content("32", "+", l);
            }
            at = c.a1;
        }
        for l in &a[at..a1] {
            out.content("", " ", l);
        }
        i = j + 1;
    }
}

/// Boşluk içeren yolun ardından sekme gelir (`patch` yolu ayırabilsin)
fn header_path(p: &str) -> String {
    let q = quote(p);
    if p.contains(' ') { format!("{q}\t") } else { q }
}

pub fn patch(repo: &Repo, out: &mut Out, d: &Delta, s: &Style) -> Res<()> {
    // Türü değişen dosya: silme ve ekleme
    if d.letter() == 'T' {
        patch(repo, out, &Delta { new: None, ..d.clone() }, s)?;
        return patch(repo, out, &Delta { old: None, ..d.clone() }, s);
    }
    let (pa, pb) = (d.old.as_ref().or(d.new.as_ref()).unwrap(), d.new.as_ref().or(d.old.as_ref()).unwrap());
    let body = |x: &Option<Side>| x.as_ref().map(|x| load(repo, x)).transpose().map(Option::unwrap_or_default);
    let (a, b) = (body(&d.old)?, body(&d.new)?);
    let id = |x: &Option<Side>, body: &[u8]| -> Id {
        match x {
            None => Id::ZERO,
            Some(x) if x.id.is_zero() => Id::of(Kind::Blob, body),
            Some(x) => x.id,
        }
    };
    let (ia, ib) = (id(&d.old, &a), id(&d.new, &b));
    let same_mode = d.old.as_ref().map(|x| x.mode) == d.new.as_ref().map(|x| x.mode);
    let binary = is_binary(&a) || is_binary(&b);
    let (la, lb) = if binary { (Vec::new(), Vec::new()) } else { (split(&a), split(&b)) };
    let ch = if binary { Vec::new() } else { changes_for(&la, &lb, s.space) };
    if ch.is_empty() && s.space != Space::Exact && !binary && same_mode && d.score.is_none() {
        return Ok(());
    }
    if ia == ib && same_mode && d.score.is_none() {
        return Ok(());
    }
    let mut head: Vec<String> = alloc::vec![format!("diff --git {} {}", quote(&format!("a/{}", pa.path)), quote(&format!("b/{}", pb.path)))];
    match (&d.old, &d.new) {
        (None, Some(n)) => head.push(format!("new file mode {:06o}", n.mode)),
        (Some(o), None) => head.push(format!("deleted file mode {:06o}", o.mode)),
        (Some(o), Some(n)) if o.mode != n.mode => head.extend([format!("old mode {:06o}", o.mode), format!("new mode {:06o}", n.mode)]),
        _ => {}
    }
    if let Some(p) = d.score {
        head.extend([format!("similarity index {p}%"), format!("rename from {}", quote(&pa.path)), format!("rename to {}", quote(&pb.path))]);
    }
    if ia != ib {
        let short = |i: &Id| {
            if s.full_index {
                i.to_string()
            } else if i.is_zero() {
                "0000000".into()
            } else {
                repo.short(i)
            }
        };
        let tail = if same_mode { format!(" {:06o}", pa.mode) } else { String::new() };
        head.push(format!("index {}..{}{tail}", short(&ia), short(&ib)));
    }
    for h in head {
        out.paint_line("1", &h);
    }
    let name = |x: &Option<Side>, p: &str| x.as_ref().map_or("/dev/null".to_string(), |x| format!("{p}/{}", x.path));
    let (na, nb) = (name(&d.old, "a"), name(&d.new, "b"));
    if binary && ia != ib {
        out.line(&format!("Binary files {} and {} differ", quote(&na), quote(&nb)));
    } else if !ch.is_empty() {
        out.paint_line("1", &format!("--- {}", header_path(&na)));
        out.paint_line("1", &format!("+++ {}", header_path(&nb)));
        hunks(out, &la, &lb, &ch, s.context);
    }
    Ok(())
}

pub struct Count {
    pub name: String,
    pub added: usize,
    pub removed: usize,
    /// İkili dosyanın eski ve yeni boyu
    pub binary: Option<(usize, usize)>,
}

/// `eski => yeni`, ortak kısımları dışarıda: `src/{a => b}/x.rs`
pub fn rename_name(a: &str, b: &str) -> String {
    let same = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let pre = a[..a.floor_char_boundary(same)].rfind('/').map_or(0, |n| n + 1);
    let keep = pre.saturating_sub(1);
    let tail = a[keep.min(a.len())..].bytes().rev().zip(b[keep.min(b.len())..].bytes().rev()).take_while(|(x, y)| x == y).count();
    let from = a.ceil_char_boundary(a.len() - tail);
    let suf = a[from..].find('/').map_or(0, |n| a.len() - from - n);
    if pre == 0 && suf == 0 {
        return format!("{a} => {b}");
    }
    let mid = |s: &str| s.get(pre..s.len() - suf).unwrap_or("").to_string();
    format!("{}{{{} => {}}}{}", &a[..pre], mid(a), mid(b), &a[a.len() - suf..])
}

pub fn count(repo: &Repo, d: &Delta) -> Res<Count> {
    let body = |x: &Option<Side>| x.as_ref().map(|x| load(repo, x)).transpose().map(Option::unwrap_or_default);
    let (a, b) = (body(&d.old)?, body(&d.new)?);
    let name = match (&d.old, &d.new) {
        (Some(o), Some(n)) if d.score.is_some() => rename_name(&o.path, &n.path),
        _ => quote(d.path()),
    };
    if is_binary(&a) || is_binary(&b) {
        return Ok(Count { name, added: 0, removed: 0, binary: Some((a.len(), b.len())) });
    }
    let ch = line_changes(&split(&a), &split(&b));
    Ok(Count { name, added: ch.iter().map(|c| c.b1 - c.b0).sum(), removed: ch.iter().map(|c| c.a1 - c.a0).sum(), binary: None })
}

pub fn total_line(l: &[Count]) -> String {
    let (n, a, r) = (l.len(), l.iter().map(|c| c.added).sum::<usize>(), l.iter().map(|c| c.removed).sum::<usize>());
    if crate::dil::en() {
        let p = |n: usize| if n == 1 { "" } else { "s" };
        let mut s = format!(" {n} file{} changed", p(n));
        if a > 0 || r == 0 {
            s += &format!(", {a} insertion{}(+)", p(a));
        }
        if r > 0 || a == 0 {
            s += &format!(", {r} deletion{}(-)", p(r));
        }
        return s;
    }
    let mut s = format!(" {n} dosya değişti");
    if a > 0 || r == 0 {
        s += &format!(", {a} ekleme(+)");
    }
    if r > 0 || a == 0 {
        s += &format!(", {r} silme(-)");
    }
    s
}

/// ` dosya | 12 ++++---` satırları
pub fn stat(out: &mut Out, l: &[Count], width: usize) {
    let max = l.iter().map(|c| c.added + c.removed).max().unwrap_or(0);
    let wide = |s: &str| s.chars().count();
    let bin = l.iter().filter_map(|c| c.binary).map(|(a, b)| format!("{a} -> {b} bytes").len()).max().unwrap_or(0);
    let digits = max.to_string().len().max(if bin > 0 { 3 } else { 0 });
    let width = width.max(16 + 6 + digits);
    let mut graph = if max + 4 > bin { max } else { bin - 4 };
    let mut name = l.iter().map(|c| wide(&c.name)).max().unwrap_or(0);
    if name + digits + 6 + graph > width {
        if graph > (width * 3 / 8).saturating_sub(digits + 6) {
            graph = (width * 3 / 8).saturating_sub(digits + 6).max(6);
        }
        if name > width - digits - 6 - graph {
            name = width - digits - 6 - graph;
        } else {
            graph = width - digits - 6 - name;
        }
    }
    for c in l {
        let mut n: Cow<str> = Cow::Borrowed(&c.name);
        if wide(&n) > name {
            let tail: String = c.name.chars().skip(wide(&c.name) + 3 - name).collect();
            let cut = tail.find('/').map_or(tail.as_str(), |i| &tail[i..]);
            n = Cow::Owned(format!("...{cut}"));
        }
        out.text(&format!(" {n}{} | ", " ".repeat(name - wide(&n))));
        if let Some((a, b)) = c.binary {
            out.text(&format!("{:>digits$}", "Bin"));
            if (a, b) != (0, 0) {
                out.text(" ");
                out.paint("31", &a.to_string());
                out.text(" -> ");
                out.paint("32", &b.to_string());
                out.text(" bytes");
            }
            out.line("");
            continue;
        }
        let total = c.added + c.removed;
        let (mut a, mut r) = (c.added, c.removed);
        if graph <= max {
            let scale = |n: usize| if n == 0 { 0 } else { 1 + n * (graph - 1) / max };
            let mut t = scale(total);
            if t < 2 && a > 0 && r > 0 {
                t = 2;
            }
            if a < r {
                a = scale(a);
                r = t - a;
            } else {
                r = scale(r);
                a = t - r;
            }
        }
        out.text(&format!("{total:>digits$}{}", if total > 0 { " " } else { "" }));
        if a > 0 {
            out.paint("32", &"+".repeat(a));
        }
        if r > 0 {
            out.paint("31", &"-".repeat(r));
        }
        out.line("");
    }
}

/// ` create mode 100644 x` satırları
pub fn summary(out: &mut Out, l: &[Delta]) {
    for d in l {
        match (&d.old, &d.new) {
            (None, Some(n)) => out.line(&format!(" create mode {:06o} {}", n.mode, quote(&n.path))),
            (Some(o), None) => out.line(&format!(" delete mode {:06o} {}", o.mode, quote(&o.path))),
            (Some(o), Some(n)) => {
                if let Some(s) = d.score {
                    out.line(&format!(" rename {} ({s}%)", rename_name(&o.path, &n.path)));
                }
                if o.mode != n.mode {
                    let name = if d.score.is_some() { String::new() } else { format!(" {}", quote(&n.path)) };
                    out.line(&format!(" mode change {:06o} => {:06o}{name}", o.mode, n.mode));
                }
            }
            _ => {}
        }
    }
}
