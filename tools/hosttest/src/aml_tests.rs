//! AML yorumlayıcısı testleri: depodaki test.aml (iasl ile derlenmiş) ve
//! QEMU q35'in gerçek DSDT'si.

use crate::aml::{Handler, Interp, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Default)]
struct Hw {
    io: RefCell<BTreeMap<u16, u8>>,
    mem: RefCell<BTreeMap<u64, u8>>,
    idx: RefCell<BTreeMap<u8, u8>>,
    ec: RefCell<Vec<u8>>,
    notes: RefCell<Vec<(String, u64)>>,
    log: RefCell<Vec<String>>,
}

struct H(Rc<Hw>);

impl Handler for H {
    fn read_mem(&self, a: u64, bits: u8) -> u64 {
        let m = self.0.mem.borrow();
        (0..bits as u64 / 8).map(|i| (*m.get(&(a + i)).unwrap_or(&0) as u64) << (8 * i)).sum()
    }
    fn write_mem(&self, a: u64, bits: u8, v: u64) {
        let mut m = self.0.mem.borrow_mut();
        for i in 0..bits as u64 / 8 {
            m.insert(a + i, (v >> (8 * i)) as u8);
        }
    }
    fn read_io(&self, p: u16, bits: u8) -> u32 {
        (0..bits as u16 / 8)
            .map(|i| {
                let port = p + i;
                let b = if port == 0x91 {
                    let ix = *self.0.io.borrow().get(&0x90).unwrap_or(&0);
                    *self.0.idx.borrow().get(&ix).unwrap_or(&0)
                } else {
                    *self.0.io.borrow().get(&port).unwrap_or(&0)
                };
                (b as u32) << (8 * i)
            })
            .sum()
    }
    fn write_io(&self, p: u16, bits: u8, v: u32) {
        for i in 0..bits as u16 / 8 {
            let port = p + i;
            let b = (v >> (8 * i)) as u8;
            if port == 0x91 {
                let ix = *self.0.io.borrow().get(&0x90).unwrap_or(&0);
                self.0.idx.borrow_mut().insert(ix, b);
            } else {
                self.0.io.borrow_mut().insert(port, b);
            }
        }
    }
    fn read_pci(&self, _s: u16, b: u8, d: u8, f: u8, off: u16, bits: u8) -> u32 {
        if (b, d, f) == (0, 0x1F, 0) && off < 4 {
            let id: u32 = 0x2918_8086;
            return ((id as u64 >> (8 * off as u32)) & ((1u64 << bits) - 1)) as u32;
        }
        0xFFFF_FFFF
    }
    fn write_pci(&self, _: u16, _: u8, _: u8, _: u8, _: u16, _: u8, _: u32) {}
    fn ec_read(&self, off: u8) -> u8 {
        self.0.ec.borrow()[off as usize]
    }
    fn ec_write(&self, off: u8, v: u8) {
        self.0.ec.borrow_mut()[off as usize] = v;
    }
    fn sleep_ms(&self, _: u64) {}
    fn stall_us(&self, _: u64) {}
    fn timer_100ns(&self) -> u64 {
        0
    }
    fn notify(&self, path: &str, v: u64) {
        self.0.notes.borrow_mut().push((path.into(), v));
    }
    fn debug(&self, m: &str) {
        self.0.log.borrow_mut().push(m.into());
    }
}

fn load(file: &str) -> (Interp, Rc<Hw>) {
    let hw = Rc::new(Hw { ec: RefCell::new(vec![0; 256]), ..Default::default() });
    let mut i = Interp::new(Box::new(H(hw.clone())));
    let path = format!("{}/data/{file}", env!("CARGO_MANIFEST_DIR"));
    let data: &'static [u8] = Box::leak(std::fs::read(path).unwrap().into_boxed_slice());
    i.load_table(data).unwrap();
    assert_eq!(i.load_errors, 0, "{:?}", hw.log.borrow());
    (i, hw)
}

fn ints(i: &mut Interp, v: Value) -> Vec<u64> {
    let Value::Pkg(p) = v else { panic!("paket değil: {v:?}") };
    let items = p.borrow().clone();
    items.into_iter().map(|x| i.to_int(x).unwrap_or(0xDEAD)).collect()
}

fn res(i: &mut Interp, n: usize) -> Vec<Value> {
    let Value::Pkg(p) = i.eval("\\RES", vec![]).unwrap() else { panic!() };
    p.borrow()[..n].to_vec()
}

fn int(v: &Value) -> u64 {
    match v {
        Value::Int(n) => *n,
        _ => panic!("tamsayı değil: {v:?}"),
    }
}

fn string(v: &Value) -> String {
    match v {
        Value::Str(s) => s.clone(),
        _ => panic!("dizge değil: {v:?}"),
    }
}

#[test]
fn sleep_states_and_pts() {
    let (mut i, _) = load("test.aml");
    let s5 = i.eval("\\_S5", vec![]).unwrap();
    assert_eq!(ints(&mut i, s5), vec![5, 5, 0, 0]);
    i.eval("\\_PTS", vec![Value::Int(5)]).unwrap();
    assert_eq!(i.eval_int("\\PTSV").unwrap(), 5);
}

#[test]
fn arithmetic() {
    let (mut i, _) = load("test.aml");
    i.eval("\\ARIT", vec![]).unwrap();
    let r: Vec<u64> = res(&mut i, 12).iter().map(int).collect();
    assert_eq!(r, vec![32, 6, 2, 6, 129, u64::MAX, 4, 8, 8, 0xF5, 0x1234, 1234]);
}

#[test]
fn loops_and_recursion() {
    let (mut i, _) = load("test.aml");
    assert_eq!(int(&i.eval("\\LOOP", vec![Value::Int(10)]).unwrap()), 25);
    assert_eq!(int(&i.eval("\\FACT", vec![Value::Int(10)]).unwrap()), 3_628_800);
}

#[test]
fn strings() {
    let (mut i, _) = load("test.aml");
    i.eval("\\STRS", vec![]).unwrap();
    let r = res(&mut i, 8);
    assert_eq!(string(&r[0]), "Larp-OS");
    assert_eq!(int(&r[1]), 7);
    assert!(string(&r[2]).ends_with("BEEF"));
    assert_eq!(string(&r[3]), "1234");
    assert_eq!(string(&r[4]), "haba");
    assert_eq!(int(&r[5]), 0x1F);
    assert_eq!(int(&r[6]), 42);
    assert_eq!(int(&r[7]), u64::MAX);
}

#[test]
fn buffers() {
    let (mut i, _) = load("test.aml");
    i.eval("\\BUFS", vec![]).unwrap();
    let r = res(&mut i, 7);
    let Value::Buf(b) = &r[0] else { panic!() };
    assert_eq!(*b.borrow(), vec![1, 0xBB, 0xAA, 4, 0, 0, 0, 0x80]);
    assert_eq!(int(&r[1]), 0x80);
    assert_eq!(int(&r[2]), 0xAA);
    assert_eq!(int(&r[3]), 8);
    assert_eq!(int(&r[4]), 9);
    assert_eq!(int(&r[5]), 0xB0);
    let Value::Buf(b) = &r[6] else { panic!() };
    assert_eq!(*b.borrow(), vec![2, 1, 0, 0, 0, 0, 0, 0]);
    // Metot içindeki adlar çıkışta silinir.
    assert!(!i.exists("\\BUFS.BUF"));
}

#[test]
fn packages_and_types() {
    let (mut i, _) = load("test.aml");
    i.eval("\\PKGS", vec![Value::Int(1)]).unwrap();
    let r: Vec<u64> = res(&mut i, 6).iter().map(int).collect();
    assert_eq!(r, vec![100, 4, 1, 4, 6, 4]);
}

#[test]
fn references() {
    let (mut i, _) = load("test.aml");
    assert_eq!(int(&i.eval("\\REFS", vec![]).unwrap()), 7);
}

#[test]
fn implicit_conversion() {
    let (mut i, _) = load("test.aml");
    assert_eq!(int(&i.eval("\\TYPE", vec![]).unwrap()), 0x12);
}

#[test]
fn fields() {
    let (mut i, hw) = load("test.aml");
    hw.mem.borrow_mut().insert(0x1010, 0x0F); // hizasız alanın komşu bitleri korunmalı
    hw.mem.borrow_mut().insert(0x1040, 0x00);
    i.eval("\\FLDS", vec![]).unwrap();
    let r: Vec<u64> = res(&mut i, 11).iter().map(int).collect();
    assert_eq!(r, vec![0x12, 0x3456, 0, 1, 0xA, 0xCAFE_BABE, 0xFF, 0x77, 0x1234, 0x99, 0x8086]);
    let io = hw.io.borrow();
    assert_eq!(io[&0x80], 0x12);
    assert_eq!((io[&0x84], io[&0x85]), (0x56, 0x34));
    assert_eq!(io[&0x88], 0xA2);
    assert_eq!(io[&0x8A], 2, "banka seçicisi");
    assert_eq!(io[&0x8C], 0x99);
    let mem = hw.mem.borrow();
    assert_eq!((mem[&0x1010], mem[&0x1011]), (0xFF, 0x0F), "Preserve");
    assert_eq!(mem[&0x1040], 0xF3, "WriteAsOnes");
    let idx = hw.idx.borrow();
    assert_eq!((idx[&0x11], idx[&0x20], idx[&0x21]), (0x77, 0x34, 0x12));
}

#[test]
fn osi_and_device_init() {
    let (mut i, _) = load("test.aml");
    assert_eq!(i.init_devices(), 0);
    assert_eq!(i.eval_int("\\OSYS").unwrap(), 0x7DF);
}

#[test]
fn laptop_devices() {
    let (mut i, hw) = load("test.aml");
    // _REG çalışmadan EC okunmaz: _PSR sabit 1 döner.
    {
        let mut ec = hw.ec.borrow_mut();
        ec[0x30] = 0b10; // AC yok, kapak açık
        ec[0x40] = 1; // boşalıyor
        ec[0x41..0x43].copy_from_slice(&3000u16.to_le_bytes());
        ec[0x43..0x45].copy_from_slice(&1500u16.to_le_bytes());
        ec[0x45..0x47].copy_from_slice(&11800u16.to_le_bytes());
        ec[0x47..0x49].copy_from_slice(&4000u16.to_le_bytes());
        ec[0x49..0x4B].copy_from_slice(&4500u16.to_le_bytes());
        ec[0x4B] = 1;
    }
    assert_eq!(i.eval_int("\\_SB.ADP1._PSR").unwrap(), 1);
    i.run_reg(3);
    assert_eq!(i.eval_int("\\_SB.PCI0.LPCB.EC0.ECOK").unwrap(), 1);
    assert_eq!(i.eval_int("\\_SB.ADP1._PSR").unwrap(), 0);
    assert_eq!(i.eval_int("\\_SB.LID0._LID").unwrap(), 1);

    assert_eq!(i.find_hid("PNP0C0A"), vec!["\\_SB_.BAT0".to_string()]);
    assert_eq!(i.find_hid("PNP0C09"), vec!["\\_SB_.PCI0.LPCB.EC0_".to_string()]);
    assert_eq!(i.find_hid("PNP0A03"), vec!["\\_SB_.PCI0".to_string()]);
    assert_eq!(i.find_hid("ACPI0003"), vec!["\\_SB_.ADP1".to_string()]);
    assert_eq!(i.status("\\_SB.BAT0"), 0x1F);

    let bst = i.eval("\\_SB.BAT0._BST", vec![]).unwrap();
    assert_eq!(ints(&mut i, bst), vec![1, 1500, 3000, 11800]);
    let bix = i.eval("\\_SB.BAT0._BIX", vec![]).unwrap();
    let Value::Pkg(p) = &bix else { panic!() };
    let p = p.borrow().clone();
    assert_eq!(i.to_int(p[2].clone()).unwrap(), 4500);
    assert_eq!(i.to_int(p[3].clone()).unwrap(), 4000);
    assert_eq!(i.to_int(p[5].clone()).unwrap(), 11100);
    assert_eq!(string(&p[16]), "LARP-PIL");

    // EC sorguları ve GPE yöntemleri Notify üretir.
    i.eval("\\_SB.PCI0.LPCB.EC0._Q20", vec![]).unwrap();
    i.eval("\\_SB.PCI0.LPCB.EC0._Q21", vec![]).unwrap();
    i.eval("\\_SB.PCI0.LPCB.EC0._Q2A", vec![]).unwrap();
    i.eval("\\_GPE._L1D", vec![]).unwrap();
    let n = hw.notes.borrow().clone();
    let want: Vec<(String, u64)> = [
        ("\\_SB_.BAT0", 0x80),
        ("\\_SB_.ADP1", 0x80),
        ("\\_SB_.BAT0", 0x80),
        ("\\_SB_.LID0", 0x80),
        ("\\_SB_.PWRB", 0x80),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), *b))
    .collect();
    assert_eq!(n, want);
    assert_eq!(i.hid("\\_SB.PWRB").as_deref(), Some("PNP0C0C"));
    let crs = i.eval("\\_SB.PCI0.LPCB.EC0._CRS", vec![]).unwrap();
    let Value::Buf(b) = crs else { panic!() };
    assert_eq!(&b.borrow()[..4], &[0x47, 1, 0x62, 0]);
}

#[test]
fn qemu_q35_dsdt() {
    let (mut i, hw) = load("qemu-q35-dsdt.aml");
    let s5 = i.eval("\\_S5", vec![]).unwrap();
    assert_eq!(ints(&mut i, s5), vec![0, 0, 0, 0]);
    i.eval("\\_PIC", vec![Value::Int(1)]).unwrap();
    let prt = i.eval("\\_SB.PCI0._PRT", vec![]).unwrap();
    let Value::Pkg(p) = prt else { panic!() };
    assert!(p.borrow().len() >= 32, "_PRT girdisi az: {}", p.borrow().len());
    let errors = i.init_devices();
    assert_eq!(errors, 0, "{:?}", hw.log.borrow());
    assert!(!i.find_hid("PNP0A08").is_empty());
    assert!(!i.devices().is_empty());
    let dump = i.dump();
    assert!(dump.contains("PCI0"));
}

#[test]
fn eisa() {
    assert_eq!(crate::aml::eisa_id(0x0A0CD041), "PNP0C0A");
    assert_eq!(crate::aml::value::eisa_id(0x030AD041), "PNP0A03");
}
