//! /bin/systest — sistem çağrılarını sınayan test programı.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

use larp::fs::{self, File};
use larp::process::{self, Command};
use larp::{env, eprintln, io, print, println, system, time};

larp::main!(main);

static mut FAILED: u32 = 0;

fn check(name: &str, ok: bool) {
    if ok {
        println!("  \x1b[32m[ OK ]\x1b[0m {name}");
    } else {
        println!("  \x1b[31m[HATA]\x1b[0m {name}");
        unsafe { FAILED += 1 };
    }
}

fn main() -> i32 {
    let args = env::args();
    if args.get(1) == Some(&"child") {
        return child_mode(args.get(2).copied().unwrap_or(""));
    }
    println!(
        "\x1b[1mLarp sistem testi\x1b[0m (pid {})",
        process::getpid()
    );

    // Bellek
    let v: Vec<u64> = (0..100_000).collect();
    check(
        "heap: 100 000 elemanlı vektör",
        v.iter().sum::<u64>() == 4_999_950_000,
    );
    let mut big = alloc::vec![0u8; 4 * 1024 * 1024];
    big[4 * 1024 * 1024 - 1] = 7;
    check("mmap: 4 MiB ayırma", big[4 * 1024 * 1024 - 1] == 7);
    drop(big);
    let mut s = String::new();
    for i in 0..1000 {
        s.push_str(if i % 2 == 0 { "ğ" } else { "ş" });
    }
    check("String büyütme (UTF-8)", s.chars().count() == 1000);

    // Dosya sistemi
    let _ = fs::create_dir("/tmp/test");
    check("mkdir /tmp/test", fs::is_dir("/tmp/test"));
    let text = "Merhaba Larp! Çğıöşü\n".repeat(300);
    check(
        "dosya yazma",
        fs::write("/tmp/test/a.txt", text.as_bytes()).is_ok(),
    );
    check(
        "dosya okuma",
        fs::read_to_string("/tmp/test/a.txt")
            .map(|t| t == text)
            .unwrap_or(false),
    );
    check(
        "stat boyutu",
        fs::metadata("/tmp/test/a.txt")
            .map(|s| s.size as usize == text.len())
            .unwrap_or(false),
    );
    check(
        "ekleme (append)",
        fs::append("/tmp/test/a.txt", b"son").is_ok(),
    );
    let f = File::open("/tmp/test/a.txt").unwrap();
    let _ = f.seek(-3, larp::abi::seek::END);
    let mut tail = [0u8; 3];
    check(
        "seek + read",
        f.read(&mut tail).ok() == Some(3) && &tail == b"son",
    );
    drop(f);
    check(
        "rename",
        fs::rename("/tmp/test/a.txt", "/tmp/test/b.txt").is_ok() && fs::exists("/tmp/test/b.txt"),
    );
    let entries = fs::read_dir("/tmp/test").unwrap_or_default();
    check("readdir", entries.len() == 1 && entries[0].name == "b.txt");
    check(
        "unlink",
        fs::remove("/tmp/test/b.txt").is_ok() && !fs::exists("/tmp/test/b.txt"),
    );
    check("rmdir", fs::remove("/tmp/test").is_ok());
    check(
        "olmayan dosya → ENOENT",
        File::open("/yok").err().map(|e| e.0) == Some(larp::abi::errno::ENOENT),
    );
    check(
        "/proc/version",
        fs::read_to_string("/proc/version")
            .map(|v| v.contains("Larp"))
            .unwrap_or(false),
    );
    let mut rnd = [0u8; 16];
    check(
        "/dev/random",
        File::open("/dev/random")
            .and_then(|f| f.read(&mut rnd))
            .ok()
            == Some(16),
    );

    // Süreçler ve borular
    let (r, w) = fs::pipe().unwrap();
    let child = Command::new("/bin/systest")
        .arg("child")
        .arg("boru")
        .fd(1, w.fd())
        .fd(2, 2)
        .spawn();
    drop(w);
    check("spawn", child.is_ok());
    let out = r.read_to_end().unwrap_or_default();
    check("boru üzerinden çıktı", out == b"alt surec: boru\n");
    check(
        "wait + çıkış kodu",
        child.map(|c| c.wait().ok() == Some(42)).unwrap_or(false),
    );
    let c = Command::new("/bin/systest")
        .arg("child")
        .arg("crash")
        .spawn()
        .unwrap();
    check(
        "bellek hatası yakalandı (kod 139)",
        c.wait().ok() == Some(139),
    );
    let c = Command::new("/bin/systest")
        .arg("child")
        .arg("sleep")
        .spawn()
        .unwrap();
    time::sleep_ms(50);
    let _ = c.kill();
    check("kill", c.wait().ok() == Some(130));
    check(
        "proclist",
        process::list()
            .map(|l| l.iter().any(|p| process::proc_name(p) == "systest"))
            .unwrap_or(false),
    );

    // Zaman
    let t0 = time::monotonic_ns();
    time::sleep_ms(100);
    let dt = (time::monotonic_ns() - t0) / 1_000_000;
    check("sleep 100 ms", (95..200).contains(&dt));
    check("gerçek zaman saati", time::DateTime::now().year >= 2024);
    check(
        "sysinfo",
        system::info()
            .map(|i| i.cpu_count >= 1 && i.free_memory > 0)
            .unwrap_or(false),
    );

    let failed = unsafe { FAILED };
    if failed == 0 {
        println!("\x1b[1;32mTüm testler başarılı.\x1b[0m");
    } else {
        println!("\x1b[1;31m{failed} test başarısız.\x1b[0m");
    }
    print!("");
    io::flush();
    failed as i32
}

fn child_mode(what: &str) -> i32 {
    match what {
        "boru" => {
            println!("alt surec: boru");
            42
        }
        "crash" => {
            unsafe { core::ptr::write_volatile(0xdead_0000 as *mut u8, 1) };
            0
        }
        "sleep" => {
            time::sleep_ms(10_000);
            0
        }
        _ => {
            eprintln!("bilinmeyen alt mod");
            1
        }
    }
}
