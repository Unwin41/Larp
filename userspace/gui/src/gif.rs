//! GIF (87a/89a) çözücü: ilk kare, saydamlık ve geçişli satır sırası.

use larp::dil;
use alloc::vec;
use alloc::vec::Vec;

use crate::image::{Image, Result, check_size};

fn le16(d: &[u8], o: usize) -> Option<usize> {
    Some(*d.get(o)? as usize | (*d.get(o + 1)? as usize) << 8)
}

fn palette(d: &[u8], at: usize, flags: u8) -> Result<(Vec<u32>, usize)> {
    let n = 2usize << (flags & 7);
    let p = d.get(at..at + 3 * n).ok_or(dil!("GIF paleti eksik", "GIF palette missing"))?;
    Ok((p.as_chunks::<3>().0.iter().map(|c| 0xff00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect(), at + 3 * n))
}

pub fn decode(d: &[u8]) -> Result<Image> {
    fn cut() -> &'static str {
        dil!("GIF dosyası eksik", "GIF file truncated")
    }
    let (w, h) = (le16(d, 6).ok_or(cut())?, le16(d, 8).ok_or(cut())?);
    let flags = *d.get(10).ok_or(cut())?;
    let mut at = 13;
    let mut global = Vec::new();
    if flags & 0x80 != 0 {
        (global, at) = palette(d, at, flags)?;
    }
    let mut clear = None;
    loop {
        match *d.get(at).ok_or(cut())? {
            0x21 => {
                // Grafik denetim uzantısı: saydam renk
                if d.get(at + 1) == Some(&0xf9) && d.get(at + 3).is_some_and(|f| f & 1 != 0) {
                    clear = d.get(at + 6).copied();
                }
                at += 2;
                loop {
                    let n = *d.get(at).ok_or(cut())? as usize;
                    at += n + 1;
                    if n == 0 {
                        break;
                    }
                }
            }
            0x2c => break,
            _ => return Err(dil!("GIF'te resim yok", "GIF contains no image")),
        }
    }
    let g = |i: usize| le16(d, at + i).ok_or(cut());
    let (fx, fy, fw, fh) = (g(1)?, g(3)?, g(5)?, g(7)?);
    let flags = *d.get(at + 9).ok_or(cut())?;
    at += 10;
    let mut pal = global;
    if flags & 0x80 != 0 {
        (pal, at) = palette(d, at, flags)?;
    }
    // Mantıksal ekranı sıfır yazılmış dosyalar vardır
    let (w, h) = (w.max(fx + fw), h.max(fy + fh));
    check_size(w as u64, h as u64)?;
    let min = *d.get(at).ok_or(cut())? as usize;
    at += 1;
    if !(1..=11).contains(&min) {
        return Err(dil!("GIF kod boyu geçersiz", "invalid GIF code size"));
    }
    let mut data = Vec::new();
    while let Some(&n) = d.get(at).filter(|n| **n != 0) {
        let end = (at + 1 + n as usize).min(d.len());
        data.extend_from_slice(&d[at + 1..end]);
        at = end;
    }
    let index = lzw(&data, min, fw * fh);
    let mut img = Image::new(w as i32, h as i32, 0);
    let rows: Vec<usize> = if flags & 0x40 != 0 { [(0, 8), (4, 8), (2, 4), (1, 2)].iter().flat_map(|&(a, s)| (a..fh).step_by(s)).collect() } else { (0..fh).collect() };
    for (line, y) in index.chunks(fw.max(1)).zip(rows) {
        for (x, &i) in line.iter().enumerate() {
            if Some(i) != clear {
                img.px[(fy + y) * w + fx + x] = pal.get(i as usize).copied().unwrap_or(0xff00_0000);
            }
        }
    }
    Ok(img)
}

/// Değişken uzunlukta kodlu LZW; bozuk veride okunabilen kadarı döner.
fn lzw(data: &[u8], min: usize, max: usize) -> Vec<u8> {
    let (clear, stop) = (1usize << min, (1usize << min) + 1);
    let mut out: Vec<u8> = Vec::with_capacity(max);
    // Her kod çıktıdaki bir aralıktır: (başlangıç, uzunluk)
    let mut table: Vec<(usize, usize)> = vec![(0, 0); 4096];
    let (mut next, mut bits) = (stop + 1, min + 1);
    let mut prev: Option<(usize, usize)> = None;
    let (mut acc, mut have) = (0usize, 0);
    let mut it = data.iter();
    while out.len() < max {
        while have < bits {
            let Some(&b) = it.next() else { return out };
            acc |= (b as usize) << have;
            have += 8;
        }
        let code = acc & ((1 << bits) - 1);
        acc >>= bits;
        have -= bits;
        if code == clear {
            (next, bits, prev) = (stop + 1, min + 1, None);
            continue;
        }
        if code == stop {
            break;
        }
        let at = out.len();
        if code < clear {
            out.push(code as u8);
        } else if code < next && prev.is_some() {
            let (s, n) = table[code];
            for i in s..s + n {
                out.push(out[i]);
            }
        } else if let Some((s, n)) = prev.filter(|_| code == next) {
            for i in s..s + n {
                out.push(out[i]);
            }
            out.push(out[s]);
        } else {
            break;
        }
        if let Some((s, n)) = prev
            && next < 4096
        {
            // Önceki dizi + bu dizinin ilk baytı çıktıda art arda durur
            table[next] = (s, n + 1);
            next += 1;
            if next == 1 << bits && bits < 12 {
                bits += 1;
            }
        }
        prev = Some((at, out.len() - at));
    }
    out.truncate(max);
    out
}
