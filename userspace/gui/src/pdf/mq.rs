//! MQ aritmetik kod çözücü: JBIG2 ve JPEG 2000 ortak kullanır.

/// olasılık, MPS sonrası, LPS sonrası, MPS değişir mi
const TABLE: [(u16, u8, u8, bool); 47] = [
    (0x5601, 1, 1, true),
    (0x3401, 2, 6, false),
    (0x1801, 3, 9, false),
    (0x0ac1, 4, 12, false),
    (0x0521, 5, 29, false),
    (0x0221, 38, 33, false),
    (0x5601, 7, 6, true),
    (0x5401, 8, 14, false),
    (0x4801, 9, 14, false),
    (0x3801, 10, 14, false),
    (0x3001, 11, 17, false),
    (0x2401, 12, 18, false),
    (0x1c01, 13, 20, false),
    (0x1601, 29, 21, false),
    (0x5601, 15, 14, true),
    (0x5401, 16, 14, false),
    (0x5101, 17, 15, false),
    (0x4801, 18, 16, false),
    (0x3801, 19, 17, false),
    (0x3401, 20, 18, false),
    (0x3001, 21, 19, false),
    (0x2801, 22, 19, false),
    (0x2401, 23, 20, false),
    (0x2201, 24, 21, false),
    (0x1c01, 25, 22, false),
    (0x1801, 26, 23, false),
    (0x1601, 27, 24, false),
    (0x1401, 28, 25, false),
    (0x1201, 29, 26, false),
    (0x1101, 30, 27, false),
    (0x0ac1, 31, 28, false),
    (0x09c1, 32, 29, false),
    (0x08a1, 33, 30, false),
    (0x0521, 34, 31, false),
    (0x0441, 35, 32, false),
    (0x02a1, 36, 33, false),
    (0x0221, 37, 34, false),
    (0x0141, 38, 35, false),
    (0x0111, 39, 36, false),
    (0x0085, 40, 37, false),
    (0x0049, 41, 38, false),
    (0x0025, 42, 39, false),
    (0x0015, 43, 40, false),
    (0x0009, 44, 41, false),
    (0x0005, 45, 42, false),
    (0x0001, 45, 43, false),
    (0x5601, 46, 46, false),
];

pub struct Mq<'a> {
    d: &'a [u8],
    p: usize,
    a: u32,
    c: u32,
    ct: u32,
}

impl<'a> Mq<'a> {
    pub fn new(d: &'a [u8]) -> Mq<'a> {
        let mut m = Mq { d, p: 0, a: 0x8000, c: 0, ct: 0 };
        m.c = m.at(0) << 16;
        m.fill();
        m.c <<= 7;
        m.ct -= 7;
        m
    }

    fn at(&self, i: usize) -> u32 {
        self.d.get(self.p + i).copied().unwrap_or(0xff) as u32
    }

    fn fill(&mut self) {
        if self.at(0) == 0xff {
            if self.at(1) > 0x8f {
                self.c += 0xff00;
                self.ct = 8;
            } else {
                self.p += 1;
                self.c += self.at(0) << 9;
                self.ct = 7;
            }
        } else {
            self.p += 1;
            self.c += self.at(0) << 8;
            self.ct = 8;
        }
    }

    /// Bağlam: durum << 1 | olası simge
    #[inline]
    pub fn bit(&mut self, cx: &mut u8) -> u32 {
        let (q, nm, nl, flip) = TABLE[(*cx >> 1) as usize];
        let q = q as u32;
        let mps = *cx & 1;
        self.a -= q;
        let likely;
        if self.c >> 16 < q {
            likely = self.a < q;
            self.a = q;
        } else {
            self.c -= q << 16;
            if self.a & 0x8000 != 0 {
                return mps as u32;
            }
            likely = self.a >= q;
        }
        let bit = if likely {
            *cx = nm << 1 | mps;
            mps
        } else {
            *cx = nl << 1 | (mps ^ flip as u8);
            mps ^ 1
        };
        loop {
            if self.ct == 0 {
                self.fill();
            }
            self.a <<= 1;
            self.c <<= 1;
            self.ct -= 1;
            if self.a & 0x8000 != 0 {
                break;
            }
        }
        bit as u32
    }
}
