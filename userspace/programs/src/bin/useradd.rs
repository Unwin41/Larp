//! /bin/useradd — kullanıcı ekler (yalnızca kök).
//!
//!   useradd ali                      ev dizini /home/ali, kabuk /bin/lsh
//!   useradd -c "Ali Veli" -G wheel ali
//!   useradd -p parola ali            parolayı da ayarla (yoksa hesap kilitli)

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use larp::users::{self, Group, User};
use larp::{cli, fs, println};

larp::main!(main);

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 32
        && n.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn main() -> i32 {
    let a = cli::parse("cGsp");
    if a.help_requested() || a.free.len() != 1 {
        cli::usage("[-c açıklama] [-G grup,grup] [-s kabuk] [-p parola] ad");
        return if a.help_requested() { 0 } else { 2 };
    }
    if !users::is_root() {
        cli::error("yalnızca kök kullanıcı ekleyebilir (su -c 'useradd ...')");
        return 1;
    }
    let name = a.free[0];
    if !valid_name(name) {
        cli::error(larp::format_args!("{name}: geçersiz ad (küçük harf, rakam, _ ve -)"));
        return 1;
    }
    if users::user_by_name(name).is_some() {
        cli::error(larp::format_args!("{name}: kullanıcı zaten var"));
        return 1;
    }
    let all = users::users();
    let groups = users::groups();
    let uid = (1000..).find(|u| !all.iter().any(|x| x.uid == *u) && !groups.iter().any(|g| g.gid == *u)).unwrap();
    let home = larp::format!("/home/{name}");
    let u = User {
        name: String::from(name),
        uid,
        gid: uid,
        gecos: String::from(a.value('c').unwrap_or("")),
        home: home.clone(),
        shell: String::from(a.value('s').unwrap_or("/bin/lsh")),
    };
    let shadow = match a.value('p').map(users::hash_password) {
        Some(Ok(h)) => h,
        Some(Err(e)) => {
            cli::error(larp::format_args!("parola özeti: {e}"));
            return 1;
        }
        None => String::from("!"),
    };
    // Önce grup, sonra kullanıcı, en son parola kaydı
    let g = Group { name: String::from(name), gid: uid, members: alloc::vec![] };
    if let Err(e) = users::append_line(users::GROUP, &g.line()) {
        cli::error(larp::format_args!("{}: {e}", users::GROUP));
        return 1;
    }
    if let Err(e) = users::append_line(users::PASSWD, &u.line()) {
        cli::error(larp::format_args!("{}: {e}", users::PASSWD));
        return 1;
    }
    if let Err(e) = users::set_shadow_field(name, &shadow) {
        cli::error(larp::format_args!("{}: {e}", users::SHADOW));
        return 1;
    }
    // Ek gruplar
    if let Some(list) = a.value('G') {
        let mut text = String::new();
        let mut changed = false;
        for mut grp in users::groups() {
            if list.split(',').any(|x| x == grp.name) && !grp.members.iter().any(|m| m == name) {
                grp.members.push(String::from(name));
                changed = true;
            }
            text.push_str(&grp.line());
            text.push('\n');
        }
        if changed {
            let _ = fs::write(users::GROUP, text.as_bytes());
        }
    }
    if !fs::exists(&home) {
        let _ = fs::create_dir_all(&home);
    }
    let _ = users::chown(&home, Some(uid), Some(uid));
    let _ = users::chmod(&home, 0o755);
    println!("useradd: {name} eklendi (uid {uid}, ev {home})");
    if a.value('p').is_none() {
        println!("useradd: hesap parola atanana dek kilitli: passwd {name}");
    }
    0
}
