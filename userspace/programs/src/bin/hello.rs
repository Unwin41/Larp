//! /bin/hello — örnek program.

#![no_std]
#![no_main]

use larp::{env, println};

larp::main!(main);

fn main() -> i32 {
    println!("Merhaba, Larp!");
    println!(
        "┌──────────┐  → ← ↑ ↓  • ● ○  ✓ ✗  — – …\n│ Kutu  ▶  │  █▓▒░  ▁▂▃▄▅▆▇  ‘tırnak’ “çift”\n└──────────┘"
    );
    for (i, a) in env::args().iter().enumerate() {
        println!("  argüman {i}: {a}");
    }
    0
}
