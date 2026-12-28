//! /bin/login — oturum açma.
//!
//! init tarafından kök olarak başlatılır. Kullanıcı adı ve parola sorar,
//! doğrulanınca kimliği o kullanıcıya çevirip kabuğunu çalıştırır (exec).
//! /etc/login.conf içinde `otomatik=larp` varsa parola sorulmadan o
//! kullanıcıyla girilir (canlı sistem için). `login -f ad` (yalnızca kök) de
//! parolasız giriş yapar.
//!
//! Kabuktan önce grafik masaüstü (`masa`) açılır; masaüstünden çıkılınca ya da
//! açılamazsa kabuğa geçilir. /etc/login.conf içinde `masaustu=hayir` ya da
//! çekirdek komut satırında `konsol` varsa masaüstü atlanır.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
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

const DESKTOP: &str = "/bin/masa";

fn wants_desktop() -> bool {
    let console = fs::read_to_string("/proc/cmdline").is_ok_and(|s| s.split_whitespace().any(|w| w == "konsol"));
    !console && conf("masaustu").as_deref() != Some("hayir") && fs::exists(DESKTOP)
}

/// Masaüstünü çalıştırır, kapanana kadar bekler.
fn run_desktop() {
    // Konsoldan (seri hat) gelen Ctrl+C login'i değil masaüstünü kapatsın.
    let result = Command::new(DESKTOP).spawn().and_then(|child| {
        tty::set_foreground(child.pid);
        child.wait()
    });
    tty::set_foreground(larp::process::getpid());
    match result {
        Ok(0) => dil!(println!("\x1b[90mMasaüstüne dönmek için `masa` yazın.\x1b[0m" => "\x1b[90mType `masa` to return to the desktop.\x1b[0m")),
        Ok(_) => dil!(println!("\x1b[33mMasaüstü açılamadı ya da beklenmedik biçimde kapandı; metin konsoluyla devam ediliyor.\x1b[0m" => "\x1b[33mThe desktop could not start or closed unexpectedly; continuing with the text console.\x1b[0m")),
        Err(e) => eprintln!("login: {DESKTOP}: {e}"),
    }
}

fn start_session(u: &User) -> i32 {
    let desktop = wants_desktop();
    if let Err(e) = users::become_user(u) {
        dil!(eprintln!("login: {}: kimlik değiştirilemedi: {e}" => "login: {}: could not change identity: {e}", u.name));
        return 1;
    }
    let _ = env::set_current_dir(&u.home).or_else(|_| env::set_current_dir("/"));
    if desktop {
        run_desktop();
    }
    let shell = if fs::exists(&u.shell) { u.shell.as_str() } else { "/bin/lsh" };
    let e = Command::new(shell).exec();
    eprintln!("login: {shell}: {e}");
    1
}

fn main() -> i32 {
    let a = cli::parse("f");
    if !users::is_root() {
        dil!(eprintln!("login: yalnızca kök çalıştırabilir (kullanıcı değiştirmek için: su)" => "login: only root can run this (to switch users: su)"));
        return 1;
    }
    if let Some(name) = a.value('f') {
        return match users::user_by_name(name) {
            Some(u) => start_session(&u),
            None => {
                dil!(eprintln!("login: {name}: böyle bir kullanıcı yok" => "login: {name}: no such user"));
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
        dil!(print!("\n\x1b[1m{host}\x1b[0m giriş: " => "\n\x1b[1m{host}\x1b[0m login: "));
        io::flush();
        let Some(name) = io::read_line() else { return 1 };
        let name = String::from(name.trim());
        if name.is_empty() {
            continue;
        }
        let Some(pw) = tty::read_password(dil!("Parola: ", "Password: ")) else { return 1 };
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
            dil!(println!("\x1b[90mHoş geldin, {}.\x1b[0m" => "\x1b[90mWelcome, {}.\x1b[0m", if u.gecos.is_empty() { &u.name } else { &u.gecos }));
            return start_session(&u);
        }
        failures += 1;
        time::sleep_ms(1000 * failures.min(5) as u64);
        dil!(println!("\x1b[31mGiriş başarısız.\x1b[0m" => "\x1b[31mLogin failed.\x1b[0m"));
    }
}
