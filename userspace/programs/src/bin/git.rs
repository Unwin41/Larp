//! /bin/git — sürüm denetimi; git depolarıyla uyumlu.
//!
//!   git clone https://github.com/ada/proje
//!   git status · git add . · git commit -m "..." · git push
//!
//! Her şey `larp::git`te. `git-upload-pack` ve `git-receive-pack` adlarıyla
//! çağrılınca (sshd üzerinden) başka bilgisayarlara depo sunar.

#![no_std]
#![no_main]

use larp::{String, Vec, env};

larp::main!(main);

fn main() -> i32 {
    let service = env::program_name().strip_prefix("git-").map(String::from);
    let args: Vec<String> = service.into_iter().chain(env::args().iter().skip(1).map(|a| String::from(*a))).collect();
    larp::git::main(&args)
}
