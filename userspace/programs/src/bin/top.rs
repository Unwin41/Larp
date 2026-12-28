//! /bin/top — canlı süreç ve sistem izleyici (q: çık).

#![no_std]
#![no_main]

extern crate alloc;

use larp::dil;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use larp::system::{self, Bytes, cstr};
use larp::term::{Key, Screen, Term};
use larp::time::{self, DateTime, Duration};
use larp::{format, process};

larp::main!(main);

fn bar(frac: f64, width: usize) -> String {
    let filled = ((frac.clamp(0.0, 1.0) * width as f64) + 0.5) as usize;
    let color = if frac > 0.85 { "31" } else if frac > 0.6 { "33" } else { "32" };
    let mut s = format!("\x1b[{color}m");
    for i in 0..width {
        s.push(if i < filled { '█' } else { '░' });
    }
    s.push_str("\x1b[0m");
    s
}

fn main() -> i32 {
    let mut term = Term::new(true);
    let mut screen = Screen::new();
    let mut prev_ticks: BTreeMap<u32, u64> = BTreeMap::new();
    let mut prev_sys = (0u64, 0u64);
    let mut prev_time = time::monotonic_ns();
    let mut sort_by_mem = false;
    loop {
        let (cols, rows) = term.size();
        let si = system::info().unwrap_or_default();
        let now_ns = time::monotonic_ns();
        let dt_ms = ((now_ns - prev_time) / 1_000_000).max(1);
        prev_time = now_ns;
        let busy = si.cpu_busy_ticks.saturating_sub(prev_sys.0);
        let total = si.cpu_total_ticks.saturating_sub(prev_sys.1).max(1);
        prev_sys = (si.cpu_busy_ticks, si.cpu_total_ticks);
        let load = busy as f64 / total as f64;
        let used = si.total_memory.saturating_sub(si.free_memory + si.cache_memory);
        let mem = used as f64 / si.total_memory.max(1) as f64;

        let mut out: Vec<String> = Vec::new();
        let d = DateTime::now();
        out.push(dil!(format!(
            "\x1b[1;34mtop\x1b[0m — {:02}:{:02}:{:02}  açık {}  \x1b[90m{}\x1b[0m" => "\x1b[1;34mtop\x1b[0m — {:02}:{:02}:{:02}  up {}  \x1b[90m{}\x1b[0m",
            d.hour,
            d.minute,
            d.second,
            Duration(si.uptime_ns / 1_000_000_000),
            cstr(&si.cpu_brand)
        )));
        let bw = cols.saturating_sub(40).clamp(10, 50);
        out.push(dil!(format!("İşlemci [{}] %{:5.1}  ({} çekirdek)" => "CPU     [{}] {:5.1}%  ({} cores)", bar(load, bw), load * 100.0, si.cpu_count)));
        out.push(dil!(format!("Bellek  [{}] {} / {}" => "Memory  [{}] {} / {}", bar(mem, bw), Bytes(used), Bytes(si.total_memory))));
        out.push(dil!(format!("Süreç: {}   İş parçacığı: {}   Çekirdek yığını: {}" => "Processes: {}   Threads: {}   Kernel heap: {}", si.process_count, si.thread_count, Bytes(si.heap_used))));
        out.push(String::new());
        out.push(format!(
            "\x1b[7m{:>5} {:>5} {:<10} {:>4} {:>6} {:>10}  {:<w$}\x1b[0m",
            "PID",
            "PPID",
            dil!("DURUM", "STATE"),
            dil!("İŞP", "THR"),
            "CPU%",
            dil!("BELLEK", "MEMORY"),
            dil!("AD", "NAME"),
            w = cols.saturating_sub(48)
        ));
        let mut list = process::list().unwrap_or_default();
        let mut cpu: BTreeMap<u32, f64> = BTreeMap::new();
        for p in &list {
            let prev = prev_ticks.get(&p.pid).copied().unwrap_or(p.cpu_ticks);
            // cpu_ticks milisaniye cinsindendir
            cpu.insert(p.pid, (p.cpu_ticks.saturating_sub(prev)) as f64 * 100.0 / dt_ms as f64);
        }
        prev_ticks = list.iter().map(|p| (p.pid, p.cpu_ticks)).collect();
        if sort_by_mem {
            list.sort_by(|a, b| b.memory.cmp(&a.memory));
        } else {
            list.sort_by(|a, b| cpu[&b.pid].partial_cmp(&cpu[&a.pid]).unwrap_or(core::cmp::Ordering::Equal).then(a.pid.cmp(&b.pid)));
        }
        for p in list.iter().take(rows.saturating_sub(8)) {
            out.push(format!(
                "{:>5} {:>5} {:<10} {:>4} {:>6.1} {:>10}  {}",
                p.pid,
                p.ppid,
                process::state_name(p.state),
                p.threads,
                cpu[&p.pid],
                format!("{}", Bytes(p.memory)),
                process::proc_name(p)
            ));
        }
        while out.len() < rows.saturating_sub(1) {
            out.push(String::new());
        }
        out.truncate(rows.saturating_sub(1));
        out.push(dil!(format!(
            "\x1b[90mq çık · m belleğe göre sırala ({}) · k süreç sonlandır\x1b[0m" => "\x1b[90mq quit · m sort by memory ({}) · k end process\x1b[0m",
            if sort_by_mem { dil!("açık", "on") } else { dil!("kapalı", "off") }
        )));
        screen.draw(&out, None);
        match term.read_key(Some(1000)) {
            Some(Key::Char('q') | Key::Esc | Key::Ctrl('c')) => break,
            Some(Key::Char('m')) => sort_by_mem = !sort_by_mem,
            Some(Key::Char('k')) => {
                larp::term::write(&dil!(format!("\x1b[{rows};1H\x1b[K\x1b[0mSonlandırılacak PID: \x1b[?25h" => "\x1b[{rows};1H\x1b[K\x1b[0mPID to end: \x1b[?25h")));
                let mut s = String::new();
                loop {
                    match term.read_key(None) {
                        Some(Key::Enter) | None => break,
                        Some(Key::Esc) => {
                            s.clear();
                            break;
                        }
                        Some(Key::Backspace) => {
                            s.pop();
                        }
                        Some(Key::Char(c)) if c.is_ascii_digit() => s.push(c),
                        _ => continue,
                    }
                    larp::term::write(&dil!(format!("\x1b[{rows};1H\x1b[KSonlandırılacak PID: {s}" => "\x1b[{rows};1H\x1b[KPID to end: {s}")));
                }
                if let Ok(pid) = s.parse::<u64>() {
                    if pid > 1 {
                        let _ = process::kill(pid);
                    }
                }
                screen.invalidate();
            }
            _ => {}
        }
    }
    0
}
