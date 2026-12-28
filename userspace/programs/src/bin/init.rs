//! /bin/init — ilk kullanıcı süreci.
//!
//! Karşılama mesajını gösterir, oturum açma programını (/bin/login) başlatır,
//! oturum kapanırsa yeniden açar ve sahipsiz kalan süreçleri toplar. login
//! yoksa doğrudan bir kabuk açılır.

#![no_std]
#![no_main]

use larp::dil;
use larp::process::{self, Command};
use larp::{eprintln, fs, println, time, tty};

larp::main!(main);

const SHELLS: [&str; 3] = ["/bin/login", "/bin/lsh", "/bin/minish"];

fn main() -> i32 {
    if process::getpid() != 1 {
        dil!(eprintln!("init: yalnızca sistem tarafından (pid 1) başlatılabilir" => "init: can only be started by the system (pid 1)"));
        return 1;
    }
    language();
    banner();
    // /etc/ag'deki elle ağ ayarları (DHCP yanıtı sonradan gelirse yok sayılır)
    if fs::exists("/etc/ag") && fs::exists("/bin/ifconfig") {
        let _ = Command::new("/bin/ifconfig").arg("--acilis").status();
    }
    // Uzaktan bağlantı sunucusu (`sshd -a` ile istendiyse)
    if let Ok(port) = fs::read_to_string("/etc/ssh/acilista") {
        let _ = Command::new("/bin/sshd").arg("-b").arg("-p").arg(port.trim()).spawn();
    }
    // Saati ağdan eşitle (arka planda; ağ yoksa sessizce vazgeçer).
    if fs::exists("/bin/ntp") {
        let _ = Command::new("/bin/ntp").arg("-a").spawn();
    }

    loop {
        let Some(shell) = SHELLS.iter().find(|s| fs::exists(s)) else {
            dil!(eprintln!("init: kabuk bulunamadı ({})" => "init: no shell found ({})", SHELLS.join(", ")));
            loop {
                // Yalnızca sahipsiz süreçleri topla.
                if process::wait(0).is_err() {
                    time::sleep_ms(1000);
                }
            }
        };
        let child = match Command::new(shell).spawn() {
            Ok(c) => c,
            Err(e) => {
                dil!(eprintln!("init: {shell} başlatılamadı: {e}" => "init: could not start {shell}: {e}"));
                time::sleep_ms(2000);
                continue;
            }
        };
        tty::set_foreground(child.pid);
        // Kabuk bitene kadar tüm alt süreçleri (sahipsizler dahil) topla.
        loop {
            match process::wait(0) {
                Ok((pid, code)) if pid == child.pid => {
                    if shell.ends_with("login") {
                        dil!(println!("\n\x1b[90moturum kapandı\x1b[0m" => "\n\x1b[90msession closed\x1b[0m"));
                    } else {
                        dil!(println!(
                            "\n\x1b[33minit: kabuk sonlandı (kod {code}), yeniden başlatılıyor...\x1b[0m" => "\n\x1b[33minit: the shell exited (code {code}), restarting...\x1b[0m"
                        ));
                    }
                    break;
                }
                Ok(_) => {}
                Err(_) => {
                    time::sleep_ms(100);
                }
            }
        }
        time::sleep_ms(300);
    }
}

/// Açılış menüsünden dil seçildiyse (`dil=en`) kalıcı yapar. İngilizcede klavye
/// de ABD düzeniyle başlar; Ayarlar ve `keymap` ile değiştirilebilir.
fn language() {
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    if let Some(l) = cmdline.split_whitespace().find_map(|w| w.strip_prefix("dil="))
        && matches!(l, "tr" | "en")
    {
        let _ = fs::write(larp::system::LANGUAGE_FILE, larp::format!("{l}\n").as_bytes());
        larp::system::load_language();
    }
    if dil::en() {
        let _ = tty::set_keyboard_layout_global(1);
    }
}

fn banner() {
    let info = larp::system::info().ok();
    println!();
    println!("\x1b[1;36m  _\x1b[0m");
    println!("\x1b[1;36m | |    __ _ _ __ _ __\x1b[0m");
    println!("\x1b[1;36m | |   / _` | '__| '_ \\\x1b[0m");
    println!("\x1b[1;36m | |__| (_| | |  | |_) |\x1b[0m");
    println!("\x1b[1;36m |_____\\__,_|_|  | .__/\x1b[0m");
    println!("\x1b[1;36m                 |_|\x1b[0m");
    if let Some(i) = info {
        dil!(println!(
            " \x1b[1mLarp {}\x1b[0m · {} işlemci · {} bellek" => " \x1b[1mLarp {}\x1b[0m · {} processors · {} memory",
            larp::system::cstr(&i.kernel_version),
            i.cpu_count,
            larp::system::Bytes(i.total_memory)
        ));
    }
    println!(
        " \x1b[90m{}, {}\x1b[0m",
        time::DateTime::now(),
        time::DateTime::now().weekday_name()
    );
    println!();
    if let Ok(motd) = fs::read_to_string(&larp::system::localized("/etc/motd")) {
        println!("{}", motd.trim_end());
        println!();
    }
}
