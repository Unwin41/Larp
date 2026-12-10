//! /bin/du — disk kullanımı.

#![no_std]
#![no_main]

use larp::system::Bytes;
use larp::{cli, fs, println};

larp::main!(main);

fn size(path: &str, depth: usize, show_depth: usize, human: bool) -> u64 {
    let Ok(st) = fs::symlink_metadata(path) else { return 0 };
    if st.kind != larp::abi::FileType::Directory as u8 {
        return st.size;
    }
    let mut total = 0;
    if let Ok(entries) = fs::read_dir(path) {
        for e in entries {
            total += size(&fs::join(path, &e.name), depth + 1, show_depth, human);
        }
    }
    if depth <= show_depth {
        print_size(total, path, human);
    }
    total
}

fn print_size(n: u64, path: &str, human: bool) {
    if human {
        println!("{:>10}  {path}", larp::format!("{}", Bytes(n)));
    } else {
        println!("{:>10}  {path}", n.div_ceil(1024));
    }
}

fn main() -> i32 {
    let a = cli::parse("d");
    let human = a.has('h') || a.has('H');
    let show_depth = if a.has('s') { 0 } else { a.num('d', 1) as usize };
    let paths: larp::Vec<&str> = if a.free.is_empty() { larp::vec!["."] } else { a.free.clone() };
    for p in paths {
        if !fs::is_dir(p) {
            match fs::metadata(p) {
                Ok(st) => print_size(st.size, p, human),
                Err(e) => cli::error(larp::format_args!("{p}: {e}")),
            }
            continue;
        }
        size(p, 0, show_depth, human);
    }
    0
}
