//! Süreç yönetimi: program başlatma, bekleme, sonlandırma.

use crate::dil;
use alloc::string::String;
use alloc::vec::Vec;

use larp_abi::ProcInfo;

use crate::{Result, sys};

pub use crate::sys::{exit, getpid, getppid};

/// Program başlatmak için yapılandırıcı.
#[derive(Clone, Debug)]
pub struct Command {
    path: String,
    args: Vec<String>,
    fds: Vec<(u32, u32)>,
    /// `None`: bu sürecin ortamı; `Some`: açıkça verilen ortam
    env: Option<Vec<String>>,
    pgid: i64,
    flags: u64,
}

impl Command {
    pub fn new(path: &str) -> Self {
        Self {
            path: String::from(path),
            args: alloc::vec![String::from(path)],
            fds: Vec::new(),
            env: None,
            pgid: larp_abi::spawn::PGID_INHERIT,
            flags: 0,
        }
    }

    fn env_mut(&mut self) -> &mut Vec<String> {
        self.env.get_or_insert_with(crate::env::environ)
    }

    /// Alt sürecin ortamına değişken ekler/değiştirir.
    pub fn env(&mut self, name: &str, value: &str) -> &mut Self {
        let e = self.env_mut();
        e.retain(|kv| !kv.strip_prefix(name).is_some_and(|r| r.starts_with('=')));
        e.push(alloc::format!("{name}={value}"));
        self
    }

    pub fn env_remove(&mut self, name: &str) -> &mut Self {
        self.env_mut().retain(|kv| !kv.strip_prefix(name).is_some_and(|r| r.starts_with('=')));
        self
    }

    /// Boş ortamla başlat
    pub fn env_clear(&mut self) -> &mut Self {
        self.env = Some(Vec::new());
        self
    }

    /// Alt süreç yeni bir süreç grubu kurar (lideri kendisi).
    pub fn new_group(&mut self) -> &mut Self {
        self.pgid = larp_abi::spawn::PGID_NEW;
        self
    }

    /// Alt süreç var olan bir gruba katılır.
    pub fn group(&mut self, pgid: u64) -> &mut Self {
        self.pgid = pgid as i64;
        self
    }

    /// Alt sürecin grubu, standart girişindeki terminalin ön planı olur.
    pub fn foreground(&mut self) -> &mut Self {
        self.flags |= larp_abi::spawn::FOREGROUND;
        self
    }

    /// Yoksayılan sinyalleri ve engel maskesini devralma (kabuklar için).
    pub fn reset_signals(&mut self) -> &mut Self {
        self.flags |= larp_abi::spawn::RESET_SIGNALS;
        self
    }

    fn request(&self, argbuf: &[u8], envbuf: &[u8], fdbuf: &[u8]) -> larp_abi::spawn::SpawnRequest {
        larp_abi::spawn::SpawnRequest {
            path: self.path.as_ptr() as u64,
            path_len: self.path.len() as u64,
            args: argbuf.as_ptr() as u64,
            args_len: argbuf.len() as u64,
            env: envbuf.as_ptr() as u64,
            env_len: envbuf.len() as u64,
            fds: fdbuf.as_ptr() as u64,
            fd_count: (fdbuf.len() / 8) as u64,
            pgid: self.pgid,
            flags: self.flags,
        }
    }

    fn buffers(&self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let join = |list: &[String]| {
            let mut b = Vec::new();
            for (i, a) in list.iter().enumerate() {
                if i > 0 {
                    b.push(0u8);
                }
                b.extend_from_slice(a.as_bytes());
            }
            b
        };
        let argbuf = join(&self.args);
        let envbuf = match &self.env {
            Some(e) => join(e),
            None => join(&crate::env::environ()),
        };
        let mut fdbuf: Vec<u8> = Vec::with_capacity(self.fds.len() * 8);
        for (c, p) in &self.fds {
            fdbuf.extend_from_slice(&c.to_le_bytes());
            fdbuf.extend_from_slice(&p.to_le_bytes());
        }
        (argbuf, envbuf, fdbuf)
    }

    /// Bu süreci yeni programla değiştirir; yalnızca hata olursa döner.
    /// (pid, açık dosyalar ve çalışma dizini korunur; fd eşlemeleri yoksayılır.)
    pub fn exec(&self) -> crate::Error {
        let (argbuf, envbuf, _) = self.buffers();
        let req = self.request(&argbuf, &envbuf, &[]);
        crate::io::flush();
        match sys::call(sys::nr::EXEC, &[&req as *const _ as usize]) {
            Ok(_) => unreachable!(),
            Err(e) => e,
        }
    }

    /// Programa görünen ilk argümanı (argv[0]) değiştirir.
    pub fn arg0(&mut self, a: &str) -> &mut Self {
        self.args[0] = String::from(a);
        self
    }

    pub fn arg(&mut self, a: &str) -> &mut Self {
        self.args.push(String::from(a));
        self
    }

    pub fn args<'a>(&mut self, a: impl IntoIterator<Item = &'a str>) -> &mut Self {
        for x in a {
            self.arg(x);
        }
        self
    }

    /// Alt süreçteki `child` tanımlayıcısını bu süreçteki `parent` ile eşler.
    /// Hiç eşleme verilmezse 0, 1, 2 devralınır; verilirse yalnızca verilenler.
    pub fn fd(&mut self, child: usize, parent: usize) -> &mut Self {
        self.fds.push((child as u32, parent as u32));
        self
    }

    /// 0/1/2'yi devralır (diğer eşlemelerle birlikte kullanmak için).
    pub fn inherit_stdio(&mut self) -> &mut Self {
        for i in 0..3u32 {
            if !self.fds.iter().any(|(c, _)| *c == i) {
                self.fds.push((i, i));
            }
        }
        self
    }

    pub fn spawn(&self) -> Result<Child> {
        let (argbuf, envbuf, fdbuf) = self.buffers();
        let req = self.request(&argbuf, &envbuf, &fdbuf);
        crate::io::flush();
        let pid = sys::call(sys::nr::SPAWN_EX, &[&req as *const _ as usize])?;
        Ok(Child { pid: pid as u64 })
    }

    /// Başlatır ve bitmesini bekler; çıkış kodunu döner.
    pub fn status(&self) -> Result<i32> {
        self.spawn()?.wait()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Child {
    pub pid: u64,
}

impl Child {
    pub fn wait(&self) -> Result<i32> {
        wait(self.pid).map(|(_, c)| c)
    }

    pub fn try_wait(&self) -> Result<Option<i32>> {
        match try_wait(self.pid)? {
            Some((_, c)) => Ok(Some(c)),
            None => Ok(None),
        }
    }

    pub fn kill(&self) -> Result<()> {
        kill(self.pid)
    }

    pub fn signal(&self, sig: u32) -> Result<()> {
        signal(self.pid, sig)
    }
}

/// Bir alt sürecin durumu
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitStatus {
    /// Çıktı (kod). Sinyalle ölen süreçler 128 + sinyal kodunu verir.
    Exited(i32),
    /// Bir sinyalle durduruldu (yalnızca `WUNTRACED` ile)
    Stopped(u32),
}

impl WaitStatus {
    /// Süreç bir sinyalle öldüyse o sinyal
    pub fn signal(&self) -> Option<u32> {
        match *self {
            WaitStatus::Exited(c) if c > 128 && c < 128 + 32 => Some((c - 128) as u32),
            _ => None,
        }
    }
}

/// Genel bekleme: `flags` = `WNOHANG` | `WUNTRACED`. `WNOHANG` ile hazır alt
/// süreç yoksa `None`.
pub fn wait_flags(pid: u64, flags: usize) -> Result<Option<(u64, WaitStatus)>> {
    let mut code: i64 = 0;
    let mut stop: u32 = 0;
    match sys::call(
        sys::nr::WAIT,
        &[
            pid as usize,
            &mut code as *mut i64 as usize,
            flags,
            &mut stop as *mut u32 as usize,
        ],
    ) {
        Ok(0) => Ok(None),
        Ok(p) => {
            let st = if stop != 0 {
                WaitStatus::Stopped(stop)
            } else {
                WaitStatus::Exited(code as i32)
            };
            Ok(Some((p as u64, st)))
        }
        Err(e) if e.0 == larp_abi::errno::EAGAIN => Ok(None),
        Err(e) => Err(e),
    }
}

/// Bir alt sürecin bitmesini bekler (`pid` = 0: herhangi biri). (pid, çıkış kodu) döner.
/// Bir sinyal beklemeyi keserse (işleyici çalıştıysa) yeniden dener.
pub fn wait(pid: u64) -> Result<(u64, i32)> {
    loop {
        match wait_flags(pid, 0) {
            Ok(Some((p, WaitStatus::Exited(c)))) => return Ok((p, c)),
            Ok(_) => continue,
            Err(e) if e.0 == larp_abi::errno::EINTR => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Beklemeden kontrol eder; bitmiş alt süreç yoksa `None`.
pub fn try_wait(pid: u64) -> Result<Option<(u64, i32)>> {
    match wait_flags(pid, larp_abi::signal::WNOHANG)? {
        Some((p, WaitStatus::Exited(c))) => Ok(Some((p, c))),
        _ => Ok(None),
    }
}

/// Süreci zorla sonlandırır (SIGKILL).
pub fn kill(pid: u64) -> Result<()> {
    signal(pid, larp_abi::signal::SIGKILL)
}

/// Sürece sinyal gönderir. `sig` = 0 yalnızca sürecin var olup olmadığını
/// denetler.
pub fn signal(pid: u64, sig: u32) -> Result<()> {
    sys::call(sys::nr::KILL, &[pid as usize, sig as usize]).map(|_| ())
}

/// Bir süreç grubuna sinyal gönderir (`pgid` = 0: kendi grubu).
pub fn signal_group(pgid: u64, sig: u32) -> Result<()> {
    let target = if pgid == 0 { 0 } else { (pgid as i64).wrapping_neg() as usize };
    sys::call(sys::nr::KILL, &[target, sig as usize]).map(|_| ())
}

/// Sürecin grubunu değiştirir. `pid` 0 ise kendisi, `pgid` 0 ise `pid`
/// (yeni grup). Yalnızca kendisi ya da alt süreçleri için.
pub fn setpgid(pid: u64, pgid: u64) -> Result<()> {
    sys::call(sys::nr::SETPGID, &[pid as usize, pgid as usize]).map(|_| ())
}

/// Sürecin grubu (`pid` 0 ise kendisinin)
pub fn getpgid(pid: u64) -> Result<u64> {
    sys::call(sys::nr::GETPGID, &[pid as usize]).map(|v| v as u64)
}

/// Sürecin (tüm iş parçacıklarının) önceliğini ayarlar: -20 en yüksek, 19 en
/// düşük. `pid` 0 ise kendisi. Yeni süreçler ve iş parçacıkları önceliği
/// oluşturandan devralır.
pub fn set_priority(pid: u64, nice: i32) -> Result<()> {
    sys::call(sys::nr::SET_PRIORITY, &[0, pid as usize, nice as isize as usize]).map(|_| ())
}

/// Sürecin önceliği (`pid` 0 = kendisi)
pub fn priority(pid: u64) -> Result<i32> {
    sys::call(sys::nr::GET_PRIORITY, &[0, pid as usize]).map(|v| v as i32 - 20)
}

/// Çalışan süreçlerin listesi.
pub fn list() -> Result<Vec<ProcInfo>> {
    let mut v = alloc::vec![ProcInfo::default(); 256];
    let n = sys::call(sys::nr::PROCLIST, &[v.as_mut_ptr() as usize, v.len()])?;
    v.truncate(n);
    Ok(v)
}

/// Süreç durumunun adı.
pub fn state_name(s: u8) -> &'static str {
    match s {
        1 => dil!("çalışıyor", "running"),
        2 => dil!("zombi", "zombie"),
        _ => "?",
    }
}

/// `ProcInfo` içindeki adı döner.
pub fn proc_name(p: &ProcInfo) -> &str {
    let end = p.name.iter().position(|&b| b == 0).unwrap_or(p.name.len());
    core::str::from_utf8(&p.name[..end]).unwrap_or("?")
}
