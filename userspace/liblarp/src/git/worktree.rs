//! Çalışma ağacı: durum, dosya yazma, dallar arasında geçiş.

use super::diff::{Delta, Files, compare};
use super::ignore::{Ignore, Paths};
use super::index::{Entry, Index};
use super::object::{Id, Kind, Res, mode};
use super::os::{self, FileKind, Meta};
use super::repo::{Repo, join};
use crate::dil;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Uzaktan gelen ağaçtaki yol çalışma ağacının dışına ya da `.git`e
/// ulaşamamalı.
pub fn safe_path(p: &str) -> bool {
    !p.is_empty()
        && p.split('/').all(|c| {
            // `.git` ile eş tutulabilecek yazımlar (büyük harf, sondaki nokta
            // ve boşluk, FAT'taki kısa ad)
            let plain = c.trim_end_matches(['.', ' ']).to_ascii_lowercase();
            !matches!(c, "" | "." | "..") && plain != ".git" && plain != "git~1" && !c.contains(['\0', '\\'])
        })
}

/// Üst dizinlerden biri bağ ya da dosya mı
fn blocked(work: &str, path: &str) -> Option<String> {
    path.match_indices('/').map(|(i, _)| &path[..i]).find(|d| os::lstat(&join(work, d)).is_some_and(|m| m.kind != FileKind::Dir)).map(String::from)
}

/// Dosyayı görür; üst dizinlerinden biri bağsa yok sayılır.
fn look(work: &str, path: &str) -> Option<Meta> {
    let m = os::lstat(&join(work, path))?;
    blocked(work, path).is_none().then_some(m)
}

pub fn file_mode(repo: &Repo, m: &Meta, old: Option<u32>) -> u32 {
    match m.kind {
        FileKind::Link => mode::LINK,
        FileKind::Dir => mode::COMMIT,
        _ if !repo.config.bool("core.filemode", true) => old.filter(|m| matches!(*m, mode::FILE | mode::EXEC)).unwrap_or(mode::FILE),
        _ if m.mode & 0o100 != 0 => mode::EXEC,
        _ => mode::FILE,
    }
}

pub fn read_file(repo: &Repo, path: &str, m: &Meta) -> Res<Vec<u8>> {
    let p = join(repo.work()?, path);
    if m.kind == FileKind::Link { os::read_link(&p).map(String::into_bytes) } else { os::read(&p) }
}

/// Girdinin çalışma ağacındaki hali: None aynı; Some(None) silinmiş;
/// Some(Some(kip)) değişmiş. Gereksiz okumayı önlemek için `e` tazelenir.
pub fn check(repo: &Repo, path: &str, e: &mut Entry, written: u32) -> Res<Option<Option<u32>>> {
    let work = repo.work()?;
    let Some(m) = look(work, path) else { return Ok(Some(None)) };
    if e.mode == mode::COMMIT {
        return Ok(if m.kind == FileKind::Dir { None } else { Some(None) });
    }
    if matches!(m.kind, FileKind::Dir | FileKind::Other) {
        return Ok(Some(None));
    }
    let now = file_mode(repo, &m, Some(e.mode));
    if e.intent {
        return Ok(Some(Some(now)));
    }
    let known = e.same_file(&m);
    if known && e.mtime < written && now == e.mode {
        return Ok(None);
    }
    if now & 0o170000 != e.mode & 0o170000 {
        return Ok(Some(Some(now)));
    }
    if e.size != 0 && e.size != m.size as u32 || Id::of(Kind::Blob, &read_file(repo, path, &m)?) != e.id {
        return Ok(Some(Some(now)));
    }
    let id = e.id;
    let old = e.mode;
    *e = Entry::with(old, id, &m);
    Ok((now != old).then_some(Some(now)))
}

/// Hazırlık alanı ile çalışma ağacının farkı (izlenmeyenler hariç)
pub fn unstaged(repo: &Repo, idx: &mut Index, paths: &Paths) -> Res<Vec<Delta>> {
    let mut old = Files::new();
    let mut new = Files::new();
    let written = idx.written;
    for ((p, stage), e) in idx.entries.iter_mut() {
        if *stage != 0 || !paths.has(p) {
            continue;
        }
        if let Some(now) = check(repo, p, e, written)? {
            if !e.intent {
                old.insert(p.clone(), (e.mode, e.id));
            }
            if let Some(m) = now {
                new.insert(p.clone(), (m, Id::ZERO));
            }
        }
    }
    Ok(compare(&old, &new))
}

/// İzlenmeyen dosyalar. `all`: dizinler özetlenmez; `ignored`: yok sayılanlar
pub fn untracked(repo: &Repo, idx: &Index, paths: &Paths, all: bool, ignored: bool) -> Res<Vec<String>> {
    let work = repo.work()?;
    let mut ig = Ignore::new(repo);
    let mut out = Vec::new();
    let tracked: BTreeSet<&str> = idx.entries.keys().map(|k| k.0.as_str()).collect();
    walk(work, "", &tracked, paths, &mut ig, all, ignored, false, &mut out)?;
    out.sort();
    Ok(out)
}

fn has_under(tracked: &BTreeSet<&str>, dir: &str) -> bool {
    tracked.range(dir..).next().is_some_and(|p| p.starts_with(dir))
}

#[allow(clippy::too_many_arguments)]
fn walk(work: &str, dir: &str, tracked: &BTreeSet<&str>, paths: &Paths, ig: &mut Ignore, all: bool, ignored: bool, inside: bool, out: &mut Vec<String>) -> Res<()> {
    for n in os::list(&join(work, dir)).unwrap_or_default() {
        if n == ".git" {
            continue;
        }
        let p = format!("{dir}{n}");
        let Some(m) = os::lstat(&join(work, &p)) else { continue };
        if m.kind == FileKind::Other || m.kind != FileKind::Dir && tracked.contains(p.as_str()) {
            continue;
        }
        let hit = inside || ig.ignored(&p, m.kind == FileKind::Dir);
        if m.kind != FileKind::Dir {
            if hit == ignored && paths.has(&p) {
                out.push(p);
            }
            continue;
        }
        let d = format!("{p}/");
        // Verilen yolun içinde ya da üstünde mi
        if !paths.has(&p) && !paths.0.iter().any(|s| s.starts_with(&d) || s.contains(['*', '?', '['])) {
            continue;
        }
        let known = has_under(tracked, &d);
        if hit && !known {
            if ignored {
                out.push(d);
            }
            continue;
        }
        // Başka bir depo: içine girilmez
        if os::lstat(&join(work, &format!("{d}.git"))).is_some() {
            if !tracked.contains(p.as_str()) && !ignored {
                out.push(d);
            }
            continue;
        }
        let lv = ig.enter(&d);
        if all || known || ignored || !paths.has(&p) {
            walk(work, &d, tracked, paths, ig, all, ignored, hit, out)?;
        } else {
            // İçinde en az bir dosya varsa dizinin adı yeter
            let mut inner = Vec::new();
            walk(work, &d, tracked, paths, ig, true, false, hit, &mut inner)?;
            if !inner.is_empty() {
                out.push(d);
            }
        }
        ig.leave(lv);
    }
    Ok(())
}

/// `dir/` altındaki bütün dosyalar, yok sayılanlar da
pub fn files_under(work: &str, dir: &str, out: &mut Vec<String>) {
    for n in os::list(&join(work, dir)).unwrap_or_default() {
        let p = format!("{dir}{n}");
        match os::lstat(&join(work, &p)).map(|m| m.kind) {
            Some(FileKind::Dir) if n != ".git" => files_under(work, &format!("{p}/"), out),
            Some(FileKind::File | FileKind::Link) if n != ".git" => out.push(p),
            _ => {}
        }
    }
}

/// Dosyayı depodaki içeriğiyle yazar; hazırlık alanı girdisi döner.
pub fn write_file(repo: &Repo, path: &str, md: u32, id: &Id) -> Res<Entry> {
    let work = repo.work()?;
    if !safe_path(path) {
        return Err(dil!(format!("güvensiz yol, yazılmıyor: {path}" => "refusing to write an unsafe path: {path}")));
    }
    let full = join(work, path);
    if let Some(b) = blocked(work, path) {
        return Err(dil!(format!("{b} bir dizin değil; {path} yazılmadı" => "{b} is not a directory; {path} was not written")));
    }
    if let Some(n) = full.rfind('/') {
        os::mkdirs(&full[..n])?;
    }
    if md == mode::COMMIT {
        let _ = os::mkdirs(&full);
        return Ok(Entry::bare(md, *id));
    }
    let data = repo.read_as(id, Kind::Blob)?;
    put(&full, md, &data)?;
    let m = os::lstat(&full).ok_or_else(|| full.clone())?;
    Ok(Entry::with(md, *id, &m))
}

fn put(full: &str, md: u32, data: &[u8]) -> Res<()> {
    if let Some(m) = os::lstat(full) {
        if m.kind == FileKind::Dir {
            clear_empty(full);
        }
        // Yerine yazmak yerine sil: sabit bağlı kopyalar ve bağlar etkilenmesin
        os::remove(full)?;
    }
    if md == mode::LINK {
        let t = core::str::from_utf8(data).map_err(|_| dil!(format!("{full}: geçersiz bağ" => "{full}: invalid link")))?;
        return os::symlink(t, full);
    }
    os::write(full, data)?;
    if md == mode::EXEC {
        let now = os::stat(full).map_or(0o644, |m| m.mode);
        let _ = os::chmod(full, now | (now & 0o444) >> 2);
    }
    Ok(())
}

/// Birleştirme sonucu gibi depoda olmayan içerik
pub fn write_data(repo: &Repo, path: &str, md: u32, data: &[u8]) -> Res<()> {
    let work = repo.work()?;
    if !safe_path(path) || blocked(work, path).is_some() {
        return Err(dil!(format!("güvensiz yol, yazılmıyor: {path}" => "refusing to write an unsafe path: {path}")));
    }
    let full = join(work, path);
    if let Some(n) = full.rfind('/') {
        os::mkdirs(&full[..n])?;
    }
    put(&full, md, data)
}

/// İçinde yalnızca boş dizinler olan dizinin içini boşaltır.
fn clear_empty(dir: &str) {
    for n in os::list(dir).unwrap_or_default() {
        let p = join(dir, &n);
        if os::lstat(&p).is_some_and(|m| m.kind == FileKind::Dir) {
            clear_empty(&p);
            let _ = os::remove(&p);
        }
    }
}

/// Dosyayı ve boşalan üst dizinlerini siler.
pub fn delete_file(repo: &Repo, path: &str) -> Res<()> {
    let work = repo.work()?;
    if !safe_path(path) || look(work, path).is_none() {
        return Ok(());
    }
    let full = join(work, path);
    if os::lstat(&full).is_some_and(|m| m.kind == FileKind::Dir) {
        // Alt modül dizini
        let _ = os::remove(&full);
        return Ok(());
    }
    os::remove(&full)?;
    let mut p = path;
    while let Some((up, _)) = p.rsplit_once('/') {
        if os::remove(&join(work, up)).is_err() {
            break;
        }
        p = up;
    }
    Ok(())
}

/// Geçişi engelleyen dosyalar
#[derive(Default)]
struct Blocked {
    changed: Vec<String>,
    untracked: Vec<String>,
}

/// `old` ağacından `new` ağacına geçer; ikisinde de aynı olan dosyalardaki
/// değişiklikler korunur. `force`: korunmaz.
pub fn switch(repo: &Repo, idx: &mut Index, old: &Files, new: &Files, force: bool) -> Res<()> {
    if let Some(p) = new.keys().find(|p| !safe_path(p)) {
        return Err(dil!(format!("ağaçta güvensiz bir yol var: {p}" => "the tree contains an unsafe path: {p}")));
    }
    let work = repo.work()?.to_string();
    let mut write: Vec<&String> = Vec::new();
    let mut delete: Vec<String> = Vec::new();
    let mut bad = Blocked::default();
    let written = idx.written;
    let names: BTreeSet<String> = old.keys().chain(new.keys()).cloned().chain(idx.entries.keys().map(|k| k.0.clone())).collect();
    for p in &names {
        let (o, n) = (old.get(p), new.get(p));
        let cur = idx.entries.get_mut(&(p.clone(), 0));
        if force {
            match (cur, n) {
                (Some(c), Some(n)) if (c.mode, c.id) == *n && !c.intent => {
                    if check(repo, p, c, written)?.is_some() {
                        write.push(p);
                    }
                }
                (_, Some(_)) => write.push(p),
                (_, None) => delete.push(p.clone()),
            }
            continue;
        }
        if o == n {
            continue;
        }
        match cur {
            Some(c) => {
                let c0 = (c.mode, c.id);
                if n == Some(&c0) {
                    continue;
                }
                let dirty = check(repo, p, c, written)?;
                // Silinmiş dosya kayıp sayılmaz
                if o != Some(&c0) || !matches!(dirty, None | Some(None)) {
                    bad.changed.push(p.clone());
                } else if n.is_some() {
                    write.push(p);
                } else {
                    delete.push(p.clone());
                }
            }
            None => {
                if idx.get(p, 2).is_some() || idx.get(p, 3).is_some() || idx.get(p, 1).is_some() {
                    bad.changed.push(p.clone());
                } else if let Some(n) = n {
                    // Hazırlık alanından silinmiş ya da hiç olmamış
                    if o.is_some() {
                        bad.changed.push(p.clone());
                    } else {
                        if let Some(m) = look(&work, p) {
                            let same = m.kind != FileKind::Dir && Id::of(Kind::Blob, &read_file(repo, p, &m)?) == n.1;
                            let empty = m.kind == FileKind::Dir && dir_free(idx, &work, p, new);
                            if !same && !empty {
                                bad.untracked.push(p.clone());
                            }
                        } else if let Some(b) = blocked(&work, p).filter(|b| idx.get(b, 0).is_none()) {
                            bad.untracked.push(b);
                        }
                        write.push(p);
                    }
                }
            }
        }
    }
    if !bad.changed.is_empty() || !bad.untracked.is_empty() {
        let l = |v: &[String]| v.iter().map(|p| format!("\t{p}\n")).collect::<String>();
        let mut m = String::new();
        if !bad.changed.is_empty() {
            m += &dil!(
                format!("şu dosyalardaki değişiklikleriniz kaybolurdu:\n{}Önce işleyin (commit) ya da bir kenara koyun (stash).\n" => "your local changes to the following files would be overwritten:\n{}Please commit your changes or stash them first.\n", l(&bad.changed))
            );
        }
        if !bad.untracked.is_empty() {
            bad.untracked.dedup();
            m += &dil!(
                format!("izlenmeyen şu dosyaların üzerine yazılırdı:\n{}Önce taşıyın ya da silin.\n" => "the following untracked files would be overwritten:\n{}Please move or remove them first.\n", l(&bad.untracked))
            );
        }
        return Err(m.trim_end().into());
    }
    for p in &delete {
        delete_file(repo, p)?;
        idx.remove(p);
    }
    let bar = super::ui::Progress::new(false);
    for (i, p) in write.iter().enumerate() {
        let (m, id) = new[*p];
        if force && let Some(b) = blocked(&work, p) {
            os::remove(&join(&work, &b))?;
        }
        let e = write_file(repo, p, m, &id)?;
        idx.insert(p, e);
        bar.show(dil!("Dosyalar yazılıyor", "Updating files"), i + 1, write.len());
    }
    bar.end();
    Ok(())
}

/// Dizinin bütün dosyaları izleniyor ve yeni ağaçta yok: yerine dosya gelebilir
fn dir_free(idx: &Index, work: &str, dir: &str, new: &Files) -> bool {
    os::list(&join(work, dir)).unwrap_or_default().iter().all(|n| {
        let p = format!("{dir}/{n}");
        match os::lstat(&join(work, &p)).map(|m| m.kind) {
            Some(FileKind::Dir) => dir_free(idx, work, &p, new),
            _ => idx.get(&p, 0).is_some() && !new.contains_key(&p),
        }
    })
}

/// Dosyayı hazırlık alanına ekler (silinmişse çıkarır). Değiştiyse `true`.
pub fn stage(repo: &Repo, idx: &mut Index, path: &str) -> Res<bool> {
    let work = repo.work()?;
    if !safe_path(path) {
        return Err(dil!(format!("geçersiz yol: {path}" => "invalid path: {path}")));
    }
    let Some(m) = look(work, path) else { return Ok(idx.remove(path)) };
    let old = idx.get(path, 0).cloned();
    if m.kind == FileKind::Dir {
        // İç içe depo: başındaki işleme kaydedilir
        let Some(h) = Repo::open(&join(work, path)).and_then(|r| r.head()) else {
            // Dosyanın yerine dizin gelmiş
            return Ok(old.is_none_or(|o| o.mode != mode::COMMIT) && idx.remove(path));
        };
        idx.insert(path, Entry::bare(mode::COMMIT, h));
        return Ok(old.is_none_or(|o| o.id != h));
    }
    if m.kind == FileKind::Other {
        return Ok(false);
    }
    let md = file_mode(repo, &m, old.as_ref().map(|e| e.mode));
    if let Some(o) = &old
        && o.same_file(&m)
        && o.mtime < idx.written
        && o.mode == md
        && !o.intent
    {
        return Ok(false);
    }
    let id = repo.write(Kind::Blob, &read_file(repo, path, &m)?)?;
    idx.insert(path, Entry::with(md, id, &m));
    Ok(old.is_none_or(|o| (o.mode, o.id) != (md, id) || o.intent))
}

pub struct Status {
    pub staged: Vec<Delta>,
    pub changed: Vec<Delta>,
    pub untracked: Vec<String>,
    /// Yol → bulunan aşamalar (bit 0: ata, 1: biz, 2: onlar)
    pub conflicts: BTreeMap<String, u8>,
}

impl Status {
    pub fn clean(&self) -> bool {
        self.staged.is_empty() && self.changed.is_empty() && self.conflicts.is_empty()
    }
}

pub fn head_files(repo: &Repo) -> Res<Files> {
    match repo.head() {
        Some(h) => repo.files(&repo.commit(&h)?.tree),
        None => Ok(Files::new()),
    }
}

pub fn status(repo: &Repo, idx: &mut Index, paths: &Paths, all: bool) -> Res<Status> {
    let mut head = head_files(repo)?;
    let mut conflicts: BTreeMap<String, u8> = BTreeMap::new();
    for (p, s) in idx.entries.keys().filter(|k| k.1 > 0 && paths.has(&k.0)) {
        *conflicts.entry(p.clone()).or_default() |= 1 << (s - 1);
    }
    head.retain(|p, _| paths.has(p) && !conflicts.contains_key(p));
    let mut now = idx.files();
    now.retain(|p, _| paths.has(p));
    let mut staged = compare(&head, &now);
    super::diff::find_renames(repo, &mut staged);
    let changed = unstaged(repo, idx, paths)?;
    let untracked = untracked(repo, idx, paths, all, false)?;
    Ok(Status { staged, changed, untracked, conflicts })
}
