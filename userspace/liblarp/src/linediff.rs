//! Satır karşılaştırma (`diff`, `git`): Myers'ın O(ND) algoritması, doğrusal
//! bellekli "orta yılan" bölmesiyle; ardından değişen blokları okunaklı
//! yerlere kaydıran git'in girinti kuralları.
//!
//! Satırlar önceden numaralanır: eşit satırların numarası eşittir.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Bir değişiklik bloğu: a[a0..a1] yerine b[b0..b1]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub a0: usize,
    pub a1: usize,
    pub b0: usize,
    pub b1: usize,
}

/// İki tarafın satırlarını ortak numaralara çevirir.
pub fn number<K: Ord>(a: impl Iterator<Item = K>, b: impl Iterator<Item = K>) -> (Vec<u32>, Vec<u32>) {
    let mut ids: BTreeMap<K, u32> = BTreeMap::new();
    let mut id = |k| {
        let next = ids.len() as u32;
        *ids.entry(k).or_insert(next)
    };
    let x = a.map(&mut id).collect();
    (x, b.map(&mut id).collect())
}

/// Bu kadar düzenlemeden sonra en kısa yol aranmaz (çok farklı büyük dosyalar)
const MAX_COST: isize = 1500;

struct Myers<'a> {
    a: &'a [u32],
    b: &'a [u32],
    vf: Vec<isize>,
    vb: Vec<isize>,
    off: isize,
    /// Değişen satırlar
    da: Vec<bool>,
    db: Vec<bool>,
}

impl Myers<'_> {
    fn middle_snake(&mut self, a0: usize, a1: usize, b0: usize, b1: usize) -> Option<(usize, usize)> {
        let n = (a1 - a0) as isize;
        let m = (b1 - b0) as isize;
        let delta = n - m;
        let odd = delta & 1 != 0;
        let off = self.off;
        let d_max = (n + m + 1) / 2 + 1;
        self.vf[(off + 1) as usize] = 0;
        self.vb[(off + 1) as usize] = 0;
        for d in 0..d_max {
            let mut k = d;
            while k >= -d {
                let i = (off + k) as usize;
                let mut x = if k == -d || (k != d && self.vf[i - 1] < self.vf[i + 1]) { self.vf[i + 1] } else { self.vf[i - 1] + 1 };
                let mut y = x - k;
                let (x0, y0) = (x, y);
                while x < n && y < m && self.a[a0 + x as usize] == self.b[b0 + y as usize] {
                    x += 1;
                    y += 1;
                }
                self.vf[i] = x;
                if odd && (k - delta).abs() <= d - 1 && self.vf[i] + self.vb[(off - (k - delta)) as usize] >= n {
                    return Some((a0 + x0 as usize, b0 + y0 as usize));
                }
                k -= 2;
            }
            let mut k = d;
            while k >= -d {
                let i = (off + k) as usize;
                let mut x = if k == -d || (k != d && self.vb[i - 1] < self.vb[i + 1]) { self.vb[i + 1] } else { self.vb[i - 1] + 1 };
                let mut y = x - k;
                while x < n && y < m && self.a[a0 + (n - x - 1) as usize] == self.b[b0 + (m - y - 1) as usize] {
                    x += 1;
                    y += 1;
                }
                self.vb[i] = x;
                if !odd && (k - delta).abs() <= d && self.vb[i] + self.vf[(off - (k - delta)) as usize] >= n {
                    return Some((a0 + (n - x) as usize, b0 + (m - y) as usize));
                }
                k -= 2;
            }
            if d >= MAX_COST {
                // En uzağa varan yolun ucu
                let mut best = (0, 0, 0);
                for k in (-d..=d).step_by(2) {
                    let x = self.vf[(off + k) as usize].min(n);
                    let y = x - k;
                    if (0..=m).contains(&y) && x + y > best.0 {
                        best = (x + y, x, y);
                    }
                }
                return Some((a0 + best.1 as usize, b0 + best.2 as usize));
            }
        }
        None
    }

    fn conquer(&mut self, mut a0: usize, mut a1: usize, mut b0: usize, mut b1: usize) {
        while a0 < a1 && b0 < b1 && self.a[a0] == self.b[b0] {
            a0 += 1;
            b0 += 1;
        }
        while a1 > a0 && b1 > b0 && self.a[a1 - 1] == self.b[b1 - 1] {
            a1 -= 1;
            b1 -= 1;
        }
        if a0 < a1 && b0 < b1 {
            match self.middle_snake(a0, a1, b0, b1) {
                Some((x, y)) if (x, y) != (a0, b0) && (x, y) != (a1, b1) => {
                    self.conquer(a0, x, b0, y);
                    self.conquer(x, a1, y, b1);
                    return;
                }
                _ => {}
            }
        }
        self.da[a0..a1].fill(true);
        self.db[b0..b1].fill(true);
    }
}

/// Karşı tarafta hiç geçmeyen satırlar baştan elenir; kalanların yerleri
fn common(x: &[u32], other: &[u32]) -> Vec<usize> {
    let top = x.iter().chain(other).max().map_or(0, |m| *m as usize + 1);
    let mut seen = alloc::vec![false; top];
    other.iter().for_each(|&i| seen[i as usize] = true);
    (0..x.len()).filter(|&i| seen[x[i] as usize]).collect()
}

fn marks(a: &[u32], b: &[u32]) -> (Vec<bool>, Vec<bool>) {
    let (ka, kb) = (common(a, b), common(b, a));
    let pick = |v: &[u32], k: &[usize]| -> Vec<u32> { k.iter().map(|&i| v[i]).collect() };
    let (x, y) = (pick(a, &ka), pick(b, &kb));
    let size = x.len() + y.len() + 4;
    let mut m = Myers {
        a: &x,
        b: &y,
        vf: alloc::vec![0; 2 * size + 2],
        vb: alloc::vec![0; 2 * size + 2],
        off: size as isize + 1,
        da: alloc::vec![false; x.len()],
        db: alloc::vec![false; y.len()],
    };
    m.conquer(0, x.len(), 0, y.len());
    let spread = |n: usize, k: &[usize], d: &[bool]| {
        let mut out = alloc::vec![true; n];
        k.iter().zip(d).for_each(|(&i, &c)| out[i] = c);
        out
    };
    (spread(a.len(), &ka, &m.da), spread(b.len(), &kb, &m.db))
}

fn blocks(da: &[bool], db: &[bool]) -> Vec<Change> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < da.len() || j < db.len() {
        let (a0, b0) = (i, j);
        while i < da.len() && da[i] {
            i += 1;
        }
        while j < db.len() && db[j] {
            j += 1;
        }
        if (i, j) != (a0, b0) {
            out.push(Change { a0, a1: i, b0, b1: j });
        } else {
            i += 1;
            j += 1;
        }
    }
    out
}

/// En az değişiklikle a'dan b'ye
pub fn changes(a: &[u32], b: &[u32]) -> Vec<Change> {
    let (da, db) = marks(a, b);
    blocks(&da, &db)
}

/// Satırın girintisi; boş satırda None
pub type Indent<'a> = &'a dyn Fn(usize) -> Option<i32>;

/// [`changes`], blokları git gibi kaydırarak
pub fn tidy(a: &[u32], b: &[u32], ia: Indent, ib: Indent) -> Vec<Change> {
    let (mut da, mut db) = marks(a, b);
    slide(a, &mut da, &db, Some(ia));
    slide(b, &mut db, &da, Some(ib));
    blocks(&da, &db)
}

/// Birleştirme için: git'in "histogram" algoritması. Az geçen satırlara
/// tutunduğu için `}` gibi sık satırlar blokları yanlış eşleştirmez.
pub fn for_merge(a: &[u32], b: &[u32]) -> Vec<Change> {
    let (mut da, mut db) = (alloc::vec![false; a.len()], alloc::vec![false; b.len()]);
    histogram(a, b, &mut da, &mut db);
    slide(a, &mut da, &db, None);
    slide(b, &mut db, &da, None);
    blocks(&da, &db)
}

/// Bundan sık geçen satırlara tutunulmaz
const COMMON: u32 = 64;

fn histogram(mut a: &[u32], mut b: &[u32], mut da: &mut [bool], mut db: &mut [bool]) {
    loop {
        if a.is_empty() || b.is_empty() {
            da.fill(true);
            db.fill(true);
            return;
        }
        // Satırın a'daki ilk yeri ve sayısı; aynı satırın sonraki yeri
        let mut first: BTreeMap<u32, (usize, u32)> = BTreeMap::new();
        let mut next = alloc::vec![usize::MAX; a.len()];
        for (i, l) in a.iter().enumerate().rev() {
            let e = first.entry(*l).or_insert((usize::MAX, 0));
            next[i] = e.0;
            *e = (i, e.1 + 1);
        }
        let count = |i: usize| first[&a[i]].1;
        // En seyrek satırı içeren ortak parça: (a0, a1, b0)
        let mut best: Option<(usize, usize, usize)> = None;
        let (mut rarest, mut shared) = (COMMON + 1, false);
        let mut at = 0;
        while at < b.len() {
            let here = at;
            at += 1;
            let Some(&(mut s, n)) = first.get(&b[here]) else { continue };
            shared = true;
            if n > rarest {
                continue;
            }
            loop {
                let (mut a0, mut b0, mut a1, mut b1, mut rc) = (s, here, s + 1, here + 1, n);
                while a0 > 0 && b0 > 0 && a[a0 - 1] == b[b0 - 1] {
                    (a0, b0) = (a0 - 1, b0 - 1);
                    rc = rc.min(count(a0));
                }
                while a1 < a.len() && b1 < b.len() && a[a1] == b[b1] {
                    rc = rc.min(count(a1));
                    (a1, b1) = (a1 + 1, b1 + 1);
                }
                at = at.max(b1);
                if best.is_none_or(|(x, y, _)| y - x < a1 - a0) || rc < rarest {
                    best = Some((a0, a1, b0));
                    rarest = rc;
                }
                s = next[s];
                while s < a1 {
                    s = next[s];
                }
                if s == usize::MAX {
                    break;
                }
            }
        }
        let Some((a0, a1, b0)) = best.filter(|_| rarest <= COMMON) else {
            if shared {
                let (x, y) = marks(a, b);
                da.copy_from_slice(&x);
                db.copy_from_slice(&y);
            } else {
                da.fill(true);
                db.fill(true);
            }
            return;
        };
        let b1 = b0 + a1 - a0;
        histogram(&a[..a0], &b[..b0], &mut da[..a0], &mut db[..b0]);
        (a, b, da, db) = (&a[a1..], &b[b1..], &mut da[a1..], &mut db[b1..]);
    }
}

/// Satırın başındaki boşluk (sekme 8'e tamamlar)
pub fn indent(l: &[u8]) -> Option<i32> {
    let mut n = 0;
    for &c in l {
        match c {
            b' ' => n += 1,
            b'\t' => n += 8 - n % 8,
            c if c.is_ascii_whitespace() || c == 0x0b => {}
            _ => return Some(n),
        }
        if n >= 200 {
            return Some(200);
        }
    }
    None
}

#[derive(Clone, Copy)]
struct Group {
    start: usize,
    end: usize,
}

impl Group {
    fn first(ch: &[bool]) -> Group {
        Group { start: 0, end: ch.iter().take_while(|c| **c).count() }
    }

    fn next(&mut self, ch: &[bool]) -> bool {
        if self.end >= ch.len() {
            return false;
        }
        self.start = self.end + 1;
        self.end = self.start + ch[self.start..].iter().take_while(|c| **c).count();
        true
    }

    fn previous(&mut self, ch: &[bool]) {
        if self.start == 0 {
            return;
        }
        self.end = self.start - 1;
        self.start = self.end;
        while self.start > 0 && ch[self.start - 1] {
            self.start -= 1;
        }
    }

    fn down(&mut self, v: &[u32], ch: &mut [bool]) -> bool {
        if self.end >= v.len() || v[self.start] != v[self.end] {
            return false;
        }
        ch[self.start] = false;
        ch[self.end] = true;
        self.start += 1;
        self.end += 1;
        while self.end < ch.len() && ch[self.end] {
            self.end += 1;
        }
        true
    }

    fn up(&mut self, v: &[u32], ch: &mut [bool]) -> bool {
        if self.start == 0 || v[self.start - 1] != v[self.end - 1] {
            return false;
        }
        self.start -= 1;
        self.end -= 1;
        ch[self.start] = true;
        ch[self.end] = false;
        while self.start > 0 && ch[self.start - 1] {
            self.start -= 1;
        }
        true
    }
}

/// Bölme yerinin okunaksızlığı: (girinti, ceza)
fn score(n: usize, at: usize, ind: Indent) -> (i32, i32) {
    let look = |it: &mut dyn Iterator<Item = usize>| -> (Option<i32>, i32) {
        let mut blank = 0;
        for i in it {
            if let Some(x) = ind(i) {
                return (Some(x), blank);
            }
            blank += 1;
            if blank == 20 {
                return (Some(0), blank);
            }
        }
        (None, blank)
    };
    let here = if at < n { ind(at) } else { None };
    let (before, pre_blank) = look(&mut (0..at).rev());
    let (after, post) = look(&mut (at + 1..n));
    let mut p = 0;
    if before.is_none() && pre_blank == 0 {
        p += 1;
    }
    if at >= n {
        p += 21;
    }
    let post_blank = if here.is_none() { 1 + post } else { 0 };
    let blanks = pre_blank + post_blank;
    p += -30 * blanks + 6 * post_blank;
    let i = here.or(after);
    let any = blanks != 0;
    if let (Some(i), Some(b)) = (i, before) {
        if i > b {
            p += if any { 10 } else { -4 };
        } else if i < b {
            p += match (after.is_some_and(|a| a > i), any) {
                (_, true) => 17,
                (true, false) => 24,
                (false, false) => 23,
            };
        }
    }
    (i.unwrap_or(-1), p)
}

fn slide(v: &[u32], ch: &mut [bool], other: &[bool], ind: Option<Indent>) {
    let (mut g, mut o) = (Group::first(ch), Group::first(other));
    loop {
        if g.end > g.start {
            let (mut size, mut earliest, mut matching);
            loop {
                size = g.end - g.start;
                while g.up(v, ch) {
                    o.previous(other);
                }
                earliest = g.end;
                matching = o.end > o.start;
                while g.down(v, ch) {
                    o.next(other);
                    matching |= o.end > o.start;
                }
                if size == g.end - g.start {
                    break;
                }
            }
            if g.end == earliest {
                // Yeri belli
            } else if matching {
                // Karşıdaki blokla aynı hizada kal
                while o.end == o.start && g.up(v, ch) {
                    o.previous(other);
                }
            } else if let Some(ind) = ind {
                let from = earliest.max((g.end - size).saturating_sub(1)).max(g.end.saturating_sub(100));
                let mut best: Option<(usize, (i32, i32))> = None;
                for s in from..=g.end {
                    let (x, y) = (score(v.len(), s, ind), score(v.len(), s - size, ind));
                    let t = (x.0 + y.0, x.1 + y.1);
                    if best.is_none_or(|(_, b)| 60 * (t.0 - b.0).signum() + t.1 - b.1 <= 0) {
                        best = Some((s, t));
                    }
                }
                while g.end > best.map_or(0, |b| b.0) && g.up(v, ch) {
                    o.previous(other);
                }
            }
        }
        if !g.next(ch) {
            return;
        }
        o.next(other);
    }
}
