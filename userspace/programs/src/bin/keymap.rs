//! /bin/keymap — klavye düzenini değiştirir (tr / us).

#![no_std]
#![no_main]

use larp::{cli, println, tty};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    match a.free.first().copied() {
        None => {
            let name = match tty::keyboard_layout() {
                Ok(0) => "tr (Türkçe Q)",
                Ok(1) => "us (ABD)",
                _ => "?",
            };
            println!("Klavye düzeni: {name}");
            0
        }
        Some(l) => {
            let v = match l {
                "tr" | "trq" => 0,
                "us" | "en" => 1,
                _ => {
                    cli::usage("[tr|us]");
                    return 1;
                }
            };
            match tty::set_keyboard_layout(v) {
                Ok(()) => 0,
                Err(e) => cli::fail(e),
            }
        }
    }
}
