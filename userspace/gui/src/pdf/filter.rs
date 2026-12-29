//! Akış süzgeçleri: Flate, LZW, ASCII85, ASCIIHex, RunLength ve kestirimciler.
//! Resim süzgeçleri (JPEG, faks, JBIG2, JPEG 2000) zincirin sonunda kalır ve
//! [`Pic`] olarak bildirilir.

use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;

use super::object::{Dict, File, Obj, Stream, is_space};

/// Açılmış bir akışın en büyük boyu
const MAX: usize = 256 << 20;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pic {
    Jpeg,
    Fax,
    Jbig2,
    Jpeg2000,
}

/// Akışın içeriği. Resim süzgeci varsa açılmamış veri ve parametreleri döner.
pub fn open(f: &File, s: &Stream) -> (Vec<u8>, Option<(Pic, Rc<Dict>)>) {
    run(f, s, false)
}

/// Yalnızca veri; `plain`: nesneler daha okunamaz (çapraz başvuru akışı)
pub fn data(f: &File, s: &Stream, _plain: bool) -> Vec<u8> {
    run(f, s, true).0
}

fn run(f: &File, s: &Stream, drop_pic: bool) -> (Vec<u8>, Option<(Pic, Rc<Dict>)>) {
    let d = &s.dict;
    let either = |a: &str, b: &str| if d.has(a) { f.of(d, a) } else { f.of(d, b) };
    let list = |o: Obj| -> Vec<Obj> {
        match &o {
            Obj::Null => Vec::new(),
            Obj::Arr(a) => a.iter().map(|x| f.get(x)).collect(),
            _ => vec![o],
        }
    };
    let names = list(either("Filter", "F"));
    let parms = list(either("DecodeParms", "DP"));
    let mut v = f.raw(s);
    for (i, n) in names.iter().enumerate() {
        let p = parms.get(i).and_then(|p| p.dict()).cloned().unwrap_or_default();
        let pic = match n.name().unwrap_or("") {
            "FlateDecode" | "Fl" => {
                v = predict(f, &p, inflate(&v));
                None
            }
            "LZWDecode" | "LZW" => {
                v = predict(f, &p, lzw(&v, f.of(&p, "EarlyChange").int().unwrap_or(1) != 0));
                None
            }
            "BrotliDecode" => {
                v = predict(f, &p, larp::brotli::decompress_limit(&v, MAX).unwrap_or_default());
                None
            }
            "ASCII85Decode" | "A85" => {
                v = ascii85(&v);
                None
            }
            "ASCIIHexDecode" | "AHx" => {
                v = ascii_hex(&v);
                None
            }
            "RunLengthDecode" | "RL" => {
                v = run_length(&v);
                None
            }
            "DCTDecode" | "DCT" => Some(Pic::Jpeg),
            "CCITTFaxDecode" | "CCF" => Some(Pic::Fax),
            "JBIG2Decode" => Some(Pic::Jbig2),
            "JPXDecode" => Some(Pic::Jpeg2000),
            _ => None,
        };
        if let Some(k) = pic {
            return (if drop_pic { Vec::new() } else { v }, Some((k, p)));
        }
    }
    (v, None)
}

/// Bozuk ya da kesik akışta açılabilen bölüm döner.
fn inflate(d: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    // Başındaki boşluklar bazı üreticilerin hatasıdır
    let skip = d.iter().take_while(|c| matches!(c, b'\r' | b'\n')).count();
    let d = &d[skip..];
    if d.len() < 2 {
        return out;
    }
    let zlib = d[0] & 15 == 8 && (d[0] as u32 * 256 + d[1] as u32) % 31 == 0;
    let _ = larp::deflate::inflate_into(&d[if zlib || d[0] & 15 == 8 { 2 } else { 0 }..], MAX, &mut out);
    if out.is_empty() && !zlib {
        let _ = larp::deflate::inflate_into(d, MAX, &mut out);
    }
    out
}

fn lzw(d: &[u8], early: bool) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    // Kodun açılımı: çıktıdaki yeri ve boyu
    let mut table: Vec<(usize, usize)> = Vec::new();
    let (mut acc, mut n, mut width) = (0u32, 0u32, 9u32);
    let mut prev: Option<(usize, usize)> = None;
    for &b in d {
        acc = acc << 8 | b as u32;
        n += 8;
        if n < width {
            continue;
        }
        n -= width;
        let code = (acc >> n) as usize & ((1 << width) - 1);
        match code {
            256 => {
                table.clear();
                width = 9;
                prev = None;
                continue;
            }
            257 => break,
            _ => {}
        }
        let at = out.len();
        if code < 256 {
            out.push(code as u8);
        } else if let Some(&(s, l)) = table.get(code - 258) {
            out.extend_from_within(s..s + l);
        } else if let Some((s, l)) = prev
            && code - 258 == table.len()
        {
            out.extend_from_within(s..s + l);
            out.push(out[at]);
        } else {
            break;
        }
        if let Some((s, l)) = prev
            && table.len() < 4096 - 258
        {
            // Önceki açılım ve bunun ilk baytı çıktıda yan yanadır
            table.push((s, l + 1));
        }
        prev = Some((at, out.len() - at));
        let next = table.len() + 258 + early as usize;
        width = if next >= 2048 {
            12
        } else if next >= 1024 {
            11
        } else if next >= 512 {
            10
        } else {
            9
        };
        if out.len() > MAX {
            break;
        }
    }
    out
}

fn ascii85(d: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len() * 4 / 5);
    let (mut acc, mut n) = (0u32, 0);
    let start = if d.starts_with(b"<~") { 2 } else { 0 };
    for &c in &d[start..] {
        match c {
            b'~' => break,
            b'z' if n == 0 => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                acc = acc.wrapping_mul(85).wrapping_add((c - b'!') as u32);
                n += 1;
                if n == 5 {
                    out.extend_from_slice(&acc.to_be_bytes());
                    (acc, n) = (0, 0);
                }
            }
            _ => {}
        }
    }
    if n > 1 {
        for _ in n..5 {
            acc = acc.wrapping_mul(85).wrapping_add(84);
        }
        out.extend_from_slice(&acc.to_be_bytes()[..n - 1]);
    }
    out
}

fn ascii_hex(d: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len() / 2);
    let mut half = None;
    for &c in d {
        if c == b'>' {
            break;
        }
        if is_space(c) {
            continue;
        }
        let Some(h) = (c as char).to_digit(16) else { continue };
        match half.take() {
            Some(a) => out.push((a << 4 | h) as u8),
            None => half = Some(h),
        }
    }
    if let Some(a) = half {
        out.push((a << 4) as u8);
    }
    out
}

fn run_length(d: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut p = 0;
    while p < d.len() && d[p] != 128 {
        let n = d[p] as usize;
        p += 1;
        if n < 128 {
            let e = (p + n + 1).min(d.len());
            out.extend_from_slice(&d[p..e]);
            p = e;
        } else if p < d.len() {
            out.resize(out.len() + 257 - n, d[p]);
            p += 1;
        }
        if out.len() > MAX {
            break;
        }
    }
    out
}

fn predict(f: &File, p: &Dict, mut v: Vec<u8>) -> Vec<u8> {
    let int = |k: &str, d: i64| f.of(p, k).int().unwrap_or(d);
    let kind = int("Predictor", 1);
    if kind < 2 {
        return v;
    }
    let colors = int("Colors", 1).clamp(1, 64) as usize;
    let bits = int("BitsPerComponent", 8).clamp(1, 16) as usize;
    let cols = int("Columns", 1).clamp(1, 1 << 24) as usize;
    let step = (colors * bits).div_ceil(8);
    let row = (colors * bits * cols).div_ceil(8);
    if kind == 2 {
        for r in v.chunks_mut(row) {
            match bits {
                8 => {
                    for i in step..r.len() {
                        r[i] = r[i].wrapping_add(r[i - step]);
                    }
                }
                16 => {
                    for i in (step..r.len() & !1).step_by(2) {
                        let a = u16::from_be_bytes([r[i], r[i + 1]]).wrapping_add(u16::from_be_bytes([r[i - step], r[i - step + 1]]));
                        r[i..i + 2].copy_from_slice(&a.to_be_bytes());
                    }
                }
                1 | 2 | 4 => {
                    let mut last = vec![0u8; colors];
                    let mask = (1u8 << bits) - 1;
                    for i in 0..r.len() * 8 / bits {
                        let (b, s) = (i * bits / 8, 8 - bits - i * bits % 8);
                        let c = &mut last[i % colors];
                        *c = c.wrapping_add(r[b] >> s) & mask;
                        r[b] = r[b] & !(mask << s) | *c << s;
                    }
                }
                _ => return v,
            }
        }
        return v;
    }
    // PNG kestirimcileri: her satırın başında türü
    let mut out = Vec::with_capacity(v.len());
    let mut up = vec![0u8; row];
    for r in v.chunks(row + 1) {
        let mut cur = r[1..].to_vec();
        cur.resize(row, 0);
        for i in 0..row {
            let a = if i >= step { cur[i - step] as i32 } else { 0 };
            let b = up[i] as i32;
            let c = if i >= step { up[i - step] as i32 } else { 0 };
            let add = match r[0] {
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => 0,
            };
            cur[i] = cur[i].wrapping_add(add as u8);
        }
        out.extend_from_slice(&cur[..if r.len() == row + 1 { row } else { r.len() - 1 }]);
        up = cur;
    }
    out
}
