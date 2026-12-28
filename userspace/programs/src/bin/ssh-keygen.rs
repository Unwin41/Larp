//! /bin/ssh-keygen — SSH anahtarı üretir, parmak izini gösterir.

#![no_std]
#![no_main]

use larp::ssh::keys::{self, KeyError, Private};
use larp::sshnet;
use larp::{String, cli, dil, fs, io, print, println, system, tty, users};

larp::main!(main);

fn main() -> i32 {
    let a = cli::parse("fNCt");
    if a.help_requested() {
        cli::usage(dil!(
            "ssh-keygen [-f DOSYA] [-N PAROLA] [-C AÇIKLAMA]   yeni Ed25519 anahtarı
       ssh-keygen -l [-f DOSYA]                          parmak izini göster
       ssh-keygen -y [-f DOSYA]                          açık anahtarı yaz",
            "ssh-keygen [-f FILE] [-N PASSPHRASE] [-C COMMENT]   new Ed25519 key
       ssh-keygen -l [-f FILE]                             show the fingerprint
       ssh-keygen -y [-f FILE]                             print the public key"
        ));
        return 0;
    }
    if a.value('t').is_some_and(|t| t != "ed25519") {
        cli::fail(dil!("yalnızca ed25519 anahtarı üretilebilir", "only ed25519 keys can be generated"));
    }
    let path = a.value('f').map(String::from).unwrap_or_else(|| fs::join(&sshnet::dir(), "id_ed25519"));
    if a.has('l') {
        return fingerprint(&path);
    }
    if a.has('y') {
        let text = read(&path);
        let mut key = Private::parse(&text, None);
        if matches!(key, Err(KeyError::Locked)) {
            let p = tty::read_password(dil!("Anahtarın parolası: ", "Passphrase: ")).unwrap_or_default();
            key = Private::parse(&text, Some(&p));
        }
        match key {
            Ok(k) => println!("{}", k.public_line()),
            Err(KeyError::WrongPassphrase) => cli::fail(dil!("parola yanlış", "wrong passphrase")),
            Err(_) => cli::fail(dil!(larp::format!("{path}: okunabilir bir anahtar değil" => "{path}: not a readable key"))),
        }
        return 0;
    }
    if fs::exists(&path) {
        dil!(print!("{path} zaten var; üzerine yazılsın mı? (evet/hayır) " => "{path} already exists; overwrite? (yes/no) "));
        io::flush();
        if !io::read_line().is_some_and(|l| cli::is_yes(&l)) {
            return 1;
        }
    }
    let pass = match a.value('N') {
        Some(p) => String::from(p),
        None => {
            let p = tty::read_password(dil!("Anahtarın parolası (boş: parolasız): ", "Passphrase (empty: none): ")).unwrap_or_default();
            if !p.is_empty() && tty::read_password(dil!("Yeniden: ", "Again: ")).as_deref() != Some(p.as_str()) {
                cli::fail(dil!("parolalar aynı değil", "the passphrases differ"));
            }
            p
        }
    };
    let host = fs::read_to_string("/etc/hostname").map(|h| String::from(h.trim())).unwrap_or_else(|_| system::cstr(b"larp").into());
    let comment = a.value('C').map(String::from).unwrap_or_else(|| larp::format!("{}@{host}", users::current_user_name()));
    let (mut seed, mut salt, mut check) = ([0; 32], [0; 16], [0; 4]);
    for b in [&mut seed[..], &mut salt, &mut check] {
        sshnet::random(b);
    }
    let key = Private::ed25519(seed, &comment);
    let text = key.write((!pass.is_empty()).then_some((&pass, salt)), u32::from_le_bytes(check)).unwrap();
    let public = larp::format!("{path}.pub");
    let mut line = key.public_line();
    line.push('\n');
    let made = if a.value('f').is_none() { sshnet::make_dir().map(|_| ()) } else { Ok(()) };
    if let Err(e) = made.and_then(|_| users::write_private(&path, text.as_bytes())).and_then(|_| fs::write(&public, line.as_bytes())) {
        cli::fail(larp::format!("{path}: {e}"));
    }
    dil!(println!("Gizli anahtar: {path}\nAçık anahtar:  {public}\nParmak izi:    {}" => "Private key: {path}\nPublic key:  {public}\nFingerprint: {}", keys::fingerprint(&key.blob)));
    0
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| cli::fail(larp::format!("{path}: {e}")))
}

fn fingerprint(path: &str) -> i32 {
    let text = read(path);
    let mut any = false;
    let mut show = |blob: &[u8], comment: &str| {
        let kind = keys::kind(blob);
        let short = kind.trim_start_matches("ssh-").split('-').next().unwrap_or("").to_uppercase();
        println!("{} {} {comment} ({short})", keys::bits(blob), keys::fingerprint(blob));
        any = true;
    };
    match Private::public_of(&text) {
        Some(b) => show(&b, path),
        None => text.lines().filter_map(keys::parse_public).for_each(|(b, c)| show(&b, &c)),
    }
    if !any {
        cli::fail(dil!(larp::format!("{path}: okunabilir bir anahtar değil" => "{path}: not a readable key")));
    }
    0
}
