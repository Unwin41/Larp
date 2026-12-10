//! Limine önyükleme protokolü istekleri.
//!
//! Bootloader, kernel imajındaki `.limine_requests` bölümünü tarar ve bu
//! statik yapıların `response` alanlarını doldurur. Yanıtlar, kernel
//! kendi sayfa tablolarına geçene kadar (bootloader-reclaimable bellekte) geçerlidir.

use limine::request::{
    BootloaderInfoRequest, ExecutableAddressRequest, ExecutableFileRequest, FirmwareTypeRequest,
    FramebufferRequest, HhdmRequest, MemmapRequest, ModulesRequest, MpRequest, RsdpRequest,
    StackSizeRequest,
};
use limine::{BaseRevision, RequestsEndMarker, RequestsStartMarker};

/// Kernel'in istediği yığın (stack) boyutu: 256 KiB.
pub const KERNEL_STACK_SIZE: u64 = 256 * 1024;

#[used]
#[unsafe(link_section = ".limine_requests_start")]
static REQUESTS_START: RequestsStartMarker = RequestsStartMarker::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static BASE_REVISION: BaseRevision = BaseRevision::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static BOOTLOADER_INFO: BootloaderInfoRequest = BootloaderInfoRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static FIRMWARE_TYPE: FirmwareTypeRequest = FirmwareTypeRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static STACK_SIZE: StackSizeRequest = StackSizeRequest::new(KERNEL_STACK_SIZE);

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static FRAMEBUFFER: FramebufferRequest = FramebufferRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static MEMMAP: MemmapRequest = MemmapRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static HHDM: HhdmRequest = HhdmRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static EXECUTABLE_ADDRESS: ExecutableAddressRequest = ExecutableAddressRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static EXECUTABLE_FILE: ExecutableFileRequest = ExecutableFileRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static MP: MpRequest = MpRequest::new(0);

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static RSDP: RsdpRequest = RsdpRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static MODULES: ModulesRequest = ModulesRequest::new();

#[used]
#[unsafe(link_section = ".limine_requests_end")]
static REQUESTS_END: RequestsEndMarker = RequestsEndMarker::new();

/// Firmware türünün okunabilir adı.
pub fn firmware_name() -> &'static str {
    use limine::firmware::*;
    match FIRMWARE_TYPE.response().map(|r| r.firmware_type) {
        Some(FIRMWARE_TYPE_X86BIOS) => "BIOS",
        Some(FIRMWARE_TYPE_EFI32) => "UEFI (32-bit)",
        Some(FIRMWARE_TYPE_EFI64) => "UEFI (64-bit)",
        Some(FIRMWARE_TYPE_SBI) => "SBI",
        Some(_) => "bilinmiyor",
        None => "yanıt yok",
    }
}

/// Bellek haritası giriş türünün okunabilir adı.
pub fn memmap_type_name(kind: u64) -> &'static str {
    use limine::memmap::*;
    match kind {
        MEMMAP_USABLE => "kullanılabilir",
        MEMMAP_RESERVED => "ayrılmış",
        MEMMAP_ACPI_RECLAIMABLE => "ACPI (geri alınabilir)",
        MEMMAP_ACPI_NVS => "ACPI NVS",
        MEMMAP_BAD_MEMORY => "bozuk bellek",
        MEMMAP_BOOTLOADER_RECLAIMABLE => "bootloader (geri alınabilir)",
        MEMMAP_EXECUTABLE_AND_MODULES => "kernel ve modüller",
        MEMMAP_FRAMEBUFFER => "framebuffer",
        _ => "diğer",
    }
}

static KERNEL_FILE: spin::Once<&'static [u8]> = spin::Once::new();
static CMDLINE: spin::Once<([u8; 1024], usize)> = spin::Once::new();

/// Yanıt yapıları önyükleyici belleğindedir ve sonradan geri kazanılır:
/// gereken bilgiler erkenden (yığın ayırmadan) saklanır.
pub fn save_boot_info() {
    if let Some(r) = EXECUTABLE_FILE.response() {
        let f = r.executable_file();
        // Dosyanın kendisi EXECUTABLE_AND_MODULES belleğinde: hiç geri alınmaz.
        let data: &'static [u8] = f.data();
        KERNEL_FILE.call_once(|| data);
        let c = f.cmdline().as_bytes();
        let mut buf = [0u8; 1024];
        // UTF-8 sınırında kes.
        let mut n = c.len().min(buf.len());
        while n > 0 && n < c.len() && (c[n] & 0xC0) == 0x80 {
            n -= 1;
        }
        buf[..n].copy_from_slice(&c[..n]);
        CMDLINE.call_once(|| (buf, n));
    }
}

/// Önyükleyicinin yüklediği çekirdek dosyası (kurulum aracı diske kopyalar).
pub fn kernel_file() -> &'static [u8] {
    KERNEL_FILE.get().copied().unwrap_or(&[])
}

/// Çekirdek komut satırı (limine.conf `cmdline:`).
pub fn cmdline() -> &'static str {
    CMDLINE.get().map(|(b, n)| core::str::from_utf8(&b[..*n]).unwrap_or("")).unwrap_or("")
}
