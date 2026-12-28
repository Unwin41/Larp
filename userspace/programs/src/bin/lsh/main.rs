//! /bin/lsh — Larp kabuğu.
//!
//! Satır düzenleme, geçmiş, sekme tamamlama, boru hatları, yönlendirme,
//! iş denetimi (`&`, Ctrl+Z, `fg`, `bg`, `jobs`, `kill %1`) ve betik dili:
//! `if`/`while`/`until`/`for`/`case`, işlevler, `$(…)`, `$((…))`, `${…}`
//! genişletmeleri, belge içi metin (`<<SON`), `read`, `test`, `printf`.
//! Betik dosyası (`lsh betik.sh`) ya da `lsh -c "komut"` ile etkileşimsiz de çalışır.

#![no_std]
#![no_main]

extern crate alloc;

mod arith;
mod edit;
mod parse;

use larp::dil;
use alloc::collections::{BTreeMap, BTreeSet};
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
use parse::{AndOr, CmdKind, Command as Cmd, Connector, List, ParamOp, Part, Pipeline, Redir, Word};

larp::main!(main);

fn builtins() -> [(&'static str, &'static str); 33] {
    [
    ("cd", dil!("dizin değiştir (cd -: önceki dizin)", "change directory (cd -: previous directory)")),
    ("pwd", dil!("çalışma dizinini yaz", "print the working directory")),
    ("echo", dil!("argümanları yaz (-n: satır sonu yok, -e: kaçışlar)", "print the arguments (-n: no newline, -e: escapes)")),
    ("printf", dil!("biçimli yaz (printf '%s=%d\\n' ad 42)", "formatted output (printf '%s=%d\\n' name 42)")),
    ("read", dil!("bir satır oku (read -r -p 'istem' ad ...)", "read a line (read -r -p 'prompt' name ...)")),
    ("test", dil!("koşul sına (kısaca: [ ... ])", "test a condition (short form: [ ... ])")),
    ("exit", dil!("kabuktan çık", "exit the shell")),
    ("return", dil!("işlevden dön", "return from a function")),
    ("break", dil!("döngüden çık (break n)", "leave a loop (break n)")),
    ("continue", dil!("döngünün sonraki turuna geç", "go to the next round of a loop")),
    ("shift", dil!("konumsal parametreleri kaydır", "shift the positional parameters")),
    ("local", dil!("işleve yerel değişken", "local variable of a function")),
    ("let", dil!("aritmetik değerlendir (let 'x = x + 1')", "evaluate arithmetic (let 'x = x + 1')")),
    ("eval", dil!("argümanları komut olarak çalıştır", "run the arguments as a command")),
    ("history", dil!("komut geçmişi (-c: temizle)", "command history (-c: clear)")),
    ("set", dil!("değişkenler; -e hatada çık, -x izle, -u tanımsız hata, -- parametreler", "variables; -e exit on error, -x trace, -u undefined is an error, -- parameters")),
    ("export", dil!("değişkeni ortama aktar (AD=değer)", "export a variable to the environment (NAME=value)")),
    ("readonly", dil!("salt okunur değişken", "read-only variable")),
    ("unset", dil!("değişkeni (-f: işlevi) sil", "delete a variable (-f: a function)")),
    ("type", dil!("komutun ne olduğunu göster", "show what a command is")),
    ("source", dil!("bir betiği bu kabukta çalıştır (kısaca: .)", "run a script in this shell (short form: .)")),
    ("jobs", dil!("işleri listele (-l: pid'lerle)", "list jobs (-l: with pids)")),
    ("fg", dil!("işi ön plana al (fg %1)", "bring a job to the foreground (fg %1)")),
    ("bg", dil!("durdurulan işi arka planda sürdür (bg %1)", "continue a stopped job in the background (bg %1)")),
    ("kill", dil!("sinyal gönder (kill %1, kill -STOP 42, kill -l)", "send a signal (kill %1, kill -STOP 42, kill -l)")),
    ("wait", dil!("arka plan işlerini bekle", "wait for background jobs")),
    ("exec", dil!("kabuğu verilen programla değiştir", "replace the shell with the given program")),
    ("alias", dil!("takma ad tanımla / listele (alias ll='ls -l')", "define / list aliases (alias ll='ls -l')")),
    ("unalias", dil!("takma adı sil", "delete an alias")),
    ("time", dil!("bir komutun süresini ölç", "measure how long a command takes")),
    ("true", dil!("başarı döner", "return success")),
    ("false", dil!("başarısızlık döner", "return failure")),
    ("help", dil!("bu yardım", "this help")),
]
}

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

/// Bir işin ön planda beklenmesinin sonucu
enum FgResult {
    Done(i32),
    Stopped,
}

/// Komutların standart G/Ç tanımlayıcıları
#[derive(Clone, Copy)]
struct Io {
    stdin: usize,
    stdout: usize,
    stderr: usize,
}

impl Io {
    fn set(&mut self, fd: usize, to: usize) {
        match fd {
            0 => self.stdin = to,
            1 => self.stdout = to,
            _ => self.stderr = to,
        }
    }
}

/// Denetim akışı (`break`, `continue`, `return`)
#[derive(Clone, Copy, PartialEq, Eq)]
enum Flow {
    None,
    Break(u32),
    Continue(u32),
    Return,
    /// Döngü içindeki iş Ctrl+C ile öldü: döngü ve satırın kalanı bırakılır.
    Interrupt,
}

/// Boru hattında kabuğun kendisinde çalışacak komut
enum Deferred {
    /// Yerleşik ya da işlev: argümanlar, geçici atamalar, yönlendirme dosyaları
    Simple(Vec<String>, Vec<(String, String)>, Vec<File>),
    Compound(Cmd),
}

/// Genişletme sırasında oluşan alan
#[derive(Default)]
struct Field {
    text: String,
    /// Joker deseni (düz metin kaçışlı)
    pat: String,
    glob: bool,
    /// Boş da olsa alan üretir (tırnaklı)
    any: bool,
}

impl Field {
    fn push_lit(&mut self, s: &str) {
        self.text.push_str(s);
        for c in s.chars() {
            if matches!(c, '*' | '?' | '[' | ']' | '\\') {
                self.pat.push('\\');
            }
            self.pat.push(c);
        }
    }

    fn has_content(&self) -> bool {
        self.any || !self.text.is_empty()
    }
}

fn is_ifs(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n')
}

/// Tırnaksız genişletme sonucunu boşluklardan alanlara böler.
fn split_into(v: &str, cur: &mut Field, out: &mut Vec<Field>) {
    if v.is_empty() {
        return;
    }
    if v.starts_with(is_ifs) && cur.has_content() {
        out.push(core::mem::take(cur));
    }
    let pieces: Vec<&str> = v.split(is_ifs).filter(|s| !s.is_empty()).collect();
    for (k, piece) in pieces.iter().enumerate() {
        if k > 0 {
            out.push(core::mem::take(cur));
        }
        cur.push_lit(piece);
        cur.any = true;
    }
    if v.ends_with(is_ifs) && !pieces.is_empty() {
        out.push(core::mem::take(cur));
    }
}

/// Tek tırnakla alıntılar (alt kabuğa değer aktarmak için).
fn quote(s: &str) -> String {
    let mut o = String::from("'");
    for c in s.chars() {
        if c == '\'' {
            o.push_str("'\\''");
        } else {
            o.push(c);
        }
    }
    o.push('\'');
    o
}

fn quote_if_needed(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "-_./=:,+@%".contains(c)) {
        String::from(s)
    } else {
        quote(s)
    }
}

fn syntax_text(e: &parse::Error) -> String {
    match e {
        parse::Error::Incomplete => String::from(dil!("beklenmedik dosya sonu", "unexpected end of file")),
        parse::Error::Syntax(s) => s.clone(),
    }
}

struct Shell {
    vars: BTreeMap<String, String>,
    readonly: BTreeSet<String>,
    aliases: BTreeMap<String, String>,
    /// İşlevler: gövde ve tanımın kaynak metni
    funcs: BTreeMap<String, (Rc<Cmd>, String)>,
    /// Konumsal parametreler ($1…)
    params: Vec<String>,
    arg0: String,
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
    /// Geçerli G/Ç (yönlendirilmiş bileşik komutlar ve boru hatları için)
    io: Io,
    flow: Flow,
    /// İşlev çağrılarındaki `local` değişkenlerin eski değerleri
    locals: Vec<Vec<(String, Option<String>)>>,
    func_depth: usize,
    loop_depth: usize,
    /// Çalışan bütün döngüler (alt kabuk ve işlev sınırlarında sıfırlanmaz)
    active_loops: u32,
    /// Koşul bağlamı (`if`, `while`, `&&`/`||` sol yanı): `set -e` etkisiz
    cond_depth: usize,
    subshell_depth: usize,
    errexit: bool,
    xtrace: bool,
    nounset: bool,
    tmp_seq: usize,
    /// Son komut yerine koymanın çıkış kodu (yalnız atamalı komutlar için)
    subst_status: Option<i32>,
    last_bg: Option<u64>,
    null_fd: Option<File>,
}

impl arith::Env for Shell {
    fn get(&mut self, name: &str) -> Option<String> {
        self.param(name)
    }
    fn set(&mut self, name: &str, value: i64) {
        self.set_var(name, &value.to_string());
    }
}

impl Completer for Shell {
    fn commands(&self) -> Vec<String> {
        let mut v: Vec<String> = builtins().iter().map(|(n, _)| String::from(*n)).collect();
        v.extend(self.aliases.keys().cloned());
        if let Ok(entries) = fs::read_dir("/bin") {
            v.extend(entries.into_iter().map(|e| e.name));
        }
        v
    }
}

fn is_builtin(name: &str) -> bool {
    builtins().iter().any(|(n, _)| *n == name) || matches!(name, "." | "[" | ":")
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
            readonly: BTreeSet::new(),
            aliases: BTreeMap::new(),
            funcs: BTreeMap::new(),
            params: Vec::new(),
            arg0: String::from("lsh"),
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
            io: Io { stdin: io::STDIN, stdout: io::STDOUT, stderr: io::STDERR },
            flow: Flow::None,
            locals: Vec::new(),
            func_depth: 0,
            loop_depth: 0,
            active_loops: 0,
            cond_depth: 0,
            subshell_depth: 0,
            errexit: false,
            xtrace: false,
            nounset: false,
            tmp_seq: 0,
            subst_status: None,
            last_bg: None,
            null_fd: None,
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
            return Err(String::from(dil!("iş yok", "no job")));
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
        idx.ok_or_else(|| dil!(format!("{}: böyle bir iş yok" => "{}: no such job", spec.unwrap_or("%"))))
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
        // Kabuk SIGINT'i yoksayar; döngüler işin ölümünden haberdar edilir.
        // Döngü dışında sıradaki komut çalışır (`fg ; echo $?` 130 yazar).
        if self.interactive && self.active_loops > 0 && WaitStatus::Exited(code).signal() == Some(signal::SIGINT) {
            self.flow = Flow::Interrupt;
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

    /// Geçici dosya yolu (komut yerine koyma, belge içi metin)
    fn temp_path(&mut self) -> String {
        self.tmp_seq += 1;
        format!("/tmp/.lsh-{}-{}", process::getpid(), self.tmp_seq)
    }

    /// Değişkene değer atar (dışa aktarılmışsa ortamı da günceller).
    fn set_var(&mut self, name: &str, value: &str) {
        self.vars.insert(String::from(name), String::from(value));
        if env::var(name).is_some() {
            env::set_var(name, value);
        }
    }

    /// Bir parametrenin değeri (özel parametreler dahil).
    fn param(&self, name: &str) -> Option<String> {
        match name {
            "?" => Some(self.status.to_string()),
            "$" => Some(process::getpid().to_string()),
            "#" => Some(self.params.len().to_string()),
            "!" => Some(self.last_bg.map(|p| p.to_string()).unwrap_or_default()),
            "@" | "*" => Some(self.params.join(" ")),
            "0" => Some(self.arg0.clone()),
            "-" => Some(format!("{}{}{}", if self.errexit { "e" } else { "" }, if self.xtrace { "x" } else { "" }, if self.interactive { "i" } else { "" })),
            "PWD" => env::current_dir().ok(),
            "RANDOM" => Some(((time::monotonic_ns() >> 10) % 32768).to_string()),
            n if n.chars().all(|c| c.is_ascii_digit()) => {
                let i: usize = n.parse().ok()?;
                self.params.get(i.checked_sub(1)?).cloned()
            }
            _ => self.vars.get(name).cloned(),
        }
    }

    // ───────────────────────── Genişletme ─────────────────────────

    /// Sözcükleri alanlara genişletir: parametreler, komut yerine koyma,
    /// aritmetik, tırnaksız sonuçların bölünmesi ve jokerler.
    fn expand_fields(&mut self, words: &[Word]) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for w in words {
            for f in self.expand_parts(&w.parts, true)? {
                if f.glob {
                    let m = expand_glob(&f.pat);
                    if m.is_empty() {
                        out.push(f.text);
                    } else {
                        out.extend(m);
                    }
                } else {
                    out.push(f.text);
                }
            }
        }
        Ok(out)
    }

    /// Bölmeden ve joker açmadan tek dizeye genişletir (atama, `case`, yönlendirme).
    fn expand_str(&mut self, w: &Word) -> Result<String, String> {
        Ok(self.expand_parts(&w.parts, false)?.into_iter().map(|f| f.text).collect::<Vec<_>>().join(" "))
    }

    /// Desen olarak genişletir (tırnaklı kısımlar kaçışlı).
    fn expand_pattern(&mut self, w: &Word) -> Result<Vec<char>, String> {
        let fields = self.expand_parts(&w.parts, false)?;
        Ok(fields.into_iter().map(|f| f.pat).collect::<Vec<_>>().join(" ").chars().collect())
    }

    fn expand_parts(&mut self, parts: &[Part], split: bool) -> Result<Vec<Field>, String> {
        let mut out: Vec<Field> = Vec::new();
        let mut cur = Field::default();
        for p in parts {
            match p {
                Part::Lit(s, quoted) => {
                    cur.push_lit(s);
                    if *quoted || !s.is_empty() {
                        cur.any = true;
                    }
                }
                Part::Glob(g) => {
                    cur.text.push_str(g);
                    cur.pat.push_str(g);
                    cur.glob = true;
                    cur.any = true;
                }
                Part::Tilde => {
                    let h = self.home();
                    cur.push_lit(&h);
                    cur.any = true;
                }
                Part::Param { name, op, quoted } if (name == "@" || name == "*") && matches!(**op, ParamOp::None) => {
                    let params = self.params.clone();
                    if *quoted && name == "@" {
                        for (k, v) in params.iter().enumerate() {
                            if k > 0 {
                                out.push(core::mem::take(&mut cur));
                            }
                            cur.push_lit(v);
                            cur.any = true;
                        }
                    } else if *quoted || !split {
                        cur.push_lit(&params.join(" "));
                        cur.any = true;
                    } else {
                        for v in &params {
                            split_into(v, &mut cur, &mut out);
                            if cur.has_content() {
                                out.push(core::mem::take(&mut cur));
                            }
                        }
                    }
                }
                Part::Param { name, op, quoted } => {
                    let v = self.expand_param(name, op)?;
                    self.add_value(&v, *quoted, split, &mut cur, &mut out);
                }
                Part::Subst(src, quoted) => {
                    let v = self.command_subst(src);
                    self.add_value(&v, *quoted, split, &mut cur, &mut out);
                }
                Part::Arith(src, quoted) => {
                    let v = self.arith(src)?.to_string();
                    self.add_value(&v, *quoted, split, &mut cur, &mut out);
                }
            }
        }
        if cur.has_content() {
            out.push(cur);
        }
        Ok(out)
    }

    fn add_value(&self, v: &str, quoted: bool, split: bool, cur: &mut Field, out: &mut Vec<Field>) {
        if quoted || !split {
            cur.push_lit(v);
            if quoted {
                cur.any = true;
            }
        } else {
            split_into(v, cur, out);
        }
    }

    fn expand_param(&mut self, name: &str, op: &ParamOp) -> Result<String, String> {
        let value = self.param(name);
        let unset = |colon: bool| value.is_none() || (colon && value.as_deref() == Some(""));
        Ok(match op {
            ParamOp::None => {
                if value.is_none() && self.nounset && !matches!(name, "@" | "*") {
                    return Err(dil!(format!("{name}: tanımsız değişken" => "{name}: undefined variable")));
                }
                value.unwrap_or_default()
            }
            ParamOp::Length => match name {
                "@" | "*" => self.params.len().to_string(),
                _ => value.unwrap_or_default().chars().count().to_string(),
            },
            ParamOp::Default(w, colon) => {
                if unset(*colon) {
                    self.expand_str(w)?
                } else {
                    value.unwrap_or_default()
                }
            }
            ParamOp::Assign(w, colon) => {
                if unset(*colon) {
                    let v = self.expand_str(w)?;
                    if !parse::is_name(name) {
                        return Err(dil!(format!("${name}: atama yapılamaz" => "${name}: cannot assign")));
                    }
                    self.set_var(name, &v);
                    v
                } else {
                    value.unwrap_or_default()
                }
            }
            ParamOp::Alt(w, colon) => {
                if unset(*colon) {
                    String::new()
                } else {
                    self.expand_str(w)?
                }
            }
            ParamOp::Error(w, colon) => {
                if unset(*colon) {
                    let msg = self.expand_str(w)?;
                    let msg = if msg.is_empty() { String::from(dil!("parametre boş ya da tanımsız", "parameter empty or not set")) } else { msg };
                    return Err(format!("{name}: {msg}"));
                }
                value.unwrap_or_default()
            }
            ParamOp::TrimPrefix(w, longest) => {
                let pat = self.expand_pattern(w)?;
                let s: Vec<char> = value.unwrap_or_default().chars().collect();
                let mut lens: Vec<usize> = (0..=s.len()).collect();
                if *longest {
                    lens.reverse();
                }
                match lens.into_iter().find(|&k| parse::glob_match(&pat, &s[..k])) {
                    Some(k) => s[k..].iter().collect(),
                    None => s.iter().collect(),
                }
            }
            ParamOp::TrimSuffix(w, longest) => {
                let pat = self.expand_pattern(w)?;
                let s: Vec<char> = value.unwrap_or_default().chars().collect();
                let mut starts: Vec<usize> = (0..=s.len()).rev().collect();
                if *longest {
                    starts.reverse();
                }
                match starts.into_iter().find(|&k| parse::glob_match(&pat, &s[k..])) {
                    Some(k) => s[..k].iter().collect(),
                    None => s.iter().collect(),
                }
            }
            ParamOp::Replace(p, r, all) => {
                let pat = self.expand_pattern(p)?;
                let rep = self.expand_str(r)?;
                let s: Vec<char> = value.unwrap_or_default().chars().collect();
                if pat.is_empty() {
                    return Ok(s.iter().collect());
                }
                let mut o = String::new();
                let mut i = 0;
                let mut done = false;
                while i < s.len() {
                    if !done
                        && let Some(j) = (i + 1..=s.len()).rev().find(|&j| parse::glob_match(&pat, &s[i..j]))
                    {
                        o.push_str(&rep);
                        i = j;
                        done = !all;
                        continue;
                    }
                    o.push(s[i]);
                    i += 1;
                }
                o
            }
            ParamOp::Substr(off, len) => {
                let s: Vec<char> = value.unwrap_or_default().chars().collect();
                let n = s.len() as i64;
                let mut start = self.arith(off)?;
                if start < 0 {
                    start = (n + start).max(0);
                }
                let start = start.min(n);
                let end = match len {
                    None => n,
                    Some(l) => {
                        let l = self.arith(l)?;
                        if l < 0 { (n + l).max(start) } else { (start + l).min(n) }
                    }
                };
                s[start as usize..end as usize].iter().collect()
            }
        })
    }

    /// Aritmetik ifadeyi değerlendirir.
    fn arith(&mut self, src: &str) -> Result<i64, String> {
        if src.contains("$(") || src.contains('`') {
            let expanded = self.arith_substitutions(src)?;
            return arith::eval(&expanded, self);
        }
        arith::eval(src, self)
    }

    /// Aritmetik ifadedeki `$(komut)`, `$((ifade))` ve `` `komut` `` parçalarını
    /// değerlendirmeden önce yerine koyar (bash gibi).
    fn arith_substitutions(&mut self, src: &str) -> Result<String, String> {
        let c: Vec<char> = src.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < c.len() {
            if c[i] == '`' {
                let end = c[i + 1..].iter().position(|&x| x == '`').ok_or(dil!("kapanmamış `", "unclosed `"))? + i + 1;
                let inner: String = c[i + 1..end].iter().collect();
                out.push_str(self.command_subst(&inner).trim());
                i = end + 1;
                continue;
            }
            if c[i] == '$' && c.get(i + 1) == Some(&'(') {
                let arith = c.get(i + 2) == Some(&'(');
                let start = i + if arith { 3 } else { 2 };
                let mut depth = if arith { 2 } else { 1 };
                let mut j = start;
                while j < c.len() {
                    match c[j] {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                if j >= c.len() {
                    return Err(String::from(dil!("kapanmamış `$(`", "unclosed `$(`")));
                }
                if arith {
                    // j: ikinci `)`; iç ifade start..j-1
                    let inner: String = c[start..j - 1].iter().collect();
                    let v = self.arith(&inner)?;
                    out.push_str(&larp::format!("{v}"));
                } else {
                    let inner: String = c[start..j].iter().collect();
                    out.push_str(self.command_subst(&inner).trim());
                }
                i = j + 1;
                continue;
            }
            out.push(c[i]);
            i += 1;
        }
        Ok(out)
    }

    /// `$(…)`: alt kabukta çalıştırır, çıktısını (sondaki satır sonları atılmış) döner.
    fn command_subst(&mut self, src: &str) -> String {
        let list = match parse::parse(src) {
            Ok(l) => l,
            Err(e) => {
                let _ = writeln!(FdWriter(self.io.stderr), "lsh: $(…): {}", syntax_text(&e));
                self.subst_status = Some(2);
                return String::new();
            }
        };
        let path = self.temp_path();
        let file = match File::open_with(&path, open::WRITE | open::CREATE | open::TRUNCATE) {
            Ok(f) => f,
            Err(e) => {
                let _ = dil!(writeln!(FdWriter(self.io.stderr), "lsh: geçici dosya açılamadı: {e}" => "lsh: could not open a temporary file: {e}"));
                return String::new();
            }
        };
        let fd = file.fd();
        self.subshell(|sh| {
            sh.io.stdout = fd;
            sh.exec_list(&list);
        });
        drop(file);
        self.subst_status = Some(self.status);
        let out = fs::read(&path).unwrap_or_default();
        let _ = fs::remove(&path);
        let mut s = String::from_utf8_lossy(&out).into_owned();
        while s.ends_with('\n') {
            s.pop();
        }
        s
    }

    /// Alt kabuk: değişkenler, parametreler, işlevler, dizin ve ortam
    /// işlemden sonra geri yüklenir; `exit` yalnızca alt kabuğu bitirir.
    fn subshell(&mut self, f: impl FnOnce(&mut Self)) {
        let vars = self.vars.clone();
        let params = self.params.clone();
        let funcs = self.funcs.clone();
        let aliases = self.aliases.clone();
        let opts = (self.errexit, self.xtrace, self.nounset);
        let io = self.io;
        let cwd = env::current_dir().ok();
        let environ = env::vars();
        let exit = self.exit_requested.take();
        let flow = core::mem::replace(&mut self.flow, Flow::None);
        let depth = (self.loop_depth, self.func_depth);
        self.loop_depth = 0;
        self.func_depth = 0;
        self.subshell_depth += 1;
        f(self);
        self.subshell_depth -= 1;
        if let Some(code) = self.exit_requested.take() {
            self.status = code;
        }
        self.exit_requested = exit;
        // Ctrl+C alt kabuğu da çevreleyen döngüyü de bitirir.
        if !matches!(self.flow, Flow::Interrupt) {
            self.flow = flow;
        }
        (self.loop_depth, self.func_depth) = depth;
        self.vars = vars;
        self.params = params;
        self.funcs = funcs;
        self.aliases = aliases;
        (self.errexit, self.xtrace, self.nounset) = opts;
        self.io = io;
        if let Some(d) = cwd
            && env::current_dir().ok().as_deref() != Some(d.as_str())
        {
            let _ = env::set_current_dir(&d);
        }
        let now = env::vars();
        for (k, _) in &now {
            if !environ.iter().any(|(e, _)| e == k) {
                env::remove_var(k);
            }
        }
        for (k, v) in &environ {
            if !now.iter().any(|(e, w)| e == k && w == v) {
                env::set_var(k, v);
            }
        }
    }

    // ───────────────────────── Çalıştırma ─────────────────────────

    /// Kabuk durumunu (değişkenler, işlevler, takma adlar, seçenekler) alt
    /// `lsh` sürecine taşıyan betik başı.
    fn prelude(&self) -> String {
        let mut s = String::new();
        for (k, v) in &self.vars {
            if parse::is_name(k) && env::var(k).as_deref() != Some(v.as_str()) {
                s.push_str(&format!("{k}={}\n", quote(v)));
            }
        }
        for (k, v) in &self.aliases {
            s.push_str(&format!("alias {k}={}\n", quote(v)));
        }
        for (_, text) in self.funcs.values() {
            s.push_str(text);
            s.push('\n');
        }
        if !self.params.is_empty() {
            s.push_str("set --");
            for p in &self.params {
                s.push(' ');
                s.push_str(&quote(p));
            }
            s.push('\n');
        }
        if self.errexit {
            s.push_str("set -e\n");
        }
        if self.xtrace {
            s.push_str("set -x\n");
        }
        if self.nounset {
            s.push_str("set -u\n");
        }
        s
    }

    /// Bir süreci (iş denetimi ayarlarıyla) başlatır.
    fn spawn_process(&mut self, c: &mut Command, io: Io, pgid: &mut u64, background: bool) -> larp::Result<u64> {
        c.fd(0, io.stdin).fd(1, io.stdout).fd(2, io.stderr);
        if self.job_control {
            // Her iş kendi süreç grubunda; ön plandaki iş terminali alır.
            c.reset_signals();
            if *pgid == 0 {
                c.new_group();
                if !background {
                    c.foreground();
                }
            } else {
                c.group(*pgid);
            }
        }
        if !background {
            self.cooked_tty();
        }
        io::flush();
        let child = c.spawn()?;
        if *pgid == 0 {
            *pgid = child.pid;
        }
        Ok(child.pid)
    }

    /// Kaynak metnini ayrı bir `lsh` sürecinde çalıştırır (boru hattının
    /// ortasındaki bileşik komutlar ve arka plan işleri için).
    fn spawn_lsh(&mut self, text: &str, io: Io, pgid: &mut u64, background: bool) -> larp::Result<u64> {
        let script = format!("{}{}", self.prelude(), text);
        let mut c = Command::new("/bin/lsh");
        c.arg("-c").arg(&script);
        self.spawn_process(&mut c, io, pgid, background)
    }

    fn stop(&self) -> bool {
        self.exit_requested.is_some() || !matches!(self.flow, Flow::None)
    }

    fn exec_list(&mut self, list: &List) {
        for ao in list {
            self.exec_andor(ao);
            if self.stop() {
                break;
            }
        }
    }

    fn exec_andor(&mut self, ao: &AndOr) {
        if ao.background && ao.items.len() > 1 {
            // `a && b &`: bütün liste tek bir arka plan işi
            let mut pgid = 0;
            let io = Io { stdin: if self.job_control { io::STDIN } else { self.null_in() }, ..self.io };
            match self.spawn_lsh(&ao.text, io, &mut pgid, true) {
                Ok(pid) => self.add_background_job(pgid, alloc::vec![pid], pid, ao.text.clone()),
                Err(e) => {
                    let _ = writeln!(FdWriter(self.io.stderr), "lsh: {e}");
                    self.status = 1;
                }
            }
            return;
        }
        let n = ao.items.len();
        for (k, (conn, p)) in ao.items.iter().enumerate() {
            let run = match conn {
                Connector::Always => true,
                Connector::IfOk => self.status == 0,
                Connector::IfFail => self.status != 0,
            };
            if !run {
                continue;
            }
            let last = k + 1 == n;
            if !last {
                self.cond_depth += 1;
            }
            self.exec_pipeline(p, ao.background);
            if !last {
                self.cond_depth -= 1;
            }
            if self.stop() {
                return;
            }
        }
    }

    /// Arka plan işleri için boş giriş (`/dev/null`).
    fn null_in(&mut self) -> usize {
        if self.null_fd.is_none() {
            self.null_fd = File::open_with("/dev/null", open::READ).ok();
        }
        self.null_fd.as_ref().map(File::fd).unwrap_or(io::STDIN)
    }

    fn add_background_job(&mut self, pgid: u64, pids: Vec<u64>, last_pid: u64, text: String) {
        let job = Job {
            id: self.next_job,
            pgid,
            pids: pids.clone(),
            line: format!("{text} &"),
            state: JobState::Running,
            tty_mode: None,
            last_status: None,
            last_pid,
        };
        self.next_job += 1;
        if self.interactive {
            println!("[{}] {}", job.id, pids.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(" "));
        }
        self.last_bg = Some(last_pid);
        self.vars.insert(String::from("!"), last_pid.to_string());
        self.jobs.push(job);
        self.status = 0;
    }

    /// Takma adları ilk sözcükte açar (yeniden ayrıştırarak).
    fn apply_alias(&self, words: &mut Vec<Word>, redirs: &mut Vec<Redir>) {
        let mut seen = Vec::new();
        while let Some(first) = words.first().and_then(Word::plain) {
            if seen.contains(&first) {
                break;
            }
            let Some(expansion) = self.aliases.get(&first) else { break };
            seen.push(first);
            let Ok(list) = parse::parse(expansion) else { break };
            let Some(ao) = list.into_iter().next() else { break };
            let Some((_, p)) = ao.items.into_iter().next() else { break };
            let Some(cmd) = p.cmds.into_iter().next() else { break };
            let CmdKind::Simple { words: mut aw, .. } = cmd.kind else { break };
            aw.extend(words.drain(1..));
            *words = aw;
            redirs.splice(0..0, cmd.redirs);
        }
    }

    /// Yönlendirmeleri açar: yeni G/Ç, açık dosyalar, silinecek geçici dosyalar.
    fn open_redirs(&mut self, redirs: &[Redir], base: Io) -> Result<(Io, Vec<File>, Vec<String>), String> {
        let mut io = base;
        let mut files = Vec::new();
        let mut temps = Vec::new();
        for r in redirs {
            if r.fd > 2 {
                return Err(String::from(dil!("yalnızca 0, 1, 2 yönlendirilebilir", "only 0, 1 and 2 can be redirected")));
            }
            match r.op {
                parse::RedirOp::HereDoc | parse::RedirOp::HereString => {
                    let mut body = self.expand_str(&r.target)?;
                    if r.op == parse::RedirOp::HereString {
                        body.push('\n');
                    }
                    let path = self.temp_path();
                    fs::write(&path, body.as_bytes()).map_err(|e| dil!(format!("geçici dosya: {e}" => "temporary file: {e}")))?;
                    let f = File::open_with(&path, open::READ).map_err(|e| dil!(format!("geçici dosya: {e}" => "temporary file: {e}")))?;
                    temps.push(path);
                    io.set(r.fd, f.fd());
                    files.push(f);
                }
                parse::RedirOp::Dup => {
                    let target = self.expand_str(&r.target)?;
                    let src = match target.parse::<usize>() {
                        Ok(0) => io.stdin,
                        Ok(1) => io.stdout,
                        Ok(2) => io.stderr,
                        _ => return Err(dil!(format!("{target}: geçersiz tanımlayıcı" => "{target}: invalid descriptor"))),
                    };
                    io.set(r.fd, src);
                }
                op => {
                    let fields = self.expand_fields(core::slice::from_ref(&r.target))?;
                    if fields.len() != 1 {
                        return Err(String::from(dil!("belirsiz yönlendirme hedefi", "ambiguous redirect target")));
                    }
                    let target = &fields[0];
                    let flags = match op {
                        parse::RedirOp::In => open::READ,
                        parse::RedirOp::Append => open::WRITE | open::CREATE | open::APPEND,
                        _ => open::WRITE | open::CREATE | open::TRUNCATE,
                    };
                    let f = File::open_with(target, flags).map_err(|e| format!("{target}: {e}"))?;
                    if op == parse::RedirOp::Both {
                        io.stdout = f.fd();
                        io.stderr = f.fd();
                    } else {
                        io.set(r.fd, f.fd());
                    }
                    files.push(f);
                }
            }
        }
        Ok((io, files, temps))
    }

    fn report(&self, msg: &str) {
        let _ = writeln!(FdWriter(self.io.stderr), "lsh: {msg}");
    }

    fn exec_pipeline(&mut self, p: &Pipeline, background: bool) {
        // Tek bileşik komut: kabuğun kendisinde
        if p.cmds.len() == 1 && !background && !matches!(p.cmds[0].kind, CmdKind::Simple { .. }) {
            self.exec_compound(&p.cmds[0]);
        } else {
            self.run_pipeline(p, background);
        }
        if p.negate {
            self.status = (self.status == 0) as i32;
        } else if self.errexit && self.cond_depth == 0 && self.status != 0 && self.exit_requested.is_none() {
            self.exit_requested = Some(self.status);
        }
    }

    fn run_pipeline(&mut self, p: &Pipeline, background: bool) {
        // `time` öneki
        if let Some(cmd) = p.cmds.first()
            && let CmdKind::Simple { words, assigns } = &cmd.kind
            && words.len() > 1
            && assigns.is_empty()
            && words[0].plain().as_deref() == Some("time")
        {
            let mut q = p.clone();
            if let CmdKind::Simple { words, .. } = &mut q.cmds[0].kind {
                words.remove(0);
            }
            let t0 = time::monotonic_ns();
            self.run_pipeline(&q, background);
            let dt = time::monotonic_ns() - t0;
            let _ = dil!(writeln!(
                FdWriter(self.io.stderr),
                "\x1b[90mgeçen süre: {}.{:03} s\x1b[0m" => "\x1b[90melapsed: {}.{:03} s\x1b[0m",
                dt / 1_000_000_000,
                (dt / 1_000_000) % 1000
            ));
            return;
        }

        let n = p.cmds.len();
        // Boru uçları: i. komutun çıkışı → (i+1). komutun girişi
        let mut pipes: Vec<(Option<File>, Option<File>)> = Vec::new();
        for _ in 1..n {
            match fs::pipe() {
                Ok((r, w)) => pipes.push((Some(r), Some(w))),
                Err(e) => {
                    self.report(&dil!(format!("boru oluşturulamadı: {e}" => "could not create a pipe: {e}")));
                    self.status = 1;
                    return;
                }
            }
        }
        let base_in = if background && !self.job_control { self.null_in() } else { self.io.stdin };

        let mut pids: Vec<u64> = Vec::new();
        let mut pgid: u64 = 0;
        let mut deferred: Vec<(usize, Deferred, Io)> = Vec::new();
        let mut last_status: Option<i32> = None;
        let mut owned_files: Vec<File> = Vec::new();
        let mut temps: Vec<String> = Vec::new();
        let mut last_external = false;

        for (i, cmd) in p.cmds.iter().enumerate() {
            let last = i + 1 == n;
            let io = Io {
                stdin: if i == 0 { base_in } else { pipes[i - 1].0.as_ref().unwrap().fd() },
                stdout: if last { self.io.stdout } else { pipes[i].1.as_ref().unwrap().fd() },
                stderr: self.io.stderr,
            };
            // Kabukta çalışabilir mi? (son komut, ön planda)
            let in_shell = last && !background;
            let CmdKind::Simple { assigns, words } = &cmd.kind else {
                if in_shell {
                    deferred.push((i, Deferred::Compound(cmd.clone()), io));
                } else {
                    match self.spawn_lsh(&cmd.text, io, &mut pgid, background) {
                        Ok(pid) => pids.push(pid),
                        Err(e) => {
                            self.report(&format!("{e}"));
                            if last {
                                last_status = Some(126);
                            }
                        }
                    }
                }
                continue;
            };
            let mut words = words.clone();
            let mut redirs = cmd.redirs.clone();
            self.apply_alias(&mut words, &mut redirs);
            // Ad genişletilmeden belliyse ve kabuğun kendisinde çalışmalıysa
            // (yerleşik ya da işlev, borunun ortasında): ayrı lsh süreci
            let plain_name = words.first().and_then(Word::plain);
            if !in_shell
                && let Some(name) = &plain_name
                && (is_builtin(name) || self.funcs.contains_key(name))
            {
                match self.spawn_lsh(&cmd.text, io, &mut pgid, background) {
                    Ok(pid) => pids.push(pid),
                    Err(e) => self.report(&format!("{e}")),
                }
                continue;
            }
            self.subst_status = None;
            let args = match self.expand_fields(&words) {
                Ok(a) => a,
                Err(e) => {
                    self.report(&e);
                    if last {
                        last_status = Some(1);
                    }
                    if !self.interactive && self.subshell_depth == 0 {
                        self.exit_requested = Some(1);
                    }
                    continue;
                }
            };
            let mut env_assigns: Vec<(String, String)> = Vec::new();
            let mut failed = false;
            for (name, w) in assigns {
                match self.expand_str(w) {
                    Ok(v) => env_assigns.push((name.clone(), v)),
                    Err(e) => {
                        self.report(&e);
                        failed = true;
                    }
                }
            }
            if failed {
                if last {
                    last_status = Some(1);
                }
                continue;
            }
            let (cio, files, tmp) = match self.open_redirs(&redirs, io) {
                Ok(x) => x,
                Err(e) => {
                    self.report(&e);
                    if last {
                        last_status = Some(1);
                    }
                    continue;
                }
            };
            temps.extend(tmp);
            if args.is_empty() {
                // Yalnızca atama (ve yönlendirme)
                if n == 1 && !background {
                    for (k, v) in &env_assigns {
                        if self.readonly.contains(k) {
                            self.report(&dil!(format!("{k}: salt okunur değişken" => "{k}: read-only variable")));
                            last_status = Some(1);
                            continue;
                        }
                        self.set_var(k, v);
                    }
                }
                owned_files.extend(files);
                if last && last_status.is_none() {
                    last_status = Some(self.subst_status.unwrap_or(0));
                }
                continue;
            }
            if self.xtrace {
                let mut line = String::from("+");
                for (k, v) in &env_assigns {
                    line.push_str(&format!(" {k}={}", quote_if_needed(v)));
                }
                for a in &args {
                    line.push(' ');
                    line.push_str(&quote_if_needed(a));
                }
                let _ = writeln!(FdWriter(self.io.stderr), "{line}");
            }
            let name = args[0].clone();
            if self.funcs.contains_key(&name) || is_builtin(&name) {
                if in_shell {
                    deferred.push((i, Deferred::Simple(args, env_assigns, files), cio));
                } else {
                    // Genişletmeden sonra yerleşik çıkan ad: ayrı lsh
                    match self.spawn_lsh(&cmd.text, io, &mut pgid, background) {
                        Ok(pid) => pids.push(pid),
                        Err(e) => self.report(&format!("{e}")),
                    }
                    owned_files.extend(files);
                }
                continue;
            }
            let Some(path) = resolve_command(&name) else {
                let _ = dil!(writeln!(FdWriter(cio.stderr), "lsh: {name}: komut bulunamadı" => "lsh: {name}: command not found"));
                if last {
                    last_status = Some(127);
                }
                owned_files.extend(files);
                continue;
            };
            if fs::is_dir(&path) {
                let _ = dil!(writeln!(FdWriter(cio.stderr), "lsh: {name}: bir dizin" => "lsh: {name}: is a directory"));
                if last {
                    last_status = Some(126);
                }
                owned_files.extend(files);
                continue;
            }
            let mut c = Command::new(&path);
            c.args(args[1..].iter().map(String::as_str));
            for (k, v) in &env_assigns {
                c.env(k, v);
            }
            match self.spawn_process(&mut c, cio, &mut pgid, background) {
                Ok(pid) => {
                    pids.push(pid);
                    if last {
                        last_external = true;
                    }
                }
                Err(e) => {
                    let _ = writeln!(FdWriter(cio.stderr), "lsh: {name}: {e}");
                    if last {
                        last_status = Some(126);
                    }
                }
            }
            owned_files.extend(files);
        }

        // Süreçlere verilen boru uçlarını kapat (okuyucular dosya sonunu görsün).
        let deferred_idx: Vec<usize> = deferred.iter().map(|d| d.0).collect();
        for i in 0..n {
            if deferred_idx.contains(&i) {
                continue;
            }
            if i > 0 {
                pipes[i - 1].0 = None;
            }
            if i + 1 < n {
                pipes[i].1 = None;
            }
        }
        drop(owned_files);

        // Kabukta çalışan komutlar (son komut ya da tek komut)
        for (i, d, io) in deferred {
            let saved = self.io;
            self.io = io;
            let st = match d {
                Deferred::Simple(args, assigns, files) => {
                    let st = self.run_simple_in_shell(&args, &assigns);
                    drop(files);
                    st
                }
                Deferred::Compound(cmd) => {
                    self.exec_compound(&cmd);
                    self.status
                }
            };
            self.io = saved;
            if i + 1 == n {
                last_status = Some(st);
            }
            if i > 0 {
                pipes[i - 1].0 = None;
            }
            if i + 1 < n {
                pipes[i].1 = None;
            }
        }
        drop(pipes);
        for t in temps {
            let _ = fs::remove(&t);
        }

        if pids.is_empty() {
            self.status = last_status.unwrap_or(0);
            return;
        }
        let last_pid = *pids.last().unwrap();
        if background {
            self.add_background_job(pgid, pids, last_pid, p.text.clone());
            return;
        }
        let job = Job {
            id: self.next_job,
            pgid,
            pids,
            line: p.text.clone(),
            state: JobState::Running,
            tty_mode: None,
            last_status: None,
            last_pid,
        };
        let code = self.foreground_job(job, false);
        if self.jobs.last().is_some_and(|j| j.last_pid == last_pid) {
            // Durduruldu: iş numarası tüketildi.
            self.next_job += 1;
        }
        self.status = if last_external { code } else { last_status.unwrap_or(code) };
    }

    /// Yerleşik komut ya da işlevi kabukta çalıştırır (önündeki atamalar
    /// geçici olarak uygulanır).
    fn run_simple_in_shell(&mut self, args: &[String], assigns: &[(String, String)]) -> i32 {
        let mut saved = Vec::new();
        for (k, v) in assigns {
            saved.push((k.clone(), self.vars.get(k).cloned()));
            self.vars.insert(k.clone(), v.clone());
        }
        let st = if self.funcs.contains_key(&args[0]) {
            self.call_function(args);
            self.status
        } else {
            let io = self.io;
            self.builtin(args, io)
        };
        for (k, old) in saved.into_iter().rev() {
            match old {
                Some(v) => {
                    self.vars.insert(k, v);
                }
                None => {
                    self.vars.remove(&k);
                }
            }
        }
        st
    }

    fn call_function(&mut self, args: &[String]) {
        let Some((body, _)) = self.funcs.get(&args[0]).cloned() else { return };
        if self.func_depth >= 200 {
            self.report(&dil!(format!("{}: işlev çağrıları çok derin" => "{}: function calls nested too deeply", args[0])));
            self.status = 1;
            return;
        }
        let saved_params = core::mem::replace(&mut self.params, args[1..].to_vec());
        self.locals.push(Vec::new());
        self.func_depth += 1;
        let loops = core::mem::replace(&mut self.loop_depth, 0);
        self.exec_compound(&body);
        self.loop_depth = loops;
        if matches!(self.flow, Flow::Return) {
            self.flow = Flow::None;
        }
        self.func_depth -= 1;
        for (k, old) in self.locals.pop().unwrap_or_default().into_iter().rev() {
            match old {
                Some(v) => {
                    self.vars.insert(k, v);
                }
                None => {
                    self.vars.remove(&k);
                }
            }
        }
        self.params = saved_params;
    }

    /// Döngü gövdesinden sonra `break`/`continue` durumunu işler; döngüden
    /// çıkılmalıysa `true`.
    fn loop_should_exit(&mut self) -> bool {
        if self.exit_requested.is_some() {
            return true;
        }
        match self.flow {
            Flow::None => false,
            Flow::Return | Flow::Interrupt => true,
            Flow::Break(n) => {
                self.flow = if n > 1 { Flow::Break(n - 1) } else { Flow::None };
                true
            }
            Flow::Continue(n) => {
                if n > 1 {
                    self.flow = Flow::Continue(n - 1);
                    true
                } else {
                    self.flow = Flow::None;
                    false
                }
            }
        }
    }

    /// Koşul listesi: `set -e` burada çıkış yaptırmaz.
    fn exec_cond(&mut self, list: &List) -> bool {
        self.cond_depth += 1;
        self.exec_list(list);
        self.cond_depth -= 1;
        self.status == 0
    }

    /// Bileşik komutu (yönlendirmeleriyle) kabukta çalıştırır.
    fn exec_compound(&mut self, cmd: &Cmd) {
        let (io, files, temps) = match self.open_redirs(&cmd.redirs, self.io) {
            Ok(x) => x,
            Err(e) => {
                self.report(&e);
                self.status = 1;
                return;
            }
        };
        let saved = core::mem::replace(&mut self.io, io);
        match &cmd.kind {
            CmdKind::Simple { .. } => {
                let p = Pipeline { negate: false, cmds: alloc::vec![cmd.clone()], text: cmd.text.clone() };
                self.run_pipeline(&p, false);
            }
            CmdKind::Group(l) => self.exec_list(l),
            CmdKind::Subshell(l) => self.subshell(|sh| sh.exec_list(l)),
            CmdKind::If { branches, els } => {
                let mut matched = false;
                for (c, b) in branches {
                    let ok = self.exec_cond(c);
                    if self.stop() {
                        matched = true;
                        break;
                    }
                    if ok {
                        self.exec_list(b);
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    match els {
                        Some(e) => self.exec_list(e),
                        None => self.status = 0,
                    }
                }
            }
            CmdKind::Loop { cond, body, until } => {
                self.loop_depth += 1;
                self.active_loops += 1;
                let mut st = 0;
                loop {
                    let ok = self.exec_cond(cond);
                    if self.stop() {
                        self.loop_should_exit();
                        break;
                    }
                    if ok == *until {
                        break;
                    }
                    self.exec_list(body);
                    st = self.status;
                    if self.loop_should_exit() {
                        break;
                    }
                }
                self.loop_depth -= 1;
                self.active_loops -= 1;
                if self.exit_requested.is_none() && !matches!(self.flow, Flow::Return | Flow::Interrupt) {
                    self.status = st;
                }
            }
            CmdKind::For { var, items, body } => {
                let values = match items {
                    Some(ws) => match self.expand_fields(ws) {
                        Ok(v) => v,
                        Err(e) => {
                            self.report(&e);
                            self.status = 1;
                            self.io = saved;
                            return;
                        }
                    },
                    None => self.params.clone(),
                };
                self.loop_depth += 1;
                self.active_loops += 1;
                let mut st = 0;
                for v in values {
                    self.set_var(var, &v);
                    self.exec_list(body);
                    st = self.status;
                    if self.loop_should_exit() {
                        break;
                    }
                }
                self.loop_depth -= 1;
                self.active_loops -= 1;
                if self.exit_requested.is_none() && !matches!(self.flow, Flow::Return | Flow::Interrupt) {
                    self.status = st;
                }
            }
            CmdKind::ForArith { init, cond, step, body } => {
                self.loop_depth += 1;
                self.active_loops += 1;
                let mut st = 0;
                let r: Result<(), String> = (|| {
                    if !init.trim().is_empty() {
                        self.arith(init)?;
                    }
                    loop {
                        if !cond.trim().is_empty() && self.arith(cond)? == 0 {
                            break;
                        }
                        self.exec_list(body);
                        st = self.status;
                        if self.loop_should_exit() {
                            break;
                        }
                        if !step.trim().is_empty() {
                            self.arith(step)?;
                        }
                    }
                    Ok(())
                })();
                self.loop_depth -= 1;
                self.active_loops -= 1;
                match r {
                    Err(e) => {
                        self.report(&e);
                        self.status = 1;
                    }
                    Ok(()) => {
                        if self.exit_requested.is_none() && !matches!(self.flow, Flow::Return | Flow::Interrupt) {
                            self.status = st;
                        }
                    }
                }
            }
            CmdKind::Case { word, arms } => match self.expand_str(word) {
                Err(e) => {
                    self.report(&e);
                    self.status = 1;
                }
                Ok(s) => {
                    let s: Vec<char> = s.chars().collect();
                    self.status = 0;
                    'arms: for (pats, body) in arms {
                        for p in pats {
                            match self.expand_pattern(p) {
                                Ok(pat) if parse::glob_match(&pat, &s) => {
                                    self.exec_list(body);
                                    break 'arms;
                                }
                                Ok(_) => {}
                                Err(e) => {
                                    self.report(&e);
                                    self.status = 1;
                                    break 'arms;
                                }
                            }
                        }
                    }
                }
            },
            CmdKind::Arith(src) => match self.arith(src) {
                Ok(v) => self.status = (v == 0) as i32,
                Err(e) => {
                    self.report(&format!("(( {} )): {e}", src.trim()));
                    self.status = 1;
                }
            },
            CmdKind::Func { name, body } => {
                self.funcs.insert(name.clone(), (body.clone(), cmd.text.clone()));
                self.status = 0;
            }
        }
        self.io = saved;
        drop(files);
        for t in temps {
            let _ = fs::remove(&t);
        }
    }

    /// Bir metni (betik, `-c`, `source`, `eval`) çalıştırır: tamamlanan her
    /// komut hemen çalışır (sonraki satırlardaki sözdizimi hatası öncekileri
    /// engellemez).
    fn run_source(&mut self, text: &str) {
        let mut acc = String::new();
        let mut lines = text.split_inclusive('\n').peekable();
        while let Some(line) = lines.next() {
            acc.push_str(line);
            if !line.ends_with('\n') {
                acc.push('\n');
            }
            match parse::parse(&acc) {
                Err(parse::Error::Incomplete) if lines.peek().is_some() => continue,
                Err(e) => {
                    self.report(&dil!(format!("sözdizimi hatası: {}" => "syntax error: {}", syntax_text(&e))));
                    self.status = 2;
                    if !self.interactive {
                        self.exit_requested.get_or_insert(2);
                    }
                    return;
                }
                Ok(list) => {
                    acc.clear();
                    self.exec_list(&list);
                    if self.exit_requested.is_some() || matches!(self.flow, Flow::Return | Flow::Interrupt) {
                        return;
                    }
                    if self.loop_depth == 0 {
                        // Döngü dışında break/continue: yok sayılır
                        self.flow = Flow::None;
                    }
                }
            }
        }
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
    fn builtin(&mut self, args: &[String], io: Io) -> i32 {
        let mut out = FdWriter(io.stdout);
        let mut err = FdWriter(io.stderr);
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
                            let _ = dil!(writeln!(err, "cd: önceki dizin yok" => "cd: no previous directory"));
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
                let code = rest.first().and_then(|s| s.parse::<i64>().ok()).map(|v| (v & 0xFF) as i32).unwrap_or(self.status);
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
            "set" | "export" | "readonly" if rest.is_empty() || rest == ["-p"] => {
                for (k, v) in &self.vars {
                    if args[0] == "export" && env::var(k).is_none() {
                        continue;
                    }
                    if args[0] == "readonly" && !self.readonly.contains(k) {
                        continue;
                    }
                    let _ = writeln!(out, "{k}={}", quote_if_needed(v));
                }
                0
            }
            "set" if rest.first().is_some_and(|a| a.starts_with(['-', '+'])) => {
                let mut i = 0;
                while let Some(a) = rest.get(i) {
                    if *a == "--" {
                        self.params = rest[i + 1..].iter().map(|s| String::from(*s)).collect();
                        return 0;
                    }
                    let (on, flags) = match a.strip_prefix('-') {
                        Some(f) => (true, f),
                        None => (false, &a[1..]),
                    };
                    if flags == "o" {
                        let opt = rest.get(i + 1).copied().unwrap_or("");
                        match opt {
                            "errexit" => self.errexit = on,
                            "xtrace" => self.xtrace = on,
                            "nounset" => self.nounset = on,
                            _ => {
                                let _ = dil!(writeln!(err, "set: {opt}: bilinmeyen seçenek" => "set: {opt}: unknown option"));
                                return 2;
                            }
                        }
                        i += 2;
                        continue;
                    }
                    for f in flags.chars() {
                        match f {
                            'e' => self.errexit = on,
                            'x' => self.xtrace = on,
                            'u' => self.nounset = on,
                            _ => {
                                let _ = dil!(writeln!(err, "set: -{f}: bilinmeyen seçenek (e, x, u)" => "set: -{f}: unknown option (e, x, u)"));
                                return 2;
                            }
                        }
                    }
                    i += 1;
                    if i < rest.len() && !rest[i].starts_with(['-', '+']) {
                        self.params = rest[i..].iter().map(|s| String::from(*s)).collect();
                        return 0;
                    }
                }
                0
            }
            "set" | "export" | "readonly" | "local" => {
                if args[0] == "local" && self.func_depth == 0 {
                    let _ = dil!(writeln!(err, "local: yalnızca işlev içinde kullanılabilir" => "local: can only be used inside a function"));
                    return 1;
                }
                let mut st = 0;
                for a in &rest {
                    let (n, v) = match is_assignment(a) {
                        Some((n, v)) => (n, Some(v)),
                        None if parse::is_name(a) && args[0] != "set" => (*a, None),
                        None => {
                            let _ = dil!(writeln!(err, "{}: geçersiz atama: {a}" => "{}: invalid assignment: {a}", args[0]));
                            st = 1;
                            continue;
                        }
                    };
                    if self.readonly.contains(n) && v.is_some() {
                        let _ = dil!(writeln!(err, "{}: {n}: salt okunur değişken" => "{}: {n}: read-only variable", args[0]));
                        st = 1;
                        continue;
                    }
                    if args[0] == "local"
                        && let Some(frame) = self.locals.last_mut()
                        && !frame.iter().any(|(k, _)| k == n)
                    {
                        frame.push((String::from(n), self.vars.get(n).cloned()));
                    }
                    match v {
                        Some(v) => {
                            self.vars.insert(String::from(n), String::from(v));
                            if args[0] == "export" || env::var(n).is_some() {
                                env::set_var(n, v);
                            }
                        }
                        None if args[0] == "export" => {
                            let v = self.vars.get(n).cloned().unwrap_or_default();
                            self.vars.insert(String::from(n), v.clone());
                            env::set_var(n, &v);
                        }
                        None if args[0] == "local" => {
                            self.vars.insert(String::from(n), String::new());
                        }
                        None => {}
                    }
                    if args[0] == "readonly" {
                        self.readonly.insert(String::from(n));
                    }
                }
                st
            }
            "unset" => {
                let funcs = rest.first() == Some(&"-f");
                let mut st = 0;
                for a in rest.iter().filter(|a| !a.starts_with('-')) {
                    if funcs {
                        self.funcs.remove(*a);
                    } else if self.readonly.contains(*a) {
                        let _ = dil!(writeln!(err, "unset: {a}: salt okunur değişken" => "unset: {a}: read-only variable"));
                        st = 1;
                    } else {
                        self.vars.remove(*a);
                        env::remove_var(a);
                    }
                }
                st
            }
            "return" | "break" | "continue" => {
                let n: Option<i64> = match rest.first() {
                    None => None,
                    Some(s) => match s.parse() {
                        Ok(v) => Some(v),
                        Err(_) => {
                            let _ = dil!(writeln!(err, "{}: {s}: sayı bekleniyordu" => "{}: {s}: number expected", args[0]));
                            return 2;
                        }
                    },
                };
                if args[0] == "return" {
                    self.flow = Flow::Return;
                    return n.map(|v| (v & 0xFF) as i32).unwrap_or(self.status);
                }
                if self.loop_depth == 0 {
                    let _ = dil!(writeln!(err, "{}: yalnızca döngü içinde anlamlı" => "{}: only meaningful inside a loop", args[0]));
                    return 1;
                }
                let n = n.unwrap_or(1).max(1) as u32;
                self.flow = if args[0] == "break" { Flow::Break(n) } else { Flow::Continue(n) };
                0
            }
            "shift" => {
                let n: usize = rest.first().and_then(|s| s.parse().ok()).unwrap_or(1);
                if n > self.params.len() {
                    return 1;
                }
                self.params.drain(..n);
                0
            }
            "let" => {
                let mut v = 0;
                for a in &rest {
                    match self.arith(a) {
                        Ok(x) => v = x,
                        Err(e) => {
                            let _ = writeln!(err, "let: {e}");
                            return 1;
                        }
                    }
                }
                (v == 0) as i32
            }
            "eval" => {
                let text = rest.join(" ");
                self.run_source(&text);
                self.status
            }
            "read" => self.builtin_read(&rest, io),
            "printf" => match printf(&rest) {
                Ok(s) => {
                    let _ = write!(out, "{s}");
                    0
                }
                Err(e) => {
                    let _ = writeln!(err, "printf: {e}");
                    1
                }
            },
            "test" | "[" => {
                let mut a: Vec<&str> = rest.clone();
                if args[0] == "[" {
                    if a.last() != Some(&"]") {
                        let _ = dil!(writeln!(err, "[: eksik `]`" => "[: missing `]`"));
                        return 2;
                    }
                    a.pop();
                }
                match test_eval(&a) {
                    Ok(true) => 0,
                    Ok(false) => 1,
                    Err(e) => {
                        let _ = writeln!(err, "{}: {e}", args[0]);
                        2
                    }
                }
            }
            ":" => 0,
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
                                let _ = dil!(writeln!(err, "alias: {a}: bulunamadı" => "alias: {a}: not found"));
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
                        let _ = dil!(writeln!(out, "{a}: '{v}' için takma ad" => "{a}: alias for '{v}'"));
                    } else if let Some((_, text)) = self.funcs.get(*a) {
                        let _ = dil!(writeln!(out, "{a}: bir işlev\n{text}" => "{a}: a function\n{text}"));
                    } else if is_builtin(a) {
                        let _ = dil!(writeln!(out, "{a}: kabuğun yerleşik komutu" => "{a}: a shell builtin"));
                    } else if let Some(p) = resolve_command(a) {
                        let _ = writeln!(out, "{a}: {p}");
                    } else {
                        let _ = dil!(writeln!(err, "{a}: bulunamadı" => "{a}: not found"));
                        st = 1;
                    }
                }
                st
            }
            "source" | "." => match rest.first() {
                Some(f) => match fs::read_to_string(f) {
                    Ok(s) => {
                        let saved = (rest.len() > 1).then(|| {
                            core::mem::replace(&mut self.params, rest[1..].iter().map(|s| String::from(*s)).collect())
                        });
                        self.func_depth += 1;
                        self.run_source(&s);
                        self.func_depth -= 1;
                        if matches!(self.flow, Flow::Return) {
                            self.flow = Flow::None;
                        }
                        if let Some(p) = saved {
                            self.params = p;
                        }
                        self.status
                    }
                    Err(e) => {
                        let _ = writeln!(err, "source: {f}: {e}");
                        1
                    }
                },
                None => {
                    let _ = dil!(writeln!(err, "source: dosya adı gerekli" => "source: file name required"));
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
                        JobState::Running => String::from(dil!("çalışıyor", "running")),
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
                        if io.stdout == io::STDOUT {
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
                            let _ = dil!(writeln!(err, "bg: [{}] zaten arka planda çalışıyor" => "bg: [{}] is already running in the background", job.id));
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
                        let _ = dil!(writeln!(err, "exec: {}: komut bulunamadı" => "exec: {}: command not found", rest[0]));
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
            "true" | "time" => 0,
            "false" => 1,
            "help" => {
                let _ = dil!(writeln!(out, "\x1b[1mlsh\x1b[0m — Larp kabuğu\n\nYerleşik komutlar:" => "\x1b[1mlsh\x1b[0m — the Larp shell\n\nBuilt-in commands:"));
                for (n, d) in builtins() {
                    let _ = writeln!(out, "  \x1b[1;32m{n:<9}\x1b[0m {d}");
                }
                let _ = dil!(writeln!(out, "\nProgramlar (/bin):" => "\nPrograms (/bin):"));
                if let Ok(entries) = fs::read_dir("/bin") {
                    let names: Vec<String> = entries.into_iter().map(|e| e.name).collect();
                    let _ = writeln!(out, "  {}", names.join("  "));
                }
                let _ = dil!(writeln!(
                    out,
                    "\nSözdizimi: a | b, a > dosya, a >> dosya, a < dosya, a 2>&1, a <<SON, a && b, a || b, a; b, a &\n\
                     Betik: if/then/elif/else/fi, while/until … do … done, for x in …; do … done, case … esac,\n\
                     ad() {{ … }}, $(komut), $((1 + 2)), ${{AD:-varsayılan}}, ${{AD#önek}}, ${{#AD}}, $1 $# $@\n\
                     Değişkenler: AD=değer, $AD, $?, $$  ·  Joker: *.txt, [a-z]*  ·  Kısayollar: ↑/↓ geçmiş, Tab tamamla,\n\
                     Ctrl+A/E satır başı/sonu, Ctrl+U/K/W sil, Ctrl+L ekranı temizle, Ctrl+C iptal, Ctrl+D çık\n\
                     İşler: Ctrl+Z durdur, fg/bg sürdür, jobs listele, kill %1 sonlandır" => "\nSyntax: a | b, a > file, a >> file, a < file, a 2>&1, a <<END, a && b, a || b, a; b, a &\n\
                     Scripts: if/then/elif/else/fi, while/until … do … done, for x in …; do … done, case … esac,\n\
                     name() {{ … }}, $(command), $((1 + 2)), ${{NAME:-default}}, ${{NAME#prefix}}, ${{#NAME}}, $1 $# $@\n\
                     Variables: NAME=value, $NAME, $?, $$  ·  Wildcards: *.txt, [a-z]*  ·  Keys: ↑/↓ history, Tab complete,\n\
                     Ctrl+A/E start/end of line, Ctrl+U/K/W delete, Ctrl+L clear screen, Ctrl+C cancel, Ctrl+D quit\n\
                     Jobs: Ctrl+Z stop, fg/bg continue, jobs list, kill %1 end"
                ));
                0
            }
            other => {
                let _ = dil!(writeln!(err, "lsh: {other}: bilinmeyen yerleşik komut" => "lsh: {other}: unknown builtin"));
                1
            }
        };
        if io.stdout == io::STDOUT {
            io::flush();
        }
        r
    }

    /// Durdurulmuş işler varken ilk çıkış denemesinde uyarır.
    fn may_exit(&mut self) -> bool {
        self.reap_jobs();
        if self.jobs.iter().any(|j| matches!(j.state, JobState::Stopped(_))) && !self.warned_stopped {
            self.warned_stopped = true;
            dil!(println!("lsh: durdurulmuş işler var (çıkmak için yeniden deneyin, görmek için: jobs)" => "lsh: there are stopped jobs (try again to exit, to see them: jobs)"));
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
                        let _ = dil!(writeln!(err, "kill: geçersiz sinyal" => "kill: invalid signal"));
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
            let _ = dil!(writeln!(err, "kullanım: kill [-SİNYAL] %iş|pid|-pgid... (kill -l: sinyaller)" => "usage: kill [-SIGNAL] %job|pid|-pgid... (kill -l: signals)"));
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
                        let _ = dil!(writeln!(err, "kill: {t}: geçersiz hedef" => "kill: {t}: invalid target"));
                        st = 1;
                        continue;
                    }
                }
            } else {
                match t.parse::<u64>() {
                    Ok(p) => process::signal(p, sig),
                    // Süreç adı: o adı taşıyan bütün süreçler (/bin/kill gibi)
                    Err(_) if !t.is_empty() && !t.contains('/') => {
                        let me = process::getpid();
                        let pids: Vec<u64> = process::list()
                            .unwrap_or_default()
                            .iter()
                            .filter(|i| process::proc_name(i) == t && i.pid as u64 != me)
                            .map(|i| i.pid as u64)
                            .collect();
                        if pids.is_empty() {
                            let _ = dil!(writeln!(err, "kill: {t}: böyle bir süreç yok" => "kill: {t}: no such process"));
                            st = 1;
                            continue;
                        }
                        pids.iter().try_for_each(|&p| process::signal(p, sig))
                    }
                    Err(_) => {
                        let _ = dil!(writeln!(err, "kill: {t}: geçersiz hedef (pid, ad, %iş ya da -pgid)" => "kill: {t}: invalid target (pid, name, %job or -pgid)"));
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

    fn interactive_loop(&mut self) -> i32 {
        self.interactive = true;
        let hist = self.history_path();
        self.editor.load_history(&hist);
        self.init_job_control();
        // Tamamlanmamış komut (ör. `if` sonrası): devam satırları birikir
        let mut acc = String::new();
        loop {
            if acc.is_empty() {
                self.reap_jobs();
            }
            let prompt = if acc.is_empty() {
                self.prompt()
            } else {
                self.vars.get("PS2").cloned().unwrap_or_else(|| String::from("> "))
            };
            let mut editor = core::mem::replace(&mut self.editor, Editor::new());
            let r = editor.read_line(&prompt, self);
            self.editor = editor;
            match r {
                ReadResult::Line(line) => {
                    if acc.is_empty() && line.trim().is_empty() {
                        continue;
                    }
                    if !line.trim().is_empty() {
                        self.editor.add_history(&line);
                    }
                    acc.push_str(&line);
                    acc.push('\n');
                    let list = match parse::parse(&acc) {
                        Err(parse::Error::Incomplete) => continue,
                        Err(e) => {
                            self.report(&dil!(format!("sözdizimi hatası: {}" => "syntax error: {}", syntax_text(&e))));
                            self.status = 2;
                            acc.clear();
                            continue;
                        }
                        Ok(l) => l,
                    };
                    acc.clear();
                    self.exec_list(&list);
                    self.flow = Flow::None;
                    if let Some(code) = self.exit_requested.take() {
                        if !self.may_exit() {
                            continue;
                        }
                        self.editor.save_history(&hist);
                        self.hangup_jobs();
                        return code;
                    }
                }
                ReadResult::Interrupted => {
                    acc.clear();
                    self.status = 130;
                }
                ReadResult::Eof if !acc.is_empty() => {
                    self.report(dil!("sözdizimi hatası: beklenmedik dosya sonu", "syntax error: unexpected end of file"));
                    acc.clear();
                    self.status = 2;
                }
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
            sh.run_source(&s);
        }
    }
    match args.get(1).copied() {
        Some("-c") => {
            let cmd = args.get(2).copied().unwrap_or("");
            if let Some(a0) = args.get(3) {
                sh.arg0 = String::from(*a0);
            }
            sh.params = args.iter().skip(4).map(|s| String::from(*s)).collect();
            sh.run_source(cmd);
            io::flush();
            sh.exit_requested.unwrap_or(sh.status)
        }
        Some(script) => match fs::read_to_string(script) {
            Ok(s) => {
                sh.arg0 = String::from(script);
                sh.params = args[2..].iter().map(|s| String::from(*s)).collect();
                sh.run_source(&s);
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
                sh.run_source(&s);
            }
            sh.interactive_loop()
        }
        None => {
            // Standart girişten betik: tamamlanan her komut hemen çalışır
            let mut acc = String::new();
            while let Some(line) = io::read_line() {
                acc.push_str(&line);
                acc.push('\n');
                match parse::parse(&acc) {
                    Err(parse::Error::Incomplete) => continue,
                    Err(e) => {
                        sh.report(&dil!(format!("sözdizimi hatası: {}" => "syntax error: {}", syntax_text(&e))));
                        sh.status = 2;
                        break;
                    }
                    Ok(list) => {
                        acc.clear();
                        sh.exec_list(&list);
                        sh.flow = Flow::None;
                    }
                }
                if sh.exit_requested.is_some() {
                    break;
                }
            }
            if !acc.trim().is_empty() && sh.exit_requested.is_none() {
                sh.report(dil!("sözdizimi hatası: beklenmedik dosya sonu", "syntax error: unexpected end of file"));
                sh.status = 2;
            }
            io::flush();
            sh.exit_requested.unwrap_or(sh.status)
        }
    }
}

/// Durdurma sinyalinin kullanıcıya gösterimi
fn stop_text(sig: u32) -> &'static str {
    match sig {
        signal::SIGTTIN => dil!("durdu (terminal girişi)", "stopped (terminal input)"),
        signal::SIGTTOU => dil!("durdu (terminal çıkışı)", "stopped (terminal output)"),
        signal::SIGSTOP => dil!("durdu (SIGSTOP)", "stopped (SIGSTOP)"),
        _ => dil!("durdu", "stopped"),
    }
}

/// Bitmiş işin gösterimi: "bitti", "çıkış 3", "bellek hatası"...
fn exit_text(code: i32) -> String {
    match WaitStatus::Exited(code).signal() {
        Some(sig) => format!("{} ({})", signal::describe(sig), &signal::name(sig)[3..]),
        None if code == 0 => String::from(dil!("bitti", "done")),
        None => dil!(format!("çıkış {code}" => "exit {code}")),
    }
}

impl Shell {
    /// `read [-r] [-p istem] [-d ayraç] [ad...]`: bir satır okur ve alanlara böler.
    fn builtin_read(&mut self, rest: &[&str], io: Io) -> i32 {
        let mut raw = false;
        let mut prompt = None;
        let mut delim = b'\n';
        let mut names: Vec<&str> = Vec::new();
        let mut i = 0;
        while i < rest.len() {
            match rest[i] {
                "-r" => raw = true,
                "-p" => {
                    prompt = rest.get(i + 1).copied();
                    i += 1;
                }
                "-d" => {
                    delim = rest.get(i + 1).and_then(|d| d.bytes().next()).unwrap_or(0);
                    i += 1;
                }
                a if a.starts_with('-') && names.is_empty() && a.len() > 1 => {
                    let _ = dil!(writeln!(FdWriter(io.stderr), "read: {a}: bilinmeyen seçenek" => "read: {a}: unknown option"));
                    return 2;
                }
                a => names.push(a),
            }
            i += 1;
        }
        let on_tty = tty::is_tty(io.stdin);
        if let Some(p) = prompt
            && on_tty
        {
            let _ = write!(FdWriter(io.stderr), "{p}");
        }
        io::flush();
        let restore = on_tty && self.interactive && self.tty_mode.is_none();
        if restore {
            self.cooked_tty();
        }
        let mut line = Vec::new();
        let mut eof = false;
        let mut b = [0u8; 1];
        loop {
            match larp::sys::read(io.stdin, &mut b) {
                Ok(1) => {
                    if b[0] == delim {
                        break;
                    }
                    if !raw && b[0] == b'\\' {
                        // Kaçış: sonraki bayt olduğu gibi; satır sonu devam eder
                        match larp::sys::read(io.stdin, &mut b) {
                            Ok(1) if b[0] == b'\n' => continue,
                            Ok(1) => {
                                line.push(0x01);
                                line.push(b[0]);
                                continue;
                            }
                            _ => {
                                eof = true;
                                break;
                            }
                        }
                    }
                    line.push(b[0]);
                }
                Err(e) if e.0 == larp::abi::errno::EINTR => {
                    eof = true;
                    break;
                }
                _ => {
                    eof = true;
                    break;
                }
            }
        }
        if restore {
            self.restore_tty();
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        if names.is_empty() {
            self.set_var("REPLY", &text.replace('\u{1}', ""));
        } else {
            // Kaçışlı karakterler (0x01 ile işaretli) ayırıcı sayılmaz.
            let chars: Vec<char> = text.chars().collect();
            let mut pos = 0;
            let skip_ws = |pos: &mut usize| {
                while *pos < chars.len() && is_ifs(chars[*pos]) {
                    *pos += 1;
                }
            };
            for (k, name) in names.iter().enumerate() {
                skip_ws(&mut pos);
                let mut v = String::new();
                if k + 1 == names.len() {
                    let mut end = chars.len();
                    while end > pos && is_ifs(chars[end - 1]) && !(end >= 2 && chars[end - 2] == '\u{1}') {
                        end -= 1;
                    }
                    let mut j = pos;
                    while j < end {
                        if chars[j] != '\u{1}' {
                            v.push(chars[j]);
                        }
                        j += 1;
                    }
                    pos = end;
                } else {
                    while pos < chars.len() && !is_ifs(chars[pos]) {
                        if chars[pos] == '\u{1}' {
                            pos += 1;
                            if pos < chars.len() {
                                v.push(chars[pos]);
                            }
                        } else {
                            v.push(chars[pos]);
                        }
                        pos += 1;
                    }
                }
                if !parse::is_name(name) {
                    let _ = dil!(writeln!(FdWriter(io.stderr), "read: `{name}`: geçersiz değişken adı" => "read: `{name}`: invalid variable name"));
                    return 2;
                }
                self.set_var(name, &v);
            }
        }
        if eof && line.is_empty() || eof { 1 } else { 0 }
    }
}

/// `test` / `[` ifadesi.
fn test_eval(a: &[&str]) -> Result<bool, String> {
    let mut i = 0;
    let v = test_or(a, &mut i)?;
    if i != a.len() {
        return Err(dil!(format!("`{}`: beklenmeyen argüman" => "`{}`: unexpected argument", a[i])));
    }
    Ok(v)
}

fn test_or(a: &[&str], i: &mut usize) -> Result<bool, String> {
    let mut v = test_and(a, i)?;
    while a.get(*i) == Some(&"-o") {
        *i += 1;
        let r = test_and(a, i)?;
        v = v || r;
    }
    Ok(v)
}

fn test_and(a: &[&str], i: &mut usize) -> Result<bool, String> {
    let mut v = test_not(a, i)?;
    while a.get(*i) == Some(&"-a") {
        *i += 1;
        let r = test_not(a, i)?;
        v = v && r;
    }
    Ok(v)
}

fn test_not(a: &[&str], i: &mut usize) -> Result<bool, String> {
    // `! x` (tek başına `!` bir dizedir)
    if a.get(*i) == Some(&"!") && *i + 1 < a.len() {
        *i += 1;
        return test_not(a, i).map(|v| !v);
    }
    test_primary(a, i)
}

fn is_binop(s: &str) -> bool {
    matches!(s, "=" | "==" | "!=" | "<" | ">" | "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" | "-nt" | "-ot" | "-ef")
}

fn test_primary(a: &[&str], i: &mut usize) -> Result<bool, String> {
    let Some(&x) = a.get(*i) else { return Ok(false) };
    // İkili işleç
    if let Some(&op) = a.get(*i + 1)
        && is_binop(op)
        && let Some(&y) = a.get(*i + 2)
    {
        *i += 3;
        let num = |s: &str| -> Result<i64, String> { s.trim().parse().map_err(|_| dil!(format!("{s}: tamsayı bekleniyordu" => "{s}: integer expected"))) };
        let mtime = |p: &str| fs::metadata(p).ok().map(|m| m.mtime);
        return Ok(match op {
            "=" | "==" => x == y,
            "!=" => x != y,
            "<" => x < y,
            ">" => x > y,
            "-eq" => num(x)? == num(y)?,
            "-ne" => num(x)? != num(y)?,
            "-lt" => num(x)? < num(y)?,
            "-le" => num(x)? <= num(y)?,
            "-gt" => num(x)? > num(y)?,
            "-ge" => num(x)? >= num(y)?,
            "-nt" => mtime(x) > mtime(y),
            "-ot" => mtime(x) < mtime(y),
            _ => fs::metadata(x).ok().map(|m| m.inode) == fs::metadata(y).ok().map(|m| m.inode) && fs::exists(x),
        });
    }
    if x == "(" {
        *i += 1;
        let v = test_or(a, i)?;
        if a.get(*i) != Some(&")") {
            return Err(String::from(dil!("`)` bekleniyordu", "`)` expected")));
        }
        *i += 1;
        return Ok(v);
    }
    if x.len() == 2
        && x.starts_with('-')
        && let Some(&p) = a.get(*i + 1)
    {
        let meta = || fs::metadata(p).ok();
        let me = larp::users::euid();
        let perm = |bit: u32| {
            meta().is_some_and(|m| {
                if me == 0 {
                    // Kök: çalıştırma için en az bir x biti gerekir
                    return bit != 1 || m.mode & 0o111 != 0;
                }
                let shift = if m.uid == me { 6 } else if m.gid == larp::users::egid() { 3 } else { 0 };
                (m.mode >> shift) & bit != 0
            })
        };
        let r = match &x[1..] {
            "e" => Some(fs::exists(p)),
            "f" => Some(fs::exists(p) && !fs::is_dir(p)),
            "d" => Some(fs::is_dir(p)),
            "s" => Some(meta().is_some_and(|m| m.size > 0)),
            "r" => Some(perm(4)),
            "w" => Some(perm(2)),
            "x" => Some(perm(1)),
            "L" | "h" => Some(fs::symlink_metadata(p).is_ok_and(|m| m.kind == larp::abi::FileType::Symlink as u8)),
            "z" => Some(p.is_empty()),
            "n" => Some(!p.is_empty()),
            "t" => Some(p.parse::<usize>().is_ok_and(tty::is_tty)),
            _ => None,
        };
        if let Some(v) = r {
            *i += 2;
            return Ok(v);
        }
    }
    *i += 1;
    Ok(!x.is_empty())
}

/// `printf BİÇİM [arg...]`: biçim argümanlar bitene dek yinelenir.
fn printf(rest: &[&str]) -> Result<String, String> {
    let Some(fmt) = rest.first() else { return Err(String::from(dil!("kullanım: printf BİÇİM [argüman...]", "usage: printf FORMAT [argument...]"))) };
    let fmt: Vec<char> = fmt.chars().collect();
    let args = &rest[1..];
    let mut ai = 0;
    let mut out = String::new();
    loop {
        let mut used = false;
        let mut i = 0;
        while i < fmt.len() {
            let c = fmt[i];
            if c == '\\' {
                i += 1;
                let (s, n) = escape_at(&fmt, i);
                out.push_str(&s);
                i += n;
                continue;
            }
            if c != '%' {
                out.push(c);
                i += 1;
                continue;
            }
            i += 1;
            if fmt.get(i) == Some(&'%') {
                out.push('%');
                i += 1;
                continue;
            }
            let mut flags = String::new();
            while i < fmt.len() && "-+ 0#".contains(fmt[i]) {
                flags.push(fmt[i]);
                i += 1;
            }
            let mut width = String::new();
            while i < fmt.len() && fmt[i].is_ascii_digit() {
                width.push(fmt[i]);
                i += 1;
            }
            let mut prec: Option<usize> = None;
            if fmt.get(i) == Some(&'.') {
                i += 1;
                let mut p = String::new();
                while i < fmt.len() && fmt[i].is_ascii_digit() {
                    p.push(fmt[i]);
                    i += 1;
                }
                prec = Some(p.parse().unwrap_or(0));
            }
            let Some(&conv) = fmt.get(i) else { return Err(String::from(dil!("biçim yarım kaldı", "incomplete format"))) };
            i += 1;
            let arg = args.get(ai).copied();
            if arg.is_some() {
                ai += 1;
            }
            used = true;
            let a = arg.unwrap_or("");
            let num = |s: &str| -> Result<i64, String> {
                let s = s.trim();
                if s.is_empty() {
                    return Ok(0);
                }
                if let Some(c) = s.strip_prefix(['\'', '"']) {
                    return Ok(c.chars().next().map(|c| c as i64).unwrap_or(0));
                }
                if let Some(h) = s.strip_prefix("0x") {
                    return i64::from_str_radix(h, 16).map_err(|_| dil!(format!("{s}: sayı değil" => "{s}: not a number")));
                }
                s.parse().map_err(|_| dil!(format!("{s}: sayı değil" => "{s}: not a number")))
            };
            let body = match conv {
                's' => {
                    let s: String = match prec {
                        Some(p) => a.chars().take(p).collect(),
                        None => String::from(a),
                    };
                    s
                }
                'b' => {
                    let cs: Vec<char> = a.chars().collect();
                    let mut s = String::new();
                    let mut k = 0;
                    while k < cs.len() {
                        if cs[k] == '\\' {
                            let (e, n) = escape_at(&cs, k + 1);
                            s.push_str(&e);
                            k += 1 + n;
                        } else {
                            s.push(cs[k]);
                            k += 1;
                        }
                    }
                    s
                }
                'c' => a.chars().next().map(String::from).unwrap_or_default(),
                'd' | 'i' => {
                    let v = num(a)?;
                    let mut s = v.unsigned_abs().to_string();
                    if let Some(p) = prec {
                        while s.len() < p {
                            s.insert(0, '0');
                        }
                    }
                    if v < 0 {
                        s.insert(0, '-');
                    } else if flags.contains('+') {
                        s.insert(0, '+');
                    } else if flags.contains(' ') {
                        s.insert(0, ' ');
                    }
                    s
                }
                'u' => (num(a)? as u64).to_string(),
                'x' => format!("{:x}", num(a)?),
                'X' => format!("{:X}", num(a)?),
                'o' => format!("{:o}", num(a)?),
                'f' | 'e' | 'g' => {
                    // Kayan nokta: tamsayı kısmı ve kesir (en çok 9 basamak)
                    let p = prec.unwrap_or(6).min(9);
                    let (neg, s) = match a.trim().strip_prefix('-') {
                        Some(r) => (true, r),
                        None => (false, a.trim()),
                    };
                    let (ip, fp) = s.split_once('.').unwrap_or((s, ""));
                    let ip: i64 = if ip.is_empty() { 0 } else { ip.parse().map_err(|_| dil!(format!("{a}: sayı değil" => "{a}: not a number")))? };
                    let mut frac: String = fp.chars().take(p).collect();
                    while frac.len() < p {
                        frac.push('0');
                    }
                    let mut s = if p == 0 { ip.to_string() } else { format!("{ip}.{frac}") };
                    if neg {
                        s.insert(0, '-');
                    }
                    s
                }
                other => return Err(dil!(format!("%{other}: desteklenmeyen biçim" => "%{other}: unsupported format"))),
            };
            let w: usize = width.parse().unwrap_or(0);
            let len = body.chars().count();
            if len < w {
                let pad = w - len;
                if flags.contains('-') {
                    out.push_str(&body);
                    out.extend(core::iter::repeat_n(' ', pad));
                } else if flags.contains('0') && matches!(conv, 'd' | 'i' | 'u' | 'x' | 'X' | 'o' | 'f') {
                    let (sign, digits) = match body.strip_prefix(['-', '+']) {
                        Some(d) => (&body[..1], d),
                        None => ("", body.as_str()),
                    };
                    out.push_str(sign);
                    out.extend(core::iter::repeat_n('0', pad));
                    out.push_str(digits);
                } else {
                    out.extend(core::iter::repeat_n(' ', pad));
                    out.push_str(&body);
                }
            } else {
                out.push_str(&body);
            }
        }
        if !used || ai >= args.len() {
            break;
        }
    }
    Ok(out)
}

/// `\` kaçışı (`\` sonrasından başlayarak): (karşılığı, tüketilen karakter).
fn escape_at(c: &[char], i: usize) -> (String, usize) {
    let Some(&e) = c.get(i) else { return (String::from("\\"), 0) };
    let s = match e {
        'n' => "\n",
        't' => "\t",
        'r' => "\r",
        'a' => "\x07",
        'b' => "\x08",
        'e' => "\x1b",
        'f' => "\x0c",
        'v' => "\x0b",
        '\\' => "\\",
        '"' => "\"",
        '\'' => "'",
        '0'..='7' => {
            let mut v = 0u32;
            let mut n = 0;
            while n < 3 && c.get(i + n).is_some_and(|d| ('0'..='7').contains(d)) {
                v = v * 8 + c[i + n].to_digit(8).unwrap();
                n += 1;
            }
            return (char::from_u32(v).map(String::from).unwrap_or_default(), n);
        }
        'x' => {
            let mut v = 0u32;
            let mut n = 1;
            while n < 3 && c.get(i + n).is_some_and(|d| d.is_ascii_hexdigit()) {
                v = v * 16 + c[i + n].to_digit(16).unwrap();
                n += 1;
            }
            return (char::from_u32(v).map(String::from).unwrap_or_default(), n);
        }
        other => return (format!("\\{other}"), 1),
    };
    (String::from(s), 1)
}
