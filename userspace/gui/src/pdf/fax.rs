//! CCITT faks çözücü (Group 3 bir ve iki boyutlu, Group 4). JBIG2'nin MMR
//! bölgeleri de bunu kullanır.

use alloc::vec;
use alloc::vec::Vec;

// Kodlar, başlarına 1 biti eklenmiş olarak durur: uzunluk da böyle bilinir.
// İlk 64 tanesi 0–63, sonrakiler 64'ün katları.
const WHITE: [u16; 104] = [
    309, 71, 23, 24, 27, 28, 30, 31, 51, 52, 39, 40, 72, 67, 116, 117, 106, 107, 167, 140, 136, 151, 131, 132, 168, 171, 147, 164, 152, 258, 259, 282, 283, 274, 275, 276, 277,
    278, 279, 296, 297, 298, 299, 300, 301, 260, 261, 266, 267, 338, 339, 340, 341, 292, 293, 344, 345, 346, 347, 330, 331, 306, 307, 308, 59, 50, 87, 183, 310, 311, 356, 357,
    360, 359, 716, 717, 722, 723, 724, 725, 726, 727, 728, 729, 730, 731, 664, 665, 666, 88, 667, 2056, 2060, 2061, 4114, 4115, 4116, 4117, 4118, 4119, 4124, 4125, 4126, 4127,
];
const BLACK: [u16; 104] = [
    1079, 10, 7, 6, 11, 19, 18, 35, 69, 68, 132, 133, 135, 260, 263, 536, 1047, 1048, 1032, 2151, 2152, 2156, 2103, 2088, 2071, 2072, 4298, 4299, 4300, 4301, 4200, 4201, 4202,
    4203, 4306, 4307, 4308, 4309, 4310, 4311, 4204, 4205, 4314, 4315, 4180, 4181, 4182, 4183, 4196, 4197, 4178, 4179, 4132, 4151, 4152, 4135, 4136, 4184, 4185, 4139, 4140, 4186,
    4198, 4199, 1039, 4296, 4297, 4187, 4147, 4148, 4149, 8300, 8301, 8266, 8267, 8268, 8269, 8306, 8307, 8308, 8309, 8310, 8311, 8274, 8275, 8276, 8277, 8282, 8283, 8292, 8293,
    2056, 2060, 2061, 4114, 4115, 4116, 4117, 4118, 4119, 4124, 4125, 4126, 4127,
];

/// 13 bitle indekslenen (koşu, uzunluk)
fn table(codes: &[u16]) -> Vec<(u16, u8)> {
    let mut t = vec![(0, 0); 1 << 13];
    for (i, c) in codes.iter().enumerate() {
        let n = 15 - c.leading_zeros();
        let run = if i < 64 { i } else { (i - 63) * 64 };
        let at = ((c & !(1 << n)) as usize) << (13 - n);
        t[at..at + (1 << (13 - n))].fill((run as u16, n as u8));
    }
    t
}

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
}

impl Bits<'_> {
    fn peek(&self, n: usize) -> u32 {
        let mut v = 0u64;
        let b = self.p / 8;
        for i in 0..5 {
            v = v << 8 | self.d.get(b + i).copied().unwrap_or(0) as u64;
        }
        (v >> (40 - self.p % 8 - n)) as u32 & ((1u32 << n) - 1)
    }
    fn done(&self) -> bool {
        self.p >= self.d.len() * 8
    }
}

#[derive(Clone)]
pub struct Options {
    /// < 0: Group 4, 0: tek boyut, > 0: karışık
    pub k: i64,
    pub columns: usize,
    /// 0: bilinmiyor
    pub rows: usize,
    pub align: bool,
    pub end_block: bool,
}

/// Satırlar (siyah = 1, baytlara dolgulu) ve tüketilen bayt sayısı
pub fn decode(d: &[u8], o: &Options) -> (Vec<u8>, usize) {
    let (white, black) = (table(&WHITE), table(&BLACK));
    let mut b = Bits { d, p: 0 };
    let w = o.columns;
    let stride = w.div_ceil(8);
    let mut out: Vec<u8> = Vec::new();
    // Renk değişim yerleri; sonda iki kez satır sonu
    let mut up: Vec<usize> = vec![w, w];
    let mut rows = 0;
    // Bir koşunun uzunluğu
    let run = |b: &mut Bits, dark: bool| -> Option<usize> {
        let mut sum = 0;
        loop {
            let (n, len) = if dark { &black } else { &white }[b.peek(13) as usize];
            if len == 0 {
                return None;
            }
            b.p += len as usize;
            sum += n as usize;
            if n < 64 {
                return Some(sum);
            }
        }
    };
    while !b.done() && (o.rows == 0 || rows < o.rows) && out.len() < 256 << 20 {
        if o.align {
            b.p = b.p.next_multiple_of(8);
        }
        // Satır sonu işareti (EOL): en az 11 sıfır ve bir
        let mut eols = 0;
        loop {
            let mut q = Bits { d, p: b.p };
            if o.k < 0 {
                if q.peek(12) != 1 {
                    break;
                }
            } else {
                let mut zeros = 0;
                while !q.done() && q.peek(1) == 0 {
                    q.p += 1;
                    zeros += 1;
                }
                if zeros < 11 || q.done() {
                    break;
                }
                q.p -= 11;
            }
            b.p = q.p + 12;
            eols += 1;
            if o.k > 0 {
                // Etiket biti bir sonraki satırın türüdür
                if b.peek(13) != 1 << 12 | 1 {
                    break;
                }
                b.p += 1;
            }
        }
        if o.end_block && (o.k < 0 && eols > 0 || eols > 1) || b.done() {
            break;
        }
        let two = if o.k > 0 {
            b.p += 1;
            b.d.get((b.p - 1) / 8).is_some_and(|v| v >> (7 - (b.p - 1) % 8) & 1 == 0)
        } else {
            o.k < 0
        };
        let mut cur: Vec<usize> = Vec::new();
        let (mut a, mut dark, mut bad) = (0usize, false, false);
        let mut first = true;
        while a < w {
            if !two {
                let Some(n) = run(&mut b, dark) else {
                    bad = true;
                    break;
                };
                a = (a + n).min(w);
                cur.push(a);
                dark = !dark;
                continue;
            }
            // b1: üst satırda a'nın sağında, karşıt renge ilk geçiş
            let mut i = up.partition_point(|x| *x < a || *x == a && !first);
            if i % 2 != dark as usize {
                i += 1;
            }
            let b1 = up.get(i).copied().unwrap_or(w);
            let b2 = up.get(i + 1).copied().unwrap_or(w);
            let c = b.peek(7);
            let (len, step) = match c {
                64..=127 => (1, Some(0i32)),
                48..=63 => (3, Some(1)),
                32..=47 => (3, Some(-1)),
                16..=31 => {
                    b.p += 3;
                    let (Some(m), Some(n)) = (run(&mut b, dark), run(&mut b, !dark)) else {
                        bad = true;
                        break;
                    };
                    let x = (a + m).min(w);
                    a = (x + n).min(w);
                    cur.push(x);
                    cur.push(a);
                    first = false;
                    continue;
                }
                8..=15 => {
                    b.p += 4;
                    a = b2;
                    first = false;
                    continue;
                }
                6 | 7 => (6, Some(2)),
                4 | 5 => (6, Some(-2)),
                3 => (7, Some(3)),
                2 => (7, Some(-3)),
                _ => (0, None),
            };
            let Some(step) = step else {
                bad = true;
                break;
            };
            b.p += len;
            a = (b1 as i64 + step as i64).clamp(a as i64, w as i64) as usize;
            cur.push(a);
            dark = !dark;
            first = false;
        }
        if bad && cur.is_empty() && (o.k < 0 || b.done()) {
            break;
        }
        let at = out.len();
        out.resize(at + stride, 0);
        for r in cur.chunks(2) {
            let (x, e) = (r[0], r.get(1).copied().unwrap_or(w));
            for i in x..e {
                out[at + i / 8] |= 0x80 >> (i % 8);
            }
        }
        rows += 1;
        if bad {
            if o.k < 0 {
                break;
            }
            // Sonraki satır sonuna atla
            while !b.done() && b.peek(12) != 1 {
                b.p += 1;
            }
        }
        cur.push(w);
        cur.push(w);
        up = cur;
    }
    // Satır sayısı dolunca sondaki işaret okunmadan kalır
    for _ in 0..2 {
        if o.k < 0 && o.end_block && b.peek(12) == 1 {
            b.p += 12;
        }
    }
    (out, b.p.div_ceil(8).min(d.len()))
}
