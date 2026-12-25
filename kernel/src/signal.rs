//! Sinyaller.
//!
//! - Sürece yönelik sinyaller `Process::sig_pending`'de, iş parçacığına
//!   yönelikler (`tkill`, işlemci istisnaları) `Thread::sig_pending`'de bekler.
//!   Gönderen, sinyali engellemeyen iş parçacıklarının `sig_hint` bayrağını
//!   kurar ve kesilebilir beklemelerini bitirir.
//! - Teslim kullanıcı moduna dönerken (`deliver`) yapılır: varsayılan eylem
//!   (sonlandır, durdur, yoksay) uygulanır ya da kullanıcı yığınına bir sinyal
//!   çerçevesi kurulup işleyiciye atlanır. İşleyici dönünce kullanıcı alanındaki
//!   trambolin `SIGRETURN` çağırır; kaydedilmiş yazmaçlar, maske ve FPU durumu
//!   doğrulanarak geri yüklenir.
//! - Sinyalle kesilen sistem çağrısı (`EINTR`), işleyici çalışmadıysa ya da
//!   işleyici `SA_RESTART` ile kurulduysa yeniden başlatılır.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::Ordering;

use larp_abi::errno::*;
use larp_abi::signal::*;

use crate::arch::interrupts::{self, TrapFrame};
use crate::arch::gdt;
use crate::fs::KResult;
use crate::proc::{self, Process, USER_END};
use crate::task::{self, Thread};

/// Sistem çağrısı girişinin TrapFrame'e yazdığı "vektör" (gerçek bir kesme
/// vektörüyle karışmasın diye 256'dan büyük)
pub const SYSCALL_VECTOR: u64 = 0x100;

pub const fn bit(sig: u32) -> u64 {
    1 << sig
}

/// Engellenemeyen sinyaller
const UNBLOCKABLE: u64 = bit(SIGKILL) | bit(SIGSTOP);
const STOP_SIGNALS: u64 = bit(SIGSTOP) | bit(SIGTSTP) | bit(SIGTTIN) | bit(SIGTTOU);
/// Geçerli sinyal bitleri (1..NSIG)
const VALID: u64 = ((1u64 << NSIG) - 1) & !1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Default {
    Term,
    Core,
    Ign,
    Stop,
    Cont,
}

fn default_action(sig: u32) -> Default {
    match sig {
        SIGCHLD | SIGURG | SIGWINCH => Default::Ign,
        SIGCONT => Default::Cont,
        SIGSTOP | SIGTSTP | SIGTTIN | SIGTTOU => Default::Stop,
        SIGQUIT | SIGILL | SIGTRAP | SIGABRT | SIGBUS | SIGFPE | SIGSEGV | SIGSYS => Default::Core,
        _ => Default::Term,
    }
}

/// Sinyal sürece ulaşınca hiçbir şey yapmayacaksa (yoksayılıyor)
fn ignored(act: &SigAction, sig: u32) -> bool {
    act.handler == SIG_IGN
        || (act.handler == SIG_DFL && matches!(default_action(sig), Default::Ign | Default::Cont))
}

// ───────────────────────────── Gönderme ─────────────────────────────

/// Sürece sinyal gönderir. `sig` 0 ise yalnızca sürecin varlığına bakılır.
pub fn send(p: &Arc<Process>, sig: u32) -> KResult<()> {
    if sig >= NSIG {
        return Err(EINVAL);
    }
    if sig == 0 || p.state() == proc::ProcState::Zombie {
        return Ok(());
    }
    match sig {
        SIGKILL => {
            proc::kill_process(p, 128 + SIGKILL as i64);
            return Ok(());
        }
        SIGCONT => {
            p.sig_pending.fetch_and(!STOP_SIGNALS, Ordering::AcqRel);
            if p.stopped.swap(false, Ordering::AcqRel) {
                p.stop_wq.wake_all();
            }
        }
        s if bit(s) & STOP_SIGNALS != 0 => {
            p.sig_pending.fetch_and(!bit(SIGCONT), Ordering::AcqRel);
        }
        _ => {}
    }
    let act = p.sig_actions.lock()[sig as usize];
    if ignored(&act, sig) {
        return Ok(());
    }
    p.sig_pending.fetch_or(bit(sig), Ordering::AcqRel);
    let threads: Vec<Arc<Thread>> = p.threads.lock().clone();
    for t in &threads {
        if t.sig_mask.load(Ordering::Relaxed) & bit(sig) == 0 {
            task::signal_wake(t);
        }
    }
    Ok(())
}

/// Bir süreç grubuna sinyal gönderir; ulaşılan süreç sayısını döner.
pub fn send_group(pgid: u64, sig: u32) -> usize {
    let members: Vec<Arc<Process>> =
        proc::all().into_iter().filter(|p| p.pgid.load(Ordering::Relaxed) == pgid && p.state() != proc::ProcState::Zombie).collect();
    for p in &members {
        let _ = send(p, sig);
    }
    members.len()
}

/// `from` süreci `to` sürecine sinyal gönderebilir mi? Kök herkese; diğerleri
/// gerçek ya da etkin kullanıcısı hedefinkilerden biriyle eşleşenlere. SIGCONT
/// aynı süreç grubunda her zaman serbest.
pub fn may_signal(from: &Process, to: &Process, sig: u32) -> bool {
    let a = *from.creds.lock();
    let b = *to.creds.lock();
    a.euid == 0
        || a.uid == b.uid
        || a.euid == b.uid
        || a.uid == b.euid
        || a.euid == b.euid
        || (sig == SIGCONT && from.pgid.load(Ordering::Relaxed) == to.pgid.load(Ordering::Relaxed))
}

/// Kullanıcı isteğiyle gruba gönderim: yalnızca izin verilen üyelere.
/// (gönderilen, izin verilmeyen) sayılarını döner.
pub fn send_group_from(from: &Process, pgid: u64, sig: u32) -> (usize, usize) {
    let members: Vec<Arc<Process>> =
        proc::all().into_iter().filter(|p| p.pgid.load(Ordering::Relaxed) == pgid && p.state() != proc::ProcState::Zombie).collect();
    let mut sent = 0;
    let mut denied = 0;
    for p in &members {
        if may_signal(from, p, sig) {
            let _ = send(p, sig);
            sent += 1;
        } else {
            denied += 1;
        }
    }
    (sent, denied)
}

/// Ön plan hedefine (terminal): önce süreç grubu, grup yoksa aynı numaralı süreç.
pub fn send_foreground(id: u64, sig: u32) {
    if id == 0 {
        return;
    }
    if send_group(id, sig) == 0 {
        if let Some(p) = proc::get(id) {
            let _ = send(&p, sig);
        }
    }
}

/// Aynı süreçteki bir iş parçacığına sinyal gönderir.
pub fn send_thread(p: &Arc<Process>, t: &Arc<Thread>, sig: u32) -> KResult<()> {
    if sig >= NSIG {
        return Err(EINVAL);
    }
    if sig == 0 {
        return Ok(());
    }
    if sig == SIGKILL || bit(sig) & STOP_SIGNALS != 0 || sig == SIGCONT {
        // Süreç düzeyinde etkisi olanlar
        return send(p, sig);
    }
    let act = p.sig_actions.lock()[sig as usize];
    if ignored(&act, sig) {
        return Ok(());
    }
    t.sig_pending.fetch_or(bit(sig), Ordering::AcqRel);
    if t.sig_mask.load(Ordering::Relaxed) & bit(sig) == 0 {
        task::signal_wake(t);
    }
    Ok(())
}

/// Geçerli iş parçacığına sinyal (ör. kırık boruya yazınca SIGPIPE).
pub fn raise(sig: u32) {
    if let Some(p) = proc::current() {
        let t = task::current();
        let _ = send_thread(&p, &t, sig);
    }
}

/// Geçerli iş parçacığında teslim edilebilir sinyal kalmışsa ipucunu kurar
/// (maske değiştiğinde ya da bir sinyal işlendikten sonra).
pub fn recheck(p: &Process, t: &Thread) {
    let mask = t.sig_mask.load(Ordering::Relaxed);
    let pend = (t.sig_pending.load(Ordering::Relaxed) | p.sig_pending.load(Ordering::Relaxed)) & !mask;
    if pend != 0 || p.stopped.load(Ordering::Relaxed) {
        t.sig_hint.store(true, Ordering::Release);
    }
}

/// Bekleyen ve engellenmemiş en küçük numaralı sinyali alır (önce iş
/// parçacığına yönelikler).
fn take(p: &Process, t: &Thread) -> Option<u32> {
    let mask = t.sig_mask.load(Ordering::Relaxed) & !UNBLOCKABLE;
    for set in [&t.sig_pending, &p.sig_pending] {
        loop {
            let cur = set.load(Ordering::Acquire);
            let avail = cur & !mask & VALID;
            if avail == 0 {
                break;
            }
            let sig = avail.trailing_zeros();
            if set.compare_exchange(cur, cur & !bit(sig), Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return Some(sig);
            }
        }
    }
    None
}

// ───────────────────────────── Teslim ─────────────────────────────

/// Kullanıcı yığınındaki sinyal çerçevesi. İşleyici `restorer`'a döner.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SigFrame {
    restorer: u64,
    sig: u64,
    addr: u64,
    /// rax rbx rcx rdx rsi rdi rbp r8 r9 r10 r11 r12 r13 r14 r15 rip rflags rsp
    regs: [u64; 18],
    mask: u64,
    fpu: u64,
    fpu_len: u64,
}

fn save_regs(f: &TrapFrame) -> [u64; 18] {
    [
        f.rax, f.rbx, f.rcx, f.rdx, f.rsi, f.rdi, f.rbp, f.r8, f.r9, f.r10, f.r11, f.r12, f.r13, f.r14, f.r15, f.rip,
        f.rflags, f.rsp,
    ]
}

/// Kullanıcının değiştirebileceği bayraklar: CF PF AF ZF SF DF OF
const USER_FLAGS: u64 = 0xCD5;

fn restore_regs(f: &mut TrapFrame, r: &[u64; 18]) -> bool {
    let (rip, rsp) = (r[15], r[17]);
    if rip >= USER_END || rsp >= USER_END {
        return false;
    }
    [
        f.rax, f.rbx, f.rcx, f.rdx, f.rsi, f.rdi, f.rbp, f.r8, f.r9, f.r10, f.r11, f.r12, f.r13, f.r14, f.r15,
    ] = [r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7], r[8], r[9], r[10], r[11], r[12], r[13], r[14]];
    f.rip = rip;
    f.rsp = rsp;
    f.rflags = (r[16] & USER_FLAGS) | 0x202;
    f.cs = gdt::USER_CS as u64;
    f.ss = gdt::USER_DS as u64;
    true
}

/// Sistem çağrısından `EINTR` ile mi dönülüyor
fn interrupted_syscall(f: &TrapFrame) -> bool {
    f.vector == SYSCALL_VECTOR && f.rax as i64 == -(EINTR as i64)
}

/// Çağrıyı yeniden yaptır: `syscall` komutu 2 bayt.
fn restart_syscall(f: &mut TrapFrame) {
    f.rip -= 2;
    f.rax = f.error_code;
    f.vector = 0;
}

/// İşleyici için çerçeve kurar. Başarısızsa (yığın geçersiz) `false`.
fn setup_frame(p: &Process, t: &Thread, f: &mut TrapFrame, sig: u32, addr: u64, act: &SigAction) -> bool {
    // FPU durumunu al (işleyici kayan nokta yazmaçlarını bozabilir).
    let fpu: Vec<u8> = match t.fpu() {
        Some(st) => crate::arch::without_interrupts(|| {
            unsafe { st.save() };
            st.bytes()
        }),
        None => Vec::new(),
    };
    // Kırmızı bölgeyi (128 bayt) atla; FPU alanı 64 bayt hizalı.
    let sp = f.rsp.wrapping_sub(128);
    let fpu_addr = sp.wrapping_sub(fpu.len() as u64) & !63;
    let size = core::mem::size_of::<SigFrame>() as u64;
    // Girişte rsp ≡ 8 (mod 16): sanki `call` ile gelinmiş gibi.
    let frame_addr = (fpu_addr.wrapping_sub(size) & !15).wrapping_sub(8);
    if frame_addr < 4096 || fpu_addr > sp || sp >= USER_END {
        return false;
    }
    let sf = SigFrame {
        restorer: act.restorer,
        sig: sig as u64,
        addr,
        regs: save_regs(f),
        mask: t.sig_mask.load(Ordering::Relaxed),
        fpu: if fpu.is_empty() { 0 } else { fpu_addr },
        fpu_len: fpu.len() as u64,
    };
    if proc::validate_user(p, frame_addr, (sp - frame_addr) as usize, true).is_err() {
        return false;
    }
    if !fpu.is_empty() && proc::copy_to_user(fpu_addr, &fpu).is_err() {
        return false;
    }
    if proc::write_user(frame_addr, &sf).is_err() {
        return false;
    }
    f.rip = act.handler;
    f.rsp = frame_addr;
    f.rdi = sig as u64;
    f.rsi = addr;
    f.rdx = frame_addr + 8;
    f.rflags &= !(1 << 10 | 1 << 8); // DF ve TF temiz
    f.vector = 0;
    true
}

/// Sonlandırıcı varsayılan eylem: süreç 128 + sinyal koduyla biter.
fn terminate(sig: u32) -> ! {
    interrupts::enable();
    proc::exit_current(128 + sig as i64)
}

/// Kullanıcı moduna dönerken bekleyen sinyalleri işler. Kesmeler kapalı
/// çağrılır ve kapalı döner (süreç sonlanırsa dönmez).
pub fn deliver(f: &mut TrapFrame) {
    if !f.from_user() {
        return;
    }
    let t = task::current();
    if !t.sig_hint.load(Ordering::Acquire) {
        return;
    }
    let Some(p) = proc::current() else { return };
    interrupts::enable();
    t.sig_hint.store(false, Ordering::Release);
    let restartable = interrupted_syscall(f);
    let mut handled = false;
    loop {
        if p.stopped.load(Ordering::Acquire) {
            // Durdurulmuş süreç: SIGCONT ya da SIGKILL gelene dek bekle.
            p.stop_wq.wait_until_uninterruptible(|| !p.stopped.load(Ordering::Acquire) || t.killed.load(Ordering::Relaxed));
            if t.killed.load(Ordering::Relaxed) {
                break; // check_killed sonlandıracak
            }
            t.sig_hint.store(false, Ordering::Release);
            continue;
        }
        let Some(sig) = take(&p, &t) else { break };
        let act = p.sig_actions.lock()[sig as usize];
        match act.handler {
            SIG_IGN => continue,
            SIG_DFL => match default_action(sig) {
                Default::Ign | Default::Cont => continue,
                Default::Term | Default::Core => {
                    drop(t);
                    drop(p);
                    terminate(sig);
                }
                Default::Stop => {
                    stop_process(&p, sig);
                    continue;
                }
            },
            _ => {
                if restartable && act.flags & SA_RESTART != 0 {
                    restart_syscall(f);
                }
                if !setup_frame(&p, &t, f, sig, 0, &act) {
                    drop(t);
                    drop(p);
                    terminate(SIGSEGV);
                }
                handled = true;
                let mut add = act.mask;
                if act.flags & SA_NODEFER == 0 {
                    add |= bit(sig);
                }
                t.sig_mask.fetch_or(add & !UNBLOCKABLE, Ordering::AcqRel);
                if act.flags & SA_RESETHAND != 0 {
                    p.sig_actions.lock()[sig as usize] = SigAction::default();
                }
                break;
            }
        }
    }
    if restartable && !handled && !t.killed.load(Ordering::Relaxed) {
        restart_syscall(f);
    }
    recheck(&p, &t);
    interrupts::disable();
}

/// Durdurma: sürecin tüm iş parçacıkları bir sonraki kullanıcı dönüşünde
/// bekler; ebeveyn `wait(WUNTRACED)` ile öğrenir.
fn stop_process(p: &Arc<Process>, sig: u32) {
    if p.stopped.swap(true, Ordering::AcqRel) {
        return;
    }
    p.stop_report.store(sig, Ordering::Release);
    let threads: Vec<Arc<Thread>> = p.threads.lock().clone();
    for t in &threads {
        task::signal_wake(t);
    }
    notify_parent(p, SIGCHLD);
}

/// Ebeveyne alt süreç olayını bildirir (bekleyen `wait` ve SIGCHLD).
pub fn notify_parent(p: &Process, sig: u32) {
    if let Some(parent) = proc::get(p.ppid.load(Ordering::Relaxed)) {
        parent.child_wq.wake_all();
        let _ = send(&parent, sig);
    }
}

// ───────────────────────────── Sistem çağrıları ─────────────────────────────

pub fn sigaction(p: &Process, sig: usize, new: u64, old: u64) -> KResult<usize> {
    if sig == 0 || sig >= NSIG as usize {
        return Err(EINVAL);
    }
    let new_act = if new != 0 { Some(proc::read_user::<SigAction>(new)?) } else { None };
    if let Some(a) = &new_act {
        if bit(sig as u32) & UNBLOCKABLE != 0 {
            return Err(EINVAL);
        }
        if a.handler > SIG_IGN && (a.handler >= USER_END || a.restorer == 0 || a.restorer >= USER_END) {
            return Err(EFAULT);
        }
    }
    let prev = {
        let mut acts = p.sig_actions.lock();
        let prev = acts[sig as usize];
        if let Some(a) = new_act {
            acts[sig as usize] = a;
        }
        prev
    };
    // Yoksayılır hale gelen sinyal bekliyorsa atılır.
    if let Some(a) = &new_act
        && ignored(a, sig as u32)
    {
        p.sig_pending.fetch_and(!bit(sig as u32), Ordering::AcqRel);
        for t in p.threads.lock().iter() {
            t.sig_pending.fetch_and(!bit(sig as u32), Ordering::AcqRel);
        }
    }
    if old != 0 {
        proc::write_user(old, &prev)?;
    }
    Ok(0)
}

pub fn sigprocmask(p: &Process, how: usize, set: u64) -> KResult<usize> {
    let t = task::current();
    let set = set & VALID & !UNBLOCKABLE;
    let old = t.sig_mask.load(Ordering::Relaxed);
    let new = match how {
        SIG_BLOCK => old | set,
        SIG_UNBLOCK => old & !set,
        SIG_SETMASK => set,
        _ => return Err(EINVAL),
    };
    t.sig_mask.store(new, Ordering::Release);
    recheck(p, &t);
    Ok(old as usize)
}

pub fn pending(p: &Process) -> usize {
    let t = task::current();
    (t.sig_pending.load(Ordering::Relaxed) | p.sig_pending.load(Ordering::Relaxed)) as usize
}

/// İşleyiciden dönüş: çerçeveyi doğrulayıp yazmaçları geri yükler.
pub fn sigreturn(f: &mut TrapFrame) {
    let Some(p) = proc::current() else { return };
    let t = task::current();
    let ok = (|| -> KResult<()> {
        let frame_addr = f.rsp.checked_sub(8).ok_or(EFAULT)?;
        let sf: SigFrame = proc::read_user(frame_addr)?;
        let fpu = if sf.fpu != 0 && t.fpu().is_some() {
            if sf.fpu_len as usize != crate::arch::fpu::area_size() || sf.fpu % 64 != 0 {
                return Err(EFAULT);
            }
            Some(proc::user_bytes(sf.fpu, sf.fpu_len as usize)?)
        } else {
            None
        };
        let mut nf = *f;
        if !restore_regs(&mut nf, &sf.regs) {
            return Err(EFAULT);
        }
        *f = nf;
        f.vector = 0;
        t.sig_mask.store(sf.mask & VALID & !UNBLOCKABLE, Ordering::Release);
        if let (Some(bytes), Some(st)) = (fpu, t.fpu()) {
            crate::arch::without_interrupts(|| unsafe {
                st.load_bytes(&bytes);
                st.restore();
            });
        }
        Ok(())
    })();
    if ok.is_err() {
        // Bozuk çerçeve: süreç bellek hatasıyla sonlanır.
        drop(t);
        drop(p);
        terminate(SIGSEGV);
    }
    recheck(&p, &t);
}

/// İşlemci istisnasını sinyal olarak teslim etmeyi dener. İşleyici kurulu ve
/// sinyal engellenmemişse çerçeveyi kurar ve `true` döner; aksi halde süreç
/// sonlandırılmalıdır.
pub fn fault(f: &mut TrapFrame, sig: u32, addr: u64) -> bool {
    let Some(p) = proc::current() else { return false };
    let t = task::current();
    let act = p.sig_actions.lock()[sig as usize];
    if act.handler <= SIG_IGN || t.sig_mask.load(Ordering::Relaxed) & bit(sig) != 0 {
        return false;
    }
    if !setup_frame(&p, &t, f, sig, addr, &act) {
        return false;
    }
    let mut add = act.mask;
    if act.flags & SA_NODEFER == 0 {
        add |= bit(sig);
    }
    t.sig_mask.fetch_or(add & !UNBLOCKABLE, Ordering::AcqRel);
    if act.flags & SA_RESETHAND != 0 {
        p.sig_actions.lock()[sig as usize] = SigAction::default();
    }
    true
}

/// İstisna vektörü → sinyal
pub fn for_exception(vector: u64) -> u32 {
    match vector {
        0 | 16 | 19 => SIGFPE,
        3 => SIGTRAP,
        6 => SIGILL,
        17 => SIGBUS,
        _ => SIGSEGV,
    }
}

// ───────────────────────────── Alarm ─────────────────────────────

static ALARMS: crate::sync::IrqMutex<alloc::collections::BTreeMap<u64, u64>> =
    crate::sync::IrqMutex::new(alloc::collections::BTreeMap::new());
static ALARM_WQ: crate::sync::WaitQueue = crate::sync::WaitQueue::new();
static ALARM_SEQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// `ms` sonra SIGALRM kurar (0 = iptal); önceki alarmın kalan süresini döner.
pub fn alarm(p: &Process, ms: u64) -> usize {
    let now = crate::time::uptime_ms();
    let prev = {
        let mut a = ALARMS.lock();
        let prev = a.remove(&p.pid).map(|d| d.saturating_sub(now)).unwrap_or(0);
        if ms > 0 {
            a.insert(p.pid, now.saturating_add(ms));
        }
        prev
    };
    ALARM_SEQ.fetch_add(1, Ordering::AcqRel);
    ALARM_WQ.wake_all();
    // Negatif değerler hata sayılır: çok uzun süre öyle görünmesin.
    prev.min(isize::MAX as u64) as usize
}

/// Süreç bitince alarmını kaldırır.
pub fn on_exit(pid: u64) {
    ALARMS.lock().remove(&pid);
}

/// Alarm görevi: süresi dolanlara SIGALRM gönderir.
pub fn init() {
    task::spawn("alarm", || {
        loop {
            let now = crate::time::uptime_ms();
            let due: Vec<u64> = {
                let mut a = ALARMS.lock();
                let due: Vec<u64> = a.iter().filter(|&(_, &d)| d <= now).map(|(&pid, _)| pid).collect();
                for pid in &due {
                    a.remove(pid);
                }
                due
            };
            for pid in due {
                if let Some(p) = proc::get(pid) {
                    let _ = send(&p, SIGALRM);
                }
            }
            let next = ALARMS.lock().values().min().copied();
            let seq = ALARM_SEQ.load(Ordering::Acquire);
            let cond = || ALARM_SEQ.load(Ordering::Acquire) != seq;
            match next {
                Some(d) => {
                    let wait = d.saturating_sub(crate::time::uptime_ms()).max(1);
                    ALARM_WQ.wait_until_timeout_uninterruptible(cond, wait.saturating_mul(1_000_000));
                }
                None => ALARM_WQ.wait_until_uninterruptible(cond),
            }
        }
    });
}
