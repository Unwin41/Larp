//! Görevler (thread'ler) ve zamanlayıcı.
//!
//! Tasarım:
//! - Tek bir global zamanlayıcı kilidi (`SCHED_LOCK`) çalışma kuyruğunu, uyuyanları,
//!   bekleme kuyruklarını ve görev durumlarını korur. Kilit, bağlam değişimi boyunca
//!   tutulur ve yeni çalışan görev tarafından bırakılır (`finish_switch`). Bu sayede
//!   bir görev tamamen durdurulmadan başka bir CPU onu çalıştıramaz ve "kayıp
//!   uyandırma" olmaz.
//! - Zamanlayıcı kesmesi zaman dilimini azaltır; dilim bitince kesme dönüşünde
//!   görev değiştirilir (kernel kodu da kesilebilir; `IrqMutex` tutulurken kesilmez).
//! - Her CPU'nun bir boşta (idle) görevi vardır; kuyruk boşken `hlt` ile bekler.

pub mod switch;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BinaryHeap, VecDeque};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::cmp::Reverse;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::arch::{self, interrupts};
use crate::smp::{self, percpu};
use crate::sync::RawSpinLock;

pub type Tid = u64;

pub const KERNEL_STACK_SIZE: usize = 64 * 1024;
/// Zaman dilimi (tık sayısı; HZ=250 → 20 ms).
const TIME_SLICE: u32 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Ready,
    Running,
    Blocked,
    Dead,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Ready => "hazır",
            State::Running => "çalışıyor",
            State::Blocked => "bekliyor",
            State::Dead => "bitti",
        }
    }
}

pub struct Thread {
    pub id: Tid,
    pub name: String,
    /// Zamanlayıcı kilidi altında değişir.
    state: UnsafeCell<State>,
    /// Kaydedilmiş yığın işaretçisi (bağlam).
    rsp: UnsafeCell<u64>,
    pub kstack_top: u64,
    kstack_size: usize,
    owns_stack: bool,
    pub is_idle: bool,
    /// Kullanıcı süreci adres alanı (PML4 fiziksel adresi; 0 = kernel tabloları).
    /// Süreç sonlanırken tablolar serbest bırakılmadan önce 0 yapılır; yoksa
    /// görev o arada kesilip yeniden seçilirse serbest bırakılmış tabloya geçilir.
    pub cr3: AtomicU64,
    /// Bu görevin ait olduğu süreç kimliği (0 = kernel).
    pub pid: AtomicU64,
    /// Bekleme kuşağı: zaman aşımı ve kuyruk uyandırmalarının karışmaması için.
    wait_seq: AtomicU64,
    slice: AtomicU32,
    pub cpu_ticks: AtomicU64,
    pub last_cpu: AtomicU32,
    /// Kullanıcı modu FS tabanı (TLS).
    pub fs_base: AtomicU64,
    /// Sonlandırma isteği: bloklayan beklemeler kesilir.
    pub killed: core::sync::atomic::AtomicBool,
    /// Kullanıcı iş parçacıklarının FPU/SSE durumu (çekirdek görevlerinde yok)
    fpu: Option<arch::fpu::FpuState>,
}

unsafe impl Send for Thread {}
unsafe impl Sync for Thread {}

impl Thread {
    pub fn state(&self) -> State {
        unsafe { *self.state.get() }
    }

    fn set_state(&self, s: State) {
        unsafe { *self.state.get() = s };
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        if self.owns_stack {
            crate::mm::free_kernel_stack(self.kstack_top, self.kstack_size);
        }
    }
}

struct Sleeper {
    wake_at: u64,
    seq: u64,
    thread: Arc<Thread>,
}

impl PartialEq for Sleeper {
    fn eq(&self, o: &Self) -> bool {
        self.wake_at == o.wake_at
    }
}
impl Eq for Sleeper {}
impl PartialOrd for Sleeper {
    fn partial_cmp(&self, o: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Sleeper {
    fn cmp(&self, o: &Self) -> core::cmp::Ordering {
        self.wake_at.cmp(&o.wake_at)
    }
}

struct Sched {
    runq: VecDeque<Arc<Thread>>,
    sleepers: BinaryHeap<Reverse<Sleeper>>,
    threads: BTreeMap<Tid, Arc<Thread>>,
}

struct SchedCell(UnsafeCell<Sched>);
unsafe impl Sync for SchedCell {}

static SCHED_LOCK: RawSpinLock = RawSpinLock::new();
static SCHED: SchedCell = SchedCell(UnsafeCell::new(Sched {
    runq: VecDeque::new(),
    sleepers: BinaryHeap::new(),
    threads: BTreeMap::new(),
}));
static RUNQ_LEN: AtomicUsize = AtomicUsize::new(0);
static NEXT_TID: AtomicU64 = AtomicU64::new(1);
static NEXT_SLEEP_DEADLINE: AtomicU64 = AtomicU64::new(u64::MAX);

/// # Güvenlik
/// Zamanlayıcı kilidi tutulmalıdır.
unsafe fn sched() -> &'static mut Sched {
    unsafe { &mut *SCHED.0.get() }
}

/// Kesmeler kapalı ve zamanlayıcı kilidi tutulurken `f`'i çalıştırır.
fn with_sched<R>(f: impl FnOnce(&mut Sched) -> R) -> R {
    let irq = interrupts::are_enabled();
    interrupts::disable();
    SCHED_LOCK.lock();
    let r = f(unsafe { sched() });
    SCHED_LOCK.unlock();
    if irq {
        interrupts::enable();
    }
    r
}

/// Şu anda çalışan görev.
pub fn current() -> Arc<Thread> {
    arch::without_interrupts(|| {
        unsafe { (*percpu().current.get()).clone() }.expect("geçerli görev yok")
    })
}

pub fn current_tid() -> Tid {
    arch::without_interrupts(|| unsafe {
        (*percpu().current.get())
            .as_ref()
            .map(|t| t.id)
            .unwrap_or(0)
    })
}

fn alloc_tid() -> Tid {
    NEXT_TID.fetch_add(1, Ordering::Relaxed)
}

fn new_thread(name: &str, kstack_top: u64, owns_stack: bool, is_idle: bool, cr3: u64) -> Thread {
    Thread {
        id: alloc_tid(),
        name: String::from(name),
        state: UnsafeCell::new(State::Ready),
        rsp: UnsafeCell::new(0),
        kstack_top,
        kstack_size: KERNEL_STACK_SIZE,
        owns_stack,
        is_idle,
        cr3: AtomicU64::new(cr3),
        pid: AtomicU64::new(0),
        wait_seq: AtomicU64::new(0),
        slice: AtomicU32::new(TIME_SLICE),
        cpu_ticks: AtomicU64::new(0),
        last_cpu: AtomicU32::new(0),
        fs_base: AtomicU64::new(0),
        killed: core::sync::atomic::AtomicBool::new(false),
        fpu: None,
    }
}

// ───────────────────────────── Başlatma ─────────────────────────────

/// BSP'de çalışan mevcut akışı ilk görev olarak kaydeder ve BSP'nin idle görevini oluşturur.
pub fn init(boot_stack_top: u64) {
    let boot = Arc::new(new_thread("kmain", boot_stack_top, false, false, 0));
    boot.set_state(State::Running);
    let idle = create_idle_thread(0);
    let cpu = percpu();
    unsafe {
        *cpu.current.get() = Some(boot.clone());
        *cpu.idle_thread.get() = Some(idle);
    }
    with_sched(|s| {
        s.threads.insert(boot.id, boot);
    });
    crate::time::set_tick_hook(on_tick);
    interrupts::set_return_hook(on_interrupt_return);
    interrupts::register_handler(interrupts::vector::IPI_RESCHEDULE, |_| {
        percpu().need_resched.store(true, Ordering::Relaxed);
    });
}

/// Bir CPU için idle görevi oluşturur (yığını hazır, henüz çalışmıyor).
pub fn create_idle_thread(cpu_index: usize) -> Arc<Thread> {
    let top = crate::mm::alloc_kernel_stack(KERNEL_STACK_SIZE).expect("idle yığını ayrılamadı");
    let mut name = String::from("idle/");
    name.push_str(itoa(cpu_index as u64).as_str());
    let t = new_thread(&name, top, true, true, 0);
    unsafe {
        *t.rsp.get() = switch::prepare_stack(top, idle_entry as fn(usize) as usize as u64, 0)
    };
    Arc::new(t)
}

fn itoa(mut v: u64) -> String {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    String::from(core::str::from_utf8(&buf[i..]).unwrap())
}

/// Idle döngüsü: iş varsa zamanlayıcıyı çağır, yoksa bir sonraki kesmeye kadar uyu.
pub fn idle_loop() -> ! {
    let cpu = percpu();
    loop {
        interrupts::disable();
        if RUNQ_LEN.load(Ordering::Relaxed) > 0 || cpu.need_resched.load(Ordering::Relaxed) {
            schedule();
            continue;
        }
        cpu.is_idle.store(true, Ordering::Relaxed);
        arch::enable_and_hlt();
        cpu.is_idle.store(false, Ordering::Relaxed);
    }
}

fn idle_entry(_: usize) {
    idle_loop()
}

// ───────────────────────────── Görev oluşturma ─────────────────────────────

/// Yeni bir kernel görevi başlatır.
pub fn spawn<F: FnOnce() + Send + 'static>(name: &str, f: F) -> Arc<Thread> {
    let boxed: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(f));
    let arg = Box::into_raw(boxed) as usize;
    spawn_raw(name, call_boxed, arg, 0, 0)
}

fn call_boxed(arg: usize) {
    let f = unsafe { Box::from_raw(arg as *mut Box<dyn FnOnce() + Send>) };
    f();
}

/// Düşük seviye görev oluşturma: `entry(arg)` yeni yığında çalışır.
pub fn spawn_raw(name: &str, entry: fn(usize), arg: usize, cr3: u64, pid: u64) -> Arc<Thread> {
    let top = crate::mm::alloc_kernel_stack(KERNEL_STACK_SIZE).expect("kernel yığını ayrılamadı");
    let mut t = new_thread(name, top, true, false, cr3);
    t.pid.store(pid, Ordering::Relaxed);
    if cr3 != 0 {
        t.fpu = arch::fpu::FpuState::new();
    }
    unsafe { *t.rsp.get() = switch::prepare_stack(top, entry as usize as u64, arg as u64) };
    let t = Arc::new(t);
    with_sched(|s| {
        s.threads.insert(t.id, t.clone());
        make_ready(s, t.clone());
    });
    t
}

/// Yeni görevler `task_trampoline` üzerinden buraya gelir.
#[unsafe(no_mangle)]
extern "C" fn task_start(entry: usize, arg: usize) -> ! {
    let entry: fn(usize) = unsafe { core::mem::transmute(entry) };
    finish_switch();
    interrupts::enable();
    entry(arg);
    exit_current()
}

// ───────────────────────────── Zamanlama ─────────────────────────────

fn make_ready(s: &mut Sched, t: Arc<Thread>) {
    t.set_state(State::Ready);
    s.runq.push_back(t);
    RUNQ_LEN.store(s.runq.len(), Ordering::Relaxed);
    // Boşta bekleyen bir CPU varsa uyandır.
    if let Some(cpu) = smp::find_idle_cpu() {
        crate::arch::apic::send_ipi(cpu.apic_id, interrupts::vector::IPI_RESCHEDULE);
    }
}

/// Başka bir göreve geçer (geçerli görev hâlâ çalışabilir durumdaysa kuyruğa eklenir).
///
/// Kesmeler kapalıyken çağrılmalıdır.
pub fn schedule() {
    debug_assert!(!interrupts::are_enabled());
    SCHED_LOCK.lock();
    schedule_locked();
}

/// Zamanlayıcı kilidi tutulurken çağrılır; dönüşte kilit bırakılmıştır.
fn schedule_locked() {
    let cpu = percpu();
    cpu.need_resched.store(false, Ordering::Relaxed);
    let s = unsafe { sched() };
    let prev = unsafe { (*cpu.current.get()).clone().unwrap() };

    if prev.state() == State::Running {
        if prev.is_idle {
            prev.set_state(State::Ready);
        } else {
            prev.slice.store(TIME_SLICE, Ordering::Relaxed);
            make_ready_no_kick(s, prev.clone());
        }
    }

    let next = match s.runq.pop_front() {
        Some(t) => t,
        None => unsafe { (*cpu.idle_thread.get()).clone().unwrap() },
    };
    RUNQ_LEN.store(s.runq.len(), Ordering::Relaxed);

    if Arc::ptr_eq(&prev, &next) {
        next.set_state(State::Running);
        SCHED_LOCK.unlock();
        return;
    }

    next.set_state(State::Running);
    next.last_cpu.store(cpu.index as u32, Ordering::Relaxed);

    // Adres alanı ve kernel yığını.
    let next_cr3 = next.cr3.load(Ordering::Acquire);
    let want_cr3 = if next_cr3 != 0 {
        next_cr3
    } else {
        crate::mm::paging::KERNEL_PML4.load(Ordering::Relaxed)
    };
    if arch::cpu::read_cr3() != want_cr3 {
        unsafe { arch::cpu::write_cr3(want_cr3) };
    }
    cpu.set_kernel_stack(next.kstack_top);
    // Kullanıcı TLS (FS tabanı)
    let fs = next.fs_base.load(Ordering::Relaxed);
    if fs != prev.fs_base.load(Ordering::Relaxed) || next_cr3 != 0 {
        unsafe { arch::cpu::wrmsr(arch::cpu::msr::IA32_FS_BASE, fs) };
    }

    if prev.state() == State::Dead {
        let dead = s.threads.remove(&prev.id);
        unsafe { *cpu.prev_dead.get() = dead };
    }

    // Kullanıcı kayan nokta durumu (çekirdek FPU kullanmaz)
    if let Some(f) = &prev.fpu
        && prev.state() != State::Dead
    {
        unsafe { f.save() };
    }
    if let Some(f) = &next.fpu {
        unsafe { f.restore() };
    }

    let prev_rsp = prev.rsp.get();
    let next_rsp = unsafe { *next.rsp.get() };
    unsafe { *cpu.current.get() = Some(next.clone()) };
    // Ölü görevin yığınında Arc kalmasın: referansları geçişten önce bırak.
    drop(prev);
    drop(next);

    unsafe { switch::task_switch(prev_rsp, next_rsp) };

    // Bu görev yeniden seçildiğinde (belki başka bir CPU'da) buradan devam eder.
    finish_switch();
}

fn make_ready_no_kick(s: &mut Sched, t: Arc<Thread>) {
    t.set_state(State::Ready);
    s.runq.push_back(t);
}

/// Bağlam değişiminden sonra yeni görevde çalışır: kilidi bırakır, ölü görevi temizler.
fn finish_switch() {
    let cpu = percpu();
    let dead = unsafe { (*cpu.prev_dead.get()).take() };
    SCHED_LOCK.unlock();
    drop(dead);
}

/// İşlemciyi gönüllü olarak bırakır.
pub fn yield_now() {
    let irq = interrupts::are_enabled();
    interrupts::disable();
    schedule();
    if irq {
        interrupts::enable();
    }
}

/// Geçerli görevi sonlandırır.
pub fn exit_current() -> ! {
    interrupts::disable();
    SCHED_LOCK.lock();
    let cur = current_locked();
    cur.set_state(State::Dead);
    drop(cur);
    schedule_locked();
    unreachable!("ölü görev yeniden çalıştı");
}

fn current_locked() -> Arc<Thread> {
    unsafe { (*percpu().current.get()).clone().unwrap() }
}

// ───────────────────────────── Zamanlayıcı kesmesi ─────────────────────────────

fn on_tick(_frame: &mut interrupts::TrapFrame) {
    let cpu = percpu();
    cpu.ticks.fetch_add(1, Ordering::Relaxed);
    let cur = unsafe {
        (*cpu.current.get())
            .as_ref()
            .map(|t| t as *const Arc<Thread>)
    };
    if let Some(cur) = cur {
        let cur = unsafe { &*cur };
        if cur.is_idle {
            cpu.idle_ticks.fetch_add(1, Ordering::Relaxed);
            if RUNQ_LEN.load(Ordering::Relaxed) > 0 {
                cpu.need_resched.store(true, Ordering::Relaxed);
            }
        } else {
            cur.cpu_ticks.fetch_add(1, Ordering::Relaxed);
            let left = cur.slice.load(Ordering::Relaxed).saturating_sub(1);
            cur.slice.store(left, Ordering::Relaxed);
            if left == 0 {
                cur.slice.store(TIME_SLICE, Ordering::Relaxed);
                if RUNQ_LEN.load(Ordering::Relaxed) > 0 {
                    cpu.need_resched.store(true, Ordering::Relaxed);
                }
            }
        }
    }
    // Süresi dolan uyuyanları uyandır (yalnızca BSP).
    if cpu.index == 0 && crate::time::uptime_ns() >= NEXT_SLEEP_DEADLINE.load(Ordering::Relaxed) {
        wake_expired_sleepers();
    }
}

fn on_interrupt_return(frame: &mut interrupts::TrapFrame) {
    let cpu = percpu();
    if cpu.need_resched.load(Ordering::Relaxed) && cpu.preempt_count.load(Ordering::Relaxed) == 0 {
        schedule();
    }
    // Kullanıcı moduna dönerken bekleyen sonlandırma isteğini uygula.
    crate::proc::check_killed(frame);
}

fn wake_expired_sleepers() {
    let now = crate::time::uptime_ns();
    with_sched(|s| {
        while let Some(Reverse(top)) = s.sleepers.peek() {
            if top.wake_at > now {
                break;
            }
            let Reverse(sl) = s.sleepers.pop().unwrap();
            if sl.thread.state() == State::Blocked
                && sl.thread.wait_seq.load(Ordering::Relaxed) == sl.seq
            {
                make_ready(s, sl.thread);
            }
        }
        let next = s
            .sleepers
            .peek()
            .map(|Reverse(sl)| sl.wake_at)
            .unwrap_or(u64::MAX);
        NEXT_SLEEP_DEADLINE.store(next, Ordering::Relaxed);
    });
}

// ───────────────────────────── Bekleme ─────────────────────────────

/// Bir olayı bekleyen görevlerin kuyruğu. Zamanlayıcı kilidiyle korunur.
pub struct WaitQueue {
    waiters: UnsafeCell<VecDeque<(u64, Arc<Thread>)>>,
}

unsafe impl Sync for WaitQueue {}
unsafe impl Send for WaitQueue {}

impl Default for WaitQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl WaitQueue {
    pub const fn new() -> Self {
        Self {
            waiters: UnsafeCell::new(VecDeque::new()),
        }
    }

    /// `cond` doğru olana kadar bekler. `cond` zamanlayıcı kilidi altında çağrılır:
    /// içinde kısa süreli spinlock alınabilir; uyandıran taraf `wake_*`'ı bu kilitleri
    /// tutmadan çağırmalıdır.
    ///
    /// Görev sonlandırılırsa (`killed`) `false` döner.
    #[must_use]
    pub fn wait_until(&self, mut cond: impl FnMut() -> bool) -> bool {
        self.wait_until_deadline(&mut cond, None, true)
    }

    /// Sonlandırma isteğiyle kesilmeyen bekleme (ör. kilitler).
    pub fn wait_until_uninterruptible(&self, mut cond: impl FnMut() -> bool) {
        self.wait_until_deadline(&mut cond, None, false);
    }

    /// Zaman aşımlı bekleme. Koşul sağlanırsa `true`; süre dolarsa ya da görev
    /// sonlandırılırsa `false`.
    pub fn wait_until_timeout(&self, mut cond: impl FnMut() -> bool, timeout_ns: u64) -> bool {
        let deadline = crate::time::uptime_ns().saturating_add(timeout_ns);
        self.wait_until_deadline(&mut cond, Some(deadline), true)
    }

    fn wait_until_deadline(
        &self,
        cond: &mut dyn FnMut() -> bool,
        deadline: Option<u64>,
        interruptible: bool,
    ) -> bool {
        loop {
            let irq = interrupts::are_enabled();
            interrupts::disable();
            SCHED_LOCK.lock();
            if cond() {
                SCHED_LOCK.unlock();
                if irq {
                    interrupts::enable();
                }
                return true;
            }
            if let Some(d) = deadline {
                if crate::time::uptime_ns() >= d {
                    SCHED_LOCK.unlock();
                    if irq {
                        interrupts::enable();
                    }
                    return false;
                }
            }
            let cur = current_locked();
            if interruptible && cur.killed.load(Ordering::Relaxed) {
                drop(cur);
                SCHED_LOCK.unlock();
                if irq {
                    interrupts::enable();
                }
                return false;
            }
            let seq = cur.wait_seq.fetch_add(1, Ordering::Relaxed) + 1;
            cur.set_state(State::Blocked);
            unsafe { (*self.waiters.get()).push_back((seq, cur.clone())) };
            if let Some(d) = deadline {
                add_sleeper(unsafe { sched() }, d, seq, cur.clone());
            }
            drop(cur);
            schedule_locked();
            if irq {
                interrupts::enable();
            }
        }
    }

    fn wake(&self, all: bool) -> usize {
        with_sched(|s| {
            let q = unsafe { &mut *self.waiters.get() };
            let mut woken = 0;
            while let Some((seq, t)) = q.pop_front() {
                if t.state() == State::Blocked && t.wait_seq.load(Ordering::Relaxed) == seq {
                    make_ready(s, t);
                    woken += 1;
                    if !all {
                        break;
                    }
                }
            }
            woken
        })
    }

    pub fn wake_one(&self) -> bool {
        self.wake(false) > 0
    }

    pub fn wake_all(&self) -> usize {
        self.wake(true)
    }

    /// Kesme bağlamından güvenle çağrılabilir mi: evet (kilit kesmeleri kapatır).
    pub fn has_waiters(&self) -> bool {
        with_sched(|_| unsafe { !(*self.waiters.get()).is_empty() })
    }
}

fn add_sleeper(s: &mut Sched, wake_at: u64, seq: u64, t: Arc<Thread>) {
    s.sleepers.push(Reverse(Sleeper {
        wake_at,
        seq,
        thread: t,
    }));
    let cur = NEXT_SLEEP_DEADLINE.load(Ordering::Relaxed);
    if wake_at < cur {
        NEXT_SLEEP_DEADLINE.store(wake_at, Ordering::Relaxed);
    }
}

/// Geçerli görevi en az `ns` nanosaniye uyutur.
pub fn sleep_ns(ns: u64) {
    let deadline = crate::time::uptime_ns().saturating_add(ns);
    let irq = interrupts::are_enabled();
    loop {
        interrupts::disable();
        SCHED_LOCK.lock();
        if crate::time::uptime_ns() >= deadline {
            SCHED_LOCK.unlock();
            break;
        }
        let cur = current_locked();
        if cur.killed.load(Ordering::Relaxed) {
            drop(cur);
            SCHED_LOCK.unlock();
            break;
        }
        let seq = cur.wait_seq.fetch_add(1, Ordering::Relaxed) + 1;
        cur.set_state(State::Blocked);
        add_sleeper(unsafe { sched() }, deadline, seq, cur.clone());
        drop(cur);
        schedule_locked();
    }
    if irq {
        interrupts::enable();
    }
}

/// Görevin sonlandırılmasını ister: bayrağı kurar ve bekliyorsa uyandırır.
pub fn interrupt(t: &Arc<Thread>) {
    t.killed.store(true, Ordering::Release);
    with_sched(|s| {
        if t.state() == State::Blocked {
            make_ready(s, t.clone());
        }
    });
}

/// Kimliği verilen görevi bulur.
pub fn find(tid: Tid) -> Option<Arc<Thread>> {
    with_sched(|s| s.threads.get(&tid).cloned())
}

pub fn sleep_ms(ms: u64) {
    sleep_ns(ms * 1_000_000);
}

// ───────────────────────────── Bilgi ─────────────────────────────

#[derive(Clone)]
pub struct ThreadInfo {
    pub id: Tid,
    pub pid: u64,
    pub name: String,
    pub state: State,
    pub cpu_ticks: u64,
    pub last_cpu: u32,
}

pub fn list_threads() -> Vec<ThreadInfo> {
    let threads: Vec<Arc<Thread>> = with_sched(|s| s.threads.values().cloned().collect());
    threads
        .iter()
        .map(|t| ThreadInfo {
            id: t.id,
            pid: t.pid.load(Ordering::Relaxed),
            name: t.name.clone(),
            state: t.state(),
            cpu_ticks: t.cpu_ticks.load(Ordering::Relaxed),
            last_cpu: t.last_cpu.load(Ordering::Relaxed),
        })
        .collect()
}

pub fn thread_count() -> usize {
    with_sched(|s| s.threads.len())
}

/// Ölü görevlerin kaynaklarını hemen bırakmak için kullanılmaz; bilgi amaçlı.
pub fn runqueue_len() -> usize {
    RUNQ_LEN.load(Ordering::Relaxed)
}
