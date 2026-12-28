//! /bin/minish — küçük yedek kabuk (asıl kabuk: lsh).

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp::process::Command;
use larp::{env, eprintln, fs, io, print, println, tty};

larp::main!(main);

fn main() -> i32 {
    dil!(println!("minish: yerleşik komutlar: cd, pwd, exit. Diğerleri /bin içinden çalıştırılır." => "minish: built-in commands: cd, pwd, exit. Others are run from /bin."));
    loop {
        let cwd = env::current_dir().unwrap_or_else(|_| String::from("?"));
        print!("\x1b[1;32mlarp\x1b[0m:\x1b[1;34m{cwd}\x1b[0m$ ");
        let Some(line) = io::read_line() else {
            println!();
            return 0;
        };
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(&cmd) = words.first() else { continue };
        match cmd {
            "exit" => return 0,
            "pwd" => println!("{cwd}"),
            "cd" => {
                if let Err(e) = env::set_current_dir(words.get(1).copied().unwrap_or("/")) {
                    eprintln!("cd: {e}");
                }
            }
            _ => {
                let path = if cmd.contains('/') {
                    String::from(cmd)
                } else {
                    fs::join("/bin", cmd)
                };
                match Command::new(&path).args(words[1..].iter().copied()).spawn() {
                    Ok(child) => {
                        tty::set_foreground(child.pid);
                        let code = child.wait().unwrap_or(-1);
                        tty::set_foreground(larp::process::getpid());
                        if code != 0 {
                            dil!(println!("\x1b[90m(çıkış kodu {code})\x1b[0m" => "\x1b[90m(exit code {code})\x1b[0m"));
                        }
                    }
                    Err(e) => eprintln!("{cmd}: {e}"),
                }
            }
        }
    }
}
