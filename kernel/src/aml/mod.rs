//! AML yorumlayıcısı (ACPI Machine Language).
//!
//! DSDT ve SSDT tablolarındaki bayt kodunu yükler, ad alanını kurar ve
//! metotları çalıştırır. Donanım erişimi [`Handler`] üzerinden yapılır; bu
//! sayede modül çekirdekten bağımsızdır ve ana bilgisayarda test edilebilir.
//!
//! Desteklenenler: tüm veri ve ifade işlem kodları, If/Else/While, metot
//! çağrıları (yerel adlar dahil), OperationRegion (SystemMemory, SystemIO,
//! PCI_Config, EmbeddedControl, CMOS), Field/IndexField/BankField, tampon
//! alanları, paketler ve başvurular (RefOf/Index/DerefOf), Notify, Load ve
//! LoadTable. Kilitler ve olaylar tek iş parçacıklı yürütmeye göre basittir.

mod exec;
mod field;
pub mod value;

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub use value::{Value, eisa_id};
use value::{Body, Method, Slot, slot};

/// Donanım ve işletim sistemi hizmetleri
pub trait Handler {
    fn read_mem(&self, addr: u64, bits: u8) -> u64;
    fn write_mem(&self, addr: u64, bits: u8, v: u64);
    fn read_io(&self, port: u16, bits: u8) -> u32;
    fn write_io(&self, port: u16, bits: u8, v: u32);
    fn read_pci(&self, seg: u16, bus: u8, dev: u8, func: u8, off: u16, bits: u8) -> u32;
    fn write_pci(&self, seg: u16, bus: u8, dev: u8, func: u8, off: u16, bits: u8, v: u32);
    /// Gömülü denetleyici (EC) adres alanı
    fn ec_read(&self, _off: u8) -> u8 {
        0
    }
    fn ec_write(&self, _off: u8, _v: u8) {}
    fn sleep_ms(&self, ms: u64);
    fn stall_us(&self, us: u64);
    /// 100 ns birimli, monoton sayaç
    fn timer_100ns(&self) -> u64;
    /// `Notify(aygıt, değer)`
    fn notify(&self, path: &str, value: u64);
    /// `Store(x, Debug)` ve tanılama iletileri
    fn debug(&self, msg: &str);
    /// LoadTable için ek tablo arar.
    fn table(&self, _sig: &str, _oem: &str, _oem_table: &str) -> Option<&'static [u8]> {
        None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Bayt kodu bozuk ya da beklenmedik (konum)
    Parse(&'static str, usize),
    /// Bilinmeyen işlem kodu (konum)
    Opcode(u16, usize),
    NotFound(String),
    Type(&'static str),
    DivideByZero,
    Depth,
    Timeout,
    Fatal(u64),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self {
            Error::Parse(m, p) => write!(f, "ayrıştırma hatası ({m}, konum {p:#x})"),
            Error::Opcode(o, p) => write!(f, "desteklenmeyen işlem kodu {o:#x} (konum {p:#x})"),
            Error::NotFound(n) => write!(f, "ad bulunamadı: {n}"),
            Error::Type(m) => write!(f, "tür hatası: {m}"),
            Error::DivideByZero => f.write_str("sıfıra bölme"),
            Error::Depth => f.write_str("çağrı derinliği aşıldı"),
            Error::Timeout => f.write_str("zaman aşımı (sonsuz döngü?)"),
            Error::Fatal(c) => write!(f, "Fatal({c:#x})"),
        }
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// Desteklenen `_OSI` dizgeleri (Linux gibi Windows sürümlerini bildiririz;
/// ürün yazılımları özellikleri genellikle bunlara göre açar).
const OSI: &[&str] = &[
    "Windows 2000",
    "Windows 2001",
    "Windows 2001 SP1",
    "Windows 2001.1",
    "Windows 2001 SP2",
    "Windows 2001.1 SP1",
    "Windows 2006",
    "Windows 2006.1",
    "Windows 2006 SP1",
    "Windows 2006 SP2",
    "Windows 2009",
    "Windows 2012",
    "Windows 2013",
    "Windows 2015",
    "Windows 2016",
    "Windows 2017",
    "Windows 2017.2",
    "Windows 2018",
    "Windows 2018.2",
    "Windows 2019",
    "Windows 2020",
    "Windows 2021",
    "Windows 2022",
    "Module Device",
    "Processor Device",
    "3.0 Thermal Model",
    "3.0 _SCP Extensions",
    "Processor Aggregator Device",
    "Extended Address Space Descriptor",
];

pub struct Interp {
    pub(crate) ns: BTreeMap<String, Slot>,
    pub(crate) h: Box<dyn Handler>,
    /// Çalışan kodun tamsayı genişliği 32 bit mi
    pub(crate) int32: bool,
    pub(crate) depth: usize,
    /// Yükleme sırasında oluşan hata sayısı
    pub load_errors: usize,
    warned_spaces: u32,
}

/// Ad dizgesi: kökten mi, kaç düzey yukarı, bölümler
#[derive(Clone, Debug)]
pub(crate) struct NameStr {
    pub root: bool,
    pub up: usize,
    pub segs: Vec<[u8; 4]>,
}

impl core::fmt::Display for NameStr {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        if self.root {
            f.write_str("\\")?;
        }
        for _ in 0..self.up {
            f.write_str("^")?;
        }
        for (i, s) in self.segs.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            f.write_str(core::str::from_utf8(s).unwrap_or("????"))?;
        }
        Ok(())
    }
}

/// `scope` altına bir bölüm ekler.
pub fn join(scope: &str, seg: &str) -> String {
    if scope == "\\" { format!("\\{seg}") } else { format!("{scope}.{seg}") }
}

/// Üst kapsam (kökün üstü yoktur).
pub fn parent(path: &str) -> Option<&str> {
    if path == "\\" {
        return None;
    }
    match path.rfind('.') {
        Some(i) => Some(&path[..i]),
        None => Some("\\"),
    }
}

/// Bir yolun son bölümü
pub fn last_seg(path: &str) -> &str {
    path.rsplit(['.', '\\']).next().unwrap_or(path)
}

/// "\\_SB.PCI0.LPC" gibi bir yolu 4 karakterli bölümlere tamamlar.
pub fn normalize(path: &str) -> String {
    let (root, rest) = match path.strip_prefix('\\') {
        Some(r) => (true, r),
        None => (false, path),
    };
    let mut out = String::new();
    if root {
        out.push('\\');
    }
    for (i, seg) in rest.split('.').filter(|s| !s.is_empty()).enumerate() {
        if i > 0 {
            out.push('.');
        }
        out.push_str(seg);
        for _ in seg.len()..4 {
            out.push('_');
        }
    }
    if out.is_empty() { String::from("\\") } else { out }
}

impl Interp {
    pub fn new(h: Box<dyn Handler>) -> Self {
        let mut i = Interp {
            ns: BTreeMap::new(),
            h,
            int32: false,
            depth: 0,
            load_errors: 0,
            warned_spaces: 0,
        };
        i.ns.insert("\\".into(), slot(Value::Scope));
        for s in ["_GPE", "_PR_", "_SB_", "_SI_", "_TZ_"] {
            i.ns.insert(join("\\", s), slot(Value::Scope));
        }
        i.ns.insert("\\_OS_".into(), slot(Value::str("Microsoft Windows NT")));
        i.ns.insert("\\_REV".into(), slot(Value::Int(2)));
        i.ns.insert("\\_GL_".into(), slot(Value::Mutex));
        i.ns.insert("\\_OSI".into(), slot(native(1, osi)));
        i
    }

    /// Bir tabloyu (başlığıyla birlikte) yükler.
    pub fn load_table(&mut self, table: &'static [u8]) -> Result<()> {
        if table.len() < 36 {
            return Err(Error::Parse("tablo çok kısa", 0));
        }
        let len = u32::from_le_bytes([table[4], table[5], table[6], table[7]]) as usize;
        let code = &table[36..len.min(table.len())];
        let int32 = table[8] < 2;
        let save = self.int32;
        self.int32 = int32;
        let mut c = exec::Cursor { code, pos: 0, end: code.len(), int32 };
        let mut f = exec::Frame::new(String::from("\\"), false);
        let r = self.exec_top(&mut c, &mut f);
        self.int32 = save;
        r
    }

    /// Ad alanında yol var mı?
    pub fn exists(&self, path: &str) -> bool {
        self.ns.contains_key(&normalize(path))
    }

    /// Bir nesneyi değerlendirir: metotsa çağırır, değilse değerini döner.
    pub fn eval(&mut self, path: &str, args: Vec<Value>) -> Result<Value> {
        let path = normalize(path);
        let s = self.ns.get(&path).cloned().ok_or_else(|| Error::NotFound(path.clone()))?;
        let v = s.borrow().clone();
        match v {
            Value::Method(m) => self.call_method(&path, m, args),
            _ => self.read_slot(&path, &s),
        }
    }

    /// Değerlendirir ve tamsayıya çevirir.
    pub fn eval_int(&mut self, path: &str) -> Result<u64> {
        let v = self.eval(path, Vec::new())?;
        self.to_int(v)
    }

    /// Yoksa `None`, varsa değerlendirme sonucu
    pub fn try_eval(&mut self, path: &str, args: Vec<Value>) -> Option<Result<Value>> {
        if self.exists(path) { Some(self.eval(path, args)) } else { None }
    }

    /// Bir değeri tamsayıya çevirir (başvurular ve alanlar okunur).
    pub fn to_int(&mut self, v: Value) -> Result<u64> {
        let v = self.resolve(v)?;
        self.conv_int(&v)
    }

    /// Başvuruları ve alanları çözülmüş veri değeri
    pub fn resolve(&mut self, v: Value) -> Result<Value> {
        let mut v = v;
        for _ in 0..8 {
            v = match v {
                Value::Ref(r) => self.deref(&r)?,
                Value::NameRef(n) => {
                    let (p, s) = self.lookup_str(&n)?;
                    self.read_slot(&p, &s)?
                }
                Value::Field(f) => self.read_field(&f)?,
                Value::BufField(b) => self.read_buf_field(&b),
                other => return Ok(other),
            };
        }
        Err(Error::Type("başvuru zinciri çok uzun"))
    }

    /// Doğrudan alt nesnelerin yolları
    pub fn children(&self, path: &str) -> Vec<String> {
        let path = normalize(path);
        let prefix = if path == "\\" { path.clone() } else { format!("{path}.") };
        self.ns
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter(|(k, _)| *k != &path && !k[prefix.len()..].contains('.'))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Tüm aygıt yolları (Device, Processor, ThermalZone, PowerResource)
    pub fn devices(&self) -> Vec<String> {
        self.ns
            .iter()
            .filter(|(_, s)| matches!(&*s.borrow(), Value::Device | Value::Processor | Value::Thermal))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Tüm yollar (hata ayıklama ve tanılama)
    pub fn paths(&self) -> impl Iterator<Item = (&String, &Slot)> {
        self.ns.iter()
    }

    /// Bir aygıtın kimliği (_HID) metin olarak
    pub fn hid(&mut self, dev: &str) -> Option<String> {
        let v = self.try_eval(&join(dev, "_HID"), Vec::new())?.ok()?;
        id_string(self, v)
    }

    /// _HID ya da _CID'si `id` olan aygıtlar
    pub fn find_hid(&mut self, id: &str) -> Vec<String> {
        let mut out = Vec::new();
        for d in self.devices() {
            if self.hid(&d).as_deref() == Some(id) {
                out.push(d);
                continue;
            }
            if let Some(Ok(v)) = self.try_eval(&join(&d, "_CID"), Vec::new()) {
                let v = self.resolve(v).unwrap_or(Value::Uninit);
                let ids: Vec<Value> = match &v {
                    Value::Pkg(p) => p.borrow().clone(),
                    other => alloc::vec![other.clone()],
                };
                if ids.into_iter().any(|x| id_string(self, x).as_deref() == Some(id)) {
                    out.push(d);
                }
            }
        }
        out
    }

    /// Aygıt durumu (_STA; yoksa 0xF = var ve çalışıyor)
    pub fn status(&mut self, dev: &str) -> u64 {
        match self.try_eval(&join(dev, "_STA"), Vec::new()) {
            Some(Ok(v)) => self.to_int(v).unwrap_or(0),
            Some(Err(_)) => 0,
            None => 0xF,
        }
    }

    /// ACPI belirtimine göre aygıtları başlatır: önce `\_SB._INI`, sonra
    /// her aygıt için `_STA` (varsa) ve `_INI`. Var olmayan ve çalışmayan
    /// aygıtların altına inilmez. Hata sayısını döner.
    pub fn init_devices(&mut self) -> usize {
        let mut errors = 0;
        if let Some(Err(e)) = self.try_eval("\\_SB_._INI", Vec::new()) {
            self.h.debug(&format!("\\_SB._INI: {e}"));
            errors += 1;
        }
        let mut stack = alloc::vec![String::from("\\_SB_")];
        while let Some(scope) = stack.pop() {
            for child in self.children(&scope) {
                let is_dev = matches!(&*self.ns[&child].borrow(), Value::Device | Value::Processor | Value::Thermal);
                if !is_dev {
                    if matches!(&*self.ns[&child].borrow(), Value::Scope) {
                        stack.push(child);
                    }
                    continue;
                }
                let sta = self.status(&child);
                if sta & 1 != 0 {
                    if let Some(Err(e)) = self.try_eval(&join(&child, "_INI"), Vec::new()) {
                        self.h.debug(&format!("{child}._INI: {e}"));
                        errors += 1;
                    }
                }
                if sta & 0x9 != 0 {
                    stack.push(child);
                }
            }
        }
        errors
    }

    /// Bir adres alanı için `_REG(alan, 1)` metotlarını çalıştırır
    /// (bu alanda bölgesi olan her kapsam için).
    pub fn run_reg(&mut self, space: u8) {
        let mut scopes: Vec<String> = Vec::new();
        for (_, s) in self.ns.iter() {
            if let Value::Region(r) = &*s.borrow()
                && r.space == space
                && !scopes.contains(&r.scope)
            {
                scopes.push(r.scope.clone());
            }
        }
        for sc in scopes {
            let m = join(&sc, "_REG");
            if self.exists(&m)
                && let Err(e) = self.eval(&m, alloc::vec![Value::Int(space as u64), Value::Int(1)])
            {
                self.h.debug(&format!("{m}: {e}"));
            }
        }
    }

    pub fn handler(&self) -> &dyn Handler {
        &*self.h
    }

    /// Metin biçiminde ad alanı dökümü (/proc/aml)
    pub fn dump(&self) -> String {
        let mut s = String::new();
        for (k, v) in self.ns.iter() {
            let depth = k.matches('.').count() + usize::from(k != "\\");
            let kind = match &*v.borrow() {
                Value::Uninit => "?".to_string(),
                Value::Int(n) => format!("tamsayı {n:#x}"),
                Value::Str(t) => format!("dizge \"{t}\""),
                Value::Buf(b) => format!("tampon [{}]", b.borrow().len()),
                Value::Pkg(p) => format!("paket [{}]", p.borrow().len()),
                Value::NameRef(n) => format!("ad {n}"),
                Value::Ref(_) => "başvuru".into(),
                Value::Method(m) => format!("metot ({} argüman)", m.argc),
                Value::Device => "aygıt".into(),
                Value::Scope => "kapsam".into(),
                Value::Processor => "işlemci".into(),
                Value::PowerRes => "güç kaynağı".into(),
                Value::Thermal => "ısıl bölge".into(),
                Value::Mutex => "kilit".into(),
                Value::Event(_) => "olay".into(),
                Value::Region(r) => format!("bölge alan {} @ {:#x} +{:#x}", r.space, r.base, r.len),
                Value::Field(f) => format!("alan {}:{}", f.bit_off, f.bit_len),
                Value::BufField(f) => format!("tampon alanı {}:{}", f.bit_off, f.bit_len),
                Value::Debug => "Debug".into(),
            };
            let name = if k == "\\" { "\\" } else { last_seg(k) };
            for _ in 0..depth {
                s.push_str("  ");
            }
            s.push_str(name);
            s.push_str("  ");
            s.push_str(&kind);
            s.push('\n');
        }
        s
    }

    // --- Ad çözümleme ---

    pub(crate) fn create_path(&self, scope: &str, n: &NameStr) -> String {
        let mut base = if n.root { String::from("\\") } else { String::from(scope) };
        for _ in 0..n.up {
            base = String::from(parent(&base).unwrap_or("\\"));
        }
        for s in &n.segs {
            base = join(&base, core::str::from_utf8(s).unwrap_or("????"));
        }
        base
    }

    pub(crate) fn lookup(&self, scope: &str, n: &NameStr) -> Option<(String, Slot)> {
        if n.root || n.up > 0 || n.segs.len() != 1 {
            let p = self.create_path(scope, n);
            return self.ns.get(&p).map(|s| (p, s.clone()));
        }
        let seg = core::str::from_utf8(&n.segs[0]).ok()?;
        let mut s = scope;
        loop {
            let p = join(s, seg);
            if let Some(v) = self.ns.get(&p) {
                return Some((p, v.clone()));
            }
            s = parent(s)?;
        }
    }

    /// Metin biçimindeki adı çözer (paket öğeleri, DerefOf("ad")).
    pub(crate) fn lookup_str(&self, name: &str) -> Result<(String, Slot)> {
        let p = normalize(name);
        if let Some(s) = self.ns.get(&p) {
            return Ok((p, s.clone()));
        }
        if !name.starts_with('\\') && !name.contains('.') {
            let n = NameStr { root: false, up: 0, segs: alloc::vec![seg4(&p)] };
            if let Some(r) = self.lookup("\\", &n) {
                return Ok(r);
            }
        }
        Err(Error::NotFound(String::from(name)))
    }

    pub(crate) fn warn_space(&mut self, space: u8) {
        if space < 32 && self.warned_spaces & (1 << space) == 0 {
            self.warned_spaces |= 1 << space;
            self.h.debug(&format!("desteklenmeyen adres alanı {space} (okumalar 0 döner)"));
        }
    }
}

fn seg4(s: &str) -> [u8; 4] {
    let mut out = *b"____";
    for (i, b) in s.bytes().take(4).enumerate() {
        out[i] = b;
    }
    out
}

fn native(argc: u8, f: value::Native) -> Value {
    Value::Method(alloc::rc::Rc::new(Method { argc, serialized: false, body: Body::Native(f), int32: false }))
}

fn osi(i: &mut Interp, args: &[Value]) -> Result<Value> {
    let v = i.resolve(args.first().cloned().unwrap_or(Value::Uninit))?;
    let ok = match &v {
        Value::Str(s) => OSI.contains(&s.as_str()),
        _ => false,
    };
    Ok(Value::Int(if ok { u64::MAX } else { 0 }))
}

fn id_string(i: &mut Interp, v: Value) -> Option<String> {
    match i.resolve(v).ok()? {
        Value::Int(n) => Some(eisa_id(n)),
        Value::Str(s) => Some(s),
        _ => None,
    }
}
