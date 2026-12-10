//! Kullanıcılar, gruplar, kimlikler ve parolalar.
//!
//! /etc/passwd  ad:x:uid:gid:açıklama:ev:kabuk
//! /etc/group   ad:x:gid:üye1,üye2
//! /etc/shadow  ad:$larp$tur$tuz$özet   (yalnızca kök okur)
//!
//! Parola özeti: h = SHA256(tuz ‖ parola), ardından `tur` kez
//! h = SHA256(h ‖ tuz ‖ parola). Tuz 16 rastgele bayt.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub use larp_abi::Creds;

use crate::crypto::{self, Sha256};
use crate::{Result, fs, sys};

pub const PASSWD: &str = "/etc/passwd";
pub const GROUP: &str = "/etc/group";
pub const SHADOW: &str = "/etc/shadow";

/// Varsayılan özetleme turu
pub const ROUNDS: u32 = 5000;

// ───────────────────────────── Kimlikler ─────────────────────────────

pub fn creds() -> Creds {
    let mut c = Creds::default();
    let _ = sys::call(sys::nr::GETCREDS, &[&mut c as *mut Creds as usize]);
    c
}

pub fn uid() -> u32 {
    creds().uid
}

pub fn euid() -> u32 {
    creds().euid
}

pub fn gid() -> u32 {
    creds().gid
}

pub fn egid() -> u32 {
    creds().egid
}

pub fn is_root() -> bool {
    euid() == 0
}

pub fn set_uid(uid: u32) -> Result<()> {
    sys::call(sys::nr::SETUID, &[uid as usize]).map(|_| ())
}

pub fn set_gid(gid: u32) -> Result<()> {
    sys::call(sys::nr::SETGID, &[gid as usize]).map(|_| ())
}

pub fn set_groups(groups: &[u32]) -> Result<()> {
    sys::call(sys::nr::SETGROUPS, &[groups.as_ptr() as usize, groups.len()]).map(|_| ())
}

pub fn chmod(path: &str, mode: u32) -> Result<()> {
    sys::call(sys::nr::CHMOD, &[path.as_ptr() as usize, path.len(), mode as usize]).map(|_| ())
}

/// `None`: değiştirme
pub fn chown(path: &str, uid: Option<u32>, gid: Option<u32>) -> Result<()> {
    sys::call(
        sys::nr::CHOWN,
        &[path.as_ptr() as usize, path.len(), uid.unwrap_or(u32::MAX) as usize, gid.unwrap_or(u32::MAX) as usize],
    )
    .map(|_| ())
}

// ───────────────────────────── Kullanıcı veritabanı ─────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
}

impl User {
    fn parse(line: &str) -> Option<User> {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() < 7 || line.starts_with('#') {
            return None;
        }
        Some(User {
            name: f[0].to_string(),
            uid: f[2].parse().ok()?,
            gid: f[3].parse().ok()?,
            gecos: f[4].to_string(),
            home: f[5].to_string(),
            shell: f[6].to_string(),
        })
    }

    pub fn line(&self) -> String {
        alloc::format!("{}:x:{}:{}:{}:{}:{}", self.name, self.uid, self.gid, self.gecos, self.home, self.shell)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub gid: u32,
    pub members: Vec<String>,
}

impl Group {
    fn parse(line: &str) -> Option<Group> {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() < 4 || line.starts_with('#') {
            return None;
        }
        Some(Group {
            name: f[0].to_string(),
            gid: f[2].parse().ok()?,
            members: f[3].split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
        })
    }

    pub fn line(&self) -> String {
        alloc::format!("{}:x:{}:{}", self.name, self.gid, self.members.join(","))
    }
}

pub fn users() -> Vec<User> {
    fs::read_to_string(PASSWD).map(|s| s.lines().filter_map(User::parse).collect()).unwrap_or_default()
}

pub fn groups() -> Vec<Group> {
    fs::read_to_string(GROUP).map(|s| s.lines().filter_map(Group::parse).collect()).unwrap_or_default()
}

pub fn user_by_name(name: &str) -> Option<User> {
    users().into_iter().find(|u| u.name == name)
}

pub fn user_by_uid(uid: u32) -> Option<User> {
    users().into_iter().find(|u| u.uid == uid)
}

/// Kullanıcı adı; kayıt yoksa sayı
pub fn user_name(uid: u32) -> String {
    user_by_uid(uid).map(|u| u.name).unwrap_or_else(|| uid.to_string())
}

pub fn group_name(gid: u32) -> String {
    groups().into_iter().find(|g| g.gid == gid).map(|g| g.name).unwrap_or_else(|| gid.to_string())
}

pub fn group_by_name(name: &str) -> Option<Group> {
    groups().into_iter().find(|g| g.name == name)
}

/// Kullanıcının ek grupları (/etc/group üyelikleri)
pub fn supplementary_groups(name: &str) -> Vec<u32> {
    groups().into_iter().filter(|g| g.members.iter().any(|m| m == name)).map(|g| g.gid).collect()
}

/// Ad → kullanıcı ya da sayı → uid
pub fn parse_uid(s: &str) -> Option<u32> {
    s.parse().ok().or_else(|| user_by_name(s).map(|u| u.uid))
}

pub fn parse_gid(s: &str) -> Option<u32> {
    s.parse().ok().or_else(|| group_by_name(s).map(|g| g.gid))
}

/// Geçerli kullanıcı adı (etkin kimlik)
pub fn current_user_name() -> String {
    user_name(euid())
}

// ───────────────────────────── Parolalar ─────────────────────────────

/// Parola özeti: `$larp$tur$tuz$özet`
pub fn hash_password_with(password: &str, salt: &[u8], rounds: u32) -> String {
    let mut h = Sha256::new();
    h.update(salt);
    h.update(password.as_bytes());
    let mut d = h.finalize();
    for _ in 0..rounds {
        let mut h = Sha256::new();
        h.update(&d);
        h.update(salt);
        h.update(password.as_bytes());
        d = h.finalize();
    }
    alloc::format!("$larp${rounds}${}${}", crypto::hex(salt), crypto::hex(&d))
}

/// Yeni rastgele tuzla özet
pub fn hash_password(password: &str) -> String {
    let mut salt = [0u8; 16];
    if !crypto::random_bytes(&mut salt) {
        // Rastgele kaynak yoksa zamandan türet (yine de her seferinde farklı)
        let t = crate::time::monotonic_ns().to_le_bytes();
        salt[..8].copy_from_slice(&t);
        salt[8..].copy_from_slice(&crypto::sha256(&t)[..8]);
    }
    hash_password_with(password, &salt, ROUNDS)
}

/// Saklanan özet parolayla eşleşiyor mu? Boş alan: parolasız hesap.
/// "!" ya da "*" ile başlayan: kilitli hesap.
pub fn verify_password(stored: &str, password: &str) -> bool {
    if stored.is_empty() {
        return true;
    }
    let mut parts = stored.split('$');
    let (Some(""), Some("larp"), Some(rounds), Some(salt), Some(hash), None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let (Ok(rounds), Some(salt)) = (rounds.parse::<u32>(), crypto::unhex(salt)) else {
        return false;
    };
    if rounds > 1_000_000 {
        return false;
    }
    let fresh = hash_password_with(password, &salt, rounds);
    let fresh_hash = fresh.rsplit('$').next().unwrap_or("");
    crypto::constant_time_eq(fresh_hash.as_bytes(), hash.as_bytes())
}

/// /etc/shadow kaydı (kök gerekir). Kayıt yoksa `None`.
pub fn shadow_hash(name: &str) -> Result<Option<String>> {
    let s = fs::read_to_string(SHADOW)?;
    Ok(s.lines().find_map(|l| {
        let (n, rest) = l.split_once(':')?;
        (n == name).then(|| rest.split(':').next().unwrap_or("").to_string())
    }))
}

/// Kullanıcının parolasını denetler (kök ya da setuid kök gerekir).
pub fn check_password(name: &str, password: &str) -> bool {
    match shadow_hash(name) {
        Ok(Some(h)) => verify_password(&h, password),
        _ => false,
    }
}

/// /etc/shadow'daki parolayı değiştirir (yoksa ekler); dosya kipi 0600 kalır.
pub fn set_password(name: &str, password: &str) -> Result<()> {
    let hash = hash_password(password);
    set_shadow_field(name, &hash)
}

/// Shadow alanını doğrudan yazar ("" parolasız, "!" kilitli).
pub fn set_shadow_field(name: &str, field: &str) -> Result<()> {
    let old = fs::read_to_string(SHADOW).unwrap_or_default();
    let mut out = String::new();
    let mut found = false;
    for l in old.lines() {
        if l.split(':').next() == Some(name) {
            out.push_str(&alloc::format!("{name}:{field}\n"));
            found = true;
        } else if !l.is_empty() {
            out.push_str(l);
            out.push('\n');
        }
    }
    if !found {
        out.push_str(&alloc::format!("{name}:{field}\n"));
    }
    write_private(SHADOW, out.as_bytes())
}

/// Dosyayı önce geçici adla yazıp yerine taşır (yarım yazılmış dosya kalmasın).
pub fn write_private(path: &str, data: &[u8]) -> Result<()> {
    let tmp = alloc::format!("{path}.yeni");
    fs::write(&tmp, data)?;
    let _ = chmod(&tmp, 0o600);
    fs::rename(&tmp, path)
}

/// Kayıt dosyasına satır ekler (passwd/group)
pub fn append_line(path: &str, line: &str) -> Result<()> {
    let mut s = fs::read_to_string(path).unwrap_or_default();
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s.push_str(line);
    s.push('\n');
    let tmp = alloc::format!("{path}.yeni");
    fs::write(&tmp, s.as_bytes())?;
    let _ = chmod(&tmp, 0o644);
    fs::rename(&tmp, path)
}

// ───────────────────────────── Oturum ─────────────────────────────

/// Bu süreci `u` kullanıcısına çevirir (kök gerekir): ek gruplar, grup,
/// kullanıcı, ortam ve çalışma dizini. Geri dönüşü yoktur.
pub fn become_user(u: &User) -> Result<()> {
    if euid() == 0 {
        let mut g = supplementary_groups(&u.name);
        g.truncate(larp_abi::NGROUPS);
        set_groups(&g)?;
    }
    set_gid(u.gid)?;
    set_uid(u.uid)?;
    if creds().euid != u.uid {
        return Err(crate::Error(larp_abi::errno::EPERM));
    }
    crate::env::set_var("HOME", &u.home);
    crate::env::set_var("USER", &u.name);
    crate::env::set_var("LOGNAME", &u.name);
    crate::env::set_var("SHELL", &u.shell);
    if crate::env::set_current_dir(&u.home).is_err() {
        let _ = crate::env::set_current_dir("/");
    }
    Ok(())
}
