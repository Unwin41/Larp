//! /bin/nc — TCP bağlantısı üzerinden veri aktarır (netcat).

#![no_std]
#![no_main]

use larp::abi::{POLL_HUP, POLL_IN, PollFd};
use larp::net::{TcpListener, TcpStream, fmt_ip};
use larp::{cli, eprintln, io};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("");
    let listen = args.has('l');
    if args.help_requested() || (listen && args.free.len() != 1) || (!listen && args.free.len() != 2) {
        cli::usage(
            "nc ANA_MAKİNE PORT    bağlanır\nnc -l PORT            bir bağlantı bekler\n  Standart girdi karşıya gönderilir, gelen veri standart çıktıya yazılır.\n  -v  bağlantı bilgisi yaz",
        );
        return 2;
    }
    let verbose = args.has('v');
    let stream = if listen {
        let port: u16 = args.free[0].parse().unwrap_or_else(|_| cli::fail("geçersiz port"));
        let l = TcpListener::bind(port).unwrap_or_else(|e| cli::fail(larp::format!("port {port}: {e}")));
        if verbose {
            eprintln!("{port} portu dinleniyor...");
        }
        let (s, from) = l.accept().unwrap_or_else(|e| cli::fail(e));
        if verbose {
            eprintln!("bağlantı: {}:{}", fmt_ip(&from.ip), from.port);
        }
        s
    } else {
        let host = args.free[0];
        let port: u16 = args.free[1].parse().unwrap_or_else(|_| cli::fail("geçersiz port"));
        let s = TcpStream::connect(host, port).unwrap_or_else(|e| cli::fail(larp::format!("{host}:{port}: {e}")));
        if verbose {
            eprintln!("{host}:{port} bağlandı");
        }
        s
    };

    let mut stdin_open = true;
    let mut buf = [0u8; 4096];
    loop {
        let mut fds = [
            PollFd { fd: stream.fd() as i32, events: POLL_IN, revents: 0 },
            PollFd { fd: if stdin_open { 0 } else { -1 }, events: POLL_IN, revents: 0 },
        ];
        io::poll(&mut fds, None);
        if fds[0].revents & (POLL_IN | POLL_HUP) != 0 {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if io::write_all(1, &buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        if stdin_open && fds[1].revents & (POLL_IN | POLL_HUP) != 0 {
            match larp::sys::read(0, &mut buf) {
                Ok(0) | Err(_) => {
                    stdin_open = false;
                    let _ = stream.shutdown();
                }
                Ok(n) => {
                    if stream.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
    }
    if verbose {
        eprintln!("bağlantı kapandı");
    }
    0
}
