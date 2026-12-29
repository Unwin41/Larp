//! Değerler, nesneler ve çöp toplayıcı.
//!
//! Nesneler bir havuzda numarayla durur ([`Obj`]); işaretle-süpür toplayıcı
//! yalnızca sanal makinenin yığınında yerel kod yokken çalışır (bkz.
//! `Vm::gc`), bu yüzden yerleşik işlevlerin elindeki numaralar güvendedir.

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;

use crate::compiler::Code;
use crate::regexp::Regex;
use crate::str::JsStr;
use crate::vm::{Args, Res, Vm};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Obj(pub u32);

const NONE: u32 = u32::MAX;

#[derive(Debug, Default)]
pub enum Value {
    #[default]
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(JsStr),
    Sym(u32),
    Obj(Obj),
    /// Dizideki boşluk ya da henüz ilk değerini almamış değişken
    Hole,
    /// Yakalanan değişkenin hücresi (yalnızca yerel yuvalarda)
    Cell(u32),
    /// Okuyucu/yazıcı çifti (yalnızca özellik tablolarında)
    Pair(u32, u32),
}

impl Clone for Value {
    #[inline(always)]
    fn clone(&self) -> Value {
        match self {
            Value::Str(s) => Value::Str(s.clone()),
            // SAFETY: metin dışındaki türler düz veridir (`Copy`); bit kopyası geçerlidir.
            _ => unsafe { core::ptr::read(self) },
        }
    }
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(JsStr::new(s))
    }

    pub fn is_undefined(&self) -> bool {
        matches!(self, Value::Undefined)
    }

    pub fn is_nullish(&self) -> bool {
        matches!(self, Value::Undefined | Value::Null)
    }

    pub fn obj(&self) -> Option<Obj> {
        if let Value::Obj(o) = self { Some(*o) } else { None }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::Undefined | Value::Null | Value::Hole => false,
            Value::Bool(b) => *b,
            Value::Num(x) => *x != 0.0 && !x.is_nan(),
            Value::Str(s) => !s.is_empty(),
            _ => true,
        }
    }

    pub fn strict_eq(&self, o: &Value) -> bool {
        match (self, o) {
            (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) | (Value::Hole, Value::Hole) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Num(a), Value::Num(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Sym(a), Value::Sym(b)) => a == b,
            (Value::Obj(a), Value::Obj(b)) => a == b,
            _ => false,
        }
    }

    pub fn same_value(&self, o: &Value) -> bool {
        match (self, o) {
            (Value::Num(a), Value::Num(b)) => a.is_nan() && b.is_nan() || a == b && a.is_sign_negative() == b.is_sign_negative(),
            _ => self.strict_eq(o),
        }
    }

    pub fn same_value_zero(&self, o: &Value) -> bool {
        matches!((self, o), (Value::Num(a), Value::Num(b)) if a.is_nan() && b.is_nan()) || self.strict_eq(o)
    }
}

impl From<f64> for Value {
    fn from(x: f64) -> Value {
        Value::Num(x)
    }
}
impl From<usize> for Value {
    fn from(x: usize) -> Value {
        Value::Num(x as f64)
    }
}
impl From<bool> for Value {
    fn from(x: bool) -> Value {
        Value::Bool(x)
    }
}
impl From<Obj> for Value {
    fn from(x: Obj) -> Value {
        Value::Obj(x)
    }
}
impl From<JsStr> for Value {
    fn from(x: JsStr) -> Value {
        Value::Str(x)
    }
}
impl From<&str> for Value {
    fn from(x: &str) -> Value {
        Value::str(x)
    }
}

/// Özellik anahtarı: ad (üst bit 0), simge (10) ya da küçük tamsayı (11)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key(pub u32);

const SYM: u32 = 0x8000_0000;
const INT: u32 = 0xC000_0000;
/// Silinmiş özelliğin yeri
const DEAD: Key = Key(0xBFFF_FFFF);
pub const MAX_INT_KEY: u32 = 0x3FFF_FFFF;

impl Key {
    pub const fn atom(a: u32) -> Key {
        Key(a)
    }
    pub const fn sym(s: u32) -> Key {
        Key(SYM | s)
    }
    pub const fn int(i: u32) -> Key {
        Key(INT | i)
    }
    pub fn as_int(self) -> Option<u32> {
        (self.0 >= INT).then_some(self.0 & MAX_INT_KEY)
    }
    pub fn as_sym(self) -> Option<u32> {
        (self.0 & INT == SYM).then_some(self.0 & MAX_INT_KEY)
    }
    pub fn as_atom(self) -> Option<u32> {
        (self.0 < SYM).then_some(self.0)
    }
}

pub const W: u8 = 1;
pub const EN: u8 = 2;
pub const C: u8 = 4;
/// Bütün izinler (sıradan atama)
pub const ALL: u8 = 7;
/// Yerleşik yöntemler: sayılamaz
pub const HIDDEN: u8 = W | C;

#[derive(Debug, Clone)]
pub struct Entry {
    pub key: Key,
    pub flags: u8,
    pub value: Value,
}

impl Entry {
    pub fn accessor(&self) -> Option<(Option<Obj>, Option<Obj>)> {
        let f = |x| (x != NONE).then_some(Obj(x));
        if let Value::Pair(g, s) = self.value { Some((f(g), f(s))) } else { None }
    }
}

pub fn pair(get: Option<Obj>, set: Option<Obj>) -> Value {
    Value::Pair(get.map_or(NONE, |o| o.0), set.map_or(NONE, |o| o.0))
}

/// Bundan küçük tablolarda sırayla aranır.
const SMALL: usize = 8;

/// Eklenme sırasını koruyan özellik tablosu
#[derive(Debug, Default, Clone)]
pub struct Props {
    list: Vec<Entry>,
    index: Vec<u32>,
    dead: u32,
}

impl Props {
    fn home(&self, k: Key) -> usize {
        (k.0.wrapping_mul(0x9E37_79B1) >> 7) as usize & (self.index.len() - 1)
    }

    #[inline]
    pub fn find(&self, k: Key) -> Option<usize> {
        if self.index.is_empty() {
            return self.list.iter().position(|e| e.key == k);
        }
        let mut i = self.home(k);
        loop {
            match self.index[i] {
                0 => return None,
                n if self.list[n as usize - 1].key == k => return Some(n as usize - 1),
                _ => i = (i + 1) & (self.index.len() - 1),
            }
        }
    }

    pub fn get(&self, k: Key) -> Option<&Entry> {
        self.find(k).map(|i| &self.list[i])
    }

    /// `hint` yerinde mi diye önce ona bakar.
    #[inline]
    pub fn at(&self, i: usize) -> Option<&Entry> {
        self.list.get(i)
    }

    #[inline]
    pub fn at_mut(&mut self, i: usize) -> Option<&mut Entry> {
        self.list.get_mut(i)
    }

    pub fn get_mut(&mut self, k: Key) -> Option<&mut Entry> {
        let i = self.find(k)?;
        self.list.get_mut(i)
    }

    fn rebuild(&mut self) {
        if self.dead > 0 {
            self.list.retain(|e| e.key != DEAD);
            self.dead = 0;
        }
        self.index = Vec::new();
        if self.list.len() > SMALL {
            self.index = alloc::vec![0; (self.list.len() * 4).next_power_of_two()];
            for n in 0..self.list.len() {
                self.link(n);
            }
        }
    }

    fn link(&mut self, n: usize) {
        let mut i = self.home(self.list[n].key);
        while self.index[i] != 0 {
            i = (i + 1) & (self.index.len() - 1);
        }
        self.index[i] = n as u32 + 1;
    }

    /// Yoksa ekler; varsa üzerine yazar.
    pub fn put(&mut self, k: Key, value: Value, flags: u8) {
        if let Some(e) = self.get_mut(k) {
            e.value = value;
            e.flags = flags;
            return;
        }
        self.push(k, value, flags);
    }

    /// Bulunmadığı bilinen anahtarı ekler.
    pub fn push(&mut self, k: Key, value: Value, flags: u8) {
        self.list.push(Entry { key: k, flags, value });
        if self.list.len() <= SMALL {
            return;
        }
        if self.list.len() * 2 > self.index.len() { self.rebuild() } else { self.link(self.list.len() - 1) }
    }

    pub fn remove(&mut self, k: Key) -> Option<Entry> {
        let i = self.find(k)?;
        if self.index.is_empty() {
            return Some(self.list.remove(i));
        }
        let e = core::mem::replace(&mut self.list[i], Entry { key: DEAD, flags: 0, value: Value::Undefined });
        self.dead += 1;
        if self.dead as usize * 2 > self.list.len() {
            self.rebuild();
        }
        Some(e)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.list.iter().filter(|e| e.key != DEAD)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Entry> {
        self.list.iter_mut().filter(|e| e.key != DEAD)
    }

    pub fn len(&self) -> usize {
        self.list.len() - self.dead as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

pub type NativeFn = fn(&mut Vm, &Args) -> Res<Value>;

pub struct Closure {
    pub code: Rc<Code>,
    pub up: Rc<[u32]>,
    /// Ok işlevlerinde yakalanan `this` hücrelerdedir; bu alan `super` içindir
    pub home: Option<Obj>,
    /// Sınıf kurucusunun alan başlatıcısı
    pub fields: Option<Obj>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum GenState {
    Start,
    Suspended,
    Running,
    Done,
}

/// Askıya alınmış işlev: üreteç ya da async gövde
pub struct Gen {
    pub state: GenState,
    pub frame: Option<Box<crate::vm::Frame>>,
    pub stack: Vec<Value>,
    pub kind: GenKind,
    /// Askıda ama bir sözü bekliyor (`yield` değil)
    pub awaiting: bool,
    /// Async üreteçte bekleyen istekler: (yöntem, değer, söz)
    pub queue: Vec<(u8, Value, Obj)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum GenKind {
    Sync,
    /// Sonucu verilen söze yazılan async işlev
    Async(Obj),
    AsyncGen,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PState {
    Pending,
    Fulfilled,
    Rejected,
}

pub struct Promise {
    pub state: PState,
    pub value: Value,
    pub handled: bool,
    pub reactions: Vec<Reaction>,
}

/// Sözün sonuçlanmasını bekleyen iş
#[derive(Clone)]
pub enum Reaction {
    /// `then`: (başarı, hata, türeyen söz ve çözücüleri)
    Then { ok: Value, fail: Value, cap: Option<(Value, Value)> },
    /// Askıdaki async gövde sürdürülür
    Resume(Obj),
    /// Async üretecin `return(söz)` beklemesi bitti
    GenReturn(Obj),
}

/// Map ve Set. Girdiler eklenme sırasıyla durur; her birinin artan bir
/// sıra numarası vardır, gezginler sıkıştırmadan sonra da yerini böyle bulur.
#[derive(Default)]
pub struct Table {
    pub list: Vec<(Value, Value)>,
    seq: Vec<u32>,
    next: u32,
    index: Vec<u32>,
    /// Bundan öncekiler silinmiştir
    head: usize,
    pub live: usize,
}

impl Table {
    fn hash(v: &Value) -> usize {
        let mix = |x: u64| (x.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize;
        match v {
            Value::Undefined => 1,
            Value::Null => 2,
            Value::Bool(b) => 3 + *b as usize,
            Value::Num(x) if x.is_nan() => 5,
            Value::Num(x) if *x == 0.0 => 6,
            Value::Num(x) => mix(x.to_bits() ^ x.to_bits() >> 32),
            Value::Str(s) => s.hash() as usize,
            Value::Sym(s) => mix(*s as u64 + (1 << 40)),
            Value::Obj(o) => mix(o.0 as u64 + (1 << 41)),
            _ => 0,
        }
    }

    pub fn find(&self, k: &Value) -> Option<usize> {
        if self.index.is_empty() {
            return None;
        }
        let mask = self.index.len() - 1;
        let mut i = Self::hash(k) & mask;
        loop {
            match self.index[i] {
                0 => return None,
                n if self.list[n as usize - 1].0.same_value_zero(k) => return Some(n as usize - 1),
                _ => i = (i + 1) & mask,
            }
        }
    }

    pub fn get(&self, k: &Value) -> Option<&Value> {
        self.find(k).map(|i| &self.list[i].1)
    }

    fn link(&mut self, n: usize) {
        let mask = self.index.len() - 1;
        let mut i = Self::hash(&self.list[n].0) & mask;
        while self.index[i] != 0 {
            i = (i + 1) & mask;
        }
        self.index[i] = n as u32 + 1;
    }

    fn rebuild(&mut self) {
        if self.live < self.list.len() {
            let mut keep = self.list.iter().map(|e| !matches!(e.0, Value::Hole));
            self.seq.retain(|_| keep.next().unwrap_or(false));
            self.list.retain(|e| !matches!(e.0, Value::Hole));
        }
        self.head = 0;
        self.index = alloc::vec![0; ((self.list.len() + 1) * 4).next_power_of_two().max(16)];
        for n in 0..self.list.len() {
            self.link(n);
        }
    }

    pub fn set(&mut self, k: Value, v: Value) {
        if let Some(i) = self.find(&k) {
            self.list[i].1 = v;
            return;
        }
        // Eksi sıfır artı sıfır olur
        let k = if matches!(k, Value::Num(0.0)) { Value::Num(0.0) } else { k };
        self.live += 1;
        self.list.push((k, v));
        self.seq.push(self.next);
        self.next += 1;
        if (self.list.len() + 1) * 2 > self.index.len() { self.rebuild() } else { self.link(self.list.len() - 1) }
    }

    pub fn remove(&mut self, k: &Value) -> bool {
        let Some(i) = self.find(k) else { return false };
        self.list[i] = (Value::Hole, Value::Undefined);
        self.live -= 1;
        while self.head < self.list.len() && matches!(self.list[self.head].0, Value::Hole) {
            self.head += 1;
        }
        if self.list.len() > 32 && self.live * 2 < self.list.len() {
            self.rebuild();
        }
        true
    }

    pub fn clear(&mut self) {
        self.list.clear();
        self.seq.clear();
        self.live = 0;
        self.rebuild();
    }

    /// Sıra numarası en az `from` olan ilk girdi ve ondan sonraki numara
    pub fn after(&self, from: usize) -> Option<(usize, &(Value, Value))> {
        let i = if from == 0 { 0 } else { self.seq.partition_point(|&s| (s as usize) < from) };
        let i = i.max(self.head);
        let i = i + self.list[i.min(self.list.len())..].iter().position(|e| !matches!(e.0, Value::Hole))?;
        Some((self.seq[i] as usize + 1, &self.list[i]))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Elem {
    I8,
    U8,
    U8C,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Elem {
    pub const EACH: [(Elem, &'static str); 9] = [
        (Elem::I8, "Int8Array"),
        (Elem::U8, "Uint8Array"),
        (Elem::U8C, "Uint8ClampedArray"),
        (Elem::I16, "Int16Array"),
        (Elem::U16, "Uint16Array"),
        (Elem::I32, "Int32Array"),
        (Elem::U32, "Uint32Array"),
        (Elem::F32, "Float32Array"),
        (Elem::F64, "Float64Array"),
    ];

    pub fn size(self) -> usize {
        match self {
            Elem::I8 | Elem::U8 | Elem::U8C => 1,
            Elem::I16 | Elem::U16 => 2,
            Elem::I32 | Elem::U32 | Elem::F32 => 4,
            Elem::F64 => 8,
        }
    }

    pub fn read(self, b: &[u8]) -> f64 {
        match self {
            Elem::I8 => b[0] as i8 as f64,
            Elem::U8 | Elem::U8C => b[0] as f64,
            Elem::I16 => i16::from_le_bytes([b[0], b[1]]) as f64,
            Elem::U16 => u16::from_le_bytes([b[0], b[1]]) as f64,
            Elem::I32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            Elem::U32 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            Elem::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            Elem::F64 => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        }
    }

    pub fn write(self, b: &mut [u8], x: f64) {
        let i = crate::num::to_int32(x);
        match self {
            Elem::I8 | Elem::U8 => b[0] = i as u8,
            Elem::U8C => b[0] = if x.is_nan() { 0 } else { libm::rint(x.clamp(0.0, 255.0)) as u8 },
            Elem::I16 | Elem::U16 => b[..2].copy_from_slice(&(i as u16).to_le_bytes()),
            Elem::I32 | Elem::U32 => b[..4].copy_from_slice(&i.to_le_bytes()),
            Elem::F32 => b[..4].copy_from_slice(&(x as f32).to_le_bytes()),
            Elem::F64 => b[..8].copy_from_slice(&x.to_le_bytes()),
        }
    }
}

pub struct Array {
    /// 0'dan başlayan sıradan öğeler; ötesi ve özel nitelikliler `props`tadır
    pub dense: Vec<Value>,
    pub len: u32,
    pub len_locked: bool,
    /// `dense` artık kullanılmaz
    pub slow: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum WalkKind {
    Keys,
    Values,
    Entries,
}

pub enum Kind {
    Plain,
    Array(Box<Array>),
    Function(Box<Closure>),
    Native {
        f: NativeFn,
        ctor: bool,
        data: Value,
    },
    Bound {
        target: Obj,
        this: Value,
        args: Vec<Value>,
    },
    Error,
    /// Boolean, Number, String ve Symbol sarmaları
    Wrap(Value),
    Date(f64),
    RegExp(Rc<Regex>, JsStr, JsStr),
    Map(Table),
    Set(Table),
    WeakMap(Table),
    WeakSet(Table),
    WeakRef(Option<Obj>),
    Promise(Box<Promise>),
    Gen(Box<Gen>),
    Proxy(Option<(Obj, Obj)>, /* çağrılabilir, kurucu */ bool, bool),
    Buffer(Vec<u8>),
    /// (tampon, başlangıç, uzunluk, tür)
    Typed {
        buf: Obj,
        off: usize,
        len: usize,
        elem: Elem,
    },
    View {
        buf: Obj,
        off: usize,
        len: usize,
    },
    Arguments,
    /// Dizi, dize, Map ve Set gezginleri: (kaynak, sıra, tür)
    Walker(Option<Obj>, usize, WalkKind),
    StrWalker(JsStr, usize),
    /// for-in: bekleyen adlar
    ForIn(Obj, Vec<Key>, usize),
    /// Modül adalanı: ad → hücre
    Namespace(Vec<(u32, u32)>),
    /// Ev sahibinin nesnesi (sınıf, numara). Sınıf [`EXOTIC`] ya da büyükse
    /// özellikleri `Vm::exotic` verir.
    Host(u32, u32),
}

impl Kind {
    /// `EXOTIC` ev sahibi nesnesiyse (sınıf, numara)
    pub fn exotic(&self) -> Option<(u32, u32)> {
        if let Kind::Host(c, i) = self { (*c >= EXOTIC).then_some((*c, *i)) } else { None }
    }
}

pub const EXOTIC: u32 = 1 << 16;

pub struct Object {
    pub proto: Option<Obj>,
    pub extensible: bool,
    pub props: Props,
    pub kind: Kind,
    /// `name`, `length`, `prototype` henüz tabloya yazılmadı
    pub lazy: bool,
}

#[derive(Default)]
pub struct Heap {
    list: Vec<Option<Object>>,
    free: Vec<u32>,
    marks: Vec<bool>,
    cells: Vec<Value>,
    cell_free: Vec<u32>,
    cell_marks: Vec<bool>,
    /// Son toplamadan beri ayrılan yaklaşık bayt
    pub fresh: usize,
    pub live_bytes: usize,
}

impl Heap {
    pub fn add(&mut self, o: Object) -> Obj {
        self.fresh += 128;
        match self.free.pop() {
            Some(i) => {
                self.list[i as usize] = Some(o);
                Obj(i)
            }
            None => {
                self.list.push(Some(o));
                Obj(self.list.len() as u32 - 1)
            }
        }
    }

    #[inline]
    pub fn get(&self, o: Obj) -> &Object {
        self.list[o.0 as usize].as_ref().expect("ölü nesne")
    }

    #[inline]
    pub fn get_mut(&mut self, o: Obj) -> &mut Object {
        self.list[o.0 as usize].as_mut().expect("ölü nesne")
    }

    /// Tampona bakan dizi ve görünümleri boşaltır (tampon ayrılınca).
    fn blind(&mut self, b: Obj) {
        for o in self.list.iter_mut().flatten() {
            if let Kind::Typed { buf, off, len, .. } | Kind::View { buf, off, len } = &mut o.kind
                && *buf == b
            {
                (*off, *len) = (0, 0);
            }
        }
    }

    /// Tamponun baytlarını alır; geriye boş tampon ve boş görünümler kalır.
    pub fn detach(&mut self, b: Obj) -> Vec<u8> {
        let Kind::Buffer(v) = &mut self.get_mut(b).kind else { return Vec::new() };
        let v = core::mem::take(v);
        self.blind(b);
        v
    }

    pub fn cell(&mut self, v: Value) -> u32 {
        self.fresh += 24;
        match self.cell_free.pop() {
            Some(i) => {
                self.cells[i as usize] = v;
                i
            }
            None => {
                self.cells.push(v);
                self.cells.len() as u32 - 1
            }
        }
    }

    #[inline]
    pub fn cell_get(&self, c: u32) -> &Value {
        &self.cells[c as usize]
    }

    #[inline]
    pub fn cell_set(&mut self, c: u32, v: Value) {
        self.cells[c as usize] = v;
    }

    /// Son toplamadan sağ çıktı mı (yeni nesne ayrılmadan sorulmalıdır)
    pub fn is_live(&self, o: Obj) -> bool {
        self.list.get(o.0 as usize).is_some_and(|x| x.is_some())
    }

    pub fn count(&self) -> usize {
        self.list.len() - self.free.len()
    }

    /// Kökleri `roots` bildirir; ulaşılamayanlar silinir.
    /// `more`: kökler işaretlendikten sonra, yeni bir şey işaretlemez olana dek
    /// yinelenir; yaşayanlara bakıp başka nesneleri de yaşatabilir.
    pub fn collect(&mut self, roots: impl FnOnce(&mut Marker), more: impl Fn(&mut Marker)) {
        let mut marks = core::mem::take(&mut self.marks);
        marks.clear();
        marks.resize(self.list.len(), false);
        let mut cell_marks = core::mem::take(&mut self.cell_marks);
        cell_marks.clear();
        cell_marks.resize(self.cells.len(), false);
        let mut m = Marker { heap: self, marks, cell_marks, work: Vec::new(), weak: Vec::new(), bytes: 0 };
        roots(&mut m);
        m.drain();
        // Zayıf tablolar: anahtarı yaşayan girdinin değeri de yaşar
        loop {
            let before = m.work.len();
            more(&mut m);
            for i in 0..m.weak.len() {
                if let Kind::WeakMap(t) = &m.heap.get(m.weak[i]).kind {
                    for (k, v) in &t.list {
                        if m.alive(k) {
                            push(&m.marks, &mut m.work, v);
                        }
                    }
                }
            }
            if m.work.len() == before {
                break;
            }
            m.drain();
        }
        let Marker { marks, cell_marks, weak, bytes, .. } = m;
        for w in weak {
            let o = self.list[w.0 as usize].as_mut().expect("işaretli");
            let dead = |v: &Value| matches!(v, Value::Obj(o) if !marks[o.0 as usize]);
            match &mut o.kind {
                Kind::WeakMap(t) | Kind::WeakSet(t) => {
                    let gone: Vec<Value> = t.list.iter().filter(|e| dead(&e.0)).map(|e| e.0.clone()).collect();
                    gone.iter().for_each(|k| {
                        t.remove(k);
                    });
                }
                Kind::WeakRef(r) if r.is_some_and(|o| !marks[o.0 as usize]) => *r = None,
                _ => {}
            }
        }
        for (i, m) in marks.iter().enumerate() {
            if !m && self.list[i].take().is_some() {
                self.free.push(i as u32);
            }
        }
        for (i, m) in cell_marks.iter().enumerate() {
            if !m && !matches!(self.cells[i], Value::Pair(..)) {
                // Boş hücre `Pair` ile işaretlenir
                self.cells[i] = Value::Pair(0, 0);
                self.cell_free.push(i as u32);
            }
        }
        self.marks = marks;
        self.cell_marks = cell_marks;
        self.live_bytes = bytes;
        self.fresh = 0;
    }
}

pub struct Marker<'a> {
    heap: &'a Heap,
    marks: Vec<bool>,
    cell_marks: Vec<bool>,
    work: Vec<Item>,
    weak: Vec<Obj>,
    bytes: usize,
}

#[derive(Clone, Copy)]
enum Item {
    Obj(Obj),
    Cell(u32),
}

fn push(marks: &[bool], work: &mut Vec<Item>, v: &Value) {
    match v {
        Value::Obj(o) if !marks[o.0 as usize] => work.push(Item::Obj(*o)),
        Value::Cell(c) => work.push(Item::Cell(*c)),
        Value::Pair(g, s) => {
            for x in [*g, *s] {
                if x != NONE && !marks[x as usize] {
                    work.push(Item::Obj(Obj(x)));
                }
            }
        }
        _ => {}
    }
}

impl Marker<'_> {
    pub fn value(&mut self, v: &Value) {
        if let Value::Str(s) = v {
            self.bytes += s.len();
        }
        push(&self.marks, &mut self.work, v);
    }

    pub fn obj(&mut self, o: Obj) {
        self.value(&Value::Obj(o));
    }

    pub fn opt(&mut self, o: Option<Obj>) {
        o.into_iter().for_each(|o| self.obj(o));
    }

    pub fn is_marked(&self, o: Obj) -> bool {
        self.marks[o.0 as usize]
    }

    pub fn cell(&mut self, c: u32) {
        self.work.push(Item::Cell(c));
    }

    pub fn frame(&mut self, f: &crate::vm::Frame) {
        self.obj(f.func);
        self.value(&f.this);
        self.value(&f.new_target);
        f.up.iter().for_each(|&c| self.cell(c));
        self.opt(f.home);
        self.opt(f.generator);
        f.args.iter().for_each(|v| self.value(v));
    }

    fn alive(&self, v: &Value) -> bool {
        match v {
            Value::Obj(o) => self.marks[o.0 as usize],
            Value::Hole => false,
            _ => true,
        }
    }

    fn drain(&mut self) {
        while let Some(it) = self.work.pop() {
            match it {
                Item::Cell(c) => {
                    if !core::mem::replace(&mut self.cell_marks[c as usize], true) {
                        self.bytes += 24;
                        let heap = self.heap;
                        self.value(heap.cell_get(c));
                    }
                }
                Item::Obj(o) => {
                    if !core::mem::replace(&mut self.marks[o.0 as usize], true) {
                        self.children(o);
                    }
                }
            }
        }
    }

    fn children(&mut self, id: Obj) {
        let o = self.heap.get(id);
        self.bytes += 128 + o.props.list.capacity() * 24;
        self.opt(o.proto);
        for e in o.props.iter() {
            self.value(&e.value);
        }
        match &o.kind {
            Kind::Plain | Kind::Error | Kind::Date(_) | Kind::Arguments | Kind::StrWalker(..) | Kind::Host(..) | Kind::RegExp(..) => {}
            Kind::Array(a) => {
                self.bytes += a.dense.capacity() * 16;
                a.dense.iter().for_each(|v| self.value(v));
            }
            Kind::Function(c) => {
                c.up.iter().for_each(|&c| self.cell(c));
                self.opt(c.home);
                self.opt(c.fields);
            }
            Kind::Native { data, .. } => self.value(data),
            Kind::Bound { target, this, args } => {
                self.obj(*target);
                self.value(this);
                args.iter().for_each(|v| self.value(v));
            }
            Kind::Wrap(v) => self.value(v),
            Kind::Map(t) | Kind::Set(t) => {
                self.bytes += t.list.capacity() * 48;
                for (k, v) in &t.list {
                    self.value(k);
                    self.value(v);
                }
            }
            Kind::WeakMap(_) | Kind::WeakSet(_) | Kind::WeakRef(_) => self.weak.push(id),
            Kind::Promise(p) => {
                self.value(&p.value);
                p.reactions.iter().for_each(|r| self.reaction(r));
            }
            Kind::Gen(g) => {
                g.stack.iter().for_each(|v| self.value(v));
                g.frame.iter().for_each(|f| self.frame(f));
                for (_, v, o) in &g.queue {
                    self.value(v);
                    self.obj(*o);
                }
                if let GenKind::Async(p) = g.kind {
                    self.obj(p);
                }
            }
            Kind::Proxy(p, ..) => {
                if let Some((a, b)) = p {
                    self.obj(*a);
                    self.obj(*b);
                }
            }
            Kind::Buffer(b) => self.bytes += b.len(),
            Kind::Typed { buf, .. } | Kind::View { buf, .. } => self.obj(*buf),
            Kind::Walker(o, ..) => self.opt(*o),
            Kind::ForIn(o, ..) => self.obj(*o),
            Kind::Namespace(v) => v.iter().for_each(|c| self.cell(c.1)),
        }
    }

    pub fn reaction(&mut self, r: &Reaction) {
        match r {
            Reaction::Then { ok, fail, cap } => {
                self.value(ok);
                self.value(fail);
                if let Some((a, b)) = cap {
                    self.value(a);
                    self.value(b);
                }
            }
            Reaction::Resume(o) | Reaction::GenReturn(o) => self.obj(*o),
        }
    }
}
