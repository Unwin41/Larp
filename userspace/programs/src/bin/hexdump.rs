//! /bin/hexdump — onaltılık döküm.

#![no_std]
#![no_main]

use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("n");
    let data = match cli::read_input(a.free.first().copied()) {
        Ok(d) => d,
        Err(e) => cli::fail(e),
    };
    let limit = a.num('n', data.len() as i64).max(0) as usize;
    let data = &data[..limit.min(data.len())];
    for (row, chunk) in data.chunks(16).enumerate() {
        let mut hex = larp::String::new();
        for (i, b) in chunk.iter().enumerate() {
            if i == 8 {
                hex.push(' ');
            }
            hex.push_str(&larp::format!("{b:02x} "));
        }
        let ascii: larp::String = chunk.iter().map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' }).collect();
        println!("\x1b[90m{:08x}\x1b[0m  {hex:<49} \x1b[36m|{ascii}|\x1b[0m", row * 16);
    }
    println!("\x1b[90m{:08x}\x1b[0m", data.len());
    0
}
