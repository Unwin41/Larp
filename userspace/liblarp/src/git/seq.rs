//! Çalışma ağacını ve geçmişi değiştiren komutlar.

use super::cmd::{Args, Place, check_branch, fetch_options, parse, track, tracking_note, write_status};
use super::diff::{self, Files, compare};
use super::history::{self, DiffView, between};
use super::ignore::{Ignore, Paths};
use super::index::{Entry, Index};
use super::merge::{self, Marks, Merged, merge_files, tree_of};
use super::object::{Commit, Id, Kind, Person, Res};
use super::os::{self, FileKind};
use super::repo::{Repo, join};
use super::sync::{self, brief};
use super::ui::Out;
use super::worktree::{self, Status};
use crate::dil;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

fn exists(r: &Repo, f: &str) -> bool {
    os::lstat(&r.path(f)).is_some()
}

fn text_of(r: &Repo, f: &str) -> Option<String> {
    os::read(&r.path(f)).ok().map(|d| String::from_utf8_lossy(&d).into_owned())
}

fn id_of(r: &Repo, f: &str) -> Option<Id> {
    Id::parse(text_of(r, f)?.trim().get(..40)?)
}

fn put(r: &Repo, f: &str, s: &str) -> Res<()> {
    os::write(&r.path(f), s.as_bytes())
}

fn forget(r: &Repo, l: &[&str]) {
    for f in l {
        let p = r.path(f);
        if os::lstat(&p).is_some_and(|m| m.kind == FileKind::Dir) {
            for n in os::list(&p).unwrap_or_default() {
                let _ = os::remove(&join(&p, &n));
            }
        }
        let _ = os::remove(&p);
    }
}

/// Sürmekte olan birleştirmenin izleri
const MERGE_STATE: [&str; 6] = ["MERGE_HEAD", "MERGE_MSG", "MERGE_MODE", "CHERRY_PICK_HEAD", "REVERT_HEAD", "SQUASH_MSG"];

fn matched_nothing(f: &str) -> String {
    dil!(format!("'{f}' hiçbir dosyaya uymuyor" => "pathspec '{f}' did not match any files"))
}

// ───────────────────────────── add, rm, mv ─────────────────────────────

pub fn add(p: &Place, a: &[String]) -> Res<i32> {
    let o = parse(a, "A|all u|update f|force n|dry-run v|verbose N|intent-to-add p|patch")?;
    let r = &p.repo;
    r.work()?;
    if o.has("patch") {
        return Err(dil!("parça parça ekleme (-p) desteklenmiyor", "adding hunk by hunk (-p) is not supported").into());
    }
    let mut idx = p.index()?;
    let given = o.everything();
    if given.is_empty() && !o.has("all") && !o.has("update") {
        os::err(dil!("Hangi dosyaların ekleneceğini yazın. Hepsi için: git add .\n", "Nothing specified, nothing added.\nhint: Maybe you wanted to say 'git add .'?\n"));
        return Ok(0);
    }
    let paths = p.paths(&given)?;
    let mut l: BTreeSet<String> = BTreeSet::new();
    let known: BTreeSet<String> = idx.entries.keys().map(|k| k.0.clone()).filter(|f| paths.has(f)).collect();
    if !o.has("update") {
        let mut found = worktree::untracked(r, &idx, &paths, true, false)?;
        if o.has("force") {
            found.extend(worktree::untracked(r, &idx, &paths, true, true)?.into_iter().flat_map(|f| match f.ends_with('/') {
                true => {
                    let mut l = Vec::new();
                    worktree::files_under(r.work().unwrap_or(""), &f, &mut l);
                    l.retain(|f| paths.has(f));
                    l
                }
                false => alloc::vec![f],
            }));
        }
        // Yok sayılan ya da olmayan adlar açıkça söylenir
        for (raw, t) in given.iter().zip(&paths.0) {
            if found.iter().chain(&known).any(|f| Paths::one(t, f.trim_end_matches('/'))) {
                continue;
            }
            match os::lstat(&join(r.work()?, t)) {
                None => return Err(matched_nothing(raw)),
                Some(m) if Ignore::new(r).covers(t, m.kind == FileKind::Dir) => {
                    os::err(&dil!(
                        format!("{raw} yok sayılıyor (.gitignore). Yine de eklemek için: git add -f\n" => "The following paths are ignored by one of your .gitignore files:\n{raw}\nhint: Use -f if you really want to add them.\n")
                    ));
                    return Ok(1);
                }
                Some(_) => {}
            }
        }
        l.extend(found);
    }
    l.extend(known);
    let bar = super::ui::Progress::new(false);
    let n = l.len();
    for (i, f) in l.iter().enumerate() {
        let f = f.trim_end_matches('/');
        if o.has("dry-run") {
            os::out(format!("add '{f}'\n").as_bytes());
            continue;
        }
        if o.has("intent-to-add") {
            if idx.get(f, 0).is_none() {
                let m = os::lstat(&join(r.work()?, f)).ok_or_else(|| matched_nothing(f))?;
                let mut e = Entry::bare(worktree::file_mode(r, &m, None), r.write(Kind::Blob, b"")?);
                e.intent = true;
                idx.insert(f, e);
            }
            continue;
        }
        // Çakışması çözülen dosya da böyle hazırlanır
        if worktree::stage(r, &mut idx, f)? && o.has("verbose") {
            os::out(format!("{} '{f}'\n", if idx.get(f, 0).is_some() { "add" } else { "remove" }).as_bytes());
        }
        if n > 200 {
            bar.show(dil!("Dosyalar ekleniyor", "Adding files"), i + 1, n);
        }
    }
    bar.end();
    idx.save(r)?;
    Ok(0)
}

pub fn rm(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "cached f|force r q|quiet n|dry-run")?;
    let r = &p.repo;
    let mut idx = p.index()?;
    let given = o.everything();
    let written = idx.written;
    let head = worktree::head_files(r)?;
    let mut l = BTreeSet::new();
    for g in &given {
        let t = p.path(g)?;
        let found: Vec<String> = idx.entries.keys().map(|k| k.0.clone()).filter(|f| Paths::one(&t, f)).collect();
        if found.is_empty() {
            return Err(matched_nothing(g));
        }
        if !o.has("r") && !g.contains(['*', '?']) && found.iter().any(|f| *f != t) {
            return Err(dil!(format!("'{g}' bir dizin; silmek için -r gerekir" => "not removing '{g}' recursively without -r")));
        }
        l.extend(found);
    }
    if l.is_empty() {
        return Err(dil!("silinecek dosyaları yazın", "No pathspec was given. Which files should I remove?").into());
    }
    if !o.has("force") {
        for f in &l {
            let Some(e) = idx.entries.get_mut(&(f.clone(), 0)) else { continue };
            let staged = head.get(f) != Some(&(e.mode, e.id));
            let dirty = matches!(worktree::check(r, f, e, written)?, Some(Some(_)));
            if dirty && (staged || !o.has("cached")) || staged && !o.has("cached") {
                return Err(dil!(
                    format!("'{f}' değişmiş. Yalnızca izlemeyi bırakmak için --cached, yine de silmek için -f verin" => "the following file has local modifications:\n    {f}\n(use --cached to keep the file, or -f to force removal)")
                ));
            }
        }
    }
    for f in &l {
        if !o.has("dry-run") {
            idx.remove(f);
            if !o.has("cached") {
                worktree::delete_file(r, f)?;
            }
        }
        if !o.has("quiet") {
            out.line(&format!("rm '{f}'"));
        }
    }
    if !o.has("dry-run") {
        idx.save(r)?;
    }
    Ok(0)
}

pub fn mv(p: &Place, a: &[String]) -> Res<i32> {
    let o = parse(a, "f|force k v|verbose n|dry-run")?;
    let r = &p.repo;
    let l = o.everything();
    let Some((to, from)) = l.split_last().filter(|l| !l.1.is_empty()) else {
        return Err(dil!("kullanım: git mv KAYNAK HEDEF", "usage: git mv SOURCE DESTINATION").into());
    };
    let work = r.work()?;
    let dst = p.path(to)?;
    let into = os::stat(&join(work, &dst)).is_some_and(|m| m.kind == FileKind::Dir) || dst.is_empty();
    if from.len() > 1 && !into {
        return Err(dil!(format!("{to} bir dizin değil" => "destination '{to}' is not a directory")));
    }
    let mut idx = p.index()?;
    for f in from {
        let src = p.path(f)?;
        let d = if into { join(&dst, src.rsplit('/').next().unwrap_or("")) } else { dst.clone() };
        let list: Vec<String> = if idx.get(&src, 0).is_some() { alloc::vec![src.clone()] } else { idx.under(&src) };
        if list.is_empty() {
            return Err(dil!(format!("{f} izlenmiyor" => "not under version control, source={f}")));
        }
        if d == src || d.starts_with(&format!("{src}/")) {
            return Err(dil!(format!("{f} kendi içine taşınamaz" => "can not move '{f}' into itself")));
        }
        if os::lstat(&join(work, &d)).is_some() && !o.has("force") {
            return Err(dil!(format!("{d} zaten var" => "destination exists, source={src}, destination={d}")));
        }
        if o.has("dry-run") {
            continue;
        }
        os::rename(&join(work, &src), &join(work, &d))?;
        for x in list {
            let e = idx.get(&x, 0).unwrap().clone();
            idx.remove(&x);
            idx.insert(&format!("{d}{}", &x[src.len()..]), e);
        }
    }
    idx.save(r)?;
    Ok(0)
}

pub fn clean(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "f|force n|dry-run d x q|quiet")?;
    let dry = o.has("dry-run");
    if !dry && !o.has("force") && p.repo.config.bool("clean.requireforce", true) {
        return Err(dil!("silmek için -f, yalnızca görmek için -n verin", "clean.requireForce defaults to true and neither -n nor -f given; refusing to clean").into());
    }
    let work = p.repo.work()?;
    let idx = p.index()?;
    let paths = p.paths(&o.everything())?;
    let mut l = worktree::untracked(&p.repo, &idx, &paths, false, false)?;
    let ignored = worktree::untracked(&p.repo, &idx, &paths, false, true)?;
    if o.has("x") {
        l.extend(ignored);
        l.sort();
        // `a/` ve `a/b/`: üstteki yeter
        l.dedup_by(|b, a| a.ends_with('/') && b.starts_with(a.as_str()));
    } else {
        // İçinde yok sayılan dosya bulunan dizin olduğu gibi silinemez
        let mut i = 0;
        while i < l.len() {
            let keep: Vec<&str> = ignored.iter().filter_map(|g| g.strip_prefix(l[i].as_str())).collect();
            if !l[i].ends_with('/') || keep.is_empty() {
                i += 1;
                continue;
            }
            let d = l.remove(i);
            for n in os::list(&join(work, &d))? {
                let dir = os::lstat(&join(work, &format!("{d}{n}"))).is_some_and(|m| m.kind == FileKind::Dir);
                let n = if dir { format!("{n}/") } else { n };
                if !keep.contains(&n.as_str()) {
                    l.insert(i, format!("{d}{n}"));
                }
            }
            l[i..].sort();
        }
    }
    for f in l {
        if f.ends_with('/') && (!o.has("d") || os::lstat(&join(work, &format!("{f}.git"))).is_some()) {
            continue;
        }
        if dry {
            out.line(&dil!(format!("Silinecek: {f}" => "Would remove {f}")));
            continue;
        }
        remove_all(&join(work, f.trim_end_matches('/')))?;
        if !o.has("quiet") {
            out.line(&dil!(format!("Siliniyor: {f}" => "Removing {f}")));
        }
    }
    Ok(0)
}

fn remove_all(p: &str) -> Res<()> {
    if os::lstat(p).is_some_and(|m| m.kind == FileKind::Dir) {
        for n in os::list(p)? {
            remove_all(&join(p, &n))?;
        }
    }
    os::remove(p)
}

// ───────────────────────────── commit ─────────────────────────────

/// Satır sonu boşluklarını ve art arda boş satırları atar. `comments`: `#`
/// ile başlayan satırlar da gider.
pub fn tidy(s: &str, comments: bool) -> String {
    let mut out = String::new();
    let mut blank = false;
    for l in s.lines() {
        if comments && l.starts_with('#') {
            continue;
        }
        let l = l.trim_end();
        if l.is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if blank {
            out.push('\n');
        }
        blank = false;
        out += l;
        out.push('\n');
    }
    out
}

pub fn ask_message(r: &Repo, file: &str, start: &str) -> Res<String> {
    put(r, file, start)?;
    let f = r.path(file);
    os::edit(&f)?;
    Ok(tidy(&String::from_utf8_lossy(&os::read(&f)?), true))
}

struct New<'a> {
    parents: Vec<Id>,
    message: &'a str,
    author: Option<String>,
    note: String,
}

/// Hazırlık alanından işleme yazar ve dalı ilerletir.
fn record(r: &Repo, idx: &Index, n: New) -> Res<Id> {
    let committer = r.ident("COMMITTER")?.to_string();
    let c = Commit {
        tree: idx.write_tree(r)?,
        parents: n.parents,
        author: n.author.map_or_else(|| r.ident("AUTHOR").map(|p| p.to_string()), Ok)?,
        committer,
        message: n.message.into(),
    };
    let id = r.write(Kind::Commit, &c.write())?;
    r.update_ref("HEAD", &id, r.head().or(Some(Id::ZERO)), &format!("{}: {}", n.note, c.subject()))?;
    Ok(id)
}

/// `[main abc1234] ileti` ve değişiklik özeti
fn announce(r: &Repo, out: &mut Out, id: &Id, other_author: bool, date: bool) -> Res<()> {
    let c = r.commit(id)?;
    let b = r.branch().unwrap_or_else(|| dil!("ayrık HEAD", "detached HEAD").into());
    let root = if c.parents.is_empty() { dil!(" (ilk işleme)", " (root-commit)") } else { "" };
    out.line(&format!("[{b}{root} {}] {}", r.short(id), c.subject()));
    if other_author {
        let p = Person::parse(&c.author);
        out.line(&dil!(format!(" Yazan: {} <{}>" => " Author: {} <{}>", p.name, p.email)));
    }
    if date {
        let p = Person::parse(&c.author);
        out.line(&dil!(format!(" Tarih: {}" => " Date: {}", p.date())));
    }
    if c.parents.len() < 2 {
        let v = DiffView { shortstat: true, summary: true, ..DiffView::default() };
        let l = history::commit_changes(r, &c, &Paths::default(), &v)?;
        history::write_diff(r, out, &l, &v)?;
    }
    Ok(())
}

pub fn commit(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(
        a,
        "a|all m|message: F|file: amend no-edit edit e allow-empty allow-empty-message q|quiet v|verbose C|reuse-message: author: date: reset-author s|signoff n|no-verify dry-run i|include o|only fixup: squash:",
    )?;
    let r = &p.repo;
    r.work()?;
    let mut idx = p.index()?;
    let paths = o.everything();
    if o.has("all") {
        let l: BTreeSet<String> = idx.entries.keys().map(|k| k.0.clone()).collect();
        for f in l {
            worktree::stage(r, &mut idx, &f)?;
        }
    }
    // Yol verilirse yalnızca onlar işlenir; hazırlananlar yerinde kalır
    let mut later: Option<Index> = None;
    if !paths.is_empty() {
        if exists(r, "MERGE_HEAD") {
            return Err(dil!("birleştirme sürerken tek tek dosya işlenemez", "cannot do a partial commit during a merge.").into());
        }
        let t = p.paths(&paths)?;
        let l: Vec<String> = idx.entries.keys().map(|k| k.0.clone()).filter(|f| t.has(f)).collect();
        if l.is_empty() {
            return Err(matched_nothing(&paths[0]));
        }
        let head = worktree::head_files(r)?;
        let mut only = Index { written: idx.written, ..Index::default() };
        head.iter().for_each(|(f, e)| only.insert(f, Entry::bare(e.0, e.1)));
        for f in l {
            worktree::stage(r, &mut idx, &f)?;
            match idx.get(&f, 0) {
                Some(e) => only.insert(&f, e.clone()),
                None => drop(only.remove(&f)),
            }
        }
        later = Some(core::mem::replace(&mut idx, only));
    }
    if let Some(c) = idx.conflicts().first() {
        idx.conflicts().iter().for_each(|c| out.line(&format!("U\t{c}")));
        os::err(&dil!(
            format!("hata: {c} çakışması çözülmemiş. Düzeltip git add ile hazırlayın.\n" => "error: Committing is not possible because you have unmerged files ({c}).\nhint: Fix them up in the work tree, and then use 'git add <file>'\n")
        ));
        return Ok(128);
    }
    let head = r.head();
    let amend = o.has("amend");
    let old = match (amend, head) {
        (true, None) => return Err(dil!("düzeltilecek bir işleme yok", "You have nothing to amend.").into()),
        (true, Some(h)) => Some(r.commit(&h)?),
        _ => None,
    };
    let merging = id_of(r, "MERGE_HEAD");
    let picking = id_of(r, "CHERRY_PICK_HEAD");
    if amend && (merging.is_some() || picking.is_some()) {
        return Err(dil!("birleştirme sürerken --amend kullanılamaz", "You are in the middle of a merge -- cannot amend.").into());
    }
    let parents = match &old {
        Some(c) => c.parents.clone(),
        None => head.into_iter().chain(merging).collect(),
    };
    let tree = idx.write_tree(r)?;
    // --amend'de yeni hal, bir önceki işlemeyle karşılaştırılır
    let base = parents.first().map(|b| r.commit(b)).transpose()?.map(|c| c.tree);
    let unchanged = base == Some(tree) || base.is_none() && idx.files().is_empty();
    if unchanged && !o.has("allow-empty") && merging.is_none() && !(amend && old.as_ref().is_some_and(|c| c.tree == tree)) {
        let mut s = worktree::status(r, &mut idx, &Paths::default(), false)?;
        if amend {
            s = Status { staged: Vec::new(), ..s };
        }
        write_status(p, out, &s, false)?;
        return Ok(1);
    }
    let reuse = o.get("reuse-message").map(|c| r.resolve_commit(c).and_then(|c| r.commit(&c))).transpose()?;
    let marker = |k: &str| o.get(k).map(|c| r.resolve_commit(c).and_then(|c| r.commit(&c)).map(|c| format!("{k}! {}\n", c.subject()))).transpose();
    let mut given = if o.has("message") {
        Some(o.all("message").collect::<Vec<_>>().join("\n\n"))
    } else if let Some(f) = o.get("file") {
        let d = if f == "-" { os::stdin_all() } else { os::read(f)? };
        Some(String::from_utf8_lossy(&d).into_owned())
    } else if let Some(m) = marker("fixup")?.or(marker("squash")?) {
        Some(m)
    } else if let Some(c) = &reuse {
        Some(c.message.clone())
    } else if amend && o.has("no-edit") {
        old.as_ref().map(|c| c.message.clone())
    } else {
        None
    };
    let sign = if o.has("signoff") { Some(format!("Signed-off-by: {}", r.ident("COMMITTER").map(|p| format!("{} <{}>", p.name, p.email))?)) } else { None };
    if let (Some(m), Some(s)) = (&mut given, &sign) {
        *m = with_trailer(m, s);
    }
    let message = match given {
        Some(m) if !o.has("edit") && !o.has("e") => tidy(&m, false),
        m => {
            let mut start = m.or_else(|| old.as_ref().map(|c| c.message.clone())).or_else(|| text_of(r, "MERGE_MSG")).or_else(|| text_of(r, "SQUASH_MSG")).unwrap_or_default();
            if let Some(s) = sign.filter(|_| !o.has("message")) {
                start = with_trailer(&start, &s);
            }
            if o.has("no-edit") {
                tidy(&start, true)
            } else {
                let mut s = Out::default();
                let st = worktree::status(r, &mut idx, &Paths::default(), false)?;
                write_status(p, &mut s, &st, true)?;
                let notes: String = String::from_utf8_lossy(&core::mem::take(&mut s.buf))
                    .trim_end()
                    .lines()
                    .map(|l| if l.is_empty() || l.starts_with('\t') { format!("#{l}\n") } else { format!("# {l}\n") })
                    .collect();
                let head = dil!(
                    "# İşlemenin iletisini yazın. '#' ile başlayan satırlar atılır;\n# boş ileti işlemeyi iptal eder.\n#\n",
                    "# Please enter the commit message for your changes. Lines starting\n# with '#' will be ignored, and an empty message aborts the commit.\n#\n"
                );
                ask_message(r, "COMMIT_EDITMSG", &format!("{start}\n{head}{notes}"))?
            }
        }
    };
    if message.trim().is_empty() && !o.has("allow-empty-message") {
        os::err(dil!("İleti boş, işleme iptal edildi.\n", "Aborting commit due to empty commit message.\n"));
        return Ok(1);
    }
    let picked = picking.map(|c| r.commit(&c)).transpose()?;
    let author = match o.get("author") {
        Some(s) => {
            let who = Person::parse(s);
            if who.name.is_empty() || !s.contains('<') {
                return Err(dil!(format!("--author 'Ad <posta>' biçiminde olmalı: {s}" => "--author '{s}' is not 'Name <email>'")));
            }
            let now = r.ident("AUTHOR").unwrap_or(Person { time: os::now(), zone: os::zone(os::now()), ..Person::default() });
            Some(Person { time: now.time, zone: now.zone, ..who }.to_string())
        }
        None if o.has("reset-author") => None,
        None => old.as_ref().or(picked.as_ref()).or(reuse.as_ref()).map(|c| c.author.clone()),
    };
    let foreign = author.as_ref().is_some_and(|a| r.ident("COMMITTER").is_ok_and(|c| Person::parse(a).email != c.email || Person::parse(a).name != c.name));
    if o.has("dry-run") {
        let s = worktree::status(r, &mut idx, &Paths::default(), false)?;
        write_status(p, out, &s, false)?;
        return Ok(0);
    }
    let note = if amend {
        "commit (amend)"
    } else if merging.is_some() {
        "commit (merge)"
    } else if picking.is_some() {
        "commit (cherry-pick)"
    } else if head.is_none() {
        "commit (initial)"
    } else {
        "commit"
    };
    // Önce dizin: işleme yazılıp dizin kaydedilemezse geçmiş ilerlememiş olsun
    let keep = later.as_ref().unwrap_or(&idx);
    keep.save(r)?;
    let id = record(r, &idx, New { parents, message: &message, author, note: note.into() })?;
    forget(r, &MERGE_STATE);
    if !o.has("quiet") {
        announce(r, out, &id, foreign, amend || o.has("author") || reuse.is_some() || picked.is_some())?;
    }
    Ok(0)
}

/// İletinin sonuna `Signed-off-by:` gibi bir satır ekler.
fn with_trailer(m: &str, s: &str) -> String {
    let m = m.trim_end();
    if m.lines().any(|l| l == s) {
        return format!("{m}\n");
    }
    let last = m.rsplit("\n\n").next().unwrap_or("");
    let trailers = m.contains("\n\n") && last.lines().all(|l| l.split_once(": ").is_some_and(|(k, _)| !k.contains(' ')));
    format!("{m}{}{s}\n", if trailers { "\n" } else { "\n\n" })
}

// ───────────────────────────── Dallar arasında ─────────────────────────────

fn busy(r: &Repo) -> Res<()> {
    for (f, tr, en) in [
        ("MERGE_HEAD", "birleştirme sürüyor", "you are in the middle of a merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick sürüyor", "you are in the middle of a cherry-pick"),
        ("REVERT_HEAD", "revert sürüyor", "you are in the middle of a revert"),
        ("rebase-merge", "rebase sürüyor", "you are in the middle of a rebase"),
    ] {
        if exists(r, f) {
            return Err(if crate::dil::en() { en } else { tr }.into());
        }
    }
    Ok(())
}

/// HEAD'i başka dala ya da işlemeye taşır.
fn go(p: &Place, out: &mut Out, target: &str, o: &Args, create: Option<(&str, bool)>, detach: bool) -> Res<i32> {
    let r = &p.repo;
    let quiet = o.has("quiet");
    let force = o.has("force");
    if !force {
        busy(r)?;
    }
    let was = r.branch();
    let head = r.head();
    let name = if target == "-" { r.previous(1)? } else { target.to_string() };
    // Henüz işlemesi olmayan depoda yeni dal
    if head.is_none()
        && name == "HEAD"
        && let Some((n, _)) = create
    {
        r.set_head(&format!("refs/heads/{n}"), "")?;
        os::err(&dil!(format!("Yeni '{n}' dalına geçildi\n" => "Switched to a new branch '{n}'\n")));
        return Ok(0);
    }
    let full = format!("refs/heads/{name}");
    let branch = if create.is_none() && !detach && r.read_ref(&full).is_some() { Some(name.clone()) } else { None };
    let id = match &branch {
        Some(_) => r.read_ref(&full).unwrap(),
        None => r.resolve_commit(&name)?,
    };
    if let Some((n, over)) = create {
        check_branch(n)?;
        if r.read_ref(&format!("refs/heads/{n}")).is_some() && !over {
            return Err(dil!(format!("'{n}' dalı zaten var" => "a branch named '{n}' already exists")));
        }
    }
    let mut idx = p.index()?;
    let old = tree_of(r, head.as_ref())?;
    let new = if head == Some(id) { old.clone() } else { tree_of(r, Some(&id))? };
    worktree::switch(r, &mut idx, &old, &new, force)?;
    idx.save(r)?;
    let from = was.clone().or(head.map(|h| h.to_string())).unwrap_or_default();
    if was.is_none()
        && let Some(h) = head.filter(|h| *h != id && !quiet)
    {
        os::err(&dil!(format!("Önceki HEAD: {} {}\n" => "Previous HEAD position was {} {}\n", r.short(&h), r.commit(&h)?.subject())));
    }
    if force {
        forget(r, &MERGE_STATE);
    }
    match (create, &branch) {
        (Some((n, _)), _) => {
            let full = format!("refs/heads/{n}");
            let had = r.read_ref(&full);
            if had != Some(id) {
                r.update_ref(&full, &id, had, &format!("branch: Created from {name}"))?;
            }
            r.set_head(&full, &format!("checkout: moving from {from} to {n}"))?;
            if !quiet {
                os::err(&if had.is_some() {
                    dil!(format!("'{n}' dalı sıfırlandı ve o dala geçildi\n" => "Switched to and reset branch '{n}'\n"))
                } else {
                    dil!(format!("Yeni '{n}' dalına geçildi\n" => "Switched to a new branch '{n}'\n"))
                });
            }
            if !o.has("no-track") {
                track(r, n, &name, o.has("track"))?;
            }
        }
        (None, Some(b)) => {
            let same = was.as_ref() == Some(b);
            r.set_head(&full, &format!("checkout: moving from {from} to {b}"))?;
            if !quiet {
                os::err(&if same {
                    dil!(format!("Zaten '{b}' dalındasınız\n" => "Already on '{b}'\n"))
                } else {
                    dil!(format!("'{b}' dalına geçildi\n" => "Switched to branch '{b}'\n"))
                });
            }
        }
        (None, None) => {
            r.set_head(&id.to_string(), &format!("checkout: moving from {from} to {name}"))?;
            if !quiet {
                if was.is_some() && !detach && r.config.bool("advice.detachedhead", true) {
                    os::err(&dil!(
                        format!("Not: '{name}' için dal açık değil (ayrık HEAD). Burada yaptığınız işlemeleri\nkorumak isterseniz bir dal açın: git switch -c YENİ-DAL\n\n" => "Note: switching to '{name}'.\n\nYou are in 'detached HEAD' state. To keep commits you make here, create a\nbranch with: git switch -c <new-branch-name>\n\n")
                    ));
                }
                os::err(&dil!(format!("HEAD şimdi burada: {} {}\n" => "HEAD is now at {} {}\n", r.short(&id), r.commit(&id)?.subject())));
            }
        }
    }
    if !quiet {
        // Taşınan değişiklikler
        if create.is_some() && head == Some(id) {
            return Ok(0);
        }
        let s = worktree::status(r, &mut idx, &Paths::default(), false)?;
        let mut l: Vec<(String, char)> = s.staged.iter().chain(&s.changed).map(|d| (d.path().to_string(), if d.letter() == 'R' { 'A' } else { d.letter() })).collect();
        l.sort();
        l.dedup_by(|a, b| a.0 == b.0);
        l.iter().for_each(|(f, c)| out.line(&format!("{c}\t{f}")));
        if branch.is_some()
            && let Some(t) = tracking_note(r)?
        {
            out.text(&t);
        }
    }
    Ok(0)
}

/// Yalnızca bir uzak depoda bulunan dal: (yerel ad, `origin/ad`)
fn remote_only(r: &Repo, name: &str) -> Option<String> {
    let l: Vec<String> = r.refs("refs/remotes/").into_keys().filter(|n| n["refs/remotes/".len()..].split_once('/').is_some_and(|x| x.1 == name)).collect();
    match l.as_slice() {
        [one] if name != "HEAD" => Some(brief(one).into()),
        _ => None,
    }
}

const GO_SPEC: &str = "b: B: c|create: C|force-create: f|discard-changes|force q|quiet d|detach t|track no-track ours theirs orphan: p|patch";

pub fn checkout(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, GO_SPEC)?;
    let r = &p.repo;
    if let Some(n) = o.get("orphan") {
        return orphan(p, n);
    }
    let create = o.get("b").map(|b| (b, false)).or(o.get("B").map(|b| (b, true)));
    if create.is_some() {
        return go(p, out, o.rest.first().map_or("HEAD", |s| s.as_str()), &o, create, false);
    }
    let first = o.rest.first().cloned();
    let is_rev = |s: &str| s == "-" || r.read_ref(&format!("refs/heads/{s}")).is_some() || r.resolve(s).is_ok();
    let paths: Vec<String>;
    let from = match (&first, &o.after) {
        (None, None) => {
            // Yalnızca durum
            return go(p, out, "HEAD", &o, None, true).or_else(|_| Ok(0));
        }
        (None, Some(l)) => {
            paths = l.clone();
            None
        }
        (Some(f), Some(l)) if !l.is_empty() => {
            paths = o.rest[1..].iter().chain(l).cloned().collect();
            Some(f.clone())
        }
        (Some(f), _) if is_rev(f) && o.rest.len() == 1 => return go(p, out, f, &o, None, o.has("detach")),
        (Some(f), _) if is_rev(f) => {
            paths = o.rest[1..].to_vec();
            Some(f.clone())
        }
        (Some(f), _) => {
            let here = p.path(f).is_ok_and(|t| p.index().is_ok_and(|i| i.entries.keys().any(|k| Paths::one(&t, &k.0))));
            if !here
                && o.rest.len() == 1
                && let Some(u) = remote_only(r, f)
            {
                return go(p, out, &u, &o, Some((f, false)), false);
            }
            paths = o.rest.clone();
            None
        }
    };
    if o.has("ours") || o.has("theirs") {
        return pick_side(p, &paths, if o.has("ours") { 2 } else { 3 });
    }
    let n = put_back(p, from.as_deref(), &paths, from.is_some(), true)?;
    if o.after.is_some() || o.has("quiet") {
        return Ok(0);
    }
    let what = from.map(|f| r.resolve(&f).and_then(|i| r.peel(&i, Kind::Tree)).map(|i| r.short(&i))).transpose()?;
    let s = if n == 1 { "" } else { "s" };
    os::err(&match what {
        Some(c) => dil!(format!("{n} yol {c} işlemesinden güncellendi\n" => "Updated {n} path{s} from {c}\n")),
        None => dil!(format!("{n} yol hazırlık alanından güncellendi\n" => "Updated {n} path{s} from the index\n")),
    });
    Ok(0)
}

fn orphan(p: &Place, n: &str) -> Res<i32> {
    check_branch(n)?;
    if p.repo.read_ref(&format!("refs/heads/{n}")).is_some() {
        return Err(dil!(format!("'{n}' dalı zaten var" => "a branch named '{n}' already exists")));
    }
    p.repo.set_head(&format!("refs/heads/{n}"), "")?;
    os::err(&dil!(format!("Yeni '{n}' dalına geçildi\n" => "Switched to a new branch '{n}'\n")));
    Ok(0)
}

pub fn switch(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, GO_SPEC)?;
    let r = &p.repo;
    if let Some(n) = o.get("orphan") {
        return orphan(p, n);
    }
    let create = o.get("create").map(|b| (b, false)).or(o.get("force-create").map(|b| (b, true)));
    if create.is_some() {
        return go(p, out, o.rest.first().map_or("HEAD", |s| s.as_str()), &o, create, false);
    }
    let Some(n) = o.rest.first() else { return Err(dil!("dalın adını yazın", "missing branch or commit argument").into()) };
    if o.has("detach") {
        return go(p, out, n, &o, None, true);
    }
    if n != "-" && r.read_ref(&format!("refs/heads/{n}")).is_none() {
        if let Some(u) = remote_only(r, n) {
            return go(p, out, &u, &o, Some((n, false)), false);
        }
        return Err(if r.resolve(n).is_ok() {
            dil!(
                format!("'{n}' bir dal değil. İşlemeye gitmek için: git switch --detach {n}" => "a branch is expected, got '{n}'\nIf you want to detach HEAD at the commit, try again with the --detach option.")
            )
        } else {
            dil!(format!("'{n}' diye bir dal yok. Yeni dal açmak için: git switch -c {n}" => "invalid reference: {n}"))
        });
    }
    go(p, out, n, &o, None, false)
}

/// Çakışan dosyada bir yanı seçer (2: bizimki, 3: onlarınki).
fn pick_side(p: &Place, paths: &[String], stage: u16) -> Res<i32> {
    let t = p.paths(paths)?;
    let idx = p.index()?;
    let l: BTreeSet<&str> = idx.conflicts().into_iter().filter(|f| t.has(f)).collect();
    for f in &l {
        let e = idx.get(f, stage).ok_or_else(|| dil!(format!("{f} bu yanda yok" => "path '{f}' does not have that version")))?;
        worktree::write_file(&p.repo, f, e.mode, &e.id)?;
    }
    os::err(&dil!(format!("{} yol güncellendi\n" => "Updated {} path(s) from the index\n", l.len())));
    Ok(0)
}

/// Dosyaları bir sürümden ya da hazırlık alanından geri koyar.
fn put_back(p: &Place, from: Option<&str>, given: &[String], staged: bool, worktree_too: bool) -> Res<usize> {
    let r = &p.repo;
    let paths = p.paths(given)?;
    let mut idx = p.index()?;
    let src: Files = match from {
        Some(s) => r.files(&r.peel(&r.resolve(s)?, Kind::Tree)?)?,
        None => idx.files(),
    };
    for (raw, t) in given.iter().zip(&paths.0) {
        let known = src.keys().chain(idx.entries.keys().map(|k| &k.0)).any(|f| Paths::one(t, f));
        if !known {
            return Err(matched_nothing(raw));
        }
    }
    if from.is_none()
        && let Some(c) = idx.conflicts().into_iter().find(|f| paths.has(f))
    {
        return Err(dil!(format!("{c} çakışması çözülmemiş (--ours ya da --theirs verin)" => "path '{c}' is unmerged")));
    }
    let written = idx.written;
    let mut n = 0;
    // Kaynakta olmayan ama izlenenler: kaynak bir sürümse silinir
    if from.is_some() {
        let gone: Vec<String> = idx.entries.keys().map(|k| k.0.clone()).filter(|f| paths.has(f) && !src.contains_key(f)).collect();
        for f in gone {
            if staged {
                idx.remove(&f);
            }
            if worktree_too {
                worktree::delete_file(r, &f)?;
            }
            n += 1;
        }
    }
    for (f, (m, id)) in src.iter().filter(|f| paths.has(f.0)) {
        let same = match idx.entries.get_mut(&(f.clone(), 0)) {
            Some(e) if (e.mode, e.id) == (*m, *id) => {
                if !worktree_too || worktree::check(r, f, e, written)?.is_none() {
                    continue;
                }
                true
            }
            _ => false,
        };
        n += 1;
        let e = if worktree_too { worktree::write_file(r, f, *m, id)? } else { Entry::bare(*m, *id) };
        if staged || same {
            idx.insert(f, e);
        }
    }
    idx.save(r)?;
    Ok(n)
}

pub fn restore(p: &Place, a: &[String]) -> Res<i32> {
    let o = parse(a, "S|staged W|worktree s|source: ours theirs q|quiet p|patch")?;
    let l = o.everything();
    if l.is_empty() {
        return Err(dil!("geri alınacak dosyaları yazın", "you must specify path(s) to restore").into());
    }
    if o.has("ours") || o.has("theirs") {
        return pick_side(p, &l, if o.has("ours") { 2 } else { 3 });
    }
    let staged = o.has("staged");
    let from = o.get("source").or(staged.then_some("HEAD"));
    if staged && p.repo.head().is_none() {
        let paths = p.paths(&l)?;
        let mut idx = p.index()?;
        idx.entries.retain(|k, _| !paths.has(&k.0));
        return idx.save(&p.repo).map(|_| 0);
    }
    put_back(p, from, &l, staged, !staged || o.has("worktree"))?;
    Ok(0)
}

pub fn reset(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "soft mixed hard merge keep q|quiet p|patch")?;
    let r = &p.repo;
    let mut rest = o.rest.clone();
    let mut paths = o.after.clone().unwrap_or_default();
    let mut target = "HEAD".to_string();
    if !rest.is_empty() && r.resolve(&rest[0]).is_ok() {
        target = rest.remove(0);
    }
    rest.append(&mut paths);
    if !rest.is_empty() {
        if o.has("hard") || o.has("soft") {
            return Err(dil!("dosya adıyla --hard ya da --soft kullanılamaz", "Cannot do hard or soft reset with paths.").into());
        }
        if r.head().is_none() {
            let t = p.paths(&rest)?;
            let mut idx = p.index()?;
            idx.entries.retain(|k, _| !t.has(&k.0));
            idx.save(r)?;
        } else {
            put_back(p, Some(&target), &rest, true, false)?;
        }
        return report_unstaged(p, out, o.has("quiet"));
    }
    if o.has("soft") && exists(r, "MERGE_HEAD") {
        return Err(dil!("birleştirme sürerken --soft kullanılamaz", "Cannot do a soft reset in the middle of a merge.").into());
    }
    let id = r.resolve_commit(&target)?;
    let head = r.head_or_fail()?;
    let mut idx = p.index()?;
    let new = tree_of(r, Some(&id))?;
    if o.has("hard") {
        worktree::switch(r, &mut idx, &tree_of(r, Some(&head))?, &new, true)?;
        idx.save(r)?;
    } else if o.has("keep") || o.has("merge") {
        worktree::switch(r, &mut idx, &tree_of(r, Some(&head))?, &new, false)?;
        idx.save(r)?;
    } else if !o.has("soft") {
        let l: Vec<String> = idx.entries.keys().map(|k| k.0.clone()).filter(|f| !new.contains_key(f)).collect();
        l.iter().for_each(|f| {
            idx.remove(f);
        });
        for (f, (m, i)) in &new {
            if idx.get(f, 0).is_none_or(|e| (e.mode, e.id) != (*m, *i) || e.intent) {
                idx.insert(f, Entry::bare(*m, *i));
            }
        }
        idx.save(r)?;
    }
    put(r, "ORIG_HEAD", &format!("{head}\n"))?;
    r.update_ref("HEAD", &id, Some(head), &format!("reset: moving to {target}"))?;
    if !o.has("soft") {
        forget(r, &MERGE_STATE);
    }
    if o.has("hard") {
        if !o.has("quiet") {
            out.line(&dil!(format!("HEAD şimdi burada: {} {}" => "HEAD is now at {} {}", r.short(&id), r.commit(&id)?.subject())));
        }
        return Ok(0);
    }
    if o.has("soft") { Ok(0) } else { report_unstaged(p, out, o.has("quiet")) }
}

fn report_unstaged(p: &Place, out: &mut Out, quiet: bool) -> Res<i32> {
    let mut idx = p.index()?;
    let l = if p.repo.work.is_some() && !quiet { worktree::unstaged(&p.repo, &mut idx, &Paths::default())? } else { Vec::new() };
    if !l.is_empty() {
        out.line(dil!("Hazırlık alanından çıkan değişiklikler:", "Unstaged changes after reset:"));
        l.iter().for_each(|d| out.line(&format!("{}\t{}", d.letter(), d.path())));
    }
    Ok(0)
}

// ───────────────────────────── Birleştirme ─────────────────────────────

/// Birleştirme sonucunu bildirir; çakışma varsa `false`.
fn tell(m: &Merged, out: &mut Out) -> bool {
    m.notes.iter().for_each(|n| out.line(n));
    m.conflicts.is_empty()
}

fn show_stat(r: &Repo, out: &mut Out, a: &Files, b: &Files) -> Res<()> {
    let v = DiffView { stat: true, summary: true, ..DiffView::default() };
    let l = between(r, a, b, &Paths::default(), &v);
    history::write_diff(r, out, &l, &v)
}

/// Hazırlık alanında HEAD'den farklı bir şey olmamalı
fn clean_index(r: &Repo, idx: &Index) -> Res<()> {
    if !idx.conflicts().is_empty() {
        return Err(dil!("çözülmemiş çakışmalar var; önce düzeltip işleyin", "you have unmerged files; fix them up and commit first").into());
    }
    let l = compare(&worktree::head_files(r)?, &idx.files());
    if l.is_empty() {
        return Ok(());
    }
    let names: String = l.iter().map(|d| format!("\t{}\n", d.path())).collect();
    Err(dil!(
        format!("hazırlanmış ama işlenmemiş değişiklikler var:\n{names}Önce işleyin (commit) ya da bir kenara koyun (stash)." => "your index contains uncommitted changes:\n{names}Please commit or stash them.")
    ))
}

pub fn merge(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "abort continue quit ff ff-only no-ff squash no-commit commit m|message: no-edit edit e q|quiet s|strategy: X: stat n|no-stat allow-unrelated-histories")?;
    let r = &p.repo;
    if o.has("abort") {
        if !exists(r, "MERGE_HEAD") {
            return Err(dil!("sürmekte olan bir birleştirme yok", "There is no merge to abort (MERGE_HEAD missing).").into());
        }
        abort(p, None)?;
        return Ok(0);
    }
    if o.has("continue") {
        if !exists(r, "MERGE_HEAD") {
            return Err(dil!("sürmekte olan bir birleştirme yok", "There is no merge in progress (MERGE_HEAD missing).").into());
        }
        return commit(p, &["--no-edit".into()], out);
    }
    let Some(name) = o.rest.first() else { return Err(dil!("birleştirilecek dalı yazın", "No commit specified to merge").into()) };
    if o.rest.len() > 1 {
        return Err(dil!("aynı anda tek dal birleştirilir", "only one branch can be merged at a time").into());
    }
    let id = r.resolve_commit(name)?;
    let title = match r.full_name(name) {
        Some(f) if f.starts_with("refs/heads/") => format!("Merge branch '{}'", brief(&f)),
        Some(f) if f.starts_with("refs/remotes/") => format!("Merge remote-tracking branch '{}'", brief(&f)),
        Some(f) if f.starts_with("refs/tags/") => format!("Merge tag '{}'", brief(&f)),
        _ => format!("Merge commit '{name}'"),
    };
    merge_commit(p, out, &id, name, &title, &format!("merge {name}"), &o)
}

fn merge_commit(p: &Place, out: &mut Out, id: &Id, name: &str, title: &str, note: &str, o: &Args) -> Res<i32> {
    let r = &p.repo;
    busy(r)?;
    let quiet = o.has("quiet");
    let mut idx = p.index()?;
    let Some(head) = r.head() else {
        // Boş dal: olduğu gibi alınır
        let new = tree_of(r, Some(id))?;
        worktree::switch(r, &mut idx, &Files::new(), &new, false)?;
        idx.save(r)?;
        r.update_ref("HEAD", id, None, "initial pull")?;
        return Ok(0);
    };
    if r.is_ancestor(id, &head)? {
        out.line(dil!("Zaten güncel.", "Already up to date."));
        return Ok(0);
    }
    let old = tree_of(r, Some(&head))?;
    let ahead = r.is_ancestor(&head, id)?;
    if ahead && !o.has("no-ff") && !o.has("squash") {
        if !quiet {
            out.line(&dil!(format!("Güncelleniyor: {}..{}" => "Updating {}..{}", r.short(&head), r.short(id))));
        }
        let new = tree_of(r, Some(id))?;
        worktree::switch(r, &mut idx, &old, &new, false)?;
        idx.save(r)?;
        put(r, "ORIG_HEAD", &format!("{head}\n"))?;
        r.update_ref("HEAD", id, Some(head), &format!("{note}: Fast-forward"))?;
        if !quiet {
            out.line(dil!("İleri sarıldı", "Fast-forward"));
            show_stat(r, out, &old, &new)?;
        }
        return Ok(0);
    }
    if o.has("ff-only") {
        return Err(dil!("ileri sarılamıyor (dallar ayrılmış)", "Not possible to fast-forward, aborting.").into());
    }
    clean_index(r, &idx)?;
    let bases = r.merge_bases(&head, id)?;
    if bases.is_empty() && !o.has("allow-unrelated-histories") {
        return Err(dil!("iki dalın ortak geçmişi yok (yine de: --allow-unrelated-histories)", "refusing to merge unrelated histories").into());
    }
    let into = r.branch().filter(|b| b != "main" && b != "master").map(|b| format!(" into {b}")).unwrap_or_default();
    let mut message = match o.get("message") {
        Some(_) => tidy(&o.all("message").collect::<Vec<_>>().join("\n\n"), false),
        None => format!("{title}{into}\n"),
    };
    let base = merge::base_files(r, &bases, 0)?;
    let theirs = tree_of(r, Some(id))?;
    let m = merge_files(r, &base, &old, &theirs, Marks { ours: "HEAD", theirs: name, base: &merge::base_name(r, &bases) })?;
    merge::apply(r, &mut idx, &old, &m)?;
    put(r, "ORIG_HEAD", &format!("{head}\n"))?;
    let ok = tell(&m, out);
    if o.has("squash") {
        put(r, "SQUASH_MSG", &format!("Squashed commit of the following:\n\n{}", squash_text(r, id, &head)?))?;
        out.line(dil!("Birleştirme hazır, işlenmedi (--squash)", "Squash commit -- not updating HEAD"));
        return if ok { Ok(0) } else { failed(out) };
    }
    if !ok || o.has("no-commit") {
        put(r, "MERGE_HEAD", &format!("{id}\n"))?;
        put(r, "MERGE_MODE", if o.has("no-ff") { "no-ff" } else { "" })?;
        if !ok {
            message += &conflict_list(&m);
        }
        put(r, "MERGE_MSG", &message)?;
        if ok {
            out.line(dil!("Birleştirme sorunsuz; istediğiniz gibi işlenmeden durduruldu", "Automatic merge went well; stopped before committing as requested"));
            return Ok(0);
        }
        return failed(out);
    }
    if (o.has("edit") || o.has("e")) && !o.has("message") {
        message = ask_message(r, "MERGE_MSG", &message)?;
        forget(r, &["MERGE_MSG"]);
    }
    let committer = r.ident("COMMITTER")?.to_string();
    let c = Commit { tree: idx.write_tree(r)?, parents: alloc::vec![head, *id], author: r.ident("AUTHOR")?.to_string(), committer, message };
    let new = r.write(Kind::Commit, &c.write())?;
    r.update_ref("HEAD", &new, Some(head), &format!("{note}: Merge made by the 'ort' strategy."))?;
    if !quiet {
        out.line(dil!("Birleştirildi ('ort' yöntemi).", "Merge made by the 'ort' strategy."));
        show_stat(r, out, &old, &m.files)?;
    }
    Ok(0)
}

fn failed(out: &mut Out) -> Res<i32> {
    out.line(dil!("Kendiliğinden birleştirilemedi; çakışmaları düzeltip sonucu işleyin.", "Automatic merge failed; fix conflicts and then commit the result."));
    Ok(1)
}

fn conflict_list(m: &Merged) -> String {
    format!("\n# Conflicts:\n{}", m.conflicts.keys().map(|c| format!("#\t{c}\n")).collect::<String>())
}

fn squash_text(r: &Repo, id: &Id, head: &Id) -> Res<String> {
    let mut o = Out::default();
    for (i, c) in r.walk(&[*id], &[*head])?.enumerate() {
        let (id, c) = c?;
        if i > 0 {
            o.line("");
        }
        history::write_commit(r, &mut o, &id, &c, &Default::default());
    }
    Ok(String::from_utf8_lossy(&core::mem::take(&mut o.buf)).into_owned())
}

/// Çakışan işi bırakıp `to`ya (yoksa HEAD'e) döner. Birleştirmeyle ilgisi
/// olmayan değişiklikler korunur.
fn abort(p: &Place, to: Option<Id>) -> Res<()> {
    let r = &p.repo;
    let head = r.head_or_fail()?;
    let goal = to.unwrap_or(head);
    let mut idx = p.index()?;
    let old = tree_of(r, Some(&head))?;
    let new = tree_of(r, Some(&goal))?;
    // Birleştirmenin dokunduğu dosyalar hazırlık alanında HEAD'den farklıdır
    let mut touched: BTreeSet<String> = idx.conflicts().into_iter().map(String::from).collect();
    touched.extend(compare(&old, &idx.files()).iter().map(|d| d.path().to_string()));
    touched.extend(compare(&old, &new).iter().map(|d| d.path().to_string()));
    for f in touched {
        idx.remove(&f);
        match new.get(&f) {
            Some((m, i)) => {
                let e = worktree::write_file(r, &f, *m, i)?;
                idx.insert(&f, e);
            }
            None => worktree::delete_file(r, &f)?,
        }
    }
    idx.save(r)?;
    r.update_ref("HEAD", &goal, Some(head), &format!("reset: moving to {}", if goal == head { "HEAD".into() } else { goal.to_string() }))?;
    forget(r, &MERGE_STATE);
    Ok(())
}

pub fn pull(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(
        a,
        "r|rebase? no-rebase ff ff-only no-ff q|quiet p|prune t|tags depth: unshallow f|force v|verbose no-edit edit e squash no-commit m|message: allow-unrelated-histories",
    )?;
    let r = &p.repo;
    busy(r)?;
    let remote = o.rest.first().cloned().unwrap_or_else(|| sync::default_remote(r));
    let specs = o.rest.get(1..).unwrap_or(&[]).to_vec();
    let up = r.branch().and_then(|b| r.upstream(&b)).filter(|u| u.0 == remote);
    let got = sync::fetch(r, &remote, &specs, &fetch_options(&o)?)?;
    let (n, id) = if !specs.is_empty() {
        got.first().cloned().ok_or_else(|| dil!("getirilen bir dal yok", "nothing was fetched").to_string())?
    } else {
        let Some(u) = up else {
            return Err(dil!(
                "bu dal bir uzak dalı izlemiyor. Hangisi olduğunu yazın: git pull origin DAL",
                "There is no tracking information for the current branch.\nPlease specify which branch you want to merge with: git pull <remote> <branch>"
            )
            .into());
        };
        let id = r.read_ref(&u.2).ok_or_else(|| dil!(format!("uzakta '{}' dalı yok" => "the remote has no branch '{}'", brief(&u.1))))?;
        (u.1, id)
    };
    let id = r.peel(&id, Kind::Commit)?;
    let note = a.iter().fold(String::from("pull"), |s, a| s + " " + a);
    let rebase = o.has("rebase") && o.get("rebase") != Some("false") || !o.has("no-rebase") && !o.has("no-ff") && r.config.bool("pull.rebase", false);
    if let Some(h) = r.head()
        && !r.is_ancestor(&h, &id)?
        && !r.is_ancestor(&id, &h)?
        && !rebase
        && !["no-rebase", "no-ff", "ff", "ff-only", "squash"].iter().any(|f| o.has(f))
        && r.config.get("pull.rebase").is_none()
        && r.config.get("pull.ff").is_none()
    {
        return Err(dil!(
            "dallar ayrılmış; nasıl birleştirileceğini seçin:\n  git pull --no-rebase   (birleştirme işlemesi)\n  git pull --rebase      (sizinkiler üstte)\n  git pull --ff-only     (yalnızca ileri sar)\nKalıcı seçim: git config pull.rebase true ya da false",
            "Need to specify how to reconcile divergent branches:\n  git pull --no-rebase   (merge)\n  git pull --rebase      (rebase)\n  git pull --ff-only     (fast-forward only)\nTo make it permanent: git config pull.rebase true or false"
        )
        .into());
    }
    if rebase {
        if r.head().is_none_or(|h| r.is_ancestor(&h, &id).unwrap_or(false)) {
            return merge_commit(p, out, &id, "", "", &note, &o);
        }
        return rebase_onto(p, out, &id, (&id, &id.to_string()), None, &note);
    }
    let url = sync::address(r, &remote)?.0;
    let title = if n.starts_with("refs/heads/") {
        format!("Merge branch '{}' of {}", brief(&n), super::remote::public_url(&url))
    } else {
        format!("Merge {} of {}", brief(&n), super::remote::public_url(&url))
    };
    merge_commit(p, out, &id, &id.to_string(), title.trim_end_matches(".git"), &note, &o)
}

// ───────────────────────────── cherry-pick, revert, rebase ─────────────────────────────

/// İşlemenin değişikliğini hazırlık alanına ve çalışma ağacına uygular.
fn apply_change(r: &Repo, idx: &mut Index, id: &Id, undo: bool, parent: usize) -> Res<Merged> {
    let c = r.commit(id)?;
    let before = tree_of(r, c.parents.get(parent.max(1) - 1))?;
    let after = r.files(&c.tree)?;
    let ours = idx.files();
    let label = format!("{} ({})", r.short(id), c.subject());
    let parent = format!("parent of {label}");
    let (base, theirs) = if undo { (&after, &before) } else { (&before, &after) };
    let (label, parent) = if undo { (&parent, &label) } else { (&label, &parent) };
    let m = merge_files(r, base, &ours, theirs, Marks { ours: "HEAD", theirs: label, base: parent })?;
    merge::apply(r, idx, &ours, &m)?;
    Ok(m)
}

pub fn cherry_pick(p: &Place, a: &[String], out: &mut Out, undo: bool) -> Res<i32> {
    let o = parse(a, "n|no-commit x e|edit no-edit m|mainline: abort continue skip quit s|signoff allow-empty")?;
    let r = &p.repo;
    let (what, state) = if undo { ("revert", "REVERT_HEAD") } else { ("cherry-pick", "CHERRY_PICK_HEAD") };
    let mut todo: Vec<Id> = Vec::new();
    let saved = || text_of(r, "sequencer/todo").unwrap_or_default().lines().filter_map(|l| Id::parse(l.split(' ').nth(1)?)).collect::<Vec<Id>>();
    if o.has("abort") || o.has("quit") || o.has("continue") || o.has("skip") {
        if !exists(r, state) && !exists(r, "sequencer") {
            return Err(dil!(format!("sürmekte olan bir {what} yok" => "no cherry-pick or revert in progress")));
        }
        let start = id_of(r, "sequencer/head");
        if o.has("abort") {
            abort(p, start)?;
            forget(r, &["sequencer"]);
            return Ok(0);
        }
        if o.has("quit") {
            forget(r, &["sequencer", state]);
            return Ok(0);
        }
        todo = saved();
        if o.has("continue") && exists(r, state) {
            let n = commit(p, &["--no-edit".into()], out)?;
            if n != 0 {
                return Ok(n);
            }
        } else if o.has("skip") {
            abort(p, None)?;
        }
        if !todo.is_empty() {
            todo.remove(0);
        }
    } else {
        busy(r)?;
        if o.rest.is_empty() {
            return Err(dil!("işlemeyi yazın", "please give a commit").into());
        }
        for s in &o.rest {
            match s.split_once("..") {
                Some((a, b)) => {
                    let mut l: Vec<Id> = r
                        .walk(&[r.resolve_commit(if b.is_empty() { "HEAD" } else { b })?], &[r.resolve_commit(if a.is_empty() { "HEAD" } else { a })?])?
                        .map(|c| c.map(|c| c.0))
                        .collect::<Res<_>>()?;
                    if !undo {
                        l.reverse();
                    }
                    todo.extend(l);
                }
                None => todo.push(r.resolve_commit(s)?),
            }
        }
        if !o.has("no-commit") {
            clean_index(r, &p.index()?)?;
        }
    }
    let first = r.head_or_fail()?;
    for (i, id) in todo.iter().enumerate() {
        let c = r.commit(id)?;
        let line = o.num("mainline")?;
        if c.parents.len() > 1 && line.is_none() {
            return Err(dil!(format!("{} bir birleştirme; hangi ebeveyne göre olduğunu -m ile verin" => "commit {} is a merge but no -m option was given.", r.short(id))));
        }
        let mut idx = p.index()?;
        let m = apply_change(r, &mut idx, id, undo, line.unwrap_or(1))?;
        let ok = tell(&m, out);
        let mut message = if undo {
            let s = c.subject();
            let head = match s.strip_prefix("Revert \"") {
                Some(r) if !r.starts_with("Revert \"") => format!("Reapply \"{r}"),
                _ => format!("Revert \"{s}\""),
            };
            format!("{head}\n\nThis reverts commit {id}.\n")
        } else {
            c.message.clone()
        };
        if o.has("x") {
            message = format!("{}\n\n(cherry picked from commit {id})\n", message.trim_end());
        }
        // Kaldığı yeri yazar
        let stop = |message: &str, tail: &str| -> Res<()> {
            put(r, state, &format!("{id}\n"))?;
            put(r, "MERGE_MSG", &format!("{message}{tail}"))?;
            if todo.len() - i > 1 || exists(r, "sequencer") {
                os::mkdirs(&r.path("sequencer"))?;
                if !exists(r, "sequencer/head") {
                    put(r, "sequencer/head", &format!("{first}\n"))?;
                }
                put(r, "sequencer/todo", &todo[i..].iter().map(|t| format!("{} {t}\n", if undo { "revert" } else { "pick" })).collect::<String>())?;
            }
            Ok(())
        };
        if !ok {
            stop(&message, &conflict_list(&m))?;
            os::err(&dil!(
                format!("hata: {} uygulanamadı: {}\nÇakışmaları düzeltip git add ile hazırlayın, sonra: git {what} --continue\nVazgeçmek için: git {what} --abort\n" => "error: could not apply {}... {}\nhint: After resolving the conflicts, mark them with \"git add\", then run\nhint: \"git {what} --continue\". To abort, run \"git {what} --abort\".\n", r.short(id), c.subject())
            ));
            return Ok(1);
        }
        if o.has("no-commit") {
            continue;
        }
        if idx.write_tree(r)? == r.commit(&r.head_or_fail()?)?.tree && !o.has("allow-empty") {
            stop(&message, "")?;
            let s = worktree::status(r, &mut idx, &Paths::default(), false)?;
            write_status(p, out, &s, false)?;
            os::err(&dil!(
                format!("{} bu dalda zaten var. Atlamak için: git {what} --skip\n" => "The previous cherry-pick is now empty, possibly due to conflict resolution.\n{}: to skip it, use: git {what} --skip\n", r.short(id))
            ));
            return Ok(1);
        }
        if o.has("edit") {
            message = ask_message(r, "COMMIT_EDITMSG", &message)?;
        }
        let author = (!undo).then(|| c.author.clone());
        let new = record(r, &idx, New { parents: alloc::vec![r.head_or_fail()?], message: &message, author, note: what.into() })?;
        let who = Person::parse(&c.author);
        let foreign = !undo && r.ident("COMMITTER").is_ok_and(|m| (m.name, m.email) != (who.name, who.email));
        announce(r, out, &new, foreign, true)?;
    }
    forget(r, &["sequencer"]);
    Ok(0)
}

const REBASE: &str = "rebase-merge";

pub fn rebase(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "i|interactive onto: abort continue skip quit q|quiet root autosquash autostash no-autostash")?;
    let r = &p.repo;
    if o.has("abort") || o.has("continue") || o.has("skip") || o.has("quit") {
        if !exists(r, REBASE) {
            return Err(dil!("sürmekte olan bir rebase yok", "No rebase in progress?").into());
        }
        if o.has("quit") {
            forget(r, &[REBASE]);
            return Ok(0);
        }
        if o.has("abort") {
            let mut idx = p.index()?;
            let old = tree_of(r, r.head().as_ref())?;
            let back = id_of(r, "rebase-merge/orig-head").ok_or_else(|| dil!("eski uç bilinmiyor", "the original tip is unknown").to_string())?;
            worktree::switch(r, &mut idx, &old, &tree_of(r, Some(&back))?, true)?;
            idx.save(r)?;
            let name = text_of(r, "rebase-merge/head-name").unwrap_or_default();
            let name = name.trim();
            let to = if name.starts_with("refs/") { name.to_string() } else { back.to_string() };
            r.set_head(&to, &format!("rebase (abort): returning to {to}"))?;
            forget(r, &MERGE_STATE);
            forget(r, &[REBASE]);
            return Ok(0);
        }
        if o.has("skip") {
            abort(p, None)?;
            next_todo(r)?;
        } else {
            let mut idx = p.index()?;
            if let Some(c) = idx.conflicts().first() {
                return Err(dil!(
                    format!("{c} çakışması çözülmemiş; düzeltip git add ile hazırlayın" => "{c}: needs merge\nYou must edit all merge conflicts and then mark them as resolved using git add")
                ));
            }
            finish_step(p, out, &mut idx, "rebase", true)?;
            next_todo(r)?;
        }
        return run_todo(p, out, "rebase");
    }
    busy(r)?;
    let up =
        match o.rest.first() {
            Some(s) => s.clone(),
            None if o.has("root") => String::new(),
            None => r.branch().and_then(|b| r.upstream(&b)).map(|u| u.2).ok_or_else(|| {
                dil!("bu dal bir uzak dalı izlemiyor; tabanı yazın", "There is no tracking information for the current branch; please specify the base").to_string()
            })?,
        };
    if let Some(b) = o.rest.get(1) {
        let args = parse(&["-q".into()], "q|quiet")?;
        go(p, out, b, &args, None, false)?;
    }
    if up.is_empty() {
        return Err(dil!("--root desteklenmiyor", "--root is not supported").into());
    }
    let base = r.resolve_commit(&up)?;
    let onto = o.get("onto").map(|s| r.resolve_commit(s)).transpose()?.unwrap_or(base);
    rebase_onto(p, out, &base, (&onto, o.get("onto").unwrap_or(&up)), o.has("interactive").then_some(&o), "rebase")
}

fn rebase_onto(p: &Place, out: &mut Out, up: &Id, (onto, onto_name): (&Id, &str), ask: Option<&Args>, act: &str) -> Res<i32> {
    let r = &p.repo;
    let head = r.head_or_fail()?;
    let mut idx = p.index()?;
    let s = worktree::status(r, &mut idx, &Paths::default(), false)?;
    if !s.clean() {
        return Err(dil!(
            "işlenmemiş değişiklikler var; önce işleyin (commit) ya da bir kenara koyun (stash)",
            "cannot rebase: You have unstaged or uncommitted changes.\nPlease commit or stash them."
        )
        .into());
    }
    let name = r.branch();
    let label = name.clone().unwrap_or_else(|| "HEAD".into());
    // Karşı yanda aynı değişikliği yapan işlemeler atlanır
    let base = r.merge_bases(&head, up)?;
    let mut theirs = BTreeSet::new();
    for c in r.walk(&[*up], &base)? {
        let (_, c) = c?;
        if c.parents.len() == 1 {
            theirs.insert(patch_id(r, &c)?);
        }
    }
    let mut l = Vec::new();
    for c in r.walk(&[head], &[*up])? {
        let (id, c) = c?;
        if c.parents.len() < 2 && (theirs.is_empty() || !theirs.contains(&patch_id(r, &c)?)) {
            l.push(id);
        }
    }
    l.reverse();
    if ask.is_none() && r.is_ancestor(onto, &head)? && base == [*onto] {
        // Zaten tabanın üstünde ve düz
        let mut at = head;
        let mut n = 0;
        while at != *onto && r.commit(&at)?.parents.len() == 1 {
            at = r.commit(&at)?.parents[0];
            n += 1;
        }
        if at == *onto && n == l.len() {
            out.line(&dil!(format!("'{label}' dalı zaten güncel." => "Current branch {label} is up to date.")));
            return Ok(0);
        }
    }
    let mut todo: String = String::new();
    for c in &l {
        todo += &format!("pick {} {}\n", r.short(c), r.commit(c)?.subject());
    }
    if let Some(o) = ask {
        if o.has("autosquash") {
            todo = autosquash(&todo);
        }
        let help = dil!(
            "\n# Satırların sırası işlemelerin sırasıdır (üstteki en eski). Komutlar:\n# pick: olduğu gibi al    reword: iletisini değiştir    edit: burada dur\n# squash: bir öncekiyle birleştir    fixup: birleştir, iletisini at    drop: at\n# Silinen satırın işlemesi kaybolur. Hepsi silinirse rebase iptal edilir.\n",
            "\n# These lines can be re-ordered; they are executed from top to bottom.\n# Commands:\n# p, pick = use commit\n# r, reword = use commit, but edit the commit message\n# e, edit = use commit, but stop for amending\n# s, squash = use commit, but meld into previous commit\n# f, fixup = like \"squash\" but discard this commit's log message\n# d, drop = remove commit\n# If you remove a line here THAT COMMIT WILL BE LOST.\n# However, if you remove everything, the rebase will be aborted.\n"
        );
        todo = ask_message(r, "git-rebase-todo", &(todo + help))?;
        forget(r, &["git-rebase-todo"]);
        if todo.trim().is_empty() {
            return Err(dil!("yapılacak bir şey yok", "nothing to do").into());
        }
        // Baştan denetle: yarıda kalmasın
        for t in todo.lines() {
            parse_step(r, t)?;
        }
    }
    // Baştaki, yeri zaten doğru olan işlemeler yeniden yazılmaz
    let mut from = *onto;
    while let Some((l, rest)) = todo.split_once('\n') {
        match parse_step(r, l) {
            Ok(("pick", id)) if r.commit(&id)?.parents == [from] => (from, todo) = (id, rest.into()),
            _ => break,
        }
    }
    os::mkdirs(&r.path(REBASE))?;
    put(r, "rebase-merge/head-name", &format!("{}\n", r.head_ref().unwrap_or_else(|| "detached HEAD".into())))?;
    put(r, "rebase-merge/orig-head", &format!("{head}\n"))?;
    put(r, "rebase-merge/onto", &format!("{onto}\n"))?;
    put(r, "rebase-merge/git-rebase-todo", &todo)?;
    put(r, "rebase-merge/interactive", "")?;
    put(r, "ORIG_HEAD", &format!("{head}\n"))?;
    let old = tree_of(r, Some(&head))?;
    if let Err(e) = worktree::switch(r, &mut idx, &old, &tree_of(r, Some(&from))?, false).and_then(|_| idx.save(r)) {
        forget(r, &[REBASE]);
        return Err(e);
    }
    r.set_head(&from.to_string(), &format!("{act} (start): checkout {onto_name}"))?;
    run_todo(p, out, act)
}

/// `fixup!` ve `squash!` işlemelerini ait oldukları yere taşır.
fn autosquash(todo: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for l in todo.lines() {
        let s = l.splitn(3, ' ').nth(2).unwrap_or("");
        let hit = [("fixup! ", "fixup"), ("squash! ", "squash")].iter().find_map(|(p, c)| s.strip_prefix(p).map(|t| (t, c)));
        if let Some((t, cmd)) = hit
            && let Some(n) = out.iter().position(|o| o.splitn(3, ' ').nth(2) == Some(t))
        {
            let mut n = n + 1;
            while out.get(n).is_some_and(|o| !o.starts_with("pick")) {
                n += 1;
            }
            out.insert(n, l.replacen("pick", cmd, 1));
            continue;
        }
        out.push(l.into());
    }
    out.iter().map(|l| format!("{l}\n")).collect()
}

/// Değişikliğin satır numaralarından bağımsız özeti
fn patch_id(r: &Repo, c: &Commit) -> Res<Id> {
    let v = DiffView { no_renames: true, patch: true, ..DiffView::default() };
    let mut o = Out::default();
    for d in history::commit_changes(r, c, &Paths::default(), &v)? {
        diff::patch(r, &mut o, &d, &v.style)?;
    }
    let text: Vec<u8> = core::mem::take(&mut o.buf).split_inclusive(|b| *b == b'\n').filter(|l| !l.starts_with(b"@@") && !l.starts_with(b"index ")).flatten().copied().collect();
    Ok(Id::of(Kind::Blob, &text))
}

fn parse_step(r: &Repo, l: &str) -> Res<(&'static str, Id)> {
    let bad = || dil!(format!("anlaşılmayan satır: {l}" => "invalid line: {l}"));
    let mut w = l.split_whitespace();
    let cmd = match w.next().ok_or_else(bad)? {
        "p" | "pick" => "pick",
        "r" | "reword" => "reword",
        "e" | "edit" => "edit",
        "s" | "squash" => "squash",
        "f" | "fixup" => "fixup",
        "d" | "drop" => "drop",
        _ => return Err(bad()),
    };
    Ok((cmd, r.resolve_commit(w.next().ok_or_else(bad)?)?))
}

fn next_todo(r: &Repo) -> Res<()> {
    let t = text_of(r, "rebase-merge/git-rebase-todo").unwrap_or_default();
    put(r, "rebase-merge/git-rebase-todo", t.split_once('\n').map_or("", |x| x.1))
}

/// Uygulanmış adımı işler. `idx`: birleşmiş hal
///
/// `act`: günlükteki adı; `resumed` çakışmadan sonra sürdürüldüğünü söyler.
fn finish_step(p: &Place, out: &mut Out, idx: &mut Index, act: &str, resumed: bool) -> Res<()> {
    let r = &p.repo;
    let t = text_of(r, "rebase-merge/git-rebase-todo").unwrap_or_default();
    let Some(l) = t.lines().next() else { return Ok(()) };
    let (cmd, id) = parse_step(r, l)?;
    let c = r.commit(&id)?;
    let head = r.head_or_fail()?;
    let hc = r.commit(&head)?;
    if cmd == "edit" && exists(r, "rebase-merge/amend") {
        // Durulan işleme: hazırlananlar ona eklenir
        forget(r, &["rebase-merge/amend"]);
        if idx.write_tree(r)? != hc.tree {
            commit(p, &["--amend".into(), "--no-edit".into(), "-q".into()], out)?;
        }
        return Ok(());
    }
    let text = text_of(r, "MERGE_MSG").map(|m| tidy(&m, true));
    forget(r, &MERGE_STATE);
    let (parents, message, author) = match cmd {
        "squash" | "fixup" => {
            let m = if cmd == "fixup" { hc.message.clone() } else { ask_message(r, "COMMIT_EDITMSG", &format!("{}\n{}", hc.message, c.message))? };
            (hc.parents.clone(), m, hc.author.clone())
        }
        _ => {
            if idx.write_tree(r)? == hc.tree && r.commit(&id)?.tree != tree_id(r, c.parents.first())? {
                os::err(&dil!(format!("{} yeni tabanda zaten var, atlandı\n" => "dropping {} -- patch contents already upstream\n", r.short(&id))));
                return Ok(());
            }
            let m = text.unwrap_or_else(|| c.message.clone());
            (alloc::vec![head], if cmd == "reword" { ask_message(r, "COMMIT_EDITMSG", &m)? } else { m }, c.author.clone())
        }
    };
    let who = Person::parse(&author);
    let foreign = r.ident("COMMITTER").is_ok_and(|m| (m.name, m.email) != (who.name, who.email));
    let new = record(r, idx, New { parents, message: &message, author: Some(author), note: format!("{act} ({})", if resumed { "continue" } else { cmd }) })?;
    if resumed || matches!(cmd, "reword" | "squash") {
        announce(r, out, &new, foreign, !resumed)?;
    }
    Ok(())
}

fn tree_id(r: &Repo, c: Option<&Id>) -> Res<Id> {
    c.map_or(Ok(Id::of(Kind::Tree, b"")), |c| r.commit(c).map(|c| c.tree))
}

fn run_todo(p: &Place, out: &mut Out, act: &str) -> Res<i32> {
    let r = &p.repo;
    let mut done = 0;
    loop {
        let t = text_of(r, "rebase-merge/git-rebase-todo").unwrap_or_default();
        let left = t.lines().filter(|l| !l.trim().is_empty()).count();
        let Some(l) = t.lines().next().filter(|_| left > 0) else { break };
        let (cmd, id) = parse_step(r, l)?;
        done += 1;
        if os::is_tty() {
            os::err(&format!("\rRebase: {done}/{}\x1b[K", done + left - 1));
        }
        let c = r.commit(&id)?;
        let head = r.head_or_fail()?;
        if cmd == "drop" {
            next_todo(r)?;
            continue;
        }
        let mut idx = p.index()?;
        if c.parents == [head] && matches!(cmd, "pick" | "edit") {
            // Olduğu gibi ilerle
            worktree::switch(r, &mut idx, &tree_of(r, Some(&head))?, &r.files(&c.tree)?, false)?;
            idx.save(r)?;
            r.update_ref("HEAD", &id, Some(head), &format!("{act} ({cmd}): {}", c.subject()))?;
        } else {
            let m = apply_change(r, &mut idx, &id, false, 1)?;
            if !m.conflicts.is_empty() {
                tell(&m, out);
                put(r, "MERGE_MSG", &format!("{}{}", c.message, conflict_list(&m)))?;
                put(r, "rebase-merge/stopped-sha", &format!("{id}\n"))?;
                os::err(&dil!(
                    format!("\nhata: {} uygulanamadı: {}\nÇakışmaları düzeltip git add ile hazırlayın, sonra: git rebase --continue\nBu işlemeyi atlamak için: git rebase --skip\nVazgeçmek için: git rebase --abort\n" => "\nerror: could not apply {}... {}\nhint: Resolve all conflicts, mark them as resolved with \"git add\", then run\nhint: \"git rebase --continue\". To skip this commit: \"git rebase --skip\".\nhint: To abort and get back to the state before: \"git rebase --abort\".\n", r.short(&id), c.subject())
                ));
                return Ok(1);
            }
            finish_step(p, out, &mut idx, act, false)?;
        }
        if cmd == "edit" {
            put(r, "rebase-merge/amend", &format!("{id}\n"))?;
            os::err(&dil!(
                format!("\n{} işlemesinde duruldu: {}\nDeğiştirin (git commit --amend), sonra: git rebase --continue\n" => "\nStopped at {}...  {}\nYou can amend the commit now, with \"git commit --amend\". Then run \"git rebase --continue\".\n", r.short(&id), c.subject())
            ));
            return Ok(0);
        }
        next_todo(r)?;
    }
    let name = text_of(r, "rebase-merge/head-name").unwrap_or_default();
    let name = name.trim();
    let new = r.head_or_fail()?;
    if name.starts_with("refs/heads/") {
        let onto = text_of(r, "rebase-merge/onto").unwrap_or_default();
        r.update_ref(name, &new, id_of(r, "rebase-merge/orig-head"), &format!("{act} (finish): {name} onto {}", onto.trim()))?;
        r.set_head(name, &format!("{act} (finish): returning to {name}"))?;
    }
    forget(r, &[REBASE]);
    forget(r, &MERGE_STATE);
    let what = if name.starts_with("refs/") { name } else { "HEAD" };
    os::err(&format!("{}{}", if os::is_tty() { "\r\x1b[K" } else { "" }, dil!(format!("{what} başarıyla taşındı.\n" => "Successfully rebased and updated {what}.\n"))));
    Ok(0)
}

// ───────────────────────────── stash ─────────────────────────────

const STASH: &str = "refs/stash";

pub fn stash(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let r = &p.repo;
    let (sub, rest) = match a.first().map(String::as_str) {
        None => ("push", a),
        Some(s) if s.starts_with('-') => ("push", a),
        Some(s) => (s, &a[1..]),
    };
    let which = |s: Option<&String>| -> Res<usize> {
        let Some(s) = s else { return Ok(0) };
        s.strip_prefix("stash@{").and_then(|s| s.strip_suffix('}')).unwrap_or(s).parse().map_err(|_| dil!(format!("böyle bir zula yok: {s}" => "'{s}' is not a stash reference")))
    };
    let at = |n: usize| -> Res<Id> {
        let l = r.log_of(STASH);
        l.len().checked_sub(n + 1).map(|i| l[i].new).ok_or_else(|| {
            if l.is_empty() {
                dil!("kenara konmuş bir şey yok.", "No stash entries found.").to_string()
            } else {
                dil!(format!("stash@{{{n}}} yok" => "stash@{{{n}}} is not a valid reference"))
            }
        })
    };
    match sub {
        "push" | "save" => {
            let o = parse(rest, "m|message: u|include-untracked k|keep-index no-keep-index q|quiet a|all p|patch")?;
            let mut o_message = o.get("message").map(String::from);
            let mut paths = o.everything();
            if sub == "save" && !paths.is_empty() {
                o_message = Some(core::mem::take(&mut paths).join(" "));
            }
            stash_push(p, out, &o, o_message, &paths)
        }
        "list" => {
            for (i, e) in r.log_of(STASH).iter().rev().enumerate() {
                out.line(&format!("stash@{{{i}}}: {}", e.message));
            }
            Ok(0)
        }
        "show" => {
            let o = parse(rest, "p|patch stat name-only name-status u|include-untracked")?;
            let c = r.commit(&at(which(o.rest.first())?)?)?;
            let mut v = DiffView { patch: o.has("patch"), stat: o.has("stat"), name_only: o.has("name-only"), name_status: o.has("name-status"), ..DiffView::default() };
            v.stat |= !v.any();
            let l = history::commit_changes(r, &c, &Paths::default(), &v)?;
            history::write_diff(r, out, &l, &v)?;
            Ok(0)
        }
        "apply" | "pop" => {
            let o = parse(rest, "index q|quiet")?;
            let n = which(o.rest.first())?;
            let id = at(n)?;
            if !stash_apply(p, out, &id, o.has("index"))? {
                if sub == "pop" {
                    os::err(dil!("Çakışma var; değişiklikler zulada duruyor.\n", "The stash entry is kept in case you need it again.\n"));
                }
                return Ok(1);
            }
            if !o.has("quiet") {
                let mut idx = p.index()?;
                let s = worktree::status(r, &mut idx, &Paths::default(), false)?;
                write_status(p, out, &s, false)?;
            }
            if sub == "pop" {
                r.drop_log(STASH, n)?;
                out.line(&dil!(format!("stash@{{{n}}} silindi ({id})" => "Dropped refs/stash@{{{n}}} ({id})")));
            }
            Ok(0)
        }
        "drop" => {
            let o = parse(rest, "q|quiet")?;
            let n = which(o.rest.first())?;
            let id = at(n)?;
            r.drop_log(STASH, n)?;
            out.line(&dil!(format!("stash@{{{n}}} silindi ({id})" => "Dropped refs/stash@{{{n}}} ({id})")));
            Ok(0)
        }
        "clear" => {
            if r.read_ref(STASH).is_some() {
                r.delete_ref(STASH)?;
            }
            Ok(0)
        }
        "branch" => {
            let name = rest.first().ok_or_else(|| dil!("dalın adını yazın", "No branch name specified").to_string())?;
            let n = which(rest.get(1))?;
            let id = at(n)?;
            let base = r.commit(&id)?.parents[0].to_string();
            go(p, out, &base, &Args::default(), Some((name, false)), false)?;
            if stash_apply(p, out, &id, true)? {
                r.drop_log(STASH, n)?;
            }
            Ok(0)
        }
        s => Err(dil!(
            format!("bilinmeyen komut: stash {s} (push, list, show, apply, pop, drop, clear, branch)" => "unknown subcommand: stash {s} (push, list, show, apply, pop, drop, clear, branch)")
        )),
    }
}

fn stash_push(p: &Place, out: &mut Out, o: &Args, message: Option<String>, given: &[String]) -> Res<i32> {
    let r = &p.repo;
    let head = r.head_or_fail()?;
    let mut idx = p.index()?;
    let paths = p.paths(given)?;
    let s = worktree::status(r, &mut idx, &paths, true)?;
    if !s.conflicts.is_empty() {
        return Err(dil!("çözülmemiş çakışmalar var", "there are unmerged paths").into());
    }
    let untracked: Vec<String> = if o.has("include-untracked") || o.has("all") { s.untracked.iter().filter(|f| !f.ends_with('/')).cloned().collect() } else { Vec::new() };
    if s.clean() && untracked.is_empty() {
        out.line(dil!("Kenara konacak değişiklik yok", "No local changes to save"));
        return Ok(0);
    }
    let who = r.ident("COMMITTER")?.to_string();
    let c = r.commit(&head)?;
    let base = r.files(&c.tree)?;
    let b = r.branch().unwrap_or_else(|| "(no branch)".into());
    let tail = format!("{b}: {} {}\n", r.short(&head), c.subject());
    let save = |tree: Id, parents: Vec<Id>, message: String| r.write(Kind::Commit, &Commit { tree, parents, author: who.clone(), committer: who.clone(), message }.write());
    let staged = save(idx.write_tree(r)?, alloc::vec![head], format!("index on {tail}"))?;
    let mut parents = alloc::vec![head, staged];
    if !untracked.is_empty() {
        let mut u = Index::default();
        for f in &untracked {
            worktree::stage(r, &mut u, f)?;
        }
        parents.push(save(u.write_tree(r)?, Vec::new(), format!("untracked files on {tail}"))?);
    }
    // Çalışma ağacının hali; yol verildiyse yalnızca o yollar
    let mut w = idx.clone();
    if !paths.all() {
        w = Index { written: 0, ..Index::default() };
        base.iter().for_each(|(f, e)| w.insert(f, Entry::bare(e.0, e.1)));
        idx.entries.iter().filter(|(k, _)| paths.has(&k.0)).for_each(|(k, e)| w.insert(&k.0, e.clone()));
    }
    let l: Vec<String> = idx.entries.keys().map(|k| k.0.clone()).filter(|f| paths.has(f)).collect();
    for f in l {
        worktree::stage(r, &mut w, &f)?;
    }
    let tree = w.write_tree(r)?;
    let text = match message {
        Some(m) => format!("On {b}: {}", m.trim()),
        None => format!("WIP on {}", tail.trim_end()),
    };
    let id = save(tree, parents, text.clone())?;
    r.update_ref(STASH, &id, r.read_ref(STASH), &text)?;
    // Geri dön: HEAD'in hali (-k: hazırlananlar kalır)
    let goal = if o.has("keep-index") { idx.files() } else { base };
    for f in &untracked {
        worktree::delete_file(r, f)?;
    }
    if paths.all() {
        worktree::switch(r, &mut idx, &goal, &goal, true)?;
        r.update_ref("HEAD", &head, Some(head), "reset: moving to HEAD")?;
    } else {
        let l: BTreeSet<String> = idx.entries.keys().map(|k| k.0.clone()).chain(goal.keys().cloned()).filter(|f| paths.has(f)).collect();
        for f in l {
            match goal.get(&f) {
                Some((m, i)) => {
                    let e = worktree::write_file(r, &f, *m, i)?;
                    idx.insert(&f, e);
                }
                None => {
                    idx.remove(&f);
                    worktree::delete_file(r, &f)?;
                }
            }
        }
    }
    idx.save(r)?;
    if !o.has("quiet") {
        out.line(&dil!(format!("Çalışma ağacı ve hazırlık alanı kenara kondu: {text}" => "Saved working directory and index state {text}")));
    }
    Ok(0)
}

/// Çakışma varsa `false`
fn stash_apply(p: &Place, out: &mut Out, id: &Id, with_index: bool) -> Res<bool> {
    let r = &p.repo;
    let c = r.commit(id)?;
    let (Some(base), Some(staged)) = (c.parents.first(), c.parents.get(1)) else {
        return Err(dil!("bu bir zula işlemesi değil", "not a stash-like commit").into());
    };
    let mut idx = p.index()?;
    let ours = idx.files();
    idx.write_tree(r)?;
    let base = tree_of(r, Some(base))?;
    let saved = tree_of(r, Some(staged))?;
    let theirs = r.files(&c.tree)?;
    if let Some(u) = c.parents.get(2) {
        let l = tree_of(r, Some(u))?;
        if let Some(f) = l.keys().find(|f| os::lstat(&join(r.work().unwrap_or(""), f)).is_some()) {
            return Err(dil!(format!("{f} zaten var, izlenmeyen dosyalar geri konamadı" => "{f} already exists, no checkout")));
        }
        for (f, (m, i)) in l {
            worktree::write_file(r, &f, m, &i)?;
        }
    }
    let m = merge_files(r, &base, &ours, &theirs, Marks { ours: "Updated upstream", theirs: "Stashed changes", base: "Stash base" })?;
    merge::apply(r, &mut idx, &ours, &m)?;
    let ok = tell(&m, out);
    if ok {
        // Değişiklikler hazırlanmamış görünmeli; yeni dosyalar hariç
        let keep = if with_index { merge_files(r, &base, &ours, &saved, Marks { ours: "HEAD", theirs: "stash", base: "" })?.files } else { ours.clone() };
        let l: Vec<String> = idx.entries.keys().map(|k| k.0.clone()).collect();
        for f in l {
            let now = idx.get(&f, 0).map(|e| (e.mode, e.id));
            match keep.get(&f) {
                Some(e) if now != Some(*e) => idx.insert(&f, Entry::bare(e.0, e.1)),
                None if with_index && !saved.contains_key(&f) => drop(idx.remove(&f)),
                _ => {}
            }
        }
        for (f, e) in &keep {
            if idx.get(f, 0).is_none() {
                idx.insert(f, Entry::bare(e.0, e.1));
            }
        }
        idx.save(r)?;
    }
    Ok(ok)
}
