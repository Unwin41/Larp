//! Sinyaller: işleyici kurma, engelleme, alarm.
//!
//! İşleyici, sinyal geldiğinde çekirdeğin kullanıcı yığınına yazdığı bir
//! çerçeve üzerinde çalışır; döndüğünde `__larp_sigreturn` trambolini
//! `SIGRETURN` çağırır ve kesilen kod kaldığı yerden sürer (FPU/SSE durumu
//! dahil). İşleyiciler async-sinyal güvenli olmalı: kilit almamalı, bellek
//! ayırmamalı; en iyisi bir `AtomicBool`/`AtomicU32` güncellemektir.

use crate::Error;
use crate::sys;
use core::arch::global_asm;
pub use larp_abi::signal::*;

pub type Result<T> = core::result::Result<T, Error>;

/// Sinyal işleyicisi: (sinyal, hata adresi — yalnızca SIGSEGV/SIGBUS/SIGFPE/SIGILL için)
pub type HandlerFn = extern "C" fn(u32, u64);

#[derive(Clone, Copy, Debug)]
pub enum Handler {
    /// Varsayılan davranış (çoğu sinyal süreci sonlandırır)
    Default,
    /// Sinyal yoksayılır
    Ignore,
    Func(HandlerFn),
}

unsafe extern "C" {
    fn __larp_sigreturn();
}

global_asm!(
    ".global __larp_sigreturn",
    ".type __larp_sigreturn, @function",
    "__larp_sigreturn:",
    // İşleyici `ret` ile buraya döner; yığın çerçevenin hemen üstündedir.
    "    mov eax, {nr}",
    "    syscall",
    "    ud2",
    nr = const larp_abi::syscall::SIGRETURN,
);

fn to_action(h: Handler, flags: u64, mask: u64) -> SigAction {
    let handler = match h {
        Handler::Default => SIG_DFL,
        Handler::Ignore => SIG_IGN,
        Handler::Func(f) => f as *const () as usize as u64,
    };
    SigAction {
        handler,
        flags,
        mask,
        restorer: __larp_sigreturn as *const () as usize as u64,
    }
}

fn from_action(a: &SigAction) -> Handler {
    match a.handler {
        SIG_DFL => Handler::Default,
        SIG_IGN => Handler::Ignore,
        // SAFETY: Çekirdek yalnızca bizim kurduğumuz adresleri saklar.
        h => Handler::Func(unsafe { core::mem::transmute::<usize, HandlerFn>(h as usize) }),
    }
}

/// Tam denetimli işleyici kurma; önceki işleyiciyi döndürür.
/// `flags`: `SA_RESTART` | `SA_NODEFER` | `SA_RESETHAND`.
/// `mask`: işleyici çalışırken ek olarak engellenecek sinyaller (bit maskesi).
pub fn set_action(sig: u32, h: Handler, flags: u64, mask: u64) -> Result<Handler> {
    let new = to_action(h, flags, mask);
    let mut old = SigAction::default();
    sys::call(
        sys::nr::SIGACTION,
        &[
            sig as usize,
            &new as *const SigAction as usize,
            &mut old as *mut SigAction as usize,
        ],
    )?;
    Ok(from_action(&old))
}

/// İşleyici kurar. Kesilen sistem çağrıları (okuma, bekleme...) işleyiciden
/// sonra kendiliğinden yeniden başlar (`SA_RESTART`).
pub fn set_handler(sig: u32, h: Handler) -> Result<Handler> {
    set_action(sig, h, SA_RESTART, 0)
}

/// Sinyali yoksay
pub fn ignore(sig: u32) -> Result<Handler> {
    set_action(sig, Handler::Ignore, 0, 0)
}

impl Handler {
    pub fn is_default(&self) -> bool {
        matches!(self, Handler::Default)
    }
    pub fn is_ignore(&self) -> bool {
        matches!(self, Handler::Ignore)
    }
}

/// Varsayılan davranışa döndür
pub fn reset(sig: u32) -> Result<Handler> {
    set_action(sig, Handler::Default, 0, 0)
}

/// Kurulu işleyiciyi sorgular
pub fn handler(sig: u32) -> Result<Handler> {
    let mut old = SigAction::default();
    sys::call(
        sys::nr::SIGACTION,
        &[sig as usize, 0, &mut old as *mut SigAction as usize],
    )?;
    Ok(from_action(&old))
}

/// Tek sinyalin bit maskesi
pub const fn mask_of(sig: u32) -> u64 {
    1u64 << sig
}

fn procmask(how: usize, set: u64) -> u64 {
    sys::call(sys::nr::SIGPROCMASK, &[how, set as usize]).unwrap_or(0) as u64
}

/// Sinyalleri engeller (bekletir); önceki maskeyi döndürür.
pub fn block(set: u64) -> u64 {
    procmask(SIG_BLOCK, set)
}

/// Engeli kaldırır; bekleyen sinyaller hemen teslim edilir.
pub fn unblock(set: u64) -> u64 {
    procmask(SIG_UNBLOCK, set)
}

/// Maskeyi değiştirir; öncekini döndürür.
pub fn set_mask(set: u64) -> u64 {
    procmask(SIG_SETMASK, set)
}

/// Şu anki engel maskesi
pub fn mask() -> u64 {
    procmask(SIG_BLOCK, 0)
}

/// Engellendiği için bekleyen sinyaller
pub fn pending() -> u64 {
    sys::call(sys::nr::SIGPENDING, &[]).unwrap_or(0) as u64
}

/// Kendine sinyal gönderir (çağıran iş parçacığına teslim edilir).
pub fn raise(sig: u32) -> Result<()> {
    tkill(crate::thread::current_id(), sig)
}

/// Aynı süreçteki belirli bir iş parçacığına sinyal gönderir.
pub fn tkill(tid: u64, sig: u32) -> Result<()> {
    sys::call(sys::nr::TKILL, &[tid as usize, sig as usize]).map(|_| ())
}

/// `ms` milisaniye sonra SIGALRM gönderilir (0: iptal). Önceki alarmdan
/// kalan süreyi döndürür.
pub fn alarm(ms: u64) -> u64 {
    sys::call(sys::nr::ALARM, &[ms as usize]).unwrap_or(0) as u64
}
