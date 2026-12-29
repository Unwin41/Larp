//! Depo: nesneler, adlar (ref), günlükler ve geçmişte gezinme.

use super::config::{self, Config};
use super::object::{Commit, Entry, Id, Kind, Person, Res, Tag, parse_tree, parse_zone};
use super::os;
use super::pack::{self, Pack};
use crate::deflate;
use crate::dil;
use alloc::collections::{BTreeMap, BTreeSet, BinaryHeap};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

pub fn join(a: &str, b: &str) -> String {
    if a.is_empty() || b.starts_with('/') {
        return b.into();
    }
    format!("{}/{b}", a.trim_end_matches('/'))
}

/// `a/./b/../c` → `a/c` (yalnızca metin)
pub fn normalize(p: &str) -> String {
    let abs = p.starts_with('/');
    let mut v: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." if v.last().is_some_and(|l| *l != "..") => drop(v.pop()),
            ".." if abs => {}
            c => v.push(c),
        }
    }
    format!("{}{}", if abs { "/" } else { "" }, v.join("/"))
}

pub struct Repo {
    /// `.git` dizini
    pub git: String,
    /// Çalışma ağacı; çıplak depoda yok
    pub work: Option<String>,
    pub config: Config,
    packs: RefCell<Option<Vec<Rc<Pack>>>>,
    shallow: RefCell<Option<BTreeSet<Id>>>,
    commits: RefCell<BTreeMap<Id, Rc<Commit>>>,
}

pub struct LogEntry {
    pub old: Id,
    pub new: Id,
    pub who: String,
    pub message: String,
}

/// Ad kurallara uyuyor mu (`git check-ref-format`)
pub fn valid_ref(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with(['/', '.'])
        && !name.starts_with('/')
        && name != "@"
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && name.split('/').all(|c| !c.starts_with('.') && !c.ends_with(".lock"))
        && !name.chars().any(|c| c.is_control() || " ~^:?*[\\".contains(c))
}

pub fn valid_branch(name: &str) -> bool {
    valid_ref(name) && !name.starts_with('-') && name != "HEAD"
}

/// Uzaktan gelen ya da yazılacak tam ad
fn safe_ref(name: &str) -> bool {
    valid_ref(name) && (name.starts_with("refs/") || name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
}

impl Repo {
    pub fn at(git: String, work: Option<String>) -> Repo {
        let config = Config::load(&[format!("{}/.gitconfig", os::home()), format!("{git}/config")]);
        let work = work.filter(|_| !config.bool("core.bare", false));
        Repo { git, work, config, packs: RefCell::default(), shallow: RefCell::default(), commits: RefCell::default() }
    }

    fn is_git_dir(p: &str) -> bool {
        os::lstat(&format!("{p}/HEAD")).is_some() && os::stat(&format!("{p}/objects")).is_some() && os::stat(&format!("{p}/refs")).is_some()
    }

    /// Dizinin kendisi depo mu (`x`, `x/.git`)
    pub fn open(dir: &str) -> Option<Repo> {
        let g = format!("{dir}/.git");
        if Self::is_git_dir(&g) {
            return Some(Repo::at(g, Some(dir.into())));
        }
        if let Ok(d) = os::read(&g)
            && let Some(p) = String::from_utf8_lossy(&d).trim().strip_prefix("gitdir: ")
        {
            let p = join(dir, p);
            return Self::is_git_dir(&p).then(|| Repo::at(p, Some(dir.into())));
        }
        Self::is_git_dir(dir).then(|| Repo::at(dir.into(), None))
    }

    /// Bulunulan dizinden yukarı doğru arar.
    pub fn find() -> Res<Repo> {
        let mut dir = os::real_path(".")?;
        loop {
            if let Some(r) = Repo::open(&dir) {
                return Ok(r);
            }
            match dir.rfind('/') {
                Some(0) if dir.len() > 1 => dir.truncate(1),
                Some(n) if n > 0 => dir.truncate(n),
                _ => return Err(dil!("burası bir git deposu değil (üst dizinler de)", "not a git repository (or any of the parent directories)").into()),
            }
        }
    }

    pub fn path(&self, p: &str) -> String {
        format!("{}/{p}", self.git)
    }

    pub fn work(&self) -> Res<&str> {
        self.work.as_deref().ok_or_else(|| dil!("bu işlem bir çalışma ağacı ister", "this operation must be run in a work tree").into())
    }

    // ── Nesneler ──

    fn packs(&self) -> Vec<Rc<Pack>> {
        self.packs
            .borrow_mut()
            .get_or_insert_with(|| {
                let mut dirs = alloc::vec![self.path("objects")];
                if let Ok(d) = os::read(&self.path("objects/info/alternates")) {
                    dirs.extend(String::from_utf8_lossy(&d).lines().filter(|l| !l.is_empty()).map(|l| join(&self.path("objects"), l)));
                }
                let mut v = Vec::new();
                for d in dirs {
                    for n in os::list(&format!("{d}/pack")).unwrap_or_default() {
                        if let Some(b) = n.strip_suffix(".idx") {
                            match Pack::open(&format!("{d}/pack/{b}")) {
                                Ok(p) => v.push(Rc::new(p)),
                                Err(e) => os::err(&format!("{e}\n")),
                            }
                        }
                    }
                }
                v
            })
            .clone()
    }

    /// Yeni paket geldiğinde
    pub fn reload(&self) {
        *self.packs.borrow_mut() = None;
        *self.shallow.borrow_mut() = None;
    }

    fn loose(&self, id: &Id) -> String {
        let h = id.to_string();
        self.path(&format!("objects/{}/{}", &h[..2], &h[2..]))
    }

    pub fn has(&self, id: &Id) -> bool {
        self.packs().iter().any(|p| p.find(id).is_some()) || os::lstat(&self.loose(id)).is_some()
    }

    pub fn read(&self, id: &Id) -> Res<(Kind, Rc<Vec<u8>>)> {
        for p in self.packs() {
            if let Some(i) = p.find(id) {
                return p.read(i);
            }
        }
        let path = self.loose(id);
        if os::lstat(&path).is_none() {
            return Err(dil!(format!("nesne yok: {id}" => "missing object: {id}")));
        }
        let bad = || dil!(format!("bozuk nesne: {id}" => "corrupt object: {id}"));
        let (d, _) = pack::unzlib(&os::read(&path)?, pack::MAX_OBJECT)?;
        let nul = d.iter().position(|&b| b == 0).ok_or_else(bad)?;
        let head = core::str::from_utf8(&d[..nul]).map_err(|_| bad())?;
        let (k, n) = head.split_once(' ').ok_or_else(bad)?;
        let kind = Kind::parse(k).ok_or_else(bad)?;
        let body = d[nul + 1..].to_vec();
        if n.parse() != Ok(body.len()) {
            return Err(bad());
        }
        Ok((kind, Rc::new(body)))
    }

    pub fn read_as(&self, id: &Id, kind: Kind) -> Res<Rc<Vec<u8>>> {
        let (k, d) = self.read(id)?;
        if k != kind {
            return Err(dil!(format!("{id}: {} bekleniyordu, {} bulundu" => "{id}: expected a {}, found a {}", kind.name(), k.name())));
        }
        Ok(d)
    }

    pub fn write(&self, kind: Kind, data: &[u8]) -> Res<Id> {
        let id = Id::of(kind, data);
        if self.has(&id) {
            return Ok(id);
        }
        let mut d = format!("{} {}\0", kind.name(), data.len()).into_bytes();
        d.extend_from_slice(data);
        let path = self.loose(&id);
        let dir = &path[..path.len() - 39];
        if os::stat(dir).is_none() {
            os::mkdirs(dir)?;
        }
        let tmp = format!("{dir}/tmp_{}", &path[path.len() - 38..]);
        os::write(&tmp, &deflate::zlib_compress(&d, 4))?;
        let _ = os::chmod(&tmp, 0o444);
        os::rename(&tmp, &path)?;
        Ok(id)
    }

    /// Doğrulanmış paketi depoya koyar.
    pub fn add_pack(&self, data: &[u8], items: &mut [pack::Item]) -> Res<()> {
        let sum = Id::from(&data[data.len() - 20..]);
        let base = self.path(&format!("objects/pack/pack-{sum}"));
        os::mkdirs(&self.path("objects/pack"))?;
        let idx = pack::make_index(items, &sum.0);
        // Dizini görünen paket eksiksiz olmalı: önce veri
        for (ext, d) in [("pack", data), ("idx", &idx)] {
            let tmp = format!("{base}.tmp-{ext}");
            os::write(&tmp, d)?;
            let _ = os::chmod(&tmp, 0o444);
            os::rename(&tmp, &format!("{base}.{ext}"))?;
        }
        self.reload();
        Ok(())
    }

    /// Paketsiz nesneler
    pub fn loose_ids(&self) -> Vec<Id> {
        let mut v = Vec::new();
        for d in os::list(&self.path("objects")).unwrap_or_default().into_iter().filter(|d| d.len() == 2) {
            let names = os::list(&self.path(&format!("objects/{d}"))).unwrap_or_default();
            v.extend(names.iter().filter_map(|n| Id::parse(&format!("{d}{n}"))));
        }
        v
    }

    pub fn pack_paths(&self) -> Vec<String> {
        self.packs().iter().map(|p| p.path.clone()).collect()
    }

    pub fn is_shallow(&self, id: &Id) -> bool {
        self.shallow_ids().contains(id)
    }

    pub fn shallow_ids(&self) -> BTreeSet<Id> {
        self.shallow
            .borrow_mut()
            .get_or_insert_with(|| os::read(&self.path("shallow")).map(|d| String::from_utf8_lossy(&d).lines().filter_map(Id::parse).collect()).unwrap_or_default())
            .clone()
    }

    pub fn set_shallow(&self, ids: &BTreeSet<Id>) -> Res<()> {
        let f = self.path("shallow");
        *self.shallow.borrow_mut() = None;
        self.commits.borrow_mut().clear();
        if ids.is_empty() {
            let _ = os::remove(&f);
            return Ok(());
        }
        os::write(&f, ids.iter().map(|i| format!("{i}\n")).collect::<String>().as_bytes())
    }

    /// Sığ depoda kesik yerlerin ebeveynleri yoktur.
    pub fn commit(&self, id: &Id) -> Res<Rc<Commit>> {
        if let Some(c) = self.commits.borrow().get(id) {
            return Ok(c.clone());
        }
        let mut c = Commit::parse(&self.read_as(id, Kind::Commit)?)?;
        if self.is_shallow(id) {
            c.parents.clear();
        }
        let c = Rc::new(c);
        let mut m = self.commits.borrow_mut();
        if m.len() > 20_000 {
            m.clear();
        }
        m.insert(*id, c.clone());
        Ok(c)
    }

    pub fn tree(&self, id: &Id) -> Res<Vec<Entry>> {
        parse_tree(&self.read_as(id, Kind::Tree)?)
    }

    /// Etiketleri izleyerek istenen türe iner.
    pub fn peel(&self, id: &Id, want: Kind) -> Res<Id> {
        let mut id = *id;
        for _ in 0..32 {
            let (k, d) = self.read(&id)?;
            match k {
                k if k == want => return Ok(id),
                Kind::Tag => id = Tag::parse(&d)?.object,
                Kind::Commit if want == Kind::Tree => return Ok(Commit::parse(&d)?.tree),
                _ => break,
            }
        }
        Err(dil!(format!("{id} bir {} değil" => "{id} is not a {}", want.name())))
    }

    /// Ağacın bütün dosyaları: yol → (kip, kimlik)
    pub fn files(&self, tree: &Id) -> Res<BTreeMap<String, (u32, Id)>> {
        let mut out = BTreeMap::new();
        let mut todo = alloc::vec![(String::new(), *tree)];
        while let Some((prefix, id)) = todo.pop() {
            for e in self.tree(&id)? {
                let p = format!("{prefix}{}", e.name);
                if e.is_tree() {
                    todo.push((p + "/", e.id));
                } else {
                    out.insert(p, (e.mode, e.id));
                }
            }
        }
        Ok(out)
    }

    /// Ağaçtaki yolun girdisi
    pub fn lookup(&self, tree: &Id, path: &str) -> Res<Option<(u32, Id)>> {
        let mut at = (super::object::mode::TREE, *tree);
        for c in path.split('/').filter(|c| !c.is_empty()) {
            if at.0 != super::object::mode::TREE {
                return Ok(None);
            }
            match self.tree(&at.1)?.into_iter().find(|e| e.name == c) {
                Some(e) => at = (e.mode, e.id),
                None => return Ok(None),
            }
        }
        Ok(Some(at))
    }

    /// Ağacın verilen yollardaki içeriği (karşılaştırmak için)
    fn pick(&self, tree: &Id, paths: &super::ignore::Paths) -> Res<Vec<(String, u32, Id)>> {
        if paths.0.iter().any(|p| p.contains(['*', '?', '['])) {
            return Ok(self.files(tree)?.into_iter().filter(|(p, _)| paths.has(p)).map(|(p, e)| (p, e.0, e.1)).collect());
        }
        let mut out = Vec::new();
        for p in &paths.0 {
            if let Some((m, i)) = self.lookup(tree, p)? {
                out.push((p.clone(), m, i));
            }
        }
        Ok(out)
    }

    // ── Adlar ──

    fn packed(&self) -> Vec<(String, Id)> {
        let d = os::read(&self.path("packed-refs")).unwrap_or_default();
        let text = String::from_utf8_lossy(&d);
        text.lines().filter(|l| !l.starts_with(['#', '^'])).filter_map(|l| l.split_once(' ').and_then(|(i, n)| Some((n.to_string(), Id::parse(i)?)))).collect()
    }

    /// Dosyadaki ham değer: `ref: …` ya da kimlik
    fn raw_ref(&self, name: &str) -> Option<String> {
        if !valid_ref(name) {
            return None;
        }
        let p = self.path(name);
        os::stat(&p).filter(|m| m.kind == os::FileKind::File)?;
        os::read(&p).ok().map(|d| String::from_utf8_lossy(&d).trim().to_string())
    }

    /// Sembolik adın gösterdiği ad
    pub fn symbolic(&self, name: &str) -> Option<String> {
        self.raw_ref(name)?.strip_prefix("ref:").map(|t| t.trim().to_string())
    }

    pub fn read_ref(&self, name: &str) -> Option<Id> {
        let mut name = name.to_string();
        for _ in 0..8 {
            match self.raw_ref(&name) {
                Some(v) => match v.strip_prefix("ref:") {
                    Some(t) => name = t.trim().into(),
                    None => return Id::parse(v.get(..40)?),
                },
                None => return self.packed().into_iter().find(|p| p.0 == name).map(|p| p.1),
            }
        }
        None
    }

    /// `prefix` ile başlayan bütün adlar, sıralı
    pub fn refs(&self, prefix: &str) -> BTreeMap<String, Id> {
        let mut out: BTreeMap<String, Id> = self.packed().into_iter().collect();
        let mut todo = alloc::vec![String::from("refs")];
        while let Some(d) = todo.pop() {
            for n in os::list(&self.path(&d)).unwrap_or_default() {
                let p = format!("{d}/{n}");
                match os::stat(&self.path(&p)).map(|m| m.kind) {
                    Some(os::FileKind::Dir) => todo.push(p),
                    Some(os::FileKind::File) => {
                        if let Some(i) = self.read_ref(&p) {
                            out.insert(p, i);
                        }
                    }
                    _ => {}
                }
            }
        }
        out.retain(|k, _| k.starts_with(prefix));
        out
    }

    /// HEAD'in dalı (`refs/heads/…`); ayrık HEAD'de yok
    pub fn head_ref(&self) -> Option<String> {
        self.symbolic("HEAD")
    }

    pub fn branch(&self) -> Option<String> {
        self.head_ref().map(|r| r.strip_prefix("refs/heads/").unwrap_or(&r).to_string())
    }

    pub fn head(&self) -> Option<Id> {
        self.read_ref("HEAD")
    }

    pub fn head_or_fail(&self) -> Res<Id> {
        self.head().ok_or_else(|| dil!("henüz hiç işleme yok", "there are no commits yet").into())
    }

    /// Adı değiştirir. `HEAD` verilirse gösterdiği dal değişir.
    pub fn update_ref(&self, name: &str, new: &Id, old: Option<Id>, message: &str) -> Res<()> {
        let target = self.symbolic(name).unwrap_or_else(|| name.into());
        self.write_ref(&target, new, old, message)?;
        // HEAD'in gösterdiği dal değişince HEAD'in günlüğüne de yazılır
        if target != "HEAD" && (name == "HEAD" || self.head_ref().as_deref() == Some(&target)) {
            self.note("HEAD", old, new, message);
        }
        Ok(())
    }

    fn write_ref(&self, name: &str, new: &Id, old: Option<Id>, message: &str) -> Res<()> {
        if !safe_ref(name) {
            return Err(dil!(format!("geçersiz ad: {name}" => "invalid ref name: {name}")));
        }
        let path = self.path(name);
        if let Some(n) = path.rfind('/') {
            os::mkdirs(&path[..n]).map_err(|e| dil!(format!("{name} oluşturulamadı: {e}" => "cannot create {name}: {e}")))?;
        }
        // Silinen `a/b` dalından kalan boş `a/b/` dizini
        if os::stat(&path).is_some_and(|m| m.kind == os::FileKind::Dir) {
            self.prune_dirs(&path);
        }
        let lock = format!("{path}.lock");
        if !os::create_new(&lock, format!("{new}\n").as_bytes())? {
            return Err(dil!(format!("{lock} var: başka bir git çalışıyor olabilir" => "{lock} exists: another git process may be running")));
        }
        let now = self.read_ref(name);
        if old.is_some_and(|o| o != now.unwrap_or(Id::ZERO)) {
            let _ = os::remove(&lock);
            return Err(dil!(format!("{name} bu arada değişmiş" => "{name} has changed in the meantime")));
        }
        self.note(name, now, new, message);
        os::rename(&lock, &path).inspect_err(|_| drop(os::remove(&lock)))
    }

    /// Boş alt dizinleri siler.
    fn prune_dirs(&self, p: &str) {
        for n in os::list(p).unwrap_or_default() {
            self.prune_dirs(&join(p, &n));
        }
        if os::lstat(p).is_some_and(|m| m.kind == os::FileKind::Dir) {
            let _ = os::remove(p);
        }
    }

    pub fn delete_ref(&self, name: &str) -> Res<()> {
        if !safe_ref(name) {
            return Err(dil!(format!("geçersiz ad: {name}" => "invalid ref name: {name}")));
        }
        if self.packed().iter().any(|p| p.0 == name) {
            let d = os::read(&self.path("packed-refs"))?;
            let mut out = String::new();
            let mut skip = false;
            for l in String::from_utf8_lossy(&d).lines() {
                // `^` satırı bir öncekinin açılımıdır
                skip = if l.starts_with('^') { skip } else { l.split_once(' ').is_some_and(|x| x.1 == name) };
                if !skip {
                    out += &format!("{l}\n");
                }
            }
            os::write(&self.path("packed-refs.lock"), out.as_bytes())?;
            os::rename(&self.path("packed-refs.lock"), &self.path("packed-refs"))?;
        }
        let _ = os::remove(&self.path(name));
        let _ = os::remove(&self.path(&format!("logs/{name}")));
        // Boşalan ara dizinler
        for base in ["", "logs/"] {
            let mut d = name;
            while let Some((up, _)) = d.rsplit_once('/').filter(|u| u.0.matches('/').count() >= 2) {
                if os::remove(&self.path(&format!("{base}{up}"))).is_err() {
                    break;
                }
                d = up;
            }
        }
        Ok(())
    }

    pub fn set_head(&self, target: &str, message: &str) -> Res<()> {
        let old = self.head();
        let v = match Id::parse(target) {
            Some(i) => format!("{i}\n"),
            None => format!("ref: {target}\n"),
        };
        os::write(&self.path("HEAD.lock"), v.as_bytes())?;
        os::rename(&self.path("HEAD.lock"), &self.path("HEAD"))?;
        if let Some(new) = self.head() {
            self.note("HEAD", old, &new, message);
        }
        Ok(())
    }

    /// Uzak depolardaki sembolik adlar için
    pub fn write_symbolic(&self, name: &str, target: &str) -> Res<()> {
        let p = self.path(name);
        os::mkdirs(&p[..p.rfind('/').unwrap_or(0)])?;
        os::write(&p, format!("ref: {target}\n").as_bytes())
    }

    fn note(&self, name: &str, old: Option<Id>, new: &Id, message: &str) {
        let logged = name == "HEAD" || ["refs/heads/", "refs/remotes/"].iter().any(|p| name.starts_with(p)) || name == "refs/stash";
        if !logged || message.is_empty() || !self.config.bool("core.logallrefupdates", self.work.is_some()) {
            return;
        }
        let who = self.ident("COMMITTER").unwrap_or_else(|_| Person { name: "?".into(), time: os::now(), ..Default::default() });
        let p = self.path(&format!("logs/{name}"));
        let _ = os::mkdirs(&p[..p.rfind('/').unwrap_or(0)]);
        let _ = os::append(&p, format!("{} {new} {who}\t{}\n", old.unwrap_or(Id::ZERO), message.replace('\n', " ")).as_bytes());
    }

    /// Adın günlüğü, eskiden yeniye
    pub fn log_of(&self, name: &str) -> Vec<LogEntry> {
        let d = os::read(&self.path(&format!("logs/{name}"))).unwrap_or_default();
        String::from_utf8_lossy(&d)
            .lines()
            .filter_map(|l| {
                let (head, m) = l.split_once('\t').unwrap_or((l, ""));
                Some(LogEntry { old: Id::parse(head.get(..40)?)?, new: Id::parse(head.get(41..81)?)?, who: head.get(82..)?.into(), message: m.into() })
            })
            .collect()
    }

    /// `name@{n}` siler (`stash drop`)
    pub fn drop_log(&self, name: &str, n: usize) -> Res<()> {
        let mut l = self.log_of(name);
        if n >= l.len() {
            return Err(format!("{name}@{{{n}}}?"));
        }
        let at = l.len() - 1 - n;
        l.remove(at);
        let Some(last) = l.last() else { return self.delete_ref(name) };
        let mut prev = Id::ZERO;
        let mut out = String::new();
        for e in &l {
            out += &format!("{prev} {} {}\t{}\n", e.new, e.who, e.message);
            prev = e.new;
        }
        os::write(&self.path(&format!("logs/{name}")), out.as_bytes())?;
        os::write(&self.path(name), format!("{}\n", last.new).as_bytes())
    }

    /// `role`: AUTHOR ya da COMMITTER
    pub fn ident(&self, role: &str) -> Res<Person> {
        let pick = |env: &str, key: &str| os::var(&format!("GIT_{role}_{env}")).or_else(|| self.config.get(key).map(String::from)).filter(|v| !v.trim().is_empty());
        let (Some(name), Some(email)) = (pick("NAME", "user.name"), pick("EMAIL", "user.email").or_else(|| os::var("EMAIL"))) else {
            return Err(dil!(
                "kim olduğunuzu bilmiyorum. Önce adınızı ve e-postanızı yazın:\n  git config --global user.name \"Adınız\"\n  git config --global user.email siz@ornek.com",
                "please tell me who you are. First set your name and email:\n  git config --global user.name \"Your Name\"\n  git config --global user.email you@example.com"
            )
            .into());
        };
        let clean = |s: String| -> String { s.chars().filter(|c| !c.is_control() && !"<>".contains(*c)).collect::<String>().trim().into() };
        let now = os::now();
        let mut p = Person { name: clean(name), email: clean(email), time: now, zone: os::zone(now) };
        if let Some(d) = os::var(&format!("GIT_{role}_DATE")) {
            let mut w = d.trim_start_matches('@').split_whitespace();
            if let Some(t) = w.next().and_then(|t| t.parse().ok()) {
                (p.time, p.zone) = (t, w.next().and_then(parse_zone).unwrap_or(0));
            }
        }
        Ok(p)
    }

    pub fn set_config(&self, key: &str, v: Option<&str>) -> Res<()> {
        config::set(&self.path("config"), key, v, false)
    }

    // ── Sürüm adları ──

    /// Kısaltılmış kimliğe uyanlar
    fn by_prefix(&self, hex: &str) -> Vec<Id> {
        let mut lo = hex.to_ascii_lowercase();
        let want = lo.clone();
        while lo.len() < 40 {
            lo.push('0');
        }
        let Some(lo) = Id::parse(&lo) else { return Vec::new() };
        let mut out = BTreeSet::new();
        for p in self.packs() {
            let mut i = p.lower(&lo);
            while i < p.count && p.id(i).to_string().starts_with(&want) {
                out.insert(p.id(i));
                i += 1;
            }
        }
        for n in os::list(&self.path(&format!("objects/{}", &want[..2]))).unwrap_or_default() {
            if n.starts_with(&want[2..])
                && let Some(i) = Id::parse(&format!("{}{n}", &want[..2]))
            {
                out.insert(i);
            }
        }
        out.into_iter().collect()
    }

    /// Belirsiz olmayan en kısa ad (en az 7)
    pub fn short(&self, id: &Id) -> String {
        let h = id.to_string();
        let mut n = 7;
        while n < 40 && self.by_prefix(&h[..n]).len() > 1 {
            n += 1;
        }
        h[..n].into()
    }

    /// Adın tam hali: `main` → `refs/heads/main`
    pub fn full_name(&self, name: &str) -> Option<String> {
        let tries = [
            name.to_string(),
            format!("refs/{name}"),
            format!("refs/tags/{name}"),
            format!("refs/heads/{name}"),
            format!("refs/remotes/{name}"),
            format!("refs/remotes/{name}/HEAD"),
        ];
        tries.into_iter().find(|n| safe_ref(n) && self.read_ref(n).is_some())
    }

    fn base_rev(&self, s: &str) -> Res<Option<Id>> {
        let name = if s.is_empty() || s == "@" { "HEAD" } else { s };
        if let Some((n, inner)) = name.strip_suffix('}').and_then(|x| x.split_once("@{")) {
            if matches!(inner, "u" | "upstream" | "push") {
                let b = if n.is_empty() { self.branch() } else { Some(n.into()) };
                return Ok(b.and_then(|b| self.upstream(&b)).and_then(|u| self.read_ref(&u.2)));
            }
            if let Some(k) = inner.strip_prefix('-').and_then(|k| k.parse().ok()) {
                return self.base_rev(&self.previous(k)?);
            }
            let full = if n.is_empty() { self.head_ref().unwrap_or("HEAD".into()) } else { self.full_name(n).unwrap_or(n.into()) };
            let log = self.log_of(&full);
            let k: usize = inner.parse().map_err(|_| dil!(format!("anlaşılmadı: {s}" => "not understood: {s}")))?;
            return Ok(match k {
                0 => self.read_ref(&full),
                k if k < log.len() => Some(log[log.len() - 1 - k].new),
                k if k == log.len() && k > 0 => Some(log[0].old).filter(|o| !o.is_zero()),
                _ => None,
            });
        }
        if let Some(i) = Id::parse(name) {
            return Ok(Some(i));
        }
        if let Some(f) = self.full_name(name) {
            return Ok(self.read_ref(&f));
        }
        // `git describe` çıktısı: v1.0-3-gabc1234
        let hex = name.rsplit_once("-g").map_or(name, |x| x.1);
        if (4..40).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let v = self.by_prefix(hex);
            // Belirsizlikte işlemeler öncelikli
            let c: Vec<Id> = if v.len() > 1 { v.iter().filter(|i| self.read(i).is_ok_and(|o| o.0 == Kind::Commit)).copied().collect() } else { v.clone() };
            match (c.len(), v.len()) {
                (1, _) => return Ok(Some(c[0])),
                (_, 0) => {}
                _ => return Err(dil!(format!("{hex} kısaltması birden çok nesneye uyuyor" => "short id {hex} is ambiguous"))),
            }
        }
        Ok(None)
    }

    /// `git checkout -`: n önceki dal
    pub fn previous(&self, n: usize) -> Res<String> {
        let log = self.log_of("HEAD");
        let moves = log.iter().rev().filter_map(|e| e.message.strip_prefix("checkout: moving from ")?.split_once(" to ").map(|x| x.0.to_string()));
        moves.into_iter().nth(n.max(1) - 1).ok_or_else(|| dil!("önceki dal bilinmiyor", "there is no previous branch").into())
    }

    /// Sürüm ifadesini çözer: `HEAD~2^2`, `v1.0^{tree}`, `main:dosya`, `:dosya` (dizin)
    pub fn resolve(&self, s: &str) -> Res<Id> {
        let unknown = || dil!(format!("bilinmeyen sürüm ya da yol: {s}" => "unknown revision or path: {s}"));
        if let Some((rev, path)) = s.split_once(':').filter(|_| !s.contains("^{/")) {
            if rev.is_empty() {
                let idx = super::index::Index::load(self)?;
                let (stage, p) = match path.as_bytes() {
                    [n @ b'0'..=b'3', b':', ..] => ((n - b'0') as u16, &path[2..]),
                    _ => (0, path),
                };
                return idx.get(p, stage).map(|e| e.id).ok_or_else(unknown);
            }
            let t = self.peel(&self.resolve(rev)?, Kind::Tree)?;
            return self.lookup(&t, path.trim_end_matches('/'))?.map(|e| e.1).ok_or_else(unknown);
        }
        // `@{…}` içindekiler dışında ilk `^` ya da `~`
        let cut = s.find(['^', '~']).unwrap_or(s.len());
        let mut id = self.base_rev(&s[..cut])?.ok_or_else(unknown)?;
        let mut rest = &s[cut..];
        while !rest.is_empty() {
            let op = rest.as_bytes()[0];
            rest = &rest[1..];
            if op == b'^' && rest.starts_with('{') {
                let n = rest.find('}').ok_or_else(unknown)?;
                id = match &rest[1..n] {
                    "" => (0..32).try_fold(id, |i, _| self.read(&i).and_then(|(k, d)| if k == Kind::Tag { Tag::parse(&d).map(|t| t.object) } else { Ok(i) }))?,
                    k => self.peel(&id, Kind::parse(k).ok_or_else(unknown)?)?,
                };
                rest = &rest[n + 1..];
                continue;
            }
            let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            let n: usize = if digits == 0 { 1 } else { rest[..digits].parse().map_err(|_| unknown())? };
            rest = &rest[digits..];
            id = self.peel(&id, Kind::Commit)?;
            if op == b'~' {
                for _ in 0..n {
                    id = *self.commit(&id)?.parents.first().ok_or_else(unknown)?;
                }
            } else if n > 0 {
                id = *self.commit(&id)?.parents.get(n - 1).ok_or_else(unknown)?;
            }
        }
        Ok(id)
    }

    pub fn resolve_commit(&self, s: &str) -> Res<Id> {
        self.peel(&self.resolve(s)?, Kind::Commit)
    }

    /// Dalın izlediği: (uzak depo, oradaki ad, izleme adı)
    pub fn upstream(&self, branch: &str) -> Option<(String, String, String)> {
        let remote = self.config.get(&format!("branch.{branch}.remote"))?.to_string();
        let merge = self.config.get(&format!("branch.{branch}.merge"))?.to_string();
        let track = if remote == "." { merge.clone() } else { self.tracking(&remote, &merge)? };
        Some((remote, merge, track))
    }

    /// Uzaktaki adın yereldeki karşılığı (`refs/remotes/origin/main`)
    pub fn tracking(&self, remote: &str, name: &str) -> Option<String> {
        self.config.all(&format!("remote.{remote}.fetch")).find_map(|s| super::remote::Spec::parse(s)?.map(name))
    }

    // ── Geçmiş ──

    /// Ulaşılabilir işlemeler, yeniden eskiye; `hide`den ulaşılanlar hariç.
    pub fn walk(&self, show: &[Id], hide: &[Id]) -> Res<Walk<'_>> {
        self.walk_with(show, hide, Trail::default())
    }

    pub fn walk_with(&self, show: &[Id], hide: &[Id], trail: Trail) -> Res<Walk<'_>> {
        let mut w = Walk { repo: self, heap: BinaryHeap::new(), flags: BTreeMap::new(), order: 0, done: Vec::new(), trail };
        for i in hide {
            w.push(*i, HIDDEN)?;
        }
        for i in show {
            w.push(*i, SHOWN)?;
        }
        if !hide.is_empty() {
            w.limit()?;
        }
        Ok(w)
    }

    /// Ortak ataların en yenileri
    pub fn merge_bases(&self, a: &Id, b: &Id) -> Res<Vec<Id>> {
        const A: u8 = 1;
        const B: u8 = 2;
        const STALE: u8 = 4;
        const RESULT: u8 = 8;
        if a == b {
            return Ok(alloc::vec![*a]);
        }
        let mut flags: BTreeMap<Id, u8> = BTreeMap::new();
        // Aynı saatte olanlardan önce bulunan önce gelir
        let mut heap = BinaryHeap::new();
        let mut n = 0u32;
        let mut push = |heap: &mut BinaryHeap<_>, i: Id| -> Res<()> {
            n += 1;
            heap.push((self.commit(&i)?.time(), core::cmp::Reverse(n), i));
            Ok(())
        };
        for (i, f) in [(a, A), (b, B)] {
            *flags.entry(*i).or_default() |= f;
            push(&mut heap, *i)?;
        }
        let mut found = Vec::new();
        while heap.iter().any(|(_, _, i)| flags[i] & STALE == 0) {
            let Some((_, _, id)) = heap.pop() else { break };
            let mut f = flags[&id] & (A | B | STALE);
            if f == A | B {
                if flags[&id] & RESULT == 0 {
                    *flags.get_mut(&id).unwrap() |= RESULT;
                    found.push(id);
                }
                f |= STALE;
            }
            for p in &self.commit(&id)?.parents {
                let e = flags.entry(*p).or_default();
                if *e & f != f {
                    *e |= f;
                    push(&mut heap, *p)?;
                }
            }
        }
        found.retain(|i| flags[i] & STALE == 0 || flags[i] & RESULT != 0);
        // Saati kaymış işlemelerde biri ötekinin atası çıkabilir
        if found.len() > 1 {
            let all = found.clone();
            let mut keep = Vec::new();
            for i in &all {
                let mut covered = false;
                for j in all.iter().filter(|j| *j != i) {
                    covered |= self.is_ancestor(i, j)?;
                }
                if !covered {
                    keep.push(*i);
                }
            }
            found = keep;
        }
        let mut found = found.into_iter().map(|i| Ok((self.commit(&i)?.time(), i))).collect::<Res<Vec<_>>>()?;
        found.sort_by_key(|f| core::cmp::Reverse(f.0));
        let found: Vec<Id> = found.into_iter().map(|f| f.1).collect();
        Ok(found)
    }

    /// `a`, `b`nin atası mı (ya da kendisi)
    pub fn is_ancestor(&self, a: &Id, b: &Id) -> Res<bool> {
        let t = self.commit(a)?.time();
        let mut seen = BTreeSet::from([*b]);
        let mut todo = alloc::vec![*b];
        // Bir güne kadar kaymış saatlere katlan
        while let Some(i) = todo.pop() {
            if i == *a {
                return Ok(true);
            }
            let c = self.commit(&i)?;
            if c.time() + 86400 < t {
                continue;
            }
            todo.extend(c.parents.iter().filter(|p| seen.insert(**p)));
        }
        Ok(false)
    }

    /// (yalnızca a'da, yalnızca b'de) işleme sayıları
    pub fn ahead_behind(&self, a: &Id, b: &Id) -> Res<(usize, usize)> {
        let n = |x: &Id, y: &Id| -> Res<usize> { self.walk(&[*x], &[*y])?.try_fold(0, |n, c| c.map(|_| n + 1)) };
        Ok((n(a, b)?, n(b, a)?))
    }

    /// `want`tan ulaşılıp `have`den ulaşılamayan nesneler
    pub fn missing(&self, want: &[Id], have: &[Id]) -> Res<Vec<pack::Wanted>> {
        self.missing_cut(want, have, &BTreeSet::new())
    }

    /// `cut`: ebeveynleri gönderilmeyecek işlemeler (sığ kopya)
    pub fn missing_cut(&self, want: &[Id], have: &[Id], cut: &BTreeSet<Id>) -> Res<Vec<pack::Wanted>> {
        let mut out = Vec::new();
        let mut seen: BTreeSet<Id> = BTreeSet::new();
        let mut tips = Vec::new();
        for w in want {
            let mut id = *w;
            loop {
                let (k, d) = self.read(&id)?;
                match k {
                    Kind::Tag => {
                        if seen.insert(id) {
                            out.push(pack::Wanted { id, kind: k, hint: String::new() });
                        }
                        id = Tag::parse(&d)?.object;
                        continue;
                    }
                    Kind::Commit => tips.push(id),
                    Kind::Tree => self.collect(&id, "", &mut seen, &mut |w| out.push(w))?,
                    Kind::Blob => {
                        if seen.insert(id) {
                            out.push(pack::Wanted { id, kind: k, hint: String::new() });
                        }
                    }
                }
                break;
            }
        }
        let have: Vec<Id> = have.iter().filter(|h| self.has(h)).filter_map(|h| self.peel(h, Kind::Commit).ok()).collect();
        let mut commits = Vec::new();
        if cut.is_empty() {
            for c in self.walk(&tips, &have)? {
                commits.push(c?.0);
            }
        } else {
            let mut todo = tips;
            let mut done = BTreeSet::new();
            while let Some(i) = todo.pop() {
                if done.insert(i) {
                    commits.push(i);
                    if !cut.contains(&i) {
                        todo.extend(self.commit(&i)?.parents.iter());
                    }
                }
            }
        }
        // Karşıda olduğunu bildiğimiz ağaçlar
        let mine: BTreeSet<Id> = commits.iter().copied().collect();
        let mut edges: BTreeSet<Id> = have.iter().copied().collect();
        for c in &commits {
            if !cut.contains(c) {
                edges.extend(self.commit(c)?.parents.iter().filter(|p| !mine.contains(p)));
            }
        }
        for e in edges.iter().take(64) {
            self.collect(&self.commit(e)?.tree, "", &mut seen, &mut |_| {})?;
        }
        for c in commits {
            out.push(pack::Wanted { id: c, kind: Kind::Commit, hint: String::new() });
            self.collect(&self.commit(&c)?.tree, "", &mut seen, &mut |w| out.push(w))?;
        }
        Ok(out)
    }

    fn collect(&self, tree: &Id, path: &str, seen: &mut BTreeSet<Id>, add: &mut dyn FnMut(pack::Wanted)) -> Res<()> {
        if !seen.insert(*tree) {
            return Ok(());
        }
        add(pack::Wanted { id: *tree, kind: Kind::Tree, hint: path.into() });
        for e in self.tree(tree)? {
            let p = format!("{path}/{}", e.name);
            match e.kind() {
                Kind::Tree => self.collect(&e.id, &p, seen, add)?,
                Kind::Blob if seen.insert(e.id) => add(pack::Wanted { id: e.id, kind: Kind::Blob, hint: p }),
                // Alt modüller başka bir deponundur
                _ => {}
            }
        }
        Ok(())
    }
}

const SHOWN: u8 = 1;
const HIDDEN: u8 = 2;

/// Geçmişte hangi yoldan gidileceği
#[derive(Default, Clone)]
pub struct Trail {
    /// Yalnızca bu yolları değiştiren işlemeler
    pub paths: super::ignore::Paths,
    /// Birleştirmelerde yalnızca ilk ebeveyn
    pub first_parent: bool,
}

/// Tarihe göre yeniden eskiye geçmiş
pub struct Walk<'a> {
    repo: &'a Repo,
    /// (tarih, eklenme sırası, kimlik): eşit tarihte önce eklenen önce
    heap: BinaryHeap<(i64, core::cmp::Reverse<u64>, Id)>,
    flags: BTreeMap<Id, u8>,
    order: u64,
    /// Sınırlı gezinmede önceden bulunanlar (sondan okunur)
    done: Vec<(Id, Rc<Commit>)>,
    trail: Trail,
}

impl Walk<'_> {
    /// (gösterilsin mi, izlenecek ebeveynler). Yollar bir ebeveyndekiyle
    /// aynıysa geçmiş yalnızca oradan sürer.
    fn next_steps(&self, c: &Commit) -> Res<(bool, Vec<Id>)> {
        let parents = if self.trail.first_parent { &c.parents[..c.parents.len().min(1)] } else { &c.parents[..] };
        if self.trail.paths.all() {
            return Ok((true, parents.to_vec()));
        }
        let at = |tree: &Id| self.repo.pick(tree, &self.trail.paths);
        let mine = at(&c.tree)?;
        if parents.is_empty() {
            return Ok((!mine.is_empty(), Vec::new()));
        }
        for p in parents {
            if at(&self.repo.commit(p)?.tree)? == mine {
                return Ok((false, alloc::vec![*p]));
            }
        }
        Ok((true, parents.to_vec()))
    }

    fn push(&mut self, id: Id, f: u8) -> Res<()> {
        let e = self.flags.entry(id).or_default();
        let old = *e;
        if old & f == f {
            return Ok(());
        }
        *e |= f;
        self.order += 1;
        self.heap.push((self.repo.commit(&id)?.time(), core::cmp::Reverse(self.order), id));
        Ok(())
    }

    /// Gizli geçmiş bitene dek yürüyüp sonuçları toplar.
    fn limit(&mut self) -> Res<()> {
        let mut out: Vec<(Id, Rc<Commit>)> = Vec::new();
        // Saat kaymalarına karşı: gizliler kalsa da birkaç adım daha
        let mut slop = 0;
        while let Some((_, _, id)) = self.heap.pop() {
            let f = self.flags[&id];
            let c = self.repo.commit(&id)?;
            let (shown, parents) = if f & HIDDEN == 0 { self.next_steps(&c)? } else { (false, c.parents.clone()) };
            for p in parents {
                self.push(p, f)?;
            }
            if shown && f & HIDDEN == 0 && !out.iter().rev().take(64).any(|o| o.0 == id) {
                out.push((id, c));
            }
            if self.heap.iter().all(|h| self.flags[&h.2] & HIDDEN != 0) {
                slop += 1;
                if slop > 5 {
                    break;
                }
            } else {
                slop = 0;
            }
        }
        self.heap.clear();
        let mut seen = BTreeSet::new();
        out.retain(|o| self.flags[&o.0] & HIDDEN == 0 && seen.insert(o.0));
        out.reverse();
        self.done = out;
        Ok(())
    }
}

impl Iterator for Walk<'_> {
    type Item = Res<(Id, Rc<Commit>)>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(d) = self.done.pop() {
            return Some(Ok(d));
        }
        loop {
            let (_, _, id) = self.heap.pop()?;
            let mut step = || -> Res<_> {
                let c = self.repo.commit(&id)?;
                let (shown, parents) = self.next_steps(&c)?;
                for p in parents {
                    self.push(p, SHOWN)?;
                }
                Ok((shown, (id, c)))
            };
            match step() {
                Ok((false, _)) => {}
                Ok((_, c)) => return Some(Ok(c)),
                Err(e) => return Some(Err(e)),
            }
        }
    }
}
