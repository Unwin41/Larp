//! Süreç yönetimi: program başlatma, bekleme, sonlandırma.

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
}

impl Command {
    pub fn new(path: &str) -> Self {
        Self {
            path: String::from(path),
            args: alloc::vec![String::from(path)],
            fds: Vec::new(),
        }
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
        let mut argbuf = Vec::new();
        for (i, a) in self.args.iter().enumerate() {
            if i > 0 {
                argbuf.push(0u8);
            }
            argbuf.extend_from_slice(a.as_bytes());
        }
        let mut fdbuf: Vec<u8> = Vec::with_capacity(self.fds.len() * 8);
        for (c, p) in &self.fds {
            fdbuf.extend_from_slice(&c.to_le_bytes());
            fdbuf.extend_from_slice(&p.to_le_bytes());
        }
        crate::io::flush();
        let pid = sys::call(
            sys::nr::SPAWN,
            &[
                self.path.as_ptr() as usize,
                self.path.len(),
                argbuf.as_ptr() as usize,
                argbuf.len(),
                fdbuf.as_ptr() as usize,
                self.fds.len(),
            ],
        )?;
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
}

/// Bir alt sürecin bitmesini bekler (`pid` = 0: herhangi biri). (pid, çıkış kodu) döner.
pub fn wait(pid: u64) -> Result<(u64, i32)> {
    let mut code: i64 = 0;
    let p = sys::call(
        sys::nr::WAIT,
        &[pid as usize, &mut code as *mut i64 as usize, 0],
    )?;
    Ok((p as u64, code as i32))
}

/// Beklemeden kontrol eder; bitmiş alt süreç yoksa `None`.
pub fn try_wait(pid: u64) -> Result<Option<(u64, i32)>> {
    let mut code: i64 = 0;
    match sys::call(
        sys::nr::WAIT,
        &[pid as usize, &mut code as *mut i64 as usize, 1],
    ) {
        Ok(0) => Ok(None),
        Ok(p) => Ok(Some((p as u64, code as i32))),
        Err(e) if e.0 == larp_abi::errno::EAGAIN => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn kill(pid: u64) -> Result<()> {
    sys::call(sys::nr::KILL, &[pid as usize]).map(|_| ())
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
        1 => "çalışıyor",
        2 => "zombi",
        _ => "?",
    }
}

/// `ProcInfo` içindeki adı döner.
pub fn proc_name(p: &ProcInfo) -> &str {
    let end = p.name.iter().position(|&b| b == 0).unwrap_or(p.name.len());
    core::str::from_utf8(&p.name[..end]).unwrap_or("?")
}
