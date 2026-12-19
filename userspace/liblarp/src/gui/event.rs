//! Giriş olayları: klavye tuşları ve fare (pencere istemci alanına göre).

/// Tuş kodları (PS/2 set 1; E0 önekliler `0x100 |`).
pub mod key {
    pub const ESC: u16 = 0x01;
    pub const BACKSPACE: u16 = 0x0E;
    pub const TAB: u16 = 0x0F;
    pub const ENTER: u16 = 0x1C;
    pub const SPACE: u16 = 0x39;
    pub const KP_ENTER: u16 = 0x11C;
    pub const F4: u16 = 0x3E;
    pub const T: u16 = 0x14;
    /// Harf tuşları (konum kodları; Q düzeninde aynı yerde)
    pub const A: u16 = 0x1E;
    pub const C: u16 = 0x2E;
    pub const F: u16 = 0x21;
    pub const N: u16 = 0x31;
    pub const O: u16 = 0x18;
    pub const S: u16 = 0x1F;
    pub const V: u16 = 0x2F;
    pub const X: u16 = 0x2D;
    pub const Y: u16 = 0x15;
    pub const Z: u16 = 0x2C;
    pub const HOME: u16 = 0x147;
    pub const UP: u16 = 0x148;
    pub const PAGE_UP: u16 = 0x149;
    pub const LEFT: u16 = 0x14B;
    pub const RIGHT: u16 = 0x14D;
    pub const END: u16 = 0x14F;
    pub const DOWN: u16 = 0x150;
    pub const PAGE_DOWN: u16 = 0x151;
    pub const INSERT: u16 = 0x152;
    pub const DELETE: u16 = 0x153;
    pub const LSUPER: u16 = 0x15B;
    pub const RSUPER: u16 = 0x15C;
    pub const PRINT_SCREEN: u16 = 0x137;
}

#[derive(Clone, Copy, Debug)]
pub struct KeyEv {
    pub code: u16,
    pub ch: Option<char>,
    pub mods: u8,
    pub pressed: bool,
}

impl KeyEv {
    pub fn ctrl(&self) -> bool {
        self.mods & crate::fb::input_mods::CTRL != 0
    }
    pub fn alt(&self) -> bool {
        self.mods & crate::fb::input_mods::ALT != 0
    }
    pub fn shift(&self) -> bool {
        self.mods & crate::fb::input_mods::SHIFT != 0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseKind {
    Down,
    Up,
    Move,
    Wheel(i32),
}

#[derive(Clone, Copy, Debug)]
pub struct MouseEv {
    /// İstemci alanına göre konum
    pub x: i32,
    pub y: i32,
    pub kind: MouseKind,
    /// Basılan/bırakılan düğme (1 sol, 2 sağ, 4 orta)
    pub button: u8,
    /// Çift tıklama mı
    pub double: bool,
}
