//! /bin/systest — sistem çağrılarını sınayan test programı.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;

use larp::fs::{self, File};
use larp::mem;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use larp::process::{self, Command, WaitStatus};
use larp::signal::{self, Handler};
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
    random_tests();
    wait_tests();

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
    check("kill (SIGKILL → 137)", c.wait().ok() == Some(137));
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

    // SHA-256 test vektörleri (FIPS 180-4)
    check(
        "sha256(\"abc\")",
        larp::crypto::hex(&larp::crypto::sha256(b"abc")) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    );
    check(
        "sha256(1 milyon 'a')",
        {
            let mut h = larp::crypto::Sha256::new();
            let block = [b'a'; 1000];
            for _ in 0..1000 {
                h.update(&block);
            }
            larp::crypto::hex(&h.finalize()) == "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        },
    );
    let hp = larp::users::hash_password("deneme").unwrap_or_default();
    check(
        "parola özeti doğrulama",
        larp::users::verify_password(&hp, "deneme") && !larp::users::verify_password(&hp, "Deneme"),
    );

    signal_tests();
    exec_tests();
    mem_tests();
    uaccess_tests();
    aslr_tests();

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

/// /dev/random: üretecin kendisi ana makinede sınanır (tools/hosttest); burada
/// çekirdekteki bağlantısı.
fn random_tests() {
    let mut a = [0u8; 16];
    let f = File::open_with("/dev/random", fs::flags::READ | fs::flags::WRITE);
    check("/dev/random", f.as_ref().is_ok_and(|f| f.read(&mut a) == Ok(16)) && a != [0; 16]);

    // Eski üreteç (xorshift64*) tek çıktıdan bütün sonrakileri ele veriyordu:
    // durumu geri hesapla, bir sonraki çıktıyı kestirmeyi dene.
    let word = |i: usize| u64::from_le_bytes(a[i..i + 8].try_into().unwrap());
    let mut inv = 1u64;
    for _ in 0..6 {
        inv = inv.wrapping_mul(2u64.wrapping_sub(inv.wrapping_mul(0x2545_F491_4F6C_DD1D)));
    }
    let mut s = word(0).wrapping_mul(inv);
    s ^= s >> 12;
    s ^= s << 25;
    s ^= s >> 27;
    check("/dev/random: çıktı sonrakini ele vermiyor", s.wrapping_mul(0x2545_F491_4F6C_DD1D) != word(8));

    // Tek okumanın sınırından uzun istek: her yer dolmalı, bitler dengeli olmalı.
    let mut big = alloc::vec![0u8; 300_001];
    let filled = larp::crypto::random_bytes(&mut big);
    let ones: u32 = big.iter().map(|b| b.count_ones()).sum();
    let tail_ok = big[300_001 - 32..].iter().any(|&b| b != 0);
    // Beklenen 1 200 004, standart sapma ~775
    check("/dev/random: 300 KB okuma", filled && tail_ok && ones.abs_diff(1_200_004) < 8_000);

    check("/dev/random: yazma", f.is_ok_and(|f| f.write(&[0; 5000]) == Ok(5000)));

    // İki işlemcide aynı anda okuyanlar aynı çıktıyı almamalı.
    let kids: Vec<_> = (0..4)
        .filter_map(|_| {
            let (r, w) = fs::pipe().ok()?;
            let c = Command::new("/bin/systest").arg("child").arg("rastgele").fd(1, w.fd()).spawn().ok()?;
            Some((r, c))
        })
        .collect();
    let mut words: Vec<[u8; 16]> = Vec::new();
    for (r, c) in kids {
        let out = r.read_to_end().unwrap_or_default();
        let _ = c.wait();
        words.extend(out.chunks_exact(16).map(|w| <[u8; 16]>::try_from(w).unwrap()));
    }
    let n = words.len();
    words.sort_unstable();
    words.dedup();
    check("/dev/random: eşzamanlı okuyanlar farklı", n == 4 * 2000 && words.len() == n);
}

/// /proc/zamanlayici'daki (görev, bekleme kaydı, uyuyan kaydı) sayıları
fn sched_counts() -> (usize, usize, usize) {
    let s = fs::read_to_string("/proc/zamanlayici").unwrap_or_default();
    let line = s.lines().find(|l| l.starts_with("görev: ")).unwrap_or("");
    let mut n = line.split(|c: char| !c.is_ascii_digit()).filter_map(|w| w.parse().ok());
    (n.next().unwrap_or(0), n.next().unwrap_or(usize::MAX), n.next().unwrap_or(usize::MAX))
}

/// Olay istemeden (hiç hazır olmaz) süresi dolana dek yoklar.
fn poll_nothing(fd: usize, ms: u64) -> usize {
    let mut p = [larp::abi::PollFd { fd: fd as i32, events: 0, revents: 0 }];
    io::poll(&mut p, Some(ms))
}

/// Zaman aşımı, sinyal ya da sonlandırma ile biten beklemeler kuyrukta kayıt
/// bırakmamalı: kayıt, biten görevin 64 KiB yığınını da canlı tutar.
fn wait_tests() {
    // Kayıtlar bekleyen görev sayısını aşamaz (görev başına en çok bir tane).
    let bounded = || {
        let (tasks, waits, sleeps) = sched_counts();
        tasks > 0 && waits <= tasks && sleeps <= tasks
    };
    let Ok(f) = File::open("/dev/random") else { return check("bekleme: /dev/random", false) };
    let idle = (0..300).all(|_| poll_nothing(f.fd(), 1) == 0);
    check("bekleme: süresi dolan 300 poll kayıt bırakmaz", idle && bounded());

    let free = || system::info().map_or(0, |i| i.free_memory);
    let run = |mode: &str, n: usize, kill: bool| {
        for _ in 0..n / 10 {
            let kids: Vec<_> = (0..10).filter_map(|_| child(mode).spawn().ok()).collect();
            if kill {
                time::sleep_ms(20);
            }
            for c in kids {
                if kill {
                    let _ = c.kill();
                }
                let _ = c.wait();
            }
        }
    };
    // İlk tur önbellekleri doldurur; sızıntı olsaydı sonraki 200 süreç en az
    // 12,8 MiB yığını geri vermezdi.
    for (name, mode, kill) in [
        ("bekleme: poll edip biten süreçler belleği geri verir", "poll-kisa", false),
        ("bekleme: poll sırasında öldürülenler belleği geri verir", "poll-uzun", true),
        ("bekleme: uykuda öldürülenler belleği geri verir", "sleep", true),
    ] {
        run(mode, 20, kill);
        let before = free();
        run(mode, 200, kill);
        time::sleep_ms(50);
        let lost = before.saturating_sub(free());
        check(name, lost < 4 * 1024 * 1024 && bounded());
    }
}

/// Üreteç hazır değilken /dev/random (test.py bunu entropisiz bir makinede
/// çalıştırır; olağan açılışta üreteç zaten hazırdır).
fn not_ready_tests() -> i32 {
    use larp::abi::{POLL_IN, POLL_OUT, PollFd, errno};
    let mut b = [0u8; 16];
    let nb = File::open_with("/dev/random", fs::flags::READ | fs::flags::NONBLOCK).unwrap();
    check("hazır değil: beklemesiz okuma EAGAIN", nb.read(&mut b).err().map(|e| e.0) == Some(errno::EAGAIN));
    let mut p = [PollFd { fd: nb.fd() as i32, events: POLL_IN, revents: 0 }];
    let t0 = time::monotonic_ns();
    let n = io::poll(&mut p, Some(100));
    check("hazır değil: poll süresi dolar", n == 0 && time::monotonic_ns() - t0 >= 100_000_000);
    p[0].events = POLL_IN | POLL_OUT;
    check("hazır değil: yazılabilir", io::poll(&mut p, Some(0)) == 1 && p[0].revents == POLL_OUT);

    let f = File::open("/dev/random").unwrap();
    let _ = signal::set_action(signal::SIGALRM, Handler::Func(on_alrm), 0, 0);
    signal::alarm(50);
    check("hazır değil: sinyal okumayı keser (EINTR)", f.read(&mut b).err().map(|e| e.0) == Some(errno::EINTR));
    let c = child("rastgele-oku").spawn().unwrap();
    time::sleep_ms(50);
    let _ = c.kill();
    check("hazır değil: bekleyen okuyucu öldürülebilir", c.wait().ok() == Some(137));
    check("hazır değil: okumalar veri vermedi", b == [0; 16]);
    let (tasks, waits, _) = sched_counts();
    check("hazır değil: bekleme kaydı kalmadı", waits <= tasks);
    unsafe { FAILED as i32 }
}

fn child_mode(what: &str) -> i32 {
    match what {
        "hazir-degil" => not_ready_tests(),
        "poll-kisa" => File::open("/dev/random").map_or(1, |f| poll_nothing(f.fd(), 1) as i32),
        "poll-uzun" => File::open("/dev/random").map_or(1, |f| poll_nothing(f.fd(), 60_000) as i32),
        "rastgele-oku" => {
            let mut b = [0u8; 16];
            let ok = larp::crypto::random_bytes(&mut b);
            println!("okundu: {}", larp::crypto::hex(&b));
            !ok as i32
        }
        // Çok sayıda kısa okuma: üretecin kilidine olabildiğince sık girilsin.
        "rastgele" => {
            let mut out = Vec::new();
            for _ in 0..2000 {
                let mut b = [0u8; 16];
                if !larp::crypto::random_bytes(&mut b) {
                    return 1;
                }
                out.extend_from_slice(&b);
            }
            io::write_all(1, &out).is_err() as i32
        }
        "boru" => {
            println!("alt surec: boru");
            42
        }
        "adres" => {
            let local = 0u8;
            let heap = alloc::vec![0u8; 64];
            println!(
                "{:x} {:x} {:x} {:x}",
                main as *const () as usize,
                &local as *const u8 as usize,
                heap.as_ptr() as usize,
                RELOC_TABLE[1] as *const () as usize
            );
            0
        }
        "yigin-tasmasi" => {
            let mut buf = [0u8; 4096];
            recurse(0, &mut buf) as i32
        }
        "crash" => {
            unsafe { core::ptr::write_volatile(0xdead_0000 as *mut u8, 1) };
            0
        }
        "sleep" => {
            time::sleep_ms(10_000);
            0
        }
        "segv-handler" => {
            let _ = signal::set_handler(signal::SIGSEGV, Handler::Func(segv_handler));
            unsafe { core::ptr::write_volatile(0xdead_0000 as *mut u8, 1) };
            1
        }
        "sigpipe" => {
            let (r, w) = fs::pipe().unwrap();
            drop(r);
            let _ = w.write(b"x");
            2
        }
        "late-write" => {
            time::sleep_ms(150);
            let _ = io::write_all(1, "geç".as_bytes());
            0
        }
        "fpu" => fpu_child(),
        "exec" => {
            let me = alloc::format!("{}", process::getpid());
            let e = Command::new("/bin/systest").arg("child").arg("env").env("B", "2").env("OLDPID", &me).exec();
            eprintln!("exec: {e}");
            3
        }
        "exec-thread" => {
            // Diğer iş parçacığı exec ile sonlandırılmalı.
            let _t = larp::thread::spawn(|| loop {
                time::sleep_ms(1000);
            });
            time::sleep_ms(20);
            let me = alloc::format!("{}", process::getpid());
            let e = Command::new("/bin/systest").arg("child").arg("env").env("B", "2").env("OLDPID", &me).exec();
            eprintln!("exec: {e}");
            3
        }
        "shm-child" => {
            // fd 3: ebeveynin memfd'si; adlı nesne de açılır.
            let f = File::from_fd(3);
            let Ok(mut m) = mem::map_file(&f, 0, 8192, mem::PROT_RW, true) else { return 10 };
            if m.as_slice()[0] != 0x5A {
                return 11;
            }
            m.as_mut_slice()[4096] = 0xA5;
            let Ok(n) = mem::shm_open("systest-shm", false) else { return 12 };
            let Ok(mut m2) = mem::map_file(&n, 0, 4096, mem::PROT_RW, true) else { return 13 };
            m2.as_mut_slice()[..5].copy_from_slice(b"selam");
            0
        }
        "bos-munmap" => {
            // Kod, yığın ve heap'in arasında kalan boş alan (4 GiB .. 64 GiB) ve
            // mmap alanının ötesi (32 TiB .. 96 TiB)
            let ok = larp::sys::munmap(0x1_0000_0000, 0xF_0000_0000).is_ok()
                && larp::sys::munmap(0x2000_0000_0000, 0x4000_0000_0000).is_ok();
            !ok as i32
        }
        "mmap-sonu" => {
            // 64 GiB'lık bölgeler: yer ayrılmaz, yalnızca adres tükenir.
            for _ in 0..2100 {
                match larp::sys::mmap(1 << 36, mem::PROT_RW) {
                    Ok(a) if a + (1 << 36) <= 0x7fff_ffff_f000 => {}
                    Ok(_) => return 1,
                    Err(e) => return (e.0 != larp::abi::errno::ENOMEM) as i32,
                }
            }
            2
        }
        "mprotect" => {
            let Ok(mut m) = mem::map_anon(4096, mem::PROT_RW) else { return 10 };
            m.as_mut_slice()[0] = 1;
            if m.protect(mem::PROT_READ).is_err() {
                return 11;
            }
            unsafe { core::ptr::write_volatile(m.as_ptr(), 2) };
            12
        }
        "env" => {
            let ok = env::var("LARP_TEST").as_deref() == Some("merhaba")
                && env::var("B").as_deref() == Some("2")
                && env::var("OLDPID").and_then(|p| p.parse::<u64>().ok()) == Some(process::getpid())
                && env::var("PATH").is_some()
                && signal::handler(signal::SIGUSR1).is_ok_and(|h| h.is_default());
            if ok { 55 } else { 4 }
        }
        _ => {
            eprintln!("bilinmeyen alt mod");
            1
        }
    }
}

// ───────────────────────────── Sinyaller ─────────────────────────────

static USR1: AtomicU32 = AtomicU32::new(0);
static ALRM: AtomicU32 = AtomicU32::new(0);
static CHLD: AtomicU32 = AtomicU32::new(0);

extern "C" fn on_usr1(_sig: u32, _addr: u64) {
    USR1.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn on_alrm(_sig: u32, _addr: u64) {
    ALRM.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn on_chld(_sig: u32, _addr: u64) {
    CHLD.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn segv_handler(sig: u32, addr: u64) {
    let code = if sig == signal::SIGSEGV && addr == 0xdead_0000 { 77 } else { 5 };
    process::exit(code);
}

fn child(mode: &str) -> Command {
    let mut c = Command::new("/bin/systest");
    c.arg("child").arg(mode);
    c
}

fn signal_tests() {
    // İşleyici ve raise
    let _ = signal::set_handler(signal::SIGUSR1, Handler::Func(on_usr1));
    let _ = signal::raise(signal::SIGUSR1);
    check("sinyal: işleyici çalıştı", USR1.load(Ordering::SeqCst) == 1);

    // Engelleme: bekler, engel kalkınca teslim edilir.
    signal::block(signal::mask_of(signal::SIGUSR1));
    let _ = signal::raise(signal::SIGUSR1);
    let held = USR1.load(Ordering::SeqCst) == 1 && signal::pending() & signal::mask_of(signal::SIGUSR1) != 0;
    signal::unblock(signal::mask_of(signal::SIGUSR1));
    check("sinyal: engelle / bekleyen / teslim", held && USR1.load(Ordering::SeqCst) == 2);

    // Kendine kill
    let _ = process::signal(process::getpid(), signal::SIGUSR1);
    check("sinyal: kill(getpid)", USR1.load(Ordering::SeqCst) == 3);

    // SA_RESTART: alarm boru okumasını keser, okuma kendiliğinden sürer.
    let (r, w) = fs::pipe().unwrap();
    let c = child("late-write").fd(1, w.fd()).fd(2, 2).spawn().unwrap();
    drop(w);
    let _ = signal::set_handler(signal::SIGALRM, Handler::Func(on_alrm));
    signal::alarm(50);
    let mut buf = [0u8; 16];
    let n = r.read(&mut buf);
    let _ = c.wait();
    check(
        "sinyal: alarm + SA_RESTART ile okuma sürer",
        ALRM.load(Ordering::SeqCst) == 1 && n.ok().map(|n| &buf[..n]) == Some("geç".as_bytes()),
    );

    // SA_RESTART olmadan uyku erken biter.
    let _ = signal::set_action(signal::SIGALRM, Handler::Func(on_alrm), 0, 0);
    signal::alarm(50);
    let t0 = time::monotonic_ns();
    let full = time::sleep_ms(1000);
    let dt = (time::monotonic_ns() - t0) / 1_000_000;
    check("sinyal: alarm uykuyu keser (EINTR)", !full && dt < 600 && ALRM.load(Ordering::SeqCst) == 2);
    check("sinyal: alarm iptal", { signal::alarm(5000); signal::alarm(0) > 4000 });

    // SIGCHLD
    let _ = signal::set_handler(signal::SIGCHLD, Handler::Func(on_chld));
    let c = child("boru").fd(1, 1).spawn().unwrap();
    let _ = c.wait();
    check("sinyal: SIGCHLD", CHLD.load(Ordering::SeqCst) >= 1);
    let _ = signal::reset(signal::SIGCHLD);

    // Varsayılan eylemler
    let c = child("sigpipe").spawn().unwrap();
    check("sinyal: kırık boru → SIGPIPE (141)", c.wait().ok() == Some(141));
    let _ = signal::ignore(signal::SIGPIPE);
    let (r, w) = fs::pipe().unwrap();
    drop(r);
    check(
        "sinyal: SIGPIPE yoksayılınca EPIPE",
        w.write(b"x").err().map(|e| e.0) == Some(larp::abi::errno::EPIPE),
    );
    let _ = signal::reset(signal::SIGPIPE);
    let c = child("segv-handler").spawn().unwrap();
    check("sinyal: SIGSEGV işleyicisi adresi alır", c.wait().ok() == Some(77));

    // Durdur / sürdür / sonlandır
    let c = child("sleep").spawn().unwrap();
    let _ = c.signal(signal::SIGSTOP);
    let st = process::wait_flags(c.pid, signal::WUNTRACED).ok().flatten().map(|(_, s)| s);
    check("sinyal: SIGSTOP → durdu (WUNTRACED)", st == Some(WaitStatus::Stopped(signal::SIGSTOP)));
    let _ = c.signal(signal::SIGCONT);
    let _ = c.signal(signal::SIGTERM);
    check("sinyal: SIGCONT + SIGTERM (143)", c.wait().ok() == Some(143));

    // Süreç grupları
    let c = child("sleep").new_group().spawn().unwrap();
    let pg = process::getpgid(c.pid).unwrap_or(0);
    let _ = process::signal_group(c.pid, signal::SIGTERM);
    check("süreç grubu: yeni grup + gruba sinyal", pg == c.pid && c.wait().ok() == Some(143));

    // FPU durumu işleyici boyunca korunur
    let c = child("fpu").spawn().unwrap();
    check("sinyal: işleyici FPU/SSE durumunu bozmaz", c.wait().ok() == Some(0));
}

/// Kayan noktalı döngü; sık alarm işleyicileri yazmaçları bozmaya çalışır.
fn fpu_child() -> i32 {
    static HITS: AtomicU64 = AtomicU64::new(0);
    extern "C" fn junk(_s: u32, _a: u64) {
        // İşleyici kendi kayan nokta hesaplarını yapar (xmm yazmaçlarını kirletir).
        let mut x = core::hint::black_box(1.2345f64);
        for _ in 0..200 {
            x = x * 1.0001 + 0.37;
        }
        core::hint::black_box(x);
        HITS.fetch_add(1, Ordering::SeqCst);
        signal::alarm(2);
    }
    let _ = signal::set_handler(signal::SIGALRM, Handler::Func(junk));
    signal::alarm(2);
    let t0 = time::monotonic_ns();
    let mut rounds = 0u64;
    // En az birkaç işleyici çalışana dek (ya da 3 s)
    while HITS.load(Ordering::SeqCst) < 5 && time::monotonic_ns() - t0 < 3_000_000_000 {
        let mut a = core::hint::black_box(0.0f64);
        let mut b = core::hint::black_box(1.0f64);
        for i in 0..20_000u32 {
            a += 0.5;
            b *= 1.0;
            if i % 4096 == 0 {
                core::hint::black_box(&a);
            }
        }
        if a != 10_000.0 || b != 1.0 {
            eprintln!("fpu: bozuldu a={a} b={b}");
            return 6;
        }
        rounds += 1;
    }
    signal::alarm(0);
    if HITS.load(Ordering::SeqCst) == 0 || rounds == 0 { 7 } else { 0 }
}

fn exec_tests() {
    let c = child("exec").env("LARP_TEST", "merhaba").spawn().unwrap();
    check("exec: pid ve ortam korunur, işleyiciler sıfırlanır", c.wait().ok() == Some(55));
    let c = child("exec-thread").env("LARP_TEST", "merhaba").spawn().unwrap();
    check("exec: çok iş parçacıklı süreç", c.wait().ok() == Some(55));
    let e = Command::new("/bin/yok-boyle-program").exec();
    check("exec: olmayan dosya → ENOENT, süreç sürer", e.0 == larp::abi::errno::ENOENT);
    check("ortam: PATH devralındı", env::var("PATH").is_some());
}

// ───────────────────────────── Bellek eşleme ─────────────────────────────

fn mem_tests() {
    // memfd: ebeveyn yazar, alt süreç okur ve yanıt yazar.
    let ok = (|| -> Option<bool> {
        let f = mem::memfd("systest").ok()?;
        f.set_len(8192).ok()?;
        let mut m = mem::map_file(&f, 0, 8192, mem::PROT_RW, true).ok()?;
        m.as_mut_slice()[0] = 0x5A;
        let named = mem::shm_open("systest-shm", true).ok()?;
        named.set_len(4096).ok()?;
        let c = child("shm-child").fd(0, 0).fd(1, 1).fd(2, 2).fd(3, f.fd()).spawn().ok()?;
        let code = c.wait().ok()?;
        let m2 = mem::map_file(&named, 0, 4096, mem::PROT_READ, true).ok()?;
        // Dosya okuma da aynı içeriği görür.
        let mut b = [0u8; 1];
        f.seek(4096, 0).ok()?;
        f.read(&mut b).ok()?;
        Some(code == 0 && m.as_slice()[4096] == 0xA5 && b[0] == 0xA5 && &m2.as_slice()[..5] == b"selam")
    })();
    check("paylaşılan bellek: memfd + adlı shm, iki süreç", ok == Some(true));
    check("paylaşılan bellek: shm_unlink", mem::shm_unlink("systest-shm").is_ok() && mem::shm_open("systest-shm", false).is_err());

    // Dosyanın özel eşlemesi
    let _ = fs::write("/tmp/eslem.txt", b"merhaba mmap");
    let ok = (|| -> Option<bool> {
        let f = File::open("/tmp/eslem.txt").ok()?;
        let mut m = mem::map_file(&f, 0, 4096, mem::PROT_RW, false).ok()?;
        let same = &m.as_slice()[..12] == b"merhaba mmap" && m.as_slice()[12] == 0;
        m.as_mut_slice()[0] = b'M';
        let file_unchanged = fs::read("/tmp/eslem.txt").ok()? == b"merhaba mmap";
        let shared_refused = mem::map_file(&f, 0, 4096, mem::PROT_READ, true).is_err();
        Some(same && file_unchanged && shared_refused)
    })();
    let _ = fs::remove("/tmp/eslem.txt");
    check("dosya eşleme: özel kopya, dosya değişmez", ok == Some(true));

    let c = child("mprotect").spawn().unwrap();
    check("mprotect: salt okunura yazma → SIGSEGV", c.wait().ok() == Some(139));

    // Çalıştırılabilir bellek: makine kodu yaz, izinleri çevir, çağır.
    let ok = (|| -> Option<bool> {
        let mut m = mem::map_anon(4096, mem::PROT_RW).ok()?;
        // mov eax, 42 ; ret
        m.as_mut_slice()[..6].copy_from_slice(&[0xB8, 42, 0, 0, 0, 0xC3]);
        m.protect(mem::PROT_READ | mem::PROT_EXEC).ok()?;
        let f: extern "C" fn() -> u32 = unsafe { core::mem::transmute(m.as_ptr()) };
        Some(f() == 42)
    })();
    check("mprotect: çalıştırılabilir bellek (JIT)", ok == Some(true));
}

// ───────────────────────── Kernel'e verilen işaretçiler ─────────────────────────

/// Mutlak işaretçiler içeren tablo: yükleyici yeniden konumlandırmalıdır.
static RELOC_TABLE: [fn(&str) -> Command; 2] = [child, child];
static RELOC_STR: &str = "konumdan bağımsız";

fn aslr_tests() {
    let run = || -> Option<[usize; 4]> {
        let (r, w) = fs::pipe().ok()?;
        let c = child("adres").fd(1, w.fd()).fd(2, 2).spawn().ok()?;
        drop(w);
        let out = r.read_to_end().ok()?;
        c.wait().ok()?;
        let text = core::str::from_utf8(&out).ok()?;
        let mut v = [0usize; 4];
        let mut it = text.split_ascii_whitespace();
        for x in &mut v {
            *x = usize::from_str_radix(it.next()?, 16).ok()?;
        }
        Some(v)
    };
    let (a, b) = (run(), run());
    check("ASLR: alt süreç adresleri okundu", a.is_some() && b.is_some());
    let (a, b) = (a.unwrap_or_default(), b.unwrap_or_default());
    check("ASLR: kod adresi rastgele", a[0] != b[0] && a[0] >= 0x10_0000_0000);
    check("ASLR: yığın adresi rastgele", a[1] != b[1]);
    check("ASLR: mmap/heap adresi rastgele", a[2] != b[2]);
    check("ASLR: işlev tablosu yeniden konumlandı", a[3] == a[0] - (main as *const () as usize) + (child as *const () as usize));
    check(
        "ASLR: statik dizgi işaretçisi geçerli",
        RELOC_STR.len() == "konumdan bağımsız".len() && RELOC_STR.starts_with("konum"),
    );
    // Yığın taşması koruma bölgesine çarpar: çekirdek çökmez, süreç SIGSEGV ile ölür.
    let st = child("yigin-tasmasi").fd(1, 1).spawn().ok().and_then(|c| c.wait().ok());
    check("yığın taşması → SIGSEGV", st == Some(139));
}

#[inline(never)]
fn recurse(n: u64, buf: &mut [u8; 4096]) -> u64 {
    if core::hint::black_box(n) == u64::MAX {
        return 0;
    }
    let mut local = [0u8; 4096];
    local[(n % 4096) as usize] = buf[0].wrapping_add(1);
    core::hint::black_box(&mut local);
    recurse(n + 1, &mut local) + local[0] as u64
}

/// Sınır değerler: kullanıcının verdiği adres ve süreler çekirdeği bozmamalı
/// (varsayılan derlemede tamsayı taşması da çekirdek paniğidir).
fn limit_tests() {
    use larp::abi::errno::EINVAL;
    use larp::sys;
    let einval = |r: Result<usize, larp::Error>| r.err().map(|e| e.0) == Some(EINVAL);
    check(
        "sınır: munmap çekirdek belleğine dokunamaz",
        [0xffff_ffff_8000_0000, 0xffff_8000_0000_0000, 0x8000_0000_0000].iter().all(|&a| einval(sys::munmap(a, 4096)))
            && einval(sys::munmap(0x7fff_ffff_f000, 8192)),
    );
    check("sınır: munmap taşan uzunluk → EINVAL", einval(sys::munmap(4096, usize::MAX)) && einval(sys::munmap(4096, usize::MAX - 8191)));
    let t = time::monotonic_ns();
    let c = child("bos-munmap").spawn().ok().and_then(|c| c.wait().ok());
    check("sınır: dev boş aralıkta munmap takılmaz", c == Some(0) && time::monotonic_ns() - t < 2_000_000_000);
    let c = child("mmap-sonu").spawn().ok().and_then(|c| c.wait().ok());
    check("sınır: mmap alanı bitince ENOMEM", c == Some(0));
    let zero = File::open("/dev/zero").unwrap();
    check("sınır: dosya eşlemede taşan konum → hata", mem::map_file(&zero, !0xfff, 8192, mem::PROT_READ, false).is_err());

    // Bitmeyecek kadar uzun süreler; hepsi hemen dönecek durumda çağrılır.
    let long = usize::MAX - 1;
    let mut pf = [larp::abi::PollFd { fd: zero.fd() as i32, events: larp::abi::POLL_IN, revents: 0 }];
    check("sınır: poll'da çok uzun süre", sys::call(sys::nr::POLL, &[pf.as_mut_ptr() as usize, 1, long]).ok() == Some(1));
    let _ = sys::call(sys::nr::ALARM, &[long]);
    check("sınır: alarm'da çok uzun süre", sys::call(sys::nr::ALARM, &[0]).is_ok_and(|left| left > long / 4));
    let ok = (|| -> Option<bool> {
        let u = larp::net::UdpSocket::bind(40123).ok()?;
        u.send_to(b"x", [127, 0, 0, 1], 40123).ok()?;
        let mut b = [0u8; 4];
        Some(u.recv_from(&mut b, Some(long as u64)).ok()?.0 == 1)
    })();
    check("sınır: recvfrom'da çok uzun süre", ok == Some(true));
}

fn uaccess_tests() {
    use larp::sys;
    let efault = |r: Result<usize, larp::Error>| r.err().map(|e| e.0) == Some(larp::abi::errno::EFAULT);
    let devnull = File::open_with("/dev/null", larp::abi::open::WRITE).unwrap();
    check("işaretçi: eşlenmemiş adres → EFAULT", efault(sys::call(sys::nr::WRITE, &[devnull.fd(), 0xdead_0000, 16])));
    check(
        "işaretçi: çekirdek adresi → EFAULT",
        efault(sys::call(sys::nr::READ, &[0, 0xffff_8000_0010_0000, 16])),
    );
    check("işaretçi: taşan uzunluk → EFAULT", efault(sys::call(sys::nr::WRITE, &[devnull.fd(), 0x7fff_ffff_f000, usize::MAX / 2])));
    limit_tests();
    // Bir iş parçacığı yazarken diğeri arabelleği bırakır: çekirdek çökmemeli.
    let mut ok = true;
    for _ in 0..20 {
        let Ok(m) = mem::map_anon(1 << 20, mem::PROT_RW) else { ok = false; break };
        let (ptr, len) = m.leak();
        let addr = ptr as usize;
        let t = larp::thread::spawn(move || {
            time::sleep_ms(1);
            let _ = sys::munmap(addr, len);
        });
        for _ in 0..50 {
            match sys::call(sys::nr::WRITE, &[devnull.fd(), addr, len]) {
                Ok(_) => {}
                Err(e) if e.0 == larp::abi::errno::EFAULT => break,
                Err(_) => ok = false,
            }
        }
        let _ = t.join();
    }
    check("işaretçi: yazma sırasında munmap (yarış) çökertmez", ok);
}
