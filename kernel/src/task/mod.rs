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
use alloc::collections::{BTreeMap, VecDeque};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::arch::{self, interrupts};
use crate::smp::{self, percpu};
use crate::sync::RawSpinLock;

pub type Tid = u64;

pub const KERNEL_STACK_SIZE: usize = 64 * 1024;
/// Öncelik bantları: 0 en yüksek. `nice` değeri (-20..19) banda çevrilir.
pub const PRIO_BANDS: usize = 5;
/// Bant başına zaman dilimi (tık; HZ=250 → 4 ms/tık).
const BAND_SLICE: [u32; PRIO_BANDS] = [10, 7, 5, 3, 2];
/// Varsayılan zaman dilimi (normal bant)
const TIME_SLICE: u32 = BAND_SLICE[2];
/// Üst bantlardan art arda bu kadar seçimden sonra alt bant bir kez öne geçer
/// (açlığı önler).
const STARVE_LIMIT: u32 = 6;
/// Yük dengeleme aralığı (tık)
const BALANCE_TICKS: u64 = 25;

/// `nice` → öncelik bandı
pub fn nice_band(nice: i8) -> usize {
    match nice {
        ..=-11 => 0,
        -10..=-1 => 1,
        0 => 2,
        1..=10 => 3,
        _ => 4,
    }
}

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
    /// Bir `WaitQueue`'da kaydı var (en çok bir tane olur; zamanlayıcı kilidiyle).
    queued: AtomicBool,
    slice: AtomicU32,
    pub cpu_ticks: AtomicU64,
    pub last_cpu: AtomicU32,
    /// Kullanıcı modu FS tabanı (TLS).
    pub fs_base: AtomicU64,
    /// Sonlandırma isteği: bloklayan beklemeler kesilir.
    pub killed: AtomicBool,
    /// Kullanıcı iş parçacıklarının FPU/SSE durumu (çekirdek görevlerinde yok)
    fpu: Option<arch::fpu::FpuState>,
    /// Öncelik: -20 (en yüksek) .. 19 (en düşük)
    nice: core::sync::atomic::AtomicI8,
    /// Engellenen sinyaller (bit n = sinyal n)
    pub sig_mask: AtomicU64,
    /// Bu iş parçacığına yönelik bekleyen sinyaller
    pub sig_pending: AtomicU64,
    /// Teslim edilecek sinyal var: kesilebilir beklemeler sona ersin
    pub sig_hint: AtomicBool,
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

    /// Kesilebilir beklemeler bitmeli mi (sonlandırma ya da bekleyen sinyal)
    pub fn interrupted(&self) -> bool {
        self.killed.load(Ordering::Relaxed) || self.sig_hint.load(Ordering::Relaxed)
    }

    /// Kullanıcı FPU durumu (yalnızca kullanıcı iş parçacıklarında)
    pub fn fpu(&self) -> Option<&arch::fpu::FpuState> {
        self.fpu.as_ref()
    }

    pub fn nice(&self) -> i8 {
        self.nice.load(Ordering::Relaxed)
    }

    fn band(&self) -> usize {
        nice_band(self.nice())
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        if self.owns_stack {
            crate::mm::free_kernel_stack(self.kstack_top, self.kstack_size);
        }
    }
}

/// Bir işlemcinin çalışma kuyruğu (öncelik bantlarına bölünmüş).
struct RunQueue {
    bands: [VecDeque<Arc<Thread>>; PRIO_BANDS],
    len: usize,
    /// Alt bantlar beklerken üst banttan yapılan art arda seçimler
    favored: u32,
    /// Açlık önleme sırasında sıradaki alt bant (bantlar sırayla pay alır)
    rotor: usize,
}

impl RunQueue {
    const fn new() -> Self {
        RunQueue { bands: [const { VecDeque::new() }; PRIO_BANDS], len: 0, favored: 0, rotor: 0 }
    }

    fn push(&mut self, t: Arc<Thread>) {
        let b = t.band();
        self.bands[b].push_back(t);
        self.len += 1;
    }

    /// En yüksek öncelikli görevi seçer. Alt bantlarda bekleyen varken üst
    /// bant art arda `STARVE_LIMIT` kez seçildiyse bir kez alt bantlardan biri
    /// seçilir; alt bantlar bu payı sırayla (döner sıra) paylaşır.
    fn pop(&mut self) -> Option<Arc<Thread>> {
        let first = self.bands.iter().position(|q| !q.is_empty())?;
        let others = (first + 1..PRIO_BANDS).any(|b| !self.bands[b].is_empty());
        let band = if others && self.favored >= STARVE_LIMIT {
            self.favored = 0;
            let mut b = self.rotor.max(first + 1);
            loop {
                if b >= PRIO_BANDS {
                    b = first + 1;
                }
                if !self.bands[b].is_empty() {
                    break;
                }
                b += 1;
            }
            self.rotor = b + 1;
            b
        } else {
            if others {
                self.favored += 1;
            } else {
                self.favored = 0;
            }
            first
        };
        self.len -= 1;
        self.bands[band].pop_front()
    }

    /// Başka bir işlemciye verilecek görev, bandın sonundan (önbellekte en
    /// soğuk olan). `best`: en yüksek öncelikli bant (boştaki işlemci en acil
    /// işi alsın); değilse en düşük bant (yalnızca sayı dengelemesi).
    fn steal(&mut self, best: bool) -> Option<Arc<Thread>> {
        let band = if best {
            self.bands.iter().position(|q| !q.is_empty())?
        } else {
            self.bands.iter().rposition(|q| !q.is_empty())?
        };
        self.len -= 1;
        self.bands[band].pop_back()
    }

    fn best_band(&self) -> Option<usize> {
        self.bands.iter().position(|q| !q.is_empty())
    }
}

struct Sched {
    cpus: [RunQueue; smp::MAX_CPUS],
    /// Zaman aşımı olan bekleyenler: (uyanma anı, görev) sırasıyla; değer,
    /// görevin o beklemedeki `wait_seq`'i. Görev başına en çok bir kayıt.
    sleepers: BTreeMap<(u64, Tid), (u64, Arc<Thread>)>,
    threads: BTreeMap<Tid, Arc<Thread>>,
}

struct SchedCell(UnsafeCell<Sched>);
unsafe impl Sync for SchedCell {}

static SCHED_LOCK: RawSpinLock = RawSpinLock::new();
static SCHED: SchedCell = SchedCell(UnsafeCell::new(Sched {
    cpus: [const { RunQueue::new() }; smp::MAX_CPUS],
    sleepers: BTreeMap::new(),
    threads: BTreeMap::new(),
}));
/// Tüm kuyruklardaki toplam görev sayısı (kilitsiz okunur)
static RUNQ_LEN: AtomicUsize = AtomicUsize::new(0);
/// İşlemci başına kuyruk uzunluğu (kilitsiz okunur)
static CPU_QLEN: [AtomicUsize; smp::MAX_CPUS] = [const { AtomicUsize::new(0) }; smp::MAX_CPUS];
/// İşlemci başına kuyruktaki en iyi bant (`PRIO_BANDS` = boş)
static CPU_BEST: [AtomicUsize; smp::MAX_CPUS] = [const { AtomicUsize::new(PRIO_BANDS) }; smp::MAX_CPUS];
/// Yük dengeleme sayaçları
static STEALS: AtomicU64 = AtomicU64::new(0);
static MIGRATIONS: AtomicU64 = AtomicU64::new(0);
/// Bütün bekleme kuyruklarındaki kayıt sayısı (bilgi ve test için)
static WAIT_ENTRIES: AtomicUsize = AtomicUsize::new(0);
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
        queued: AtomicBool::new(false),
        slice: AtomicU32::new(TIME_SLICE),
        cpu_ticks: AtomicU64::new(0),
        last_cpu: AtomicU32::new(0),
        fs_base: AtomicU64::new(0),
        killed: AtomicBool::new(false),
        nice: core::sync::atomic::AtomicI8::new(0),
        sig_mask: AtomicU64::new(0),
        sig_pending: AtomicU64::new(0),
        sig_hint: AtomicBool::new(false),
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
        let streak = cpu.ticks.load(Ordering::Relaxed).saturating_sub(cpu.idle_since.load(Ordering::Relaxed));
        arch::idle::wait(&cpu.need_resched, streak);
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
    let t = create_raw(name, entry, arg, cr3, pid).expect("kernel yığını ayrılamadı");
    start(&t);
    t
}

/// Görevi oluşturur ama çalıştırmaz (`start` ile başlatılır).
pub fn create_raw(name: &str, entry: fn(usize), arg: usize, cr3: u64, pid: u64) -> Option<Arc<Thread>> {
    let top = crate::mm::alloc_kernel_stack(KERNEL_STACK_SIZE)?;
    let mut t = new_thread(name, top, true, false, cr3);
    t.pid.store(pid, Ordering::Relaxed);
    // Kullanıcı görevleri önceliği oluşturan görevden devralır.
    if pid != 0 && smp::percpu_ready() {
        let parent = arch::without_interrupts(|| unsafe {
            (*percpu().current.get()).as_ref().map(|c| (c.nice(), c.sig_mask.load(Ordering::Relaxed), c.pid.load(Ordering::Relaxed)))
        });
        if let Some((n, mask, ppid)) = parent {
            *t.nice.get_mut() = n;
            // Sinyal maskesi de devralınır (kernel görevinden başlatılan init hariç).
            if ppid != 0 {
                *t.sig_mask.get_mut() = mask;
            }
        }
    }
    if cr3 != 0 {
        t.fpu = arch::fpu::FpuState::new();
        t.fpu.as_ref()?;
    }
    unsafe { *t.rsp.get() = switch::prepare_stack(top, entry as usize as u64, arg as u64) };
    Some(Arc::new(t))
}

/// `create_raw` ile oluşturulan görevi çalışma kuyruğuna koyar.
pub fn start(t: &Arc<Thread>) {
    with_sched(|s| {
        s.threads.insert(t.id, t.clone());
        make_ready(s, t.clone());
    });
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

fn this_cpu() -> usize {
    if smp::percpu_ready() { percpu().index } else { 0 }
}

/// Bir işlemcinin yükü: kuyruktakiler + (boşta değilse) çalışan görev.
fn cpu_load(s: &Sched, i: usize) -> usize {
    let busy = smp::cpu(i).is_some_and(|c| unsafe { (*c.current.get()).as_ref() }.is_some_and(|t| !t.is_idle));
    s.cpus[i].len + busy as usize
}

fn sync_len(s: &Sched, i: usize) {
    CPU_QLEN[i].store(s.cpus[i].len, Ordering::Relaxed);
    CPU_BEST[i].store(s.cpus[i].best_band().unwrap_or(PRIO_BANDS), Ordering::Relaxed);
}

/// Uyanan görev için işlemci seçer: önbelleği sıcak olsun diye son çalıştığı
/// işlemci, o belirgin biçimde daha yüklüyse en az yüklü işlemci.
fn pick_cpu(s: &Sched, t: &Thread) -> usize {
    let n = smp::cpu_count().max(1);
    if n == 1 {
        return 0;
    }
    let online = |i: usize| smp::cpu(i).is_some_and(|c| c.online.load(Ordering::Relaxed));
    let last = t.last_cpu.load(Ordering::Relaxed) as usize;
    let mut best = if last < n && online(last) { last } else { this_cpu() };
    let mut best_load = cpu_load(s, best);
    if best_load == 0 {
        return best;
    }
    for i in 0..n {
        if i == best || !online(i) {
            continue;
        }
        let l = cpu_load(s, i);
        // Göç ancak gerçek bir kazanç varsa (önbellek kaybını karşılasın).
        if l + 1 < best_load || (l == 0 && best_load > 0) {
            best = i;
            best_load = l;
        }
    }
    best
}

fn make_ready(s: &mut Sched, t: Arc<Thread>) {
    t.set_state(State::Ready);
    let target = pick_cpu(s, &t);
    if target != t.last_cpu.load(Ordering::Relaxed) as usize {
        MIGRATIONS.fetch_add(1, Ordering::Relaxed);
    }
    let band = t.band();
    s.cpus[target].push(t);
    sync_len(s, target);
    RUNQ_LEN.fetch_add(1, Ordering::Relaxed);
    // Hedef işlemciyi uyandır ya da daha düşük öncelikli görevini kes.
    let Some(c) = smp::cpu(target) else { return };
    let preempt = unsafe { (*c.current.get()).as_ref() }.is_some_and(|cur| cur.is_idle || band < cur.band());
    if preempt {
        c.need_resched.store(true, Ordering::Relaxed);
        if target != this_cpu() && smp::percpu_ready() {
            crate::arch::apic::send_ipi(c.apic_id, interrupts::vector::IPI_RESCHEDULE);
        }
    }
}

/// Bu işlemcinin kuyruğundan, boşsa en yüklü işlemciden (çalarak) bir görev alır.
fn pick_next(s: &mut Sched, me: usize) -> Option<Arc<Thread>> {
    if let Some(t) = s.cpus[me].pop() {
        RUNQ_LEN.fetch_sub(1, Ordering::Relaxed);
        sync_len(s, me);
        return Some(t);
    }
    steal_urgent(s, me, PRIO_BANDS)
}

/// Başka bir işlemcinin kuyruğunda `than` bandından daha öncelikli bekleyen
/// en acil görevi alır (`than` = `PRIO_BANDS`: herhangi biri).
fn steal_urgent(s: &mut Sched, me: usize, than: usize) -> Option<Arc<Thread>> {
    if RUNQ_LEN.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let n = smp::cpu_count().max(1);
    let victim = (0..n)
        .filter(|&i| i != me)
        .filter_map(|i| s.cpus[i].best_band().map(|b| (b, core::cmp::Reverse(s.cpus[i].len), i)))
        .min()?;
    if victim.0 >= than {
        return None;
    }
    take(s, victim.2, true)
}

/// En yüklü işlemcinin kuyruğunda en az `min` görev varsa birini alır.
fn steal_from_busiest(s: &mut Sched, me: usize, min: usize) -> Option<Arc<Thread>> {
    if RUNQ_LEN.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let n = smp::cpu_count().max(1);
    let victim = (0..n).filter(|&i| i != me).max_by_key(|&i| s.cpus[i].len)?;
    if s.cpus[victim].len < min {
        return None;
    }
    take(s, victim, false)
}

fn take(s: &mut Sched, victim: usize, best: bool) -> Option<Arc<Thread>> {
    let t = s.cpus[victim].steal(best)?;
    RUNQ_LEN.fetch_sub(1, Ordering::Relaxed);
    sync_len(s, victim);
    STEALS.fetch_add(1, Ordering::Relaxed);
    Some(t)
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
    // Kilit (IrqMutex) tutarken uyumak yasak: sayaç işlemciye bağlıdır, görev
    // başka işlemcide uyanırsa iki işlemcinin sayacı da bozulur ve kesinti
    // (preemption) kalıcı olarak kapanır.
    let pc = cpu.preempt_count.load(Ordering::Relaxed);
    if pc != 0 {
        static REPORTED: AtomicU32 = AtomicU32::new(0);
        if REPORTED.fetch_add(1, Ordering::Relaxed) < 3 {
            let mut msg = alloc::format!(
                "\nHATA: görev {:?} kilit tutarken uyuyor (preempt_count {pc})\n",
                unsafe { (*cpu.current.get()).as_ref().map(|t| t.name.clone()) }
            );
            let _ = crate::debug::backtrace::write_current(&mut msg);
            crate::drivers::serial::_print(format_args!("{msg}"));
        }
    }
    let s = unsafe { sched() };
    let prev = unsafe { (*cpu.current.get()).clone().unwrap() };

    let me = cpu.index;
    // Dengesizlik varsa (başka bir işlemcide bekleyen çok görev) önce bir
    // görev çal; çalınan görev kendi kuyruğumuzun önüne geçmesin diye arkaya.
    if cpu.want_balance.swap(false, Ordering::Relaxed)
        && let Some(t) = {
            // Önce öncelik: başka işlemcide bizdekinden (çalışan dahil) daha
            // öncelikli bekleyen varsa onu al; yoksa sayıca dengele.
            let mine = s.cpus[me].best_band().unwrap_or(PRIO_BANDS).min(if prev.is_idle { PRIO_BANDS } else { prev.band() });
            steal_urgent(s, me, mine).or_else(|| steal_from_busiest(s, me, s.cpus[me].len + 2))
        }
    {
        t.set_state(State::Ready);
        s.cpus[me].push(t);
        sync_len(s, me);
        RUNQ_LEN.fetch_add(1, Ordering::Relaxed);
    }

    if prev.state() == State::Running {
        if prev.is_idle {
            prev.set_state(State::Ready);
        } else {
            prev.slice.store(BAND_SLICE[prev.band()], Ordering::Relaxed);
            make_ready_no_kick(s, prev.clone(), me);
        }
    }

    let next = match pick_next(s, me) {
        Some(t) => t,
        None => {
            if !prev.is_idle {
                cpu.idle_since.store(cpu.ticks.load(Ordering::Relaxed), Ordering::Relaxed);
            }
            unsafe { (*cpu.idle_thread.get()).clone().unwrap() }
        }
    };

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

fn make_ready_no_kick(s: &mut Sched, t: Arc<Thread>, cpu: usize) {
    t.set_state(State::Ready);
    s.cpus[cpu].push(t);
    sync_len(s, cpu);
    RUNQ_LEN.fetch_add(1, Ordering::Relaxed);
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
        let me = cpu.index;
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
                cur.slice.store(BAND_SLICE[cur.band()], Ordering::Relaxed);
                if CPU_QLEN[me].load(Ordering::Relaxed) > 0 {
                    cpu.need_resched.store(true, Ordering::Relaxed);
                }
            }
            // Ara sıra dengesizliğe bak: başka bir işlemcide bizden en az iki
            // fazla bekleyen görev varsa birini al.
            let n = smp::cpu_count();
            if n > 1 && cpu.ticks.load(Ordering::Relaxed) % BALANCE_TICKS == me as u64 % BALANCE_TICKS {
                let mine = CPU_QLEN[me].load(Ordering::Relaxed);
                let my_best = CPU_BEST[me].load(Ordering::Relaxed).min(cur.band());
                if (0..n).any(|i| {
                    i != me
                        && (CPU_QLEN[i].load(Ordering::Relaxed) >= mine + 2
                            || CPU_BEST[i].load(Ordering::Relaxed) < my_best)
                }) {
                    cpu.want_balance.store(true, Ordering::Relaxed);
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
    // Kullanıcı moduna dönerken bekleyen sonlandırma isteği ve sinyaller.
    crate::proc::on_user_return(frame);
}

fn wake_expired_sleepers() {
    let now = crate::time::uptime_ns();
    with_sched(|s| {
        while let Some(e) = s.sleepers.first_entry() {
            if e.key().0 > now {
                break;
            }
            let (seq, t) = e.remove();
            if t.state() == State::Blocked && t.wait_seq.load(Ordering::Relaxed) == seq {
                make_ready(s, t);
            }
        }
        let next = s.sleepers.keys().next().map_or(u64::MAX, |k| k.0);
        NEXT_SLEEP_DEADLINE.store(next, Ordering::Relaxed);
    });
}

// ───────────────────────────── Bekleme ─────────────────────────────

/// Bir olayı bekleyen görevlerin kuyruğu. Zamanlayıcı kilidiyle korunur.
///
/// Uyandıran taraf kaydı kuyruktan çıkarır; zaman aşımı, sinyal ya da
/// sonlandırma yüzünden uyanan görev ise beklemeden dönmeden önce kendi kaydını
/// siler (`leave`). Böylece kayıt sayısı bekleyen görev sayısını aşmaz ve kayıt,
/// biten görevin yığınını canlı tutamaz.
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

    /// Sinyalle kesilmeyen zaman aşımlı bekleme (sürücülerin G/Ç tamamlanması).
    pub fn wait_until_timeout_uninterruptible(&self, mut cond: impl FnMut() -> bool, timeout_ns: u64) -> bool {
        let deadline = crate::time::uptime_ns().saturating_add(timeout_ns);
        self.wait_until_deadline(&mut cond, Some(deadline), false)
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
            // Önceki turdan (varsa) kalan kayıtlar: bütün dönüş yollarından önce.
            self.leave(unsafe { sched() }, deadline);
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
            if interruptible && cur.interrupted() {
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
            cur.queued.store(true, Ordering::Relaxed);
            WAIT_ENTRIES.fetch_add(1, Ordering::Relaxed);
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

    /// Geçerli görevin bu kuyruktaki ve uyuyanlar listesindeki kaydını siler.
    /// Normal uyandırmada kayıt zaten çıkarılmıştır: kuyruk ancak zaman aşımı,
    /// sinyal ve sonlandırmada taranır. Kilit altında görevin son başvurusu
    /// bırakılmış olmaz (görev çalışıyor).
    fn leave(&self, s: &mut Sched, deadline: Option<u64>) {
        let cur = current_locked();
        if let Some(d) = deadline {
            s.sleepers.remove(&(d, cur.id));
        }
        if cur.queued.swap(false, Ordering::Relaxed) {
            let q = unsafe { &mut *self.waiters.get() };
            if let Some(i) = q.iter().position(|(_, t)| Arc::ptr_eq(t, &cur)) {
                q.remove(i);
                WAIT_ENTRIES.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }

    fn wake(&self, all: bool) -> usize {
        with_sched(|s| {
            let q = unsafe { &mut *self.waiters.get() };
            let mut woken = 0;
            while let Some((seq, t)) = q.pop_front() {
                WAIT_ENTRIES.fetch_sub(1, Ordering::Relaxed);
                t.queued.store(false, Ordering::Relaxed);
                // Süresi dolmuş ya da sinyal almış ama henüz çalışmamış görev
                // sayılmaz: uyandırma sıradakine geçer, kaybolmaz.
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
    s.sleepers.insert((wake_at, t.id), (seq, t));
    let cur = NEXT_SLEEP_DEADLINE.load(Ordering::Relaxed);
    if wake_at < cur {
        NEXT_SLEEP_DEADLINE.store(wake_at, Ordering::Relaxed);
    }
}

/// Geçerli görevi en az `ns` nanosaniye uyutur.
pub fn sleep_ns(ns: u64) {
    // Çekirdek içi beklemeler (sürücüler) sinyalle kesilmez; yalnızca
    // sonlandırma isteği kısaltır.
    sleep_inner(ns, |t| t.killed.load(Ordering::Relaxed));
}

/// Kullanıcının istediği uyku: sinyal ya da sonlandırma gelirse erken biter
/// (`false`).
pub fn sleep_ns_interruptible(ns: u64) -> bool {
    sleep_inner(ns, |t| t.interrupted())
}

fn sleep_inner(ns: u64, stop: fn(&Thread) -> bool) -> bool {
    let deadline = crate::time::uptime_ns().saturating_add(ns);
    let irq = interrupts::are_enabled();
    let mut full = true;
    loop {
        interrupts::disable();
        SCHED_LOCK.lock();
        let cur = current_locked();
        // Süre dolmadan uyandırıldıysa kayıt hâlâ listededir.
        unsafe { sched() }.sleepers.remove(&(deadline, cur.id));
        if crate::time::uptime_ns() >= deadline {
            drop(cur);
            SCHED_LOCK.unlock();
            break;
        }
        if stop(&cur) {
            drop(cur);
            SCHED_LOCK.unlock();
            full = false;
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
    full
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

/// Sinyal geldi: kesilebilir bekleme içindeyse görevi uyandırır.
pub fn signal_wake(t: &Arc<Thread>) {
    t.sig_hint.store(true, Ordering::Release);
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
    pub nice: i8,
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
            nice: t.nice(),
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

/// İşlemci başına kuyruk uzunlukları ve dengeleme sayaçları (/proc/zamanlayici)
pub fn sched_report() -> String {
    use core::fmt::Write;
    let mut out = String::new();
    let n = smp::cpu_count().max(1);
    let lens: Vec<[usize; PRIO_BANDS]> = with_sched(|s| {
        (0..n).map(|i| core::array::from_fn(|b| s.cpus[i].bands[b].len())).collect()
    });
    let _ = writeln!(out, "bantlar: 0 (nice -20..-11) 1 (-10..-1) 2 (0) 3 (1..10) 4 (11..19)");
    for (i, l) in lens.iter().enumerate() {
        let (cur, idle) = smp::cpu(i)
            .map(|c| {
                let cur = with_sched(|_| unsafe { (*c.current.get()).as_ref().map(|t| t.name.clone()) });
                (cur.unwrap_or_default(), c.is_idle.load(Ordering::Relaxed))
            })
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "işlemci {i}: kuyruk {:?}  {}",
            l,
            if idle { String::from("boşta") } else { alloc::format!("çalışan: {cur}") }
        );
    }
    let _ = writeln!(out, "çalınan görev: {}", STEALS.load(Ordering::Relaxed));
    let _ = writeln!(out, "göç: {}", MIGRATIONS.load(Ordering::Relaxed));
    let (tasks, waits, sleeps) =
        with_sched(|s| (s.threads.len(), WAIT_ENTRIES.load(Ordering::Relaxed), s.sleepers.len()));
    let _ = writeln!(out, "görev: {tasks}, bekleme kaydı: {waits}, uyuyan kaydı: {sleeps}");
    out
}

/// Hata ayıklama dökümü (Ctrl+\\): tüm görevler, kernel yığınları, kaydedilmiş
/// yığın işaretçileri ve işlemcilerin üzerindeki görevler. Kesme bağlamından
/// çağrılabilir.
pub fn debug_dump() -> String {
    use core::fmt::Write;
    let mut out = String::from("\n--- görev dökümü ---\n");
    with_sched(|s| {
        for i in 0..smp::cpu_count().max(1) {
            if let Some(c) = smp::cpu(i) {
                let cur = unsafe { (*c.current.get()).as_ref().map(|t| (t.id, t.name.clone())) };
                let _ = writeln!(out, "işlemci {i}: çalışan {:?}, kuyruk {}, boşta {}", cur, s.cpus[i].len, c.is_idle.load(Ordering::Relaxed));
            }
        }
        for t in s.threads.values() {
            let _ = writeln!(
                out,
                "tid {:>4} pid {:>3} {:<9} cpu {} nice {:>3} öldür {} kstack {:#x} rsp {:#x} cr3 {:#x} ref {}  {}",
                t.id,
                t.pid.load(Ordering::Relaxed),
                t.state().name(),
                t.last_cpu.load(Ordering::Relaxed),
                t.nice(),
                t.killed.load(Ordering::Relaxed) as u8,
                t.kstack_top,
                unsafe { *t.rsp.get() },
                t.cr3.load(Ordering::Relaxed),
                Arc::strong_count(t),
                t.name
            );
        }
    });
    out.push_str("--- son ---\n");
    out
}

/// Görevin önceliğini değiştirir. Kuyruktaysa yeni bandına taşınır.
pub fn set_nice(t: &Arc<Thread>, nice: i8) {
    let nice = nice.clamp(-20, 19);
    with_sched(|s| {
        if t.state() == State::Ready {
            for q in s.cpus.iter_mut() {
                let b = t.band();
                if let Some(pos) = q.bands[b].iter().position(|x| Arc::ptr_eq(x, t)) {
                    let x = q.bands[b].remove(pos).unwrap();
                    x.nice.store(nice, Ordering::Relaxed);
                    q.bands[nice_band(nice)].push_back(x);
                    return;
                }
            }
        }
        t.nice.store(nice, Ordering::Relaxed);
    });
}
