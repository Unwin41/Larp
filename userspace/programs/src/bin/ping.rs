//! /bin/ping — ICMP yankı istekleri gönderir.

#![no_std]
#![no_main]

use larp::net::{self, IcmpSocket, fmt_ip};
use larp::{cli, println, time};

larp::main!(main);

fn main() -> i32 {
    let args = cli::parse("cis");
    if args.help_requested() || args.free.is_empty() {
        cli::usage("ping [-c SAYI] [-i MS] [-s BOYUT] HEDEF\n  -c  gönderilecek istek sayısı (varsayılan 4, 0 = sonsuz)\n  -i  istekler arası süre (ms, varsayılan 1000)\n  -s  yük boyu (bayt, varsayılan 56; büyükler IP parçalarıyla gider)");
        return if args.free.is_empty() { 2 } else { 0 };
    }
    let count = args.num('c', 4).max(0) as u64;
    let interval = args.num('i', 1000).max(10) as u64;
    let size = args.num('s', 56).clamp(0, 65_499) as usize;
    let target = args.free[0];
    let ip = match net::resolve(target) {
        Ok(ip) => ip,
        Err(e) => cli::fail(larp::format!("{target}: {}", net::resolve_error(e))),
    };
    let sock = match IcmpSocket::new() {
        Ok(s) => s,
        Err(e) => cli::fail(e),
    };
    println!("PING {target} ({}): {size} bayt veri", fmt_ip(&ip));
    let (mut sent, mut got) = (0u64, 0u64);
    let (mut min, mut max, mut total) = (u64::MAX, 0u64, 0u64);
    let mut seq: u16 = 0;
    let mut buf = larp::vec![0u8; 8 + size + 64];
    loop {
        if count != 0 && sent >= count {
            break;
        }
        seq = seq.wrapping_add(1);
        // tür 8 (yankı isteği), kod 0, sağlama, kimlik, sıra + yük
        let mut msg = larp::vec![0u8; 8 + size];
        msg[0] = 8;
        msg[6..8].copy_from_slice(&seq.to_be_bytes());
        for (i, b) in msg[8..].iter_mut().enumerate() {
            *b = i as u8;
        }
        let start = time::monotonic_ns();
        if let Err(e) = sock.send(ip, &msg) {
            cli::fail(larp::format!("gönderilemedi: {e}"));
        }
        sent += 1;
        let deadline = start + interval * 1_000_000;
        let mut answered = false;
        loop {
            let now = time::monotonic_ns();
            let left = deadline.saturating_sub(now) / 1_000_000;
            if left == 0 {
                break;
            }
            match sock.recv(&mut buf, left) {
                Ok((n, from)) if n >= 8 && buf[0] == 0 && u16::from_be_bytes([buf[6], buf[7]]) == seq => {
                    if buf[8..n] != msg[8..] {
                        println!("sıra={seq}: yanıt verisi bozuk ({n} bayt)");
                        continue;
                    }
                    let us = (time::monotonic_ns() - start) / 1000;
                    min = min.min(us);
                    max = max.max(us);
                    total += us;
                    got += 1;
                    answered = true;
                    println!("{} bayt {} adresinden: sıra={} süre={}.{:03} ms", n, fmt_ip(&from), seq, us / 1000, us % 1000);
                    // kalan süreyi bekle
                    let rest = deadline.saturating_sub(time::monotonic_ns()) / 1_000_000;
                    if (count == 0 || sent < count) && rest > 0 {
                        time::sleep_ms(rest);
                    }
                    break;
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        if !answered {
            println!("sıra={seq}: zaman aşımı");
        }
    }
    let loss = (sent - got) * 100 / sent.max(1);
    println!("--- {target} istatistikleri ---");
    println!("{sent} gönderildi, {got} alındı, %{loss} kayıp");
    if got > 0 {
        let avg = total / got;
        println!(
            "en az/ort/en çok = {}.{:03}/{}.{:03}/{}.{:03} ms",
            min / 1000, min % 1000, avg / 1000, avg % 1000, max / 1000, max % 1000
        );
    }
    if got > 0 { 0 } else { 1 }
}
