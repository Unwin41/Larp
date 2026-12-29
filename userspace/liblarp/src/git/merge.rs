//! Üç yönlü birleştirme: dosya içerikleri ve ağaçlar.

use super::diff::{Files, compare, find_renames, is_binary, split};
use super::index::{Entry, Index, write_files};
use super::object::{Commit, Id, Kind, Person, Res};
use super::repo::Repo;
use super::worktree;
use crate::dil;
use crate::linediff::{self, Change};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Çakışmanın nasıl gösterileceği (`merge.conflictStyle`)
#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    /// Yalnızca iki yan
    Plain,
    /// Ortak ata da
    Diff3,
    /// Ortak ata da; iki yanın başında ve sonunda aynı olan satırlar dışarıda
    Zdiff3,
}

/// İki yanın ve ortak atanın adı
#[derive(Clone, Copy)]
pub struct Marks<'a> {
    pub ours: &'a str,
    pub theirs: &'a str,
    pub base: &'a str,
}

#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Conflict,
    Ours,
    Theirs,
    /// İki yanda da aynı değişmiş
    Both,
}

/// Değişen bölge: ortak atadaki, bizdeki ve onlardaki yeri (başlangıç, bitiş)
#[derive(Clone, Copy)]
struct Region {
    pick: Pick,
    o: (usize, usize),
    a: (usize, usize),
    b: (usize, usize),
}

fn changes(a: &[&[u8]], b: &[&[u8]]) -> Vec<Change> {
    let (x, y) = linediff::number(a.iter(), b.iter());
    linediff::for_merge(&x, &y)
}

/// (sonuç, çakışma sayısı) döner. Bölgeler git'in `xdiff` kuralıyla ayrılır.
pub fn merge_text(base: &[u8], ours: &[u8], theirs: &[u8], marks: &Marks, size: usize, look: Look) -> (Vec<u8>, usize) {
    let (o, a, b) = (split(base), split(ours), split(theirs));
    let (ca, cb) = (changes(&o, &a), changes(&o, &b));
    let mut l: Vec<Region> = Vec::new();
    // Bir öncekine değen bölge onunla birleşir
    let mut add = |r: Region| match l.last_mut() {
        Some(m) if r.a.0 <= m.a.1 || r.b.0 <= m.b.1 => {
            if m.pick != r.pick {
                m.pick = Pick::Conflict;
            }
            (m.o.1, m.a.1, m.b.1) = (r.o.1, r.a.1, r.b.1);
        }
        _ => l.push(r),
    };
    let (mut i, mut j) = (0, 0);
    // Yalnızca bir yanın değiştirdiği yer, öteki yanda ne kadar kaymış
    let (mut sa, mut sb) = (0isize, 0isize);
    let to = |x: usize, s: isize| (x as isize + s) as usize;
    let grown = |c: &Change| (c.b1 - c.b0) as isize - (c.a1 - c.a0) as isize;
    while i < ca.len() || j < cb.len() {
        let (x, y) = (ca.get(i), cb.get(j));
        if let Some(x) = x.filter(|x| y.is_none_or(|y| x.a1 < y.a0)) {
            add(Region { pick: Pick::Ours, o: (x.a0, x.a1), a: (x.b0, x.b1), b: (to(x.a0, sb), to(x.a1, sb)) });
            sa += grown(x);
            i += 1;
            continue;
        }
        if let Some(y) = y.filter(|y| x.is_none_or(|x| y.a1 < x.a0)) {
            add(Region { pick: Pick::Theirs, o: (y.a0, y.a1), a: (to(y.a0, sa), to(y.a1, sa)), b: (y.b0, y.b1) });
            sb += grown(y);
            j += 1;
            continue;
        }
        let (Some(x), Some(y)) = (x, y) else { break };
        if (x.a0, x.a1) != (y.a0, y.a1) || a[x.b0..x.b1] != b[y.b0..y.b1] {
            let (s, e) = (x.a0.min(y.a0), x.a1.max(y.a1));
            add(Region { pick: Pick::Conflict, o: (s, e), a: (x.b0.saturating_sub(x.a0 - s), x.b1 + e - x.a1), b: (y.b0.saturating_sub(y.a0 - s), y.b1 + e - y.a1) });
        }
        if x.a1 <= y.a1 {
            sa += grown(x);
            i += 1;
        }
        if y.a1 <= x.a1 {
            sb += grown(y);
            j += 1;
        }
    }
    let l = match look {
        Look::Plain => join_close(l.iter().flat_map(|r| refine(r, &a, &b)).collect()),
        Look::Diff3 => l,
        Look::Zdiff3 => l.into_iter().map(|r| trim(r, &a, &b)).collect(),
    };
    render(&l, &o, &a, &b, marks, size, look)
}

/// Çakışan bölgede iki yanda da aynı olan satırları dışarı alır.
fn refine(r: &Region, a: &[&[u8]], b: &[&[u8]]) -> Vec<Region> {
    if r.pick != Pick::Conflict || r.a.0 == r.a.1 || r.b.0 == r.b.1 {
        return alloc::vec![*r];
    }
    let l = changes(&a[r.a.0..r.a.1], &b[r.b.0..r.b.1]);
    if l.is_empty() {
        return alloc::vec![Region { pick: Pick::Both, ..*r }];
    }
    l.iter().map(|c| Region { a: (r.a.0 + c.a0, r.a.0 + c.a1), b: (r.b.0 + c.b0, r.b.0 + c.b1), ..*r }).collect()
}

fn trim(mut r: Region, a: &[&[u8]], b: &[&[u8]]) -> Region {
    if r.pick == Pick::Conflict {
        while r.a.0 < r.a.1 && r.b.0 < r.b.1 && a[r.a.0] == b[r.b.0] {
            (r.a.0, r.b.0) = (r.a.0 + 1, r.b.0 + 1);
        }
        while r.a.0 < r.a.1 && r.b.0 < r.b.1 && a[r.a.1 - 1] == b[r.b.1 - 1] {
            (r.a.1, r.b.1) = (r.a.1 - 1, r.b.1 - 1);
        }
    }
    r
}

/// Aralarında en çok 3 satır kalan çakışmaları birleştirir.
fn join_close(l: Vec<Region>) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::new();
    for r in l {
        match out.last_mut() {
            Some(m) if m.pick == Pick::Conflict && r.pick == Pick::Conflict && r.a.0 - m.a.1 <= 3 => (m.a.1, m.b.1) = (r.a.1, r.b.1),
            _ => out.push(r),
        }
    }
    out
}

fn render(l: &[Region], o: &[&[u8]], a: &[&[u8]], b: &[&[u8]], marks: &Marks, size: usize, look: Look) -> (Vec<u8>, usize) {
    let (mut out, mut n, mut at) = (Vec::new(), 0, 0);
    let mark = |c: &str, name: &str| if name.is_empty() { format!("{}\n", c.repeat(size)) } else { format!("{} {name}\n", c.repeat(size)) };
    let put = |out: &mut Vec<u8>, l: &[&[u8]]| l.iter().for_each(|l| out.extend_from_slice(l));
    for r in l {
        if r.pick == Pick::Both {
            continue;
        }
        put(&mut out, &a[at..r.a.0]);
        at = r.a.1;
        match r.pick {
            Pick::Ours => put(&mut out, &a[r.a.0..r.a.1]),
            Pick::Theirs => put(&mut out, &b[r.b.0..r.b.1]),
            _ => {
                n += 1;
                let sides = [(mark("<", marks.ours), &a[r.a.0..r.a.1]), (mark("|", marks.base), &o[r.o.0..r.o.1]), (mark("=", ""), &b[r.b.0..r.b.1])];
                for (m, l) in sides.into_iter().enumerate().filter(|(i, _)| *i != 1 || look != Look::Plain).map(|x| x.1) {
                    out.extend_from_slice(m.as_bytes());
                    put(&mut out, l);
                    if !out.ends_with(b"\n") {
                        out.push(b'\n');
                    }
                }
                out.extend_from_slice(mark(">", marks.theirs).as_bytes());
            }
        }
    }
    put(&mut out, &a[at..]);
    (out, n)
}

type Side = Option<(u32, Id)>;

/// Ağaç birleştirmenin sonucu
#[derive(Default)]
pub struct Merged {
    /// Çalışma ağacına yazılacak son hal (çakışmalılar işaretleriyle)
    pub files: Files,
    /// Yol → ata, biz, onlar
    pub conflicts: BTreeMap<String, [Side; 3]>,
    pub notes: Vec<String>,
}

struct Merger<'a> {
    repo: &'a Repo,
    marks: Marks<'a>,
    size: usize,
    look: Look,
    out: Merged,
}

impl Merger<'_> {
    fn note(&mut self, s: String) {
        self.out.notes.push(s);
    }

    fn blob(&self, s: Side) -> Res<Vec<u8>> {
        s.map_or(Ok(Vec::new()), |s| self.repo.read_as(&s.1, Kind::Blob).map(|d| d.to_vec()))
    }

    /// Aynı dosyanın üç hali
    fn content(&mut self, path: &str, base: Side, a: (u32, Id), b: (u32, Id)) -> Res<()> {
        if a == b || base == Some(b) {
            self.out.files.insert(path.into(), a);
            return Ok(());
        }
        if base == Some(a) {
            self.out.files.insert(path.into(), b);
            return Ok(());
        }
        let bm = base.map(|b| b.0);
        let (md, mode_clash) = if a.0 == b.0 || Some(b.0) == bm { (a.0, false) } else { (if Some(a.0) == bm { b.0 } else { a.0 }, Some(a.0) != bm) };
        let plain = |m: u32| m & 0o170000 == 0o100000;
        if a.1 == b.1 && !mode_clash {
            self.out.files.insert(path.into(), (md, a.1));
            return Ok(());
        }
        let base = base.filter(|b| plain(b.0));
        if base.is_some_and(|x| x.1 == b.1) && plain(a.0) && plain(b.0) && !mode_clash {
            self.out.files.insert(path.into(), (md, a.1));
            return Ok(());
        }
        if base.is_some_and(|x| x.1 == a.1) && plain(a.0) && plain(b.0) && !mode_clash {
            self.out.files.insert(path.into(), (md, b.1));
            return Ok(());
        }
        let clash = |m: &mut Self, id: Id| {
            m.out.files.insert(path.into(), (md, id));
            m.out.conflicts.insert(path.into(), [base, Some(a), Some(b)]);
        };
        let kind = if base.is_some() { dil!("içerik", "content") } else { dil!("iki yanda da eklenmiş", "add/add") };
        if plain(a.0) && plain(b.0) {
            let (o, x, y) = (self.blob(base)?, self.blob(Some(a))?, self.blob(Some(b))?);
            if !is_binary(&o) && !is_binary(&x) && !is_binary(&y) {
                self.note(dil!(format!("{path} birleştiriliyor" => "Auto-merging {path}")));
                let (text, n) = merge_text(&o, &x, &y, &self.marks, self.size, self.look);
                let id = self.repo.write(Kind::Blob, &text)?;
                if n == 0 && !mode_clash {
                    self.out.files.insert(path.into(), (md, id));
                } else {
                    clash(self, id);
                    self.note(dil!(format!("ÇAKIŞMA ({kind}): {path}" => "CONFLICT ({kind}): Merge conflict in {path}")));
                }
                return Ok(());
            }
            self.note(dil!(format!("uyarı: ikili dosya birleştirilemedi, bizimki kaldı: {path}" => "warning: Cannot merge binary files: {path} (keeping ours)")));
        }
        clash(self, a.1);
        self.note(dil!(format!("ÇAKIŞMA ({kind}): {path}" => "CONFLICT ({kind}): Merge conflict in {path}")));
        Ok(())
    }

    fn trees(&mut self, base: &Files, a: &Files, b: &Files) -> Res<()> {
        let renames = |x: &Files| -> BTreeMap<String, String> {
            let mut d: Vec<_> = compare(base, x).into_iter().filter(|d| d.old.is_none() || d.new.is_none()).collect();
            find_renames(self.repo, &mut d);
            d.into_iter().filter(|d| d.score.is_some()).map(|d| (d.old.unwrap().path, d.new.unwrap().path)).collect()
        };
        let (ra, rb) = (renames(a), renames(b));
        let (mut a, mut b) = (a.clone(), b.clone());
        let mut done: BTreeSet<String> = BTreeSet::new();
        for old in ra.keys().chain(rb.keys()).collect::<BTreeSet<_>>() {
            let o = base.get(old).copied();
            let (na, nb) = (ra.get(old), rb.get(old));
            match (na, nb) {
                (Some(x), Some(y)) if x == y => {
                    self.content(x, o, a[x], b[y])?;
                    done.extend([old.clone(), x.clone()]);
                }
                (Some(x), Some(y)) => {
                    // İki yan farklı adlar vermiş: ikisi de kalır
                    let (m, n) = (self.marks.ours, self.marks.theirs);
                    self.note(dil!(format!("ÇAKIŞMA (ad/ad): {old}, bizde {x}, onlarda {y}" => "CONFLICT (rename/rename): {old} renamed to {x} in {m} and to {y} in {n}.")));
                    self.out.files.insert(x.clone(), a[x]);
                    self.out.files.insert(y.clone(), b[y]);
                    self.out.conflicts.insert(old.clone(), [o, None, None]);
                    self.out.conflicts.insert(x.clone(), [None, Some(a[x]), None]);
                    self.out.conflicts.insert(y.clone(), [None, None, Some(b[y])]);
                    done.extend([old.clone(), x.clone(), y.clone()]);
                }
                (Some(x), None) | (None, Some(x)) => {
                    let ours = na.is_some();
                    let (here, there) = if ours { (&a, &b) } else { (&b, &a) };
                    let mine = here[x];
                    // Yeni ad öbür yanda başka bir dosya
                    let taken = there.contains_key(x);
                    match there.get(old).copied() {
                        Some(other) => {
                            let (p, q) = if ours { (mine, other) } else { (other, mine) };
                            self.content(x, o, p, q)?;
                            if taken {
                                // Önce ad değiştiren birleşir; sonuç "iki yanda da eklenmiş" sayılır
                                let e = self.out.files.remove(x).unwrap_or(mine);
                                if self.out.conflicts.remove(x).is_some() {
                                    self.out.notes.pop();
                                    self.note(dil!(
                                        format!("ÇAKIŞMA (adı değişen başka dosyayla çakışıyor): {old} -> {x}; içeriği de çakışıyor, iç içe işaretler olabilir" => "CONFLICT (rename involved in collision): rename of {old} -> {x} has content conflicts AND collides with another path; this may result in nested conflict markers.")
                                    ));
                                }
                                if ours { &mut a } else { &mut b }.insert(x.clone(), e);
                                done.insert(old.clone());
                                continue;
                            }
                        }
                        None => {
                            let (m, d) = if ours { (self.marks.ours, self.marks.theirs) } else { (self.marks.theirs, self.marks.ours) };
                            self.note(dil!(format!("ÇAKIŞMA (ad/silme): {old}, {m} içinde {x} oldu ama {d} içinde silindi" => "CONFLICT (rename/delete): {old} renamed to {x} in {m}, but deleted in {d}.")));
                            if taken {
                                done.insert(old.clone());
                                continue;
                            }
                            self.out.files.insert(x.clone(), mine);
                            self.out.conflicts.insert(x.clone(), if ours { [o, Some(mine), None] } else { [o, None, Some(mine)] });
                        }
                    }
                    done.extend([old.clone(), x.clone()]);
                }
                (None, None) => {}
            }
        }
        let names: BTreeSet<&String> = base.keys().chain(a.keys()).chain(b.keys()).filter(|p| !done.contains(*p)).collect();
        for p in names {
            let (o, x, y) = (base.get(p).copied(), a.get(p).copied(), b.get(p).copied());
            match (x, y) {
                (Some(x), Some(y)) => self.content(p, o, x, y)?,
                (None, None) => {}
                (Some(s), None) | (None, Some(s)) if o.is_none() => drop(self.out.files.insert(p.clone(), s)),
                (x, y) if x == o || y == o => {}
                (x, y) => {
                    let s = x.or(y).unwrap();
                    let (m, d) = if x.is_some() { (self.marks.ours, self.marks.theirs) } else { (self.marks.theirs, self.marks.ours) };
                    self.note(dil!(
                        format!("ÇAKIŞMA (değişme/silme): {p}, {d} içinde silinmiş, {m} içinde değişmiş. {m} hali ağaçta bırakıldı." => "CONFLICT (modify/delete): {p} deleted in {d} and modified in {m}.  Version {m} of {p} left in tree.")
                    ));
                    self.out.files.insert(p.clone(), s);
                    self.out.conflicts.insert(p.clone(), [o, x, y]);
                }
            }
        }
        // Aynı yer bir yanda dosya, öbür yanda dizin
        let clash: Vec<String> =
            self.out.files.keys().filter(|p| self.out.files.range(format!("{p}/")..).next().is_some_and(|n| n.0.starts_with(&format!("{p}/")))).cloned().collect();
        for p in clash {
            let (e, ours) = (self.out.files.remove(&p).unwrap(), a.contains_key(&p));
            let side = if ours { self.marks.ours } else { self.marks.theirs }.split([' ', ':']).next().unwrap_or("").replace('/', "_");
            let moved = format!("{p}~{side}");
            self.note(dil!(format!("ÇAKIŞMA (dosya/dizin): {p} yerinde bir dizin var; dosya {moved} olarak bırakıldı" => "CONFLICT (file/directory): directory in the way of {p}; moving it to {moved} instead.")));
            self.out.files.insert(moved.clone(), e);
            let sides = self.out.conflicts.remove(&p);
            self.out.conflicts.insert(moved, sides.unwrap_or(if ours { [None, Some(e), None] } else { [None, None, Some(e)] }));
        }
        Ok(())
    }
}

fn look(repo: &Repo) -> Look {
    match repo.config.get("merge.conflictstyle") {
        Some("diff3") => Look::Diff3,
        Some("zdiff3") => Look::Zdiff3,
        _ => Look::Plain,
    }
}

pub fn merge_files(repo: &Repo, base: &Files, a: &Files, b: &Files, marks: Marks) -> Res<Merged> {
    let mut m = Merger { repo, marks, size: 7, look: look(repo), out: Merged::default() };
    m.trees(base, a, b)?;
    Ok(m.out)
}

/// Ortak atanın çakışmalarda görünen adı
pub fn base_name(repo: &Repo, bases: &[Id]) -> String {
    match bases {
        [] => "empty tree".into(),
        [i] => repo.short(i),
        _ => "merged common ancestors".into(),
    }
}

/// Birden çok ortak ata varsa önce onlar birleştirilir (en eskisinden başlayarak).
pub fn base_files(repo: &Repo, bases: &[Id], depth: usize) -> Res<Files> {
    let files = |i: &Id| repo.files(&repo.commit(i)?.tree);
    let Some(first) = bases.last() else { return Ok(Files::new()) };
    let mut now = files(first)?;
    let mut tip = *first;
    for b in bases[..bases.len() - 1].iter().rev() {
        let inner = if depth < 8 { repo.merge_bases(&tip, b)? } else { Vec::new() };
        let base = base_files(repo, &inner, depth + 1)?;
        let other = files(b)?;
        let name = base_name(repo, &inner);
        let marks = Marks { ours: "Temporary merge branch 1", theirs: "Temporary merge branch 2", base: &name };
        let mut m = Merger { repo, marks, size: 9 + 2 * depth, look: look(repo), out: Merged::default() };
        m.trees(&base, &now, &other)?;
        now = m.out.files;
        // Sonraki ata için geçici işleme (yalnızca geçmişte gezinmek için)
        let who = Person { name: "git".into(), email: "git".into(), time: repo.commit(b)?.time(), zone: 0 };
        let c = Commit { tree: write_files(repo, &now)?, parents: alloc::vec![tip, *b], author: who.to_string(), committer: who.to_string(), message: "merge\n".into() };
        tip = repo.write(Kind::Commit, &c.write())?;
    }
    Ok(now)
}

/// Birleştirmenin sonucunu çalışma ağacına ve hazırlık alanına koyar.
pub fn apply(repo: &Repo, idx: &mut Index, old: &Files, m: &Merged) -> Res<()> {
    worktree::switch(repo, idx, old, &m.files, false)?;
    for (p, sides) in &m.conflicts {
        idx.remove(p);
        for (i, s) in sides.iter().enumerate() {
            if let Some((md, id)) = s {
                idx.entries.insert((p.clone(), i as u16 + 1), Entry::bare(*md, *id));
            }
        }
    }
    idx.save(repo)
}

/// İşlemenin ağacı (kökün ebeveyni: boş)
pub fn tree_of(repo: &Repo, c: Option<&Id>) -> Res<Files> {
    c.map_or(Ok(Files::new()), |c| repo.files(&repo.commit(c)?.tree))
}
