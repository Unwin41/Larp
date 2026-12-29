//! Uzak depolarla eşitleme: clone, fetch, push.

use super::object::{Id, Kind, Res};
use super::os;
use super::remote::{Client, Place, Spec, Update, public_url};
use super::repo::{Repo, join, normalize, valid_ref};
use super::worktree;
use crate::dil;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Uzak deponun adresi: ad ya da doğrudan adres. (adres, ad)
pub fn address(repo: &Repo, name: &str) -> Res<(String, Option<String>)> {
    match repo.config.get(&format!("remote.{name}.url")) {
        Some(u) => Ok((u.into(), Some(name.into()))),
        None if name.contains(['/', ':']) || os::stat(name).is_some() => Ok((name.into(), None)),
        None => Err(dil!(format!("'{name}' adlı uzak depo yok" => "'{name}' does not appear to be a git repository"))),
    }
}

/// Göreli yerel adres deponun köküne göredir.
pub fn place(repo: &Repo, url: &str, named: bool) -> Res<Place> {
    Ok(match Place::parse(url)? {
        Place::Local(p) if named && !p.starts_with(['/', '~']) => Place::Local(join(repo.work.as_deref().unwrap_or(&repo.git), &p)),
        p => p,
    })
}

/// Dalın öntanımlı uzak deposu
pub fn default_remote(repo: &Repo) -> String {
    let of = repo.branch().and_then(|b| repo.config.get(&format!("branch.{b}.remote")).map(String::from));
    of.filter(|r| r != ".").unwrap_or_else(|| "origin".into())
}

/// Kısa ad: `refs/heads/x` → `x`
pub fn brief(n: &str) -> &str {
    ["refs/heads/", "refs/tags/", "refs/remotes/"].iter().find_map(|p| n.strip_prefix(p)).unwrap_or(n)
}

#[derive(Default)]
pub struct FetchOptions {
    pub depth: Option<usize>,
    pub prune: bool,
    pub tags: bool,
    pub quiet: bool,
    pub force: bool,
}

/// Getirilenler: (uzaktaki ad, kimlik)
pub fn fetch(repo: &Repo, remote: &str, specs: &[String], o: &FetchOptions) -> Res<Vec<(String, Id)>> {
    let (url, name) = address(repo, remote)?;
    let c = Client::open(&place(repo, &url, name.is_some())?, Some(repo), false, o.quiet)?;
    let configured: Vec<Spec> = name.iter().flat_map(|n| repo.config.all(&alloc::format!("remote.{n}.fetch")).filter_map(Spec::parse).collect::<Vec<_>>()).collect();
    let refs = c.advert.refs.clone();
    let peeled = c.advert.peeled.clone();
    // Verilen adları uzaktaki tam adlara çevir
    let mut picked: Vec<(String, Id)> = Vec::new();
    let mut moves: Vec<(String, String, Id, bool)> = Vec::new();
    let full = |s: &str| -> Option<String> {
        if s.is_empty() || s == "HEAD" {
            return refs.contains_key("HEAD").then(|| "HEAD".into());
        }
        [s.to_string(), format!("refs/{s}"), format!("refs/heads/{s}"), format!("refs/tags/{s}")].into_iter().find(|n| refs.contains_key(n))
    };
    let track = |n: &str, id: Id, moves: &mut Vec<(String, String, Id, bool)>| {
        for s in &configured {
            if let Some(d) = s.map(n).filter(|d| !d.is_empty() && valid_ref(d)) {
                moves.push((n.into(), d, id, s.force));
            }
        }
    };
    for s in specs {
        let s = Spec::parse(s).ok_or_else(|| dil!(format!("geçersiz ad: {s}" => "invalid refspec: {s}")))?;
        if s.src.contains('*') {
            for (n, id) in &refs {
                if let Some(d) = s.map(n) {
                    moves.push((n.clone(), d, *id, s.force));
                }
            }
            continue;
        }
        let n = full(&s.src).ok_or_else(|| dil!(format!("uzakta böyle bir ad yok: {}" => "couldn't find remote ref {}", s.src)))?;
        let id = refs[&n];
        picked.push((n.clone(), id));
        if s.dst.is_empty() {
            track(&n, id, &mut moves);
        } else {
            let base = if n.starts_with("refs/tags/") { "refs/tags/" } else { "refs/heads/" };
            let d = if s.dst.starts_with("refs/") { s.dst.clone() } else { format!("{base}{}", s.dst) };
            moves.push((n, d, id, s.force));
        }
    }
    if specs.is_empty() {
        if configured.is_empty() {
            let id = *refs.get("HEAD").ok_or_else(|| dil!("uzak depo boş", "the remote repository is empty").to_string())?;
            picked.push(("HEAD".into(), id));
        }
        for (n, id) in &refs {
            track(n, *id, &mut moves);
        }
    }
    let known: BTreeSet<Id> = refs.iter().filter(|r| r.0.starts_with("refs/tags/") && repo.has(r.1)).map(|r| *r.1).collect();
    if o.tags {
        moves.extend(refs.iter().filter(|r| r.0.starts_with("refs/tags/")).map(|(n, i)| (n.clone(), n.clone(), *i, o.force)));
    }
    let want: Vec<Id> = moves.iter().map(|m| m.2).chain(picked.iter().map(|p| p.1)).collect();
    c.fetch(repo, &want, o.depth)?;
    // Gelen geçmişi gösteren etiketler de alınır
    if !o.tags && (name.is_some() || specs.is_empty()) {
        let here: Vec<(&String, &Id)> =
            refs.iter().filter(|(n, i)| n.starts_with("refs/tags/") && repo.read_ref(n).is_none() && (known.contains(i) || repo.has(peeled.get(*n).unwrap_or(i)))).collect();
        let absent: Vec<Id> = here.iter().filter(|t| !repo.has(t.1)).map(|t| *t.1).collect();
        if !absent.is_empty() {
            let c = Client::open(&place(repo, &url, name.is_some())?, Some(repo), false, o.quiet)?;
            c.fetch(repo, &absent, None)?;
        }
        moves.extend(here.into_iter().map(|(n, i)| (n.clone(), n.clone(), *i, false)));
    }
    let mut lines: Vec<String> = Vec::new();
    let mut failed = false;
    if o.prune && specs.is_empty() {
        for s in configured.iter().filter(|s| s.dst.contains('*')) {
            let back = Spec { force: false, src: s.dst.clone(), dst: s.src.clone() };
            for n in repo.refs("refs/").into_keys() {
                if back.map(&n).is_some_and(|r| !refs.contains_key(&r)) && repo.symbolic(&n).is_none() {
                    repo.delete_ref(&n)?;
                    lines.push(line("-", dil!("[silindi]", "[deleted]"), dil!("(yok)", "(none)"), brief(&n), ""));
                }
            }
        }
    }
    let mut heads = String::new();
    for (n, id) in &picked {
        let what = if let Some(b) = n.strip_prefix("refs/heads/") {
            format!("branch '{b}' of ")
        } else if let Some(t) = n.strip_prefix("refs/tags/") {
            format!("tag '{t}' of ")
        } else {
            String::new()
        };
        heads += &format!("{id}\t\t{what}{}\n", public_url(&url));
    }
    for (n, d, id, force) in &moves {
        if picked.is_empty() {
            let merge = repo.branch().and_then(|b| repo.upstream(&b)).is_some_and(|u| Some(&u.0) == name.as_ref() && u.1 == *n);
            if n.starts_with("refs/heads/") {
                heads += &format!("{id}\t{}\tbranch '{}' of {}\n", if merge { "" } else { "not-for-merge" }, brief(n), public_url(&url));
            }
        }
        let old = repo.read_ref(d);
        if old == Some(*id) {
            continue;
        }
        let kind = if n.starts_with("refs/tags/") {
            dil!("[yeni etiket]", "[new tag]")
        } else if n.starts_with("refs/heads/") {
            dil!("[yeni dal]", "[new branch]")
        } else {
            dil!("[yeni ad]", "[new ref]")
        };
        let Some(old) = old else {
            repo.update_ref(d, id, None, if n.starts_with("refs/tags/") { "" } else { "fetch: storing head" })?;
            lines.push(line("*", kind, brief(n), brief(d), ""));
            continue;
        };
        if repo.work.is_some() && repo.head_ref().as_deref() == Some(d) {
            return Err(dil!(format!("açık dala doğrudan getirilemez: {}" => "refusing to fetch into the checked out branch {}", brief(d))));
        }
        let tag = d.starts_with("refs/tags/");
        let ahead = !tag && repo.peel(&old, Kind::Commit).is_ok() && repo.is_ancestor(&old, id)?;
        if !ahead && !force && !o.force {
            failed = true;
            let why = if tag { dil!("(etiket zaten var)", "(would clobber existing tag)") } else { dil!("(ileri sarma değil)", "(non-fast-forward)") };
            lines.push(line("!", dil!("[reddedildi]", "[rejected]"), brief(n), brief(d), why));
            continue;
        }
        let dots = if ahead { ".." } else { "..." };
        repo.update_ref(d, id, Some(old), if ahead { "fetch: fast-forward" } else { "fetch: forced-update" })?;
        lines.push(line(
            if ahead { " " } else { "+" },
            &format!("{}{dots}{}", repo.short(&old), repo.short(id)),
            brief(n),
            brief(d),
            if ahead { "" } else { dil!("(zorla)", "(forced update)") },
        ));
    }
    os::write(&repo.path("FETCH_HEAD"), heads.as_bytes())?;
    if !o.quiet {
        for (n, _) in picked.iter().filter(|p| !moves.iter().any(|m| m.0 == p.0)) {
            lines.push(line("*", if n.starts_with("refs/tags/") { dil!("etiket", "tag") } else { dil!("dal", "branch") }, brief(n), "FETCH_HEAD", ""));
        }
        if !lines.is_empty() {
            os::err(&dil!(format!("Kaynak: {}\n" => "From {}\n", public_url(&url).trim_end_matches(".git"))));
            lines.iter().for_each(|l| os::err(l));
        }
    }
    if failed {
        return Err(dil!("bazı adlar güncellenmedi", "some local refs could not be updated").into());
    }
    if picked.is_empty() {
        picked = moves.into_iter().map(|m| (m.0, m.2)).collect();
    }
    Ok(picked)
}

fn line(mark: &str, what: &str, from: &str, to: &str, why: &str) -> String {
    let pad = " ".repeat(17usize.saturating_sub(what.chars().count()));
    let tail = if why.is_empty() { String::new() } else { format!("  {why}") };
    format!(" {mark} {what}{pad} {from:<10} -> {to}{tail}\n")
}

#[derive(Default)]
pub struct PushOptions {
    pub force: bool,
    pub lease: bool,
    pub upstream: bool,
    pub quiet: bool,
    pub dry: bool,
}

/// Dönüş: hepsi kabul edildi mi
pub fn push(repo: &Repo, remote: &str, specs: &[String], o: &PushOptions) -> Res<bool> {
    let (url, name) = address(repo, remote)?;
    let c = Client::open(&place(repo, &url, name.is_some())?, Some(repo), true, o.quiet)?;
    let theirs = c.advert.refs.clone();
    let mut l: Vec<(Update, String)> = Vec::new();
    let mut lines: BTreeMap<String, String> = BTreeMap::new();
    let mut ok = true;
    let mut reject = |n: &str, src: &str, why: &str| {
        lines.insert(n.into(), line("!", dil!("[reddedildi]", "[rejected]"), brief(src), brief(n), why));
        ok = false;
    };
    for s in specs {
        let force = s.starts_with('+') || o.force;
        let body = s.strip_prefix('+').unwrap_or(s);
        let (src, dst) = body.split_once(':').unwrap_or((body, body));
        let full = if src.is_empty() {
            None
        } else if src == "HEAD" || src == "@" {
            repo.head_ref()
        } else {
            repo.full_name(src)
        };
        let new = if src.is_empty() { Id::ZERO } else { repo.resolve(src)? };
        let dst = if dst.starts_with("refs/") {
            dst.to_string()
        } else if dst == body && body == src {
            full.clone().filter(|f| f.starts_with("refs/")).ok_or_else(|| dil!(format!("hedef belli değil: {src}" => "the destination is not clear: {src}")))?
        } else {
            // Uzakta var olan ad, yoksa kaynağın türü
            let found = [format!("refs/heads/{dst}"), format!("refs/tags/{dst}")].into_iter().find(|n| theirs.contains_key(n));
            found.unwrap_or_else(|| format!("refs/{}/{dst}", if full.as_ref().is_some_and(|f| f.starts_with("refs/tags/")) { "tags" } else { "heads" }))
        };
        if !valid_ref(&dst) {
            return Err(dil!(format!("geçersiz ad: {dst}" => "invalid ref name: {dst}")));
        }
        let old = theirs.get(&dst).copied().unwrap_or(Id::ZERO);
        let from = full.unwrap_or_else(|| src.into());
        if new.is_zero() && old.is_zero() {
            return Err(dil!(format!("uzakta böyle bir ad yok: {}" => "remote ref does not exist: {}", brief(&dst))));
        }
        if old == new {
            continue;
        }
        if o.lease && name.as_ref().and_then(|n| repo.tracking(n, &dst)).and_then(|t| repo.read_ref(&t)).unwrap_or(Id::ZERO) != old {
            reject(&dst, &from, dil!("(uzaktaki beklenenden farklı)", "(stale info)"));
            continue;
        }
        if !old.is_zero() && !new.is_zero() && !force && !o.lease {
            if dst.starts_with("refs/tags/") {
                reject(&dst, &from, dil!("(zaten var)", "(already exists)"));
                continue;
            }
            if !repo.has(&old) {
                reject(&dst, &from, dil!("(önce getirin)", "(fetch first)"));
                continue;
            }
            if !repo.is_ancestor(&old, &new)? {
                reject(&dst, &from, dil!("(ileri sarma değil)", "(non-fast-forward)"));
                continue;
            }
        }
        l.push((Update { name: dst, old, new }, from));
    }
    let nothing = l.is_empty() && lines.is_empty();
    let rejected = !lines.is_empty();
    let result = if l.is_empty() || o.dry {
        let mut c = c;
        c.close();
        l.iter().map(|u| (u.0.name.clone(), None)).collect()
    } else {
        c.push(repo, &l.iter().map(|u| u.0.clone()).collect::<Vec<_>>())?
    };
    let mut sent = true;
    for (u, from) in &l {
        let track = name.as_ref().and_then(|n| repo.tracking(n, &u.name));
        if let Some(Some(why)) = result.get(&u.name) {
            sent = false;
            lines.insert(u.name.clone(), line("!", dil!("[uzak reddetti]", "[remote rejected]"), brief(from), brief(&u.name), &format!("({why})")));
            continue;
        }
        let text = if u.new.is_zero() {
            format!(" - {:<17} {}\n", dil!("[silindi]", "[deleted]"), brief(&u.name))
        } else if u.old.is_zero() {
            let k = if u.name.starts_with("refs/tags/") { dil!("[yeni etiket]", "[new tag]") } else { dil!("[yeni dal]", "[new branch]") };
            format!(" * {k:<17} {} -> {}\n", brief(from), brief(&u.name))
        } else {
            let ahead = repo.has(&u.old) && repo.is_ancestor(&u.old, &u.new).unwrap_or(false);
            let old = if repo.has(&u.old) { repo.short(&u.old) } else { u.old.to_string()[..7].into() };
            let (m, dots, why) = if ahead { (" ", "..", "") } else { ("+", "...", dil!(" (zorla)", " (forced update)")) };
            format!(" {m} {}{dots}{}  {} -> {}{why}\n", old, repo.short(&u.new), brief(from), brief(&u.name))
        };
        lines.insert(u.name.clone(), text);
        if o.dry {
            continue;
        }
        if let Some(t) = track {
            if u.new.is_zero() {
                if repo.read_ref(&t).is_some() {
                    repo.delete_ref(&t)?;
                }
            } else {
                repo.update_ref(&t, &u.new, None, "update by push")?;
            }
        }
    }
    if nothing {
        if !o.quiet {
            os::err(dil!("Her şey güncel\n", "Everything up-to-date\n"));
        }
    } else if !o.quiet || !sent || rejected {
        os::err(&dil!(format!("Hedef: {}\n" => "To {}\n", public_url(&url))));
        lines.values().for_each(|t| os::err(t));
    }
    if rejected {
        os::err(dil!(
            "ipucu: uzakta sizde olmayan değişiklikler var. Önce getirip birleştirin (git pull), sonra yeniden gönderin.\n",
            "hint: the remote contains work that you do not have locally. Integrate it first (git pull), then push again.\n"
        ));
    }
    if o.upstream && sent && !rejected && !o.dry {
        for s in specs {
            let src = s.trim_start_matches('+').split(':').next().unwrap_or("");
            let b = if src == "HEAD" { repo.branch() } else { Some(src.into()) };
            if let Some(b) = b.filter(|b| repo.read_ref(&format!("refs/heads/{b}")).is_some()) {
                let to = s.rsplit(':').next().filter(|d| s.contains(':') && !d.is_empty()).map_or(b.clone(), |d| brief(d).into());
                repo.set_config(&format!("branch.{b}.remote"), Some(remote))?;
                repo.set_config(&format!("branch.{b}.merge"), Some(&format!("refs/heads/{to}")))?;
                if !o.quiet {
                    os::out(dil!(format!("'{b}' dalı artık '{remote}/{to}' dalını izliyor.\n" => "branch '{b}' set up to track '{remote}/{to}'.\n")).as_bytes());
                }
            }
        }
    }
    Ok(sent && !rejected)
}

/// Boş depo kurar. Zaten depoysa `false`.
pub fn init(dir: &str, bare: bool, branch: &str) -> Res<(Repo, bool)> {
    let git = if bare { dir.to_string() } else { format!("{dir}/.git") };
    let had = os::stat(&format!("{git}/HEAD")).is_some();
    if !super::repo::valid_branch(branch) {
        return Err(dil!(format!("geçersiz dal adı: {branch}" => "invalid branch name: {branch}")));
    }
    for d in ["objects/pack", "objects/info", "refs/heads", "refs/tags", "info"] {
        os::mkdirs(&format!("{git}/{d}"))?;
    }
    if !had {
        os::write(&format!("{git}/HEAD"), format!("ref: refs/heads/{branch}\n").as_bytes())?;
        let mut c = format!("[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = {bare}\n");
        if !bare {
            c += "\tlogallrefupdates = true\n";
        }
        os::write(&format!("{git}/config"), c.as_bytes())?;
        os::write(&format!("{git}/description"), b"Unnamed repository; edit this file 'description' to name the repository.\n")?;
        os::write(&format!("{git}/info/exclude"), b"# git ls-files --others --exclude-from=.git/info/exclude\n")?;
    }
    Ok((Repo::at(git, (!bare).then(|| dir.into())), !had))
}

#[derive(Default)]
pub struct CloneOptions {
    pub bare: bool,
    pub depth: Option<usize>,
    pub branch: Option<String>,
    pub origin: Option<String>,
    pub quiet: bool,
    pub no_checkout: bool,
}

pub fn clone(url: &str, dir: Option<&str>, o: &CloneOptions) -> Res<()> {
    let mut at = Place::parse(url)?;
    let mut url = url.to_string();
    if let Place::Local(p) = &mut at {
        // Kaydedilen adres sonradan başka dizinden de geçerli olsun
        *p = super::remote::open_at(p).map(|r| r.work.unwrap_or(r.git))?;
        url = p.clone();
    }
    let last = url.trim_end_matches('/').trim_end_matches("/.git").rsplit(['/', ':']).next().unwrap_or("");
    let plain = last.trim_end_matches(".git");
    let guess = if o.bare { format!("{plain}.git") } else { plain.into() };
    let dir = dir.map_or(guess, String::from);
    if dir.is_empty() || dir == ".git" || dir == ".." && !url.contains("..") {
        return Err(dil!("hedef dizinin adını da yazın", "please give the name of the target directory").into());
    }
    let full = normalize(&join(&os::cwd()?, &dir));
    let existed = os::stat(&full).is_some();
    if existed && !os::list(&full)?.is_empty() {
        return Err(dil!(format!("hedef dizin '{dir}' var ve boş değil" => "destination path '{dir}' already exists and is not an empty directory")));
    }
    if !o.quiet {
        os::err(&if o.bare {
            dil!(format!("'{dir}' çıplak deposuna kopyalanıyor...\n" => "Cloning into bare repository '{dir}'...\n"))
        } else {
            dil!(format!("'{dir}' dizinine kopyalanıyor...\n" => "Cloning into '{dir}'...\n"))
        });
    }
    // Bağlantı kurulamazsa geride dizin kalmasın
    let c = Client::open(&at, None, false, o.quiet)?;
    os::mkdirs(&full)?;
    clone_into(c, &url, &full, o).inspect_err(|_| {
        remove_tree(&if o.bare { full.clone() } else { format!("{full}/.git") });
        if !existed {
            let _ = os::remove(&full);
        }
    })
}

fn remove_tree(p: &str) {
    if os::lstat(p).is_some_and(|m| m.kind == os::FileKind::Dir) {
        for n in os::list(p).unwrap_or_default() {
            remove_tree(&join(p, &n));
        }
    }
    let _ = os::remove(p);
}

fn clone_into(c: Client, url: &str, dir: &str, o: &CloneOptions) -> Res<()> {
    let refs = c.advert.refs.clone();
    let peeled = c.advert.peeled.clone();
    let head = match &o.branch {
        Some(b) => Some(
            [format!("refs/heads/{b}"), format!("refs/tags/{b}")]
                .into_iter()
                .find(|n| refs.contains_key(n))
                .ok_or_else(|| dil!(format!("uzakta '{b}' dalı yok" => "remote branch {b} not found")))?,
        ),
        None => c.advert.head(),
    };
    let name = o.origin.as_deref().unwrap_or("origin");
    let branch = head.as_deref().and_then(|h| h.strip_prefix("refs/heads/")).unwrap_or("main");
    let (repo, _) = init(dir, o.bare, branch)?;
    let file = repo.path("config");
    super::config::set(&file, &format!("remote.{name}.url"), Some(url), false)?;
    // Sığ kopyada yalnızca istenen dal
    let only = head.clone().filter(|h| o.depth.is_some() && h.starts_with("refs/heads/"));
    let spec = match &only {
        Some(h) => Spec { force: true, dst: h.replacen("refs/heads/", &format!("refs/remotes/{name}/"), 1), src: h.clone() },
        None => Spec { force: true, src: "refs/heads/*".into(), dst: if o.bare { "refs/heads/*".into() } else { format!("refs/remotes/{name}/*") } },
    };
    if !o.bare {
        super::config::set(&file, &format!("remote.{name}.fetch"), Some(&format!("+{}:{}", spec.src, spec.dst)), false)?;
        super::config::set(&file, &format!("branch.{branch}.remote"), Some(name), false)?;
        super::config::set(&file, &format!("branch.{branch}.merge"), Some(&format!("refs/heads/{branch}")), false)?;
    }
    let repo = Repo::at(repo.git, repo.work);
    let mut moves: Vec<(String, Id)> = refs.iter().filter_map(|(n, i)| Some((spec.map(n)?, *i))).collect();
    if only.is_none() {
        moves.extend(refs.iter().filter(|r| r.0.starts_with("refs/tags/")).map(|(n, i)| (n.clone(), *i)));
    }
    if moves.is_empty() {
        os::err(dil!("uyarı: boş bir depoyu kopyaladınız.\n", "warning: You appear to have cloned an empty repository.\n"));
        return Ok(());
    }
    let tip = head.as_ref().and_then(|h| refs.get(h)).copied();
    let want: Vec<Id> = moves.iter().map(|m| m.1).chain(tip).collect();
    c.fetch(&repo, &want, o.depth)?;
    // Sığ kopyada gelen işlemenin etiketi
    if only.is_some() {
        moves.extend(refs.iter().filter(|(n, i)| n.starts_with("refs/tags/") && repo.has(i) && repo.has(peeled.get(*n).unwrap_or(i))).map(|(n, i)| (n.clone(), *i)));
    }
    let mut packed = String::from("# pack-refs with: peeled fully-peeled sorted \n");
    moves.sort();
    moves.dedup();
    for (n, i) in &moves {
        packed += &format!("{i} {n}\n");
        if let Some(p) = peeled.get(n) {
            packed += &format!("^{p}\n");
        }
    }
    os::write(&repo.path("packed-refs"), packed.as_bytes())?;
    let note = format!("clone: from {}", public_url(url));
    if o.bare {
        return Ok(());
    }
    if let Some(h) = c_head(&refs, &head) {
        repo.write_symbolic(&format!("refs/remotes/{name}/HEAD"), &format!("refs/remotes/{name}/{h}"))?;
    }
    let (Some(h), Some(tip)) = (&head, tip) else { return Ok(()) };
    let tip = repo.peel(&tip, Kind::Commit)?;
    if h.starts_with("refs/heads/") {
        repo.update_ref("HEAD", &tip, None, &note)?;
    } else {
        repo.set_head(&tip.to_string(), &note)?;
    }
    if o.no_checkout {
        return Ok(());
    }
    let mut idx = super::index::Index::default();
    let files = repo.files(&repo.commit(&tip)?.tree)?;
    worktree::switch(&repo, &mut idx, &BTreeMap::new(), &files, false)?;
    idx.save(&repo)
}

/// `origin/HEAD`in göstereceği dal (izlenen bir dalsa)
fn c_head(refs: &BTreeMap<String, Id>, head: &Option<String>) -> Option<String> {
    let h = head.as_ref()?.strip_prefix("refs/heads/")?;
    refs.contains_key(&format!("refs/heads/{h}")).then(|| h.into())
}
