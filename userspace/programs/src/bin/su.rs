//! /bin/su — başka bir kullanıcı olarak kabuk ya da komut çalıştırır.
//!
//!   su             kök olarak kabuk (kök parolası sorulur)
//!   su ali         ali olarak
//!   su - ali       oturum kabuğu: ali'nin ev dizinine geçer
//!   su -c 'komut'  tek komut
//!
//! setuid kök programdır: hedef kullanıcının parolasını doğrulayınca
//! kimliğini çevirir. Kökten çağrılırsa parola sorulmaz.

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use larp::process::Command;
use larp::users;
use larp::{env, eprintln, fs, println, time, tty};

larp::main!(main);

fn main() -> i32 {
    let args = env::args();
    let mut login = false;
    let mut cmd: Option<String> = None;
    let mut target = String::from("root");
    let mut i = 1;
    while i < args.len() {
        match args[i] {
            "-" | "-l" | "--login" => login = true,
            "-c" => {
                i += 1;
                cmd = args.get(i).map(|s| String::from(*s));
            }
            "-h" | "--help" | "--yardım" => {
                dil!(println!("kullanım: su [-] [kullanıcı] [-c komut]" => "usage: su [-] [user] [-c command]"));
                return 0;
            }
            a if a.starts_with('-') => {
                dil!(eprintln!("su: bilinmeyen seçenek: {a}" => "su: unknown option: {a}"));
                return 2;
            }
            a => target = String::from(a),
        }
        i += 1;
    }
    let Some(u) = users::user_by_name(&target) else {
        dil!(eprintln!("su: {target}: böyle bir kullanıcı yok" => "su: {target}: no such user"));
        return 1;
    };
    let c = users::creds();
    if c.euid != 0 {
        dil!(eprintln!("su: setuid kök değil (kurulum hatası: chmod 4755 /bin/su)" => "su: not setuid root (installation error: chmod 4755 /bin/su)"));
        return 1;
    }
    // Gerçek kimlik kök değilse hedefin parolası gerekir.
    if c.uid != 0 {
        let Some(pw) = tty::read_password(dil!("Parola: ", "Password: ")) else { return 1 };
        if !users::check_password(&u.name, &pw) {
            time::sleep_ms(1500);
            dil!(eprintln!("su: kimlik doğrulama başarısız" => "su: authentication failed"));
            return 1;
        }
    }
    let cwd = env::current_dir().unwrap_or_else(|_| String::from("/"));
    if let Err(e) = users::become_user(&u) {
        eprintln!("su: {e}");
        return 1;
    }
    if !login {
        // Oturum kabuğu istenmediyse bulunulan dizinde kalınır.
        let _ = env::set_current_dir(&cwd);
    } else {
        let _ = env::set_current_dir(&u.home);
    }
    let shell = if fs::exists(&u.shell) { u.shell.clone() } else { String::from("/bin/lsh") };
    let mut c = Command::new(&shell);
    if let Some(cmd) = cmd {
        c.arg("-c").arg(&cmd);
    }
    let e = c.exec();
    eprintln!("su: {shell}: {e}");
    126
}
