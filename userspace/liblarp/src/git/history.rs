//! Geçmişin gösterimi: `log`, `show`, `blame` ve fark biçimleri.

use super::combined;
use super::diff::{self, Delta, Style};
use super::ignore::Paths;
use super::merge::tree_of;
use super::object::{Commit, Id, Kind, Person, Res, Tag, civil, zone};
use super::os;
use super::repo::{Repo, Trail};
use super::ui::{Out, quote};
use crate::dil;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Fark nasıl yazılsın
#[derive(Default, Clone)]
pub struct DiffView {
    pub patch: bool,
    pub stat: bool,
    pub shortstat: bool,
    pub numstat: bool,
    pub summary: bool,
    pub name_only: bool,
    pub name_status: bool,
    pub no_renames: bool,
    pub style: Style,
}

impl DiffView {
    pub fn any(&self) -> bool {
        self.patch || self.stat || self.shortstat || self.numstat || self.summary || self.name_only || self.name_status
    }
}

/// Yolları bulup biçimlerine göre yazar.
pub fn write_diff(repo: &Repo, out: &mut Out, l: &[Delta], v: &DiffView) -> Res<()> {
    if l.is_empty() {
        return Ok(());
    }
    if v.name_only || v.name_status {
        for d in l {
            if v.name_only {
                out.line(&quote(d.path()));
            } else if let (Some(s), Some(o)) = (d.score, &d.old) {
                out.line(&format!("R{s:03}\t{}\t{}", quote(&o.path), quote(d.path())));
            } else {
                out.line(&format!("{}\t{}", d.letter(), quote(d.path())));
            }
        }
        return Ok(());
    }
    let mut before = false;
    if v.stat || v.shortstat || v.numstat {
        let mut counts = Vec::new();
        for d in l {
            counts.push(diff::count(repo, d)?);
        }
        if v.numstat {
            for (c, d) in counts.iter().zip(l) {
                let name = match &d.old {
                    Some(o) if d.score.is_some() => diff::rename_name(&o.path, d.path()),
                    _ => quote(d.path()),
                };
                match c.binary {
                    Some(_) => out.line(&format!("-\t-\t{name}")),
                    None => out.line(&format!("{}\t{}\t{name}", c.added, c.removed)),
                }
            }
        }
        if v.stat {
            diff::stat(out, &counts, if out.tty { os::screen().0.clamp(40, 200) } else { 80 });
        }
        if v.stat || v.shortstat {
            out.line(&diff::total_line(&counts));
        }
        before = true;
    }
    if v.summary {
        diff::summary(out, l);
        before = true;
    }
    if v.patch {
        if before {
            out.line("");
        }
        for d in l {
            diff::patch(repo, out, d, &v.style)?;
        }
    }
    Ok(())
}

/// İki ağacın farkı, yeniden adlandırmalarla
pub fn between(repo: &Repo, a: &diff::Files, b: &diff::Files, paths: &Paths, v: &DiffView) -> Vec<Delta> {
    let mut l = diff::compare(a, b);
    l.retain(|d| paths.has(d.path()));
    if !v.no_renames {
        diff::find_renames(repo, &mut l);
    }
    l
}

pub fn commit_changes(repo: &Repo, c: &Commit, paths: &Paths, v: &DiffView) -> Res<Vec<Delta>> {
    Ok(between(repo, &tree_of(repo, c.parents.first())?, &repo.files(&c.tree)?, paths, v))
}

/// "3 gün önce"
pub fn relative(t: i64) -> String {
    let d = os::now() - t;
    if d < 0 {
        return dil!("gelecekte", "in the future").into();
    }
    // Birim değişmeden önce yuvarlanır (git'teki sınırlarla)
    let (n, tr, en) = match d {
        0..90 => (d, "saniye", "second"),
        _ => match (d + 30) / 60 {
            m @ 0..90 => (m, "dakika", "minute"),
            m => match (m + 30) / 60 {
                h @ 0..36 => (h, "saat", "hour"),
                h => match (h + 12) / 24 {
                    d @ 0..14 => (d, "gün", "day"),
                    d @ 14..70 => ((d + 3) / 7, "hafta", "week"),
                    d @ 70..365 => ((d + 15) / 30, "ay", "month"),
                    d => ((d + 183) / 365, "yıl", "year"),
                },
            },
        },
    };
    if crate::dil::en() { format!("{n} {en}{} ago", if n == 1 { "" } else { "s" }) } else { format!("{n} {tr} önce") }
}

pub fn iso(p: &Person, strict: bool) -> String {
    let (y, m, d, _, s) = civil(p.time.saturating_add(p.zone as i64 * 60).clamp(-62_000_000_000, 250_000_000_000));
    let z = zone(p.zone);
    let (t, z) = if strict { ("T", format!("{}:{}", &z[..3], &z[3..])) } else { (" ", format!(" {z}")) };
    format!("{y:04}-{m:02}-{d:02}{t}{:02}:{:02}:{:02}{z}", s / 3600, s / 60 % 60, s % 60)
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Dates {
    #[default]
    Normal,
    Relative,
    Iso,
    Strict,
    Short,
    Unix,
}

impl Dates {
    pub fn parse(s: &str) -> Option<Dates> {
        Some(match s {
            "default" => Dates::Normal,
            "relative" => Dates::Relative,
            "iso" | "iso8601" => Dates::Iso,
            "iso-strict" | "iso8601-strict" => Dates::Strict,
            "short" => Dates::Short,
            "unix" => Dates::Unix,
            _ => return None,
        })
    }

    fn show(self, p: &Person) -> String {
        match self {
            Dates::Normal => p.date(),
            Dates::Relative => relative(p.time),
            Dates::Iso => iso(p, false),
            Dates::Strict => iso(p, true),
            Dates::Short => iso(p, false)[..10].into(),
            Dates::Unix => p.time.to_string(),
        }
    }
}

/// Bir işlemeyi gösteren adlar
pub struct Names(BTreeMap<Id, Vec<(String, &'static str)>>);

impl Names {
    pub fn load(repo: &Repo) -> Names {
        let mut m: BTreeMap<Id, Vec<(String, &'static str)>> = BTreeMap::new();
        let head = repo.head_ref();
        if let Some(h) = repo.head() {
            let label = match head.as_deref().and_then(|h| h.strip_prefix("refs/heads/")) {
                Some(b) => format!("HEAD -> {b}"),
                None => "HEAD".into(),
            };
            m.entry(h).or_default().push((label, "1;36"));
        }
        for c in repo.shallow_ids() {
            m.entry(c).or_default().push((dil!("kesik", "grafted").into(), "1;36"));
        }
        for (n, i) in repo.refs("refs/").into_iter().rev() {
            if Some(&n) == head.as_ref() {
                continue;
            }
            let (label, color) = if let Some(t) = n.strip_prefix("refs/tags/") {
                (format!("tag: {t}"), "1;33")
            } else if let Some(r) = n.strip_prefix("refs/remotes/") {
                (r.into(), "1;31")
            } else if let Some(b) = n.strip_prefix("refs/heads/") {
                (b.into(), "1;32")
            } else {
                (n.clone(), "1;35")
            };
            m.entry(repo.peel(&i, Kind::Commit).unwrap_or(i)).or_default().push((label, color));
        }
        Names(m)
    }

    fn plain(&self, id: &Id) -> String {
        self.0.get(id).map(|l| l.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default()
    }

    fn write(&self, out: &mut Out, id: &Id) {
        let Some(l) = self.0.get(id) else { return };
        out.paint("33", " (");
        for (i, (n, c)) in l.iter().enumerate() {
            if i > 0 {
                out.paint("33", ", ");
            }
            out.paint(c, n);
        }
        out.paint("33", ")");
    }
}

#[derive(Clone, PartialEq, Default)]
pub enum Pretty {
    #[default]
    Medium,
    Oneline,
    Short,
    Full,
    Fuller,
    /// `tformat:` satır sonuyla biter, `format:` araya girer
    Custom {
        text: String,
        ends: bool,
    },
}

impl Pretty {
    pub fn parse(s: &str) -> Option<Pretty> {
        Some(match s {
            "" | "medium" => Pretty::Medium,
            "oneline" => Pretty::Oneline,
            "short" => Pretty::Short,
            "full" => Pretty::Full,
            "fuller" => Pretty::Fuller,
            s => match (s.strip_prefix("format:"), s.strip_prefix("tformat:")) {
                (Some(t), _) => Pretty::Custom { text: t.into(), ends: false },
                (_, Some(t)) => Pretty::Custom { text: t.into(), ends: true },
                _ if s.contains('%') => Pretty::Custom { text: s.into(), ends: true },
                _ => return None,
            },
        })
    }
}

#[derive(Default)]
pub struct LogView {
    pub pretty: Pretty,
    pub abbrev: bool,
    pub dates: Dates,
    pub names: Option<Names>,
    pub diff: DiffView,
    pub graph: bool,
    /// Birleştirmelerin farkı da (`git show`, `-c`)
    pub merges: bool,
}

fn color_code(n: &str) -> &'static str {
    match n {
        "red" => "\x1b[31m",
        "green" => "\x1b[32m",
        "yellow" => "\x1b[33m",
        "blue" => "\x1b[34m",
        "magenta" => "\x1b[35m",
        "cyan" => "\x1b[36m",
        "bold" => "\x1b[1m",
        "dim" => "\x1b[2m",
        _ => "\x1b[m",
    }
}

fn expand(repo: &Repo, out: &mut Out, t: &str, id: &Id, c: &Commit, v: &LogView) {
    let (a, m) = (Person::parse(&c.author), Person::parse(&c.committer));
    let mut rest = t;
    while let Some(n) = rest.find('%') {
        out.text(&rest[..n]);
        rest = &rest[n + 1..];
        let person = |p: &Person, k: u8| match k {
            b'n' | b'N' => p.name.clone(),
            b'e' | b'E' => p.email.clone(),
            b'd' => v.dates.show(p),
            b'r' => relative(p.time),
            b't' => p.time.to_string(),
            b'i' => iso(p, false),
            b'I' => iso(p, true),
            b's' => Dates::Short.show(p),
            _ => String::new(),
        };
        let b = rest.as_bytes();
        let ids = |short: bool| c.parents.iter().map(|p| if short { repo.short(p) } else { p.to_string() }).collect::<Vec<_>>().join(" ");
        let (len, text) = match b {
            [b'H', ..] => (1, id.to_string()),
            [b'h', ..] => (1, repo.short(id)),
            [b'T', ..] => (1, c.tree.to_string()),
            [b't', ..] => (1, repo.short(&c.tree)),
            [b'P', ..] => (1, ids(false)),
            [b'p', ..] => (1, ids(true)),
            [b'a', k, ..] => (2, person(&a, *k)),
            [b'c', k, ..] => (2, person(&m, *k)),
            [b's', ..] => (1, c.subject()),
            [b'b', ..] => (1, body(&c.message).into()),
            [b'B', ..] => (1, c.message.trim_start_matches('\n').into()),
            [b'n', ..] => (1, "\n".into()),
            [b'%', ..] => (1, "%".into()),
            [b'd', ..] | [b'D', ..] => {
                let s = v.names.as_ref().map(|n| n.plain(id)).unwrap_or_else(|| Names::load(repo).plain(id));
                (1, if b[0] == b'd' && !s.is_empty() { format!(" ({s})") } else { s })
            }
            [b'C', b'(', ..] if rest.contains(')') => {
                let end = rest.find(')').unwrap();
                if out.color {
                    rest[2..end].trim_start_matches("auto,").split([' ', ',']).for_each(|w| out.raw(color_code(w).as_bytes()));
                }
                (end + 1, String::new())
            }
            [b'C', ..] => {
                let name = ["red", "green", "blue", "reset"].into_iter().find(|n| rest[1..].starts_with(n)).unwrap_or("");
                if out.color && !name.is_empty() {
                    out.raw(color_code(name).as_bytes());
                }
                (1 + name.len(), String::new())
            }
            _ => (0, "%".into()),
        };
        out.text(&text);
        rest = &rest[len..];
    }
    out.text(rest);
}

/// İletinin ilk paragraftan sonrası
fn body(m: &str) -> &str {
    let m = m.trim_start_matches('\n');
    m.find("\n\n").map_or("", |n| m[n..].trim_start_matches('\n'))
}

/// Başlık ve ileti
pub fn write_commit(repo: &Repo, out: &mut Out, id: &Id, c: &Commit, v: &LogView) {
    let name = if v.abbrev { repo.short(id) } else { id.to_string() };
    match &v.pretty {
        Pretty::Custom { text, ends } => {
            expand(repo, out, text, id, c, v);
            if *ends {
                out.line("");
            }
            return;
        }
        Pretty::Oneline => {
            out.paint("33", &name);
            if let Some(n) = &v.names {
                n.write(out, id);
            }
            out.line(&format!(" {}", c.subject()));
            return;
        }
        _ => {}
    }
    out.paint("33", &format!("commit {name}"));
    if let Some(n) = &v.names {
        n.write(out, id);
    }
    out.line("");
    if c.parents.len() > 1 {
        out.line(&format!("Merge: {}", c.parents.iter().map(|p| repo.short(p)).collect::<Vec<_>>().join(" ")));
    }
    let (a, m) = (Person::parse(&c.author), Person::parse(&c.committer));
    let who = |p: &Person| format!("{} <{}>", p.name, p.email);
    match v.pretty {
        Pretty::Short => out.line(&dil!(format!("Yazan: {}" => "Author: {}", who(&a)))),
        Pretty::Full => {
            out.line(&dil!(format!("Yazan:   {}" => "Author: {}", who(&a))));
            out.line(&dil!(format!("İşleyen: {}" => "Commit: {}", who(&m))));
        }
        Pretty::Fuller => {
            out.line(&dil!(format!("Yazan:       {}" => "Author:     {}", who(&a))));
            out.line(&dil!(format!("YazmaTarihi: {}" => "AuthorDate: {}", v.dates.show(&a))));
            out.line(&dil!(format!("İşleyen:     {}" => "Commit:     {}", who(&m))));
            out.line(&dil!(format!("İşlemeTarihi: {}" => "CommitDate: {}", v.dates.show(&m))));
        }
        _ => {
            out.line(&dil!(format!("Yazan: {}" => "Author: {}", who(&a))));
            out.line(&dil!(format!("Tarih: {}" => "Date:   {}", v.dates.show(&a))));
        }
    }
    out.line("");
    let text = if v.pretty == Pretty::Short { c.subject() } else { c.message.trim_matches('\n').into() };
    for l in text.lines() {
        out.line(&if l.is_empty() { String::from("    ") } else { format!("    {l}") });
    }
}

/// Dalların çizgileri
#[derive(Default)]
struct Graph {
    cols: Vec<Id>,
}

impl Graph {
    fn bars(n: usize) -> String {
        "| ".repeat(n)
    }

    /// (işlemenin satır başı, iletinin öbür satırlarının başı, ardından gelen çizgi satırları)
    fn step(&mut self, id: &Id, parents: &[Id]) -> (String, String, Vec<String>) {
        let at = self.cols.iter().position(|c| c == id).unwrap_or_else(|| {
            self.cols.push(*id);
            self.cols.len() - 1
        });
        let head = format!("{}* {}", Self::bars(at), Self::bars(self.cols.len() - at - 1));
        let mut lines = Vec::new();
        match parents {
            [] => {
                let right = self.cols.len() - at - 1;
                self.cols.remove(at);
                if right > 0 {
                    lines.push(format!("{} {}", Self::bars(at), "/ ".repeat(right)));
                }
            }
            [first, rest @ ..] => {
                self.cols[at] = *first;
                for (i, p) in rest.iter().enumerate() {
                    let right = self.cols.len() - at - 1 - i;
                    lines.push(format!("{}|{}\\ {}", Self::bars(at), " |".repeat(i), "\\ ".repeat(right)));
                    self.cols.insert(at + 1 + i, *p);
                }
            }
        }
        // Aynı işlemeyi bekleyen sütunlar birleşir
        while let Some((j, mut k)) = (0..self.cols.len()).rev().find_map(|k| self.cols[..k].iter().position(|c| *c == self.cols[k]).map(|j| (j, k))) {
            while k > j + 1 {
                lines.push(format!("{}|/| {}", Self::bars(k - 1), Self::bars(self.cols.len() - k - 1)));
                self.cols.swap(k, k - 1);
                k -= 1;
            }
            lines.push(format!("{}|{}", Self::bars(j), "/ ".repeat(self.cols.len() - k)));
            self.cols.remove(k);
        }
        let mid = lines.first().filter(|_| parents.len() > 1).cloned().unwrap_or_else(|| Self::bars(self.cols.len()));
        (head, mid, lines)
    }
}

/// Çıktının her satırının başına çizgileri koyar.
fn with_graph(out: &mut Out, g: &mut Graph, id: &Id, parents: &[Id], first: bool, inner: &[u8]) {
    let before = Graph::bars(g.cols.len());
    let old = g.cols.len();
    let (head, _, lines) = g.step(id, parents);
    let mut text = inner;
    if !first && text.starts_with(b"\n") {
        out.line(before.trim_end());
        text = &text[1..];
    }
    let after = Graph::bars(g.cols.len());
    let mut lines = lines.into_iter();
    // Satırların metni aynı sütunda başlasın
    let wide = 2 * old.max(g.cols.len());
    for (i, l) in text.strip_suffix(b"\n").unwrap_or(text).split(|b| *b == b'\n').enumerate() {
        let lead = format!("{:<wide$}", if i == 0 { head.clone() } else { lines.next().unwrap_or_else(|| after.clone()) });
        // Boş satırda sondaki boşluk kalmasın
        out.raw(if l.is_empty() { lead.trim_end().as_bytes() } else { lead.as_bytes() });
        out.raw(l);
        out.raw(b"\n");
    }
    for l in lines {
        out.line(l.trim_end());
    }
}

#[derive(Default)]
pub struct Filter {
    pub max: Option<usize>,
    pub skip: usize,
    pub author: Option<String>,
    pub grep: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub merges: Option<bool>,
    pub reverse: bool,
}

impl Filter {
    fn fits(&self, c: &Commit) -> bool {
        let has = |t: &Option<String>, s: &str| t.as_ref().is_none_or(|t| s.contains(t.as_str()));
        has(&self.author, &c.author)
            && has(&self.grep, &c.message)
            && self.merges.is_none_or(|m| m == (c.parents.len() > 1))
            && self.since.is_none_or(|s| c.time() >= s)
            && self.until.is_none_or(|s| c.time() <= s)
    }
}

pub fn log(repo: &Repo, out: &mut Out, show: &[Id], hide: &[Id], trail: Trail, f: &Filter, v: &LogView) -> Res<()> {
    let paths = trail.paths.clone();
    let mut l: Vec<(Id, Rc<Commit>)> = Vec::new();
    let mut n = 0;
    let mut first = true;
    let mut graph = Graph::default();
    let mut write = |out: &mut Out, id: &Id, c: &Commit| -> Res<()> {
        if v.graph {
            let mut inner = Out::default();
            (inner.color, inner.tty) = (out.color, out.tty);
            entry(repo, &mut inner, id, c, &paths, v, first)?;
            let text = core::mem::take(&mut inner.buf);
            with_graph(out, &mut graph, id, &c.parents, first, &text);
        } else {
            entry(repo, out, id, c, &paths, v, first)?;
        }
        first = false;
        Ok(())
    };
    // Çizgilerde çocuk hep ebeveynden önce gelmeli
    let walk: Vec<_>;
    let it: &mut dyn Iterator<Item = Res<(Id, Rc<Commit>)>> = if v.graph {
        walk = topological(repo.walk_with(show, hide, trail)?.collect::<Res<Vec<_>>>()?);
        &mut walk.into_iter().map(Ok)
    } else {
        &mut repo.walk_with(show, hide, trail)?
    };
    for c in it {
        if out.closed || f.max.is_some_and(|m| n >= m + f.skip) {
            break;
        }
        let (id, c) = c?;
        if !f.fits(&c) {
            continue;
        }
        n += 1;
        if n <= f.skip {
            continue;
        }
        if f.reverse { l.push((id, c)) } else { write(out, &id, &c)? }
    }
    for (id, c) in l.iter().rev() {
        write(out, id, c)?;
    }
    if matches!(&v.pretty, Pretty::Custom { ends: false, .. }) && !first && out.tty {
        out.line("");
    }
    Ok(())
}

/// Tarih sırasını olabildiğince koruyarak çocukları öne alır.
fn topological(l: Vec<(Id, Rc<Commit>)>) -> Vec<(Id, Rc<Commit>)> {
    let mut waiting: BTreeMap<Id, usize> = l.iter().map(|c| (c.0, 0)).collect();
    for p in l.iter().flat_map(|c| &c.1.parents) {
        if let Some(n) = waiting.get_mut(p) {
            *n += 1;
        }
    }
    let all: BTreeMap<Id, Rc<Commit>> = l.iter().cloned().collect();
    let mut stack: Vec<Id> = l.iter().rev().filter(|c| waiting[&c.0] == 0).map(|c| c.0).collect();
    let mut out = Vec::new();
    while let Some(id) = stack.pop() {
        let c = all[&id].clone();
        // İlk ebeveyn en son: dal çizgisi kesilmeden sürer
        for p in &c.parents {
            if let Some(n) = waiting.get_mut(p) {
                *n -= 1;
                if *n == 0 {
                    stack.push(*p);
                }
            }
        }
        out.push((id, c));
    }
    out
}

fn entry(repo: &Repo, out: &mut Out, id: &Id, c: &Commit, paths: &Paths, v: &LogView, first: bool) -> Res<()> {
    let between_blank = !matches!(&v.pretty, Pretty::Oneline | Pretty::Custom { ends: true, .. });
    if !first && between_blank {
        out.line("");
    }
    write_commit(repo, out, id, c, v);
    if v.diff.any() && c.parents.len() > 1 && v.merges {
        let base = c.parents.iter().map(|p| tree_of(repo, Some(p))).collect::<Res<Vec<_>>>()?;
        let now = repo.files(&c.tree)?;
        let mut l: Vec<String> = combined::paths(&base, &now);
        l.retain(|f| paths.has(f));
        if !matches!(v.pretty, Pretty::Oneline) {
            out.line("");
        }
        if v.diff.stat || v.diff.shortstat || v.diff.numstat || v.diff.summary {
            let d = DiffView { patch: false, ..v.diff };
            write_diff(repo, out, &between(repo, &base[0], &now, paths, &d), &d)?;
            if v.diff.patch && !l.is_empty() {
                out.line("");
            }
        }
        for f in &l {
            let side = |t: &diff::Files| t.get(f).map(|e| diff::Side { path: f.clone(), mode: e.0, id: e.1 });
            let (old, new): (Vec<_>, _) = (base.iter().map(side).collect(), side(&now));
            if v.diff.name_only {
                out.line(&quote(f));
            } else if v.diff.name_status {
                let letter = |o: &Option<diff::Side>| {
                    if o.is_none() {
                        'A'
                    } else if new.is_none() {
                        'D'
                    } else {
                        'M'
                    }
                };
                out.line(&format!("{}\t{}", old.iter().map(letter).collect::<String>(), quote(f)));
            } else if v.diff.patch {
                combined::patch(repo, out, f, &old, &new, &v.diff.style)?;
            }
        }
    } else if v.diff.any() && c.parents.len() < 2 {
        let l = commit_changes(repo, c, paths, &v.diff)?;
        if !l.is_empty() {
            if matches!(v.pretty, Pretty::Custom { ends: false, .. }) {
                out.line("");
            } else if !matches!(v.pretty, Pretty::Oneline) {
                out.line(if v.diff.patch && v.diff.stat { "---" } else { "" });
            }
            write_diff(repo, out, &l, &v.diff)?;
        }
    }
    Ok(())
}

/// `git show`: işleme, etiket, ağaç ya da dosya
pub fn show(repo: &Repo, out: &mut Out, name: &str, paths: &Paths, v: &LogView, first: bool) -> Res<()> {
    let mut id = repo.resolve(name)?;
    let mut first = first;
    loop {
        let (k, d) = repo.read(&id)?;
        match k {
            Kind::Blob => out.raw(&d),
            Kind::Tree => {
                out.line(&format!("tree {name}\n"));
                for e in repo.tree(&id)? {
                    out.line(&format!("{}{}", e.name, if e.is_tree() { "/" } else { "" }));
                }
            }
            Kind::Tag => {
                let t = Tag::parse(&d)?;
                let p = Person::parse(&t.tagger);
                out.paint_line("33", &format!("tag {}", t.name));
                out.line(&dil!(format!("Etiketleyen: {} <{}>" => "Tagger: {} <{}>", p.name, p.email)));
                out.line(&dil!(format!("Tarih: {}" => "Date:   {}", v.dates.show(&p))));
                out.line("");
                out.text(&t.message);
                out.line("");
                id = t.object;
                first = true;
                continue;
            }
            Kind::Commit => entry(repo, out, &id, &*repo.commit(&id)?, paths, v, first)?,
        }
        return Ok(());
    }
}

/// `git blame`: her satırı son değiştiren işleme
pub fn blame(repo: &Repo, out: &mut Out, start: Option<Id>, path: &str) -> Res<()> {
    let head = repo.head_or_fail()?;
    let tip = start.unwrap_or(head);
    let missing = || dil!(format!("{path} bu sürümde yok" => "no such path {path} in this revision"));
    let at = |c: &Id, p: &str| -> Res<Option<Id>> { Ok(repo.lookup(&repo.commit(c)?.tree, p)?.map(|e| e.1)) };
    let first = at(&tip, path)?.ok_or_else(missing)?;
    let (mut text, mut todo): (Vec<u8>, Vec<(Id, String, Id, Vec<(usize, usize)>)>) = (repo.read_as(&first, Kind::Blob)?.to_vec(), Vec::new());
    let mut owner: Vec<Option<Id>> = Vec::new();
    if start.is_none() {
        // Çalışma ağacındaki değişiklikler henüz işlenmemiş sayılır
        let now = os::read(&super::repo::join(repo.work()?, path))?;
        let (a, b) = (diff::split(&text), diff::split(&now));
        let map = unchanged(&a, &b);
        owner = alloc::vec![Some(Id::ZERO); b.len()];
        map.iter().for_each(|m| owner[m.1] = None);
        todo.push((tip, path.into(), first, map));
        text = now;
    } else {
        let n = diff::split(&text).len();
        owner.resize(n, None);
        todo.push((tip, path.into(), first, (0..n).map(|i| (i, i)).collect()));
    }
    // (işleme, yol, içerik, [(oradaki satır, sondaki satır)]): en yenisi önce
    while !todo.is_empty() {
        let mut n = 0;
        for i in 1..todo.len() {
            if repo.commit(&todo[i].0)?.time() > repo.commit(&todo[n].0)?.time() {
                n = i;
            }
        }
        let (c, path, blob, mut lines) = todo.swap_remove(n);
        // Aynı işlemeye iki yoldan gelinmişse birlikte
        let mut i = 0;
        while i < todo.len() {
            if (todo[i].0, &todo[i].1) == (c, &path) {
                lines.extend(todo.swap_remove(i).3);
            } else {
                i += 1;
            }
        }
        lines.sort();
        let commit = repo.commit(&c)?;
        let mine = repo.read_as(&blob, Kind::Blob)?;
        let b = diff::split(&mine);
        for p in &commit.parents {
            if lines.is_empty() {
                break;
            }
            let (mut from, mut old) = (path.clone(), at(p, &path)?);
            if old.is_none() {
                let l = between(repo, &repo.files(&repo.commit(p)?.tree)?, &repo.files(&commit.tree)?, &Paths::default(), &DiffView::default());
                if let Some(o) = l.into_iter().find(|d| d.score.is_some() && d.path() == path).and_then(|d| d.old) {
                    (from, old) = (o.path, Some(o.id));
                }
            }
            let Some(old) = old else { continue };
            if old == blob {
                todo.push((*p, from, old, core::mem::take(&mut lines)));
                break;
            }
            let theirs = repo.read_as(&old, Kind::Blob)?;
            let same: BTreeMap<usize, usize> = unchanged(&diff::split(&theirs), &b).into_iter().map(|(x, y)| (y, x)).collect();
            let (go, stay): (Vec<_>, Vec<_>) = lines.into_iter().partition(|l| same.contains_key(&l.0));
            if !go.is_empty() {
                todo.push((*p, from, old, go.into_iter().map(|l| (same[&l.0], l.1)).collect()));
            }
            lines = stay;
        }
        lines.iter().for_each(|l| owner[l.1] = Some(c));
    }
    let l = diff::split(&text);
    let mut info: BTreeMap<Id, (String, String, String)> = BTreeMap::new();
    for o in owner.iter().flatten() {
        if !info.contains_key(o) {
            let v = if o.is_zero() {
                let now = Person { time: os::now(), zone: os::zone(os::now()), ..Person::default() };
                ("00000000".into(), dil!("Henüz İşlenmedi", "Not Committed Yet").into(), iso(&now, false))
            } else {
                let c = repo.commit(o)?;
                let p = Person::parse(&c.author);
                let mut id = o.to_string();
                id.truncate(8);
                if c.parents.is_empty() {
                    id.insert(0, '^');
                    id.truncate(8);
                }
                (id, p.name.clone(), iso(&p, false))
            };
            info.insert(*o, v);
        }
    }
    let wide = info.values().map(|i| i.1.chars().count()).max().unwrap_or(0);
    let digits = l.len().to_string().len();
    for (i, (l, o)) in l.iter().zip(&owner).enumerate() {
        let (id, name, date) = &info[&o.unwrap_or(Id::ZERO)];
        out.paint("33", id);
        let pad = " ".repeat(wide - name.chars().count());
        out.text(&format!(" ({name}{pad} {date} {:>digits$}) ", i + 1));
        let l = l.strip_suffix(b"\n").unwrap_or(l);
        if out.tty {
            out.text(&String::from_utf8_lossy(l))
        } else {
            out.raw(l)
        }
        out.raw(b"\n");
    }
    Ok(())
}

/// Değişmeyen satırların (eski, yeni) yerleri
fn unchanged(a: &[&[u8]], b: &[&[u8]]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    for c in diff::line_changes(a, b) {
        out.extend((i..c.a0).zip(j..c.b0));
        (i, j) = (c.a1, c.b1);
    }
    out.extend((i..a.len()).zip(j..b.len()));
    out
}
