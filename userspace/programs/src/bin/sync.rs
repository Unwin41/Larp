//! /bin/sync — önbelleği diske yazar.

#![no_std]
#![no_main]

larp::main!(main);

fn main() -> i32 {
    larp::fs::sync();
    0
}
