//! Çok işlemcili sistem desteği: CPU başına veriler ve diğer çekirdeklerin başlatılması.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use log::{info, warn};

use crate::arch::{self, apic, cpu, gdt, interrupts};
use crate::task::{self, Thread};

pub const MAX_CPUS: usize = 64;

/// CPU başına veri. GS tabanı bu yapıyı gösterir (`gs:[0]` = kendi adresi).
#[repr(C)]
pub struct PerCpu {
    self_ptr: *const PerCpu,
    /// `syscall` girişinde kullanıcı rsp'si geçici olarak burada saklanır (gs:8).
    pub syscall_user_rsp: u64,
    /// `syscall` girişinde yüklenecek kernel yığını (gs:16).
    pub syscall_kernel_rsp: u64,
    pub index: usize,
    pub apic_id: u32,
    pub tables: *mut gdt::CpuTables,
    pub preempt_count: AtomicU32,
    pub need_resched: AtomicBool,
    pub is_idle: AtomicBool,
    /// Zamanlayıcı bir sonraki seçimde başka işlemciden görev çalsın
    pub want_balance: AtomicBool,
    pub online: AtomicBool,
    pub current: UnsafeCell<Option<Arc<Thread>>>,
    pub idle_thread: UnsafeCell<Option<Arc<Thread>>>,
    pub prev_dead: UnsafeCell<Option<Arc<Thread>>>,
    pub ticks: AtomicU64,
    pub idle_ticks: AtomicU64,
    /// Bu işlemcinin boşta kalmaya başladığı tık (derin uyku kararı için)
    pub idle_since: AtomicU64,
}

unsafe impl Sync for PerCpu {}

impl PerCpu {
    fn new(index: usize, apic_id: u32, tables: *mut gdt::CpuTables) -> Self {
        Self {
            self_ptr: core::ptr::null(),
            syscall_user_rsp: 0,
            syscall_kernel_rsp: 0,
            index,
            apic_id,
            tables,
            preempt_count: AtomicU32::new(0),
            need_resched: AtomicBool::new(false),
            is_idle: AtomicBool::new(false),
            want_balance: AtomicBool::new(false),
            online: AtomicBool::new(false),
            current: UnsafeCell::new(None),
            idle_thread: UnsafeCell::new(None),
            prev_dead: UnsafeCell::new(None),
            ticks: AtomicU64::new(0),
            idle_ticks: AtomicU64::new(0),
            idle_since: AtomicU64::new(0),
        }
    }

    /// Ring 3'ten gelen kesme/sistem çağrılarının kullanacağı kernel yığını.
    pub fn set_kernel_stack(&self, top: u64) {
        let me = self as *const PerCpu as *mut PerCpu;
        unsafe {
            (*me).syscall_kernel_rsp = top;
            gdt::set_kernel_stack(&mut *self.tables, top);
        }
    }
}

static CPUS: [AtomicPtr<PerCpu>; MAX_CPUS] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; MAX_CPUS];
static CPU_COUNT: AtomicUsize = AtomicUsize::new(0);
static PERCPU_READY: AtomicBool = AtomicBool::new(false);

/// Bu CPU'nun verisi.
#[inline]
pub fn percpu() -> &'static PerCpu {
    let p: *const PerCpu;
    unsafe {
        core::arch::asm!("mov {}, gs:[0]", out(reg) p, options(nostack, readonly, preserves_flags))
    };
    unsafe { &*p }
}

pub fn percpu_ready() -> bool {
    PERCPU_READY.load(Ordering::Relaxed)
}

pub fn cpu_count() -> usize {
    CPU_COUNT.load(Ordering::Relaxed)
}

pub fn cpu(i: usize) -> Option<&'static PerCpu> {
    let p = CPUS.get(i)?.load(Ordering::Acquire);
    (!p.is_null()).then(|| unsafe { &*p })
}

pub fn is_bsp() -> bool {
    !PERCPU_READY.load(Ordering::Relaxed) || percpu().index == 0
}

#[inline]
pub fn preempt_disable() {
    if PERCPU_READY.load(Ordering::Relaxed) {
        percpu().preempt_count.fetch_add(1, Ordering::Relaxed);
    }
}

#[inline]
pub fn preempt_enable() {
    if PERCPU_READY.load(Ordering::Relaxed) {
        percpu().preempt_count.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Boşta bekleyen (bu CPU dışında) bir CPU bulur.
pub fn find_idle_cpu() -> Option<&'static PerCpu> {
    if !PERCPU_READY.load(Ordering::Relaxed) {
        return None;
    }
    let me = percpu().index;
    (0..cpu_count())
        .filter(|&i| i != me)
        .filter_map(cpu)
        .find(|c| c.online.load(Ordering::Relaxed) && c.is_idle.load(Ordering::Relaxed))
}

fn install(pc: &'static mut PerCpu) -> &'static PerCpu {
    pc.self_ptr = pc as *const PerCpu;
    let addr = pc as *const PerCpu as u64;
    unsafe {
        cpu::wrmsr(cpu::msr::IA32_GS_BASE, addr);
        cpu::wrmsr(cpu::msr::IA32_KERNEL_GS_BASE, 0);
    }
    CPUS[pc.index].store(pc as *mut PerCpu, Ordering::Release);
    pc
}

/// BSP'nin CPU verisini kurar (heap ve APIC hazır olduktan sonra).
pub fn init_bsp() {
    let tables = unsafe { gdt::bsp_tables().0 as *mut gdt::CpuTables };
    let pc = Box::leak(Box::new(PerCpu::new(0, apic::id(), tables)));
    let pc = install(pc);
    pc.online.store(true, Ordering::Relaxed);
    CPU_COUNT.store(1, Ordering::Relaxed);
    PERCPU_READY.store(true, Ordering::Release);

    interrupts::register_handler(interrupts::vector::IPI_HALT, |_| arch::halt_forever());
    interrupts::register_handler(interrupts::vector::IPI_TLB_FLUSH, |_| {
        unsafe { cpu::write_cr3(cpu::read_cr3()) };
        SHOOTDOWN_PENDING.fetch_sub(1, Ordering::AcqRel);
    });
    crate::panic::set_halt_others_hook(|| {
        if cpu_count() > 1 {
            apic::broadcast_ipi(interrupts::vector::IPI_HALT);
        }
    });
}

static ONLINE: AtomicUsize = AtomicUsize::new(1);

static SHOOTDOWN_LOCK: AtomicBool = AtomicBool::new(false);
static SHOOTDOWN_PENDING: AtomicUsize = AtomicUsize::new(0);

/// Diğer işlemcilerin TLB'lerini temizler ve hepsi bitirene kadar bekler
/// (kullanıcı sayfası kaldırıldıktan sonra, çerçeve geri verilmeden önce).
///
/// Kesmeler açıkken çağrılmalıdır: iki işlemci aynı anda isterse biri kilidi
/// beklerken diğerinin kesmesini işleyebilmelidir.
pub fn tlb_shootdown() {
    let others = ONLINE.load(Ordering::Acquire).saturating_sub(1);
    if others == 0 {
        return;
    }
    debug_assert!(interrupts::are_enabled(), "tlb_shootdown kesmeler kapalıyken çağrıldı");
    while SHOOTDOWN_LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    SHOOTDOWN_PENDING.store(others, Ordering::Release);
    apic::broadcast_ipi(interrupts::vector::IPI_TLB_FLUSH);
    let start = crate::time::uptime_ns();
    while SHOOTDOWN_PENDING.load(Ordering::Acquire) > 0 {
        if crate::time::uptime_ns() - start > 500_000_000 {
            warn!("TLB temizliği: {} işlemci yanıt vermedi", SHOOTDOWN_PENDING.load(Ordering::Relaxed));
            break;
        }
        core::hint::spin_loop();
    }
    SHOOTDOWN_LOCK.store(false, Ordering::Release);
}

/// Başlatılan bütün AP'ler kendi yığınlarına geçti mi? Geçmeyen varsa
/// Limine'nin AP yığınları hâlâ kullanımda olabilir (bootloader belleği
/// geri alınmamalı).
pub fn aps_settled() -> bool {
    ONLINE.load(Ordering::Acquire) >= CPU_COUNT.load(Ordering::Acquire)
}

/// Diğer işlemcileri başlatır ve hazır olmalarını bekler.
pub fn start_aps() {
    let Some(mp) = crate::boot::MP.response() else {
        warn!("Limine MP yanıtı yok; tek işlemci kullanılacak");
        return;
    };
    let bsp_id = mp.bsp_lapic_id;
    let mut index = 1;
    for info in mp.cpus() {
        if info.lapic_id == bsp_id || index >= MAX_CPUS {
            continue;
        }
        let tables = Box::leak(Box::new(gdt::CpuTables::new())) as *mut gdt::CpuTables;
        let pc = Box::leak(Box::new(PerCpu::new(index, info.lapic_id, tables)));
        let idle = task::create_idle_thread(index);
        unsafe { *pc.idle_thread.get() = Some(idle) };
        CPUS[index].store(pc as *mut PerCpu, Ordering::Release);
        info.bootstrap(ap_entry, pc as *mut PerCpu as u64);
        index += 1;
    }
    CPU_COUNT.store(index, Ordering::Release);

    // En fazla ~3 sn bekle.
    let deadline = crate::time::uptime_ms() + 3000;
    while ONLINE.load(Ordering::Acquire) < index && crate::time::uptime_ms() < deadline {
        core::hint::spin_loop();
    }
    info!(
        "SMP          : {}/{} işlemci çevrimiçi",
        ONLINE.load(Ordering::Relaxed),
        index
    );
}

/// Ek işlemcilerin giriş noktası (Limine tarafından çağrılır).
unsafe extern "C" fn ap_entry(info: &limine::mp::MpInfo) -> ! {
    let pc = unsafe { &mut *(info.extra_argument() as *mut PerCpu) };

    // Kernel sayfa tablolarına geç; CPU verisini (GS) her şeyden önce kur.
    unsafe { cpu::write_cr3(crate::mm::paging::KERNEL_PML4.load(Ordering::Acquire)) };
    let pc = install(pc);
    crate::mm::paging::init_pat();
    cpu::enable_features(&cpu::features());
    let ist =
        core::array::from_fn(|_| crate::mm::alloc_kernel_stack(16 * 1024).expect("IST yığını"));
    gdt::load(unsafe { &mut *pc.tables }, ist);
    interrupts::load_idt();
    apic::init_local();
    crate::syscall::init_cpu();
    let idle = unsafe { (*pc.idle_thread.get()).clone().unwrap() };
    unsafe { *pc.current.get() = Some(idle.clone()) };
    pc.set_kernel_stack(idle.kstack_top);
    let top = idle.kstack_top;
    drop(idle);

    // Çevrimiçi bildirimi kendi yığınımıza geçtikten sonra (ap_idle): BSP
    // bundan sonra Limine'nin AP yığınının bulunduğu belleği geri alır.
    unsafe { arch::stack::switch_to_stack(top, ap_idle) }
}

extern "C" fn ap_idle() -> ! {
    percpu().online.store(true, Ordering::Release);
    ONLINE.fetch_add(1, Ordering::AcqRel);
    crate::time::start_local_timer();
    interrupts::enable();
    task::idle_loop()
}
