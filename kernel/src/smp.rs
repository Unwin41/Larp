//! Çok işlemcili sistem desteği.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::arch::apic;

static BSP_APIC_ID: AtomicU32 = AtomicU32::new(u32::MAX);

pub fn set_bsp() {
    BSP_APIC_ID.store(apic::id(), Ordering::Relaxed);
}

pub fn is_bsp() -> bool {
    apic::id() == BSP_APIC_ID.load(Ordering::Relaxed)
}
