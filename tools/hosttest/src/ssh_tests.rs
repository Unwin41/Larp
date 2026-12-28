//! SSH: imzalar, anahtar dosyaları, kendi sunucumuzla ve (varsa) OpenSSH ile konuşma.

use std::io::{Read, Write};
use std::process::{Command, Stdio};

use crate::crypto::{bcrypt, ed25519, sha2::Hash, sha2::Sha512};
use crate::ssh::keys::{self, KeyError, Private};
use crate::ssh::link::{Item, Link, Proof, pty_request, text};
use crate::ssh::transport::{CIPHERS, Error, Transport};
use crate::ssh::wire::{Reader, base64, unbase64};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn random(b: &mut [u8]) {
    std::fs::File::open("/dev/urandom").unwrap().read_exact(b).unwrap();
}

#[test]
fn ed25519_rfc8032() {
    for (seed, public, msg, sig) in [
        ("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60", "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a", "", "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"),
        ("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb", "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c", "72", "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00"),
        ("c5aa8df43f9f837bedb7442f31dcb7b166d38535076f094b85ce3a2e0b4458f7", "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025", "af82", "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a"),
    ] {
        let seed: [u8; 32] = unhex(seed).try_into().unwrap();
        let key = ed25519::public_key(&seed);
        assert_eq!(key.to_vec(), unhex(public));
        let mut msg = unhex(msg);
        let s = ed25519::sign(&seed, &msg);
        assert_eq!(s.to_vec(), unhex(sig));
        assert!(ed25519::verify(&key, &msg, &s));
        msg.push(1);
        assert!(!ed25519::verify(&key, &msg, &s));
        let mut bad = s;
        bad[40] ^= 1;
        assert!(!ed25519::verify(&key, &unhex(""), &bad));
    }
    // S'ye mertebe eklenmiş imza (malleability) reddedilir
    let seed = [7; 32];
    let mut s = ed25519::sign(&seed, b"x");
    let l = unhex("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010");
    let mut c = 0;
    for i in 0..32 {
        c += s[32 + i] as u32 + l[i] as u32;
        s[32 + i] = c as u8;
        c >>= 8;
    }
    assert!(!ed25519::verify(&ed25519::public_key(&seed), b"x", &s));
    assert_eq!(Sha512::digest(b"").len(), 64);
}

#[test]
fn bcrypt_pbkdf() {
    // OpenBSD'nin regress örnekleri
    assert_eq!(bcrypt::pbkdf(b"password", b"salt", 4, 32), unhex("5bbf0cc293587f1c3635555c27796598d47e579071bf427e9d8fbe842aba34d9"));
    assert_eq!(bcrypt::pbkdf(b"password", b"salt", 8, 64), unhex("e1367ec5151a33faac4cc1c144cd23fa15d5548493ecc99b9b5d9c0d3b27bec76227ea66088b849b20ab7aa478010246e74bba51723fefa9f9474d6508845e8d"));
}

#[test]
fn encodings() {
    for n in 0..40 {
        let d: Vec<u8> = (0..n).map(|i: u8| i.wrapping_mul(37)).collect();
        assert_eq!(unbase64(&base64(&d)).unwrap(), d);
    }
    assert_eq!(base64(b"ab"), "YWI=");
    let k = Private::ed25519([3; 32], "deneme@larp");
    let line = k.public_line();
    assert_eq!(keys::parse_public(&line), Some((k.blob.clone(), "deneme@larp".into())));
    assert_eq!(keys::parse_public(&format!("command=\"echo a b\",no-pty {line}")).unwrap().0, k.blob);
    assert_eq!(keys::parse_public("# not"), None);
    for pass in [None, Some(("gizli", [9u8; 16]))] {
        let t = k.write(pass, 77).unwrap();
        assert_eq!(Private::parse(&t, Some("gizli")).unwrap().blob, k.blob);
        if pass.is_some() {
            assert_eq!(Private::parse(&t, None).err(), Some(KeyError::Locked));
            assert_eq!(Private::parse(&t, Some("yanlis")).err(), Some(KeyError::WrongPassphrase));
        }
    }
}

/// İki ucu bellekte konuşturur; sunucu gelen veriyi büyük harfle geri yollar.
fn talk(cipher: &'static str, mac: Option<&'static str>, rekey: u64) -> (Vec<u8>, usize) {
    let host = Private::ed25519([1; 32], "");
    let user = Private::ed25519([2; 32], "");
    let mut st = Transport::server(random, vec![host.clone()]);
    st.ciphers = vec![cipher];
    st.rekey_bytes = rekey;
    let mut ct = Transport::client(random);
    if let Some(m) = mac {
        ct.macs = vec![m];
    }
    let mut s = Link::new(st, true, "");
    let mut c = Link::new(ct, false, "ada");
    let (mut got, mut steps, mut chan, mut done) = (Vec::new(), 0, 0, false);
    let text_in: Vec<u8> = (0..300_000u32).map(|i| b'a' + (i % 26) as u8).collect();
    for _ in 0..100_000 {
        let a = std::mem::take(&mut c.t.out);
        s.t.feed(&a);
        while let Some(i) = s.next().unwrap() {
            match i {
                Item::Login { user: u, proof } => match proof {
                    Proof::Offer(k) | Proof::Key(k) if u == "ada" && k == user.blob => s.accept(),
                    _ => s.reject("publickey"),
                },
                Item::Data(id, d) => s.write(id, &d.to_ascii_uppercase()),
                Item::Eof(id) => {
                    s.ask(id, "exit-status", false, &[0, 0, 0, 5]);
                    s.close(id);
                }
                Item::Request { id, reply: true, .. } => s.answer(id, true),
                _ => {}
            }
        }
        // Parça parça gelen veri de çözülmeli
        let b = std::mem::take(&mut s.t.out);
        for p in b.chunks(1000) {
            c.t.feed(p);
            while let Some(i) = c.next().unwrap() {
                steps += 1;
                match i {
                    Item::HostKey(k) => assert_eq!(k, host.blob),
                    Item::Ready => c.try_none(),
                    Item::Denied(m, _) => {
                        assert_eq!(m, ["publickey"]);
                        c.offer_key(&user.blob);
                    }
                    Item::KeyOk => assert!(c.try_key(&user)),
                    Item::Welcome => chan = c.open_session(),
                    Item::Opened(id) => {
                        c.ask(id, "exec", true, &text("cat"));
                        c.write(id, &text_in);
                        c.finish(id);
                    }
                    Item::Data(_, d) => got.extend(d),
                    Item::Request { kind, body, .. } => assert_eq!((kind.as_str(), Reader(&body).u32()), ("exit-status", Some(5))),
                    Item::Closed(id) => {
                        assert_eq!(id, chan);
                        done = true;
                    }
                    _ => {}
                }
            }
        }
        if done {
            break;
        }
    }
    assert!(done);
    assert_eq!(got, text_in.to_ascii_uppercase());
    (got, steps)
}

#[test]
fn both_ends() {
    for c in CIPHERS {
        talk(c, None, 1 << 30);
    }
    for m in ["hmac-sha2-512-etm@openssh.com", "hmac-sha2-256", "hmac-sha2-512"] {
        talk("aes256-ctr", Some(m), 1 << 30);
    }
    // Akış sürerken anahtar yenileme
    talk("chacha20-poly1305@openssh.com", None, 50_000);
    talk("aes128-ctr", Some("hmac-sha2-256"), 50_000);
}

#[test]
fn tampering() {
    let mut s = Transport::server(random, vec![Private::ed25519([1; 32], "")]);
    let mut c = Transport::client(random);
    for _ in 0..6 {
        let a = std::mem::take(&mut c.out);
        s.feed(&a);
        while s.next().unwrap().is_some() {}
        let mut b = std::mem::take(&mut s.out);
        // Yanıttaki imzanın bir baytı bozulursa istemci durmalı
        if let Some(n) = b.windows(15).position(|w| w == b"ssh-ed25519\0\0\0\x40") {
            b[n + 20] ^= 1;
        }
        c.feed(&b);
        loop {
            match c.next() {
                Ok(None) => break,
                Err(e) => return assert_eq!(e, Error::Integrity),
                _ => {}
            }
        }
    }
    panic!("bozuk imza kabul edildi");
}

/// Kök olmayan sshd yalnızca kendi kullanıcısını kabul eder
fn whoami() -> String {
    String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap().trim().into()
}

struct Sshd {
    dir: std::path::PathBuf,
    port: u16,
    child: std::process::Child,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn keygen(args: &[&str]) {
    assert!(Command::new("ssh-keygen").args(args).stdout(Stdio::null()).status().unwrap().success());
}

/// Gerçek OpenSSH sunucusu; kurulu değilse None
fn sshd(name: &str, host_type: &str, extra: &str) -> Option<Sshd> {
    if !std::path::Path::new("/usr/sbin/sshd").exists() {
        return None;
    }
    let _ = std::fs::create_dir_all("/run/sshd");
    let dir = std::env::temp_dir().join(format!("larp-ssh-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.display();
    keygen(&["-q", "-t", host_type, "-N", "", "-f", &format!("{d}/host")]);
    for (t, p) in [("ed25519", ""), ("rsa", ""), ("ecdsa", ""), ("ed25519", "parola")] {
        let f = format!("{d}/{t}{}", if p.is_empty() { "" } else { "-kilitli" });
        keygen(&["-q", "-t", t, "-N", p, "-f", &f]);
    }
    let all: String = ["ed25519", "rsa", "ecdsa", "ed25519-kilitli"].iter().map(|k| std::fs::read_to_string(dir.join(format!("{k}.pub"))).unwrap()).collect();
    std::fs::write(dir.join("auth"), all).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    std::fs::write(dir.join("conf"), format!("ListenAddress 127.0.0.1\nPort {port}\nHostKey {d}/host\nAuthorizedKeysFile {d}/auth\nStrictModes no\nPidFile none\nUsePAM no\nPermitRootLogin yes\n{extra}\n")).unwrap();
    let child = Command::new("/usr/sbin/sshd").args(["-D", "-e", "-f", &format!("{d}/conf")]).stderr(Stdio::null()).spawn().unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return Some(Sshd { dir, port, child });
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("sshd açılmadı");
}

fn run(d: &Sshd, key: &Private, cmd: &str, stdin: &[u8], pty: bool, set: impl Fn(&mut Transport)) -> (Vec<u8>, Vec<u8>, u32) {
    let mut sock = std::net::TcpStream::connect(("127.0.0.1", d.port)).unwrap();
    sock.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let mut t = Transport::client(random);
    set(&mut t);
    let mut l = Link::new(t, false, &whoami());
    let (mut out, mut err, mut code) = (Vec::new(), Vec::new(), 999);
    let mut buf = vec![0; 65536];
    loop {
        while let Some(i) = l.next().unwrap() {
            match i {
                Item::Ready => l.offer_key(&key.blob),
                Item::KeyOk => assert!(l.try_key(key)),
                Item::Denied(m, _) => panic!("reddedildi: {m:?}"),
                Item::Welcome => _ = l.open_session(),
                Item::Opened(id) => {
                    if pty {
                        l.ask(id, "pty-req", true, &pty_request("xterm", 123, 45));
                    }
                    l.ask(id, "exec", true, &text(cmd));
                    l.write(id, stdin);
                    l.finish(id);
                }
                Item::Answer(_, ok) => assert!(ok),
                Item::Data(_, d) => out.extend(d),
                Item::Extra(_, d) => err.extend(d),
                Item::Request { kind, body, .. } if kind == "exit-status" => code = Reader(&body).u32().unwrap(),
                Item::Closed(_) => return (out, err, code),
                _ => {}
            }
        }
        sock.write_all(&std::mem::take(&mut l.t.out)).unwrap();
        let n = sock.read(&mut buf).unwrap();
        assert!(n > 0, "bağlantı kapandı");
        l.t.feed(&buf[..n]);
    }
}

#[test]
fn openssh_server() {
    let Some(d) = sshd("sunucu", "ed25519", "Ciphers +aes128-ctr\nRekeyLimit 200K") else { return };
    let key = |n: &str| Private::parse(&std::fs::read_to_string(d.dir.join(n)).unwrap(), Some("parola")).unwrap();
    for k in ["ed25519", "rsa", "ecdsa", "ed25519-kilitli"] {
        let (o, e, c) = run(&d, &key(k), "echo merhaba; echo hata >&2; exit 7", b"", false, |_| {});
        assert_eq!((o.as_slice(), e.as_slice(), c), (&b"merhaba\n"[..], &b"hata\n"[..], 7), "{k}");
    }
    let data: Vec<u8> = (0..700_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8).collect();
    let k = key("ed25519");
    for c in CIPHERS {
        let (o, _, code) = run(&d, &k, "cat", &data, false, |t| t.ciphers = vec![c]);
        assert!(o == data && code == 0, "{c}");
    }
    for m in ["hmac-sha2-512-etm@openssh.com", "hmac-sha2-256", "hmac-sha2-512"] {
        let (o, _, _) = run(&d, &k, "cat", &data, false, |t| (t.ciphers, t.macs) = (vec!["aes256-ctr"], vec![m]));
        assert!(o == data, "{m}");
    }
    for x in ["ecdh-sha2-nistp256", "ecdh-sha2-nistp384"] {
        run(&d, &k, "true", b"", false, |t| t.kex = vec![x]);
    }
    let (o, _, _) = run(&d, &k, "stty size; echo $TERM", b"", true, |_| {});
    assert_eq!(String::from_utf8_lossy(&o).replace('\r', ""), "45 123\nxterm\n");
}

#[test]
fn openssh_host_keys() {
    for t in ["rsa", "ecdsa"] {
        let Some(d) = sshd(t, t, "") else { return };
        let k = Private::parse(&std::fs::read_to_string(d.dir.join("ed25519")).unwrap(), None).unwrap();
        assert_eq!(run(&d, &k, "exit 3", b"", false, |_| {}).2, 3);
    }
}

/// OpenSSH istemcisi bizim sunucuya bağlanır.
#[test]
fn openssh_client() {
    if Command::new("ssh").arg("-V").stderr(Stdio::null()).status().is_err() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("larp-ssh-istemci-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let user = Private::ed25519([5; 32], "ada");
    // Kendi yazdığımız parolalı anahtarı OpenSSH de açabilmeli
    let f = dir.join("kilitli");
    std::fs::write(&f, user.write(Some(("gizli", [4; 16])), 1).unwrap()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
    keygen(&["-p", "-P", "gizli", "-N", "", "-f", f.to_str().unwrap()]);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let blob = user.blob.clone();
    let server = std::thread::spawn(move || {
        for _ in 0..CIPHERS.len() {
            let (mut sock, _) = listener.accept().unwrap();
            let mut l = Link::new(Transport::server(random, vec![Private::ed25519([1; 32], "")]), true, "");
            l.t.rekey_bytes = 300_000;
            let mut buf = vec![0; 65536];
            'conn: loop {
                loop {
                    match l.next() {
                        Ok(None) => break,
                        Err(Error::Disconnected(..)) => break 'conn,
                        Err(e) => panic!("{e:?}"),
                        Ok(Some(i)) => match i {
                            Item::Login { proof: Proof::Offer(k) | Proof::Key(k), .. } if k == blob => l.accept(),
                            Item::Login { .. } => l.reject("publickey"),
                            Item::Data(id, d) => l.write(id, &d),
                            Item::Eof(id) => {
                                l.ask(id, "exit-status", false, &[0, 0, 0, 9]);
                                l.close(id);
                            }
                            Item::Request { id, reply: true, .. } => l.answer(id, true),
                            _ => {}
                        },
                    }
                }
                if sock.write_all(&std::mem::take(&mut l.t.out)).is_err() {
                    break;
                }
                match sock.read(&mut buf) {
                    Ok(n) if n > 0 => l.t.feed(&buf[..n]),
                    _ => break,
                }
            }
        }
    });
    let data: Vec<u8> = (0..900_000u32).map(|i| (i * 31 >> 5) as u8).collect();
    for c in CIPHERS {
        let mut p = Command::new("ssh")
            .args(["-F", "none", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes"])
            .args(["-c", c, "-p", &port.to_string(), "-i", f.to_str().unwrap(), "ada@127.0.0.1", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut i = p.stdin.take().unwrap();
        let d = data.clone();
        let w = std::thread::spawn(move || i.write_all(&d).unwrap());
        let o = p.wait_with_output().unwrap();
        w.join().unwrap();
        assert!(o.stdout == data && o.status.code() == Some(9), "{c}: {:?}", o.status);
    }
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
