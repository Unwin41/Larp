//! USB HID sınıfı: önyükleme (boot) protokolündeki klavye ve fareler.
//!
//! Klavye raporları PS/2 set-1 tarama kodlarına çevrilip PS/2 klavyesiyle aynı
//! yoldan işlenir; böylece düzen (Türkçe Q vb.) ve kısayollar ortak kalır.
//! USB klavyeler tuş tekrarı üretmediğinden tekrar yazılımla yapılır.

use alloc::sync::Arc;

use log::{debug, info};

use super::{EndpointInfo, InterfaceInfo, SetupPacket, UsbDevice};
use crate::drivers::input::{self, MouseEvent};
use crate::drivers::keyboard;
use crate::mm::{self, frame};

const REQ_SET_IDLE: u8 = 0x0A;
const REQ_SET_PROTOCOL: u8 = 0x0B;
const REQ_SET_REPORT: u8 = 0x09;

/// Tuş tekrarı: ilk gecikme ve aralık (ms)
const REPEAT_DELAY: u64 = 500;
const REPEAT_RATE: u64 = 33;

/// HID kullanım kodu (0x00–0x65) → set-1 tarama kodu (0x100: E0 önekli).
#[rustfmt::skip]
static USAGE_TO_SET1: [u16; 0x66] = [
    0, 0, 0, 0,
    // a–z
    0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32,
    0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
    // 1–9, 0
    0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B,
    // Enter Esc Backspace Tab Space - = [ ] \ #(ISO) ; ' ` , . /
    0x1C, 0x01, 0x0E, 0x0F, 0x39, 0x0C, 0x0D, 0x1A, 0x1B, 0x2B, 0x2B, 0x27, 0x28, 0x29, 0x33, 0x34, 0x35,
    // CapsLock F1–F12
    0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40, 0x41, 0x42, 0x43, 0x44, 0x57, 0x58,
    // PrintScreen ScrollLock Pause Insert Home PgUp Delete End PgDn Right Left Down Up
    0x137, 0x46, 0, 0x152, 0x147, 0x149, 0x153, 0x14F, 0x151, 0x14D, 0x14B, 0x150, 0x148,
    // NumLock KP/ KP* KP- KP+ KPEnter KP1–KP9 KP0 KP.
    0x45, 0x135, 0x37, 0x4A, 0x4E, 0x11C, 0x4F, 0x50, 0x51, 0x4B, 0x4C, 0x4D, 0x47, 0x48, 0x49, 0x52, 0x53,
    // ISO \ (102. tuş, Türkçe Q'da <>), Menü
    0x56, 0x15D,
];

/// Değiştirici baytındaki bitler: LCtrl LShift LAlt LGUI RCtrl RShift RAlt RGUI
const MOD_TO_SET1: [u16; 8] = [0x1D, 0x2A, 0x38, 0x15B, 0x11D, 0x36, 0x138, 0x15C];

fn send_key(code: u16, pressed: bool) {
    crate::arch::without_interrupts(|| {
        if code & 0x100 != 0 {
            keyboard::feed(0xE0, false);
        }
        keyboard::feed((code as u8 & 0x7F) | if pressed { 0 } else { 0x80 }, false);
    });
}

fn usage_code(u: u8) -> u16 {
    USAGE_TO_SET1.get(u as usize).copied().unwrap_or(0)
}

/// Yeni rapor ile öncekini karşılaştırıp bas/bırak olayları üretir.
fn diff_reports(old: &[u8; 8], new: &[u8; 8]) {
    let changed = old[0] ^ new[0];
    for bit in 0..8 {
        if changed & (1 << bit) != 0 {
            send_key(MOD_TO_SET1[bit], new[0] & (1 << bit) != 0);
        }
    }
    // Hata durumu (ErrorRollOver: tüm alanlar 1) → raporu yok say.
    if new[2] == 1 {
        return;
    }
    for &u in &old[2..8] {
        if u > 3 && !new[2..8].contains(&u) {
            let c = usage_code(u);
            if c != 0 {
                send_key(c, false);
            }
        }
    }
    for &u in &new[2..8] {
        if u > 3 && !old[2..8].contains(&u) {
            let c = usage_code(u);
            if c != 0 {
                send_key(c, true);
            }
        }
    }
}

/// Tekrarlanmaması gereken tuşlar (kilit tuşları ve değiştiriciler zaten raporun baytı 0'da)
fn repeats(u: u8) -> bool {
    !matches!(u, 0x39 | 0x47 | 0x53 | 0x48)
}

fn interrupt_in(iface: &InterfaceInfo) -> Option<EndpointInfo> {
    iface.endpoints.iter().copied().find(|e| e.is_in() && e.kind() == 3)
}

fn class_request(dev: &UsbDevice, iface: &InterfaceInfo, request: u8, value: u16, data: &[u8]) {
    let setup = SetupPacket {
        request_type: 0x21,
        request,
        value,
        index: iface.number as u16,
        length: data.len() as u16,
    };
    if let Err(e) = dev.control_out(setup, data) {
        debug!("USB HID: istek {request:#x} başarısız ({})", larp_abi::errno::describe(e));
    }
}

pub fn attach(dev: Arc<UsbDevice>, iface: &InterfaceInfo) {
    // Yalnızca önyükleme alt sınıfı (1): 1 = klavye, 2 = fare
    if iface.subclass != 1 || !(1..=2).contains(&iface.protocol) {
        debug!("USB HID: önyükleme protokolü olmayan arayüz atlandı");
        return;
    }
    let Some(ep) = interrupt_in(iface) else {
        return;
    };
    class_request(&dev, iface, REQ_SET_PROTOCOL, 0, &[]);
    class_request(&dev, iface, REQ_SET_IDLE, 0, &[]);
    let dci = match dev.configure_endpoint(&ep) {
        Ok(d) => d,
        Err(e) => {
            debug!("USB HID: uç nokta yapılandırılamadı ({})", larp_abi::errno::describe(e));
            return;
        }
    };
    let iface = iface.clone();
    if iface.protocol == 1 {
        info!("USB klavye   : port {} hazır", dev.port);
        crate::task::spawn("usb-klavye", move || keyboard_task(dev, iface, dci, ep));
    } else {
        info!("USB fare     : port {} hazır", dev.port);
        crate::task::spawn("usb-fare", move || mouse_task(dev, dci, ep));
    }
}

fn keyboard_task(dev: Arc<UsbDevice>, iface: InterfaceInfo, dci: u8, ep: EndpointInfo) {
    let Some(buf) = frame::alloc_zeroed() else { return };
    let len = (ep.max_packet as usize).clamp(8, 64);
    let mut prev = [0u8; 8];
    let mut pending: Option<u64> = None;
    // Tekrarlanan tuş: (kullanım kodu, sonraki tekrar zamanı)
    let mut repeat: Option<(u8, u64)> = None;
    let mut leds = keyboard::leds();
    let mut errors = 0;
    loop {
        let trb = match pending {
            Some(t) => t,
            None => match dev.ctrl.queue_transfer(dev.slot, dci, buf, len, true) {
                Ok(t) => t,
                Err(_) => return,
            },
        };
        pending = Some(trb);
        let timeout = match repeat {
            Some((_, at)) => at.saturating_sub(crate::time::uptime_ms()).max(1),
            None => 0,
        };
        match dev.ctrl.wait(trb, timeout) {
            None => {
                // Zaman aşımı: tekrar zamanı geldi.
                if let Some((u, _)) = repeat {
                    send_key(usage_code(u), true);
                    repeat = Some((u, crate::time::uptime_ms() + REPEAT_RATE));
                }
                continue;
            }
            Some(c) => {
                pending = None;
                if super::xhci::Xhci::transfer_result(c, len).is_err() {
                    errors += 1;
                    if errors > 10 {
                        info!("USB klavye   : port {} yanıt vermiyor, bırakıldı", dev.port);
                        return;
                    }
                    crate::task::sleep_ms(10);
                    continue;
                }
                errors = 0;
            }
        }
        let mut report = [0u8; 8];
        unsafe { core::ptr::copy_nonoverlapping(mm::phys_to_virt(buf) as *const u8, report.as_mut_ptr(), 8) };
        diff_reports(&prev, &report);
        // En son basılan (yeni) tuş tekrarlanır; bırakılınca tekrar durur.
        let newest = report[2..8].iter().rev().copied().find(|&u| u > 3 && !prev[2..8].contains(&u));
        match newest {
            Some(u) if repeats(u) => repeat = Some((u, crate::time::uptime_ms() + REPEAT_DELAY)),
            _ => {
                if let Some((u, _)) = repeat
                    && !report[2..8].contains(&u)
                {
                    repeat = None;
                }
            }
        }
        prev = report;

        // Caps/Num Lock LED'leri (HID bitleri: 0 Num, 1 Caps, 2 Scroll)
        let now = keyboard::leds();
        if now != leds {
            leds = now;
            let hid = ((now >> 1) & 1) | ((now >> 2) & 1) << 1;
            class_request(&dev, &iface, REQ_SET_REPORT, 0x0200, &[hid]);
        }
    }
}

fn mouse_task(dev: Arc<UsbDevice>, dci: u8, ep: EndpointInfo) {
    let Some(buf) = frame::alloc_zeroed() else { return };
    let len = (ep.max_packet as usize).clamp(3, 64);
    let mut errors = 0;
    loop {
        let n = match dev.transfer(dci, buf, len, true, 0) {
            Ok(n) => n,
            Err(_) => {
                errors += 1;
                if errors > 10 {
                    info!("USB fare     : port {} yanıt vermiyor, bırakıldı", dev.port);
                    return;
                }
                crate::task::sleep_ms(10);
                continue;
            }
        };
        errors = 0;
        if n < 3 {
            continue;
        }
        let r = unsafe { core::slice::from_raw_parts(mm::phys_to_virt(buf) as *const u8, n) };
        input::push_mouse(MouseEvent {
            dx: r[1] as i8 as i32,
            dy: r[2] as i8 as i32,
            // USB'de pozitif teker "yukarı"; PS/2 ile aynı yöne çevir.
            wheel: if n >= 4 { -(r[3] as i8 as i32) } else { 0 },
            buttons: r[0] & 0x07,
        });
    }
}
