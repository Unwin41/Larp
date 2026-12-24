//! /bin/stress — çekirdeği zorlayan dayanıklılık testi.
//!
//! Kayan nokta durumu, süreç fırtınası, borular, büyük bellek ayırma, TCP/UDP yerel döngü
//! aktarımları; sonunda boş bellek açılıştaki düzeye dönmüş mü (sızıntı) bakılır.

#![no_std]
#![no_main]

use larp::fs::{self, File};
use larp::net::{TcpListener, UdpSocket};
use larp::process::Command;
use larp::{Vec, cli, println, system, time};

extern crate alloc;

larp::main!(main);

static mut QUIET: bool = false;
static mut FAILED: u32 = 0;

fn report(name: &str, ok: bool, detail: &str) {
    if !ok {
        unsafe { FAILED += 1 };
    }
    if unsafe { QUIET } && ok {
        return;
    }
    let tag = if ok { "\x1b[32m[ OK ]\x1b[0m" } else { "\x1b[31m[HATA]\x1b[0m" };
    println!("  {tag} {name} {detail}");
}

fn free_mem() -> u64 {
    // Dosya önbelleği istenince bırakılır: boş sayılır.
    system::info().map(|s| s.free_memory + s.cache_memory).unwrap_or(0)
}

/// Kısa ömürlü süreçleri dalgalar halinde başlatır.
fn spawn_storm(total: usize, batch: usize) -> bool {
    let null = match File::open_with("/dev/null", larp::abi::open::WRITE) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let mut done = 0;
    while done < total {
        let mut kids = Vec::new();
        for _ in 0..batch.min(total - done) {
            match Command::new("/bin/echo").arg("x").fd(1, null.fd()).fd(2, null.fd()).spawn() {
                Ok(c) => kids.push(c),
                Err(_) => return false,
            }
        }
        for c in kids {
            if c.wait() != Ok(0) {
                return false;
            }
        }
        done += batch;
    }
    true
}

/// 1 MiB veriyi bir borudan `wc -c`'ye gönderir.
fn pipe_test() -> bool {
    let Ok((r_in, w_in)) = fs::pipe() else { return false };
    let Ok((r_out, w_out)) = fs::pipe() else { return false };
    let Ok(child) = Command::new("/bin/wc").arg("-c").fd(0, r_in.fd()).fd(1, w_out.fd()).spawn() else {
        return false;
    };
    drop(r_in);
    drop(w_out);
    let chunk = [0x5Au8; 4096];
    for _ in 0..256 {
        if w_in.write_all(&chunk).is_err() {
            return false;
        }
    }
    drop(w_in);
    let out = r_out.read_to_end().unwrap_or_default();
    let _ = child.wait();
    core::str::from_utf8(&out).map(|s| s.trim().starts_with("1048576")).unwrap_or(false)
}

fn memory_test() -> bool {
    for round in 0..4u8 {
        let n = 16 * 1024 * 1024;
        let mut v: Vec<u8> = Vec::with_capacity(n);
        v.resize(n, round);
        // Her sayfaya dokun ve doğrula.
        for i in (0..n).step_by(4096) {
            v[i] = v[i].wrapping_add(1);
        }
        if (0..n).step_by(4096).any(|i| v[i] != round.wrapping_add(1)) {
            return false;
        }
    }
    true
}

/// `stress --bellek N`: N MiB ayırıp desenle doldurur ve iki kez doğrular
/// (bellekten büyükse sayfalar takasa gidip geri gelmelidir).
fn big_memory(mb: usize) -> i32 {
    const WORDS: usize = 1024 * 1024 / 8;
    let pat = |c: usize, w: usize| ((c as u64) << 32 | w as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut chunks: Vec<Vec<u64>> = Vec::new();
    for c in 0..mb {
        let mut v: Vec<u64> = Vec::with_capacity(WORDS);
        for w in 0..WORDS {
            v.push(pat(c, w));
        }
        chunks.push(v);
    }
    for pass in 0..2 {
        // İkinci geçiş ters sırada: en eski (takasa gitmiş) sayfalar en son.
        let order: Vec<usize> = if pass == 0 { (0..mb).collect() } else { (0..mb).rev().collect() };
        for c in order {
            for (w, &x) in chunks[c].iter().enumerate() {
                if x != pat(c, w) {
                    println!("bellek bozuk: {c}. MiB, {w}. sözcük");
                    return 1;
                }
            }
        }
    }
    println!("bellek doğrulandı: {mb} MiB");
    0
}

/// `nc` istemcisi 4 MiB'lık dosyayı TCP ile bu sürece gönderir.
fn tcp_test() -> (bool, u64) {
    let size = 4 * 1024 * 1024usize;
    let path = "/tmp/stres.bin";
    {
        let Ok(f) = File::create(path) else { return (false, 0) };
        let mut block = [0u8; 4096];
        for i in 0..size / 4096 {
            for (j, b) in block.iter_mut().enumerate() {
                *b = (i * 31 + j) as u8;
            }
            if f.write_all(&block).is_err() {
                return (false, 0);
            }
        }
    }
    let port = 9300;
    let Ok(l) = TcpListener::bind(port) else { return (false, 0) };
    let Ok(input) = File::open(path) else { return (false, 0) };
    let null = File::open_with("/dev/null", larp::abi::open::WRITE).ok();
    let mut cmd = Command::new("/bin/nc");
    cmd.args(["127.0.0.1", "9300"]).fd(0, input.fd());
    if let Some(n) = &null {
        cmd.fd(1, n.fd()).fd(2, n.fd());
    }
    let Ok(child) = cmd.spawn() else { return (false, 0) };
    let start = time::monotonic_ns();
    let Ok((s, _)) = l.accept() else { return (false, 0) };
    let mut got = 0usize;
    let mut ok = true;
    let mut buf = [0u8; 8192];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                for (k, &b) in buf[..n].iter().enumerate() {
                    let pos = got + k;
                    if b != ((pos / 4096) * 31 + pos % 4096) as u8 {
                        ok = false;
                    }
                }
                got += n;
            }
            Err(_) => {
                ok = false;
                break;
            }
        }
    }
    drop(s);
    let _ = child.wait();
    let _ = fs::remove(path);
    let ms = ((time::monotonic_ns() - start) / 1_000_000).max(1);
    (ok && got == size, got as u64 * 1000 / ms / 1024)
}

fn udp_test() -> bool {
    let (Ok(a), Ok(b)) = (UdpSocket::bind(9400), UdpSocket::bind(9401)) else { return false };
    let mut buf = [0u8; 2048];
    for i in 0..200u32 {
        let msg = i.to_le_bytes();
        if a.send_to(&msg, [127, 0, 0, 1], 9401).is_err() {
            return false;
        }
        match b.recv_from(&mut buf, Some(1000)) {
            Ok((4, from)) if buf[..4] == msg && from.port == 9400 => {}
            _ => return false,
        }
    }
    true
}

/// Kayan nokta yazmaçları bağlam değişiminde korunuyor mu: her süreç farklı
/// bir artışla uzun bir toplama yapar; sonuç tam olarak beklenen olmalıdır.
fn fpu_spin(k: u64) -> bool {
    let step = core::hint::black_box(k as f64 * 0.25 + 0.5);
    let step2 = core::hint::black_box(step * 2.0);
    let n = core::hint::black_box(3_000_000u64);
    let (mut a, mut b, mut c) = (0.0f64, 0.0f64, 1.0f32);
    for i in 0..n {
        a += step;
        b += step2;
        if i % 1024 == 0 {
            c = core::hint::black_box(c * 1.0);
        }
    }
    a == n as f64 * step && b == 2.0 * a && c == 1.0
}

fn fpu_test() -> bool {
    let null = match File::open_with("/dev/null", larp::abi::open::WRITE) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let mut kids = Vec::new();
    for k in 0..6u64 {
        match Command::new("/bin/stress")
            .arg("--fpu")
            .arg(&larp::format!("{k}"))
            .fd(1, null.fd())
            .spawn()
        {
            Ok(c) => kids.push(c),
            Err(_) => return false,
        }
    }
    let mine = fpu_spin(9);
    kids.into_iter().all(|c| c.wait() == Ok(0)) && mine
}

/// İş parçacıkları: ortak sayaç (Mutex), üretici/tüketici (Condvar),
/// join sonuçları, ayrık iş parçacıkları ve FPU'nun iş parçacıkları arasında
/// korunması.
fn thread_test() -> bool {
    use larp::sync::{Condvar, Mutex};
    use larp::thread;
    use alloc::sync::Arc;
    use alloc::collections::VecDeque;

    // 1) 8 iş parçacığı × 20000 artış
    let counter = Arc::new(Mutex::new(0u64));
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let c = counter.clone();
            thread::spawn(move || {
                for _ in 0..20000 {
                    *c.lock() += 1;
                }
            })
        })
        .collect();
    for h in hs {
        h.join();
    }
    if *counter.lock() != 160000 {
        println!("  sayaç: {}", *counter.lock());
        return false;
    }

    // 2) join sonuçları + iş parçacığı başına FPU
    let hs: Vec<_> = (0..6u64).map(|k| thread::spawn(move || (k, fpu_spin(k + 20)))).collect();
    let mine = fpu_spin(3);
    for (i, h) in hs.into_iter().enumerate() {
        let (k, ok) = h.join();
        if k != i as u64 || !ok {
            println!("  iş parçacığı {i}: k={k} fpu={ok}");
            return false;
        }
    }
    if !mine {
        return false;
    }

    // 3) üretici / tüketici
    struct Q {
        items: Mutex<(VecDeque<u32>, bool)>,
        cv: Condvar,
    }
    let q = Arc::new(Q { items: Mutex::new((VecDeque::new(), false)), cv: Condvar::new() });
    let consumers: Vec<_> = (0..3)
        .map(|_| {
            let q = q.clone();
            thread::spawn(move || {
                let mut sum = 0u64;
                loop {
                    let mut g = q.cv.wait_while(q.items.lock(), |(v, done)| v.is_empty() && !*done);
                    match g.0.pop_front() {
                        Some(x) => sum += x as u64,
                        None => return sum,
                    }
                }
            })
        })
        .collect();
    for i in 1..=5000u32 {
        q.items.lock().0.push_back(i);
        q.cv.notify_one();
    }
    q.items.lock().1 = true;
    q.cv.notify_all();
    let total: u64 = consumers.into_iter().map(|h| h.join()).sum();
    if total != 5000 * 5001 / 2 {
        println!("  tüketici toplamı: {total}");
        return false;
    }

    // 4) ayrık iş parçacıkları: tutamak bırakılır, iş yine de biter
    let done = Arc::new(Mutex::new(0u32));
    for _ in 0..16 {
        let d = done.clone();
        drop(thread::spawn(move || {
            *d.lock() += 1;
        }));
    }
    let t0 = time::monotonic_ns();
    while *done.lock() != 16 {
        if time::monotonic_ns() - t0 > 5_000_000_000 {
            return false;
        }
        thread::yield_now();
    }

    // 5) çok sayıda kısa iş parçacığı (yığın ve çekirdek kaynakları geri verilmeli)
    for _ in 0..10 {
        let hs: Vec<_> = (0..20u32).map(|i| thread::spawn(move || i * 2)).collect();
        let s: u32 = hs.into_iter().map(|h| h.join()).sum();
        if s != 380 {
            return false;
        }
    }

    // 6) iş parçacıkları dönerken süreç çıkarsa hepsi temizlenmeli
    let null = match File::open_with("/dev/null", larp::abi::open::WRITE) {
        Ok(f) => f,
        Err(_) => return false,
    };
    for _ in 0..5 {
        match Command::new("/bin/stress").arg("--terk").fd(1, null.fd()).spawn() {
            Ok(c) => {
                if c.wait() != Ok(7) {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    true
}

/// Öncelikler: işlemci sayısının iki katı kadar yüksek (nice -5) ve düşük
/// (nice 19) öncelikli iş parçacığı aynı anda döner. Yüksek öncelikliler
/// belirgin biçimde daha çok iş yapmalı, düşükler de hiç aç kalmamalı.
fn priority_test() -> (bool, larp::String) {
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use larp::thread;
    let n = thread::available_parallelism() * 2;
    let stop = Arc::new(AtomicBool::new(false));
    let go = Arc::new(AtomicBool::new(false));
    let mut hs = Vec::new();
    for i in 0..2 * n {
        let (stop, go) = (stop.clone(), go.clone());
        let nice = if i % 2 == 0 { -5 } else { 19 };
        hs.push((nice, thread::spawn(move || {
            let _ = thread::set_priority(0, nice);
            while !go.load(Ordering::Acquire) {
                thread::yield_now();
            }
            let count = AtomicU64::new(0);
            while !stop.load(Ordering::Relaxed) {
                for _ in 0..1000 {
                    core::hint::black_box(&count).fetch_add(1, Ordering::Relaxed);
                }
            }
            count.load(Ordering::Relaxed)
        })));
    }
    // Ana iş parçacığı en yüksek öncelikte olmalı ki durdurmayı zamanında yapsın.
    let _ = thread::set_priority(0, -20);
    go.store(true, Ordering::Release);
    time::sleep_ms(1500);
    stop.store(true, Ordering::Release);
    let (mut hi, mut lo, mut lo_min) = (0u64, 0u64, u64::MAX);
    let mut counts = larp::String::new();
    for (nice, h) in hs {
        let c = h.join();
        counts.push_str(&larp::format!(" {}:{}k", nice, c / 1000));
        if nice < 0 {
            hi += c;
        } else {
            lo += c;
            lo_min = lo_min.min(c);
        }
    }
    let _ = thread::set_priority(0, 0);
    let ratio = hi as f64 / (lo.max(1)) as f64;
    let ok = ratio > 4.0 && lo_min > 0;
    (ok, if ok { larp::format!("yüksek/düşük = {ratio:.1}") } else { larp::format!("yüksek/düşük = {ratio:.1};{counts}") })
}

/// `stress --terk`: dönen iş parçacıkları bırakıp çıkar.
fn abandon() -> i32 {
    for _ in 0..4 {
        drop(larp::thread::spawn(|| {
            let mut x = 0u64;
            loop {
                x = core::hint::black_box(x + 1);
            }
        }));
    }
    let h = larp::thread::spawn(|| loop {
        larp::thread::sleep_ms(5);
    });
    core::mem::forget(h);
    time::sleep_ms(30);
    7
}

/// Testleri çalıştıran alt süreç (`stress --isci`).
fn worker(only: Option<&str>) -> i32 {
    let want = |name: &str| only.is_none_or(|o| o.split(',').any(|x| x == name));
    if want("fpu") {
        report("kayan nokta: 7 süreç aynı anda", fpu_test(), "");
    }
    if want("thread") {
        let t = time::monotonic_ns();
        report("iş parçacıkları (mutex, condvar, join, ayrık, terk)", thread_test(), &larp::format!("{} ms", (time::monotonic_ns() - t) / 1_000_000));
    }
    if want("oncelik") {
        let (ok, d) = priority_test();
        report("öncelikler (nice -5 / 19)", ok, &d);
    }
    if want("surec") {
        let t = time::monotonic_ns();
        report("200 süreç (10'arlı dalgalar)", spawn_storm(200, 10), &larp::format!("{} ms", (time::monotonic_ns() - t) / 1_000_000));
    }
    if want("boru") {
        for i in 0..3 {
            report(&larp::format!("boru 1 MiB #{}", i + 1), pipe_test(), "");
        }
    }
    if want("bellek") {
        report("bellek 4 × 16 MiB", memory_test(), "");
    }
    if want("tcp") {
        let (ok, kbps) = tcp_test();
        report("TCP 4 MiB yerel döngü", ok, &larp::format!("{kbps} KB/s"));
    }
    if want("udp") {
        report("UDP 200 datagram", udp_test(), "");
    }
    unsafe { FAILED as i32 }
}

fn main() -> i32 {
    let args = cli::parse("rt");
    if args.help_requested() {
        cli::usage("stress [-q] [-v] [-r TUR] [-t TESTLER]\n  Süreç, boru, bellek ve ağ dayanıklılık testleri; sonunda bellek sızıntısı denetimi.\n  -q  yalnızca hataları ve özeti yaz\n  -v  her turdan sonra bellek durumunu yaz\n  -r  tur sayısı (varsayılan 1)\n  -t  yalnızca bu testler (virgülle): fpu,thread,oncelik,surec,boru,bellek,tcp,udp");
        return 0;
    }
    unsafe { QUIET = args.has('q') };
    if args.has_long("fpu") {
        let k = args.free.first().and_then(|s| s.parse().ok()).unwrap_or(1);
        return if fpu_spin(k) { 0 } else { 1 };
    }
    if args.has_long("bellek") {
        let mb = args.free.first().and_then(|s| s.parse().ok()).unwrap_or(64usize);
        return big_memory(mb);
    }
    if args.has_long("terk") {
        return abandon();
    }
    if args.has_long("isci") {
        return worker(args.value('t'));
    }
    println!("\x1b[1mLarp stres testi\x1b[0m");
    let rounds = args.num('r', 1).max(1);
    // Isınma: ilk kullanımda ayrılan önbellekler ölçümü bozmasın.
    let _ = spawn_storm(4, 4);
    let _ = pipe_test();
    let hs: Vec<_> = (0..32u32).map(|i| larp::thread::spawn(move || { time::sleep_ms(50); i })).collect();
    hs.into_iter().for_each(|h| {
        h.join();
    });
    time::sleep_ms(200);
    let before = free_mem();
    for r in 0..rounds {
        if rounds > 1 && !unsafe { QUIET } {
            println!("tur {}/{rounds}", r + 1);
        }
        let mut cmd = Command::new("/bin/stress");
        cmd.arg("--isci");
        if let Some(t) = args.value('t') {
            cmd.arg("-t");
            cmd.arg(t);
        }
        if unsafe { QUIET } {
            cmd.arg("-q");
        }
        match cmd.spawn().and_then(|c| c.wait()) {
            Ok(0) => {}
            Ok(n) => unsafe { FAILED += n as u32 },
            Err(_) => unsafe { FAILED += 1 },
        }
        if args.has('v') {
            let i = system::info().unwrap_or_default();
            println!("  tur {}: boş {} KiB, çekirdek yığını {} KiB, {} süreç, {} görev", r + 1, i.free_memory / 1024, i.heap_used / 1024, i.process_count, i.thread_count);
        }
    }
    // Kapanan bağlantıların ve süreçlerin belleği geri verilsin.
    time::sleep_ms(500);
    let after = free_mem();
    let leak = before.saturating_sub(after);
    report("bellek sızıntısı", leak < 1024 * 1024, &larp::format!("(fark {} KiB)", leak / 1024));

    let failed = unsafe { FAILED };
    if failed == 0 {
        println!("stres testi başarılı");
        0
    } else {
        println!("stres testi: {failed} hata");
        1
    }
}
