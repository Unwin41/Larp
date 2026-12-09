//! PS/2 fare sürücüsü (IntelliMouse tekerleği desteğiyle).

use spin::Mutex;

use super::input::{self, MouseEvent};
use super::ps2;
use crate::arch::{apic, interrupts};

pub const VECTOR: u8 = interrupts::vector::IRQ_BASE + 12;

struct State {
    packet: [u8; 4],
    index: usize,
    packet_size: usize,
}

static STATE: Mutex<State> = Mutex::new(State {
    packet: [0; 4],
    index: 0,
    packet_size: 3,
});

pub fn handle_byte(b: u8) {
    let mut st = STATE.lock();
    // İlk baytın bit 3'ü her zaman 1'dir; senkron kaybolduysa yeniden hizala.
    if st.index == 0 && b & 0x08 == 0 {
        return;
    }
    let i = st.index;
    st.packet[i] = b;
    st.index += 1;
    if st.index < st.packet_size {
        return;
    }
    st.index = 0;
    let p = st.packet;
    let size = st.packet_size;
    drop(st);

    if p[0] & 0xC0 != 0 {
        return; // taşma
    }
    let mut dx = p[1] as i32;
    let mut dy = p[2] as i32;
    if p[0] & 0x10 != 0 {
        dx -= 256;
    }
    if p[0] & 0x20 != 0 {
        dy -= 256;
    }
    let wheel = if size == 4 {
        (p[3] as i8 as i32).clamp(-8, 7)
    } else {
        0
    };
    input::push_mouse(MouseEvent {
        dx,
        dy: -dy,
        wheel,
        buttons: p[0] & 0x07,
    });
}

fn irq_handler(_frame: &mut interrupts::TrapFrame) {
    while let Some((byte, aux)) = ps2::read_pending() {
        if aux {
            handle_byte(byte);
        } else {
            super::keyboard::handle_scancode(byte);
        }
    }
}

pub fn init() {
    ps2::send_mouse(0xF6); // varsayılanlar
    // IntelliMouse sihirli dizisi: örnekleme hızı 200, 100, 80 → kimlik 3 = tekerlekli.
    for rate in [200u8, 100, 80] {
        ps2::send_mouse(0xF3);
        ps2::send_mouse(rate);
    }
    ps2::send_mouse(0xF2);
    let id = ps2::read_data().unwrap_or(0);
    if id == 3 || id == 4 {
        STATE.lock().packet_size = 4;
    }
    ps2::send_mouse(0xF3);
    ps2::send_mouse(100);
    ps2::send_mouse(0xF4); // veri akışını aç
    interrupts::register_handler(VECTOR, irq_handler);
    apic::route_isa_irq(12, VECTOR);
    log::debug!(
        "PS/2 fare: kimlik {id}, paket {} bayt",
        STATE.lock().packet_size
    );
}
