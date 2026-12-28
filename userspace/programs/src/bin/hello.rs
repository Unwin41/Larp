//! /bin/hello — örnek program.

#![no_std]
#![no_main]

use larp::dil;
use larp::{env, println};

larp::main!(main);

fn main() -> i32 {
    dil!(println!("Merhaba, Larp!" => "Hello, Larp!"));
    dil!(println!(
        "┌──────────┐  → ← ↑ ↓  • ● ○  ✓ ✗  — – …\n│ Kutu  ▶  │  █▓▒░  ▁▂▃▄▅▆▇  ‘tırnak’ “çift”\n└──────────┘" => "┌──────────┐  → ← ↑ ↓  • ● ○  ✓ ✗  — – …\n│ Box   ▶  │  █▓▒░  ▁▂▃▄▅▆▇  ‘quotes’ “double”\n└──────────┘"
    ));
    for (i, a) in env::args().iter().enumerate() {
        dil!(println!("  argüman {i}: {a}" => "  argument {i}: {a}"));
    }
    0
}
