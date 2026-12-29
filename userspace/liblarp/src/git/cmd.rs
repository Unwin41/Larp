//! Komut satırı: seçenekler, dağıtım ve depoya bakan komutlar. Çalışma
//! ağacını ve geçmişi değiştirenler [`super::seq`]te.

use super::combined;
use super::config;
use super::diff::{self, Delta, Files, Side, Space};
use super::history::{self, Dates, DiffView, Filter, LogView, Names, Pretty};
use super::ignore::{Ignore, Paths};
use super::index::Index;
use super::merge::tree_of;
use super::object::{Commit, Id, Kind, Person, Res, Tag, mode};
use super::os;
use super::remote::{self, public_url};
use super::repo::{Repo, Trail, join, normalize, valid_branch, valid_ref};
use super::seq;
use super::sync::{self, CloneOptions, FetchOptions, PushOptions, brief};
use super::ui::{Out, quote, relative};
use super::worktree::{self, Status};
use crate::dil;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Ayrıştırılmış seçenekler
#[derive(Default, Debug)]
pub struct Args {
    set: Vec<(&'static str, String)>,
    /// Seçenek olmayanlar (`--`den öncekiler)
    pub rest: Vec<String>,
    /// `--`den sonrakiler
    pub after: Option<Vec<String>>,
}

impl Args {
    pub fn has(&self, n: &str) -> bool {
        self.set.iter().any(|s| s.0 == n)
    }

    pub fn get(&self, n: &str) -> Option<&str> {
        self.set.iter().rev().find(|s| s.0 == n).map(|s| s.1.as_str())
    }

    pub fn all<'a>(&'a self, n: &'a str) -> impl Iterator<Item = &'a str> {
        self.set.iter().filter(move |s| s.0 == n).map(|s| s.1.as_str())
    }

    pub fn num(&self, n: &str) -> Res<Option<usize>> {
        self.get(n).map(|v| v.parse().map_err(|_| dil!(format!("sayı bekleniyordu: {v}" => "expected a number: {v}")))).transpose()
    }

    /// `rest` ve `--`den sonrakiler birlikte
    pub fn everything(&self) -> Vec<String> {
        self.rest.iter().chain(self.after.iter().flatten()).cloned().collect()
    }
}

/// `spec`: boşlukla ayrılmış adlar. `m|message:` değer ister, `U|unified?`
/// değeri yalnızca bitişik alır (`--x=v`, `-Uv`), `#` ise `-5` gibi sayıları
/// `n` olarak kabul eder.
pub fn parse(args: &[String], spec: &'static str) -> Res<Args> {
    let mut out = Args::default();
    let find = |name: &str| -> Option<(&'static str, char)> {
        spec.split(' ').find_map(|s| {
            let kind = s.chars().last().filter(|c| ":?".contains(*c)).unwrap_or(' ');
            let s = s.trim_end_matches([':', '?']);
            s.split('|').any(|a| a == name).then(|| (s.rsplit('|').next().unwrap(), kind))
        })
    };
    let unknown = |a: &str| dil!(format!("bilinmeyen seçenek: {a}" => "unknown option: {a}"));
    let needs = |a: &str| dil!(format!("{a} bir değer ister" => "option {a} requires a value"));
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.after = Some(it.cloned().collect());
            break;
        }
        if let Some(l) = a.strip_prefix("--") {
            let (n, v) = l.split_once('=').map_or((l, None), |(n, v)| (n, Some(v.to_string())));
            let (name, kind) = find(n).filter(|f| n.len() > 1 && (v.is_none() || f.1 != ' ')).ok_or_else(|| unknown(a))?;
            let v = match (v, kind) {
                (Some(v), _) => v,
                (None, ':') => it.next().ok_or_else(|| needs(a))?.clone(),
                _ => String::new(),
            };
            out.set.push((name, v));
        } else if a.len() > 1 && a.starts_with('-') {
            let mut s = &a[1..];
            if spec.split(' ').any(|x| x == "#") && s.bytes().all(|b| b.is_ascii_digit()) {
                out.set.push(("n", s.into()));
                continue;
            }
            while let Some(c) = s.chars().next() {
                s = &s[c.len_utf8()..];
                let (name, kind) = find(&c.to_string()).ok_or_else(|| unknown(a))?;
                let v = match kind {
                    ':' if s.is_empty() => it.next().ok_or_else(|| needs(a))?.clone(),
                    ':' | '?' => core::mem::take(&mut s).to_string(),
                    _ => String::new(),
                };
                out.set.push((name, v));
            }
        } else {
            out.rest.push(a.clone());
        }
    }
    Ok(out)
}

/// Bir komutun çalıştığı yer
pub struct Place {
    pub repo: Repo,
    /// Çalışma ağacına göre bulunulan dizin (`` ya da `a/b`)
    pub prefix: String,
}

impl Place {
    pub fn find() -> Res<Place> {
        let repo = Repo::find()?;
        let prefix = match &repo.work {
            Some(w) => os::real_path(".")?.strip_prefix(w.as_str()).unwrap_or("").trim_matches('/').to_string(),
            None => String::new(),
        };
        Ok(Place { repo, prefix })
    }

    /// Kullanıcının yazdığı yol → ağaçtaki yol
    pub fn path(&self, p: &str) -> Res<String> {
        let out = || dil!(format!("{p} deponun dışında" => "{p} is outside the repository"));
        let work = self.repo.work.as_deref().unwrap_or("");
        let full = if let Some(r) = p.strip_prefix(":/") {
            normalize(r)
        } else if p.starts_with('/') {
            let n = normalize(p);
            let real = |n: &str| n.rsplit_once('/').and_then(|(d, f)| os::real_path(if d.is_empty() { "/" } else { d }).ok().map(|d| join(&d, f)));
            let inside = |n: &str| n.strip_prefix(work).filter(|r| r.is_empty() || r.starts_with('/') || work == "/").map(|r| r.trim_start_matches('/').to_string());
            inside(&n).or_else(|| inside(&real(&n)?)).ok_or_else(out)?
        } else {
            normalize(&join(&self.prefix, p))
        };
        if full == ".." || full.starts_with("../") { Err(out()) } else { Ok(full) }
    }

    pub fn paths(&self, l: &[String]) -> Res<Paths> {
        let v: Res<Vec<String>> = l.iter().map(|p| self.path(p)).collect();
        // Kökü kapsayan yol: hepsi
        v.map(|v| if v.iter().any(|p| p.is_empty()) { Paths::default() } else { Paths(v) })
    }

    pub fn index(&self) -> Res<Index> {
        Index::load(&self.repo)
    }

    pub fn show_path(&self, p: &str) -> String {
        quote(&relative(p, &self.prefix))
    }
}

const COMMANDS: &[(&str, &str, &str)] = &[
    ("init", "boş depo kur", "create an empty repository"),
    ("clone", "depoyu kopyala", "clone a repository"),
    ("status", "değişen dosyaları göster", "show the changed files"),
    ("add", "dosyaları hazırla", "stage files"),
    ("rm", "dosyaları sil ve silmeyi hazırla", "remove files and stage the removal"),
    ("mv", "dosyayı taşı", "move a file"),
    ("commit", "hazırlananları işle", "record the staged changes"),
    ("log", "geçmişi göster", "show the history"),
    ("show", "işlemeyi göster", "show a commit"),
    ("diff", "farkları göster", "show changes"),
    ("blame", "satırları son değiştirenleri göster", "show who last changed each line"),
    ("branch", "dalları göster, kur ya da sil", "list, create or delete branches"),
    ("switch", "başka dala geç", "switch to another branch"),
    ("checkout", "dala geç ya da dosyaları geri al", "switch branches or restore files"),
    ("restore", "dosyaları geri al", "restore files"),
    ("merge", "dalı birleştir", "merge a branch"),
    ("rebase", "işlemeleri başka tabana taşı", "reapply commits on another base"),
    ("cherry-pick", "işlemeyi bu dala uygula", "apply a commit to this branch"),
    ("revert", "işlemeyi geri al", "undo a commit"),
    ("reset", "dalın ucunu değiştir", "move the tip of the branch"),
    ("stash", "değişiklikleri kenara koy", "put changes aside"),
    ("clean", "izlenmeyen dosyaları sil", "remove untracked files"),
    ("tag", "etiketler", "tags"),
    ("remote", "uzak depolar", "remote repositories"),
    ("fetch", "uzaktan getir", "download from a remote"),
    ("pull", "getir ve birleştir", "fetch and merge"),
    ("push", "uzağa gönder", "upload to a remote"),
    ("config", "ayarlar", "settings"),
    ("reflog", "dalın eski uçları", "earlier tips of a branch"),
    ("gc", "nesneleri paketle", "pack the objects"),
];

/// Yardımda listelenmeyen alt düzey komutlar
const PLUMBING: &[&str] = &[
    "rev-parse",
    "cat-file",
    "hash-object",
    "ls-files",
    "ls-tree",
    "ls-remote",
    "merge-base",
    "write-tree",
    "rev-list",
    "symbolic-ref",
    "check-ignore",
    "describe",
    "shortlog",
    "upload-pack",
    "receive-pack",
    "version",
    "help",
];

fn help() -> String {
    let mut s =
        dil!("Kullanım: git [-C DİZİN] [-c AD=DEĞER] KOMUT [SEÇENEKLER]\n\nKomutlar:\n", "Usage: git [-C DIR] [-c NAME=VALUE] COMMAND [OPTIONS]\n\nCommands:\n").to_string();
    for (n, tr, en) in COMMANDS {
        s += &format!("  {n:<12} {}\n", if crate::dil::en() { en } else { tr });
    }
    s + dil!("\nAyrıntılar: yardım git\n", "\nDetails: help git\n")
}

/// `-c ad=değer` ile verilenler
static EXTRA: crate::sync::Mutex<Vec<(String, String)>> = crate::sync::Mutex::new(Vec::new());

pub fn extra_config() -> Vec<(String, String)> {
    EXTRA.lock().clone()
}

/// Programın girişi; çıkış kodu döner.
pub fn main(args: &[String]) -> i32 {
    match run(args) {
        Ok(n) => n,
        Err(e) => {
            os::err(&dil!(format!("hata: {e}\n" => "fatal: {e}\n")));
            128
        }
    }
}

fn run(args: &[String]) -> Res<i32> {
    let mut a = args;
    let mut page = true;
    loop {
        match a.first().map(String::as_str) {
            Some("-C") if a.len() > 1 => {
                os::chdir(&a[1])?;
                a = &a[2..];
            }
            Some("-c") if a.len() > 1 => {
                let (k, v) = a[1].split_once('=').unwrap_or((&a[1], "true"));
                let k = config::canonical(k).ok_or_else(|| dil!(format!("geçersiz ayar adı: {k}" => "invalid key: {k}")))?;
                EXTRA.lock().push((k, v.into()));
                a = &a[2..];
            }
            Some("--no-pager") => {
                page = false;
                a = &a[1..];
            }
            Some("--version" | "-v") => {
                os::out(b"git version 2.43.0 (Larp)\n");
                return Ok(0);
            }
            None | Some("--help" | "-h") => {
                os::out(help().as_bytes());
                return Ok(if a.is_empty() { 1 } else { 0 });
            }
            Some(o) if o.starts_with('-') => return Err(dil!(format!("bilinmeyen seçenek: {o}" => "unknown option: {o}"))),
            Some(_) => break,
        }
    }
    let (name, a) = (a[0].as_str(), &a[1..]);
    if a.iter().take_while(|x| *x != "--").any(|x| x == "--help") {
        os::out(help().as_bytes());
        return Ok(0);
    }
    let out = &mut Out::new(page);
    match name {
        "init" => init(a),
        "clone" => clone(a),
        "version" => run(&["--version".into()]),
        "help" => run(&["--help".into()]),
        "upload-pack" | "receive-pack" => {
            let dir = a.iter().rfind(|x| !x.starts_with('-')).ok_or_else(|| dil!("dizin verilmedi", "no directory given").to_string())?;
            if name == "upload-pack" { remote::upload_pack(dir) } else { remote::receive_pack(dir) }.map(|_| 0)
        }
        "config" => config_cmd(a, out),
        "ls-remote" => ls_remote(a, out),
        "hash-object" => hash_object(a, out),
        "status" => status(&Place::find()?, a, out),
        "log" | "shortlog" | "rev-list" => log(&Place::find()?, name, a, out),
        "show" => show(&Place::find()?, a, out),
        "diff" => diff_cmd(&Place::find()?, a, out),
        "blame" => blame(&Place::find()?, a, out),
        "branch" => branch(&Place::find()?, a, out),
        "tag" => tag(&Place::find()?, a, out),
        "remote" => remote_cmd(&Place::find()?, a, out),
        "fetch" => fetch(&Place::find()?, a),
        "push" => push(&Place::find()?, a),
        "reflog" => reflog(&Place::find()?, a, out),
        "gc" => gc(&Place::find()?.repo),
        "rev-parse" => rev_parse(a, out),
        "cat-file" => cat_file(&Place::find()?, a, out),
        "ls-files" => ls_files(&Place::find()?, a, out),
        "ls-tree" => ls_tree(&Place::find()?, a, out),
        "merge-base" => merge_base(&Place::find()?, a, out),
        "write-tree" => {
            let p = Place::find()?;
            out.line(&p.index()?.write_tree(&p.repo)?.to_string());
            Ok(0)
        }
        "symbolic-ref" => symbolic_ref(&Place::find()?, a, out),
        "check-ignore" => check_ignore(&Place::find()?, a, out),
        "describe" => describe(&Place::find()?, a, out),
        "add" => seq::add(&Place::find()?, a),
        "rm" => seq::rm(&Place::find()?, a, out),
        "mv" => seq::mv(&Place::find()?, a),
        "commit" => seq::commit(&Place::find()?, a, out),
        "checkout" => seq::checkout(&Place::find()?, a, out),
        "switch" => seq::switch(&Place::find()?, a, out),
        "restore" => seq::restore(&Place::find()?, a),
        "reset" => seq::reset(&Place::find()?, a, out),
        "merge" => seq::merge(&Place::find()?, a, out),
        "cherry-pick" => seq::cherry_pick(&Place::find()?, a, out, false),
        "revert" => seq::cherry_pick(&Place::find()?, a, out, true),
        "rebase" => seq::rebase(&Place::find()?, a, out),
        "stash" => seq::stash(&Place::find()?, a, out),
        "clean" => seq::clean(&Place::find()?, a, out),
        "pull" => seq::pull(&Place::find()?, a, out),
        _ => {
            // `alias.x`
            let c = Repo::find().map(|r| r.config).unwrap_or_else(|_| config::Config::load(&[join(&os::home(), ".gitconfig")]));
            if let Some(v) = c.get(&format!("alias.{name}")).filter(|v| !v.starts_with('!')) {
                let l: Vec<String> = split_words(v).into_iter().chain(a.iter().cloned()).collect();
                if l.first().is_some_and(|n| COMMANDS.iter().any(|c| c.0 == n) || PLUMBING.contains(&n.as_str())) {
                    return run(&l);
                }
            }
            let near = COMMANDS.iter().map(|c| (distance(name, c.0), c.0)).min().filter(|n| n.0 <= 2);
            os::err(&dil!(format!("git: '{name}' diye bir komut yok (git --help)\n" => "git: '{name}' is not a git command. See 'git --help'.\n")));
            if let Some((_, n)) = near {
                os::err(&dil!(format!("Bunu mu demek istediniz: {n}\n" => "\nThe most similar command is\n\t{n}\n")));
            }
            Ok(1)
        }
    }
}

/// Tırnaklara uyarak sözcüklere böler.
fn split_words(s: &str) -> Vec<String> {
    let (mut out, mut w, mut q, mut any) = (Vec::new(), String::new(), None, false);
    for c in s.chars() {
        match (q, c) {
            (Some(x), c) if c == x => q = None,
            (Some(_), c) => w.push(c),
            (None, '\'' | '"') => (q, any) = (Some(c), true),
            (None, c) if c.is_whitespace() => {
                if any || !w.is_empty() {
                    out.push(core::mem::take(&mut w));
                }
                any = false;
            }
            (None, c) => w.push(c),
        }
    }
    if any || !w.is_empty() {
        out.push(w);
    }
    out
}

/// Harf değiştirme uzaklığı
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut prev = core::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let v = (prev + (x != *y) as usize).min(row[j] + 1).min(row[j + 1] + 1);
            prev = core::mem::replace(&mut row[j + 1], v);
        }
    }
    row[b.len()]
}

fn init(a: &[String]) -> Res<i32> {
    let o = parse(a, "bare q|quiet b|initial-branch:")?;
    let dir = normalize(&join(&os::cwd()?, o.rest.first().map_or("", |s| s.as_str())));
    os::mkdirs(&dir)?;
    let dir = os::real_path(&dir)?;
    let conf = config::Config::load(&[join(&os::home(), ".gitconfig")]);
    let branch = o.get("initial-branch").or(conf.get("init.defaultbranch")).unwrap_or("main");
    let bare = o.has("bare");
    let (r, new) = sync::init(&dir, bare, branch)?;
    if !o.has("quiet") {
        let g = format!("{}/", r.git);
        os::out(
            if new {
                dil!(format!("Boş git deposu kuruldu: {g}\n" => "Initialized empty Git repository in {g}\n"))
            } else {
                dil!(format!("Var olan git deposu yenilendi: {g}\n" => "Reinitialized existing Git repository in {g}\n"))
            }
            .as_bytes(),
        );
    }
    Ok(0)
}

fn clone(a: &[String]) -> Res<i32> {
    let o = parse(a, "bare q|quiet b|branch: o|origin: depth: n|no-checkout single-branch no-tags recurse-submodules")?;
    let url = o.rest.first().ok_or_else(|| dil!("kopyalanacak deponun adresini yazın", "you must specify a repository to clone").to_string())?;
    let c = CloneOptions {
        bare: o.has("bare"),
        depth: o.num("depth")?.filter(|d| *d > 0),
        branch: o.get("branch").map(String::from),
        origin: o.get("origin").map(String::from),
        quiet: o.has("quiet"),
        no_checkout: o.has("no-checkout"),
    };
    if o.has("recurse-submodules") {
        os::err(dil!("uyarı: alt modüller desteklenmiyor\n", "warning: submodules are not supported\n"));
    }
    sync::clone(url, o.rest.get(1).map(String::as_str), &c)?;
    Ok(0)
}

fn config_cmd(a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "global local system l|list unset unset-all add get get-all remove-section show-origin")?;
    let global = join(&os::home(), ".gitconfig");
    let repo = Repo::find().ok();
    let file = match &repo {
        _ if o.has("global") => global.clone(),
        Some(r) => r.path("config"),
        None if o.has("local") => return Err(dil!("burası bir git deposu değil", "not in a git repository").into()),
        None => global.clone(),
    };
    let c = match &repo {
        Some(r) if !o.has("global") && !o.has("local") => r.config.clone(),
        _ => config::Config::load(core::slice::from_ref(if o.has("local") { &file } else { &global })),
    };
    let key = |s: &String| config::canonical(s).ok_or_else(|| dil!(format!("geçersiz ayar adı: {s}" => "invalid key: {s}")));
    if o.has("list") {
        c.values.iter().for_each(|(k, v)| out.line(&format!("{k}={v}")));
        return Ok(0);
    }
    let Some(name) = o.rest.first() else { return Err(dil!("ayarın adını yazın", "please give the name of a setting").into()) };
    if o.has("remove-section") {
        let t = os::read(&file)?;
        os::write(&file, config::remove_section(&String::from_utf8_lossy(&t), name).as_bytes())?;
        return Ok(0);
    }
    let k = key(name)?;
    if o.has("unset") || o.has("unset-all") {
        if c.get(&k).is_none() {
            return Ok(5);
        }
        config::set(&file, &k, None, false)?;
        return Ok(0);
    }
    match o.rest.get(1).filter(|_| !o.has("get")) {
        Some(v) => config::set(&file, &k, Some(v), o.has("add")).map(|_| 0),
        None if o.has("get-all") => {
            c.all(&k).for_each(|v| out.line(v));
            Ok(c.get(&k).is_none() as i32)
        }
        None => match c.get(&k) {
            Some(v) => {
                out.line(v);
                Ok(0)
            }
            None => Ok(1),
        },
    }
}

fn ls_remote(a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "h|heads t|tags q|quiet symref")?;
    let repo = Repo::find().ok();
    let name = match (&repo, o.rest.first()) {
        (_, Some(n)) => n.clone(),
        (Some(r), None) => sync::default_remote(r),
        _ => return Err(dil!("uzak deponun adresini yazın", "please give the address of a repository").into()),
    };
    let place = match &repo {
        Some(r) => sync::address(r, &name).and_then(|(u, n)| sync::place(r, &u, n.is_some()))?,
        None => remote::Place::parse(&name)?,
    };
    let mut c = remote::Client::open(&place, repo.as_ref(), false, true)?;
    c.close();
    let want = Paths(o.rest.iter().skip(1).cloned().collect());
    let filtered = o.has("heads") || o.has("tags");
    for (n, i) in &c.advert.refs {
        if filtered && !(o.has("heads") && n.starts_with("refs/heads/") || o.has("tags") && n.starts_with("refs/tags/")) {
            continue;
        }
        if !want.all() && !want.0.iter().any(|w| n == w || n.ends_with(&format!("/{w}")) || Paths::one(w, n)) {
            continue;
        }
        out.line(&format!("{i}\t{n}"));
        if let Some(p) = c.advert.peeled.get(n) {
            out.line(&format!("{p}\t{n}^{{}}"));
        }
    }
    Ok(0)
}

fn hash_object(a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "w stdin t:")?;
    let kind = Kind::parse(o.get("t").unwrap_or("blob")).ok_or_else(|| dil!("bilinmeyen nesne türü", "unknown object type").to_string())?;
    let mut l: Vec<Vec<u8>> = Vec::new();
    if o.has("stdin") {
        l.push(os::stdin_all());
    }
    for f in o.everything() {
        l.push(os::read(&f)?);
    }
    for d in l {
        let id = if o.has("w") { Repo::find()?.write(kind, &d)? } else { Id::of(kind, &d) };
        out.line(&id.to_string());
    }
    Ok(0)
}

// ───────────────────────────── status ─────────────────────────────

/// `Your branch is ahead…`
pub fn tracking_note(repo: &Repo) -> Res<Option<String>> {
    let Some(b) = repo.branch() else { return Ok(None) };
    let (Some(u), Some(h)) = (repo.upstream(&b), repo.head()) else { return Ok(None) };
    let name = brief(&u.2);
    let Some(there) = repo.read_ref(&u.2) else {
        return Ok(Some(dil!(
            format!("Dalınız '{name}' dalını izliyor, ama o dal artık yok.\n" => "Your branch is based on '{name}', but the upstream is gone.\n  (use \"git branch --unset-upstream\" to fixup)\n")
        )));
    };
    let (up, down) = repo.ahead_behind(&h, &there)?;
    let s = if up + down == 1 { "" } else { "s" };
    Ok(Some(match (up, down) {
        (0, 0) => dil!(format!("Dalınız '{name}' ile aynı.\n" => "Your branch is up to date with '{name}'.\n")),
        (n, 0) => dil!(
            format!("Dalınız '{name}' dalından {n} işleme ileride.\n  (göndermek için: git push)\n" => "Your branch is ahead of '{name}' by {n} commit{s}.\n  (use \"git push\" to publish your local commits)\n")
        ),
        (0, n) => dil!(
            format!("Dalınız '{name}' dalından {n} işleme geride, ileri sarılabilir.\n  (güncellemek için: git pull)\n" => "Your branch is behind '{name}' by {n} commit{s}, and can be fast-forwarded.\n  (use \"git pull\" to update your local branch)\n")
        ),
        (a, b) => dil!(
            format!("Dalınız ile '{name}' ayrılmış: sizde {a}, orada {b} farklı işleme var.\n  (birleştirmek için: git pull)\n" => "Your branch and '{name}' have diverged,\nand have {a} and {b} different commits each, respectively.\n  (use \"git pull\" if you want to integrate the remote branch with yours)\n")
        ),
    }))
}

fn state_note(repo: &Repo, s: &Status) -> String {
    let has = |f: &str| os::stat(&repo.path(f)).is_some();
    let read = |f: &str| os::read(&repo.path(f)).map(|d| String::from_utf8_lossy(&d).trim().to_string()).unwrap_or_default();
    let short = |f: &str| Id::parse(&read(f)).map(|i| repo.short(&i)).unwrap_or_default();
    let open = !s.conflicts.is_empty();
    if has("MERGE_HEAD") {
        if open {
            return dil!(
                "Çözülmemiş çakışmalar var.\n  (düzeltip işleyin: git commit)\n  (vazgeçmek için: git merge --abort)\n",
                "You have unmerged paths.\n  (fix conflicts and run \"git commit\")\n  (use \"git merge --abort\" to abort the merge)\n"
            )
            .into();
        }
        return dil!(
            "Çakışmalar çözüldü, birleştirme sürüyor.\n  (bitirmek için: git commit)\n",
            "All conflicts fixed but you are still merging.\n  (use \"git commit\" to conclude merge)\n"
        )
        .into();
    }
    if has("rebase-merge") {
        let onto = short("rebase-merge/onto");
        let b = read("rebase-merge/head-name");
        return dil!(
            format!("'{}' dalı '{onto}' üzerine taşınıyor.\n  (çakışmaları çözüp sürdürün: git rebase --continue)\n  (bu işlemeyi atlayın: git rebase --skip)\n  (vazgeçin: git rebase --abort)\n" => "You are currently rebasing branch '{}' on '{onto}'.\n  (fix conflicts and then run \"git rebase --continue\")\n  (use \"git rebase --skip\" to skip this patch)\n  (use \"git rebase --abort\" to check out the original branch)\n", brief(&b))
        );
    }
    for (f, tr, en, cmd) in [("CHERRY_PICK_HEAD", "uygulanıyor", "cherry-picking", "cherry-pick"), ("REVERT_HEAD", "geri alınıyor", "reverting", "revert")] {
        if has(f) {
            let id = short(f);
            if !open {
                return dil!(
                    format!("{id} işlemesi {tr}.\n  (çakışma kalmadı, sürdürün: git {cmd} --continue)\n  (atlayın: git {cmd} --skip)\n  (vazgeçin: git {cmd} --abort)\n" => "You are currently {en} commit {id}.\n  (all conflicts fixed: run \"git {cmd} --continue\")\n  (use \"git {cmd} --skip\" to skip this patch)\n  (use \"git {cmd} --abort\" to cancel the {cmd} operation)\n")
                );
            }
            return dil!(
                format!("{id} işlemesi {tr}.\n  (çakışmaları çözüp sürdürün: git {cmd} --continue)\n  (atlayın: git {cmd} --skip)\n  (vazgeçin: git {cmd} --abort)\n" => "You are currently {en} commit {id}.\n  (fix conflicts and run \"git {cmd} --continue\")\n  (use \"git {cmd} --skip\" to skip this patch)\n  (use \"git {cmd} --abort\" to cancel the {cmd} operation)\n")
            );
        }
    }
    String::new()
}

fn conflict_name(m: u8) -> &'static str {
    match m {
        1 => dil!("iki yanda da silinmiş:", "both deleted:"),
        2 => dil!("bizde eklenmiş:", "added by us:"),
        4 => dil!("onlarda eklenmiş:", "added by them:"),
        3 => dil!("onlarda silinmiş:", "deleted by them:"),
        5 => dil!("bizde silinmiş:", "deleted by us:"),
        6 => dil!("iki yanda da eklenmiş:", "both added:"),
        _ => dil!("iki yanda da değişmiş:", "both modified:"),
    }
}

fn change_name(d: &Delta) -> &'static str {
    match d.letter() {
        'A' => dil!("yeni dosya:", "new file:"),
        'D' => dil!("silinmiş:", "deleted:"),
        'R' => dil!("ad değişmiş:", "renamed:"),
        'T' => dil!("tür değişmiş:", "typechange:"),
        _ => dil!("değişmiş:", "modified:"),
    }
}

pub fn write_status(p: &Place, out: &mut Out, s: &Status, commit: bool) -> Res<()> {
    let repo = &p.repo;
    match repo.branch() {
        Some(b) => out.line(&dil!(format!("Dal: {b}" => "On branch {b}"))),
        None if os::stat(&repo.path("rebase-merge")).is_some() => {
            let onto = os::read(&repo.path("rebase-merge/onto")).ok().and_then(|d| Id::parse(String::from_utf8_lossy(&d).trim())).map(|i| repo.short(&i)).unwrap_or_default();
            out.line(&dil!(format!("rebase sürüyor; taban: {onto}" => "interactive rebase in progress; onto {onto}")));
        }
        None => {
            let h = repo.head().map(|h| repo.short(&h)).unwrap_or_default();
            out.paint("31", dil!("HEAD ayrık: ", "HEAD detached at "));
            out.line(&h);
        }
    }
    if let Some(n) = tracking_note(repo)? {
        out.line(&n);
    }
    let n = state_note(repo, s);
    if !n.is_empty() {
        out.line(&n);
    }
    if repo.head().is_none() {
        out.line(if commit { dil!("\nİlk işleme\n", "\nInitial commit\n") } else { dil!("\nHenüz hiç işleme yok\n", "\nNo commits yet\n") });
    }
    let item = |out: &mut Out, color: &str, label: &str, width: usize, name: &str| {
        out.text("\t");
        out.paint_line(color, &format!("{label}{}{name}", " ".repeat(width.saturating_sub(label.chars().count()))));
    };
    let name = |d: &Delta| match &d.old {
        Some(o) if d.score.is_some() => format!("{} -> {}", p.show_path(&o.path), p.show_path(d.path())),
        _ => p.show_path(d.path()),
    };
    if !s.staged.is_empty() {
        out.line(dil!("İşlenecek değişiklikler:", "Changes to be committed:"));
        let merging = os::stat(&repo.path("MERGE_HEAD")).is_some();
        let hint = if merging {
            ""
        } else if repo.head().is_some() {
            dil!("  (geri çekmek için: git restore --staged DOSYA)", "  (use \"git restore --staged <file>...\" to unstage)")
        } else {
            dil!("  (geri çekmek için: git rm --cached DOSYA)", "  (use \"git rm --cached <file>...\" to unstage)")
        };
        if !hint.is_empty() {
            out.line(hint);
        }
        s.staged.iter().for_each(|d| item(out, "32", change_name(d), dil!(13, 12), &name(d)));
        out.line("");
    }
    if !s.conflicts.is_empty() {
        out.line(dil!("Çakışan yollar:", "Unmerged paths:"));
        if os::stat(&repo.path("MERGE_HEAD")).is_none() {
            out.line(dil!("  (geri çekmek için: git restore --staged DOSYA)", "  (use \"git restore --staged <file>...\" to unstage)"));
        }
        out.line(dil!("  (çözüldü demek için: git add DOSYA)", "  (use \"git add <file>...\" to mark resolution)"));
        s.conflicts.iter().for_each(|(f, m)| item(out, "31", conflict_name(*m), dil!(24, 17), &p.show_path(f)));
        out.line("");
    }
    if !s.changed.is_empty() {
        let gone = s.changed.iter().any(|d| d.new.is_none());
        out.line(dil!("Hazırlanmamış değişiklikler:", "Changes not staged for commit:"));
        out.line(if gone {
            dil!("  (hazırlamak için: git add/rm DOSYA)", "  (use \"git add/rm <file>...\" to update what will be committed)")
        } else {
            dil!("  (hazırlamak için: git add DOSYA)", "  (use \"git add <file>...\" to update what will be committed)")
        });
        out.line(dil!("  (değişikliği atmak için: git restore DOSYA)", "  (use \"git restore <file>...\" to discard changes in working directory)"));
        s.changed.iter().for_each(|d| item(out, "31", change_name(d), dil!(13, 12), &name(d)));
        out.line("");
    }
    if !s.untracked.is_empty() {
        out.line(dil!("İzlenmeyen dosyalar:", "Untracked files:"));
        out.line(dil!("  (eklemek için: git add DOSYA)", "  (use \"git add <file>...\" to include in what will be committed)"));
        for f in &s.untracked {
            out.text("\t");
            out.paint_line("31", &p.show_path(f));
        }
        out.line("");
    }
    if commit {
        return Ok(());
    }
    if s.staged.is_empty() && !(os::stat(&repo.path("MERGE_HEAD")).is_some() && s.clean()) {
        out.line(if !s.changed.is_empty() || !s.conflicts.is_empty() {
            dil!("hazırlanmış değişiklik yok (git add ya da git commit -a)", "no changes added to commit (use \"git add\" and/or \"git commit -a\")")
        } else if !s.untracked.is_empty() {
            dil!("işlenecek bir şey yok, ama izlenmeyen dosyalar var (git add)", "nothing added to commit but untracked files present (use \"git add\" to track)")
        } else if repo.head().is_none() {
            dil!("işlenecek bir şey yok (dosya oluşturup git add ile ekleyin)", "nothing to commit (create/copy files and use \"git add\" to track)")
        } else {
            dil!("işlenecek bir şey yok, çalışma ağacı temiz", "nothing to commit, working tree clean")
        });
    }
    Ok(())
}

fn status(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "s|short porcelain? b|branch u|untracked-files? ignored z long")?;
    let mut idx = p.index()?;
    let paths = p.paths(&o.everything())?;
    let mode = o.get("untracked-files").unwrap_or("normal");
    let before = idx.bytes();
    let mut s = worktree::status(&p.repo, &mut idx, &paths, mode == "all" || mode.is_empty())?;
    if mode == "no" {
        s.untracked.clear();
    }
    if idx.bytes() != before {
        // Tazelenen dosya bilgileri bir dahakine okumayı azaltır
        let _ = idx.save(&p.repo);
    }
    if !o.has("short") && !o.has("porcelain") {
        write_status(p, out, &s, false)?;
        if o.has("ignored") {
            out.line(dil!("\nYok sayılan dosyalar:", "\nIgnored files:"));
            for f in worktree::untracked(&p.repo, &idx, &paths, false, true)? {
                out.line(&format!("\t{}", p.show_path(&f)));
            }
        }
        return Ok(0);
    }
    let porcelain = o.has("porcelain");
    if porcelain {
        out.color = false;
    }
    let show = |f: &str| {
        let s = if porcelain { quote(f) } else { p.show_path(f) };
        // Boşluklu adlar da tırnaklanır
        if s.contains(' ') && !s.starts_with('"') { format!("\"{s}\"") } else { s }
    };
    if o.has("branch") {
        let b = p.repo.branch();
        let up = b.as_ref().and_then(|b| p.repo.upstream(b));
        let mut l = match &b {
            Some(b) if p.repo.head().is_none() => format!("No commits yet on {b}"),
            Some(b) => b.clone(),
            None => "HEAD (no branch)".into(),
        };
        if let Some(u) = up {
            l += &format!("...{}", brief(&u.2));
            if let (Some(h), Some(t)) = (p.repo.head(), p.repo.read_ref(&u.2)) {
                l += &match p.repo.ahead_behind(&h, &t)? {
                    (0, 0) => String::new(),
                    (n, 0) => format!(" [ahead {n}]"),
                    (0, n) => format!(" [behind {n}]"),
                    (a, b) => format!(" [ahead {a}, behind {b}]"),
                };
            } else {
                l += " [gone]";
            }
        }
        out.line(&format!("## {l}"));
    }
    let mut rows: Vec<(String, char, char, String)> = Vec::new();
    for d in &s.staged {
        let n = match &d.old {
            Some(o) if d.score.is_some() => format!("{} -> {}", show(&o.path), show(d.path())),
            _ => show(d.path()),
        };
        rows.push((d.path().into(), d.letter(), ' ', n));
    }
    for d in &s.changed {
        let c = if idx.get(d.path(), 0).is_some_and(|e| e.intent) { 'A' } else { d.letter() };
        match rows.iter_mut().find(|r| r.0 == d.path()) {
            Some(r) => r.2 = c,
            None => rows.push((d.path().into(), ' ', c, show(d.path()))),
        }
    }
    for (f, m) in &s.conflicts {
        let (x, y) = [('D', 'D'), ('A', 'U'), ('U', 'D'), ('U', 'A'), ('D', 'U'), ('A', 'A'), ('U', 'U')][*m as usize - 1];
        rows.push((f.clone(), x, y, show(f)));
    }
    rows.sort();
    for (_, x, y, n) in rows {
        let bad = x == 'U' || y == 'U' || (x, y) == ('A', 'A') || (x, y) == ('D', 'D');
        out.paint(if bad { "31" } else { "32" }, &x.to_string());
        out.paint("31", &y.to_string());
        out.line(&format!(" {n}"));
    }
    for f in &s.untracked {
        out.paint("31", "??");
        out.line(&format!(" {}", show(f)));
    }
    if o.has("ignored") {
        for f in worktree::untracked(&p.repo, &idx, &paths, false, true)? {
            out.paint("31", "!!");
            out.line(&format!(" {}", show(&f)));
        }
    }
    Ok(0)
}

// ───────────────────────────── log, show, diff ─────────────────────────────

const DIFF_SPEC: &str = "p|u|patch s|no-patch stat shortstat numstat summary name-only name-status U|unified: w|ignore-all-space b|ignore-space-change full-index no-renames M|find-renames? color? no-color";

fn diff_view(o: &Args, out: &mut Out) -> Res<DiffView> {
    let mut v = DiffView {
        patch: o.has("patch"),
        stat: o.has("stat"),
        shortstat: o.has("shortstat"),
        numstat: o.has("numstat"),
        summary: o.has("summary"),
        name_only: o.has("name-only"),
        name_status: o.has("name-status"),
        no_renames: o.has("no-renames"),
        ..DiffView::default()
    };
    if let Some(n) = o.num("unified")? {
        v.style.context = n;
        v.patch = true;
    }
    v.style.full_index = o.has("full-index");
    v.style.space = if o.has("ignore-all-space") {
        Space::All
    } else if o.has("ignore-space-change") {
        Space::Amount
    } else {
        Space::Exact
    };
    if o.has("no-color") || o.get("color") == Some("never") {
        out.color = false;
    } else if o.has("color") && o.get("color") != Some("auto") {
        out.color = true;
    }
    Ok(v)
}

/// `a..b`, `^a`, `a...b` ve düz sürümleri ayırır: (gösterilecek, gizlenecek)
fn range(p: &Place, s: &str, show: &mut Vec<Id>, hide: &mut Vec<Id>) -> Res<()> {
    let r = &p.repo;
    let at = |s: &str| r.resolve_commit(if s.is_empty() { "HEAD" } else { s });
    if let Some((a, b)) = s.split_once("...") {
        let (a, b) = (at(a)?, at(b)?);
        hide.extend(r.merge_bases(&a, &b)?);
        show.extend([a, b]);
    } else if let Some((a, b)) = s.split_once("..") {
        hide.push(at(a)?);
        show.push(at(b)?);
    } else if let Some(a) = s.strip_prefix('^') {
        hide.push(at(a)?);
    } else {
        show.push(at(s)?);
    }
    Ok(())
}

/// `--`siz verilenlerde sürümler ve yollar: ilk sürüm olmayandan sonrası yol
fn revs_and_paths(p: &Place, o: &Args) -> Res<(Vec<String>, Paths)> {
    let mut revs = o.rest.clone();
    let mut paths = o.after.clone().unwrap_or_default();
    if o.after.is_none() {
        let is_rev = |s: &String| range(p, s, &mut Vec::new(), &mut Vec::new()).is_ok() || p.repo.resolve(s).is_ok();
        let n = revs.iter().position(|s| !is_rev(s)).unwrap_or(revs.len());
        paths = revs.split_off(n);
        for f in &paths {
            let t = p.path(f)?;
            let known = os::lstat(&join(p.repo.work.as_deref().unwrap_or(""), &t)).is_some()
                || f.contains(['*', '?'])
                || p.index().is_ok_and(|i| i.get(&t, 0).is_some() || !i.under(&t).is_empty());
            if !known {
                return Err(dil!(
                    format!("'{f}' ne bir sürüm ne de bir dosya (silinmiş dosya için: -- {f})" => "ambiguous argument '{f}': unknown revision or path not in the working tree.")
                ));
            }
        }
    }
    Ok((revs, p.paths(&paths)?))
}

fn when(s: &str) -> Res<i64> {
    let bad = || dil!(format!("tarih anlaşılmadı: {s}" => "date not understood: {s}"));
    if let Ok(t) = s.trim_start_matches('@').parse::<i64>()
        && s.len() > 8
    {
        return Ok(t);
    }
    // `2024-05-01` ya da `3.days.ago`
    let w: Vec<&str> = s.split(['-', ' ', '.', '/', ':', 'T']).filter(|w| !w.is_empty()).collect();
    if w.len() >= 3
        && let (Ok(y), Ok(m), Ok(d)) = (w[0].parse::<i64>(), w[1].parse::<i64>(), w[2].parse::<i64>())
        && y > 1000
    {
        let (yy, mm) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
        let days = yy * 365 + yy.div_euclid(4) - yy.div_euclid(100) + yy.div_euclid(400) + (mm * 153 + 2) / 5 + d - 1 - 719468;
        let part = |i: usize| w.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
        let t = days * 86400 + part(3) * 3600 + part(4) * 60 + part(5);
        return Ok(t - os::zone(t) as i64 * 60);
    }
    let unit = |u: &str| match u.trim_end_matches('s') {
        "second" | "saniye" => Some(1),
        "minute" | "dakika" => Some(60),
        "hour" | "saat" => Some(3600),
        "day" | "gün" => Some(86400),
        "week" | "hafta" => Some(7 * 86400),
        "month" | "ay" => Some(30 * 86400),
        "year" | "yıl" => Some(365 * 86400),
        _ => None,
    };
    match w.as_slice() {
        ["yesterday"] | ["dün"] => Ok(os::now() - 86400),
        [n, u, ..] => Ok(os::now() - n.parse::<i64>().map_err(|_| bad())? * unit(u).ok_or_else(bad)?),
        _ => Err(bad()),
    }
}

const LOG_SPEC: &str = "oneline n|max-count: # skip: author: grep: since|after: until|before: merges no-merges first-parent reverse all branches tags remotes graph decorate? no-decorate pretty|format? date: abbrev-commit no-abbrev-commit follow count p|u|patch s|no-patch stat shortstat numstat summary name-only name-status U|unified: w|ignore-all-space b|ignore-space-change full-index no-renames M|find-renames? color? no-color";

fn log_view(p: &Place, o: &Args, out: &mut Out) -> Res<LogView> {
    let mut v = LogView { diff: diff_view(o, out)?, graph: o.has("graph"), ..LogView::default() };
    if let Some(f) = o.get("format") {
        v.pretty = Pretty::parse(f).ok_or_else(|| dil!(format!("bilinmeyen biçim: {f}" => "invalid --pretty format: {f}")))?;
    }
    if o.has("oneline") {
        v.pretty = Pretty::Oneline;
    }
    v.abbrev = o.has("abbrev-commit") || o.has("oneline");
    if let Some(d) = o.get("date") {
        v.dates = Dates::parse(d).ok_or_else(|| dil!(format!("bilinmeyen tarih biçimi: {d}" => "unknown date format {d}")))?;
    }
    if (out.tty || o.has("decorate")) && !o.has("no-decorate") && o.get("decorate") != Some("no") {
        v.names = Some(Names::load(&p.repo));
    }
    Ok(v)
}

fn log(p: &Place, name: &str, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, LOG_SPEC)?;
    let (revs, paths) = revs_and_paths(p, &o)?;
    let (mut show, mut hide) = (Vec::new(), Vec::new());
    for r in &revs {
        range(p, r, &mut show, &mut hide)?;
    }
    for (flag, prefix) in [("all", "refs/"), ("branches", "refs/heads/"), ("tags", "refs/tags/"), ("remotes", "refs/remotes/")] {
        if o.has(flag) {
            show.extend(p.repo.refs(prefix).values().filter_map(|i| p.repo.peel(i, Kind::Commit).ok()));
        }
    }
    if o.has("all") {
        show.extend(p.repo.head());
    }
    if show.is_empty() {
        let Some(h) = p.repo.head() else {
            let b = p.repo.branch().unwrap_or_default();
            return Err(dil!(format!("'{b}' dalında henüz hiç işleme yok" => "your current branch '{b}' does not have any commits yet")));
        };
        show.push(h);
    }
    let f = Filter {
        max: o.num("max-count")?.or(o.num("n")?),
        skip: o.num("skip")?.unwrap_or(0),
        author: o.get("author").map(String::from),
        grep: o.get("grep").map(String::from),
        since: o.get("after").map(when).transpose()?,
        until: o.get("before").map(when).transpose()?,
        merges: if o.has("merges") {
            Some(true)
        } else if o.has("no-merges") {
            Some(false)
        } else {
            None
        },
        reverse: o.has("reverse"),
    };
    let trail = Trail { paths, first_parent: o.has("first-parent") };
    let mut v = log_view(p, &o, out)?;
    if name == "log" {
        history::log(&p.repo, out, &show, &hide, trail, &f, &v)?;
        return Ok(0);
    }
    if name == "rev-list" {
        if o.has("count") {
            let mut n = 0;
            for c in p.repo.walk_with(&show, &hide, trail)? {
                c?;
                n += 1;
            }
            out.line(&n.to_string());
            return Ok(0);
        }
        v.pretty = Pretty::Custom { text: "%H".into(), ends: true };
        history::log(&p.repo, out, &show, &hide, trail, &f, &v)?;
        return Ok(0);
    }
    // shortlog
    let mut by: alloc::collections::BTreeMap<String, Vec<String>> = Default::default();
    for c in p.repo.walk_with(&show, &hide, trail)? {
        let c = c?.1;
        by.entry(Person::parse(&c.author).name).or_default().push(c.subject());
    }
    for (n, l) in by {
        out.line(&format!("{n} ({}):", l.len()));
        l.iter().rev().for_each(|s| out.line(&format!("      {s}")));
        out.line("");
    }
    Ok(0)
}

fn show(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, LOG_SPEC)?;
    let mut revs = o.rest.clone();
    let mut paths = p.paths(o.after.as_deref().unwrap_or(&[]))?;
    if o.after.is_none() && revs.len() > 1 {
        (revs, paths) = revs_and_paths(p, &o)?;
    }
    if revs.is_empty() {
        p.repo.head_or_fail()?;
        revs.push("HEAD".into());
    }
    let mut v = log_view(p, &o, out)?;
    v.merges = true;
    if !v.diff.any() && !o.has("no-patch") {
        v.diff.patch = true;
    }
    for (i, r) in revs.iter().enumerate() {
        history::show(&p.repo, out, r, &paths, &v, i == 0)?;
    }
    Ok(0)
}

fn diff_cmd(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(
        a,
        "cached|staged q|quiet exit-code merge-base no-index p|u|patch s|no-patch stat shortstat numstat summary name-only name-status U|unified: w|ignore-all-space b|ignore-space-change full-index no-renames M|find-renames? color? no-color",
    )?;
    let _ = DIFF_SPEC;
    let mut v = diff_view(&o, out)?;
    if !v.any() {
        v.patch = true;
    }
    let (revs, paths) = revs_and_paths(p, &o)?;
    let r = &p.repo;
    let tree = |s: &str| -> Res<Files> { r.files(&r.peel(&r.resolve(if s.is_empty() { "HEAD" } else { s })?, Kind::Tree)?) };
    let mut idx = p.index()?;
    let written = idx.written;
    let l = match revs.as_slice() {
        [] if !o.has("staged") => {
            for c in idx.conflicts().into_iter().filter(|c| paths.has(c)).map(String::from).collect::<Vec<_>>() {
                let side = |n: u16| idx.get(&c, n).map(|e| Side { path: c.clone(), mode: e.mode, id: e.id });
                let now = os::lstat(&join(r.work()?, &c)).map(|m| Side { path: c.clone(), mode: worktree::file_mode(r, &m, None), id: Id::ZERO });
                match [side(2), side(3)] {
                    _ if v.name_only => out.line(&quote(&c)),
                    _ if v.name_status => out.line(&format!("U\t{}", quote(&c))),
                    _ if !v.patch => {}
                    old if old.iter().all(Option::is_some) && now.is_some() => combined::patch(r, out, &c, &old, &now, &v.style)?,
                    _ => out.line(&format!("* Unmerged path {}", quote(&c))),
                }
            }
            let mut l = worktree::unstaged(r, &mut idx, &paths)?;
            // `git add -N` ile eklenen dosya yeni görünür
            l.retain(|d| paths.has(d.path()));
            l
        }
        [] | [_] if o.has("staged") => {
            let base = match revs.first() {
                Some(s) => tree(s)?,
                None => tree_of(r, r.head().as_ref())?,
            };
            history::between(r, &base, &idx.files(), &paths, &v)
        }
        [one] if !one.contains("..") => {
            // Sürüm ile çalışma ağacı
            let base = match o.has("merge-base") {
                true => tree_of(r, r.merge_bases(&r.resolve_commit(one)?, &r.head_or_fail()?)?.first())?,
                false => tree(one)?,
            };
            let mut now = Files::new();
            for ((f, stage), e) in idx.entries.iter_mut() {
                if *stage > 0 || !paths.has(f) {
                    continue;
                }
                match worktree::check(r, f, e, written)? {
                    None => drop(now.insert(f.clone(), (e.mode, e.id))),
                    Some(Some(m)) => {
                        let same = e.intent.then_some(()).is_none()
                            && base
                                .get(f)
                                .is_some_and(|b| b.0 == m && diff::load(r, &Side { path: f.clone(), mode: m, id: Id::ZERO }).is_ok_and(|d| Id::of(Kind::Blob, &d) == b.1));
                        now.insert(f.clone(), if same { base[f] } else { (m, Id::ZERO) });
                    }
                    Some(None) => {}
                }
            }
            history::between(r, &base, &now, &paths, &v)
        }
        [one] => {
            let (a, b) = match one.split_once("...") {
                Some((a, b)) => {
                    let c = |s: &str| r.resolve_commit(if s.is_empty() { "HEAD" } else { s });
                    let (a, b) = (c(a)?, c(b)?);
                    (tree_of(r, r.merge_bases(&a, &b)?.first())?, tree_of(r, Some(&b))?)
                }
                None => {
                    let (a, b) = one.split_once("..").unwrap();
                    (tree(a)?, tree(b)?)
                }
            };
            history::between(r, &a, &b, &paths, &v)
        }
        [a, b] => {
            let (x, y) = (r.resolve(a)?, r.resolve(b)?);
            if let ((Kind::Blob, _), (Kind::Blob, _)) = (r.read(&x)?, r.read(&y)?) {
                let name = |s: &str| s.rsplit(':').next().unwrap_or(s).to_string();
                let side = |s: &str, id| Some(Side { path: name(s), mode: mode::FILE, id });
                alloc::vec![Delta { old: side(a, x), new: side(b, y), score: None }]
            } else {
                history::between(r, &tree(a)?, &tree(b)?, &paths, &v)
            }
        }
        _ => return Err(dil!("en çok iki sürüm karşılaştırılır", "at most two revisions can be compared").into()),
    };
    if !o.has("quiet") && !o.has("no-patch") {
        history::write_diff(r, out, &l, &v)?;
    }
    Ok(((o.has("quiet") || o.has("exit-code")) && !l.is_empty()) as i32)
}

fn blame(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "w")?;
    let l = o.everything();
    let (rev, file) = match l.as_slice() {
        [f] => (None, f),
        [r, f] => (Some(p.repo.resolve_commit(r)?), f),
        _ => return Err(dil!("kullanım: git blame [SÜRÜM] DOSYA", "usage: git blame [REV] FILE").into()),
    };
    history::blame(&p.repo, out, rev, &p.path(file)?)?;
    Ok(0)
}

// ───────────────────────────── Dallar ve etiketler ─────────────────────────────

pub fn check_branch(name: &str) -> Res<()> {
    if valid_branch(name) { Ok(()) } else { Err(dil!(format!("'{name}' geçerli bir dal adı değil" => "'{name}' is not a valid branch name"))) }
}

/// `start` bir uzak dalsa onu izler.
pub fn track(repo: &Repo, name: &str, start: &str, always: bool) -> Res<()> {
    let Some(full) = repo.full_name(start) else { return Ok(()) };
    let full = repo.symbolic(&full).unwrap_or(full);
    let found = if let Some(r) = full.strip_prefix("refs/remotes/") {
        r.split_once('/').map(|(r, b)| (r.to_string(), format!("refs/heads/{b}")))
    } else if always && full.starts_with("refs/heads/") {
        Some((".".into(), full.clone()))
    } else {
        None
    };
    let Some((remote, merge)) = found else { return Ok(()) };
    repo.set_config(&format!("branch.{name}.remote"), Some(&remote))?;
    repo.set_config(&format!("branch.{name}.merge"), Some(&merge))?;
    os::out(dil!(format!("'{name}' dalı artık '{}' dalını izliyor.\n" => "branch '{name}' set up to track '{}'.\n", brief(&full))).as_bytes());
    Ok(())
}

fn branch(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(
        a,
        "a|all r|remotes v|verbose d|delete D m|move M f|force u|set-upstream-to: unset-upstream show-current l|list t|track no-track merged? no-merged? contains: q|quiet",
    )?;
    let r = &p.repo;
    let cur = r.branch();
    let full = |n: &str| format!("refs/heads/{n}");
    let missing = |n: &str| dil!(format!("'{n}' diye bir dal yok" => "branch '{n}' not found"));
    if o.has("show-current") {
        cur.iter().for_each(|b| out.line(b));
        return Ok(0);
    }
    if o.has("delete") || o.has("D") {
        for n in &o.rest {
            let (name, what) = if o.has("remotes") { (format!("refs/remotes/{n}"), n) } else { (full(n), n) };
            let id = r.read_ref(&name).ok_or_else(|| missing(n))?;
            if cur.as_ref() == Some(n) && !o.has("remotes") {
                return Err(dil!(format!("'{n}' dalı açık, silinemez" => "cannot delete branch '{n}': it is checked out")));
            }
            if o.has("delete") && !o.has("force") && !o.has("remotes") {
                let base = r.upstream(n).and_then(|u| r.read_ref(&u.2)).or(r.head());
                if !base.is_some_and(|b| r.is_ancestor(&id, &b).unwrap_or(false)) {
                    return Err(dil!(
                        format!("'{n}' dalı birleştirilmemiş. Yine de silmek için: git branch -D {n}" => "the branch '{n}' is not fully merged.\nIf you are sure you want to delete it, run 'git branch -D {n}'")
                    ));
                }
            }
            r.delete_ref(&name)?;
            if !o.has("remotes") {
                let f = r.path("config");
                let t = os::read(&f)?;
                os::write(&f, config::remove_section(&String::from_utf8_lossy(&t), &format!("branch.{n}")).as_bytes())?;
            }
            out.line(&dil!(format!("{what} dalı silindi ({} idi)." => "Deleted branch {what} (was {}).", r.short(&id))));
        }
        return Ok(0);
    }
    if o.has("move") || o.has("M") {
        let (old, new) = match o.rest.as_slice() {
            [n] => (cur.clone().ok_or_else(|| dil!("açık bir dal yok", "not on a branch").to_string())?, n.clone()),
            [a, b] => (a.clone(), b.clone()),
            _ => return Err(dil!("yeni adı yazın", "please give the new name").into()),
        };
        check_branch(&new)?;
        let head = cur.as_deref() == Some(&old);
        if r.read_ref(&full(&new)).is_some() && !o.has("M") && !o.has("force") {
            return Err(dil!(format!("'{new}' dalı zaten var" => "a branch named '{new}' already exists")));
        }
        match r.read_ref(&full(&old)) {
            Some(id) => {
                let log = os::read(&r.path(&format!("logs/{}", full(&old)))).ok();
                r.delete_ref(&full(&old))?;
                r.update_ref(&full(&new), &id, None, "")?;
                if let Some(l) = log {
                    let f = r.path(&format!("logs/{}", full(&new)));
                    os::mkdirs(&f[..f.rfind('/').unwrap_or(0)])?;
                    os::write(&f, &l)?;
                }
            }
            None if head => {}
            None => return Err(missing(&old)),
        }
        if head {
            r.set_head(&full(&new), &format!("Branch: renamed {} to {}", full(&old), full(&new)))?;
        }
        for k in ["remote", "merge"] {
            if let Some(v) = r.config.get(&format!("branch.{old}.{k}")) {
                r.set_config(&format!("branch.{new}.{k}"), Some(v))?;
                r.set_config(&format!("branch.{old}.{k}"), None)?;
            }
        }
        return Ok(0);
    }
    if let Some(u) = o.get("set-upstream-to") {
        let b = o.rest.first().cloned().or(cur).ok_or_else(|| dil!("açık bir dal yok", "not on a branch").to_string())?;
        if r.full_name(u).is_none() {
            return Err(dil!(format!("'{u}' diye bir dal yok (önce git fetch gerekebilir)" => "the requested upstream branch '{u}' does not exist")));
        }
        track(r, &b, u, true)?;
        return Ok(0);
    }
    if o.has("unset-upstream") {
        let b = o.rest.first().cloned().or(cur).unwrap_or_default();
        r.set_config(&format!("branch.{b}.remote"), None)?;
        r.set_config(&format!("branch.{b}.merge"), None)?;
        return Ok(0);
    }
    if let Some(n) = o.rest.first().filter(|_| !o.has("list")) {
        check_branch(n)?;
        let start = o.rest.get(1).map_or("HEAD", |s| s.as_str());
        let id = if start == "HEAD" { r.head_or_fail()? } else { r.resolve_commit(start)? };
        let old = r.read_ref(&full(n));
        if old.is_some() {
            if !o.has("force") {
                return Err(dil!(format!("'{n}' dalı zaten var" => "a branch named '{n}' already exists")));
            }
            if cur.as_ref() == Some(n) {
                return Err(dil!(format!("'{n}' dalı açık, taşınamaz" => "cannot force update the branch '{n}': it is checked out")));
            }
        }
        r.update_ref(&full(n), &id, old, &format!("branch: Created from {start}"))?;
        if !o.has("no-track") {
            track(r, n, start, o.has("track"))?;
        }
        return Ok(0);
    }
    // Liste
    let mut l: Vec<(String, Id, &str)> = Vec::new();
    if !o.has("remotes") {
        if cur.is_none()
            && let Some(h) = r.head()
        {
            l.push((dil!(format!("(HEAD ayrık: {})" => "(HEAD detached at {})", r.short(&h))), h, "*"));
        }
        l.extend(r.refs("refs/heads/").into_iter().map(|(n, i)| {
            let b = brief(&n).to_string();
            let m = if cur.as_ref() == Some(&b) { "*" } else { " " };
            (b, i, m)
        }));
    }
    if o.has("remotes") || o.has("all") {
        for (n, i) in r.refs("refs/remotes/") {
            let short = if o.has("all") { &n["refs/".len()..] } else { brief(&n) };
            let link = r.symbolic(&n).map(|t| format!(" -> {}", brief(&t))).unwrap_or_default();
            l.push((format!("{short}{link}"), i, " "));
        }
    }
    let pat = Paths(o.rest.clone());
    let at = |k: &str| -> Res<Option<Id>> { o.get(k).map(|v| if v.is_empty() { r.head_or_fail() } else { r.resolve_commit(v) }).transpose() };
    let (merged, unmerged, contains) = (at("merged")?, at("no-merged")?, at("contains")?);
    let mut keep = Vec::new();
    for b in l {
        if pat.has(&b.0)
            && merged.map_or(Ok(true), |m| r.is_ancestor(&b.1, &m))?
            && unmerged.map_or(Ok(true), |m| r.is_ancestor(&b.1, &m).map(|x| !x))?
            && contains.map_or(Ok(true), |m| r.is_ancestor(&m, &b.1))?
        {
            keep.push(b);
        }
    }
    let wide = keep.iter().map(|b| b.0.chars().count()).max().unwrap_or(0);
    let level = o.all("verbose").count();
    for (n, i, m) in keep {
        let remote = n.starts_with("remotes/") || o.has("remotes");
        out.text(&format!("{m} "));
        let color = if m == "*" {
            "32"
        } else if remote {
            "31"
        } else {
            ""
        };
        if color.is_empty() {
            out.text(&n)
        } else {
            out.paint(color, &n)
        }
        if level > 0 && !n.contains(" -> ") {
            let mut note = String::new();
            if !remote && let Some(u) = r.upstream(&n) {
                let gap = match r.read_ref(&u.2).map(|t| r.ahead_behind(&i, &t)).transpose()? {
                    None => dil!("yok", "gone").into(),
                    Some((0, 0)) => String::new(),
                    Some((a, 0)) => dil!(format!("{a} ileride" => "ahead {a}")),
                    Some((0, b)) => dil!(format!("{b} geride" => "behind {b}")),
                    Some((a, b)) => dil!(format!("{a} ileride, {b} geride" => "ahead {a}, behind {b}")),
                };
                note = match (level > 1, gap.is_empty()) {
                    (true, true) => format!("[{}] ", brief(&u.2)),
                    (true, false) => format!("[{}: {gap}] ", brief(&u.2)),
                    (false, true) => String::new(),
                    (false, false) => format!("[{gap}] "),
                };
            }
            out.text(&format!("{} {} {note}{}", " ".repeat(wide - n.chars().count()), r.short(&i), r.commit(&i)?.subject()));
        }
        out.line("");
    }
    Ok(0)
}

fn tag(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "a|annotate m|message: d|delete f|force l|list n? points-at:")?;
    let r = &p.repo;
    let full = |n: &str| format!("refs/tags/{n}");
    if o.has("delete") {
        for n in &o.rest {
            let id = r.read_ref(&full(n)).ok_or_else(|| dil!(format!("'{n}' etiketi yok" => "tag '{n}' not found")))?;
            r.delete_ref(&full(n))?;
            out.line(&dil!(format!("'{n}' etiketi silindi ({} idi)" => "Deleted tag '{n}' (was {})", r.short(&id))));
        }
        return Ok(0);
    }
    if o.has("list") || o.rest.is_empty() {
        let pat = Paths(o.rest.clone());
        let at = o.get("points-at").map(|s| r.resolve_commit(s)).transpose()?;
        for (n, i) in r.refs("refs/tags/") {
            let b = brief(&n);
            if !pat.has(b) || at.is_some_and(|a| r.peel(&i, Kind::Commit) != Ok(a)) {
                continue;
            }
            if o.has("n") {
                let text = match r.read(&i)? {
                    (Kind::Tag, d) => super::object::subject(&Tag::parse(&d)?.message),
                    (Kind::Commit, d) => Commit::parse(&d)?.subject(),
                    _ => String::new(),
                };
                out.line(&format!("{b:<15} {text}"));
            } else {
                out.line(b);
            }
        }
        return Ok(0);
    }
    let n = &o.rest[0];
    if !valid_ref(&full(n)) || n.starts_with('-') {
        return Err(dil!(format!("'{n}' geçerli bir etiket adı değil" => "'{n}' is not a valid tag name")));
    }
    let old = r.read_ref(&full(n));
    if old.is_some() && !o.has("force") {
        return Err(dil!(format!("'{n}' etiketi zaten var" => "tag '{n}' already exists")));
    }
    let mut id = match o.rest.get(1) {
        Some(s) => r.resolve(s)?,
        None => r.head_or_fail()?,
    };
    if o.has("annotate") || o.has("message") {
        let text = match o.get("message") {
            Some(_) => o.all("message").collect::<Vec<_>>().join("\n\n"),
            None => seq::ask_message(
                r,
                "TAG_EDITMSG",
                &dil!(
                    format!("\n# '{n}' etiketinin iletisini yazın. '#' ile başlayan satırlar atılır.\n" => "\n#\n# Write a message for tag:\n#   {n}\n# Lines starting with '#' will be ignored.\n")
                ),
            )?,
        };
        let text = seq::tidy(&text, false);
        if text.is_empty() {
            return Err(dil!("etiketin iletisi boş", "no tag message").into());
        }
        let kind = r.read(&id)?.0;
        id = r.write(Kind::Tag, &Tag { object: id, kind, name: n.clone(), tagger: r.ident("COMMITTER")?.to_string(), message: text }.write())?;
    }
    r.update_ref(&full(n), &id, old, "")?;
    if let Some(old) = old.filter(|o| *o != id) {
        out.line(&dil!(format!("'{n}' etiketi güncellendi ({} idi)" => "Updated tag '{n}' (was {})", r.short(&old))));
    }
    Ok(0)
}

// ───────────────────────────── Uzak depolar ─────────────────────────────

fn remotes(r: &Repo) -> BTreeSet<String> {
    r.config.values.iter().filter_map(|(k, _)| k.strip_prefix("remote.")?.strip_suffix(".url").map(String::from)).collect()
}

fn remote_cmd(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "v|verbose f")?;
    let r = &p.repo;
    let url = |n: &str| format!("remote.{n}.url");
    let known = |n: &str| if r.config.get(&url(n)).is_some() { Ok(()) } else { Err(dil!(format!("'{n}' adlı uzak depo yok" => "No such remote '{n}'"))) };
    let args: Vec<&str> = o.rest.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => {
            for n in remotes(r) {
                if o.has("verbose") {
                    let u = r.config.get(&url(&n)).unwrap_or("");
                    // Adreste parola varsa gösterilmez
                    let secret = u.split_once("://").and_then(|x| x.1.split_once('@')).is_some_and(|x| x.0.contains(':') && !x.0.contains('/'));
                    let u = if secret { public_url(u) } else { u.into() };
                    out.line(&dil!(format!("{n}\t{u} (getir)" => "{n}\t{u} (fetch)")));
                    out.line(&dil!(format!("{n}\t{u} (gönder)" => "{n}\t{u} (push)")));
                } else {
                    out.line(&n);
                }
            }
        }
        ["add", n, u] => {
            if !valid_ref(&format!("refs/remotes/{n}/x")) || n.starts_with('-') {
                return Err(dil!(format!("'{n}' geçerli bir ad değil" => "'{n}' is not a valid remote name")));
            }
            if known(n).is_ok() {
                return Err(dil!(format!("'{n}' zaten var" => "remote {n} already exists.")));
            }
            remote::Place::parse(u)?;
            r.set_config(&url(n), Some(u))?;
            r.set_config(&format!("remote.{n}.fetch"), Some(&format!("+refs/heads/*:refs/remotes/{n}/*")))?;
            if o.has("f") {
                return run(&["fetch".into(), n.to_string()]);
            }
        }
        ["remove" | "rm", n] => {
            known(n)?;
            for x in r.refs(&format!("refs/remotes/{n}/")).into_keys() {
                r.delete_ref(&x)?;
            }
            let f = r.path("config");
            let mut t = config::remove_section(&String::from_utf8_lossy(&os::read(&f)?), &format!("remote.{n}"));
            for (k, v) in &r.config.values {
                if let Some(b) = k.strip_prefix("branch.").and_then(|k| k.strip_suffix(".remote")).filter(|_| v == n) {
                    t = config::edit(&config::edit(&t, k, None, false), &format!("branch.{b}.merge"), None, false);
                }
            }
            os::write(&f, t.as_bytes())?;
        }
        ["rename", old, new] => {
            known(old)?;
            if known(new).is_ok() || !valid_ref(&format!("refs/remotes/{new}/x")) {
                return Err(dil!(format!("'{new}' kullanılamaz" => "cannot use the name '{new}'")));
            }
            r.set_config(&url(new), r.config.get(&url(old)))?;
            r.set_config(&format!("remote.{new}.fetch"), Some(&format!("+refs/heads/*:refs/remotes/{new}/*")))?;
            for (k, v) in &r.config.values {
                if k.starts_with("branch.") && k.ends_with(".remote") && v == old {
                    r.set_config(k, Some(new))?;
                }
            }
            for (n, i) in r.refs(&format!("refs/remotes/{old}/")) {
                let to = n.replacen(&format!("/{old}/"), &format!("/{new}/"), 1);
                match r.symbolic(&n) {
                    Some(t) => r.write_symbolic(&to, &t.replacen(&format!("/{old}/"), &format!("/{new}/"), 1))?,
                    None => r.update_ref(&to, &i, None, "remote: renamed")?,
                }
                r.delete_ref(&n)?;
            }
            let f = r.path("config");
            let t = os::read(&f)?;
            os::write(&f, config::remove_section(&String::from_utf8_lossy(&t), &format!("remote.{old}")).as_bytes())?;
        }
        ["set-url", n, u] => {
            known(n)?;
            remote::Place::parse(u)?;
            r.set_config(&url(n), Some(u))?;
        }
        ["get-url", n] => {
            known(n)?;
            out.line(r.config.get(&url(n)).unwrap_or(""));
        }
        _ => {
            return Err(dil!(
                "kullanım: git remote [-v] | add AD ADRES | remove AD | rename ESKİ YENİ | set-url AD ADRES | get-url AD",
                "usage: git remote [-v] | add NAME URL | remove NAME | rename OLD NEW | set-url NAME URL | get-url NAME"
            )
            .into());
        }
    }
    Ok(0)
}

pub const FETCH_SPEC: &str = "p|prune t|tags depth: unshallow q|quiet f|force all v|verbose";

pub fn fetch_options(o: &Args) -> Res<FetchOptions> {
    let depth = if o.has("unshallow") { Some(0x7fff_ffff) } else { o.num("depth")?.filter(|d| *d > 0) };
    Ok(FetchOptions { depth, prune: o.has("prune"), tags: o.has("tags"), quiet: o.has("quiet"), force: o.has("force") })
}

fn fetch(p: &Place, a: &[String]) -> Res<i32> {
    let o = parse(a, FETCH_SPEC)?;
    let f = fetch_options(&o)?;
    if o.has("all") {
        for n in remotes(&p.repo) {
            sync::fetch(&p.repo, &n, &[], &f)?;
        }
        return Ok(0);
    }
    let name = o.rest.first().cloned().unwrap_or_else(|| sync::default_remote(&p.repo));
    sync::fetch(&p.repo, &name, o.rest.get(1..).unwrap_or(&[]), &f)?;
    Ok(0)
}

fn push(p: &Place, a: &[String]) -> Res<i32> {
    let o = parse(a, "u|set-upstream f|force force-with-lease? tags all d|delete q|quiet n|dry-run follow-tags v|verbose")?;
    let r = &p.repo;
    let remote = o.rest.first().cloned().unwrap_or_else(|| sync::default_remote(r));
    let mut specs: Vec<String> = o.rest.iter().skip(1).map(|s| if o.has("delete") { format!(":{s}") } else { s.clone() }).collect();
    if o.has("all") {
        specs.extend(r.refs("refs/heads/").into_keys());
    }
    if o.has("tags") {
        specs.extend(r.refs("refs/tags/").into_keys());
    }
    if specs.is_empty() && !o.has("tags") && !o.has("all") {
        let b = r.branch().ok_or_else(|| dil!("açık bir dal yok; ne gönderileceğini yazın", "you are not currently on a branch; say what to push").to_string())?;
        r.head_or_fail()?;
        match r.upstream(&b).filter(|u| u.0 == remote) {
            Some(u) if brief(&u.1) == b || o.has("set-upstream") => specs.push(b),
            Some(u) => {
                return Err(dil!(
                    format!("'{b}' dalının izlediği dalın adı farklı. Açıkça yazın: git push {remote} HEAD:{}" => "the upstream branch of '{b}' has a different name. To push to it, use: git push {remote} HEAD:{}", brief(&u.1))
                ));
            }
            None if o.has("set-upstream") || !o.rest.is_empty() => specs.push(b),
            None => {
                return Err(dil!(
                    format!("'{b}' dalı henüz bir uzak dalı izlemiyor. İlk gönderim için:\n\n    git push --set-upstream {remote} {b}\n" => "The current branch {b} has no upstream branch.\nTo push the current branch and set the remote as upstream, use\n\n    git push --set-upstream {remote} {b}\n")
                ));
            }
        }
    }
    let ok = sync::push(
        r,
        &remote,
        &specs,
        &PushOptions { force: o.has("force"), lease: o.has("force-with-lease"), upstream: o.has("set-upstream"), quiet: o.has("quiet"), dry: o.has("dry-run") },
    )?;
    if !ok {
        os::err(dil!("hata: bazı adlar gönderilemedi\n", "error: failed to push some refs\n"));
    }
    Ok(!ok as i32)
}

// ───────────────────────────── Alt düzey ─────────────────────────────

fn reflog(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "n|max-count: #")?;
    let args: Vec<&String> = o.rest.iter().filter(|a| *a != "show").collect();
    let name = args.first().map_or("HEAD", |s| s.as_str());
    let full = p.repo.full_name(name).ok_or_else(|| dil!(format!("bilinmeyen ad: {name}" => "unknown ref: {name}")))?;
    let l = p.repo.log_of(&full);
    let max = o.num("max-count")?.or(o.num("n")?).unwrap_or(usize::MAX);
    for (i, e) in l.iter().rev().enumerate().take(max) {
        out.paint("33", &p.repo.short(&e.new));
        out.line(&format!(" {name}@{{{i}}}: {}", e.message));
    }
    Ok(0)
}

/// Bütün nesneleri tek pakete toplar.
fn gc(r: &Repo) -> Res<i32> {
    let mut tips = remote::tips(r);
    // Günlüklerdeki ve dizindeki nesneler de yaşar
    let mut names: Vec<String> = r.refs("refs/").into_keys().collect();
    names.push("HEAD".into());
    for n in names {
        tips.extend(r.log_of(&n).iter().map(|e| e.new).filter(|i| r.has(i)));
    }
    for f in ["MERGE_HEAD", "ORIG_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        tips.extend(r.read_ref(f).filter(|i| r.has(i)));
    }
    tips.extend(Index::load(r)?.entries.values().filter(|e| e.mode != mode::COMMIT && !e.intent).map(|e| e.id));
    tips.sort();
    tips.dedup();
    let mut l = r.missing(&tips, &[])?;
    if l.is_empty() {
        return Ok(0);
    }
    let old = r.pack_paths();
    let bar = super::ui::Progress::new(false);
    let (d, mut items) = super::pack::build(&mut l, &|i| r.read(i).map(|x| x.1), &mut |n, t| bar.show(dil!("Nesneler sıkıştırılıyor", "Compressing objects"), n, t))?;
    bar.end();
    let packed: BTreeSet<Id> = items.iter().map(|i| i.id).collect();
    r.add_pack(&d, &mut items)?;
    let new = format!("pack-{}", Id::from(&d[d.len() - 20..]));
    // Eski paketler: içindeki her şey yenide varsa
    for b in old.iter().filter(|b| !b.ends_with(&new) && b.starts_with(&r.git)) {
        let pk = super::pack::Pack::open(b)?;
        if (0..pk.count).all(|i| packed.contains(&pk.id(i))) {
            for e in ["idx", "pack"] {
                let _ = os::remove(&format!("{b}.{e}"));
            }
        }
    }
    let loose = r.loose_ids();
    for i in loose.iter().filter(|i| packed.contains(i)) {
        let h = i.to_string();
        let _ = os::remove(&r.path(&format!("objects/{}/{}", &h[..2], &h[2..])));
        let _ = os::remove(&r.path(&format!("objects/{}", &h[..2])));
    }
    r.reload();
    os::err(&dil!(format!("{} nesne {} KiB'lık pakette.\n" => "{} objects in a pack of {} KiB.\n", packed.len(), d.len() / 1024)));
    Ok(0)
}

fn rev_parse(a: &[String], out: &mut Out) -> Res<i32> {
    let p = Place::find()?;
    let (mut short, mut verify, mut abbrev, mut quiet) = (false, false, false, false);
    for s in a {
        match s.as_str() {
            "--short" => short = true,
            "--verify" => verify = true,
            "-q" | "--quiet" => quiet = true,
            "--abbrev-ref" => abbrev = true,
            "--git-dir" => out.line(if p.prefix.is_empty() && p.repo.work.is_some() { ".git" } else { &p.repo.git }),
            "--show-toplevel" => out.line(p.repo.work()?),
            "--show-prefix" => out.line(&if p.prefix.is_empty() { String::new() } else { format!("{}/", p.prefix) }),
            "--is-inside-work-tree" => out.line(if p.repo.work.is_some() { "true" } else { "false" }),
            "--is-bare-repository" => out.line(if p.repo.work.is_some() { "false" } else { "true" }),
            "HEAD" if abbrev => out.line(&p.repo.branch().unwrap_or("HEAD".into())),
            s if abbrev => {
                let n = match s.strip_suffix("@{u}").or(s.strip_suffix("@{upstream}")) {
                    Some(b) => p.repo.upstream(&if b.is_empty() { p.repo.branch().unwrap_or_default() } else { b.into() }).map(|u| u.2),
                    None => p.repo.full_name(s),
                };
                out.line(brief(&n.ok_or_else(|| s.to_string())?));
            }
            s if s.contains("..") && !verify => {
                let (mut show, mut hide) = (Vec::new(), Vec::new());
                range(&p, s, &mut show, &mut hide)?;
                show.iter().for_each(|i| out.line(&i.to_string()));
                hide.iter().for_each(|i| out.line(&format!("^{i}")));
            }
            s => match p.repo.resolve(s) {
                Ok(i) => out.line(&if short { p.repo.short(&i) } else { i.to_string() }),
                Err(_) if quiet => return Ok(1),
                Err(e) => return Err(e),
            },
        }
    }
    Ok(0)
}

fn cat_file(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "p t s e")?;
    let r = &p.repo;
    let name = o.rest.last().ok_or_else(|| dil!("nesne verilmedi", "no object given").to_string())?;
    let id = r.resolve(name)?;
    if o.has("e") {
        return Ok(!r.has(&id) as i32);
    }
    let (k, d) = r.read(&id)?;
    if o.has("t") {
        out.line(k.name());
    } else if o.has("s") {
        out.line(&d.len().to_string());
    } else if o.has("p") && k == Kind::Tree {
        for e in r.tree(&id)? {
            out.line(&format!("{:06o} {} {}\t{}", e.mode, e.kind().name(), e.id, quote(&e.name)));
        }
    } else {
        let want = if o.has("p") { Some(k) } else { o.rest.first().filter(|_| o.rest.len() > 1).and_then(|k| Kind::parse(k)) };
        let want = want.ok_or_else(|| dil!("kullanım: git cat-file (-p | -t | -s | TÜR) NESNE", "usage: git cat-file (-p | -t | -s | TYPE) OBJECT").to_string())?;
        out.raw(&r.read_as(&if want == k { id } else { r.peel(&id, want)? }, want)?);
    }
    Ok(0)
}

fn ls_files(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "s|stage o|others m|modified d|deleted u|unmerged c|cached exclude-standard i|ignored z")?;
    let mut idx = p.index()?;
    let mut paths = p.paths(&o.everything())?;
    if paths.all() && !p.prefix.is_empty() {
        paths = Paths(alloc::vec![p.prefix.clone()]);
    }
    if o.has("others") {
        let l = if o.has("exclude-standard") {
            worktree::untracked(&p.repo, &idx, &paths, true, o.has("ignored"))?
        } else {
            let mut l = worktree::untracked(&p.repo, &idx, &paths, true, false)?;
            l.extend(worktree::untracked(&p.repo, &idx, &paths, true, true)?);
            l.sort();
            l
        };
        l.iter().for_each(|f| out.line(&p.show_path(f)));
        return Ok(0);
    }
    if o.has("modified") || o.has("deleted") {
        for d in worktree::unstaged(&p.repo, &mut idx, &paths)? {
            if o.has("modified") || d.new.is_none() {
                out.line(&p.show_path(d.path()));
            }
        }
        return Ok(0);
    }
    let mut last = String::new();
    for ((f, s), e) in &idx.entries {
        if !paths.has(f) || o.has("unmerged") && *s == 0 {
            continue;
        }
        if o.has("stage") || o.has("unmerged") {
            out.line(&format!("{:06o} {} {s}\t{}", e.mode, e.id, p.show_path(f)));
        } else if *f != last {
            out.line(&p.show_path(f));
            last = f.clone();
        }
    }
    Ok(0)
}

fn ls_tree(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "r t d name-only l|long full-tree")?;
    let r = &p.repo;
    let l = o.everything();
    let t = r.peel(&r.resolve(l.first().ok_or_else(|| dil!("ağaç verilmedi", "no tree given").to_string())?)?, Kind::Tree)?;
    let paths = p.paths(&l[1..])?;
    let mut rows = Vec::new();
    if o.has("r") {
        rows.extend(r.files(&t)?.into_iter().filter(|f| paths.has(&f.0)).map(|(n, (m, i))| (m, i, n)));
    } else if paths.all() {
        rows.extend(r.tree(&t)?.into_iter().map(|e| (e.mode, e.id, e.name)));
    } else {
        for (n, raw) in paths.0.iter().zip(&l[1..]) {
            match r.lookup(&t, n)? {
                Some((mode::TREE, i)) if raw.ends_with('/') => rows.extend(r.tree(&i)?.into_iter().map(|e| (e.mode, e.id, format!("{n}/{}", e.name)))),
                Some((m, i)) => rows.push((m, i, n.clone())),
                None => {}
            }
        }
    }
    for (m, i, n) in rows {
        let kind = match m {
            mode::TREE => Kind::Tree,
            mode::COMMIT => Kind::Commit,
            _ => Kind::Blob,
        };
        if o.has("name-only") {
            out.line(&quote(&n));
        } else if o.has("long") {
            let size = if kind == Kind::Blob { r.read(&i)?.1.len().to_string() } else { "-".into() };
            out.line(&format!("{m:06o} {} {i} {size:>7}\t{}", kind.name(), quote(&n)));
        } else {
            out.line(&format!("{m:06o} {} {i}\t{}", kind.name(), quote(&n)));
        }
    }
    Ok(0)
}

fn merge_base(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "a|all is-ancestor")?;
    let [x, y] = o.rest.as_slice() else { return Err(dil!("iki sürüm verin", "please give two revisions").into()) };
    let (x, y) = (p.repo.resolve_commit(x)?, p.repo.resolve_commit(y)?);
    if o.has("is-ancestor") {
        return Ok(!p.repo.is_ancestor(&x, &y)? as i32);
    }
    let l = p.repo.merge_bases(&x, &y)?;
    l.iter().take(if o.has("all") { usize::MAX } else { 1 }).for_each(|i| out.line(&i.to_string()));
    Ok(l.is_empty() as i32)
}

fn symbolic_ref(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "short q")?;
    match o.rest.as_slice() {
        [n] => match p.repo.symbolic(n) {
            Some(t) => {
                out.line(if o.has("short") { brief(&t) } else { &t });
                Ok(0)
            }
            None => Ok(1),
        },
        [n, t] if n == "HEAD" && t.starts_with("refs/heads/") && valid_ref(t) => p.repo.set_head(t, "").map(|_| 0),
        _ => Err(dil!("kullanım: git symbolic-ref HEAD [refs/heads/DAL]", "usage: git symbolic-ref HEAD [refs/heads/BRANCH]").into()),
    }
}

fn check_ignore(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "q|quiet v")?;
    let mut ig = Ignore::new(&p.repo);
    let mut any = false;
    for f in o.everything() {
        let t = p.path(&f)?;
        let dir = f.ends_with('/') || os::lstat(&join(p.repo.work()?, &t)).is_some_and(|m| m.kind == os::FileKind::Dir);
        if ig.covers(&t, dir) {
            any = true;
            if !o.has("quiet") {
                out.line(&f);
            }
        }
    }
    Ok(!any as i32)
}

fn describe(p: &Place, a: &[String], out: &mut Out) -> Res<i32> {
    let o = parse(a, "tags always dirty abbrev:")?;
    let r = &p.repo;
    let id = o.rest.first().map_or_else(|| r.head_or_fail(), |s| r.resolve_commit(s))?;
    let mut names: alloc::collections::BTreeMap<Id, String> = Default::default();
    for (n, i) in r.refs("refs/tags/") {
        if (o.has("tags") || r.read(&i)?.0 == Kind::Tag)
            && let Ok(c) = r.peel(&i, Kind::Commit)
        {
            names.insert(c, brief(&n).into());
        }
    }
    let mut text = None;
    for c in r.walk(&[id], &[])? {
        let c = c?.0;
        if let Some(n) = names.get(&c) {
            let d = r.ahead_behind(&id, &c)?.0;
            text = Some(if d == 0 { n.clone() } else { format!("{n}-{d}-g{}", r.short(&id)) });
            break;
        }
    }
    let mut text = match text {
        Some(t) => t,
        None if o.has("always") => r.short(&id),
        None => return Err(dil!("bu işlemeyi anlatacak bir etiket yok", "No names found, cannot describe anything.").into()),
    };
    if o.has("dirty") && !worktree::status(r, &mut p.index()?, &Paths::default(), false)?.clean() {
        text += "-dirty";
    }
    out.line(&text);
    Ok(0)
}
