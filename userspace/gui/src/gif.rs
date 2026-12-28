//! GIF (87a/89a) çözücü: bütün kareler, saydamlık, kare sonrası silme
//! kuralları ve geçişli satır sırası.

use alloc::vec;
use alloc::vec::Vec;
use larp::dil;

use crate::image::{Animation, Image, Result, check_size};

fn le16(d: &[u8], o: usize) -> Option<usize> {
    Some(*d.get(o)? as usize | (*d.get(o + 1)? as usize) << 8)
}

fn cut() -> &'static str {
    dil!("GIF dosyası eksik", "GIF file truncated")
}

fn palette(d: &[u8], at: usize, flags: u8) -> Result<(Vec<u32>, usize)> {
    let n = 2usize << (flags & 7);
    let p = d.get(at..at + 3 * n).ok_or(dil!("GIF paleti eksik", "GIF palette missing"))?;
    Ok((p.as_chunks::<3>().0.iter().map(|c| 0xff00_0000 | (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect(), at + 3 * n))
}

pub fn decode(d: &[u8]) -> Result<Image> {
    let mut a = animation(d, 1)?;
    a.frames.pop().map(|f| f.0).ok_or(cut())
}

/// Tuvale yerleştirilmiş kareler (en çok `limit`). İlk kareden sonrası
/// bozuksa okunabilenler döner.
pub fn animation(d: &[u8], limit: usize) -> Result<Animation> {
    let (w, h) = (le16(d, 6).ok_or(cut())?, le16(d, 8).ok_or(cut())?);
    let flags = *d.get(10).ok_or(cut())?;
    let mut at = 13;
    let mut global = Vec::new();
    if flags & 0x80 != 0 {
        (global, at) = palette(d, at, flags)?;
    }
    let mut out = Animation::new(1);
    let mut canvas = Image::new(0, 0, 0);
    // Sıradaki karenin denetimi: saydam renk, süre, sonrasında ne yapılacağı
    let mut control = (None, 0, 0);
    while out.frames.len() < limit {
        let block = d.get(at).copied();
        let step = match block {
            Some(0x21) => extension(d, &mut at, &mut control, &mut out.loops),
            Some(0x2c) => {
                let (clear, ms, dispose) = core::mem::take(&mut control);
                let old = (dispose == 3).then(|| canvas.clone());
                frame(d, &mut at, &global, clear, (w, h), &mut canvas).map(|(x, y, fw, fh)| {
                    out.push(&canvas, ms);
                    match old {
                        Some(o) if o.w == canvas.w && o.h == canvas.h => canvas = o,
                        _ if dispose >= 2 => {
                            let w = canvas.w as usize;
                            (y..y + fh).for_each(|y| canvas.px[y * w + x..][..fw].fill(0));
                        }
                        _ => {}
                    }
                })
            }
            _ if out.frames.is_empty() => Err(if block.is_none() { cut() } else { dil!("GIF'te resim yok", "GIF contains no image") }),
            _ => break,
        };
        match step {
            Err(e) if out.frames.is_empty() => return Err(e),
            Err(_) => break,
            Ok(()) => {}
        }
    }
    Ok(out)
}

/// Uzantı bloğu: grafik denetimi ve NETSCAPE yineleme sayısı
fn extension(d: &[u8], at: &mut usize, control: &mut (Option<u8>, u32, u8), loops: &mut u32) -> Result<()> {
    let kind = d.get(*at + 1).copied();
    let body = *at + 2;
    if kind == Some(0xf9)
        && let Some(b) = d.get(body..body + 5)
    {
        *control = ((b[1] & 1 != 0).then_some(b[4]), (b[2] as u32 | (b[3] as u32) << 8) * 10, b[1] >> 2 & 7);
    }
    if kind == Some(0xff)
        && let Some(b) = d.get(body..body + 16)
        && (&b[1..12] == b"NETSCAPE2.0" || &b[1..12] == b"ANIMEXTS1.0")
        && b[13] == 1
    {
        // 0: durmadan; yoksa ilkinden sonraki yinelemeler
        let n = b[14] as u32 | (b[15] as u32) << 8;
        *loops = if n == 0 { 0 } else { n + 1 };
    }
    *at = body;
    loop {
        let n = *d.get(*at).ok_or(cut())? as usize;
        *at += n + 1;
        if n == 0 {
            return Ok(());
        }
    }
}

/// Bir kareyi tuvale çizer; yerini (x, y, en, boy) döner.
fn frame(d: &[u8], pos: &mut usize, global: &[u32], clear: Option<u8>, screen: (usize, usize), canvas: &mut Image) -> Result<(usize, usize, usize, usize)> {
    let mut at = *pos;
    let g = |i: usize| le16(d, at + i).ok_or(cut());
    let (fx, fy, mut fw, mut fh) = (g(1)?, g(3)?, g(5)?, g(7)?);
    let flags = *d.get(at + 9).ok_or(cut())?;
    at += 10;
    let own;
    let mut pal = global;
    if flags & 0x80 != 0 {
        (own, at) = palette(d, at, flags)?;
        pal = &own;
    }
    if canvas.w == 0 {
        // Mantıksal ekranı sıfır yazılmış dosyalar vardır
        let (w, h) = (screen.0.max(fx + fw), screen.1.max(fy + fh));
        check_size(w as u64, h as u64)?;
        *canvas = Image::new(w as i32, h as i32, 0);
    }
    let (w, h) = (canvas.w as usize, canvas.h as usize);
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
    *pos = at + 1;
    check_size(fw.max(1) as u64, fh.max(1) as u64)?;
    let index = lzw(&data, min, fw * fh);
    let rows: Vec<usize> = if flags & 0x40 != 0 { [(0, 8), (4, 8), (2, 4), (1, 2)].iter().flat_map(|&(a, s)| (a..fh).step_by(s)).collect() } else { (0..fh).collect() };
    for (line, y) in index.chunks(fw.max(1)).zip(rows).filter(|(_, y)| fy + y < h) {
        for (x, &i) in line.iter().enumerate().take(w.saturating_sub(fx)) {
            if Some(i) != clear {
                canvas.px[(fy + y) * w + fx + x] = pal.get(i as usize).copied().unwrap_or(0xff00_0000);
            }
        }
    }
    let (fx, fy) = (fx.min(w), fy.min(h));
    (fw, fh) = (fw.min(w - fx), fh.min(h - fy));
    Ok((fx, fy, fw, fh))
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
