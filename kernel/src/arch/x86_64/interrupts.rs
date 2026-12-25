//! Kesme tanımlayıcı tablosu (IDT), kesme girişi ve istisna işleyicileri.
//!
//! Her vektörün kendi küçük assembly stub'ı vardır (build.rs üretir). Stub'lar
//! ortak `isr_common` girişine atlar; o da tüm genel amaçlı register'ları
//! yığına kaydedip [`TrapFrame`] ile Rust tarafındaki `trap_dispatch`'i çağırır.
//! Dönüşte register'lar `TrapFrame`'den geri yüklenir; bu sayede bir kesme
//! işleyicisi (ör. zamanlayıcı) frame'i değiştirerek başka bir göreve geçebilir.

use core::arch::{asm, global_asm};
use core::fmt;
use core::sync::atomic::{AtomicUsize, Ordering};

use super::cpu;
use super::gdt::{self, KERNEL_CS};

global_asm!(include_str!(concat!(env!("OUT_DIR"), "/isr_stubs.s")));

global_asm!(
    r#"
.section .text.isr, "ax"
.global isr_common
.global isr_return
isr_common:
    // SMAP: kesilen kod AC'yi açık bırakmış olabilir (kullanıcı belleği
    // kopyası ya da kullanıcı programının kendisi); kernel kapalı çalışır.
    // Kesilen kodun RFLAGS'i çerçevede saklı, iretq ile geri gelir.
    cmp byte ptr [rip + LARP_SMAP], 0
    je .Lno_smap
    clac
.Lno_smap:
    // Kullanıcı modundan geldiysek GS tabanını kernel'inkiyle değiştir.
    test qword ptr [rsp + 24], 3
    jz .Lentry_from_kernel
    swapgs
.Lentry_from_kernel:
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    mov rdi, rsp
    cld
    call trap_dispatch
isr_return:
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    test qword ptr [rsp + 24], 3
    jz .Lexit_to_kernel
    swapgs
.Lexit_to_kernel:
    add rsp, 16
    iretq
"#
);

unsafe extern "C" {
    static isr_stub_table: [u64; 256];
    /// Bir `TrapFrame`'i geri yükleyip `iretq` yapan kod (yeni görevler buradan başlar).
    pub fn isr_return();
}

/// Kesme anında kaydedilen işlemci durumu.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    // CPU'nun ittiği kısım
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl TrapFrame {
    pub fn from_user(&self) -> bool {
        self.cs & 3 == 3
    }
}

impl fmt::Display for TrapFrame {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        writeln!(
            f,
            "RIP {:016x}  CS {:04x}  RFLAGS {:016x}",
            self.rip, self.cs, self.rflags
        )?;
        writeln!(
            f,
            "RSP {:016x}  SS {:04x}  HATA KODU {:#x}",
            self.rsp, self.ss, self.error_code
        )?;
        writeln!(
            f,
            "RAX {:016x}  RBX {:016x}  RCX {:016x}",
            self.rax, self.rbx, self.rcx
        )?;
        writeln!(
            f,
            "RDX {:016x}  RSI {:016x}  RDI {:016x}",
            self.rdx, self.rsi, self.rdi
        )?;
        writeln!(
            f,
            "RBP {:016x}  R8  {:016x}  R9  {:016x}",
            self.rbp, self.r8, self.r9
        )?;
        writeln!(
            f,
            "R10 {:016x}  R11 {:016x}  R12 {:016x}",
            self.r10, self.r11, self.r12
        )?;
        writeln!(
            f,
            "R13 {:016x}  R14 {:016x}  R15 {:016x}",
            self.r13, self.r14, self.r15
        )?;
        write!(
            f,
            "CR0 {:016x}  CR2 {:016x}  CR3 {:016x}  CR4 {:016x}",
            cpu::read_cr0(),
            cpu::read_cr2(),
            cpu::read_cr3(),
            cpu::read_cr4()
        )
    }
}

// ───────────────────────────── IDT ─────────────────────────────

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    flags: u8,
    offset_mid: u16,
    offset_high: u32,
    reserved: u32,
}

impl IdtEntry {
    const EMPTY: Self = Self {
        offset_low: 0,
        selector: 0,
        ist: 0,
        flags: 0,
        offset_mid: 0,
        offset_high: 0,
        reserved: 0,
    };

    fn new(handler: u64, ist: u8, dpl: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector: KERNEL_CS,
            ist,
            // P=1, DPL, tür=0xE (64-bit interrupt gate: kesmeleri kapatır)
            flags: 0x80 | (dpl << 5) | 0x0E,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            reserved: 0,
        }
    }
}

#[repr(C, packed)]
struct IdtPointer {
    limit: u16,
    base: u64,
}

static mut IDT: [IdtEntry; 256] = [IdtEntry::EMPTY; 256];

pub mod vector {
    pub const DIVIDE_ERROR: u8 = 0;
    pub const DEBUG: u8 = 1;
    pub const NMI: u8 = 2;
    pub const BREAKPOINT: u8 = 3;
    pub const DOUBLE_FAULT: u8 = 8;
    pub const GENERAL_PROTECTION: u8 = 13;
    pub const PAGE_FAULT: u8 = 14;
    pub const MACHINE_CHECK: u8 = 18;

    /// Donanım kesmeleri (IRQ) için ilk vektör.
    pub const IRQ_BASE: u8 = 32;
    pub const TIMER: u8 = 0x30;
    /// Diğer CPU'lara gönderilen kesmeler.
    pub const IPI_RESCHEDULE: u8 = 0xF0;
    pub const IPI_HALT: u8 = 0xF1;
    pub const IPI_TLB_FLUSH: u8 = 0xF2;
    pub const SPURIOUS: u8 = 0xFF;
}

/// IDT'yi doldurur (bir kez, BSP üzerinde).
pub fn init_idt() {
    let idt = unsafe { &mut *(&raw mut IDT) };
    for (v, entry) in idt.iter_mut().enumerate() {
        let handler = unsafe { isr_stub_table[v] };
        let ist = match v as u8 {
            vector::DOUBLE_FAULT => gdt::IST_DOUBLE_FAULT,
            vector::NMI => gdt::IST_NMI,
            vector::MACHINE_CHECK => gdt::IST_MACHINE_CHECK,
            _ => 0,
        };
        // int3 kullanıcı modundan da çağrılabilsin.
        let dpl = if v as u8 == vector::BREAKPOINT { 3 } else { 0 };
        *entry = IdtEntry::new(handler, ist, dpl);
    }
}

/// IDT'yi bu CPU'ya yükler.
pub fn load_idt() {
    let ptr = IdtPointer {
        limit: (core::mem::size_of::<[IdtEntry; 256]>() - 1) as u16,
        base: (&raw const IDT) as u64,
    };
    unsafe { asm!("lidt [{}]", in(reg) &ptr, options(readonly, nostack, preserves_flags)) };
}

// ───────────────────────── İşleyici kaydı ─────────────────────────

pub type Handler = fn(&mut TrapFrame);

/// Vektör başına işleyici (fonksiyon işaretçisi, 0 = yok). Kilitsiz okunur.
static HANDLERS: [AtomicUsize; 256] = [const { AtomicUsize::new(0) }; 256];

/// Kesme sonrası çağrılan kancalar (EOI ve zamanlayıcı).
static EOI_HOOK: AtomicUsize = AtomicUsize::new(0);
static RETURN_HOOK: AtomicUsize = AtomicUsize::new(0);
static USER_FAULT_HOOK: AtomicUsize = AtomicUsize::new(0);
static PAGE_FAULT_HOOK: AtomicUsize = AtomicUsize::new(0);

pub fn register_handler(vector: u8, handler: Handler) {
    HANDLERS[vector as usize].store(handler as usize, Ordering::Release);
}

/// Aygıt kesmeleri (MSI) için boş bir vektör ayırır ve işleyiciyi bağlar.
pub fn alloc_vector(handler: Handler) -> Option<u8> {
    static NEXT: AtomicUsize = AtomicUsize::new(0x50);
    loop {
        let v = NEXT.fetch_add(1, Ordering::Relaxed);
        if v >= vector::IPI_RESCHEDULE as usize {
            return None;
        }
        if HANDLERS[v]
            .compare_exchange(0, handler as usize, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            return Some(v as u8);
        }
    }
}

#[allow(dead_code)]
pub fn unregister_handler(vector: u8) {
    HANDLERS[vector as usize].store(0, Ordering::Release);
}

/// Donanım kesmesi bittiğinde çağrılacak "end of interrupt" fonksiyonu.
pub fn set_eoi_hook(f: fn()) {
    EOI_HOOK.store(f as usize, Ordering::Release);
}

/// Her kesmeden dönmeden önce çağrılır (ör. zamanlayıcının görev değiştirmesi).
pub fn set_return_hook(f: fn(&mut TrapFrame)) {
    RETURN_HOOK.store(f as usize, Ordering::Release);
}

/// Kullanıcı modunda oluşan istisnaları işler (ör. süreci sonlandırır).
pub fn set_user_fault_hook(f: fn(&mut TrapFrame, &'static str)) {
    USER_FAULT_HOOK.store(f as usize, Ordering::Release);
}

/// Sayfa hatalarını çözmeye çalışır (ör. talep üzerine sayfalama). `true` = çözüldü.
pub fn set_page_fault_hook(f: fn(&mut TrapFrame, u64) -> bool) {
    PAGE_FAULT_HOOK.store(f as usize, Ordering::Release);
}

#[unsafe(no_mangle)]
extern "C" fn trap_dispatch(frame: &mut TrapFrame) {
    let v = frame.vector as u8;
    if v < 32 {
        handle_exception(frame);
    } else {
        // Kesmenin geliş anı rastgele üretecin kaynaklarından biridir.
        crate::rng::on_interrupt(v, frame.rip);
        let h = HANDLERS[v as usize].load(Ordering::Acquire);
        if h != 0 {
            let handler: Handler = unsafe { core::mem::transmute(h) };
            handler(frame);
        } else if v != vector::SPURIOUS {
            log::warn!("İşleyicisi olmayan kesme: vektör {v:#x}");
        }
        if v != vector::SPURIOUS {
            let eoi = EOI_HOOK.load(Ordering::Acquire);
            if eoi != 0 {
                let eoi: fn() = unsafe { core::mem::transmute(eoi) };
                eoi();
            }
        }
    }
    let ret = RETURN_HOOK.load(Ordering::Acquire);
    if ret != 0 {
        let ret: fn(&mut TrapFrame) = unsafe { core::mem::transmute(ret) };
        ret(frame);
    }
}

// ───────────────────────────── İstisnalar ─────────────────────────────

pub fn exception_name(v: u8) -> &'static str {
    match v {
        0 => "Sıfıra bölme (#DE)",
        1 => "Hata ayıklama (#DB)",
        2 => "Maskelenemeyen kesme (NMI)",
        3 => "Kesme noktası (#BP)",
        4 => "Taşma (#OF)",
        5 => "Sınır aşımı (#BR)",
        6 => "Geçersiz komut (#UD)",
        7 => "Aygıt yok (#NM)",
        8 => "Çift hata (#DF)",
        10 => "Geçersiz TSS (#TS)",
        11 => "Segment yok (#NP)",
        12 => "Yığın segment hatası (#SS)",
        13 => "Genel koruma hatası (#GP)",
        14 => "Sayfa hatası (#PF)",
        16 => "x87 kayan nokta hatası (#MF)",
        17 => "Hizalama denetimi (#AC)",
        18 => "Makine denetimi (#MC)",
        19 => "SIMD kayan nokta hatası (#XM)",
        20 => "Sanallaştırma hatası (#VE)",
        21 => "Kontrol koruma hatası (#CP)",
        28 => "Hypervisor enjeksiyonu (#HV)",
        29 => "VMM iletişim hatası (#VC)",
        30 => "Güvenlik hatası (#SX)",
        _ => "Ayrılmış istisna",
    }
}

/// Sayfa hatası kodunu okunabilir biçimde yazar.
pub struct PageFaultCode(pub u64);

impl fmt::Display for PageFaultCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let e = self.0;
        write!(
            f,
            "{}",
            if e & 1 != 0 {
                "koruma ihlali"
            } else {
                "sayfa yok"
            }
        )?;
        write!(f, ", {}", if e & 2 != 0 { "yazma" } else { "okuma" })?;
        if e & 16 != 0 {
            write!(f, " (komut getirme)")?;
        }
        write!(
            f,
            ", {}",
            if e & 4 != 0 {
                "kullanıcı modu"
            } else {
                "kernel modu"
            }
        )?;
        if e & 8 != 0 {
            write!(f, ", ayrılmış bit")?;
        }
        if e & 32 != 0 {
            write!(f, ", koruma anahtarı")?;
        }
        Ok(())
    }
}

fn handle_exception(frame: &mut TrapFrame) {
    let v = frame.vector as u8;

    if v == vector::BREAKPOINT {
        log::info!("Kesme noktası: RIP={:#x}", frame.rip);
        return;
    }

    if v == vector::PAGE_FAULT {
        let addr = cpu::read_cr2();
        let hook = PAGE_FAULT_HOOK.load(Ordering::Acquire);
        if hook != 0 {
            let hook: fn(&mut TrapFrame, u64) -> bool = unsafe { core::mem::transmute(hook) };
            if hook(frame, addr) {
                return;
            }
        }
        // Kullanıcı belleği kopyasında çözülemeyen hata: çağıran EFAULT alır.
        if !frame.from_user() && super::uaccess::fixup(&mut frame.rip) {
            return;
        }
    }

    if frame.from_user() {
        let hook = USER_FAULT_HOOK.load(Ordering::Acquire);
        if hook != 0 {
            let hook: fn(&mut TrapFrame, &'static str) = unsafe { core::mem::transmute(hook) };
            hook(frame, exception_name(v));
            return;
        }
    }

    let frame_copy = *frame;
    crate::panic::crash(exception_name(v), |w| {
        if v == vector::PAGE_FAULT {
            let _ = writeln!(w, "Adres : {:#018x}", cpu::read_cr2());
            let _ = writeln!(w, "Neden : {}", PageFaultCode(frame_copy.error_code));
        }
        if v == vector::GENERAL_PROTECTION && frame_copy.error_code != 0 {
            let _ = writeln!(w, "Seçici: {:#x}", frame_copy.error_code);
        }
        let _ = write!(w, "Konum : ");
        let _ = crate::debug::symbols::write_symbol(w, frame_copy.rip);
        let _ = writeln!(w, "\n");
        let _ = writeln!(w, "{frame_copy}\n");
        let _ = crate::debug::backtrace::write_from(w, frame_copy.rbp);
    });
}

#[inline]
pub fn enable() {
    unsafe { asm!("sti", options(nomem, nostack)) };
}

#[inline]
pub fn disable() {
    unsafe { asm!("cli", options(nomem, nostack)) };
}

#[inline]
pub fn are_enabled() -> bool {
    cpu::read_rflags() & (1 << 9) != 0
}
