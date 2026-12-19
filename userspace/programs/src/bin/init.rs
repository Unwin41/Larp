//! /bin/init — ilk kullanıcı süreci.
//!
//! Karşılama mesajını gösterir, oturum açma programını (/bin/login) başlatır,
//! oturum kapanırsa yeniden açar ve sahipsiz kalan süreçleri toplar. login
//! yoksa doğrudan bir kabuk açılır.

#![no_std]
#![no_main]

use larp::process::{self, Command};
use larp::{eprintln, fs, println, time, tty};

larp::main!(main);

const SHELLS: [&str; 3] = ["/bin/login", "/bin/lsh", "/bin/minish"];

fn main() -> i32 {
    if process::getpid() != 1 {
        eprintln!("init: yalnızca sistem tarafından (pid 1) başlatılabilir");
        return 1;
    }
    banner();
    // /etc/ag'deki elle ağ ayarları (DHCP'den önce uygulanırsa DHCP yanıtı yok sayılır)
    if fs::exists("/etc/ag") && fs::exists("/bin/ifconfig") {
        let _ = Command::new("/bin/ifconfig").arg("--acilis").status();
    }
    // Saati ağdan eşitle (arka planda; ağ gelmezse sessizce vazgeçer).
    if fs::exists("/bin/ntp") {
        let _ = Command::new("/bin/ntp").arg("--acilis").new_group().spawn();
    }

    loop {
        let Some(shell) = SHELLS.iter().find(|s| fs::exists(s)) else {
            eprintln!("init: kabuk bulunamadı ({})", SHELLS.join(", "));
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
                eprintln!("init: {shell} başlatılamadı: {e}");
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
                        println!("\n\x1b[90moturum kapandı\x1b[0m");
                    } else {
                        println!(
                            "\n\x1b[33minit: kabuk sonlandı (kod {code}), yeniden başlatılıyor...\x1b[0m"
                        );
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
        println!(
            " \x1b[1mLarp {}\x1b[0m · {} işlemci · {} bellek",
            larp::system::cstr(&i.kernel_version),
            i.cpu_count,
            larp::system::Bytes(i.total_memory)
        );
    }
    println!(
        " \x1b[90m{}, {}\x1b[0m",
        time::DateTime::now(),
        time::DateTime::now().weekday_name()
    );
    println!();
    if let Ok(motd) = fs::read_to_string("/etc/motd") {
        println!("{}", motd.trim_end());
        println!();
    }
}
