//! /bin/date — tarih ve saat; kök için saati ayarlama.

#![no_std]
#![no_main]

use larp::dil;
use larp::time::{self, DateTime};
use larp::{cli, println};

larp::main!(main);

/// "YYYY-AA-GG SS:DD[:ss]", "GG.AA.YYYY SS:DD[:ss]" (yerel saat) ya da
/// "@unix" → Unix saniyesi.
fn parse_time(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Some(u) = s.strip_prefix('@') {
        return u.parse().ok();
    }
    let (date, clock) = s.split_once([' ', 'T'])?;
    let nums = |t: &str, sep: char| -> Option<larp::Vec<u32>> {
        t.split(sep).map(|x| x.trim().parse().ok()).collect()
    };
    let d = if date.contains('-') { nums(date, '-')? } else { let mut v = nums(date, '.')?; v.reverse(); v };
    let c = nums(clock, ':')?;
    if d.len() != 3 || !(2..=3).contains(&c.len()) {
        return None;
    }
    let dt = DateTime {
        year: d[0],
        month: d[1] as u8,
        day: d[2] as u8,
        hour: c[0] as u8,
        minute: c[1] as u8,
        second: *c.get(2).unwrap_or(&0) as u8,
        weekday: 0,
    };
    if c.iter().any(|&x| x > 255) || d[1] > 12 || d[2] > 31 {
        return None;
    }
    let local = dt.to_unix()? as i64;
    u64::try_from(local - time::tz_offset()).ok()
}

fn main() -> i32 {
    let a = cli::parse("a");
    if a.help_requested() {
        cli::usage(
            dil!("date [-u] [-s] [-a ZAMAN [-w]]\n\
             \x20 Tarihi ve saati (yerel saat dilimiyle) yazar.\n\
             \x20 -u        UTC olarak yaz\n\
             \x20 -s        Unix zamanını (saniye) yaz\n\
             \x20 -a ZAMAN  saati ayarla (kök): \"2026-12-10 21:30[:00]\",\n\
             \x20           \"10.12.2026 21:30\" (yerel) ya da \"@1797000000\"\n\
             \x20 -w        -a ile: donanım saatine (RTC) de yaz", "date [-u] [-s] [-a TIME [-w]]\n\
             \x20 Prints the date and time (in the local time zone).\n\
             \x20 -u        print as UTC\n\
             \x20 -s        print the Unix time (seconds)\n\
             \x20 -a TIME   set the clock (root): \"2026-12-10 21:30[:00]\",\n\
             \x20           \"10.12.2026 21:30\" (local) or \"@1797000000\"\n\
             \x20 -w        with -a: also write the hardware clock (RTC)"),
        );
        return 0;
    }
    if let Some(v) = a.value('a') {
        let Some(t) = parse_time(v) else {
            cli::error(dil!(larp::format!("geçersiz zaman: {v}" => "invalid time: {v}")));
            return 2;
        };
        if let Err(e) = time::set_unix_time_ns(t * 1_000_000_000, a.has('w')) {
            cli::error(if e == larp::Error(larp::abi::errno::EPERM) {
                larp::String::from(dil!("saati yalnızca kök ayarlayabilir", "only root can set the clock"))
            } else {
                dil!(larp::format!("saat ayarlanamadı: {e}" => "could not set the clock: {e}"))
            });
            return 1;
        }
    }
    if a.has('u') {
        println!("{} UTC", DateTime::from_unix(time::unix_time()));
        return 0;
    }
    if a.has('s') {
        println!("{}", time::unix_time());
        return 0;
    }
    let d = DateTime::now();
    println!(
        "{} {} {} {}, {} {:02}:{:02}:{:02} ({})",
        d.day,
        d.month_name(),
        d.year,
        d.weekday_name(),
        "saat",
        d.hour,
        d.minute,
        d.second,
        time::tz_name(time::tz_offset())
    );
    0
}
