//! /bin/sshd — SSH sunucusu: Larp'a başka bilgisayarlardan bağlanmak için.
//!
//!   sshd [-p PORT]      dinler (kök); her bağlantı ayrı süreçte
//!   sshd -b             arka planda, günlük /var/log/sshd.log
//!   sshd -a / -k        açılışta başlat / başlatma (init bakar)
//!   sshd --baglanti     (iç kullanım) standart girişteki bağlantıya hizmet eder
//!
//! Sunucu anahtarı /etc/ssh/host_ed25519, ilk çalıştırmada üretilir.
//! Kullanıcı ~/.ssh/authorized_keys'teki bir anahtarla ya da parolayla girer.
//! Kök yalnızca anahtarla girebilir; fabrika parolaları ağdan kabul edilmez.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::rc::Rc;
use larp::abi::{POLL_HUP, POLL_IN, PollFd};
use larp::fs::{self, File};
use larp::net::{HostPort, TcpListener, TcpStream};
use larp::process::{self, Command};
use larp::ssh::keys::{self, Private};
use larp::ssh::wire::{Reader, Writer};
use larp::ssh::{Error, Item, Link, Proof, Transport};
use larp::users::{self, User};
use larp::{String, ToString, Vec, cli, dil, io, println, sshnet, time, tty};

larp::main!(main);

const HOST_KEY: &str = "/etc/ssh/host_ed25519";
/// Varsa init, içindeki portla sunucuyu açılışta başlatır
const AT_BOOT: &str = "/etc/ssh/acilista";
const LOG: &str = "/var/log/sshd.log";
/// Aynı anda en çok bağlantı
const MAX_CONNECTIONS: usize = 32;
/// Giriş için süre ve deneme sınırı
const LOGIN_MS: u64 = 60_000;
const MAX_TRIES: u32 = 6;

fn main() -> i32 {
    let a = cli::parse("p");
    if a.help_requested() {
        cli::usage(dil!(
            "sshd [-b] [-p PORT] | -a [-p PORT] | -k
  -p  dinlenecek port (22)
  -b  arka planda çalış (günlük: /var/log/sshd.log)
  -a  bundan sonra her açılışta başlat
  -k  açılışta başlatma",
            "sshd [-b] [-p PORT] | -a [-p PORT] | -k
  -p  port to listen on (22)
  -b  run in the background (log: /var/log/sshd.log)
  -a  start at every boot from now on
  -k  do not start at boot"
        ));
        return 0;
    }
    if !users::is_root() {
        cli::fail(dil!("yalnızca kök çalıştırabilir: su -c sshd", "only root can run this: su -c sshd"));
    }
    if a.has_long("baglanti") {
        return serve();
    }
    let port: u16 = a.value('p').unwrap_or("22").parse().unwrap_or_else(|_| cli::fail(dil!("geçersiz port", "invalid port")));
    if a.has('k') || a.has('a') {
        let r = if a.has('a') { fs::create_dir_all("/etc/ssh").and_then(|_| fs::write(AT_BOOT, larp::format!("{port}\n").as_bytes())) } else { fs::remove(AT_BOOT) };
        return match r {
            Err(e) if a.has('a') => cli::fail(larp::format!("{AT_BOOT}: {e}")),
            _ => 0,
        };
    }
    if a.has('b') {
        let log = fs::create_dir_all("/var/log").and_then(|_| File::open_with(LOG, fs::flags::WRITE | fs::flags::CREATE | fs::flags::APPEND | fs::flags::PRIVATE));
        let (Ok(log), Ok(null)) = (log, File::open("/dev/null")) else { cli::fail(LOG) };
        let r = Command::new("/bin/sshd").arg("-p").arg(&port.to_string()).fd(0, null.fd()).fd(1, log.fd()).fd(2, log.fd()).new_group().spawn();
        return r.map(|_| 0).unwrap_or_else(|e| cli::fail(e));
    }
    let key = host_key().unwrap_or_else(|e| cli::fail(larp::format!("{HOST_KEY}: {e}")));
    let l = TcpListener::bind(port).unwrap_or_else(|e| cli::fail(larp::format!("port {port}: {e}")));
    dil!(println!("sshd: {port} portu dinleniyor\nAnahtarın parmak izi: {}" => "sshd: listening on port {port}\nKey fingerprint: {}", keys::fingerprint(&key.blob)));
    if ["root", "larp"].iter().any(|u| users::check_password(u, "larp")) {
        dil!(println!("Not: fabrika parolası ağdan kabul edilmez; önce passwd ile değiştirin." => "Note: the factory password is not accepted over the network; change it with passwd first."));
    }
    io::flush();
    let mut children = 0;
    loop {
        let mut f = [PollFd { fd: l.fd() as i32, events: POLL_IN, revents: 0 }];
        io::poll(&mut f, Some(if children > 0 { 1000 } else { 60_000 }));
        while children > 0 && matches!(process::try_wait(0), Ok(Some(_))) {
            children -= 1;
        }
        if f[0].revents & POLL_IN == 0 {
            continue;
        }
        let Ok((s, from)) = l.accept() else { continue };
        if children >= MAX_CONNECTIONS {
            continue;
        }
        let r = Command::new("/bin/sshd").arg("--baglanti").fd(0, s.fd()).fd(1, 1).fd(2, 2).env("SSH_CLIENT", &HostPort(from.ip, from.port).to_string()).new_group().spawn();
        match r {
            Ok(_) => children += 1,
            Err(e) => cli::error(e),
        }
    }
}

fn host_key() -> larp::Result<Private> {
    if let Ok(t) = fs::read_to_string(HOST_KEY) {
        return Private::parse(&t, None).map_err(|_| larp::Error(larp::abi::errno::EINVAL));
    }
    let (mut seed, mut check) = ([0; 32], [0; 4]);
    sshnet::random(&mut seed);
    sshnet::random(&mut check);
    let key = Private::ed25519(seed, "larp");
    fs::create_dir_all("/etc/ssh")?;
    users::write_private(HOST_KEY, key.write(None, u32::from_le_bytes(check)).unwrap().as_bytes())?;
    let mut line = key.public_line();
    line.push('\n');
    fs::write(&larp::format!("{HOST_KEY}.pub"), line.as_bytes())?;
    Ok(key)
}

// ───────────────────────────── Giriş ─────────────────────────────

/// Dosya kullanıcının (ya da kökün) mü ve başkası yazamıyor mu
fn trusted(path: &str, u: &User) -> bool {
    fs::metadata(path).is_ok_and(|s| (s.uid == u.uid || s.uid == 0) && s.mode & 0o022 == 0)
}

fn key_allowed(u: &User, blob: &[u8]) -> bool {
    let dir = fs::join(&u.home, ".ssh");
    let path = fs::join(&dir, "authorized_keys");
    if ![&u.home, &dir, &path].iter().all(|p| trusted(p, u)) {
        return false;
    }
    fs::read_to_string(&path).is_ok_and(|t| t.lines().filter_map(keys::parse_public).any(|k| k.0 == blob))
}

fn password_allowed(name: &str, u: Option<&User>, pw: &str) -> bool {
    let Some(u) = u else {
        // Olmayan kullanıcı da aynı süreyi alsın
        users::verify_password("$larp$5000$00$00", pw);
        return false;
    };
    let good = users::check_password(name, pw);
    good && u.uid != 0 && !pw.is_empty() && pw != "larp" && pw != name
}

fn allowed(name: &str, u: Option<&User>, proof: &Proof) -> bool {
    match (proof, u) {
        (Proof::Password(p), _) => password_allowed(name, u, p),
        (Proof::Offer(k) | Proof::Key(k), Some(u)) => key_allowed(u, k),
        _ => false,
    }
}

// ───────────────────────────── Bağlantı ─────────────────────────────

/// Bir oturum kanalı ve içinde çalışan komut
struct Channel {
    id: u32,
    size: Option<(usize, usize)>,
    term: String,
    env: Vec<(String, String)>,
    pid: u64,
    /// Komutun girdisi (terminalde ana uç), çıktısı, hata çıktısı
    input: Option<Rc<File>>,
    output: Option<Rc<File>>,
    error: Option<Rc<File>>,
    pty: bool,
    eof: bool,
    pending: Vec<u8>,
}

fn serve() -> i32 {
    let stream = TcpStream::from_fd(0);
    let Ok(key) = host_key() else { return 1 };
    let mut link = Link::new(Transport::server(sshnet::random, larp::vec![key]), true, "");
    let peer = larp::env::var("SSH_CLIENT").unwrap_or_default();
    let mut user: Option<User> = None;
    let mut chans: Vec<Channel> = Vec::new();
    let mut tries = 0;
    let start = time::uptime_ms();
    let mut buf = [0u8; 32768];
    loop {
        loop {
            let i = match link.next() {
                Ok(Some(i)) => i,
                Ok(None) => break,
                Err(e) => {
                    if !matches!(e, Error::Disconnected(..)) {
                        link.t.disconnect(2, "protocol error");
                        let _ = stream.write_all(&link.t.out);
                    }
                    hang_up(&mut chans);
                    return 1;
                }
            };
            match i {
                Item::Login { user: name, proof } => {
                    // Kullanıcı ilk istekten sonra değişemez
                    let u = users::user_by_name(&name);
                    if allowed(&name, u.as_ref(), &proof) {
                        if !matches!(proof, Proof::Offer(_)) {
                            dil!(println!("sshd: {name} bağlandı ({peer})" => "sshd: {name} logged in ({peer})"));
                            io::flush();
                            user = u;
                        }
                        link.accept();
                        continue;
                    }
                    if matches!(proof, Proof::Password(_) | Proof::Key(_)) {
                        dil!(println!("sshd: {} için başarısız giriş ({peer})" => "sshd: failed login for {} ({peer})", name.escape_debug()));
                        io::flush();
                        time::sleep_ms(1000);
                    }
                    if !matches!(proof, Proof::None) {
                        tries += 1;
                    }
                    if tries > MAX_TRIES * 2 || matches!(proof, Proof::Password(_)) && tries >= MAX_TRIES {
                        link.t.disconnect(14, "too many authentication failures");
                        let _ = stream.write_all(&link.t.out);
                        return 1;
                    }
                    link.reject("publickey,password");
                }
                Item::Opened(id) => {
                    chans.push(Channel { id, size: None, term: String::new(), env: Vec::new(), pid: 0, input: None, output: None, error: None, pty: false, eof: false, pending: Vec::new() })
                }
                Item::Request { id, kind, reply, body } => {
                    let ok = match (chans.iter_mut().find(|c| c.id == id), &user) {
                        (Some(c), Some(u)) => request(c, u, &kind, &body, &peer),
                        _ => false,
                    };
                    if reply {
                        link.answer(id, ok);
                    }
                }
                Item::Data(id, d) => {
                    if let Some(c) = chans.iter_mut().find(|c| c.id == id) {
                        c.pending.extend_from_slice(&d);
                    }
                }
                Item::Eof(id) => {
                    if let Some(c) = chans.iter_mut().find(|c| c.id == id) {
                        c.eof = true;
                    }
                }
                Item::Closed(id) => {
                    if let Some(k) = chans.iter().position(|c| c.id == id) {
                        hang_up(&mut chans.drain(k..=k).collect());
                    }
                }
                _ => {}
            }
        }
        // Komutların girdisi: borunun alabildiği kadar
        for c in &mut chans {
            feed(c);
        }
        let mut waiting = 0;
        for i in (0..chans.len()).rev() {
            let c = &mut chans[i];
            if c.pid == 0 || c.output.is_some() || c.error.is_some() {
                continue;
            }
            // Çıktı bitti: çıkış kodunu bildir
            match process::wait_flags(c.pid, larp::abi::signal::WNOHANG) {
                Ok(None) => waiting += 1,
                r => {
                    match r {
                        Ok(Some((_, st))) if st.signal().is_some() => {
                            let name = larp::abi::signal::name(st.signal().unwrap());
                            let mut p = Vec::new();
                            p.put_bytes(name.trim_start_matches("SIG").as_bytes());
                            p.push(0);
                            p.put_bytes(b"");
                            p.put_bytes(b"");
                            link.ask(c.id, "exit-signal", false, &p);
                        }
                        r => {
                            let code = match r {
                                Ok(Some((_, process::WaitStatus::Exited(c)))) => c as u32 & 255,
                                _ => 255,
                            };
                            link.ask(c.id, "exit-status", false, &code.to_be_bytes());
                        }
                    }
                    link.close(c.id);
                    chans.remove(i);
                }
            }
        }
        while !link.t.out.is_empty() {
            match stream.try_write(&link.t.out) {
                Ok(n) => drop(link.t.out.drain(..n)),
                Err(e) if e.code() == larp::abi::errno::EAGAIN => break,
                Err(_) => {
                    hang_up(&mut chans);
                    return 0;
                }
            }
        }
        let mut fds = larp::vec![PollFd { fd: 0, events: POLL_IN | if link.t.out.is_empty() { 0 } else { larp::abi::POLL_OUT }, revents: 0 }];
        for c in &chans {
            let room = link.backlog(c.id) < 256 * 1024;
            for f in [&c.output, &c.error] {
                fds.push(PollFd { fd: f.as_ref().filter(|_| room).map_or(-1, |f| f.fd() as i32), events: POLL_IN, revents: 0 });
            }
            if !c.pending.is_empty() {
                waiting += 1;
            }
        }
        let timeout = if waiting > 0 {
            Some(10)
        } else if user.is_none() {
            let left = (start + LOGIN_MS).saturating_sub(time::uptime_ms());
            if left == 0 {
                return 1;
            }
            Some(left)
        } else {
            None
        };
        io::poll(&mut fds, timeout);
        if fds[0].revents & (POLL_IN | POLL_HUP) != 0 {
            match stream.read(&mut buf) {
                Ok(n) if n > 0 => link.t.feed(&buf[..n]),
                _ => {
                    hang_up(&mut chans);
                    return 0;
                }
            }
        }
        for (c, f) in chans.iter_mut().zip(fds[1..].chunks(2)) {
            for (k, f) in f.iter().enumerate() {
                let from = if k == 0 { &mut c.output } else { &mut c.error };
                if f.revents & (POLL_IN | POLL_HUP) == 0 {
                    continue;
                }
                match from.as_ref().map(|f| f.read(&mut buf)) {
                    Some(Ok(n)) if n > 0 => {
                        if k == 0 { link.write(c.id, &buf[..n]) } else { link.write_extra(c.id, &buf[..n]) }
                    }
                    _ => *from = None,
                }
            }
        }
    }
}

/// Bekleyen girdiyi komuta aktarır.
fn feed(c: &mut Channel) {
    while let Some(f) = c.input.as_ref().filter(|_| !c.pending.is_empty()) {
        let mut p = [PollFd { fd: f.fd() as i32, events: larp::abi::POLL_OUT, revents: 0 }];
        io::poll(&mut p, Some(0));
        if p[0].revents & POLL_HUP != 0 && !c.pty {
            c.pending.clear();
            c.input = None;
            return;
        }
        if p[0].revents & larp::abi::POLL_OUT == 0 {
            return;
        }
        // Çekirdek 4 KiB'lık yazmanın beklemeyeceğine söz verir
        let n = c.pending.len().min(4096);
        if f.write_all(&c.pending[..n]).is_err() {
            c.pending.clear();
            c.input = None;
            return;
        }
        c.pending.drain(..n);
    }
    if c.eof && c.pending.is_empty() && !c.pty {
        c.input = None;
    }
}

/// Bağlantı koptu: çalışan komutlar SIGHUP alır.
fn hang_up(chans: &mut Vec<Channel>) {
    for c in chans.drain(..) {
        if c.pid != 0 {
            let _ = process::signal_group(c.pid, larp::abi::signal::SIGHUP);
        }
    }
}

fn request(c: &mut Channel, u: &User, kind: &str, body: &[u8], peer: &str) -> bool {
    let mut r = Reader(body);
    (|| {
        match kind {
            "pty-req" if c.pid == 0 => {
                c.term = r.text()?;
                c.size = Some((r.u32()?.clamp(1, 1000) as usize, r.u32()?.clamp(1, 1000) as usize));
            }
            "window-change" => {
                let s = (r.u32()?.clamp(1, 1000) as usize, r.u32()?.clamp(1, 1000) as usize);
                tty::set_size(c.input.as_ref().filter(|_| c.pty)?.fd(), s.0, s.1).ok()?;
            }
            // Yalnızca zararsız değişkenler
            "env" if c.pid == 0 => {
                let (k, v) = (r.text()?, r.text()?);
                (k == "LANG" || k.starts_with("LC_")).then_some(())?;
                c.env.push((k, v));
            }
            "shell" if c.pid == 0 => start(c, u, None, peer)?,
            "exec" if c.pid == 0 => start(c, u, Some(&r.text()?), peer)?,
            "subsystem" if c.pid == 0 && r.bytes()? == b"sftp" => start(c, u, Some("/bin/sftp-server"), peer)?,
            "signal" => {
                let name = larp::format!("SIG{}", r.text()?);
                let sig = (1..32).find(|s| larp::abi::signal::name(*s) == name)?;
                process::signal_group(c.pid, sig).ok()?;
            }
            _ => return None,
        }
        Some(())
    })()
    .is_some()
}

/// Komutu ya da kabuğu kullanıcının kimliğiyle başlatır (kökten `su` parola sormaz).
fn start(c: &mut Channel, u: &User, cmd: Option<&str>, peer: &str) -> Option<()> {
    let mut p = Command::new("/bin/su");
    p.arg("-").arg(&u.name).env_clear().env("PATH", "/bin").env("SSH_CLIENT", peer).new_group().reset_signals();
    if let Some(cmd) = cmd {
        p.arg("-c").arg(cmd);
    }
    for (k, v) in &c.env {
        p.env(k, v);
    }
    if let Some((w, h)) = c.size {
        let (master, slave) = tty::openpty().ok()?;
        tty::set_size(master.fd(), w, h).ok()?;
        p.env("TERM", &c.term).fd(0, slave.fd()).fd(1, slave.fd()).fd(2, slave.fd()).foreground();
        c.pid = p.spawn().ok()?.pid;
        // Aynı uçtan hem okunur hem yazılır
        let master = Rc::new(master);
        c.output = Some(master.clone());
        c.input = Some(master);
        c.pty = true;
    } else {
        let (ir, iw) = fs::pipe().ok()?;
        let (or, ow) = fs::pipe().ok()?;
        let (er, ew) = fs::pipe().ok()?;
        p.fd(0, ir.fd()).fd(1, ow.fd()).fd(2, ew.fd());
        c.pid = p.spawn().ok()?.pid;
        (c.input, c.output, c.error) = (Some(Rc::new(iw)), Some(Rc::new(or)), Some(Rc::new(er)));
    }
    Some(())
}
