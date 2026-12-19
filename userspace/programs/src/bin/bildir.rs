//! /bin/bildir — masaüstünde bildirim gösterir: `bildir MESAJ...`
//! İleti ~/.bildirimler dosyasına eklenir; masa her saniye okuyup gösterir.

#![no_std]
#![no_main]

use larp::{cli, env, fs};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.help_requested() || a.free.is_empty() {
        cli::usage("bildir MESAJ...\n  Masaüstünün sağ üst köşesinde kısa bir bildirim gösterir.");
        return 2;
    }
    let msg = a.free.join(" ").replace('\n', " ");
    let home = env::var("HOME").unwrap_or_else(|| larp::String::from("/home/larp"));
    let path = fs::join(&home, ".bildirimler");
    let mut old = fs::read(&path).unwrap_or_default();
    old.extend_from_slice(msg.as_bytes());
    old.push(b'\n');
    if let Err(e) = fs::write(&path, &old) {
        cli::fail(larp::format!("{path}: {}", e.describe()));
    }
    0
}
