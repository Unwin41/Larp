//! Global Descriptor Table ve Task State Segment.
//!
//! Segment düzeni `syscall`/`sysret` gereksinimlerine göre seçilmiştir:
//!
//! | Seçici | Segment |
//! |---|---|
//! | 0x08 | kernel kod |
//! | 0x10 | kernel veri |
//! | 0x1B | kullanıcı veri (RPL 3) |
//! | 0x23 | kullanıcı kod (RPL 3) |
//! | 0x28 | TSS (16 bayt) |

use ::x86_64::VirtAddr;
use ::x86_64::instructions::segmentation::{CS, DS, ES, SS, Segment};
use ::x86_64::instructions::tables::load_tss;
use ::x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use ::x86_64::structures::tss::TaskStateSegment;

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const USER_DS: u16 = 0x18 | 3;
pub const USER_CS: u16 = 0x20 | 3;

/// IST indeksleri (TSS'te 1'den başlar; IDT'de bu değerler kullanılır).
pub const IST_DOUBLE_FAULT: u8 = 1;
pub const IST_NMI: u8 = 2;
pub const IST_MACHINE_CHECK: u8 = 3;

pub const IST_STACK_SIZE: usize = 16 * 1024;

/// Her CPU'nun kendi GDT'si ve TSS'i vardır (TSS'teki rsp0 CPU'ya özgüdür).
#[repr(C, align(16))]
pub struct CpuTables {
    pub gdt: GlobalDescriptorTable<8>,
    pub tss: TaskStateSegment,
    pub ist_stacks: [[u8; IST_STACK_SIZE]; 3],
}

impl CpuTables {
    pub const fn new() -> Self {
        Self {
            gdt: GlobalDescriptorTable::empty(),
            tss: TaskStateSegment::new(),
            ist_stacks: [[0; IST_STACK_SIZE]; 3],
        }
    }
}

/// Önyükleme işlemcisinin (BSP) tabloları. Diğer çekirdekler heap'ten ayırır.
static mut BSP_TABLES: CpuTables = CpuTables::new();

/// BSP için tablolar.
///
/// # Güvenlik
/// Yalnızca bir kez, BSP üzerinde çağrılmalıdır.
pub unsafe fn bsp_tables() -> &'static mut CpuTables {
    unsafe { &mut *(&raw mut BSP_TABLES) }
}

/// GDT ve TSS'i hazırlayıp bu CPU'ya yükler.
pub fn load(tables: &'static mut CpuTables) {
    for (i, stack) in tables.ist_stacks.iter().enumerate() {
        let top = stack.as_ptr() as u64 + IST_STACK_SIZE as u64;
        tables.tss.interrupt_stack_table[i] = VirtAddr::new(top & !0xF);
    }

    let tss: &'static TaskStateSegment = unsafe { &*(&raw const tables.tss) };
    let gdt = &mut tables.gdt;
    let kcode = gdt.append(Descriptor::kernel_code_segment());
    let kdata = gdt.append(Descriptor::kernel_data_segment());
    let udata = gdt.append(Descriptor::user_data_segment());
    let ucode = gdt.append(Descriptor::user_code_segment());
    let tss_sel = gdt.append(Descriptor::tss_segment(tss));
    debug_assert_eq!(kcode.0, KERNEL_CS);
    debug_assert_eq!(kdata.0, KERNEL_DS);
    debug_assert_eq!(udata.0, USER_DS);
    debug_assert_eq!(ucode.0, USER_CS);

    let gdt: &'static GlobalDescriptorTable<8> = unsafe { &*(gdt as *const _) };
    gdt.load();
    unsafe {
        CS::set_reg(kcode);
        SS::set_reg(kdata);
        DS::set_reg(SegmentSelector(0));
        ES::set_reg(SegmentSelector(0));
        load_tss(tss_sel);
    }
}

/// Ring 3 → ring 0 geçişinde kullanılacak kernel yığınını ayarlar.
pub fn set_kernel_stack(tables: &mut CpuTables, top: u64) {
    tables.tss.privilege_stack_table[0] = VirtAddr::new(top);
}
