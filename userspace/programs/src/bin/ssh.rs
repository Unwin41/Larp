//! /bin/ssh — uzak bir bilgisayarda kabuk açar ya da komut çalıştırır.
//!
//!   ssh ada@sunucu
//!   ssh -p 2222 ada@sunucu 'uname -a'
//!   ssh -N -L 8080:localhost:80 ada@sunucu
//!
//! Protokol `larp::ssh`te, sorular ve bilinen sunucular `larp::sshnet`te.

#![no_std]
#![no_main]

use larp::abi::{POLL_HUP, POLL_IN, POLL_OUT, PollFd};
use larp::net::{TcpListener, TcpStream};
use larp::ssh::Item;
use larp::ssh::link::{pty_request, text, window_change};
use larp::ssh::wire::{Reader, Writer};
use larp::sshnet::{self, Options, Session, Target};
use larp::{String, Vec, cli, dil, env, eprintln, io, sys, tty};

larp::main!(main);

fn usage() -> i32 {
    cli::usage(dil!(
        "ssh [SEÇENEKLER] [KULLANICI@]SUNUCU [KOMUT...]
  -p PORT      bağlanılacak port (22)
  -l KULLANICI uzaktaki kullanıcı adı
  -i DOSYA     gizli anahtar dosyası
  -L [ADRES:]PORT:HEDEF:HEDEF_PORTU
               yerel portu sunucunun gördüğü hedefe bağlar
  -N           komut çalıştırma (yalnızca -L için)
  -t / -T      komut için terminal iste / hiç isteme
  --kabul      ilk kez görülen sunucuyu sormadan kaydet
  -v           ayrıntılı bilgi",
        "ssh [OPTIONS] [USER@]HOST [COMMAND...]
  -p PORT      port to connect to (22)
  -l USER      user name on the other side
  -i FILE      private key file
  -L [ADDRESS:]PORT:TARGET:TARGET_PORT
               connects a local port to a target as seen by the server
  -N           do not run a command (only for -L)
  -t / -T      ask for a terminal for the command / never ask
  --accept     save a server seen for the first time without asking
  -v           details"
    ));
    2
}

struct Forward {
    listener: TcpListener,
    host: String,
    port: u16,
}

/// Yönlendirilen bağlantı
struct Pipe {
    id: u32,
    sock: TcpStream,
    /// Yerel uca yazılmayı bekleyen
    out: Vec<u8>,
    open: bool,
    /// Yerel uç veri sonunu bildirdi / uzak uç bildirdi
    ended: bool,
    peer_ended: bool,
}

fn forward(spec: &str) -> Option<Forward> {
    // Hedef IPv6 ise köşeli ayraç içindedir
    let (rest, port) = spec.rsplit_once(':')?;
    let (left, host) = if let Some(r) = rest.strip_suffix(']') { r.rsplit_once(":[")? } else { rest.rsplit_once(':')? };
    let local = left.rsplit(':').next()?;
    let port = port.parse().ok()?;
    let listener = TcpListener::bind(local.parse().ok()?).unwrap_or_else(|e| cli::fail(larp::format!("{local}: {e}")));
    Some(Forward { listener, host: String::from(host), port })
}

/// Çıkarken terminali eski haline getirir.
struct Raw(Option<usize>);

impl Raw {
    fn on() -> Raw {
        let old = tty::mode().ok();
        if old.is_some() {
            let _ = tty::set_mode(0);
        }
        Raw(old)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        if let Some(m) = self.0 {
            let _ = tty::set_mode(m);
        }
    }
}

/// Satır başında `~.` bağlantıyı koparır; `~~` tek `~` gönderir.
struct Escape {
    start: bool,
    tilde: bool,
}

impl Escape {
    /// Gönderilecek baytlar; None: çık
    fn filter(&mut self, d: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(d.len());
        for &b in d {
            if core::mem::take(&mut self.tilde) {
                match b {
                    b'.' => return None,
                    b'~' => {}
                    _ => out.push(b'~'),
                }
                out.push(b);
            } else if self.start && b == b'~' {
                self.tilde = true;
                continue;
            } else {
                out.push(b);
            }
            self.start = b == b'\r' || b == b'\n';
        }
        Some(out)
    }
}

fn main() -> i32 {
    let args = env::args();
    let (mut port, mut user, mut opts) = (22u16, None, Options::default());
    let (mut forwards, mut no_command, mut want_tty) = (Vec::new(), false, None);
    let mut i = 1;
    // Sunucu adından sonrası komutundur: seçenekler yalnızca öncesinde aranır
    while i < args.len() && args[i].starts_with('-') {
        let a = args[i];
        i += 1;
        let mut value = |c: &str| {
            let v = if a.len() > 2 { Some(&a[2..]) } else { args.get(i).copied().inspect(|_| i += 1) };
            v.unwrap_or_else(|| cli::fail(dil!(larp::format!("{c} seçeneği bir değer ister" => "option {c} requires a value"))))
        };
        match a.get(..2).unwrap_or(a) {
            "--" if a == "--kabul" || a == "--accept" => opts.accept_new = true,
            "-p" => port = value("-p").parse().unwrap_or_else(|_| cli::fail(dil!("geçersiz port", "invalid port"))),
            "-l" => user = Some(value("-l")),
            "-i" => opts.keys.push(String::from(value("-i"))),
            "-L" => {
                let v = value("-L");
                forwards.push(forward(v).unwrap_or_else(|| cli::fail(dil!(larp::format!("anlaşılmayan yönlendirme: {v}" => "invalid forwarding: {v}")))));
            }
            "-N" => no_command = true,
            "-t" => want_tty = Some(true),
            "-T" => want_tty = Some(false),
            "-v" => opts.verbose = true,
            _ => return usage(),
        }
    }
    let Some(host) = args.get(i) else { return usage() };
    let target = Target::parse(host, user, port);
    let command = args[i + 1..].join(" ");
    let mut s = match sshnet::connect(&target, &opts) {
        Ok(s) => s,
        Err(e) => {
            cli::error(e);
            return 255;
        }
    };
    let local_tty = tty::is_tty(0);
    let pty = !no_command && want_tty.unwrap_or(command.is_empty() && local_tty);
    let r = run(&mut s, &command, pty, no_command, &forwards);
    s.end();
    match r {
        Ok(code) => code,
        Err(e) => {
            cli::error(e);
            255
        }
    }
}

fn run(s: &mut Session, command: &str, pty: bool, no_command: bool, forwards: &[Forward]) -> Result<i32, String> {
    let mut main = (!no_command).then(|| s.link.open_session());
    let raw = if pty && tty::is_tty(0) { Raw::on() } else { Raw(None) };
    let mut esc = Escape { start: true, tilde: false };
    let mut size = tty::size();
    let mut pipes: Vec<Pipe> = Vec::new();
    let (mut started, mut stdin, mut code) = (false, !no_command, None);
    // Komutun kabul edilip edilmediği: yanıtlar sırayla gelir
    let mut answers = 0;
    let mut buf = [0u8; 32768];
    loop {
        while let Some(i) = s.item()? {
            match i {
                Item::Opened(id) if Some(id) == main => {
                    if pty {
                        let term = env::var("TERM").unwrap_or_else(|| "xterm-256color".into());
                        s.link.ask(id, "pty-req", true, &pty_request(&term, size.0, size.1));
                    }
                    if let Some(l) = env::var("LANG") {
                        let mut p = text("LANG");
                        p.put_bytes(l.as_bytes());
                        s.link.ask(id, "env", false, &p);
                    }
                    if command.is_empty() { s.link.ask(id, "shell", true, &[]) } else { s.link.ask(id, "exec", true, &text(command)) }
                    started = true;
                }
                Item::Answer(_, ok) => {
                    answers += 1;
                    if answers == 1 && pty && !ok {
                        dil!(eprintln!("uyarı: sunucu terminal vermedi\r" => "warning: the server did not allocate a terminal\r"));
                    } else if !ok {
                        return Err(dil!("sunucu komutu çalıştırmayı reddetti", "the server refused to run the command").into());
                    }
                }
                Item::OpenFailed(id, why) if Some(id) == main => return Err(why),
                Item::OpenFailed(id, why) => {
                    dil!(eprintln!("yönlendirme açılamadı: {why}\r" => "could not open the forwarding: {why}\r"));
                    pipes.retain(|p| p.id != id);
                }
                Item::Opened(id) => {
                    if let Some(p) = pipes.iter_mut().find(|p| p.id == id) {
                        p.open = true;
                    }
                }
                Item::Data(id, d) if Some(id) == main => _ = io::write_all(1, &d),
                Item::Extra(id, d) if Some(id) == main => _ = io::write_all(2, &d),
                Item::Data(id, d) => {
                    if let Some(p) = pipes.iter_mut().find(|p| p.id == id) {
                        p.out.extend_from_slice(&d);
                    }
                }
                Item::Eof(id) => {
                    if let Some(p) = pipes.iter_mut().find(|p| p.id == id) {
                        p.peer_ended = true;
                    }
                }
                Item::Request { id, kind, reply, body } => {
                    match kind.as_str() {
                        "exit-status" => code = Reader(&body).u32().map(|c| c as i32),
                        "exit-signal" => {
                            let name = Reader(&body).text().unwrap_or_default();
                            dil!(eprintln!("uzaktaki komut sinyalle sonlandı: {name}\r" => "the remote command was ended by a signal: {name}\r"));
                            code = Some(128);
                        }
                        _ => {}
                    }
                    if reply {
                        s.link.answer(id, false);
                    }
                }
                Item::Closed(id) if Some(id) == main => {
                    main = None;
                    if pipes.is_empty() {
                        return Ok(code.unwrap_or(255));
                    }
                    // Açık yönlendirmeler bitene dek beklenir
                    stdin = false;
                }
                Item::Closed(id) => pipes.retain_mut(|p| {
                    if p.id == id {
                        let _ = p.sock.write_all(&p.out);
                    }
                    p.id != id
                }),
                _ => {}
            }
        }
        if main.is_none() && !no_command && pipes.is_empty() {
            return Ok(code.unwrap_or(255));
        }
        s.flush()?;
        let busy = |id: u32| s.link.backlog(id) > 512 * 1024;
        let mut fds = larp::vec![s.wants(), PollFd { fd: if stdin && started && !main.is_some_and(busy) { 0 } else { -1 }, events: POLL_IN, revents: 0 }];
        fds.extend(forwards.iter().map(|f| PollFd { fd: f.listener.fd() as i32, events: POLL_IN, revents: 0 }));
        fds.extend(pipes.iter().map(|p| PollFd {
            fd: p.sock.fd() as i32,
            events: if p.open && !p.ended && !busy(p.id) { POLL_IN } else { 0 } | if p.out.is_empty() { 0 } else { POLL_OUT },
            revents: 0,
        }));
        // Pencere boyutu değişimi için ara sıra uyanılır
        io::poll(&mut fds, if raw.0.is_some() { Some(300) } else { None });
        s.ready(fds[0].revents)?;
        if raw.0.is_some() && size != tty::size() {
            size = tty::size();
            if let Some(id) = main {
                s.link.ask(id, "window-change", false, &window_change(size.0, size.1));
            }
        }
        if fds[1].revents & (POLL_IN | POLL_HUP) != 0
            && let Some(id) = main
        {
            match sys::read(0, &mut buf) {
                Ok(n) if n > 0 => {
                    if raw.0.is_some() {
                        match esc.filter(&buf[..n]) {
                            Some(d) => s.link.write(id, &d),
                            None => {
                                dil!(eprintln!("\r\nbağlantı kapatıldı\r" => "\r\nconnection closed\r"));
                                return Ok(255);
                            }
                        }
                    } else {
                        s.link.write(id, &buf[..n]);
                    }
                }
                _ => {
                    stdin = false;
                    s.link.finish(id);
                }
            }
        }
        for (f, p) in forwards.iter().zip(&fds[2..]) {
            if p.revents & POLL_IN != 0
                && let Ok((sock, _)) = f.listener.accept()
            {
                let id = s.link.open_tcp(&f.host, f.port);
                pipes.push(Pipe { id, sock, out: Vec::new(), open: false, ended: false, peer_ended: false });
            }
        }
        for (p, f) in pipes.iter_mut().zip(&fds[2 + forwards.len()..]) {
            if f.revents & POLL_OUT != 0
                && let Ok(n) = p.sock.try_write(&p.out)
            {
                p.out.drain(..n);
            }
            if p.peer_ended && p.out.is_empty() {
                p.peer_ended = false;
                let _ = p.sock.shutdown();
            }
            if f.revents & (POLL_IN | POLL_HUP) != 0 && p.open && !p.ended {
                match p.sock.read(&mut buf) {
                    Ok(n) if n > 0 => s.link.write(p.id, &buf[..n]),
                    _ => {
                        p.ended = true;
                        s.link.finish(p.id);
                    }
                }
            }
        }
        s.flush()?;
    }
}
