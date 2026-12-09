//! Framebuffer'ın kullanıcı alanına açılması (grafik arayüz için).

use alloc::sync::Arc;

use larp_abi::{FbInfo, errno::*};

use crate::fs::KResult;
use crate::proc::{self, Process};

/// Ekran bilgisini kullanıcı belleğine yazar.
pub fn info(ptr: u64) -> KResult<usize> {
    let info = super::console::with(|c| {
        let fb = c.framebuffer();
        FbInfo {
            width: fb.width as u32,
            height: fb.height as u32,
            pitch: fb.pitch as u32,
            bpp: (fb.format.bytes_per_pixel * 8) as u32,
            red_shift: fb.format.red.0,
            green_shift: fb.format.green.0,
            blue_shift: fb.format.blue.0,
            _pad: 0,
        }
    })
    .ok_or(ENODEV)?;
    proc::write_user(ptr, &info).map(|_| 0)
}

/// Ekran belleğini çağıran sürecin adres alanına eşler; sanal adresi döner.
pub fn map(p: &Arc<Process>) -> KResult<usize> {
    let (base, len) = super::console::with(|c| c.framebuffer().raw()).ok_or(ENODEV)?;
    let phys = crate::mm::virt_to_phys(base as u64);
    proc::map_device(p, phys, len).map(|v| v as usize)
}
