//! /bin/env — ortam değişkenlerini gösterir ya da değiştirilmiş ortamla
//! program çalıştırır.
//!
//!   env                    ortamı yaz
//!   env A=1 B=2 komut ...  komutu ek değişkenlerle çalıştır (exec)
//!   env -i komut           boş ortamla
//!   env -u AD komut        AD olmadan

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use larp::process::Command;
use larp::{cli, env, fs, println};

larp::main!(main);

fn main() -> i32 {
    let args = env::args();
    let mut i = 1;
    let mut clear = false;
    let mut unset = alloc::vec::Vec::new();
    let mut set = alloc::vec::Vec::new();
    while i < args.len() {
        match args[i] {
            "-i" | "-" => clear = true,
            "-u" if i + 1 < args.len() => {
                unset.push(args[i + 1]);
                i += 1;
            }
            "-h" | "--help" | "--yardım" => {
                dil!(println!("kullanım: env [-i] [-u AD] [AD=değer]... [komut [argüman]...]" => "usage: env [-i] [-u NAME] [NAME=value]... [command [argument]...]"));
                return 0;
            }
            a if a.contains('=') && !a.starts_with('=') => set.push(a.split_once('=').unwrap()),
            _ => break,
        }
        i += 1;
    }
    if i >= args.len() {
        // Yalnızca yazdır (değişiklikler uygulanmış olarak)
        if clear {
            for (k, _) in env::vars() {
                env::remove_var(&k);
            }
        }
        for u in &unset {
            env::remove_var(u);
        }
        for (k, v) in &set {
            env::set_var(k, v);
        }
        for kv in env::environ() {
            println!("{kv}");
        }
        return 0;
    }
    let name = args[i];
    let path = if name.contains('/') {
        alloc::string::String::from(name)
    } else {
        let search = env::var("PATH").unwrap_or_else(|| alloc::string::String::from("/bin"));
        match search.split(':').map(|d| fs::join(d, name)).find(|p| fs::exists(p) && !fs::is_dir(p)) {
            Some(p) => p,
            None => {
                cli::error(dil!(larp::format!("{name}: komut bulunamadı" => "{name}: command not found")));
                return 127;
            }
        }
    };
    let mut c = Command::new(&path);
    c.args(args[i + 1..].iter().copied());
    if clear {
        c.env_clear();
    }
    for u in &unset {
        c.env_remove(u);
    }
    for (k, v) in &set {
        c.env(k, v);
    }
    let e = c.exec();
    cli::error(larp::format_args!("{name}: {e}"));
    126
}
