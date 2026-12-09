//! /bin/login — oturum açma.
//!
//! init tarafından kök olarak başlatılır. Kullanıcı adı ve parola sorar,
//! doğrulanınca kimliği o kullanıcıya çevirip kabuğunu çalıştırır (exec).
//! /etc/login.conf içinde `otomatik=larp` varsa parola sorulmadan o
//! kullanıcıyla girilir (canlı sistem için). `login -f ad` (yalnızca kök) de
//! parolasız giriş yapar.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use larp::process::Command;
use larp::users::{self, User};
use larp::{cli, env, eprintln, fs, io, print, println, time, tty};

larp::main!(main);

fn conf(key: &str) -> Option<String> {
    let s = fs::read_to_string("/etc/login.conf").ok()?;
    s.lines().find_map(|l| {
        let l = l.trim();
        if l.starts_with('#') {
            return None;
        }
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| String::from(v.trim()))
    })
}

fn start_session(u: &User) -> i32 {
    if let Err(e) = users::become_user(u) {
        eprintln!("login: {}: kimlik değiştirilemedi: {e}", u.name);
        return 1;
    }
    let _ = env::set_current_dir(&u.home).or_else(|_| env::set_current_dir("/"));
    let shell = if fs::exists(&u.shell) { u.shell.as_str() } else { "/bin/lsh" };
    let e = Command::new(shell).exec();
    eprintln!("login: {shell}: {e}");
    1
}

fn main() -> i32 {
    let a = cli::parse("f");
    if !users::is_root() {
        eprintln!("login: yalnızca kök çalıştırabilir (kullanıcı değiştirmek için: su)");
        return 1;
    }
    if let Some(name) = a.value('f') {
        return match users::user_by_name(name) {
            Some(u) => start_session(&u),
            None => {
                eprintln!("login: {name}: böyle bir kullanıcı yok");
                1
            }
        };
    }
    if let Some(name) = conf("otomatik").filter(|n| !n.is_empty())
        && let Some(u) = users::user_by_name(&name)
    {
        return start_session(&u);
    }
    let host = fs::read_to_string("/etc/hostname").map(|s| String::from(s.trim())).unwrap_or_else(|_| String::from("larp"));
    let mut failures = 0u32;
    loop {
        print!("\n\x1b[1m{host}\x1b[0m giriş: ");
        io::flush();
        let Some(name) = io::read_line() else { return 1 };
        let name = String::from(name.trim());
        if name.is_empty() {
            continue;
        }
        let Some(pw) = tty::read_password("Parola: ") else { return 1 };
        // Kullanıcı yoksa da parola sorulur ve aynı süre beklenir:
        // hangi adların var olduğu dışarıdan anlaşılmasın.
        let user = users::user_by_name(&name);
        let ok = match &user {
            Some(_) => users::check_password(&name, &pw),
            None => {
                let _ = users::verify_password("$larp$5000$00$00", &pw);
                false
            }
        };
        if let (true, Some(u)) = (ok, user) {
            println!("\x1b[90mHoş geldin, {}.\x1b[0m", if u.gecos.is_empty() { &u.name } else { &u.gecos });
            return start_session(&u);
        }
        failures += 1;
        time::sleep_ms(1000 * failures.min(5) as u64);
        println!("\x1b[31mGiriş başarısız.\x1b[0m");
    }
}
