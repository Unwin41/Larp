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

use larp::dil;
use larp::users;
use larp::{cli, eprintln, println, time, tty};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() {
        dil!(println!("kullanım: passwd [-d | -l] [kullanıcı]" => "usage: passwd [-d | -l] [user]"));
        return 0;
    }
    let c = users::creds();
    if c.euid != 0 {
        dil!(eprintln!("passwd: setuid kök değil (kurulum hatası: chmod 4755 /bin/passwd)" => "passwd: not setuid root (installation error: chmod 4755 /bin/passwd)"));
        return 1;
    }
    let me = users::user_by_uid(c.uid);
    let name = match a.free.first() {
        Some(n) => larp::String::from(*n),
        None => match &me {
            Some(u) => u.name.clone(),
            None => {
                dil!(eprintln!("passwd: kullanıcı kaydın yok (uid {})" => "passwd: you have no user record (uid {})", c.uid));
                return 1;
            }
        },
    };
    if users::user_by_name(&name).is_none() {
        dil!(eprintln!("passwd: {name}: böyle bir kullanıcı yok" => "passwd: {name}: no such user"));
        return 1;
    }
    let caller_root = c.uid == 0;
    if !caller_root && me.as_ref().map(|u| u.name.as_str()) != Some(name.as_str()) {
        dil!(eprintln!("passwd: yalnızca kendi parolanı değiştirebilirsin" => "passwd: you can only change your own password"));
        return 1;
    }
    if a.has('d') || a.has('l') {
        if !caller_root {
            dil!(eprintln!("passwd: -d/-l yalnızca kök içindir" => "passwd: -d/-l are for root only"));
            return 1;
        }
        let field = if a.has('d') { "" } else { "!" };
        return match users::set_shadow_field(&name, field) {
            Ok(()) => {
                println!("passwd: {name} {}", if a.has('d') { dil!("parolası kaldırıldı", "password removed") } else { dil!("kilitlendi", "locked") });
                0
            }
            Err(e) => {
                eprintln!("passwd: {e}");
                1
            }
        };
    }
    dil!(println!("{name} için parola değiştiriliyor." => "Changing the password for {name}."));
    if !caller_root {
        let Some(old) = tty::read_password(dil!("Şu anki parola: ", "Current password: ")) else { return 1 };
        if !users::check_password(&name, &old) {
            time::sleep_ms(1500);
            dil!(eprintln!("passwd: parola yanlış" => "passwd: wrong password"));
            return 1;
        }
    }
    let Some(p1) = tty::read_password(dil!("Yeni parola: ", "New password: ")) else { return 1 };
    if p1.chars().count() < 4 {
        dil!(eprintln!("passwd: parola en az 4 karakter olmalı" => "passwd: the password must have at least 4 characters"));
        return 1;
    }
    let Some(p2) = tty::read_password(dil!("Yeni parola (tekrar): ", "New password (again): ")) else { return 1 };
    if p1 != p2 {
        dil!(eprintln!("passwd: parolalar eşleşmiyor" => "passwd: the passwords do not match"));
        return 1;
    }
    match users::set_password(&name, &p1) {
        Ok(()) => {
            dil!(println!("passwd: parola güncellendi" => "passwd: password updated"));
            0
        }
        Err(e) => {
            eprintln!("passwd: {e}");
            1
        }
    }
}
