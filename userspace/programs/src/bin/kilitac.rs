//! /bin/kilitac — masaüstü kilit ekranının parola doğrulayıcısı.
//!
//! Standart girdiden bir satır (parola) okur ve onu çağıran kullanıcının
//! (gerçek kimlik) parolasıyla karşılaştırır. Eşleşirse 0, eşleşmezse
//! (bir saniye bekledikten sonra) 1 ile çıkar. /etc/shadow'u okuyabilmek
//! için setuid kök programdır; başka bir kullanıcının parolasını denetlemez.

#![no_std]
#![no_main]

use larp::dil;
use larp::{eprintln, io, time, users};

larp::main!(main);

fn main() -> i32 {
    let c = users::creds();
    if c.euid != 0 {
        dil!(eprintln!("kilitac: setuid kök değil (kurulum hatası: chmod 4755 /bin/kilitac)" => "kilitac: not setuid root (installation error: chmod 4755 /bin/kilitac)"));
        return 2;
    }
    let Some(u) = users::user_by_uid(c.uid) else {
        dil!(eprintln!("kilitac: kullanıcı bulunamadı" => "kilitac: user not found"));
        return 2;
    };
    let pw = io::read_line().unwrap_or_default();
    let pw = pw.trim_end_matches(['\r', '\n']);
    if users::check_password(&u.name, pw) {
        0
    } else {
        time::sleep_ms(1000);
        1
    }
}
