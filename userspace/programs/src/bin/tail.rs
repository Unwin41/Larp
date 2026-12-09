//! /bin/tail — son satırlar (-f: izle).

#![no_std]
#![no_main]

use larp::{cli, fs, io, print, println, time};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("n");
    let n = a.num('n', 10).max(0) as usize;
    let inputs: larp::Vec<&str> = if a.free.is_empty() { larp::vec!["-"] } else { a.free.clone() };
    let mut status = 0;
    for (i, p) in inputs.iter().enumerate() {
        let data = match cli::read_input(Some(p)) {
            Ok(d) => d,
            Err(e) => {
                cli::error(larp::format_args!("{p}: {e}"));
                status = 1;
                continue;
            }
        };
        if inputs.len() > 1 {
            println!("{}==> {p} <==", if i > 0 { "\n" } else { "" });
        }
        let text = cli::lossy(&data);
        let lines: larp::Vec<&str> = text.lines().collect();
        for l in &lines[lines.len().saturating_sub(n)..] {
            println!("{l}");
        }
        // -f: dosya büyüdükçe yeni kısmı yaz
        if a.has('f') && *p != "-" && inputs.len() == 1 {
            let mut size = data.len() as u64;
            loop {
                time::sleep_ms(500);
                let Ok(st) = fs::metadata(p) else { break };
                if st.size > size {
                    if let Ok(f) = fs::File::open(p) {
                        let _ = f.seek(size as i64, larp::abi::seek::SET);
                        if let Ok(new) = f.read_to_end() {
                            print!("{}", cli::lossy(&new));
                            io::flush();
                        }
                    }
                    size = st.size;
                } else if st.size < size {
                    size = st.size;
                }
            }
        }
    }
    status
}
