//! /bin/test — koşul sınaması (betikler için). `[` adıyla da kullanılabilir.
//!
//! -e/-f/-d yol, -z/-n dize, a = b, a != b, a -eq/-ne/-lt/-le/-gt/-ge b, ! ifade

#![no_std]
#![no_main]

use larp::{env, fs};

larp::main!(main);

fn eval(a: &[&str]) -> Result<bool, ()> {
    match a {
        [] => Ok(false),
        ["!", rest @ ..] => eval(rest).map(|v| !v),
        [s] => Ok(!s.is_empty()),
        ["-e", p] => Ok(fs::exists(p)),
        ["-f", p] => Ok(fs::exists(p) && !fs::is_dir(p)),
        ["-d", p] => Ok(fs::is_dir(p)),
        ["-s", p] => Ok(fs::metadata(p).is_ok_and(|s| s.size > 0)),
        ["-z", s] => Ok(s.is_empty()),
        ["-n", s] => Ok(!s.is_empty()),
        [x, "=" | "==", y] => Ok(x == y),
        [x, "!=", y] => Ok(x != y),
        [x, op, y] => {
            let x: i64 = x.trim().parse().map_err(|_| ())?;
            let y: i64 = y.trim().parse().map_err(|_| ())?;
            Ok(match *op {
                "-eq" => x == y,
                "-ne" => x != y,
                "-lt" => x < y,
                "-le" => x <= y,
                "-gt" => x > y,
                "-ge" => x >= y,
                _ => return Err(()),
            })
        }
        _ => Err(()),
    }
}

fn main() -> i32 {
    let mut args: larp::Vec<&str> = env::args()[1..].to_vec();
    if env::program_name() == "[" {
        if args.last() != Some(&"]") {
            larp::eprintln!("[: eksik ']'");
            return 2;
        }
        args.pop();
    }
    match eval(&args) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(()) => {
            larp::eprintln!("test: geçersiz ifade");
            2
        }
    }
}
