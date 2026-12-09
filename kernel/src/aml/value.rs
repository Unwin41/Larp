//! AML değerleri ve ad alanı nesneleri.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

/// Ad alanındaki (veya yerel değişkendeki) bir değerin yuvası.
pub type Slot = Rc<RefCell<Value>>;

pub fn slot(v: Value) -> Slot {
    Rc::new(RefCell::new(v))
}

#[derive(Clone, Debug)]
pub enum Value {
    Uninit,
    Int(u64),
    Str(String),
    Buf(Rc<RefCell<Vec<u8>>>),
    Pkg(Rc<RefCell<Vec<Value>>>),
    /// Paket içindeki çözülmemiş ad (mutlak yol ya da göreli ad)
    NameRef(String),
    Ref(Ref),
    Method(Rc<Method>),
    Device,
    Scope,
    Processor,
    PowerRes,
    Thermal,
    Mutex,
    Event(Rc<Cell<u64>>),
    Region(Rc<Region>),
    Field(Rc<Field>),
    BufField(Rc<BufField>),
    Debug,
}

/// Başvuru (RefOf, Index, ArgX'e geçen nesne)
#[derive(Clone, Debug)]
pub enum Ref {
    /// Ad alanı düğümü ya da yerel değişken; yol yerelde boştur.
    Node(String, Slot),
    Elem(Rc<RefCell<Vec<Value>>>, usize),
    Byte(Rc<RefCell<Vec<u8>>>, usize),
}

pub type Native = fn(&mut super::Interp, &[Value]) -> super::Result<Value>;

#[derive(Debug)]
pub enum Body {
    Aml(&'static [u8]),
    Native(Native),
}

#[derive(Debug)]
pub struct Method {
    pub argc: u8,
    pub serialized: bool,
    pub body: Body,
    /// DSDT/SSDT sürümü < 2 ise tamsayılar 32 bittir
    pub int32: bool,
}

#[derive(Debug)]
pub struct Region {
    pub space: u8,
    pub base: u64,
    pub len: u64,
    /// Bölgeyi içeren kapsam (PCI yapılandırma alanında _ADR/_BBN araması için)
    pub scope: String,
    /// Çözülmüş PCI adresi (segment, veriyolu, aygıt, işlev)
    pub pci: Cell<Option<(u16, u8, u8, u8)>>,
}

#[derive(Debug, Clone)]
pub enum FieldKind {
    Region(Slot),
    Index { index: Slot, data: Slot },
    Bank { region: Slot, bank: Slot, value: u64 },
}

#[derive(Debug)]
pub struct Field {
    pub kind: FieldKind,
    pub bit_off: u64,
    pub bit_len: u64,
    /// Erişim genişliği (bayt): 1, 2, 4, 8
    pub access: u8,
    /// 0: koru, 1: birlerle yaz, 2: sıfırlarla yaz
    pub update: u8,
}

#[derive(Debug)]
pub struct BufField {
    pub buf: Rc<RefCell<Vec<u8>>>,
    pub bit_off: u64,
    pub bit_len: u64,
}

impl Value {
    pub fn buf(v: Vec<u8>) -> Value {
        Value::Buf(Rc::new(RefCell::new(v)))
    }

    pub fn pkg(v: Vec<Value>) -> Value {
        Value::Pkg(Rc::new(RefCell::new(v)))
    }

    pub fn str(s: &str) -> Value {
        Value::Str(String::from(s))
    }

    /// ObjectType kodu
    pub fn type_code(&self) -> u64 {
        match self {
            Value::Uninit => 0,
            Value::Int(_) => 1,
            Value::Str(_) => 2,
            Value::Buf(_) => 3,
            Value::Pkg(_) => 4,
            Value::Field(_) => 5,
            Value::Device => 6,
            Value::Event(_) => 7,
            Value::Method(_) => 8,
            Value::Mutex => 9,
            Value::Region(_) => 10,
            Value::PowerRes => 11,
            Value::Processor => 12,
            Value::Thermal => 13,
            Value::BufField(_) => 14,
            Value::Debug => 16,
            Value::Scope => 0,
            Value::NameRef(_) | Value::Ref(_) => 0,
        }
    }

    /// Veri değeri mi (Int/Str/Buf/Pkg)?
    pub fn is_data(&self) -> bool {
        matches!(self, Value::Int(_) | Value::Str(_) | Value::Buf(_) | Value::Pkg(_))
    }

    /// Paylaşılan tampon ve paketleri kopyalar (Store/CopyObject anlamı).
    pub fn deep_copy(&self) -> Value {
        match self {
            Value::Buf(b) => Value::buf(b.borrow().clone()),
            Value::Pkg(p) => Value::pkg(p.borrow().iter().map(|v| v.deep_copy()).collect()),
            v => v.clone(),
        }
    }
}

/// Bit dizisinden `len` biti okur (en çok 64).
pub fn get_bits(data: &[u8], off: u64, len: u64) -> u64 {
    let mut v = 0u64;
    for i in 0..len.min(64) {
        let b = off + i;
        let byte = data.get((b / 8) as usize).copied().unwrap_or(0);
        if byte >> (b % 8) & 1 != 0 {
            v |= 1 << i;
        }
    }
    v
}

/// `src` dizisinin ilk `len` bitini `dst` içine `off` konumundan yazar.
pub fn copy_bits(dst: &mut [u8], off: u64, src: &[u8], len: u64) {
    for i in 0..len {
        let s = src.get((i / 8) as usize).copied().unwrap_or(0) >> (i % 8) & 1;
        let d = off + i;
        if let Some(byte) = dst.get_mut((d / 8) as usize) {
            if s != 0 {
                *byte |= 1 << (d % 8);
            } else {
                *byte &= !(1 << (d % 8));
            }
        }
    }
}

/// `len` bitlik `src` diziden `off` konumundan başlayarak yeni dizi çıkarır.
pub fn extract_bits(src: &[u8], off: u64, len: u64) -> Vec<u8> {
    let mut out = alloc::vec![0u8; len.div_ceil(8) as usize];
    for i in 0..len {
        let b = off + i;
        if src.get((b / 8) as usize).copied().unwrap_or(0) >> (b % 8) & 1 != 0 {
            out[(i / 8) as usize] |= 1 << (i % 8);
        }
    }
    out
}

/// Sıkıştırılmış EISA kimliğini metne çevirir (0x0A0CD041 → "PNP0C0A").
pub fn eisa_id(v: u64) -> String {
    let v = (v as u32).swap_bytes();
    let mut s = String::new();
    for sh in [26, 21, 16] {
        s.push((((v >> sh) & 0x1F) as u8 + 0x40) as char);
    }
    for sh in [12, 8, 4, 0] {
        s.push(char::from_digit((v >> sh) & 0xF, 16).unwrap().to_ascii_uppercase());
    }
    s
}
