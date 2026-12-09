//! /bin/passwd — parola değiştirir.
//!
//!   passwd          kendi parolan (eskisi sorulur)
//!   passwd ali      (kök) ali'nin parolası
//!   passwd -d ali   (kök) parolayı kaldır
//!   passwd -l ali   (kök) hesabı kilitle
//!
//! setuid kök programdır: /etc/shadow'u yalnızca kök yazabilir.

#![no_std]
#![no_main]

extern crate alloc;

use larp::users;
use larp::{cli, eprintln, println, time, tty};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        println!("kullanım: passwd [-d | -l] [kullanıcı]");
        return 0;
    }
    let c = users::creds();
    if c.euid != 0 {
        eprintln!("passwd: setuid kök değil (kurulum hatası: chmod 4755 /bin/passwd)");
        return 1;
    }
    let me = users::user_by_uid(c.uid);
    let name = match a.free.first() {
        Some(n) => larp::String::from(*n),
        None => match &me {
            Some(u) => u.name.clone(),
            None => {
                eprintln!("passwd: kullanıcı kaydın yok (uid {})", c.uid);
                return 1;
            }
        },
    };
    if users::user_by_name(&name).is_none() {
        eprintln!("passwd: {name}: böyle bir kullanıcı yok");
        return 1;
    }
    let caller_root = c.uid == 0;
    if !caller_root && me.as_ref().map(|u| u.name.as_str()) != Some(name.as_str()) {
        eprintln!("passwd: yalnızca kendi parolanı değiştirebilirsin");
        return 1;
    }
    if a.has('d') || a.has('l') {
        if !caller_root {
            eprintln!("passwd: -d/-l yalnızca kök içindir");
            return 1;
        }
        let field = if a.has('d') { "" } else { "!" };
        return match users::set_shadow_field(&name, field) {
            Ok(()) => {
                println!("passwd: {name} {}", if a.has('d') { "parolası kaldırıldı" } else { "kilitlendi" });
                0
            }
            Err(e) => {
                eprintln!("passwd: {e}");
                1
            }
        };
    }
    println!("{name} için parola değiştiriliyor.");
    if !caller_root {
        let Some(old) = tty::read_password("Şu anki parola: ") else { return 1 };
        if !users::check_password(&name, &old) {
            time::sleep_ms(1500);
            eprintln!("passwd: parola yanlış");
            return 1;
        }
    }
    let Some(p1) = tty::read_password("Yeni parola: ") else { return 1 };
    if p1.chars().count() < 4 {
        eprintln!("passwd: parola en az 4 karakter olmalı");
        return 1;
    }
    let Some(p2) = tty::read_password("Yeni parola (tekrar): ") else { return 1 };
    if p1 != p2 {
        eprintln!("passwd: parolalar eşleşmiyor");
        return 1;
    }
    match users::set_password(&name, &p1) {
        Ok(()) => {
            println!("passwd: parola güncellendi");
            0
        }
        Err(e) => {
            eprintln!("passwd: {e}");
            1
        }
    }
}
