//! /bin/mount — dosya sistemi bağlar ya da bağlıları listeler.

#![no_std]
#![no_main]

use larp::dil;
use larp::{cli, fs, print};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("");
    match a.free.as_slice() {
        [] => {
            match fs::read_to_string("/proc/mounts") {
                Ok(s) => {
                    for l in s.lines() {
                        let f: larp::Vec<&str> = l.split_whitespace().collect();
                        if f.len() >= 3 {
                            print!("{} → {} ({})\n", f[0], f[1], f[2]);
                        }
                    }
                }
                Err(e) => cli::fail(e),
            }
            0
        }
        [dev, dir] => {
            if !fs::exists(dir) {
                let _ = fs::create_dir_all(dir);
            }
            match fs::mount(dev.trim_start_matches("/dev/"), dir) {
                Ok(()) => 0,
                Err(e) => {
                    cli::error(larp::format_args!("{dev} → {dir}: {e}"));
                    1
                }
            }
        }
        _ => {
            cli::usage(dil!("[aygıt dizin]   ör: mount sda1 /mnt/disk", "[device directory]   e.g. mount sda1 /mnt/disk"));
            1
        }
    }
}
