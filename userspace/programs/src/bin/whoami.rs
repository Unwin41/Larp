//! /bin/whoami — etkin kullanıcının adı.

#![no_std]
#![no_main]

larp::main!(main);

fn main() -> i32 {
    larp::println!("{}", larp::users::current_user_name());
    0
}
