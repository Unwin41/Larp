//! /bin/echo — argümanları yazar.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;

use larp::{env, print};

larp::main!(main);

fn main() -> i32 {
    let args = &env::args()[1..];
    let mut newline = true;
    let mut escapes = false;
    let mut i = 0;
    while let Some(a) = args.get(i) {
        match *a {
            "-n" => newline = false,
            "-e" => escapes = true,
            "-ne" | "-en" => {
                newline = false;
                escapes = true;
            }
            _ => break,
        }
        i += 1;
    }
    let mut s = String::new();
    for (k, a) in args[i..].iter().enumerate() {
        if k > 0 {
            s.push(' ');
        }
        if escapes {
            let mut it = a.chars();
            while let Some(c) = it.next() {
                if c != '\\' {
                    s.push(c);
                    continue;
                }
                match it.next() {
                    Some('n') => s.push('\n'),
                    Some('t') => s.push('\t'),
                    Some('e') => s.push('\x1b'),
                    Some('r') => s.push('\r'),
                    Some('\\') => s.push('\\'),
                    Some('c') => {
                        print!("{s}");
                        return 0;
                    }
                    Some(o) => {
                        s.push('\\');
                        s.push(o);
                    }
                    None => s.push('\\'),
                }
            }
        } else {
            s.push_str(a);
        }
    }
    if newline {
        s.push('\n');
    }
    print!("{s}");
    0
}
