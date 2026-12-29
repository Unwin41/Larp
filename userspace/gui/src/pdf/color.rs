//! Renk uzayları. Hepsi sRGB'ye çevrilir; ICC profilleri bileşen sayısına
//! karşılık gelen aygıt uzayı sayılır.

use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;

use super::filter;
use super::func::Func;
use super::object::{Dict, File, Obj};

pub enum Space {
    Gray,
    Rgb,
    Cmyk,
    CalRgb {
        gamma: [f32; 3],
        m: [f32; 9],
        white: [f32; 3],
    },
    Lab {
        white: [f32; 3],
        range: [f32; 4],
    },
    Indexed {
        base: Rc<Space>,
        top: usize,
        table: Vec<u8>,
    },
    /// Separation ve DeviceN
    Tint {
        n: usize,
        base: Rc<Space>,
        f: Func,
        none: bool,
    },
    /// Desen; renksiz desenin rengi için alt uzay
    Pattern(Option<Rc<Space>>),
}

pub fn pack(r: f32, g: f32, b: f32) -> u32 {
    let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    0xff00_0000 | c(r) << 16 | c(g) << 8 | c(b)
}

/// Baskı mürekkeplerinin (SWOP) 16 tam karışımının ekrandaki renkleri; ara
/// değerler bunların arasından bulunur. Sıra: C, M, Y, K bitleri.
const INKS: [[u8; 3]; 16] = [
    [255, 255, 255],
    [35, 31, 32],
    [255, 242, 0],
    [28, 26, 0],
    [236, 0, 140],
    [36, 0, 0],
    [237, 28, 36],
    [34, 0, 0],
    [0, 173, 239],
    [0, 15, 36],
    [0, 166, 81],
    [0, 19, 0],
    [46, 49, 146],
    [0, 0, 2],
    [54, 54, 57],
    [0, 0, 0],
];

pub fn cmyk(c: f32, m: f32, y: f32, k: f32) -> [f32; 3] {
    let v = [c, m, y, k].map(|v| v.clamp(0.0, 1.0));
    let mut out = [0f32; 3];
    for (i, ink) in INKS.iter().enumerate() {
        let w: f32 = (0..4).map(|j| if i >> (3 - j) & 1 == 1 { v[j] } else { 1.0 - v[j] }).product();
        if w > 0.0 {
            for (o, x) in out.iter_mut().zip(ink) {
                *o += w * *x as f32 / 255.0;
            }
        }
    }
    out
}

fn gamma(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * libm::powf(v, 1.0 / 2.4) - 0.055 }
}

/// XYZ (D65'e göre ölçeklenmiş) → sRGB
fn from_xyz(x: f32, y: f32, z: f32) -> [f32; 3] {
    [gamma(3.240_6 * x - 1.537_2 * y - 0.498_6 * z), gamma(-0.968_9 * x + 1.875_8 * y + 0.041_5 * z), gamma(0.055_7 * x - 0.204 * y + 1.057 * z)]
}

const D65: [f32; 3] = [0.9505, 1.0, 1.089];

impl Space {
    /// `res`: kaynak sözlüğündeki `ColorSpace`
    pub fn new(f: &File, o: &Obj, res: Option<&Dict>) -> Option<Rc<Space>> {
        Space::build(f, o, res, 0)
    }

    fn build(f: &File, o: &Obj, res: Option<&Dict>, depth: u32) -> Option<Rc<Space>> {
        if depth > 8 {
            return None;
        }
        let o = f.get(o);
        if let Some(n) = o.name() {
            return Some(Rc::new(match n {
                "DeviceGray" | "G" | "CalGray" => Space::Gray,
                "DeviceRGB" | "RGB" | "CalRGB" => Space::Rgb,
                "DeviceCMYK" | "CMYK" => Space::Cmyk,
                "Pattern" => Space::Pattern(None),
                n => {
                    let v = f.of(res?, n);
                    // Kendini gösteren ad
                    return if v.is_null() || v.is_name(n) { None } else { Space::build(f, &v, res, depth + 1) };
                }
            }));
        }
        let a = o.arr();
        let at = |i: usize| a.get(i).map(|v| f.get(v)).unwrap_or_default();
        let three = |d: &Dict, k: &str, v: [f32; 3]| <[f32; 3]>::try_from(f.nums(d.get(k))).unwrap_or(v);
        let first = at(0);
        Some(Rc::new(match first.name()? {
            "CalGray" => Space::Gray,
            "CalRGB" => {
                let p = at(1);
                let d = p.dict()?;
                let m = <[f32; 9]>::try_from(f.nums(d.get("Matrix"))).unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
                Space::CalRgb { gamma: three(d, "Gamma", [1.0; 3]), m, white: three(d, "WhitePoint", D65) }
            }
            "Lab" => {
                let p = at(1);
                let d = p.dict()?;
                let range = <[f32; 4]>::try_from(f.nums(d.get("Range"))).unwrap_or([-100.0, 100.0, -100.0, 100.0]);
                Space::Lab { white: three(d, "WhitePoint", D65), range }
            }
            "ICCBased" => {
                let p = at(1);
                let d = p.dict()?;
                let n = f.of(d, "N").int();
                let alt = f.of(d, "Alternate");
                if matches!(alt.arr().first(), Some(x) if f.get(x).is_name("Lab")) {
                    return Space::build(f, &alt, res, depth + 1);
                }
                match n {
                    Some(1) => Space::Gray,
                    Some(3) => Space::Rgb,
                    Some(4) => Space::Cmyk,
                    _ => return Space::build(f, &alt, res, depth + 1),
                }
            }
            "Indexed" | "I" => {
                let base = Space::build(f, &at(1), res, depth + 1)?;
                if matches!(*base, Space::Indexed { .. } | Space::Pattern(_)) {
                    return None;
                }
                let table = match at(3) {
                    Obj::Str(s) => s.to_vec(),
                    Obj::Stream(s) => filter::data(f, &s, false),
                    _ => return None,
                };
                Space::Indexed { base, top: at(2).int()?.clamp(0, 255) as usize, table }
            }
            k @ ("Separation" | "DeviceN") => {
                let names = at(1);
                let n = if k == "DeviceN" { names.arr().len() } else { 1 };
                let none = if k == "DeviceN" { !names.arr().is_empty() && names.arr().iter().all(|v| f.get(v).is_name("None")) } else { names.is_name("None") };
                Space::Tint { n, base: Space::build(f, &at(2), res, depth + 1)?, f: Func::new(f, &at(3))?, none }
            }
            "Pattern" => Space::Pattern(if a.len() > 1 { Space::build(f, &at(1), res, depth + 1) } else { None }),
            _ => return if a.len() == 1 || first.name()?.starts_with("Device") { Space::build(f, &first, res, depth + 1) } else { None },
        }))
    }

    pub fn n(&self) -> usize {
        match self {
            Space::Gray | Space::Indexed { .. } => 1,
            Space::Rgb | Space::CalRgb { .. } | Space::Lab { .. } => 3,
            Space::Cmyk => 4,
            Space::Tint { n, .. } => *n,
            Space::Pattern(b) => b.as_ref().map_or(0, |b| b.n()),
        }
    }

    /// Başlangıç rengi
    pub fn first(&self) -> Vec<f32> {
        match self {
            Space::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            Space::Tint { n, .. } => vec![1.0; *n],
            s => vec![0.0; s.n()],
        }
    }

    /// Resim örneklerinin varsayılan aralığı
    pub fn decode(&self, bits: usize) -> Vec<f32> {
        match self {
            Space::Indexed { .. } => vec![0.0, ((1u32 << bits) - 1) as f32],
            Space::Lab { range, .. } => vec![0.0, 100.0, range[0], range[1], range[2], range[3]],
            s => [0.0, 1.0].repeat(s.n()),
        }
    }

    /// "None" mürekkebi iz bırakmaz
    pub fn silent(&self) -> bool {
        matches!(self, Space::Tint { none: true, .. })
    }

    pub fn rgb(&self, c: &[f32]) -> [f32; 3] {
        let at = |i: usize| c.get(i).copied().unwrap_or(0.0);
        match self {
            Space::Gray => [at(0); 3],
            Space::Rgb => [at(0), at(1), at(2)],
            Space::Cmyk => cmyk(at(0), at(1), at(2), at(3)),
            Space::CalRgb { gamma: g, m, white } => {
                let v: [f32; 3] = core::array::from_fn(|i| libm::powf(at(i).clamp(0.0, 1.0), g[i]));
                let xyz: [f32; 3] = core::array::from_fn(|i| (v[0] * m[i] + v[1] * m[i + 3] + v[2] * m[i + 6]) * D65[i] / white[i].max(1e-3));
                from_xyz(xyz[0], xyz[1], xyz[2])
            }
            Space::Lab { white, range } => {
                let l = (at(0).clamp(0.0, 100.0) + 16.0) / 116.0;
                let (a, b) = (at(1).max(range[0]).min(range[1]), at(2).max(range[2]).min(range[3]));
                let g = |x: f32| if x >= 6.0 / 29.0 { x * x * x } else { 108.0 / 841.0 * (x - 4.0 / 29.0) };
                let _ = white;
                from_xyz(g(l + a / 500.0) * D65[0], g(l) * D65[1], g(l - b / 200.0) * D65[2])
            }
            Space::Indexed { base, top, table } => {
                let (i, n) = ((at(0).max(0.0) as usize).min(*top), base.n());
                let d = base.decode(8);
                let v: Vec<f32> = (0..n).map(|k| d[k * 2] + table.get(i * n + k).copied().unwrap_or(0) as f32 / 255.0 * (d[k * 2 + 1] - d[k * 2])).collect();
                base.rgb(&v)
            }
            Space::Tint { base, f, .. } => base.rgb(&f.call(c)),
            Space::Pattern(b) => b.as_ref().map_or([0.0; 3], |b| b.rgb(c)),
        }
    }

    pub fn color(&self, c: &[f32]) -> u32 {
        let [r, g, b] = self.rgb(c);
        pack(r, g, b)
    }
}
