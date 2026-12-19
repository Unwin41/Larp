//! /bin/lsh — Larp kabuğu.
//!
//! Satır düzenleme, geçmiş, sekme tamamlama, boru hatları, yönlendirme,
//! koşullu çalıştırma (`&&`, `||`), iş denetimi (`&`, Ctrl+Z, `fg`, `bg`,
//! `jobs`, `kill %1`), ortam değişkenleri ve joker karakterler. Betik dili:
//! `if/elif/else`, `while`/`until`, `for`, `case`, işlevler, `$(...)` ve
//! `$((...))` (ayrıntılar `script.rs`, `arith.rs`). Betik dosyası
//! (`lsh betik.sh`) ya da `lsh -c "komut"` ile etkileşimsiz de çalışır.

#![no_std]
#![no_main]

extern crate alloc;

mod arith;
mod edit;
mod parse;
mod script;

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write;

use larp::abi::open;
use larp::fs::File;
use larp::io::FdWriter;
use larp::process::{self, Command, WaitStatus};
use larp::signal;
use larp::{env, eprintln, format, fs, io, println, time, tty};

use edit::{Completer, Editor, ReadResult};
use parse::{Connector, Part, Pipeline, RedirOp, SimpleCommand, Vars, Word};
use script::Node;

larp::main!(main);

const BUILTINS: &[(&str, &str)] = &[
    ("cd", "dizin değiştir (cd -: önceki dizin)"),
    ("pwd", "çalışma dizinini yaz"),
    ("echo", "argümanları yaz (-n: satır sonu yok, -e: kaçışlar)"),
    ("exit", "kabuktan çık"),
    ("history", "komut geçmişi (-c: temizle)"),
    ("set", "değişkenleri listele / AD=değer"),
    ("export", "değişken ata (AD=değer)"),
    ("unset", "değişkeni sil"),
    ("type", "komutun ne olduğunu göster"),
    ("source", "bir betiği bu kabukta çalıştır (kısaca: .)"),
    ("jobs", "işleri listele (-l: pid'lerle)"),
    ("fg", "işi ön plana al (fg %1)"),
    ("bg", "durdurulan işi arka planda sürdür (bg %1)"),
    ("kill", "sinyal gönder (kill %1, kill -STOP 42, kill -l)"),
    ("wait", "arka plan işlerini bekle"),
    ("exec", "kabuğu verilen programla değiştir"),
    ("alias", "takma ad tanımla / listele (alias ll='ls -l')"),
    ("unalias", "takma adı sil"),
    ("time", "bir komutun süresini ölç"),
    ("read", "standart girişten satır oku (read AD...; -p istem)"),
    ("test", "koşul sına: -f/-d/-e yol, -z/-n dize, = != -eq -lt... (kısaca: [ ... ])"),
    ("break", "döngüden çık (break N)"),
    ("continue", "döngünün sonraki turuna geç"),
    ("return", "işlevden dön (return KOD)"),
    ("shift", "konumsal parametreleri kaydır ($2 → $1)"),
    ("local", "işleve yerel değişken (local AD=değer)"),
    ("true", "başarı döner"),
    ("false", "başarısızlık döner"),
    ("help", "bu yardım"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobState {
    Running,
    Stopped(u32),
}

struct Job {
    id: usize,
    /// Süreç grubu (iş denetimi yoksa ilk sürecin pid'i)
    pgid: u64,
    /// Henüz bitmemiş süreçler
    pids: Vec<u64>,
    line: String,
    state: JobState,
    /// Durdurulduğunda terminal kipi (fg ile geri yüklenir)
    tty_mode: Option<usize>,
    /// Son sürecin çıkış durumu (bittiyse)
    last_status: Option<i32>,
    last_pid: u64,
}

/// Döngü ve işlevlerden erken çıkış
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Flow {
    Break(u32),
    Continue(u32),
    Return,
    /// Ön plandaki iş Ctrl+C ile kesildi: tüm bileşik komut durur
    Interrupt,
}

/// Bir işin ön planda beklenmesinin sonucu
enum FgResult {
    Done(i32),
    Stopped,
}

struct Shell {
    vars: BTreeMap<String, String>,
    aliases: BTreeMap<String, String>,
    status: i32,
    jobs: Vec<Job>,
    next_job: usize,
    interactive: bool,
    editor: Editor,
    exit_requested: Option<i32>,
    tty_mode: Option<usize>,
    /// Etkileşimli ve terminale bağlı: süreç grupları ve ön plan yönetilir
    job_control: bool,
    shell_pgid: u64,
    /// Durdurulmuş işler varken bir kez uyarıldı
    warned_stopped: bool,
    /// Tanımlı işlevler
    funcs: BTreeMap<String, Rc<Vec<Node>>>,
    /// Konumsal parametreler ($1, $2, ...)
    args: Vec<String>,
    /// break/continue/return/Ctrl+C ile bekleyen erken çıkış
    flow: Option<Flow>,
    /// Varsayılan standart giriş/çıkış (komut yerine koyma ve işlev yönlendirmesi)
    in_fd: usize,
    out_fd: usize,
    /// İşlev çağrılarında `local` ile değişen değişkenlerin eski değerleri
    locals: Vec<Vec<(String, Option<String>)>>,
    /// Komut yerine koyma geçici dosyaları için sayaç
    sub_seq: u32,
}

impl Vars for Shell {
    fn get(&self, name: &str) -> Option<String> {
        match name {
            "?" => Some(self.status.to_string()),
            "$" => Some(process::getpid().to_string()),
            "PWD" => env::current_dir().ok(),
            "RANDOM" => Some(((time::monotonic_ns() >> 10) % 32768).to_string()),
            "#" => Some(self.args.len().to_string()),
            "@" | "*" => Some(self.args.join(" ")),
            "0" => Some(self.vars.get("0").cloned().unwrap_or_else(|| String::from("lsh"))),
            n if n.chars().all(|c| c.is_ascii_digit()) => {
                n.parse::<usize>().ok().and_then(|i| self.args.get(i.wrapping_sub(1))).cloned()
            }
            _ => self.vars.get(name).cloned(),
        }
    }

    fn list(&self, name: &str) -> Option<Vec<String>> {
        (name == "@").then(|| self.args.clone())
    }
}

impl Completer for Shell {
    fn commands(&self) -> Vec<String> {
        let mut v: Vec<String> = BUILTINS.iter().map(|(n, _)| String::from(*n)).collect();
        v.extend(self.aliases.keys().cloned());
        if let Ok(entries) = fs::read_dir("/bin") {
            v.extend(entries.into_iter().map(|e| e.name));
        }
        v
    }
}

/// Bir komut için açılan G/Ç tanımlayıcıları.
struct Fds {
    stdin: usize,
    stdout: usize,
    stderr: usize,
    /// Komut başladıktan sonra kapatılacak dosyalar
    owned: Vec<File>,
}

fn is_builtin(name: &str) -> bool {
    BUILTINS.iter().any(|(n, _)| *n == name) || name == "." || name == "["
}

fn is_assignment(w: &str) -> Option<(&str, &str)> {
    let (name, value) = w.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_alphabetic() || first == '_') || !chars.all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some((name, value))
}

/// Bir dizini desene göre genişletir (yalnızca son bileşende joker).
fn expand_glob(pattern: &str) -> Vec<String> {
    let (dir, file_pat) = match pattern.rfind('/') {
        Some(i) => (&pattern[..=i], &pattern[i + 1..]),
        None => ("", pattern),
    };
    if dir.contains(['*', '?']) {
        return Vec::new();
    }
    let unescape = |s: &str| {
        let mut o = String::new();
        let mut esc = false;
        for c in s.chars() {
            if c == '\\' && !esc {
                esc = true;
                continue;
            }
            esc = false;
            o.push(c);
        }
        o
    };
    let dir_plain = unescape(dir);
    let pat: Vec<char> = file_pat.chars().collect();
    let Ok(entries) = fs::read_dir(if dir_plain.is_empty() { "." } else { &dir_plain }) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .into_iter()
        .filter(|e| !e.name.starts_with('.') || file_pat.starts_with('.'))
        .filter(|e| parse::glob_match(&pat, &e.name.chars().collect::<Vec<_>>()))
        .map(|e| format!("{dir_plain}{}", e.name))
        .collect();
    out.sort();
    out
}

fn expand_words(words: &[Word], vars: &impl Vars) -> Vec<String> {
    let mut out = Vec::new();
    for w in words {
        for e in w.expand_fields(vars) {
            match &e.pattern {
                Some(p) => {
                    let m = expand_glob(p);
                    if m.is_empty() {
                        out.push(e.text);
                    } else {
                        out.extend(m);
                    }
                }
                None => out.push(e.text),
            }
        }
    }
    out
}

/// `echo -e` kaçışları.
fn unescape_echo(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            o.push(c);
            continue;
        }
        match it.next() {
            Some('n') => o.push('\n'),
            Some('t') => o.push('\t'),
            Some('r') => o.push('\r'),
            Some('e') => o.push('\x1b'),
            Some('a') => o.push('\x07'),
            Some('\\') => o.push('\\'),
            Some('0') => o.push('\0'),
            Some(c) => {
                o.push('\\');
                o.push(c);
            }
            None => o.push('\\'),
        }
    }
    o
}

fn resolve_command(name: &str) -> Option<String> {
    if name.contains('/') {
        return fs::exists(name).then(|| String::from(name));
    }
    // PATH ortam değişkenindeki dizinler sırayla aranır.
    let path = env::var("PATH").unwrap_or_else(|| String::from("/bin"));
    path.split(':')
        .filter(|d| !d.is_empty())
        .map(|d| fs::join(d, name))
        .find(|p| fs::exists(p) && !fs::is_dir(p))
}

impl Shell {
    fn new() -> Self {
        let mut vars = BTreeMap::new();
        // Ortamdan gelenler; eksik temel değişkenler varsayılanla ortama da eklenir.
        for (k, v) in env::vars() {
            vars.insert(k, v);
        }
        for (k, v) in [("HOME", "/home/larp"), ("USER", "larp"), ("SHELL", "/bin/lsh"), ("PATH", "/bin")] {
            if !vars.contains_key(k) {
                vars.insert(String::from(k), String::from(v));
                env::set_var(k, v);
            }
        }
        let host = fs::read_to_string("/etc/hostname").map(|s| String::from(s.trim())).unwrap_or_else(|_| String::from("larp"));
        vars.insert(String::from("HOSTNAME"), host);
        Self {
            vars,
            aliases: BTreeMap::new(),
            status: 0,
            jobs: Vec::new(),
            next_job: 1,
            interactive: false,
            editor: Editor::new(),
            exit_requested: None,
            tty_mode: None,
            job_control: false,
            shell_pgid: 0,
            warned_stopped: false,
            funcs: BTreeMap::new(),
            args: Vec::new(),
            flow: None,
            in_fd: io::STDIN,
            out_fd: io::STDOUT,
            locals: Vec::new(),
            sub_seq: 0,
        }
    }

    /// Etkileşimli kabuk: kendi süreç grubunu kurar, terminalin ön planını
    /// alır ve iş denetimi sinyallerini yoksayar (Ctrl+C/Ctrl+Z ön plandaki
    /// işe gider).
    fn init_job_control(&mut self) {
        for s in [signal::SIGINT, signal::SIGQUIT, signal::SIGTSTP, signal::SIGTTIN, signal::SIGTTOU] {
            let _ = signal::ignore(s);
        }
        let _ = process::setpgid(0, 0);
        self.shell_pgid = process::getpgid(0).unwrap_or_else(|_| process::getpid());
        tty::set_foreground(self.shell_pgid);
        self.job_control = true;
    }

    fn home(&self) -> String {
        self.vars.get("HOME").cloned().unwrap_or_else(|| String::from("/"))
    }

    fn history_path(&self) -> String {
        fs::join(&self.home(), ".lsh_history")
    }

    fn prompt(&self) -> String {
        let cwd = env::current_dir().unwrap_or_else(|_| String::from("?"));
        let home = self.home();
        let shown = if cwd == home {
            String::from("~")
        } else if let Some(rest) = cwd.strip_prefix(&home).filter(|r| r.starts_with('/')) {
            format!("~{rest}")
        } else {
            cwd
        };
        let status = if self.status != 0 { format!("\x1b[31m[{}]\x1b[0m ", self.status) } else { String::new() };
        let host = self.vars.get("HOSTNAME").map(String::as_str).unwrap_or("larp");
        // Kök kullanıcıda kırmızı ad ve # istemi
        let (color, sym) = if larp::users::euid() == 0 { ("1;31", '#') } else { ("1;32", '$') };
        format!("{status}\x1b[{color}m{}@{host}\x1b[0m:\x1b[1;34m{shown}\x1b[0m{sym} ", self.vars.get("USER").map(String::as_str).unwrap_or("larp"))
    }

    /// Arka plan işlerinin durum değişikliklerini toplar ve bildirir.
    fn reap_jobs(&mut self) {
        let mut done = Vec::new();
        for (i, job) in self.jobs.iter_mut().enumerate() {
            let mut stopped = None;
            job.pids.retain(|&pid| match process::wait_flags(pid, signal::WNOHANG | signal::WUNTRACED) {
                Ok(Some((_, WaitStatus::Exited(c)))) => {
                    if pid == job.last_pid {
                        job.last_status = Some(c);
                    }
                    false
                }
                Ok(Some((_, WaitStatus::Stopped(sig)))) => {
                    stopped = Some(sig);
                    true
                }
                Ok(None) => true,
                Err(_) => false,
            });
            if job.pids.is_empty() {
                done.push(i);
            } else if let Some(sig) = stopped
                && job.state == JobState::Running
            {
                job.state = JobState::Stopped(sig);
                if self.interactive {
                    println!("[{}]+ {}  {}", job.id, stop_text(sig), job.line);
                }
            }
        }
        for i in done.into_iter().rev() {
            let job = self.jobs.remove(i);
            if self.interactive {
                println!("[{}] {}  {}", job.id, exit_text(job.last_status.unwrap_or(0)), job.line);
            }
        }
        if self.jobs.is_empty() {
            self.next_job = 1;
        }
    }

    /// İş belirteci: %n, %%, %+, %-, n ya da boş (en son iş)
    fn find_job(&self, spec: Option<&str>) -> Result<usize, String> {
        if self.jobs.is_empty() {
            return Err(String::from("iş yok"));
        }
        let last = self.jobs.len() - 1;
        let idx = match spec.map(|s| s.strip_prefix('%').unwrap_or(s)) {
            None | Some("") | Some("%") | Some("+") => Some(last),
            Some("-") => Some(last.saturating_sub(1)),
            Some(n) => match n.parse::<usize>() {
                Ok(id) => self.jobs.iter().position(|j| j.id == id),
                // %ad: komut satırı bununla başlayan iş
                Err(_) => self.jobs.iter().rposition(|j| j.line.starts_with(n)),
            },
        };
        idx.ok_or_else(|| format!("{}: böyle bir iş yok", spec.unwrap_or("%")))
    }

    /// İşi ön planda bekler: bitene ya da durdurulana dek.
    fn wait_foreground(&mut self, job: &mut Job) -> FgResult {
        if self.job_control {
            tty::set_foreground(job.pgid);
        }
        let mut result = None;
        // Önce son süreç (durum ondan), sonra boru hattının geri kalanı.
        let mut order = job.pids.clone();
        if let Some(pos) = order.iter().position(|&p| p == job.last_pid) {
            let lp = order.remove(pos);
            order.insert(0, lp);
        }
        let flags = if self.job_control { signal::WUNTRACED } else { 0 };
        for pid in order {
            loop {
                match process::wait_flags(pid, flags) {
                    Ok(Some((_, WaitStatus::Exited(c)))) => {
                        job.pids.retain(|&p| p != pid);
                        if pid == job.last_pid {
                            job.last_status = Some(c);
                        }
                        break;
                    }
                    Ok(Some((_, WaitStatus::Stopped(sig)))) => {
                        result = Some(sig);
                        break;
                    }
                    Ok(None) => continue,
                    Err(e) if e.0 == larp::abi::errno::EINTR => continue,
                    Err(_) => {
                        job.pids.retain(|&p| p != pid);
                        break;
                    }
                }
            }
            if result.is_some() {
                break;
            }
        }
        if self.job_control {
            tty::set_foreground(self.shell_pgid);
        }
        if let Some(sig) = result {
            // Grubun diğer üyelerinin bekleyen durdurma bildirimlerini topla.
            for &pid in &job.pids {
                let _ = process::wait_flags(pid, signal::WNOHANG | signal::WUNTRACED);
            }
            job.state = JobState::Stopped(sig);
            job.tty_mode = tty::mode().ok();
            return FgResult::Stopped;
        }
        let code = job.last_status.unwrap_or(0);
        // Sinyalle ölen süreç: kullanıcıya nedenini söyle (Ctrl+C ve kırık boru hariç).
        if self.interactive
            && let Some(sig) = WaitStatus::Exited(code).signal()
            && sig != signal::SIGINT
            && sig != signal::SIGPIPE
        {
            eprintln!("{}", exit_text(code));
        }
        FgResult::Done(code)
    }

    /// İşi ön plana alır (gerekirse sürdürür) ve bekler; çıkış kodunu döner.
    fn foreground_job(&mut self, mut job: Job, cont: bool) -> i32 {
        if cont {
            if let Some(m) = job.tty_mode.take() {
                let _ = tty::set_mode(m);
            }
            if self.job_control {
                tty::set_foreground(job.pgid);
            }
            let _ = process::signal_group(job.pgid, signal::SIGCONT);
            job.state = JobState::Running;
        }
        match self.wait_foreground(&mut job) {
            FgResult::Done(code) => {
                self.restore_tty();
                code
            }
            FgResult::Stopped => {
                let sig = match job.state {
                    JobState::Stopped(s) => s,
                    JobState::Running => signal::SIGTSTP,
                };
                self.restore_tty();
                println!("\n[{}]+ {}  {}", job.id, stop_text(sig), job.line);
                // Listenin sonu "geçerli iş"tir: bir sonraki fg/bg onu alır.
                self.jobs.push(job);
                128 + sig as i32
            }
        }
    }

    /// Yönlendirmeleri uygular.
    fn open_redirs(&self, cmd: &SimpleCommand, fds: &mut Fds) -> Result<(), String> {
        for r in &cmd.redirs {
            let target = expand_words(core::slice::from_ref(&r.target), self);
            let target = target.first().cloned().unwrap_or_default();
            match r.op {
                RedirOp::Dup => {
                    let src = match target.parse::<usize>() {
                        Ok(0) => fds.stdin,
                        Ok(1) => fds.stdout,
                        Ok(2) => fds.stderr,
                        _ => return Err(format!("{target}: geçersiz tanımlayıcı")),
                    };
                    match r.fd {
                        0 => fds.stdin = src,
                        1 => fds.stdout = src,
                        2 => fds.stderr = src,
                        _ => return Err(String::from("yalnızca 0, 1, 2 yönlendirilebilir")),
                    }
                }
                op => {
                    let flags = match op {
                        RedirOp::In => open::READ,
                        RedirOp::Append => open::WRITE | open::CREATE | open::APPEND,
                        _ => open::WRITE | open::CREATE | open::TRUNCATE,
                    };
                    let f = File::open_with(&target, flags).map_err(|e| format!("{target}: {e}"))?;
                    let fd = f.fd();
                    fds.owned.push(f);
                    match (op, r.fd) {
                        (RedirOp::Both, _) => {
                            fds.stdout = fd;
                            fds.stderr = fd;
                        }
                        (_, 0) => fds.stdin = fd,
                        (_, 1) => fds.stdout = fd,
                        (_, 2) => fds.stderr = fd,
                        _ => return Err(String::from("yalnızca 0, 1, 2 yönlendirilebilir")),
                    }
                }
            }
        }
        Ok(())
    }

    /// Takma adları ilk sözcükte açar (yeniden ayrıştırarak).
    fn apply_alias(&self, cmd: &mut SimpleCommand) {
        let mut seen = Vec::new();
        while let Some(first) = cmd.words.first().and_then(Word::plain) {
            if seen.contains(&first) {
                break;
            }
            let Some(expansion) = self.aliases.get(&first) else { break };
            seen.push(first);
            let Ok(list) = parse::parse(expansion) else { break };
            let Some((_, p)) = list.into_iter().next() else { break };
            let Some(sc) = p.commands.into_iter().next() else { break };
            let mut words = sc.words;
            words.extend(cmd.words.drain(1..));
            cmd.words = words;
            cmd.redirs.splice(0..0, sc.redirs);
        }
    }

    fn run_line(&mut self, line: &str) {
        let list = match parse::parse(line) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("lsh: sözdizimi hatası: {e}");
                self.status = 2;
                return;
            }
        };
        for (conn, pipeline) in list {
            let run = match conn {
                Connector::Always => true,
                Connector::IfOk => self.status == 0,
                Connector::IfFail => self.status != 0,
            };
            if !run {
                continue;
            }
            self.run_pipeline(pipeline, line);
            if self.exit_requested.is_some() || self.flow.is_some() {
                return;
            }
        }
    }

    fn run_pipeline(&mut self, mut pipeline: Pipeline, line: &str) {
        for c in pipeline.commands.iter_mut() {
            self.apply_alias(c);
        }
        // Komut yerine koymaları çalıştır, çıktılarını sözcüklere yerleştir.
        let mut sub_status = None;
        for c in pipeline.commands.iter_mut() {
            for w in c.words.iter_mut().chain(c.redirs.iter_mut().map(|r| &mut r.target)) {
                if w.has_cmd() {
                    self.substitute(w);
                    sub_status = Some(self.status);
                }
            }
        }
        if self.flow == Some(Flow::Interrupt) {
            return;
        }
        // İşlev çağrısı (tek komut, ön planda)
        if pipeline.commands.len() == 1 && !pipeline.background {
            let name = pipeline.commands[0].words.first().and_then(Word::plain);
            if let Some(body) = name.and_then(|n| self.funcs.get(&n).cloned()) {
                self.call_function(&pipeline.commands[0], &body);
                return;
            }
        }
        // `time` öneki
        let first = pipeline.commands.first().and_then(|c| c.words.first()).and_then(Word::plain);
        if first.as_deref() == Some("time") && pipeline.commands[0].words.len() > 1 {
            pipeline.commands[0].words.remove(0);
            let t0 = time::monotonic_ns();
            self.run_pipeline(pipeline, line);
            let dt = time::monotonic_ns() - t0;
            eprintln!("\x1b[90mgeçen süre: {}.{:03} s\x1b[0m", dt / 1_000_000_000, (dt / 1_000_000) % 1000);
            return;
        }

        // Yalnızca atamadan oluşan komut: kabuk değişkeni
        if pipeline.commands.len() == 1 && !pipeline.background {
            let c = &pipeline.commands[0];
            let texts: Vec<String> = c.words.iter().map(|w| w.expand(&*self).text).collect();
            let assign_like = c.words.iter().all(|w| matches!(w.parts.first(), Some(parse::Part::Lit(t, false)) if is_assignment(t).is_some()));
            if !c.words.is_empty() && c.redirs.is_empty() && assign_like {
                for t in &texts {
                    let (n, v) = is_assignment(t).unwrap();
                    self.vars.insert(String::from(n), String::from(v));
                }
                // `x=$(komut)`: durum komutunkidir.
                self.status = sub_status.unwrap_or(0);
                return;
            }
        }

        let n = pipeline.commands.len();
        // Boru uçları: i. komutun çıkışı → (i+1). komutun girişi
        let mut pipes: Vec<(File, File)> = Vec::new();
        for _ in 1..n {
            match fs::pipe() {
                Ok(p) => pipes.push(p),
                Err(e) => {
                    eprintln!("lsh: boru oluşturulamadı: {e}");
                    self.status = 1;
                    return;
                }
            }
        }

        let mut pids: Vec<u64> = Vec::new();
        let mut pgid: u64 = 0;
        // İş listesinde gösterilecek metin: yalnızca bu boru hattı
        let mut shown: Vec<String> = Vec::new();
        let mut deferred: Vec<(usize, Vec<String>, Fds)> = Vec::new();
        let mut last_status: Option<i32> = None;
        let mut owned_files: Vec<File> = Vec::new();

        for (i, cmd) in pipeline.commands.iter().enumerate() {
            let mut fds = Fds {
                stdin: if i == 0 { self.in_fd } else { pipes[i - 1].0.fd() },
                stdout: if i + 1 == n { self.out_fd } else { pipes[i].1.fd() },
                stderr: io::STDERR,
                owned: Vec::new(),
            };
            if let Err(e) = self.open_redirs(cmd, &mut fds) {
                eprintln!("lsh: {e}");
                if i + 1 == n {
                    last_status = Some(1);
                }
                continue;
            }
            let args = expand_words(&cmd.words, self);
            shown.push(args.join(" "));
            if args.is_empty() {
                owned_files.append(&mut fds.owned);
                if i + 1 == n {
                    last_status = Some(0);
                }
                continue;
            }
            // Boru hattında ya da arka planda işlev: tanımlarla birlikte alt kabukta
            let sub_shell;
            let (path, cmd_args): (String, Vec<String>) = if self.funcs.contains_key(&args[0]) {
                sub_shell = self.subshell_script(&args[0]);
                let mut a = alloc::vec![String::from("--alt-kabuk"), sub_shell];
                a.extend(args.iter().cloned());
                (String::from("/bin/lsh"), a)
            } else if is_builtin(&args[0]) {
                deferred.push((i, args, fds));
                continue;
            } else {
                let Some(path) = resolve_command(&args[0]) else {
                    eprintln!("lsh: {}: komut bulunamadı", args[0]);
                    if i + 1 == n {
                        last_status = Some(127);
                    }
                    continue;
                };
                (path, args[1..].to_vec())
            };
            if fs::is_dir(&path) {
                eprintln!("lsh: {}: bir dizin", args[0]);
                if i + 1 == n {
                    last_status = Some(126);
                }
                continue;
            }
            let mut c = Command::new(&path);
            c.args(cmd_args.iter().map(String::as_str));
            if path == "/bin/lsh" && cmd_args.first().map(String::as_str) == Some("--alt-kabuk") {
                // Alt kabuk kabuğun tüm değişkenlerini görür (bash'teki gibi)
                for (k, v) in &self.vars {
                    if k.chars().all(|ch| ch.is_alphanumeric() || ch == '_') && !k.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
                        c.env(k, v);
                    }
                }
            }
            c.fd(0, fds.stdin).fd(1, fds.stdout).fd(2, fds.stderr);
            if self.job_control {
                // Her iş kendi süreç grubunda; ön plandaki iş terminali alır.
                c.reset_signals();
                if pgid == 0 {
                    c.new_group();
                    if !pipeline.background {
                        c.foreground();
                    }
                } else {
                    c.group(pgid);
                }
            }
            if !pipeline.background {
                self.cooked_tty();
            }
            match c.spawn() {
                Ok(child) => {
                    if pgid == 0 {
                        pgid = child.pid;
                    }
                    pids.push(child.pid);
                }
                Err(e) => {
                    eprintln!("lsh: {}: {e}", args[0]);
                    if i + 1 == n {
                        last_status = Some(126);
                    }
                }
            }
            owned_files.append(&mut fds.owned);
        }

        // Yerleşik komutlar (boru uçları hâlâ açıkken) şimdi çalışır.
        for (i, args, fds) in deferred {
            let st = self.builtin(&args, &fds);
            if i + 1 == n {
                last_status = Some(st);
            }
            drop(fds);
        }
        // Kabuğun boru uçlarını kapat: okuyucular dosya sonunu görebilsin.
        drop(pipes);
        drop(owned_files);

        if pids.is_empty() {
            self.status = last_status.unwrap_or(0);
            return;
        }
        let last_pid = *pids.last().unwrap();
        // Son komut yerleşikse durum ondan gelir.
        let last_is_builtin = pipeline.commands.last().is_some_and(|c| {
            c.words.first().and_then(Word::plain).is_some_and(|w| is_builtin(&w))
        });
        let job = Job {
            id: self.next_job,
            pgid,
            pids: pids.clone(),
            line: {
                let mut t = shown.join(" | ");
                if pipeline.background {
                    t.push_str(" &");
                }
                t
            },
            state: JobState::Running,
            tty_mode: None,
            last_status: None,
            last_pid,
        };

        if pipeline.background {
            self.next_job += 1;
            if self.interactive {
                println!("[{}] {}", job.id, pids.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(" "));
            }
            self.vars.insert(String::from("!"), last_pid.to_string());
            self.jobs.push(job);
            self.status = 0;
            return;
        }

        let code = self.foreground_job(job, false);
        if code == 128 + signal::SIGINT as i32 {
            self.flow = Some(Flow::Interrupt);
        }
        if self.jobs.last().is_some_and(|j| j.last_pid == last_pid) {
            // Durduruldu: iş numarası tüketildi.
            self.next_job += 1;
        }
        self.status = if last_is_builtin { last_status.unwrap_or(code) } else { code };
    }

    fn cooked_tty(&mut self) {
        if self.interactive && self.tty_mode.is_none() {
            self.tty_mode = tty::mode().ok();
            let _ = tty::set_mode(tty::CANONICAL | tty::ECHO | tty::SIGNALS);
        }
    }

    fn restore_tty(&mut self) {
        if let Some(m) = self.tty_mode.take() {
            let _ = tty::set_mode(m);
        }
    }

    /// Yerleşik bir komutu çalıştırır; çıkış kodunu döner.
    fn builtin(&mut self, args: &[String], fds: &Fds) -> i32 {
        let mut out = FdWriter(fds.stdout);
        let mut err = FdWriter(fds.stderr);
        let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
        let r = match args[0].as_str() {
            "cd" => {
                let target = match rest.first() {
                    None => self.home(),
                    Some(&"-") => match self.vars.get("OLDPWD") {
                        Some(p) => {
                            let _ = writeln!(out, "{p}");
                            p.clone()
                        }
                        None => {
                            let _ = writeln!(err, "cd: önceki dizin yok");
                            return 1;
                        }
                    },
                    Some(d) => String::from(*d),
                };
                let old = env::current_dir().unwrap_or_default();
                match env::set_current_dir(&target) {
                    Ok(()) => {
                        self.vars.insert(String::from("OLDPWD"), old);
                        0
                    }
                    Err(e) => {
                        let _ = writeln!(err, "cd: {target}: {e}");
                        1
                    }
                }
            }
            "pwd" => {
                let _ = writeln!(out, "{}", env::current_dir().unwrap_or_default());
                0
            }
            "echo" => {
                let mut newline = true;
                let mut escapes = false;
                let mut i = 0;
                while let Some(a) = rest.get(i) {
                    match *a {
                        "-n" => newline = false,
                        "-e" => escapes = true,
                        "-ne" | "-en" => {
                            newline = false;
                            escapes = true;
                        }
                        _ => break,
                    }
                    i += 1;
                }
                let text = rest[i..].join(" ");
                let text = if escapes { unescape_echo(&text) } else { text };
                let _ = write!(out, "{text}{}", if newline { "\n" } else { "" });
                0
            }
            "exit" => {
                let code = rest.first().and_then(|s| s.parse().ok()).unwrap_or(self.status);
                self.exit_requested = Some(code);
                code
            }
            "history" => {
                if rest.first() == Some(&"-c") {
                    self.editor.history.clear();
                } else {
                    for (i, l) in self.editor.history.iter().enumerate() {
                        let _ = writeln!(out, "{:5}  {l}", i + 1);
                    }
                }
                0
            }
            "set" | "export" if rest.is_empty() => {
                for (k, v) in &self.vars {
                    let _ = writeln!(out, "{k}={v}");
                }
                0
            }
            "set" | "export" => {
                let mut st = 0;
                for a in &rest {
                    match is_assignment(a) {
                        Some((n, v)) => {
                            self.vars.insert(String::from(n), String::from(v));
                            if args[0] == "export" || env::var(n).is_some() {
                                env::set_var(n, v);
                            }
                        }
                        None if args[0] == "export" && self.vars.contains_key(*a) => {
                            env::set_var(a, &self.vars[*a]);
                        }
                        None => {
                            let _ = writeln!(err, "{}: geçersiz atama: {a}", args[0]);
                            st = 1;
                        }
                    }
                }
                st
            }
            "unset" => {
                for a in &rest {
                    self.vars.remove(*a);
                    env::remove_var(a);
                }
                0
            }
            "alias" if rest.is_empty() => {
                for (k, v) in &self.aliases {
                    let _ = writeln!(out, "alias {k}='{v}'");
                }
                0
            }
            "alias" => {
                let mut st = 0;
                for a in &rest {
                    match a.split_once('=') {
                        Some((n, v)) => {
                            self.aliases.insert(String::from(n), String::from(v));
                        }
                        None => match self.aliases.get(*a) {
                            Some(v) => {
                                let _ = writeln!(out, "alias {a}='{v}'");
                            }
                            None => {
                                let _ = writeln!(err, "alias: {a}: bulunamadı");
                                st = 1;
                            }
                        },
                    }
                }
                st
            }
            "unalias" => {
                for a in &rest {
                    self.aliases.remove(*a);
                }
                0
            }
            "type" => {
                let mut st = 0;
                for a in &rest {
                    if let Some(v) = self.aliases.get(*a) {
                        let _ = writeln!(out, "{a}: '{v}' için takma ad");
                    } else if self.funcs.contains_key(*a) {
                        let _ = writeln!(out, "{a}: işlev");
                    } else if is_builtin(a) {
                        let _ = writeln!(out, "{a}: kabuğun yerleşik komutu");
                    } else if let Some(p) = resolve_command(a) {
                        let _ = writeln!(out, "{a}: {p}");
                    } else {
                        let _ = writeln!(err, "{a}: bulunamadı");
                        st = 1;
                    }
                }
                st
            }
            "source" | "." => match rest.first() {
                Some(f) => match fs::read_to_string(f) {
                    Ok(s) => {
                        self.run_script(&s);
                        self.status
                    }
                    Err(e) => {
                        let _ = writeln!(err, "source: {f}: {e}");
                        1
                    }
                },
                None => {
                    let _ = writeln!(err, "source: dosya adı gerekli");
                    2
                }
            },
            "jobs" => {
                self.reap_jobs();
                let long = rest.first() == Some(&"-l");
                let n = self.jobs.len();
                let cur = self.jobs.last().map(|j| j.id);
                let prev = if n >= 2 { Some(self.jobs[n - 2].id) } else { None };
                let mut sorted: Vec<&Job> = self.jobs.iter().collect();
                sorted.sort_by_key(|j| j.id);
                for j in sorted {
                    let mark = if Some(j.id) == cur { '+' } else if Some(j.id) == prev { '-' } else { ' ' };
                    let state = match j.state {
                        JobState::Running => String::from("çalışıyor"),
                        JobState::Stopped(s) => String::from(stop_text(s)),
                    };
                    if long {
                        let pids = j.pids.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",");
                        let _ = writeln!(out, "[{}]{mark} {pids:<8} {state:<22} {}", j.id, j.line);
                    } else {
                        let _ = writeln!(out, "[{}]{mark} {state:<22} {}", j.id, j.line);
                    }
                }
                0
            }
            "fg" | "bg" => {
                self.reap_jobs();
                match self.find_job(rest.first().copied()) {
                    Err(e) => {
                        let _ = writeln!(err, "{}: {e}", args[0]);
                        1
                    }
                    Ok(i) if args[0] == "fg" => {
                        let job = self.jobs.remove(i);
                        let _ = writeln!(out, "{}", job.line);
                        if fds.stdout == io::STDOUT {
                            io::flush();
                        }
                        self.cooked_tty();
                        let cont = job.state != JobState::Running;
                        let mut job = job;
                        if !cont && self.job_control {
                            // Arka planda çalışan iş: yalnızca ön plana al.
                            job.tty_mode = None;
                        }
                        self.foreground_job(job, true)
                    }
                    Ok(i) => {
                        let job = &mut self.jobs[i];
                        if job.state == JobState::Running {
                            let _ = writeln!(err, "bg: [{}] zaten arka planda çalışıyor", job.id);
                            0
                        } else {
                            job.state = JobState::Running;
                            job.tty_mode = None;
                            let _ = process::signal_group(job.pgid, signal::SIGCONT);
                            let _ = writeln!(out, "[{}]+ {} &", job.id, job.line);
                            0
                        }
                    }
                }
            }
            "kill" => self.builtin_kill(&rest, &mut out, &mut err),
            "exec" => {
                if rest.is_empty() {
                    return 0;
                }
                match resolve_command(rest[0]) {
                    None => {
                        let _ = writeln!(err, "exec: {}: komut bulunamadı", rest[0]);
                        127
                    }
                    Some(path) => {
                        self.restore_tty();
                        if let Some(m) = self.tty_mode.take() {
                            let _ = tty::set_mode(m);
                        }
                        if self.interactive {
                            let hist = self.history_path();
                            self.editor.save_history(&hist);
                        }
                        // Yeni program ön planda, varsayılan sinyallerle başlamalı.
                        for s in [signal::SIGINT, signal::SIGQUIT, signal::SIGTSTP, signal::SIGTTIN, signal::SIGTTOU] {
                            let _ = signal::reset(s);
                        }
                        let mut c = Command::new(&path);
                        c.args(rest[1..].iter().copied());
                        let e = c.exec();
                        if self.job_control {
                            self.init_job_control();
                        }
                        let _ = writeln!(err, "exec: {}: {e}", rest[0]);
                        126
                    }
                }
            }
            "wait" => {
                let targets: Vec<usize> = if rest.is_empty() {
                    (0..self.jobs.len()).collect()
                } else {
                    match rest.iter().map(|s| self.find_job(Some(s))).collect::<Result<Vec<_>, _>>() {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = writeln!(err, "wait: {e}");
                            return 127;
                        }
                    }
                };
                let mut st = 0;
                let ids: Vec<usize> = targets.iter().map(|&i| self.jobs[i].id).collect();
                for id in ids {
                    let Some(pos) = self.jobs.iter().position(|j| j.id == id) else { continue };
                    if matches!(self.jobs[pos].state, JobState::Stopped(_)) {
                        continue;
                    }
                    let job = self.jobs.remove(pos);
                    st = self.foreground_job_quiet(job);
                }
                st
            }
            "break" | "continue" => {
                let n = rest.first().and_then(|s| s.parse::<u32>().ok()).unwrap_or(1).max(1);
                self.flow = Some(if args[0] == "break" { Flow::Break(n) } else { Flow::Continue(n) });
                0
            }
            "return" => {
                let code = rest.first().and_then(|s| s.parse().ok()).unwrap_or(self.status);
                if self.locals.is_empty() {
                    let _ = writeln!(err, "return: yalnızca işlev içinde kullanılabilir");
                    1
                } else {
                    self.flow = Some(Flow::Return);
                    code
                }
            }
            "shift" => {
                let n = rest.first().and_then(|s| s.parse::<usize>().ok()).unwrap_or(1);
                if n > self.args.len() {
                    1
                } else {
                    self.args.drain(..n);
                    0
                }
            }
            "local" => {
                if self.locals.is_empty() {
                    let _ = writeln!(err, "local: yalnızca işlev içinde kullanılabilir");
                    1
                } else {
                    for a in &rest {
                        let (k, v) = is_assignment(a).unwrap_or((a, ""));
                        let old = self.vars.get(k).cloned();
                        if let Some(frame) = self.locals.last_mut() {
                            frame.push((String::from(k), old));
                        }
                        self.vars.insert(String::from(k), String::from(v));
                    }
                    0
                }
            }
            "read" => self.builtin_read(&rest, fds, &mut err),
            "test" | "[" => {
                let mut a: Vec<&str> = rest.clone();
                if args[0] == "[" {
                    if a.last() != Some(&"]") {
                        let _ = writeln!(err, "[: `]` eksik");
                        return 2;
                    }
                    a.pop();
                }
                match test_eval(&a) {
                    Ok(true) => 0,
                    Ok(false) => 1,
                    Err(()) => {
                        let _ = writeln!(err, "{}: geçersiz ifade", args[0]);
                        2
                    }
                }
            }
            "true" | "time" => 0,
            "false" => 1,
            "help" => {
                let _ = writeln!(out, "\x1b[1mlsh\x1b[0m — Larp kabuğu\n\nYerleşik komutlar:");
                for (n, d) in BUILTINS {
                    let _ = writeln!(out, "  \x1b[1;32m{n:<9}\x1b[0m {d}");
                }
                let _ = writeln!(out, "\nProgramlar (/bin):");
                if let Ok(entries) = fs::read_dir("/bin") {
                    let names: Vec<String> = entries.into_iter().map(|e| e.name).collect();
                    let _ = writeln!(out, "  {}", names.join("  "));
                }
                let _ = writeln!(
                    out,
                    "\nSözdizimi: a | b, a > dosya, a >> dosya, a < dosya, a 2>&1, a && b, a || b, a; b, a &\n\
                     Değişkenler: AD=değer, $AD, $?, $$, $1, $#, \"$@\"  ·  $(komut), $((1 + 2))  ·  Joker: *.txt\n\
                     Betik: if/elif/else/fi, while/until ... do ... done, for AD in ...; do ... done,\n\
                     \x20      case SÖZCÜK in desen) ...;; esac, ad() {{ ...; }}\n\
                     Kısayollar: ↑/↓ geçmiş, Tab tamamla,\n\
                     Ctrl+A/E satır başı/sonu, Ctrl+U/K/W sil, Ctrl+L ekranı temizle, Ctrl+C iptal, Ctrl+D çık\n\
                     İşler: Ctrl+Z durdur, fg/bg sürdür, jobs listele, kill %1 sonlandır\n\
                     Kılavuz: yardim KOMUT (ör. yardim betik, yardim tar)"
                );
                0
            }
            other => {
                let _ = writeln!(err, "lsh: {other}: bilinmeyen yerleşik komut");
                1
            }
        };
        if fds.stdout == io::STDOUT {
            io::flush();
        }
        r
    }

    /// Durdurulmuş işler varken ilk çıkış denemesinde uyarır.
    fn may_exit(&mut self) -> bool {
        self.reap_jobs();
        if self.jobs.iter().any(|j| matches!(j.state, JobState::Stopped(_))) && !self.warned_stopped {
            self.warned_stopped = true;
            println!("lsh: durdurulmuş işler var (çıkmak için yeniden deneyin, görmek için: jobs)");
            return false;
        }
        true
    }

    /// Kabuk kapanırken işlerine SIGHUP gönderir; durdurulmuşlar sürdürülür
    /// ki sinyali alıp bitebilsinler.
    fn hangup_jobs(&mut self) {
        for j in &self.jobs {
            let _ = process::signal_group(j.pgid, signal::SIGHUP);
            if matches!(j.state, JobState::Stopped(_)) {
                let _ = process::signal_group(j.pgid, signal::SIGCONT);
            }
        }
    }

    /// `wait` için: ön plan terminalini değiştirmeden bekler.
    fn foreground_job_quiet(&mut self, mut job: Job) -> i32 {
        let jc = core::mem::replace(&mut self.job_control, false);
        let r = self.wait_foreground(&mut job);
        self.job_control = jc;
        match r {
            FgResult::Done(c) => c,
            FgResult::Stopped => {
                self.jobs.push(job);
                148
            }
        }
    }

    /// `read [-r] [-p İSTEM] [AD...]`: bir satır okur, sözcüklere bölüp
    /// değişkenlere atar (sonuncusu kalanı alır; ad yoksa REPLY).
    fn builtin_read(&mut self, rest: &[&str], fds: &Fds, err: &mut FdWriter) -> i32 {
        let mut names: Vec<&str> = Vec::new();
        let mut i = 0;
        while i < rest.len() {
            match rest[i] {
                "-r" => {}
                "-p" if i + 1 < rest.len() => {
                    i += 1;
                    let _ = io::write_all(fds.stderr, rest[i].as_bytes());
                }
                n if n.starts_with('-') => {
                    let _ = writeln!(err, "read: bilinmeyen seçenek {n}");
                    return 2;
                }
                n => names.push(n),
            }
            i += 1;
        }
        if names.is_empty() {
            names.push("REPLY");
        }
        let from_tty = fds.stdin == io::STDIN && tty::is_tty(io::STDIN);
        if from_tty {
            self.cooked_tty();
        }
        let mut line: Vec<u8> = Vec::new();
        let mut got_eof = false;
        let mut b = [0u8; 1];
        loop {
            match larp::sys::read(fds.stdin, &mut b) {
                Ok(1) if b[0] == b'\n' => break,
                Ok(1) => line.push(b[0]),
                _ => {
                    got_eof = true;
                    break;
                }
            }
        }
        if from_tty {
            self.restore_tty();
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        let mut words = text.split_whitespace();
        for (k, name) in names.iter().enumerate() {
            let v = if k + 1 == names.len() {
                // Son ad satırın kalanını (baştaki boşluklar atılarak) alır.
                let used: Vec<&str> = text.split_whitespace().take(k).collect();
                let mut rem = text.trim_start();
                for u in used {
                    rem = rem[rem.find(u).map(|p| p + u.len()).unwrap_or(0)..].trim_start();
                }
                String::from(rem.trim_end())
            } else {
                String::from(words.next().unwrap_or(""))
            };
            self.vars.insert(String::from(*name), v);
        }
        if got_eof && line.is_empty() { 1 } else { 0 }
    }

    fn builtin_kill(&mut self, rest: &[&str], out: &mut FdWriter, err: &mut FdWriter) -> i32 {
        let mut sig = signal::SIGTERM;
        let mut targets = Vec::new();
        let mut i = 0;
        while i < rest.len() {
            let a = rest[i];
            i += 1;
            if a == "-l" || a == "-L" {
                for n in 1..signal::NSIG {
                    let name = signal::name(n);
                    if name != "?" {
                        let _ = writeln!(out, "{n:>2}) {:<8} {}", &name[3..], signal::describe(n));
                    }
                }
                return 0;
            }
            if a == "-s" {
                match rest.get(i).and_then(|s| signal::parse(s)) {
                    Some(s) => sig = s,
                    None => {
                        let _ = writeln!(err, "kill: geçersiz sinyal");
                        return 1;
                    }
                }
                i += 1;
                continue;
            }
            if let Some(name) = a.strip_prefix('-')
                && targets.is_empty()
                && let Some(s) = signal::parse(name)
            {
                sig = s;
                continue;
            }
            targets.push(a);
        }
        if targets.is_empty() {
            let _ = writeln!(err, "kullanım: kill [-SİNYAL] %iş|pid|-pgid... (kill -l: sinyaller)");
            return 2;
        }
        let mut st = 0;
        for t in targets {
            let r = if t.starts_with('%') {
                match self.find_job(Some(t)) {
                    Ok(i) => {
                        let pgid = self.jobs[i].pgid;
                        let stopped = matches!(self.jobs[i].state, JobState::Stopped(_));
                        let r = if self.job_control {
                            process::signal_group(pgid, sig)
                        } else {
                            self.jobs[i].pids.iter().try_for_each(|&p| process::signal(p, sig))
                        };
                        // Durdurulmuş işe gönderilen sonlandırma sinyali ancak
                        // sürdürülünce işlenir.
                        if stopped && sig != signal::SIGKILL && sig != signal::SIGCONT && r.is_ok() {
                            let _ = process::signal_group(pgid, signal::SIGCONT);
                            self.jobs[i].state = JobState::Running;
                        }
                        r
                    }
                    Err(e) => {
                        let _ = writeln!(err, "kill: {e}");
                        st = 1;
                        continue;
                    }
                }
            } else if let Some(g) = t.strip_prefix('-') {
                match g.parse::<u64>() {
                    Ok(g) => process::signal_group(g, sig),
                    Err(_) => {
                        let _ = writeln!(err, "kill: {t}: geçersiz hedef");
                        st = 1;
                        continue;
                    }
                }
            } else {
                match t.parse::<u64>() {
                    Ok(p) => process::signal(p, sig),
                    // Süreç adı: o adı taşıyan, gönderme izni olan bütün süreçler (/bin/kill gibi)
                    Err(_) if !t.is_empty() && !t.contains('/') => {
                        let me = process::getpid();
                        let pids: Vec<u64> = process::list()
                            .unwrap_or_default()
                            .iter()
                            .filter(|i| process::proc_name(i) == t && i.pid as u64 != me)
                            .map(|i| i.pid as u64)
                            .collect();
                        if pids.is_empty() {
                            let _ = writeln!(err, "kill: {t}: böyle bir süreç yok");
                            st = 1;
                            continue;
                        }
                        pids.iter().try_for_each(|&p| process::signal(p, sig))
                    }
                    Err(_) => {
                        let _ = writeln!(err, "kill: {t}: geçersiz hedef (pid, ad, %iş ya da -pgid)");
                        st = 1;
                        continue;
                    }
                }
            };
            if let Err(e) = r {
                let _ = writeln!(err, "kill: {t}: {e}");
                st = 1;
            }
        }
        st
    }

    fn run_script(&mut self, text: &str) {
        self.run_text(text);
    }

    /// Betik metnini ayrıştırıp çalıştırır.
    fn run_text(&mut self, text: &str) {
        match script::parse(text) {
            Ok(nodes) => {
                self.exec_nodes(&nodes);
                // Döngü dışındaki break/continue ve en üst düzeydeki return yok sayılır.
                self.flow = None;
            }
            Err(script::Error::Incomplete) => {
                eprintln!("lsh: sözdizimi hatası: beklenmeyen dosya sonu (kapanmamış blok ya da tırnak)");
                self.status = 2;
            }
            Err(script::Error::Syntax(m)) => {
                eprintln!("lsh: sözdizimi hatası: {m}");
                self.status = 2;
            }
        }
    }

    fn stopped(&self) -> bool {
        self.flow.is_some() || self.exit_requested.is_some()
    }

    fn exec_nodes(&mut self, nodes: &[Node]) {
        for n in nodes {
            self.exec_node(n);
            if self.stopped() {
                return;
            }
        }
    }

    /// Döngü gövdesinden sonra: true dönerse döngü bitmeli.
    fn loop_flow(&mut self) -> Option<bool> {
        match self.flow {
            Some(Flow::Break(n)) => {
                self.flow = if n > 1 { Some(Flow::Break(n - 1)) } else { None };
                Some(true)
            }
            Some(Flow::Continue(n)) => {
                if n > 1 {
                    self.flow = Some(Flow::Continue(n - 1));
                    Some(true)
                } else {
                    self.flow = None;
                    Some(false)
                }
            }
            Some(Flow::Return | Flow::Interrupt) => Some(true),
            None if self.exit_requested.is_some() => Some(true),
            None => None,
        }
    }

    fn exec_node(&mut self, n: &Node) {
        match n {
            Node::Line(s) => self.run_line(s),
            Node::Group(b) => self.exec_nodes(b),
            Node::Func(name, body) => {
                self.funcs.insert(name.clone(), body.clone());
                self.status = 0;
            }
            Node::If(branches, els) => {
                for (cond, body) in branches {
                    self.exec_nodes(cond);
                    if self.stopped() {
                        return;
                    }
                    if self.status == 0 {
                        self.exec_nodes(body);
                        return;
                    }
                }
                match els {
                    Some(e) => self.exec_nodes(e),
                    None => self.status = 0,
                }
            }
            Node::Loop { until, cond, body } => {
                let mut last = 0;
                loop {
                    self.exec_nodes(cond);
                    if self.stopped() {
                        return;
                    }
                    if (self.status == 0) == *until {
                        break;
                    }
                    self.exec_nodes(body);
                    last = self.status;
                    match self.loop_flow() {
                        Some(true) => return,
                        _ => {}
                    }
                }
                self.status = last;
            }
            Node::For { var, words, body } => {
                let items = match words {
                    Some(t) => match parse::parse_words(t) {
                        Ok(mut ws) => {
                            for w in ws.iter_mut() {
                                if w.has_cmd() {
                                    self.substitute(w);
                                }
                            }
                            expand_words(&ws, self)
                        }
                        Err(e) => {
                            eprintln!("lsh: for: {e}");
                            self.status = 2;
                            return;
                        }
                    },
                    None => self.args.clone(),
                };
                self.status = 0;
                for it in items {
                    self.vars.insert(var.clone(), it);
                    self.exec_nodes(body);
                    if self.loop_flow() == Some(true) {
                        return;
                    }
                }
            }
            Node::Case { word, arms } => {
                let Some(subject) = self.expand_one(word) else { return };
                self.status = 0;
                for (pats, body) in arms {
                    let hit = pats.iter().any(|p| {
                        let Ok(mut ws) = parse::parse_words(p) else { return false };
                        let Some(w) = ws.first_mut() else { return false };
                        if w.has_cmd() {
                            self.substitute(w);
                        }
                        let e = w.expand(&*self);
                        match e.pattern {
                            Some(pat) => {
                                let pc: Vec<char> = pat.chars().collect();
                                let sc: Vec<char> = subject.chars().collect();
                                parse::glob_match(&pc, &sc)
                            }
                            None => e.text == subject,
                        }
                    });
                    if hit {
                        self.exec_nodes(body);
                        return;
                    }
                }
            }
        }
    }

    /// Tek bir sözcüğü bölmeden genişletir (case konusu).
    fn expand_one(&mut self, text: &str) -> Option<String> {
        match parse::parse_words(text) {
            Ok(mut ws) if ws.len() == 1 => {
                if ws[0].has_cmd() {
                    self.substitute(&mut ws[0]);
                }
                Some(ws[0].expand(&*self).text)
            }
            Ok(_) => {
                eprintln!("lsh: case: tek sözcük bekleniyordu: {text}");
                self.status = 2;
                None
            }
            Err(e) => {
                eprintln!("lsh: case: {e}");
                self.status = 2;
                None
            }
        }
    }

    /// Sözcükteki `$(...)` parçalarını çalıştırıp çıktılarıyla değiştirir.
    fn substitute(&mut self, w: &mut Word) {
        for p in w.parts.iter_mut() {
            if let Part::Cmd(text, quoted) = p {
                let text = core::mem::take(text);
                let out = self.capture(&text);
                *p = Part::Sub(out, *quoted);
            }
        }
    }

    /// Alt kabukta işlev çağırmak için betik: tüm işlev tanımları + çağrı
    fn subshell_script(&self, name: &str) -> String {
        let mut s = String::new();
        for (n, body) in &self.funcs {
            s.push_str(&Node::Func(n.clone(), body.clone()).source());
            s.push('\n');
        }
        s.push_str(name);
        s.push_str(" \"$@\"\n");
        s
    }

    /// Komutları bu kabukta çalıştırır ve standart çıktılarını döner (sondaki
    /// satır sonları atılır). Çıktı geçici bir dosyada toplanır: boru
    /// kullanılsaydı büyük çıktıda yazan taraf okuyanı beklerken kilitlenirdi.
    fn capture(&mut self, text: &str) -> String {
        self.sub_seq += 1;
        let path = format!("/tmp/.lsh-{}-{}", process::getpid(), self.sub_seq);
        let f = match File::open_with(&path, open::WRITE | open::CREATE | open::TRUNCATE) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("lsh: komut yerine koyma: {path}: {e}");
                self.status = 1;
                return String::new();
            }
        };
        let old_out = core::mem::replace(&mut self.out_fd, f.fd());
        let old_exit = self.exit_requested.take();
        let old_flow = self.flow.take();
        match script::parse(text) {
            Ok(nodes) => self.exec_nodes(&nodes),
            Err(script::Error::Incomplete) => {
                eprintln!("lsh: $(...): kapanmamış blok");
                self.status = 2;
            }
            Err(script::Error::Syntax(m)) => {
                eprintln!("lsh: $(...): {m}");
                self.status = 2;
            }
        }
        let interrupted = self.flow == Some(Flow::Interrupt);
        self.out_fd = old_out;
        self.exit_requested = old_exit;
        self.flow = if interrupted { Some(Flow::Interrupt) } else { old_flow };
        drop(f);
        let data = fs::read(&path).unwrap_or_default();
        let _ = fs::remove(&path);
        let mut out = String::from_utf8_lossy(&data).into_owned();
        while out.ends_with('\n') {
            out.pop();
        }
        out
    }

    /// İşlevi çağırır: konumsal parametreler ve yerel değişkenler çağrı
    /// süresince değişir; yönlendirmeler gövdenin tamamına uygulanır.
    fn call_function(&mut self, cmd: &SimpleCommand, body: &Rc<Vec<Node>>) {
        let mut fds = Fds { stdin: self.in_fd, stdout: self.out_fd, stderr: io::STDERR, owned: Vec::new() };
        if let Err(e) = self.open_redirs(cmd, &mut fds) {
            eprintln!("lsh: {e}");
            self.status = 1;
            return;
        }
        if self.locals.len() >= 200 {
            eprintln!("lsh: işlev çağrıları çok derin (200)");
            self.status = 1;
            self.flow = Some(Flow::Interrupt);
            return;
        }
        let args = expand_words(&cmd.words, self);
        let old_in = core::mem::replace(&mut self.in_fd, fds.stdin);
        let old_out = core::mem::replace(&mut self.out_fd, fds.stdout);
        let old_args = core::mem::replace(&mut self.args, args[1..].to_vec());
        self.locals.push(Vec::new());
        self.exec_nodes(body);
        for (k, v) in self.locals.pop().unwrap_or_default().into_iter().rev() {
            match v {
                Some(v) => {
                    self.vars.insert(k, v);
                }
                None => {
                    self.vars.remove(&k);
                }
            }
        }
        self.args = old_args;
        self.in_fd = old_in;
        self.out_fd = old_out;
        // return işlevde biter; işlevden taşan break/continue yok sayılır.
        if matches!(self.flow, Some(Flow::Return | Flow::Break(_) | Flow::Continue(_))) {
            self.flow = None;
        }
        drop(fds);
    }

    fn interactive_loop(&mut self) -> i32 {
        self.interactive = true;
        let hist = self.history_path();
        self.editor.load_history(&hist);
        self.init_job_control();
        loop {
            self.reap_jobs();
            let prompt = self.prompt();
            let mut editor = core::mem::replace(&mut self.editor, Editor::new());
            let r = editor.read_line(&prompt, self);
            self.editor = editor;
            match r {
                ReadResult::Line(line) => {
                    if line.trim().is_empty() {
                        continue;
                    }
                    // Kapanmamış blok ya da tırnak: devam satırları iste.
                    let mut text = line;
                    let mut cancelled = false;
                    while matches!(script::parse(&text), Err(script::Error::Incomplete)) {
                        let mut editor = core::mem::replace(&mut self.editor, Editor::new());
                        let r = editor.read_line("> ", self);
                        self.editor = editor;
                        match r {
                            ReadResult::Line(l) => {
                                text.push('\n');
                                text.push_str(&l);
                            }
                            ReadResult::Interrupted => {
                                self.status = 130;
                                cancelled = true;
                                break;
                            }
                            ReadResult::Eof => break,
                        }
                    }
                    if cancelled {
                        continue;
                    }
                    self.editor.add_history(&text.replace('\n', "; "));
                    self.run_text(&text);
                    if let Some(code) = self.exit_requested.take() {
                        if !self.may_exit() {
                            continue;
                        }
                        self.editor.save_history(&hist);
                        self.hangup_jobs();
                        return code;
                    }
                }
                ReadResult::Interrupted => self.status = 130,
                ReadResult::Eof => {
                    if !self.may_exit() {
                        continue;
                    }
                    self.editor.save_history(&hist);
                    self.hangup_jobs();
                    return self.status;
                }
            }
        }
    }
}

fn main() -> i32 {
    let mut sh = Shell::new();
    let args = env::args();
    for rc in ["/etc/lshrc"] {
        if let Ok(s) = fs::read_to_string(rc) {
            sh.run_script(&s);
        }
    }
    match args.get(1).copied() {
        // İç kullanım: lsh --alt-kabuk BETİK AD [ARGÜMAN...] (konumsal parametrelerle)
        Some("--alt-kabuk") if args.len() >= 4 => {
            sh.args = args[4..].iter().map(|a| String::from(*a)).collect();
            sh.run_text(args[2]);
            io::flush();
            sh.exit_requested.unwrap_or(sh.status)
        }
        Some("-c") => {
            let cmd = args[2..].join(" ");
            sh.run_text(&cmd);
            io::flush();
            sh.exit_requested.unwrap_or(sh.status)
        }
        Some(script) => match fs::read_to_string(script) {
            Ok(s) => {
                sh.vars.insert(String::from("0"), String::from(script));
                sh.args = args[2..].iter().map(|a| String::from(*a)).collect();
                sh.run_script(&s);
                io::flush();
                sh.exit_requested.unwrap_or(sh.status)
            }
            Err(e) => {
                eprintln!("lsh: {script}: {e}");
                127
            }
        },
        None if tty::is_tty(io::STDIN) => {
            let home = sh.home();
            if env::current_dir().is_ok_and(|d| d == "/") && fs::is_dir(&home) {
                let _ = env::set_current_dir(&home);
            }
            let rc = fs::join(&home, ".lshrc");
            if let Ok(s) = fs::read_to_string(&rc) {
                sh.run_script(&s);
            }
            sh.interactive_loop()
        }
        None => {
            // Standart girişten betik: bileşik komut kapanana kadar satır biriktir.
            let mut text = String::new();
            while let Some(line) = io::read_line() {
                text.push_str(&line);
                text.push('\n');
                if matches!(script::parse(&text), Err(script::Error::Incomplete)) {
                    continue;
                }
                sh.run_text(&core::mem::take(&mut text));
                if sh.exit_requested.is_some() {
                    break;
                }
            }
            if !text.trim().is_empty() && sh.exit_requested.is_none() {
                sh.run_text(&text);
            }
            io::flush();
            sh.exit_requested.unwrap_or(sh.status)
        }
    }
}

/// `test` / `[` ifadesi: -e/-f/-d/-s/-r/-w/-x yol, -z/-n dize, = == !=,
/// -eq -ne -lt -le -gt -ge, ! ifade, -a / -o bağlaçları.
fn test_eval(a: &[&str]) -> Result<bool, ()> {
    if let Some(i) = a.iter().rposition(|w| *w == "-o") {
        return Ok(test_eval(&a[..i])? || test_eval(&a[i + 1..])?);
    }
    if let Some(i) = a.iter().rposition(|w| *w == "-a") {
        if i > 0 && i + 1 < a.len() {
            return Ok(test_eval(&a[..i])? && test_eval(&a[i + 1..])?);
        }
    }
    match a {
        [] => Ok(false),
        ["!", rest @ ..] => test_eval(rest).map(|v| !v),
        ["(", inner @ .., ")"] => test_eval(inner),
        [s] => Ok(!s.is_empty()),
        ["-e", p] => Ok(fs::exists(p)),
        ["-f", p] => Ok(fs::exists(p) && !fs::is_dir(p)),
        ["-d", p] => Ok(fs::is_dir(p)),
        ["-s", p] => Ok(fs::metadata(p).is_ok_and(|s| s.size > 0)),
        ["-r" | "-w" | "-x", p] => Ok(fs::exists(p)),
        ["-L" | "-h", p] => Ok(fs::read_link(p).is_ok()),
        ["-z", s] => Ok(s.is_empty()),
        ["-n", s] => Ok(!s.is_empty()),
        [x, "=" | "==", y] => Ok(x == y),
        [x, "!=", y] => Ok(x != y),
        [x, op, y] => {
            let x: i64 = x.trim().parse().map_err(|_| ())?;
            let y: i64 = y.trim().parse().map_err(|_| ())?;
            Ok(match *op {
                "-eq" => x == y,
                "-ne" => x != y,
                "-lt" => x < y,
                "-le" => x <= y,
                "-gt" => x > y,
                "-ge" => x >= y,
                _ => return Err(()),
            })
        }
        _ => Err(()),
    }
}

/// Durdurma sinyalinin kullanıcıya gösterimi
fn stop_text(sig: u32) -> &'static str {
    match sig {
        signal::SIGTTIN => "durdu (terminal girişi)",
        signal::SIGTTOU => "durdu (terminal çıkışı)",
        signal::SIGSTOP => "durdu (SIGSTOP)",
        _ => "durdu",
    }
}

/// Bitmiş işin gösterimi: "bitti", "çıkış 3", "bellek hatası"...
fn exit_text(code: i32) -> String {
    match WaitStatus::Exited(code).signal() {
        Some(sig) => format!("{} ({})", signal::describe(sig), &signal::name(sig)[3..]),
        None if code == 0 => String::from("bitti"),
        None => format!("çıkış {code}"),
    }
}
