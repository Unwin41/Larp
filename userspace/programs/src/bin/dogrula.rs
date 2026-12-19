//! /bin/dogrula — setuid yardımcı: standart girişten okunan parolayı
//! çağıran kullanıcının (gerçek kimlik) kendi parolasıyla karşılaştırır.
//! Kilit ekranı bunu kullanır; başka kullanıcının parolası denenemez.
//! Çıkış: 0 doğru, 1 yanlış. Yanlışta tahmin hızını düşürmek için 2 sn bekler.

#![no_std]
#![no_main]

use larp::{thread, users};

larp::main!(main);

fn main() -> i32 {
    let line = larp::io::read_line().unwrap_or_default();
    let pw = line.as_str();
    let name = users::user_name(users::uid());
    if users::check_password(&name, pw) {
        0
    } else {
        thread::sleep_ms(2000);
        1
    }
}
