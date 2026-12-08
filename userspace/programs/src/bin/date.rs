//! /bin/date — tarih ve saat.

#![no_std]
#![no_main]

use larp::time::{self, DateTime};
use larp::{cli, println};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    if a.has('u') {
        println!("{} UTC", DateTime::from_unix(time::unix_time()));
        return 0;
    }
    if a.has('s') {
        println!("{}", time::unix_time());
        return 0;
    }
    let d = DateTime::now();
    let off = time::tz_offset();
    let sign = if off < 0 { '-' } else { '+' };
    println!(
        "{} {} {} {}, {} {:02}:{:02}:{:02} (UTC{sign}{})",
        d.day,
        d.month_name(),
        d.year,
        d.weekday_name(),
        "saat",
        d.hour,
        d.minute,
        d.second,
        off.abs() / 3600
    );
    0
}
